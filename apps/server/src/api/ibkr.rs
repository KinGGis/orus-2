//! Direct Interactive Brokers integration over IBKR's public MCP server.
//!
//! The flow is a standard OAuth 2.0 authorization code grant with PKCE against
//! a dynamically registered public client. A single human consent produces a
//! refresh token, which is persisted in the secret store and keeps subsequent
//! syncs unattended.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::{
    extract::{Query, State},
    routing::{delete, get, post},
    Json, Router,
};
use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use tokio::time::timeout;
use tracing::{error, info, warn};

use wealthfolio_connect::broker::{SyncConfig, SyncOrchestrator, SyncResult};
use wealthfolio_connect::broker_ingest::{compare_valuations, BrokerSnapshotKind};
use wealthfolio_connect::ibkr::{
    account_summary_snapshot, allocation_snapshot, build_authorize_url, generate_pkce,
    generate_state, http_client, map_allocations, parse_allocations, performance_snapshot,
    register_client, security_type_for, FlexConfig, IbkrMcpClient, IbkrTokenManager, IbkrTokenStore,
    IBKR_ACCOUNT_ID,
};
use wealthfolio_core::assets::InstrumentType;
use wealthfolio_core::errors::{Error as CoreError, Result as CoreResult};
use wealthfolio_core::portfolio::snapshot::SnapshotRecalcMode;
use wealthfolio_core::portfolio::valuation::{
    DailyAccountValuation, ValuationRecalcMode, ValuationSource,
};
use wealthfolio_core::quotes::{DataSource, MarketSyncMode, Quote};
use wealthfolio_core::secrets::SecretStore;

use crate::{
    api::connect::EventBusProgressReporter,
    api::shared::{enqueue_portfolio_job, parse_date_optional, PortfolioJobConfig},
    error::{ApiError, ApiResult},
    main_lib::AppState,
};

/// OAuth client id obtained from IBKR's dynamic client registration.
const IBKR_CLIENT_ID_KEY: &str = "ibkr_client_id";
/// Long-lived, rotating refresh token.
const IBKR_REFRESH_TOKEN_KEY: &str = "ibkr_refresh_token";
/// PKCE verifier, held only between the redirect and the token exchange.
const IBKR_PKCE_VERIFIER_KEY: &str = "ibkr_pkce_verifier";
/// CSRF `state` value for the in-flight authorization.
const IBKR_OAUTH_STATE_KEY: &str = "ibkr_oauth_state";
/// Redirect URI of the in-flight authorization; it must match at exchange time.
const IBKR_REDIRECT_URI_KEY: &str = "ibkr_redirect_uri";
/// Redirect URI `ibkr_client_id` was registered with. IBKR rejects any other.
const IBKR_CLIENT_REDIRECT_URI_KEY: &str = "ibkr_client_redirect_uri";
/// Client id of the in-flight authorization, promoted only once the exchange
/// succeeds so a failed attempt never orphans the existing grant.
const IBKR_AUTH_CLIENT_ID_KEY: &str = "ibkr_auth_client_id";
/// Flex Web Service token and Activity Flex Query id, set by the user in the
/// IBKR settings; they are the only source of IBKR cash movements.
const IBKR_FLEX_TOKEN_KEY: &str = "ibkr_flex_token";
const IBKR_FLEX_QUERY_ID_KEY: &str = "ibkr_flex_query_id";

/// Adapts the application secret store to the token store the IBKR client needs.
struct SecretStoreTokens {
    secrets: Arc<dyn SecretStore>,
}

impl IbkrTokenStore for SecretStoreTokens {
    fn load_refresh_token(&self) -> CoreResult<Option<String>> {
        self.secrets.get_secret(IBKR_REFRESH_TOKEN_KEY)
    }

    fn save_refresh_token(&self, token: &str) -> CoreResult<()> {
        self.secrets.set_secret(IBKR_REFRESH_TOKEN_KEY, token)
    }

    fn clear_refresh_token(&self) -> CoreResult<()> {
        self.secrets.delete_secret(IBKR_REFRESH_TOKEN_KEY)
    }
}

/// Build an MCP-backed broker client from the stored credentials.
pub(crate) fn create_ibkr_client(state: &AppState) -> ApiResult<IbkrMcpClient> {
    let client_id = state
        .secret_store
        .get_secret(IBKR_CLIENT_ID_KEY)?
        .ok_or_else(|| {
            ApiError::Unauthorized("IBKR is not connected: no OAuth client registered".to_string())
        })?;

    let tokens = Arc::new(IbkrTokenManager::new(
        http_client(),
        client_id,
        Arc::new(SecretStoreTokens {
            secrets: state.secret_store.clone(),
        }),
    ));

    if !tokens.is_connected() {
        return Err(ApiError::Unauthorized(
            "IBKR is not connected: authorize the integration first".to_string(),
        ));
    }

    Ok(IbkrMcpClient::new(http_client(), tokens))
}

/// Attach the Flex Web Service credentials when both are configured. Only the
/// sync uses them: fetching a Flex report takes tens of seconds.
fn with_flex_config(state: &AppState, client: IbkrMcpClient) -> ApiResult<IbkrMcpClient> {
    let token = state.secret_store.get_secret(IBKR_FLEX_TOKEN_KEY)?;
    let query_id = state.secret_store.get_secret(IBKR_FLEX_QUERY_ID_KEY)?;
    Ok(match (token, query_id) {
        (Some(token), Some(query_id))
            if !token.trim().is_empty() && !query_id.trim().is_empty() =>
        {
            client.with_flex(FlexConfig {
                token: token.trim().to_string(),
                query_id: query_id.trim().to_string(),
            })
        }
        _ => client,
    })
}

// ============================================================================
// Allocation override
// ============================================================================

/// The local IBKR account, when IBKR's own figures may stand in for
/// `account_id`.
///
/// Serving IBKR's numbers for the whole portfolio is only correct when there is
/// nothing else to aggregate with them.
fn applicable_ibkr_account_id(state: &AppState, account_id: &str) -> Option<String> {
    use wealthfolio_core::accounts::AccountServiceTrait;
    use wealthfolio_core::constants::PORTFOLIO_TOTAL_ACCOUNT_ID;

    let accounts = state
        .account_service
        .get_active_non_archived_accounts()
        .ok()?;
    let ibkr = accounts
        .iter()
        .find(|acc| acc.provider_account_id.as_deref() == Some(IBKR_ACCOUNT_ID))?;

    let applies =
        account_id == ibkr.id || (account_id == PORTFOLIO_TOTAL_ACCOUNT_ID && accounts.len() == 1);

    applies.then(|| ibkr.id.clone())
}

/// IBKR-sourced allocations for an account, or `None` when the local
/// computation should be used instead.
///
/// The local allocation service classifies holdings by joining them against our
/// taxonomy tables, so any unclassified asset lands in "Unknown" and the cards
/// stop reconciling. IBKR already classifies everything it custodies, so for
/// the IBKR account we serve their breakdown directly.
///
/// The breakdown is read from the last sync's capture rather than from the
/// broker. Rendering a page used to require a live OAuth round-trip to IBKR —
/// the only read path in the product that did — which made the Insights page as
/// slow and as fragile as the broker happened to be. Serving the stored capture
/// also means the cards show the figures the sync recorded, matching the rest
/// of the data on screen.
///
/// Returns `None` rather than an error on failure: nothing captured yet should
/// leave the cards falling back to local data, not blank the page.
pub(crate) async fn allocations_override(
    state: &AppState,
    account_id: &str,
) -> Option<wealthfolio_core::portfolio::allocation::PortfolioAllocations> {
    let ibkr_id = applicable_ibkr_account_id(state, account_id)?;

    let stored = match state
        .broker_snapshot_repository
        .latest(&ibkr_id, BrokerSnapshotKind::Allocation)
    {
        Ok(Some(stored)) => stored,
        Ok(None) => {
            info!("[IBKR] No allocation capture stored yet, falling back to local");
            return None;
        }
        Err(err) => {
            error!("[IBKR] Allocation capture unreadable, falling back to local: {err}");
            return None;
        }
    };

    // The payload is re-mapped on read rather than stored pre-mapped, so a
    // change to the mapping applies to the whole history instead of only to
    // captures taken after it.
    match parse_allocations(stored.payload) {
        Ok(response) => Some(map_allocations(&response)),
        Err(err) => {
            error!("[IBKR] Stored allocation payload unusable, falling back to local: {err}");
            None
        }
    }
}

/// What IBKR reported an account was worth, as recorded by the last sync.
pub(crate) struct BrokerAccountValue {
    pub total_value: Decimal,
    pub currency: Option<String>,
    pub as_of_date: NaiveDate,
}

/// Reads the stored account summary of one exact local account.
///
/// Returns `None` rather than an error: a missing or unreadable capture should
/// leave the computed total in place, not blank the card.
fn broker_account_value(state: &AppState, ibkr_account_id: &str) -> Option<BrokerAccountValue> {
    use wealthfolio_connect::ibkr::models::IbkrAccountSummary;

    let stored = match state
        .broker_snapshot_repository
        .latest(ibkr_account_id, BrokerSnapshotKind::AccountSummary)
    {
        Ok(Some(stored)) => stored,
        Ok(None) => {
            info!("[IBKR] No account summary captured yet, falling back to local");
            return None;
        }
        Err(err) => {
            error!("[IBKR] Account summary capture unreadable, falling back to local: {err}");
            return None;
        }
    };

    let as_of_date = stored.as_of_date;
    let summary: IbkrAccountSummary = match serde_json::from_value(stored.payload) {
        Ok(summary) => summary,
        Err(err) => {
            error!("[IBKR] Stored account summary unusable, falling back to local: {err}");
            return None;
        }
    };

    Some(BrokerAccountValue {
        total_value: Decimal::from_f64_retain(summary.net_liquidation?)?,
        currency: summary.currency,
        as_of_date,
    })
}

/// IBKR's own valuation and the local account ids it stands for.
///
/// `net_liquidation` is what the custodian says the account is worth, which is
/// the figure a statement is reconciled against. Our total is derived from
/// holdings and quotes and can drift from it, so IBKR's number is the one shown
/// while the computed one stays available side by side through
/// `/dfc/ibkr/reconciliation`.
///
/// This resolves everything once and returns the ids the figure applies to,
/// rather than answering per account: it sits on the dashboard's critical path,
/// and asking account by account would issue one account query and one snapshot
/// read per row.
pub(crate) fn account_value_override(
    state: &AppState,
) -> Option<(Vec<String>, BrokerAccountValue)> {
    use wealthfolio_core::accounts::AccountServiceTrait;
    use wealthfolio_core::constants::PORTFOLIO_TOTAL_ACCOUNT_ID;

    let accounts = state
        .account_service
        .get_active_non_archived_accounts()
        .ok()?;
    let ibkr = accounts
        .iter()
        .find(|acc| acc.provider_account_id.as_deref() == Some(IBKR_ACCOUNT_ID))?;

    let mut account_ids = vec![ibkr.id.clone()];
    // Standing in for the whole portfolio is only correct when there is
    // nothing else to aggregate IBKR's figure with.
    if accounts.len() == 1 {
        account_ids.push(PORTFOLIO_TOTAL_ACCOUNT_ID.to_string());
    }

    let value = broker_account_value(state, &ibkr.id)?;
    Some((account_ids, value))
}

// ============================================================================
// Routes
// ============================================================================

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct StatusResponse {
    connected: bool,
    client_registered: bool,
    sync_running: bool,
    last_sync: Option<SyncOutcome>,
}

async fn get_status(State(state): State<Arc<AppState>>) -> ApiResult<Json<StatusResponse>> {
    let client_registered = state
        .secret_store
        .get_secret(IBKR_CLIENT_ID_KEY)?
        .is_some();
    let connected = state
        .secret_store
        .get_secret(IBKR_REFRESH_TOKEN_KEY)?
        .is_some();

    Ok(Json(StatusResponse::new(connected, client_registered)))
}

impl StatusResponse {
    fn new(connected: bool, client_registered: bool) -> Self {
        Self {
            connected,
            client_registered,
            sync_running: IBKR_SYNC_RUNNING.load(std::sync::atomic::Ordering::SeqCst),
            last_sync: IBKR_LAST_SYNC.lock().ok().and_then(|last| last.clone()),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AuthUrlRequest {
    /// Must exactly match the redirect URI used at token exchange time.
    redirect_uri: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct AuthUrlResponse {
    auth_url: String,
    state: String,
}

/// Start an authorization: register the OAuth client on first use, mint a PKCE
/// pair, and hand back the consent URL.
async fn get_auth_url(
    State(state): State<Arc<AppState>>,
    Json(body): Json<AuthUrlRequest>,
) -> ApiResult<Json<AuthUrlResponse>> {
    if body.redirect_uri.trim().is_empty() {
        return Err(ApiError::BadRequest("redirectUri is required".to_string()));
    }

    // A client only works for the redirect URI it was registered with, so a
    // different app origin (preview, preprod, prod) needs its own client.
    let existing_client = state.secret_store.get_secret(IBKR_CLIENT_ID_KEY)?;
    let registered_for = state
        .secret_store
        .get_secret(IBKR_CLIENT_REDIRECT_URI_KEY)?;
    let client_id = match existing_client {
        Some(existing) if registered_for.as_deref() == Some(body.redirect_uri.as_str()) => existing,
        _ => {
            let registered = register_client(
                &http_client(),
                "Orus Portfolio Sync",
                &body.redirect_uri,
            )
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
            info!("[IBKR] Registered a new OAuth client with IBKR");
            registered
        }
    };
    state
        .secret_store
        .set_secret(IBKR_AUTH_CLIENT_ID_KEY, &client_id)?;

    let pkce = generate_pkce();
    let csrf_state = generate_state();

    state
        .secret_store
        .set_secret(IBKR_PKCE_VERIFIER_KEY, &pkce.verifier)?;
    state
        .secret_store
        .set_secret(IBKR_OAUTH_STATE_KEY, &csrf_state)?;
    state
        .secret_store
        .set_secret(IBKR_REDIRECT_URI_KEY, &body.redirect_uri)?;

    Ok(Json(AuthUrlResponse {
        auth_url: build_authorize_url(
            &client_id,
            &body.redirect_uri,
            &pkce.challenge,
            &csrf_state,
        ),
        state: csrf_state,
    }))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CallbackRequest {
    code: String,
    state: String,
}

/// Complete the authorization by exchanging the code for tokens.
async fn handle_callback(
    State(state): State<Arc<AppState>>,
    Json(body): Json<CallbackRequest>,
) -> ApiResult<Json<StatusResponse>> {
    let expected_state = state
        .secret_store
        .get_secret(IBKR_OAUTH_STATE_KEY)?
        .ok_or_else(|| {
            ApiError::BadRequest("No IBKR authorization is in progress".to_string())
        })?;
    if expected_state != body.state {
        return Err(ApiError::BadRequest(
            "IBKR authorization state mismatch".to_string(),
        ));
    }

    let verifier = state
        .secret_store
        .get_secret(IBKR_PKCE_VERIFIER_KEY)?
        .ok_or_else(|| ApiError::BadRequest("Missing IBKR PKCE verifier".to_string()))?;
    let redirect_uri = state
        .secret_store
        .get_secret(IBKR_REDIRECT_URI_KEY)?
        .ok_or_else(|| ApiError::BadRequest("Missing IBKR redirect URI".to_string()))?;
    let client_id = match state.secret_store.get_secret(IBKR_AUTH_CLIENT_ID_KEY)? {
        Some(id) => Some(id),
        None => state.secret_store.get_secret(IBKR_CLIENT_ID_KEY)?,
    }
    .ok_or_else(|| ApiError::BadRequest("No IBKR OAuth client registered".to_string()))?;

    let tokens = IbkrTokenManager::new(
        http_client(),
        client_id.clone(),
        Arc::new(SecretStoreTokens {
            secrets: state.secret_store.clone(),
        }),
    );
    tokens
        .exchange_code(&body.code, &redirect_uri, &verifier)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;

    // The new refresh token belongs to this client, so it becomes the client.
    state
        .secret_store
        .set_secret(IBKR_CLIENT_ID_KEY, &client_id)?;
    state
        .secret_store
        .set_secret(IBKR_CLIENT_REDIRECT_URI_KEY, &redirect_uri)?;

    // The single-use authorization artefacts must not outlive the exchange.
    let _ = state.secret_store.delete_secret(IBKR_PKCE_VERIFIER_KEY);
    let _ = state.secret_store.delete_secret(IBKR_OAUTH_STATE_KEY);
    let _ = state.secret_store.delete_secret(IBKR_AUTH_CLIENT_ID_KEY);

    info!("[IBKR] Authorization complete; refresh token stored");
    Ok(Json(StatusResponse::new(true, true)))
}

/// Forget the IBKR grant. The OAuth client registration is kept so a
/// reconnection does not need to register again.
async fn disconnect(State(state): State<Arc<AppState>>) -> ApiResult<Json<StatusResponse>> {
    state.secret_store.delete_secret(IBKR_REFRESH_TOKEN_KEY)?;
    let _ = state.secret_store.delete_secret(IBKR_PKCE_VERIFIER_KEY);
    let _ = state.secret_store.delete_secret(IBKR_OAUTH_STATE_KEY);
    let _ = state.secret_store.delete_secret(IBKR_REDIRECT_URI_KEY);
    let _ = state.secret_store.delete_secret(IBKR_AUTH_CLIENT_ID_KEY);

    Ok(Json(StatusResponse::new(
        false,
        state
            .secret_store
            .get_secret(IBKR_CLIENT_ID_KEY)?
            .is_some(),
    )))
}

/// The MCP reports broker-side positions and balances exactly, but its trade
/// feed only covers five quarters and excludes dividends, fees and interest.
/// Rebuilding a NAV from those trades would therefore drift, so the IBKR
/// account must track HOLDINGS. That mode still imports the trades for
/// reference, so nothing is lost. A freshly created account starts as NOT_SET
/// and the orchestrator skips it, so we flip it before syncing data.
async fn ensure_holdings_tracking_mode(state: &AppState) -> ApiResult<bool> {
    use wealthfolio_core::accounts::{AccountServiceTrait, AccountUpdate, TrackingMode};

    let accounts = state
        .account_service
        .get_all_accounts()
        .map_err(to_api_error)?;

    let Some(account) = accounts.into_iter().find(|acc| {
        acc.provider_account_id.as_deref() == Some(IBKR_ACCOUNT_ID)
    }) else {
        return Ok(false);
    };

    if account.tracking_mode == TrackingMode::Holdings {
        return Ok(false);
    }

    info!(
        "[IBKR] Switching account '{}' to HOLDINGS tracking (was {:?})",
        account.name, account.tracking_mode
    );

    state
        .account_service
        .update_account(AccountUpdate {
            id: Some(account.id.clone()),
            name: account.name.clone(),
            account_type: account.account_type.clone(),
            group: account.group.clone(),
            is_default: account.is_default,
            is_active: account.is_active,
            platform_id: account.platform_id.clone(),
            account_number: account.account_number.clone(),
            meta: account.meta.clone(),
            provider: account.provider.clone(),
            provider_account_id: account.provider_account_id.clone(),
            is_archived: Some(account.is_archived),
            tracking_mode: Some(TrackingMode::Holdings),
        })
        .await
        .map_err(to_api_error)?;

    Ok(true)
}

/// Guards against a second sync being started while one is still running.
///
/// The endpoint now answers before the work is done, so the button is clickable
/// again within milliseconds. Two concurrent syncs would hammer the MCP and
/// race on the same rows for no benefit.
static IBKR_SYNC_RUNNING: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Upper bound for a whole sync, so a stalled step cannot hold the lock forever.
const IBKR_SYNC_TIMEOUT: Duration = Duration::from_secs(30 * 60);

/// Outcome of the most recent sync, polled by the frontend.
///
/// The completion event travels over SSE, which the proxy in front of the
/// server cuts after about thirty seconds; a sync lasting minutes would finish
/// unannounced. Polling the status endpoint does not depend on that stream.
static IBKR_LAST_SYNC: std::sync::Mutex<Option<SyncOutcome>> = std::sync::Mutex::new(None);

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct SyncOutcome {
    finished_at: DateTime<Utc>,
    success: bool,
    message: String,
}

impl SyncOutcome {
    fn new(success: bool, message: String) -> Self {
        Self {
            finished_at: Utc::now(),
            success,
            message,
        }
    }
}

struct SyncRunningGuard;

impl Drop for SyncRunningGuard {
    fn drop(&mut self) {
        IBKR_SYNC_RUNNING.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncStartedResponse {
    message: String,
}

/// Start a full sync and answer immediately.
///
/// The sync routinely runs for several minutes: it walks five years of daily
/// bars for every instrument, one MCP call each. The browser does not reach the
/// server directly — it goes through a proxy rewrite that gives up on the
/// upstream after about thirty seconds and answers `502`. That is not merely a
/// cosmetic error: when the proxy drops the connection the server cancels the
/// request future, so the price history, the NAV import and the broker
/// snapshots were being aborted midway and never persisted. Running the job
/// detached from the request is what makes it survive to completion.
///
/// Progress and the final outcome already travel over the event bus, which the
/// frontend consumes through SSE, so nothing is lost by answering early.
pub(crate) async fn sync_ibkr(
    State(state): State<Arc<AppState>>,
) -> ApiResult<Json<SyncStartedResponse>> {
    use std::sync::atomic::Ordering;

    // Validate the connection while the caller is still listening: an expired
    // or missing authorization is the one failure worth reporting synchronously.
    let client = with_flex_config(&state, create_ibkr_client(&state)?)?;

    if IBKR_SYNC_RUNNING
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Ok(Json(SyncStartedResponse {
            message: "Une synchronisation IBKR est déjà en cours.".to_string(),
        }));
    }

    tokio::spawn(async move {
        // Released on every exit path, panics included: a flag left set would
        // refuse every later sync until the server restarts.
        let _running = SyncRunningGuard;
        info!("[IBKR] Sync started");
        let outcome = match timeout(IBKR_SYNC_TIMEOUT, run_ibkr_sync(state, client)).await {
            Ok(Ok(result)) => {
                info!("[IBKR] Sync finished: {}", result.message);
                SyncOutcome::new(result.success, result.message)
            }
            Ok(Err(err)) => {
                error!("[IBKR] Sync failed: {}", err);
                SyncOutcome::new(false, err)
            }
            Err(_) => {
                error!("[IBKR] Sync aborted after {:?}", IBKR_SYNC_TIMEOUT);
                SyncOutcome::new(
                    false,
                    format!(
                        "La synchronisation IBKR a dépassé {} minutes et a été interrompue.",
                        IBKR_SYNC_TIMEOUT.as_secs() / 60
                    ),
                )
            }
        };
        if let Ok(mut last) = IBKR_LAST_SYNC.lock() {
            *last = Some(outcome);
        }
    });

    Ok(Json(SyncStartedResponse {
        message: "Synchronisation IBKR lancée. Le résultat s'affichera à la fin.".to_string(),
    }))
}

/// Run a full sync through the shared orchestrator, so IBKR benefits from the
/// same pagination, resume and snapshot handling as every other broker.
async fn run_ibkr_sync(state: Arc<AppState>, client: IbkrMcpClient) -> Result<SyncResult, String> {
    let reporter = Arc::new(EventBusProgressReporter::new(state.event_bus.clone()));
    let orchestrator = SyncOrchestrator::new(
        state.connect_sync_service.clone(),
        reporter,
        SyncConfig::default(),
    );

    ensure_holdings_tracking_mode(&state)
        .await
        .map_err(|err| err.to_string())?;

    let mut result = orchestrator.sync_all(&client).await?;

    // The very first sync creates the account as NOT_SET, so the orchestrator
    // skipped its data. Flip it and replay immediately to keep this one click.
    if ensure_holdings_tracking_mode(&state)
        .await
        .map_err(|err| err.to_string())?
    {
        result = orchestrator.sync_all(&client).await?;
    }

    info!("[IBKR] Sync completed: {}", result.message);

    // IBKR prices its own contracts, which our market data provider cannot
    // resolve from a bare foreign ticker. Importing that history first means
    // the recalculation triggered below values every past day properly.
    if let Err(err) = import_price_history(&state, &client).await {
        warn!("[IBKR] Price history import skipped: {}", err);
    }

    // Record what the broker reported today. Positions, trades and quotes are
    // already persisted by the orchestrator; these are the figures IBKR derives
    // itself, which were previously read live and never kept, leaving no record
    // of what the custodian reported on any past day.
    if let Err(err) = capture_broker_snapshots(&state, &client).await {
        warn!("[IBKR] Broker snapshot capture skipped: {}", err);
    }

    // The MCP publishes IBKR's own daily net asset value. It is the figure the
    // broker itself reports, so it replaces the locally computed market value
    // whenever we have it — that is what repairs the days where a European
    // listing has no quote in our market data. A failure here must not fail the
    // sync: positions and activities are already imported at this point.
    if let Err(err) = import_nav_history(&state, &client).await {
        warn!("[IBKR] NAV history import skipped: {}", err);
    }

    // IBKR tickers never resolve through the market-data enrichment, which
    // left every IBKR position "Unknown" in the allocation charts.
    match classify_ibkr_assets(&state, &client).await {
        Ok(count) => info!("[IBKR] Classified {count} assets"),
        Err(err) => warn!("[IBKR] Asset classification skipped: {}", err),
    }

    Ok(result)
}

/// Source tag of the taxonomy assignments written from IBKR data. Like
/// "AUTO", it is machine-owned: a later sync may replace it, whereas any other
/// source is the user's and is never touched.
const IBKR_CLASSIFICATION_SOURCE: &str = "IBKR";

/// Taxonomy decisions for one asset: `(taxonomy_id, [(category_id, weight)])`.
type TaxonomyDecisions = Vec<(&'static str, Vec<(String, i32)>)>;

/// Classify every position of the IBKR account from IBKR's own contract data,
/// completed by Yahoo with the ticker suffixed from the IBKR listing.
async fn classify_ibkr_assets(state: &AppState, client: &IbkrMcpClient) -> CoreResult<usize> {
    use wealthfolio_connect::broker::BrokerApiClient;
    use wealthfolio_connect::ibkr::classification::{
        exchange_to_mic, fund_asset_class, is_depositary_receipt, issuer_country_code,
        looks_like_fund, themes_to_gics,
    };
    use wealthfolio_core::accounts::AccountServiceTrait;
    use wealthfolio_core::assets::{
        map_quote_type_to_asset_class, map_quote_type_to_instrument_type, map_sector_to_gics,
        ClassificationInput,
    };

    let accounts = state.account_service.get_active_non_archived_accounts()?;
    let Some(account) = accounts
        .iter()
        .find(|acc| acc.provider_account_id.as_deref() == Some(IBKR_ACCOUNT_ID))
    else {
        return Ok(0);
    };

    let base_currency = state.base_currency.read().unwrap().clone();
    let asset_ids_by_symbol: HashMap<String, String> = state
        .holdings_service
        .get_holdings(&account.id, &base_currency)
        .await?
        .into_iter()
        .filter_map(|holding| holding.instrument)
        .map(|instrument| (instrument.symbol.to_uppercase(), instrument.id))
        .collect();

    let region_categories: Vec<(String, String)> = state
        .taxonomy_service
        .get_taxonomy("regions")?
        .map(|taxonomy| {
            taxonomy
                .categories
                .into_iter()
                .map(|category| (category.id, category.name.to_lowercase()))
                .collect()
        })
        .unwrap_or_default();
    let region_by_id = |id: String| region_categories.iter().any(|(c, _)| *c == id).then_some(id);
    let region_by_name = |name: &str| {
        let name = name.to_lowercase();
        region_categories
            .iter()
            .find(|(id, n)| id.starts_with("country_") && *n == name)
            .map(|(id, _)| id.clone())
    };

    let holdings = client.get_account_holdings(IBKR_ACCOUNT_ID).await?;
    let mut classified = 0;

    for position in holdings.positions.unwrap_or_default() {
        let Some(symbol) = position
            .symbol
            .as_ref()
            .and_then(|s| s.symbol.as_ref())
            .and_then(|s| s.symbol.clone())
        else {
            continue;
        };
        let Some(contract_id) = position
            .symbol
            .as_ref()
            .and_then(|s| s.id.as_ref())
            .and_then(|id| id.parse::<i64>().ok())
        else {
            continue;
        };
        let Some(asset_id) = asset_ids_by_symbol.get(&symbol.to_uppercase()) else {
            warn!("[IBKR] No held asset matches {symbol}, not classified");
            continue;
        };
        let asset = state.asset_service.get_asset_by_id(asset_id)?;

        let info = match client.contract_info(contract_id, &symbol).await {
            Ok(info) => info.unwrap_or_default(),
            Err(err) => {
                warn!("[IBKR] Contract details unavailable for {symbol}: {err}");
                Default::default()
            }
        };
        let description = info
            .description
            .clone()
            .or_else(|| asset.name.clone())
            .unwrap_or_default();
        let depositary_receipt = is_depositary_receipt(&description);
        let mut fund = looks_like_fund(&description);

        let theme_sector = if fund {
            None
        } else {
            themes_to_gics(&client.company_themes(contract_id).await)
        };
        let ibkr_region = issuer_country_code(&info)
            .and_then(|code| region_by_id(format!("country_{}", code.to_uppercase())));

        // Yahoo only knows non-US listings by their suffixed ticker. The MIC is
        // set on a copy: persisting it would change the asset's identity.
        let listing_mic = info.exchange.as_deref().and_then(exchange_to_mic);
        let yahoo = if fund || theme_sector.is_none() || ibkr_region.is_none() {
            let mut lookup = asset.clone();
            if lookup.instrument_exchange_mic.is_none() {
                lookup.instrument_exchange_mic = listing_mic.map(String::from);
            }
            match state.quote_service.get_asset_profile(&lookup).await {
                Ok(profile) => Some(profile),
                Err(err) => {
                    warn!("[IBKR] Market data profile unavailable for {symbol}: {err}");
                    None
                }
            }
        } else {
            None
        };
        let quote_type = yahoo.as_ref().and_then(|p| p.asset_type.clone());
        if matches!(
            quote_type.as_deref().map(str::to_uppercase).as_deref(),
            Some("ETF" | "MUTUALFUND")
        ) {
            fund = true;
        }
        let yahoo_input = yahoo.as_ref().map(|profile| {
            ClassificationInput::from_provider_profile(
                profile.asset_type.as_deref(),
                None,
                profile.sectors.as_deref(),
                None,
                profile.countries.as_deref(),
                // A listing says where a fund is domiciled, not where a
                // company operates (Seiko Epson trades in Frankfurt).
                if fund { listing_mic } else { None },
            )
        });

        let instrument_type = if fund {
            quote_type
                .as_deref()
                .and_then(map_quote_type_to_instrument_type)
                .unwrap_or("ETF")
        } else if depositary_receipt {
            "DEPOSITARY_RECEIPT"
        } else {
            "STOCK_COMMON"
        };
        let asset_class = if fund {
            fund_asset_class(&description)
                .or_else(|| quote_type.as_deref().and_then(map_quote_type_to_asset_class))
                .unwrap_or("EQUITY")
        } else {
            "EQUITY"
        };

        let mut sectors: Vec<(String, i32)> = Vec::new();
        match theme_sector.filter(|_| !fund) {
            Some(gics) => sectors.push((gics.to_string(), 10000)),
            None => {
                for sector in yahoo_input.iter().flat_map(|input| &input.sectors) {
                    let Some(gics) = map_sector_to_gics(&sector.name) else {
                        continue;
                    };
                    let weight = (sector.weight * 10000.0).round() as i32;
                    match sectors.iter_mut().find(|(id, _)| id == gics) {
                        Some((_, total)) => *total += weight,
                        None => sectors.push((gics.to_string(), weight)),
                    }
                }
                sectors.retain(|(_, weight)| *weight > 0);
            }
        }

        let yahoo_region = yahoo_input
            .as_ref()
            .and_then(|input| input.country.as_deref())
            .and_then(region_by_name);
        let region = yahoo_region.or(if fund { None } else { ibkr_region });

        let decisions: TaxonomyDecisions = vec![
            ("instrument_type", vec![(instrument_type.to_string(), 10000)]),
            ("asset_classes", vec![(asset_class.to_string(), 10000)]),
            ("industries_gics", sectors),
            ("regions", region.map(|id| vec![(id, 10000)]).unwrap_or_default()),
        ];
        match apply_classification(state, asset_id, decisions).await {
            Ok(()) => classified += 1,
            Err(err) => warn!("[IBKR] Classification of {symbol} not stored: {err}"),
        }
    }

    Ok(classified)
}

/// Write the decisions, taxonomy by taxonomy. A taxonomy the user classified
/// by hand is left alone, and so is one we have nothing to say about.
async fn apply_classification(
    state: &AppState,
    asset_id: &str,
    decisions: TaxonomyDecisions,
) -> CoreResult<()> {
    use wealthfolio_core::taxonomies::NewAssetTaxonomyAssignment;

    let existing = state.taxonomy_service.get_asset_assignments(asset_id)?;
    for (taxonomy_id, categories) in decisions {
        if categories.is_empty() {
            continue;
        }
        let current: Vec<_> = existing
            .iter()
            .filter(|a| a.taxonomy_id == taxonomy_id)
            .collect();
        let machine_owned = |source: &str| {
            source.eq_ignore_ascii_case("AUTO")
                || source.eq_ignore_ascii_case(IBKR_CLASSIFICATION_SOURCE)
        };
        if current.iter().any(|a| !machine_owned(&a.source)) {
            continue;
        }

        for stale in current
            .iter()
            .filter(|a| !categories.iter().any(|(id, _)| *id == a.category_id))
        {
            state.taxonomy_service.remove_asset_assignment(&stale.id).await?;
        }
        for (category_id, weight) in categories {
            state
                .taxonomy_service
                .assign_asset_to_category(NewAssetTaxonomyAssignment {
                    id: None,
                    asset_id: asset_id.to_string(),
                    taxonomy_id: taxonomy_id.to_string(),
                    category_id,
                    weight,
                    source: IBKR_CLASSIFICATION_SOURCE.to_string(),
                })
                .await?;
        }
    }
    Ok(())
}

/// Historise the three figures IBKR derives: its allocation breakdown, its
/// account metrics and its period returns.
///
/// Each capture is independent, so one unavailable tool must not cost the
/// others. A failure here never fails the sync: the portfolio data is already
/// imported by this point.
async fn capture_broker_snapshots(state: &AppState, client: &IbkrMcpClient) -> CoreResult<()> {
    use wealthfolio_core::accounts::AccountServiceTrait;

    let accounts = state.account_service.get_active_non_archived_accounts()?;
    let Some(account) = accounts
        .iter()
        .find(|acc| acc.provider_account_id.as_deref() == Some(IBKR_ACCOUNT_ID))
    else {
        warn!("[IBKR] Broker snapshot capture skipped: no active IBKR account");
        return Ok(());
    };

    let as_of = Utc::now().date_naive();

    match client.allocation_payload().await {
        Ok(payload) => match allocation_snapshot(&account.id, as_of, payload) {
            Ok(snapshot) => {
                match state.broker_snapshot_repository.upsert(snapshot).await {
                    Ok(()) => info!("[IBKR] Allocation captured for {as_of}"),
                    Err(err) => warn!("[IBKR] Allocation capture not stored: {err}"),
                }
            }
            Err(err) => warn!("[IBKR] Allocation payload not captured: {err}"),
        },
        Err(err) => warn!("[IBKR] Allocation payload unavailable: {err}"),
    }

    match client.account_summary_payload().await {
        Ok(payload) => match account_summary_snapshot(&account.id, as_of, payload) {
            Ok(snapshot) => {
                match state.broker_snapshot_repository.upsert(snapshot).await {
                    Ok(()) => info!("[IBKR] Account summary captured for {as_of}"),
                    Err(err) => warn!("[IBKR] Account summary capture not stored: {err}"),
                }
            }
            Err(err) => warn!("[IBKR] Account summary payload not captured: {err}"),
        },
        Err(err) => warn!("[IBKR] Account summary payload unavailable: {err}"),
    }

    match client.performance_payload().await {
        Ok(payload) => match performance_snapshot(&account.id, as_of, payload) {
            Ok(snapshot) => {
                match state.broker_snapshot_repository.upsert(snapshot).await {
                    Ok(()) => info!("[IBKR] Performance captured for {as_of}"),
                    Err(err) => warn!("[IBKR] Performance capture not stored: {err}"),
                }
            }
            Err(err) => warn!("[IBKR] Performance payload not captured: {err}"),
        },
        Err(err) => warn!("[IBKR] Performance payload unavailable: {err}"),
    }

    Ok(())
}

/// Import one year of daily closing prices from IBKR for every instrument the
/// account holds.
///
/// Our market data provider cannot resolve the bare foreign tickers IBKR
/// reports (`AKE`, `RACE`, `SRT`…), so those positions had no price on any past
/// day and were valued at zero throughout the history. IBKR prices its own
/// contracts by `contract_id`, which removes the ambiguity entirely.
///
/// These are genuine provider quotes, not the single-day broker mark, so they
/// are stored under `DataSource::Ibkr` and the valuation service treats them as
/// a real price series. Because quotes are forward-filled when valuing, one bar
/// per trading day also covers weekends and holidays.
///
/// Five years is deliberate rather than generous. Once an asset has any
/// provider quote, the valuation service treats a day without one as a data gap
/// and discards that whole day. A window shorter than the holding period would
/// therefore delete the oldest days from the chart instead of repairing them.
const PRICE_HISTORY_PERIOD: &str = "FIVE_YEARS";

async fn import_price_history(state: &Arc<AppState>, client: &IbkrMcpClient) -> CoreResult<usize> {
    use wealthfolio_connect::broker::BrokerApiClient;

    let holdings = client.get_account_holdings(IBKR_ACCOUNT_ID).await?;
    let positions = holdings.positions.unwrap_or_default();
    if positions.is_empty() {
        return Ok(0);
    }

    let assets_by_symbol: HashMap<String, (String, Option<InstrumentType>)> = state
        .asset_service
        .get_assets()?
        .into_iter()
        .filter_map(|asset| {
            let instrument_type = asset.instrument_type.clone();
            let symbol = asset.instrument_symbol.or(asset.display_code)?;
            Some((symbol.to_uppercase(), (asset.id, instrument_type)))
        })
        .collect();

    let now = Utc::now();
    let mut quotes: Vec<Quote> = Vec::new();

    for position in &positions {
        let Some(symbol) = position
            .symbol
            .as_ref()
            .and_then(|s| s.symbol.as_ref())
            .and_then(|s| s.symbol.clone())
        else {
            continue;
        };

        let Some(contract_id) = position
            .symbol
            .as_ref()
            .and_then(|s| s.id.as_ref())
            .and_then(|id| id.parse::<i64>().ok())
        else {
            warn!("[IBKR] No contract id for {symbol}, skipping its price history");
            continue;
        };

        let Some((asset_id, instrument_type)) = assets_by_symbol.get(&symbol.to_uppercase()) else {
            warn!("[IBKR] No local asset matches {symbol}, skipping its price history");
            continue;
        };

        let currency = position
            .currency
            .as_ref()
            .and_then(|c| c.code.clone())
            .unwrap_or_default();

        let security_type = security_type_for(instrument_type.as_ref());
        let bars = match client
            .price_history(contract_id, security_type, PRICE_HISTORY_PERIOD)
            .await
        {
            Ok(bars) => bars,
            Err(err) => {
                warn!("[IBKR] Price history unavailable for {symbol} ({security_type}): {err}");
                continue;
            }
        };

        for bar in bars {
            let timestamp = bar
                .date
                .and_hms_opt(12, 0, 0)
                .map(|dt| dt.and_utc())
                .unwrap_or(now);

            quotes.push(Quote {
                id: format!("{}_{}_{}", asset_id, bar.date, DataSource::Ibkr.as_str()),
                asset_id: asset_id.clone(),
                timestamp,
                open: bar.open,
                high: bar.high,
                low: bar.low,
                close: bar.close,
                adjclose: bar.close,
                volume: bar.volume,
                currency: currency.clone(),
                data_source: DataSource::Ibkr,
                created_at: now,
                notes: None,
            });
        }
    }

    if quotes.is_empty() {
        return Ok(0);
    }

    let requested = quotes.len();
    let saved = state.quote_service.bulk_upsert_quotes(quotes).await?;
    info!("[IBKR] Imported {saved}/{requested} historical prices");

    Ok(saved)
}

/// Persist IBKR's reported daily NAV as broker valuations, then ask for a
/// recalculation so the valuation service can fold them into the series.
async fn import_nav_history(state: &Arc<AppState>, client: &IbkrMcpClient) -> CoreResult<usize> {
    use wealthfolio_core::accounts::AccountServiceTrait;

    let accounts = state.account_service.get_all_accounts()?;
    let Some(account) = accounts
        .into_iter()
        .find(|acc| acc.provider_account_id.as_deref() == Some(IBKR_ACCOUNT_ID))
    else {
        return Ok(0);
    };

    let history = client.nav_history().await?;
    if history.points.is_empty() {
        return Ok(0);
    }

    let base_currency = state.base_currency.read().unwrap().clone();
    let currency = history
        .currency
        .clone()
        .unwrap_or_else(|| account.currency.clone());
    let now = Utc::now();

    // Net contribution is the running total of the flows IBKR's returns imply.
    // The window is one rolling year, so it continues from what is already
    // stored at its first day; restarting at zero would turn every flow that
    // slid out of the window into a fake withdrawal.
    let first_date = history.points.first().map(|(d, _)| *d).unwrap();
    let opening_contribution = state
        .valuation_repository
        .get_historical_valuations(&account.id, Some(first_date), Some(first_date))?
        .first()
        .map(|v| v.net_contribution)
        .unwrap_or(Decimal::ZERO);
    let mut flows = history.flows.iter().peekable();
    let mut contribution = opening_contribution;

    let valuations: Vec<DailyAccountValuation> = history
        .points
        .iter()
        .map(|(date, nav)| {
            while let Some((_, flow)) = flows.next_if(|(flow_date, _)| flow_date <= date) {
                contribution += *flow;
            }
            let fx_rate_to_base = if currency == base_currency {
                Decimal::ONE
            } else {
                state
                    .fx_service
                    .get_exchange_rate_for_date(&currency, &base_currency, *date)
                    .unwrap_or(Decimal::ONE)
            };

            DailyAccountValuation {
                id: format!("{}_{}", account.id, date),
                account_id: account.id.clone(),
                valuation_date: *date,
                account_currency: currency.clone(),
                base_currency: base_currency.clone(),
                fx_rate_to_base,
                cash_balance: Decimal::ZERO,
                investment_market_value: *nav,
                total_value: *nav,
                cost_basis: Decimal::ZERO,
                net_contribution: contribution,
                calculated_at: now,
                source: ValuationSource::BrokerImported,
            }
        })
        .collect();

    let imported = valuations.len();
    state.valuation_repository.save_valuations(&valuations).await?;

    info!(
        "[IBKR] Imported {} broker NAV points ({} .. {})",
        imported,
        history.points.first().map(|(d, _)| *d).unwrap(),
        history.points.last().map(|(d, _)| *d).unwrap()
    );

    // Recalculate now that the NAV rows exist: the valuation service merges
    // them into the computed series instead of leaving them as bare NAV.
    enqueue_portfolio_job(
        state.clone(),
        PortfolioJobConfig {
            account_ids: Some(vec![account.id.clone()]),
            market_sync_mode: MarketSyncMode::None,
            snapshot_mode: SnapshotRecalcMode::Full,
            valuation_mode: ValuationRecalcMode::Full,
        },
    );

    Ok(imported)
}

/// One timed step of the diagnostic.
///
/// A bare timeout says only that something was slow, never what it was waiting
/// on. Reaching IBKR involves three distinct exchanges — renew the token,
/// negotiate an MCP session, call the tool — that fail for unrelated reasons
/// and are fixed in unrelated places. Reporting them separately, each with the
/// time it actually took, is what turns "ça n'a pas répondu" into something
/// actionable.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct DiagnosticStage {
    name: &'static str,
    ok: bool,
    elapsed_ms: u64,
    error: Option<String>,
}

/// Run one step under its own time budget and record how it went.
async fn run_stage<T>(
    name: &'static str,
    budget: Duration,
    stages: &mut Vec<DiagnosticStage>,
    work: impl std::future::Future<Output = CoreResult<T>>,
) -> Option<T> {
    let started = Instant::now();
    let outcome = timeout(budget, work).await;
    let elapsed_ms = started.elapsed().as_millis() as u64;

    let (ok, error, value) = match outcome {
        Ok(Ok(value)) => (true, None, Some(value)),
        Ok(Err(err)) => {
            error!("[IBKR] Diagnostic stage `{name}` failed: {err}");
            (false, Some(err.to_string()), None)
        }
        Err(_) => (
            false,
            Some(format!(
                "aucune réponse en moins de {} s",
                budget.as_secs()
            )),
            None,
        ),
    };

    stages.push(DiagnosticStage {
        name,
        ok,
        elapsed_ms,
        error,
    });
    value
}

/// Read-only probe that reports what IBKR currently holds, without writing to
/// the database. Useful to compare the broker's truth against stored snapshots.
///
/// Every stage is independent and reports its own failure. Collapsing them into
/// a single error made the one question the diagnostic exists to answer — which
/// side is empty, the broker or our database — unanswerable, because any one
/// unavailable tool hid everything the others had to say.
#[derive(Debug, Serialize, Default)]
#[serde(rename_all = "camelCase")]
struct DiagnosticResponse {
    stages: Vec<DiagnosticStage>,
    positions: usize,
    positions_priced: usize,
    unpriced_symbols: Vec<String>,
    cash_balances: usize,
    activities: usize,
    activities_mapped: usize,
    /// Activities already persisted for the IBKR account. Answers directly
    /// whether an empty activity list is an import problem or a broker one.
    stored_activities: usize,
    stored_error: Option<String>,
}

async fn diagnostic(State(state): State<Arc<AppState>>) -> ApiResult<Json<DiagnosticResponse>> {
    use wealthfolio_connect::broker::mapping::map_broker_activity;
    use wealthfolio_connect::broker::BrokerApiClient;
    use wealthfolio_core::accounts::AccountServiceTrait;

    let client = create_ibkr_client(&state)?;
    let mut report = DiagnosticResponse::default();
    let mut stages: Vec<DiagnosticStage> = Vec::new();

    // The gateway in front of this server abandons a request after roughly
    // thirty seconds. A stage left unbounded could therefore spend the whole
    // budget and leave the user with no answer at all, so the budgets are
    // capped to stay well inside it: a diagnostic that cannot finish must still
    // report what it learned before giving up.
    const AUTH_BUDGET: Duration = Duration::from_secs(6);
    const SESSION_BUDGET: Duration = Duration::from_secs(6);
    const HOLDINGS_BUDGET: Duration = Duration::from_secs(6);
    const ACTIVITIES_BUDGET: Duration = Duration::from_secs(8);

    let authenticated = run_stage(
        "Jeton d'accès",
        AUTH_BUDGET,
        &mut stages,
        client.authenticate(),
    )
    .await
    .is_some();

    // Each later stage repeats the earlier ones internally, so running them
    // after a failure only re-reports the same problem under another name.
    let session_open = authenticated
        && run_stage(
            "Session MCP",
            SESSION_BUDGET,
            &mut stages,
            client.open_session(),
        )
        .await
        .is_some();

    if session_open {
        if let Some(holdings) = run_stage(
            "Positions",
            HOLDINGS_BUDGET,
            &mut stages,
            client.get_account_holdings(IBKR_ACCOUNT_ID),
        )
        .await
        {
            let positions = holdings.positions.unwrap_or_default();
            let unpriced: Vec<String> = positions
                .iter()
                .filter(|p| p.price.unwrap_or(0.0) <= 0.0)
                .map(|p| {
                    p.symbol
                        .as_ref()
                        .and_then(|s| s.symbol.as_ref())
                        .and_then(|s| s.symbol.clone())
                        .unwrap_or_else(|| "<unnamed>".to_string())
                })
                .collect();

            report.positions = positions.len();
            report.positions_priced = positions.len() - unpriced.len();
            report.unpriced_symbols = unpriced;
            report.cash_balances = holdings.balances.map(|b| b.len()).unwrap_or(0);
        }

        if let Some(activities) = run_stage(
            "Transactions",
            ACTIVITIES_BUDGET,
            &mut stages,
            client.get_account_activities(IBKR_ACCOUNT_ID, None, None, Some(0), Some(100_000)),
        )
        .await
        {
            report.activities = activities.data.len();
            report.activities_mapped = activities
                .data
                .iter()
                .filter(|a| map_broker_activity(a, IBKR_ACCOUNT_ID, None, None).is_some())
                .count();
        }
    }

    report.stages = stages;

    match state.account_service.get_active_non_archived_accounts() {
        Ok(accounts) => {
            match accounts
                .iter()
                .find(|acc| acc.provider_account_id.as_deref() == Some(IBKR_ACCOUNT_ID))
            {
                Some(account) => {
                    match state
                        .activity_service
                        .get_activities_by_account_id(&account.id)
                    {
                        Ok(stored) => report.stored_activities = stored.len(),
                        Err(err) => report.stored_error = Some(err.to_string()),
                    }
                }
                None => {
                    report.stored_error =
                        Some("Aucun compte IBKR local : lancez une synchronisation.".to_string())
                }
            }
        }
        Err(err) => report.stored_error = Some(err.to_string()),
    }

    Ok(Json(report))
}

fn to_api_error(err: CoreError) -> ApiError {
    ApiError::Internal(err.to_string())
}

// ============================================================================
// Capture history
// ============================================================================

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SnapshotHistoryQuery {
    kind: String,
    from: Option<String>,
    to: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct SnapshotHistoryEntry {
    as_of_date: NaiveDate,
    captured_at: DateTime<Utc>,
    payload: serde_json::Value,
}

fn parse_snapshot_kind(raw: &str) -> ApiResult<BrokerSnapshotKind> {
    match raw.to_uppercase().as_str() {
        "ALLOCATION" => Ok(BrokerSnapshotKind::Allocation),
        "ACCOUNT_SUMMARY" => Ok(BrokerSnapshotKind::AccountSummary),
        "PERFORMANCE" => Ok(BrokerSnapshotKind::Performance),
        other => Err(ApiError::BadRequest(format!(
            "Unknown snapshot kind '{other}': expected ALLOCATION, ACCOUNT_SUMMARY or PERFORMANCE"
        ))),
    }
}

/// What IBKR reported, day by day, as recorded by past syncs.
///
/// This is the read side the captures were introduced for. The figures come
/// from our own table, so answering "what did the custodian report on that
/// date" never depends on IBKR being reachable, and a day stays readable once
/// later syncs have overwritten what `latest` returns.
///
/// The account is resolved against *all* accounts rather than the active ones:
/// archiving an account must not make the evidence of what it held disappear.
///
/// An absent IBKR account yields an empty list rather than a 404 — a portfolio
/// that was never synced has no history, which is not an error.
async fn get_snapshot_history(
    State(state): State<Arc<AppState>>,
    Query(query): Query<SnapshotHistoryQuery>,
) -> ApiResult<Json<Vec<SnapshotHistoryEntry>>> {
    use wealthfolio_core::accounts::AccountServiceTrait;

    let kind = parse_snapshot_kind(&query.kind)?;
    let from = parse_date_optional(query.from, "from")?;
    let to = parse_date_optional(query.to, "to")?;

    if let (Some(from), Some(to)) = (from, to) {
        if from > to {
            return Err(ApiError::BadRequest(
                "'from' must not be later than 'to'".to_string(),
            ));
        }
    }

    let accounts = state.account_service.get_all_accounts()?;
    let Some(ibkr) = accounts
        .iter()
        .find(|acc| acc.provider_account_id.as_deref() == Some(IBKR_ACCOUNT_ID))
    else {
        return Ok(Json(Vec::new()));
    };

    let stored = state
        .broker_snapshot_repository
        .list_range(&ibkr.id, kind, from, to)
        .map_err(to_api_error)?;

    Ok(Json(
        stored
            .into_iter()
            .map(|snapshot| SnapshotHistoryEntry {
                as_of_date: snapshot.as_of_date,
                captured_at: snapshot.captured_at,
                payload: snapshot.payload,
            })
            .collect(),
    ))
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct ReconciliationResponse {
    account_id: Option<String>,
    as_of_date: Option<NaiveDate>,
    currency: Option<String>,
    broker_total_value: Option<Decimal>,
    local_total_value: Option<Decimal>,
    difference: Option<Decimal>,
    difference_percent: Option<Decimal>,
}

/// IBKR's valuation of the account next to the one we compute.
///
/// The cards now show IBKR's `net_liquidation`, so the computed total needs a
/// place where it stays visible: an unexplained gap between the custodian's
/// figure and our own is exactly what a track-record audit looks for.
///
/// `difference` is the broker figure minus ours, so a positive number means
/// IBKR values the account above our computation. It is left `None` unless both
/// sides are known, rather than treating a missing side as zero.
async fn get_reconciliation(
    State(state): State<Arc<AppState>>,
) -> ApiResult<Json<ReconciliationResponse>> {
    use wealthfolio_core::accounts::AccountServiceTrait;

    let accounts = state.account_service.get_active_non_archived_accounts()?;
    let Some(ibkr) = accounts
        .iter()
        .find(|acc| acc.provider_account_id.as_deref() == Some(IBKR_ACCOUNT_ID))
    else {
        return Ok(Json(ReconciliationResponse::default()));
    };

    let broker = broker_account_value(&state, &ibkr.id);
    let local = state
        .performance_service
        .calculate_accounts_simple_performance(&[ibkr.id.clone()])?
        .into_iter()
        .next()
        .and_then(|metrics| metrics.total_value);

    let broker_total_value = broker.as_ref().map(|value| value.total_value);
    let gap = compare_valuations(broker_total_value, local);

    Ok(Json(ReconciliationResponse {
        account_id: Some(ibkr.id.clone()),
        as_of_date: broker.as_ref().map(|value| value.as_of_date),
        currency: broker.and_then(|value| value.currency),
        broker_total_value,
        local_total_value: local,
        difference: gap.difference,
        difference_percent: gap.difference_percent,
    }))
}

pub fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/dfc/ibkr/status", get(get_status))
        .route("/dfc/ibkr/auth-url", post(get_auth_url))
        .route("/dfc/ibkr/callback", post(handle_callback))
        .route("/dfc/ibkr/connection", delete(disconnect))
        .route("/dfc/ibkr/sync", post(sync_ibkr))
        .route("/dfc/ibkr/diagnostic", get(diagnostic))
        .route("/dfc/ibkr/snapshots", get(get_snapshot_history))
        .route("/dfc/ibkr/reconciliation", get(get_reconciliation))
}
