use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use crate::{
    app_sync_store::AppSyncStore,
    ai_environment::ServerAiEnvironment,
    auth::{AuthManager, OrusAuthManager},
    config::Config,
    config::StorageBackend,
    domain_events::WebDomainEventSink, events::EventBus, secrets::build_secret_store,
    revolut_store::RevolutStore,
    user_store::UserStore,
};
use tracing::error;
use tracing_subscriber::prelude::*;
use tracing_subscriber::{fmt, EnvFilter};
use wealthfolio_ai::ChatRepositoryTrait;
use wealthfolio_ai::{AiProviderService, AiProviderServiceTrait, ChatConfig, ChatService};
use wealthfolio_connect::{
    BrokerSnapshotRepositoryTrait, BrokerSyncService, BrokerSyncServiceTrait,
    CoreImportRunRepositoryAdapter, ImportRunRepositoryTrait, TokenLifecycleState,
};
use wealthfolio_core::addons::{AddonService, AddonServiceTrait};
use wealthfolio_core::{
    accounts::AccountService,
    activities::{ActivityService as CoreActivityService, ActivityServiceTrait},
    assets::{
        AlternativeAssetRepositoryTrait, AlternativeAssetService, AlternativeAssetServiceTrait,
        AssetClassificationService, AssetService, AssetServiceTrait,
    },
    events::DomainEventSink,
    fx::{FxService, FxServiceTrait},
    goals::{GoalService, GoalServiceTrait},
    health::{HealthService, HealthServiceTrait},
    limits::{ContributionLimitService, ContributionLimitServiceTrait},
    portfolio::allocation::{AllocationService, AllocationServiceTrait},
    portfolio::income::{IncomeService, IncomeServiceTrait},
    portfolio::{
        holdings::{
            holdings_valuation_service::HoldingsValuationService, HoldingsService,
            HoldingsServiceTrait,
        },
        net_worth::{NetWorthService, NetWorthServiceTrait},
        snapshot::{SnapshotRepositoryTrait, SnapshotService, SnapshotServiceTrait},
        valuation::{ValuationRepositoryTrait, ValuationService, ValuationServiceTrait},
    },
    quotes::{QuoteService, QuoteServiceTrait},
    secrets::SecretStore,
    settings::{SettingsRepositoryTrait, SettingsService, SettingsServiceTrait},
    taxonomies::{TaxonomyService, TaxonomyServiceTrait},
};
use wealthfolio_device_sync::{engine::DeviceSyncRuntimeState, DeviceEnrollService};
use wealthfolio_storage_sqlite::{
    accounts::AccountRepository,
    activities::ActivityRepository,
    ai_chat::AiChatRepository,
    assets::{AlternativeAssetRepository, AssetRepository},
    db::{self, write_actor},
    fx::FxRepository,
    goals::GoalRepository,
    health::HealthDismissalRepository,
    limits::ContributionLimitRepository,
    market_data::{MarketDataRepository, QuoteSyncStateRepository},
    portfolio::{snapshot::SnapshotRepository, valuation::ValuationRepository},
    revolut::RevolutRepository,
    settings::SettingsRepository,
    sync::{AppSyncRepository, BrokerSyncStateRepository, ImportRunRepository, PlatformRepository},
    taxonomies::TaxonomyRepository,
    users::UserRepository,
};
use wealthfolio_core::revolut::RevolutOAuthConfig;
use wealthfolio_core::snaptrade::SnapTradeConfig;

pub struct AppState {
    /// Domain event sink for emitting events after mutations.
    /// Note: The sink is used by services injected at construction time; this field
    /// is kept for documentation and possible future access patterns.
    #[allow(dead_code)]
    pub domain_event_sink: Arc<dyn DomainEventSink>,
    pub account_service: Arc<AccountService>,
    pub settings_service: Arc<SettingsService>,
    pub holdings_service: Arc<dyn HoldingsServiceTrait + Send + Sync>,
    pub valuation_service: Arc<dyn ValuationServiceTrait + Send + Sync>,
    pub allocation_service: Arc<dyn AllocationServiceTrait + Send + Sync>,
    pub quote_service: Arc<dyn QuoteServiceTrait + Send + Sync>,
    pub base_currency: Arc<RwLock<String>>,
    pub timezone: Arc<RwLock<String>>,
    pub snapshot_service: Arc<dyn SnapshotServiceTrait + Send + Sync>,
    pub snapshot_repository: Arc<dyn SnapshotRepositoryTrait + Send + Sync>,
    pub valuation_repository: Arc<dyn ValuationRepositoryTrait + Send + Sync>,
    pub performance_service:
        Arc<dyn wealthfolio_core::portfolio::performance::PerformanceServiceTrait + Send + Sync>,
    pub income_service: Arc<dyn IncomeServiceTrait + Send + Sync>,
    pub goal_service: Arc<dyn GoalServiceTrait + Send + Sync>,
    pub limits_service: Arc<dyn ContributionLimitServiceTrait + Send + Sync>,
    pub fx_service: Arc<dyn FxServiceTrait + Send + Sync>,
    pub activity_service: Arc<dyn ActivityServiceTrait + Send + Sync>,
    pub asset_service: Arc<dyn AssetServiceTrait + Send + Sync>,
    pub taxonomy_service: Arc<dyn TaxonomyServiceTrait + Send + Sync>,
    pub net_worth_service: Arc<dyn NetWorthServiceTrait + Send + Sync>,
    pub alternative_asset_service: Arc<dyn AlternativeAssetServiceTrait + Send + Sync>,
    pub addon_service: Arc<dyn AddonServiceTrait + Send + Sync>,
    pub connect_sync_service: Arc<dyn BrokerSyncServiceTrait + Send + Sync>,
    pub ai_provider_service: Arc<dyn AiProviderServiceTrait + Send + Sync>,
    pub ai_chat_service: Arc<ChatService<ServerAiEnvironment>>,
    pub data_root: String,
    pub db_path: String,
    pub instance_id: String,
    pub secret_store: Arc<dyn SecretStore>,
    pub event_bus: EventBus,
    pub auth: Option<Arc<AuthManager>>,
    pub orus_auth: Option<Arc<OrusAuthManager>>,
    pub device_enroll_service: Arc<DeviceEnrollService>,
    pub app_sync_repository: Arc<dyn AppSyncStore>,
    pub device_sync_runtime: Arc<DeviceSyncRuntimeState>,
    pub health_service: Arc<dyn HealthServiceTrait + Send + Sync>,
    pub token_lifecycle: Arc<TokenLifecycleState>,
    /// Historised captures of what the broker reported, written at each sync.
    pub broker_snapshot_repository: Arc<dyn BrokerSnapshotRepositoryTrait>,
    /// Private debt schedules and rate fixings (Postgres only).
    pub debt_schedule_repository:
        Option<Arc<dyn wealthfolio_core::private_debt::DebtScheduleRepositoryTrait>>,
    pub rate_fixing_repository:
        Option<Arc<dyn wealthfolio_core::private_debt::RateFixingRepositoryTrait>>,
    /// API keys and call journal of the MCP endpoint (Postgres only).
    pub mcp_key_repository: Option<Arc<wealthfolio_storage_postgres::mcp::McpKeyRepository>>,
    /// DCA programme of the shareholders module (Postgres only).
    pub dca_repository: Option<Arc<wealthfolio_storage_postgres::dca::DcaRepository>>,
    /// Services the AI tools read through, shared with the MCP endpoint.
    pub ai_environment: Arc<ServerAiEnvironment>,
    // DFC-specific repositories
    pub user_repository: Arc<dyn UserStore>,
    pub revolut_repository: Arc<dyn RevolutStore>,
    // DFC Revolut OAuth config (optional - only if env vars set)
    pub revolut_oauth_config: Option<Arc<RevolutOAuthConfig>>,
    // DFC SnapTrade config (optional - only if env vars set)
    pub snaptrade_config: Option<Arc<SnapTradeConfig>>,
}

pub fn init_tracing() {
    let log_format = std::env::var("WF_LOG_FORMAT").unwrap_or_else(|_| "text".to_string());
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let registry = tracing_subscriber::registry().with(filter);

    if log_format.eq_ignore_ascii_case("json") {
        registry
            .with(fmt::layer().json().with_current_span(false))
            .init();
    } else {
        registry
            .with(fmt::layer().with_target(true).with_line_number(true))
            .init();
    }
}

pub async fn build_state(config: &Config) -> anyhow::Result<Arc<AppState>> {
    if config.storage_backend == StorageBackend::Postgres {
        let database_url = config
            .database_url
            .as_deref()
            .expect("postgres backend validated during config parsing");

        let data_root_path = std::path::Path::new(&config.db_path)
            .parent()
            .unwrap_or_else(|| std::path::Path::new("."))
            .to_path_buf();

        tracing::info!(
            "WF_STORAGE_BACKEND=postgres selected; bootstrapping PostgreSQL-backed services"
        );
        wealthfolio_storage_postgres::run_migrations(database_url)?;
        let pool = wealthfolio_storage_postgres::create_pool(database_url)?;

        // Persist secrets in Postgres so provider API keys (Finnhub, ...) and
        // other credentials survive redeployments even when the server has no
        // persistent disk. Values are encrypted at rest with WF_SECRET_KEY.
        let secret_store: Arc<dyn SecretStore> = Arc::new(
            wealthfolio_storage_postgres::secrets::PostgresSecretStore::new(
                pool.clone(),
                Some(config.secrets_encryption_key),
            ),
        );

        let domain_event_sink = Arc::new(WebDomainEventSink::new());

        let fx_repo: Arc<dyn wealthfolio_core::fx::FxRepositoryTrait> = Arc::new(
            wealthfolio_storage_postgres::fx::FxRepository::new(pool.clone()),
        );
        let fx_service: Arc<dyn FxServiceTrait + Send + Sync> = Arc::new(
            FxService::new(fx_repo).with_event_sink(domain_event_sink.clone()),
        );
        fx_service.initialize()?;

        let settings_repo: Arc<dyn SettingsRepositoryTrait> = Arc::new(
            wealthfolio_storage_postgres::settings::SettingsRepository::new(pool.clone()),
        );
        let settings_service = Arc::new(SettingsService::new(
            settings_repo.clone(),
            fx_service.clone(),
        ));
        let settings = settings_service.get_settings()?;
        let base_currency = Arc::new(RwLock::new(settings.base_currency.clone()));
        let timezone = Arc::new(RwLock::new(settings.timezone.clone()));
        let sqlite_app_sync_db_path = db::init(&config.db_path)?;
        db::run_migrations(&sqlite_app_sync_db_path)?;
        let sqlite_pool = db::create_pool(&sqlite_app_sync_db_path)?;
        let sqlite_writer = write_actor::spawn_writer((*sqlite_pool).clone()).map_err(|e| {
            error!("Failed to initialize SQLite writer actor for app sync bridge: {}", e);
            e
        })?;

        let account_repo = Arc::new(
            wealthfolio_storage_postgres::accounts::AccountRepository::new(pool.clone()),
        );
        let app_sync_repository: Arc<dyn AppSyncStore> = Arc::new(AppSyncRepository::new(
            sqlite_pool.clone(),
            sqlite_writer.clone(),
        ));
        let asset_repository = Arc::new(
            wealthfolio_storage_postgres::assets::AssetRepository::new(pool.clone()),
        );
        let alternative_asset_repository: Arc<dyn AlternativeAssetRepositoryTrait + Send + Sync> =
            Arc::new(wealthfolio_storage_postgres::assets::AlternativeAssetRepository::new(
                pool.clone(),
            ));
        let market_data_repository = Arc::new(
            wealthfolio_storage_postgres::market_data::MarketDataRepository::new(pool.clone()),
        );
        let quote_sync_state_repository = Arc::new(
            wealthfolio_storage_postgres::market_data::QuoteSyncStateRepository::new(pool.clone()),
        );
        let activity_repository = Arc::new(
            wealthfolio_storage_postgres::activities::ActivityRepository::new(pool.clone()),
        );
        let snapshot_repository = Arc::new(
            wealthfolio_storage_postgres::portfolio::snapshot::SnapshotRepository::new(pool.clone()),
        );
        let valuation_repository = Arc::new(
            wealthfolio_storage_postgres::portfolio::valuation::ValuationRepository::new(pool.clone()),
        );
        let goal_repository = Arc::new(
            wealthfolio_storage_postgres::goals::GoalRepository::new(pool.clone()),
        );
        let taxonomy_repository = Arc::new(
            wealthfolio_storage_postgres::taxonomies::TaxonomyRepository::new(pool.clone()),
        );
        let limits_repository = Arc::new(
            wealthfolio_storage_postgres::limits::ContributionLimitRepository::new(pool.clone()),
        );
        let import_run_repository: Arc<dyn ImportRunRepositoryTrait> = Arc::new(
            wealthfolio_storage_postgres::sync::ImportRunRepository::new(pool.clone()),
        );
        let broker_snapshot_repository: Arc<dyn BrokerSnapshotRepositoryTrait> = Arc::new(
            wealthfolio_storage_postgres::sync::BrokerSnapshotRepository::new(pool.clone()),
        );
        let broker_sync_state_repository = Arc::new(
            wealthfolio_storage_postgres::sync::BrokerSyncStateRepository::new(pool.clone()),
        );
        let debt_schedule_repository: Arc<
            dyn wealthfolio_core::private_debt::DebtScheduleRepositoryTrait,
        > = Arc::new(
            wealthfolio_storage_postgres::private_debt::DebtScheduleRepository::new(pool.clone()),
        );
        let rate_fixing_repository: Arc<dyn wealthfolio_core::private_debt::RateFixingRepositoryTrait> =
            Arc::new(wealthfolio_storage_postgres::private_debt::RateFixingRepository::new(
                pool.clone(),
            ));
        let mcp_key_repository = Arc::new(
            wealthfolio_storage_postgres::mcp::McpKeyRepository::new(pool.clone()),
        );
        let dca_repository = Arc::new(
            wealthfolio_storage_postgres::dca::DcaRepository::new(pool.clone()),
        );
        let platform_repository = Arc::new(
            wealthfolio_storage_postgres::sync::PlatformRepository::new(pool.clone()),
        );
        let health_dismissal_repository = Arc::new(
            wealthfolio_storage_postgres::health::HealthDismissalRepository::new(pool.clone()),
        );
        let account_service = Arc::new(AccountService::new(
            account_repo.clone(),
            fx_service.clone(),
            base_currency.clone(),
            domain_event_sink.clone(),
            asset_repository.clone(),
            quote_sync_state_repository.clone(),
        ));
        let quote_service: Arc<dyn QuoteServiceTrait + Send + Sync> = Arc::new(QuoteService::new(
                market_data_repository.clone(),
                quote_sync_state_repository.clone(),
                market_data_repository.clone(),
                asset_repository.clone(),
                activity_repository.clone(),
                secret_store.clone(),
            )
            .await?);
        let taxonomy_service: Arc<dyn TaxonomyServiceTrait + Send + Sync> =
            Arc::new(TaxonomyService::new(taxonomy_repository));
        let asset_service: Arc<dyn AssetServiceTrait + Send + Sync> = Arc::new(
            AssetService::with_taxonomy_service(
                asset_repository.clone(),
                quote_service.clone(),
                taxonomy_service.clone(),
            )?
            .with_event_sink(domain_event_sink.clone()),
        );
        let snapshot_repository: Arc<dyn SnapshotRepositoryTrait + Send + Sync> = snapshot_repository;
        let snapshot_service: Arc<dyn SnapshotServiceTrait + Send + Sync> = Arc::new(
            SnapshotService::new_with_timezone(
                base_currency.clone(),
                timezone.clone(),
                account_repo.clone(),
                activity_repository.clone(),
                snapshot_repository.clone(),
                asset_repository.clone(),
                fx_service.clone(),
            )
            .with_event_sink(domain_event_sink.clone()),
        );
        let valuation_repository: Arc<dyn ValuationRepositoryTrait + Send + Sync> = valuation_repository;
        let valuation_service: Arc<dyn ValuationServiceTrait + Send + Sync> = Arc::new(
            ValuationService::new(
                base_currency.clone(),
                valuation_repository.clone(),
                snapshot_service.clone(),
                quote_service.clone(),
                fx_service.clone(),
                account_repo.clone(),
            ),
        );
        let net_worth_service: Arc<dyn NetWorthServiceTrait + Send + Sync> = Arc::new(
            NetWorthService::new(
                base_currency.clone(),
                account_repo.clone(),
                asset_repository.clone(),
                snapshot_repository.clone(),
                quote_service.clone(),
                valuation_repository.clone(),
                fx_service.clone(),
            ),
        );
        let holdings_valuation_service = Arc::new(HoldingsValuationService::new_with_timezone(
            fx_service.clone(),
            quote_service.clone(),
            timezone.clone(),
        ));
        let classification_service = Arc::new(AssetClassificationService::new(taxonomy_service.clone()));
        let holdings_service: Arc<dyn HoldingsServiceTrait + Send + Sync> = Arc::new(
            HoldingsService::new_with_timezone(
                asset_service.clone(),
                snapshot_service.clone(),
                holdings_valuation_service,
                classification_service,
                timezone.clone(),
            ),
        );
        let allocation_service: Arc<dyn AllocationServiceTrait + Send + Sync> = Arc::new(
            AllocationService::new(holdings_service.clone(), taxonomy_service.clone()),
        );
        let performance_service: Arc<
            dyn wealthfolio_core::portfolio::performance::PerformanceServiceTrait + Send + Sync,
        > = Arc::new(
            wealthfolio_core::portfolio::performance::PerformanceService::new_with_timezone(
                valuation_service.clone(),
                quote_service.clone(),
                timezone.clone(),
            ),
        );
        let income_service: Arc<dyn IncomeServiceTrait + Send + Sync> = Arc::new(
            IncomeService::new_with_timezone(
                fx_service.clone(),
                activity_repository.clone(),
                base_currency.clone(),
                timezone.clone(),
            ),
        );
        let goal_service: Arc<dyn GoalServiceTrait + Send + Sync> = Arc::new(
            GoalService::new(goal_repository),
        );
        let limits_service: Arc<dyn ContributionLimitServiceTrait + Send + Sync> = Arc::new(
            ContributionLimitService::new_with_timezone(
                fx_service.clone(),
                limits_repository,
                activity_repository.clone(),
                timezone.clone(),
            ),
        );
        let core_import_run_repository = Arc::new(CoreImportRunRepositoryAdapter::new(
            import_run_repository.clone(),
        ));
        let activity_service: Arc<dyn ActivityServiceTrait + Send + Sync> = Arc::new(
            CoreActivityService::with_import_run_repository(
                activity_repository.clone(),
                account_service.clone(),
                asset_service.clone(),
                fx_service.clone(),
                quote_service.clone(),
                core_import_run_repository,
            )
            .with_event_sink(domain_event_sink.clone()),
        );
        let alternative_asset_service: Arc<dyn AlternativeAssetServiceTrait + Send + Sync> =
            Arc::new(
                AlternativeAssetService::new(
                    alternative_asset_repository,
                    asset_repository.clone(),
                    quote_service.clone(),
                )
                .with_event_sink(domain_event_sink.clone()),
            );
        let connect_sync_service: Arc<dyn BrokerSyncServiceTrait + Send + Sync> = Arc::new(
            BrokerSyncService::new(
                account_service.clone(),
                asset_service.clone(),
                activity_service.clone(),
                activity_repository.clone(),
                platform_repository,
                broker_sync_state_repository,
                import_run_repository,
                snapshot_repository.clone(),
            )
            .with_event_sink(domain_event_sink.clone())
            .with_snapshot_service(snapshot_service.clone())
            .with_quote_service(quote_service.clone()),
        );
        let health_service: Arc<dyn HealthServiceTrait + Send + Sync> = Arc::new(
            HealthService::new(health_dismissal_repository),
        );

        let data_root = data_root_path.to_string_lossy().to_string();
        let ai_catalog_json = include_str!("../../../crates/ai/src/ai_providers.json");
        let ai_provider_service: Arc<dyn AiProviderServiceTrait + Send + Sync> = Arc::new(
            AiProviderService::new(
                settings_repo.clone(),
                secret_store.clone(),
                ai_catalog_json,
            )?,
        );
        let ai_chat_repository: Arc<dyn ChatRepositoryTrait + Send + Sync> = Arc::new(
            wealthfolio_storage_postgres::ai_chat::AiChatRepository::new(pool.clone()),
        );
        let ai_environment = Arc::new(ServerAiEnvironment::new(
            base_currency.clone(),
            account_service.clone(),
            activity_service.clone(),
            holdings_service.clone(),
            valuation_service.clone(),
            goal_service.clone(),
            settings_service.clone(),
            secret_store.clone(),
            ai_chat_repository,
            quote_service.clone(),
            allocation_service.clone(),
            performance_service.clone(),
            income_service.clone(),
        ));
        let ai_chat_service = Arc::new(ChatService::new(ai_environment.clone(), ChatConfig::default()));

        let cloud_api_url = crate::features::cloud_api_base_url().unwrap_or_default();
        let device_display_name = "Wealthfolio Server".to_string();
        let app_version = Some(env!("CARGO_PKG_VERSION").to_string());
        let device_enroll_service = Arc::new(DeviceEnrollService::new(
            secret_store.clone(),
            &cloud_api_url,
            device_display_name,
            app_version,
        ));

        let event_bus = EventBus::new(256);
        let device_sync_runtime = Arc::new(DeviceSyncRuntimeState::new());
        let token_lifecycle = Arc::new(TokenLifecycleState::new());
        let user_repository: Arc<dyn UserStore> = Arc::new(
            wealthfolio_storage_postgres::users::UserRepository::new(pool.clone()),
        );
        let revolut_repository: Arc<dyn RevolutStore> = Arc::new(
            wealthfolio_storage_postgres::revolut::RevolutRepository::new(pool.clone()),
        );

        let revolut_oauth_config = RevolutOAuthConfig::from_env().map(Arc::new);
        if revolut_oauth_config.is_some() {
            tracing::info!(
                "Revolut OAuth configured (sandbox={})",
                revolut_oauth_config.as_ref().unwrap().sandbox
            );
        }
        let snaptrade_config = SnapTradeConfig::from_env().map(Arc::new);
        if snaptrade_config.is_some() {
            tracing::info!("SnapTrade API configured");
        }

        domain_event_sink.start_worker(
            asset_service.clone(),
            connect_sync_service.clone(),
            event_bus.clone(),
            health_service.clone(),
            snapshot_service.clone(),
            quote_service.clone(),
            valuation_service.clone(),
            account_service.clone(),
            fx_service.clone(),
            secret_store.clone(),
            token_lifecycle.clone(),
        );

        let addon_service: Arc<dyn AddonServiceTrait + Send + Sync> = Arc::new(AddonService::new(
            &config.addons_root,
            &settings.instance_id,
        ));

        let auth_manager = config
            .auth
            .as_ref()
            .map(AuthManager::new)
            .transpose()?
            .map(Arc::new);
        let orus_auth_manager = config
            .orus_auth
            .as_ref()
            .map(OrusAuthManager::new)
            .transpose()?
            .map(Arc::new);

        return Ok(Arc::new(AppState {
            domain_event_sink,
            account_service,
            settings_service,
            holdings_service,
            valuation_service,
            allocation_service,
            quote_service,
            base_currency,
            timezone,
            snapshot_service,
            snapshot_repository,
            valuation_repository,
            performance_service,
            income_service,
            goal_service,
            limits_service,
            fx_service: fx_service.clone(),
            activity_service,
            asset_service,
            taxonomy_service,
            net_worth_service,
            alternative_asset_service,
            addon_service,
            connect_sync_service,
            ai_provider_service,
            ai_chat_service,
            data_root,
            db_path: sqlite_app_sync_db_path,
            instance_id: settings.instance_id,
            secret_store,
            event_bus,
            auth: auth_manager,
            orus_auth: orus_auth_manager,
            device_enroll_service,
            app_sync_repository,
            device_sync_runtime,
            health_service,
            token_lifecycle,
            broker_snapshot_repository,
            debt_schedule_repository: Some(debt_schedule_repository),
            rate_fixing_repository: Some(rate_fixing_repository),
            mcp_key_repository: Some(mcp_key_repository),
            dca_repository: Some(dca_repository),
            ai_environment,
            user_repository,
            revolut_repository,
            revolut_oauth_config,
            snaptrade_config,
        }));
    }

    // Ensure DATABASE_URL aligns with WF_DB_PATH so core picks the right file
    std::env::set_var("DATABASE_URL", &config.db_path);
    let db_path = db::init(&config.db_path)?;
    tracing::info!("Database path in use: {}", db_path);
    let data_root_path = std::path::Path::new(&db_path)
        .parent()
        .unwrap_or_else(|| std::path::Path::new("."))
        .to_path_buf();

    let resolved_secret_path = std::env::var("WF_SECRET_FILE")
        .ok()
        .map(PathBuf::from)
        .unwrap_or_else(|| data_root_path.join("secrets.json"));
    let file_store = build_secret_store(
        resolved_secret_path.clone(),
        Some(config.secrets_encryption_key),
        Some(&config.raw_secret_key),
    )
    .map_err(anyhow::Error::new)?;
    let secret_store: Arc<dyn SecretStore> = Arc::new(file_store);
    std::env::set_var(
        "WF_SECRET_FILE",
        resolved_secret_path.to_string_lossy().to_string(),
    );

    db::run_migrations(&db_path)?;

    let pool = db::create_pool(&db_path)?;
    let writer = write_actor::spawn_writer((*pool).clone()).map_err(|e| {
        error!("Failed to initialize writer actor: {}", e);
        e
    })?;

    // Domain event sink - two-phase initialization to handle circular dependencies
    // Phase 1: Create the sink (can receive events immediately, buffers until worker starts)
    let domain_event_sink = Arc::new(WebDomainEventSink::new());

    let fx_repo = Arc::new(FxRepository::new(pool.clone(), writer.clone()));
    let fx_service = Arc::new(FxService::new(fx_repo).with_event_sink(domain_event_sink.clone()));
    fx_service.initialize()?;

    let settings_repo = Arc::new(SettingsRepository::new(pool.clone(), writer.clone()));
    let settings_service = Arc::new(SettingsService::new(
        settings_repo.clone(),
        fx_service.clone(),
    ));
    let settings = settings_service.get_settings()?;
    let base_currency = Arc::new(RwLock::new(settings.base_currency));
    let timezone = Arc::new(RwLock::new(settings.timezone.clone()));

    let account_repo = Arc::new(AccountRepository::new(pool.clone(), writer.clone()));

    // Additional repositories/services for web API
    let asset_repository = Arc::new(AssetRepository::new(pool.clone(), writer.clone()));
    let market_data_repository = Arc::new(MarketDataRepository::new(pool.clone(), writer.clone()));
    let activity_repository = Arc::new(ActivityRepository::new(pool.clone(), writer.clone()));
    let snapshot_repository: Arc<dyn SnapshotRepositoryTrait + Send + Sync> =
        Arc::new(SnapshotRepository::new(pool.clone(), writer.clone()));
    let app_sync_repository = Arc::new(AppSyncRepository::new(pool.clone(), writer.clone()));
    let quote_sync_state_repository =
        Arc::new(QuoteSyncStateRepository::new(pool.clone(), writer.clone()));

    let account_service = Arc::new(AccountService::new(
        account_repo.clone(),
        fx_service.clone(),
        base_currency.clone(),
        domain_event_sink.clone(),
        asset_repository.clone(),
        quote_sync_state_repository.clone(),
    ));
    let quote_service: Arc<dyn QuoteServiceTrait + Send + Sync> = Arc::new(
        QuoteService::new(
            market_data_repository.clone(),      // QuoteStore
            quote_sync_state_repository.clone(), // SyncStateStore
            market_data_repository.clone(),      // ProviderSettingsStore
            asset_repository.clone(),            // AssetRepositoryTrait
            activity_repository.clone(),         // ActivityRepositoryTrait
            secret_store.clone(),
        )
        .await?,
    );

    // Create taxonomy service for auto-classification
    let taxonomy_repository = Arc::new(TaxonomyRepository::new(pool.clone(), writer.clone()));
    let taxonomy_service = Arc::new(TaxonomyService::new(taxonomy_repository));

    let asset_service = Arc::new(
        AssetService::with_taxonomy_service(
            asset_repository.clone(),
            quote_service.clone(),
            taxonomy_service.clone(),
        )?
        .with_event_sink(domain_event_sink.clone()),
    );
    let snapshot_service = Arc::new(
        SnapshotService::new_with_timezone(
            base_currency.clone(),
            timezone.clone(),
            account_repo.clone(),
            activity_repository.clone(),
            snapshot_repository.clone(),
            asset_repository.clone(),
            fx_service.clone(),
        )
        .with_event_sink(domain_event_sink.clone()),
    );

    let valuation_repository: Arc<dyn ValuationRepositoryTrait + Send + Sync> =
        Arc::new(ValuationRepository::new(pool.clone(), writer.clone()));
    let valuation_service = Arc::new(ValuationService::new(
        base_currency.clone(),
        valuation_repository.clone(),
        snapshot_service.clone(),
        quote_service.clone(),
        fx_service.clone(),
        account_repo.clone(),
    ));

    let net_worth_service: Arc<dyn NetWorthServiceTrait + Send + Sync> =
        Arc::new(NetWorthService::new(
            base_currency.clone(),
            account_repo.clone(),
            asset_repository.clone(),
            snapshot_repository.clone(),
            quote_service.clone(),
            valuation_repository.clone(),
            fx_service.clone(),
        ));

    let holdings_valuation_service = Arc::new(HoldingsValuationService::new_with_timezone(
        fx_service.clone(),
        quote_service.clone(),
        timezone.clone(),
    ));
    let classification_service =
        Arc::new(AssetClassificationService::new(taxonomy_service.clone()));
    let holdings_service = Arc::new(HoldingsService::new_with_timezone(
        asset_service.clone(),
        snapshot_service.clone(),
        holdings_valuation_service.clone(),
        classification_service.clone(),
        timezone.clone(),
    ));

    let allocation_service: Arc<dyn AllocationServiceTrait + Send + Sync> = Arc::new(
        AllocationService::new(holdings_service.clone(), taxonomy_service.clone()),
    );

    let performance_service = Arc::new(
        wealthfolio_core::portfolio::performance::PerformanceService::new_with_timezone(
            valuation_service.clone(),
            quote_service.clone(),
            timezone.clone(),
        ),
    );

    let income_service = Arc::new(IncomeService::new_with_timezone(
        fx_service.clone(),
        activity_repository.clone(),
        base_currency.clone(),
        timezone.clone(),
    ));

    let goal_repository = Arc::new(GoalRepository::new(pool.clone(), writer.clone()));
    let goal_service = Arc::new(GoalService::new(goal_repository));

    let limits_repository = Arc::new(ContributionLimitRepository::new(
        pool.clone(),
        writer.clone(),
    ));
    let limits_service: Arc<dyn ContributionLimitServiceTrait + Send + Sync> =
        Arc::new(ContributionLimitService::new_with_timezone(
            fx_service.clone(),
            limits_repository.clone(),
            activity_repository.clone(),
            timezone.clone(),
        ));

    // Import run repository for tracking CSV imports
    let import_run_repository: Arc<dyn ImportRunRepositoryTrait> =
        Arc::new(ImportRunRepository::new(pool.clone(), writer.clone()));
    let broker_snapshot_repository: Arc<dyn BrokerSnapshotRepositoryTrait> = Arc::new(
        wealthfolio_storage_sqlite::sync::BrokerSnapshotRepository::new(
            pool.clone(),
            writer.clone(),
        ),
    );
    let core_import_run_repository = Arc::new(CoreImportRunRepositoryAdapter::new(
        import_run_repository.clone(),
    ));
    let broker_sync_state_repository =
        Arc::new(BrokerSyncStateRepository::new(pool.clone(), writer.clone()));

    let activity_service: Arc<dyn ActivityServiceTrait + Send + Sync> = Arc::new(
        CoreActivityService::with_import_run_repository(
            activity_repository.clone(),
            account_service.clone(),
            asset_service.clone(),
            fx_service.clone(),
            quote_service.clone(),
            core_import_run_repository,
        )
        .with_event_sink(domain_event_sink.clone()),
    );

    // Alternative asset repository for alternative assets operations
    let alternative_asset_repository: Arc<dyn AlternativeAssetRepositoryTrait + Send + Sync> =
        Arc::new(AlternativeAssetRepository::new(
            pool.clone(),
            writer.clone(),
        ));

    // Alternative asset service (delegates to core service)
    let alternative_asset_service: Arc<dyn AlternativeAssetServiceTrait + Send + Sync> = Arc::new(
        AlternativeAssetService::new(
            alternative_asset_repository.clone(),
            asset_repository.clone(),
            quote_service.clone(),
        )
        .with_event_sink(domain_event_sink.clone()),
    );

    // Connect sync service for broker data synchronization
    let platform_repository = Arc::new(PlatformRepository::new(pool.clone(), writer.clone()));
    let connect_sync_service: Arc<dyn BrokerSyncServiceTrait + Send + Sync> = Arc::new(
        BrokerSyncService::new(
            account_service.clone(),
            asset_service.clone(),
            activity_service.clone(),
            activity_repository.clone(),
            platform_repository,
            broker_sync_state_repository,
            import_run_repository,
            snapshot_repository.clone(),
        )
        .with_event_sink(domain_event_sink.clone())
        .with_snapshot_service(snapshot_service.clone())
        .with_quote_service(quote_service.clone()),
    );

    // Determine data root directory (parent of DB path)
    let data_root = data_root_path.to_string_lossy().to_string();

    // AI provider service - catalog is embedded at compile time
    let ai_catalog_json = include_str!("../../../crates/ai/src/ai_providers.json");
    let ai_provider_service: Arc<dyn AiProviderServiceTrait + Send + Sync> =
        Arc::new(AiProviderService::new(
            settings_repo.clone() as Arc<dyn SettingsRepositoryTrait>,
            secret_store.clone(),
            ai_catalog_json,
        )?);

    // AI chat repository for thread/message persistence
    let ai_chat_repository: Arc<dyn ChatRepositoryTrait + Send + Sync> =
        Arc::new(AiChatRepository::new(pool.clone(), writer.clone()));

    // Create the AI environment and chat service using the new wealthfolio-ai crate
    let ai_environment = Arc::new(ServerAiEnvironment::new(
        base_currency.clone(),
        account_service.clone(),
        activity_service.clone(),
        holdings_service.clone(),
        valuation_service.clone(),
        goal_service.clone(),
        settings_service.clone(),
        secret_store.clone(),
        ai_chat_repository,
        quote_service.clone(),
        allocation_service.clone(),
        performance_service.clone(),
        income_service.clone(),
    ));
    let ai_chat_service = Arc::new(ChatService::new(ai_environment.clone(), ChatConfig::default()));

    // Device enroll service for E2EE sync
    let cloud_api_url = crate::features::cloud_api_base_url().unwrap_or_default();
    let device_display_name = "Wealthfolio Server".to_string();
    let app_version = Some(env!("CARGO_PKG_VERSION").to_string());
    let device_enroll_service = Arc::new(DeviceEnrollService::new(
        secret_store.clone(),
        &cloud_api_url,
        device_display_name,
        app_version,
    ));

    // Health service for portfolio health diagnostics
    let health_dismissal_repository =
        Arc::new(HealthDismissalRepository::new(pool.clone(), writer.clone()));
    let health_service: Arc<dyn HealthServiceTrait + Send + Sync> =
        Arc::new(HealthService::new(health_dismissal_repository));

    let event_bus = EventBus::new(256);
    let device_sync_runtime = Arc::new(DeviceSyncRuntimeState::new());
    let token_lifecycle = Arc::new(TokenLifecycleState::new());

    // DFC-specific repositories for RBAC and Revolut integration
    let user_repository: Arc<dyn UserStore> = Arc::new(UserRepository::new(pool.clone()));
    let revolut_repository: Arc<dyn RevolutStore> = Arc::new(RevolutRepository::new(pool.clone()));

    // DFC Revolut OAuth config (optional - read from env vars)
    let revolut_oauth_config = RevolutOAuthConfig::from_env().map(Arc::new);
    if revolut_oauth_config.is_some() {
        tracing::info!("Revolut OAuth configured (sandbox={})", 
            revolut_oauth_config.as_ref().unwrap().sandbox);
    }

    // DFC SnapTrade config (optional - read from env vars)
    let snaptrade_config = SnapTradeConfig::from_env().map(Arc::new);
    if snaptrade_config.is_some() {
        tracing::info!("SnapTrade API configured");
    }

    // Domain event sink - Phase 2: Start the worker now that all services are ready
    domain_event_sink.start_worker(
        asset_service.clone(),
        connect_sync_service.clone(),
        event_bus.clone(),
        health_service.clone(),
        snapshot_service.clone(),
        quote_service.clone(),
        valuation_service.clone(),
        account_service.clone(),
        fx_service.clone(),
        secret_store.clone(),
        token_lifecycle.clone(),
    );

    let addon_service: Arc<dyn AddonServiceTrait + Send + Sync> = Arc::new(AddonService::new(
        &config.addons_root,
        &settings.instance_id,
    ));

    let auth_manager = config
        .auth
        .as_ref()
        .map(AuthManager::new)
        .transpose()?
        .map(Arc::new);
    let orus_auth_manager = config
        .orus_auth
        .as_ref()
        .map(OrusAuthManager::new)
        .transpose()?
        .map(Arc::new);

    Ok(Arc::new(AppState {
        domain_event_sink,
        account_service,
        settings_service,
        holdings_service,
        valuation_service,
        allocation_service,
        quote_service,
        base_currency,
        timezone,
        snapshot_service,
        snapshot_repository,
        valuation_repository,
        performance_service,
        income_service,
        goal_service,
        limits_service,
        fx_service: fx_service.clone(),
        activity_service,
        asset_service,
        taxonomy_service,
        net_worth_service,
        alternative_asset_service,
        addon_service,
        connect_sync_service,
        ai_provider_service,
        ai_chat_service,
        data_root,
        db_path,
        instance_id: settings.instance_id,
        secret_store,
        event_bus,
        auth: auth_manager,
        orus_auth: orus_auth_manager,
        device_enroll_service,
        app_sync_repository,
        device_sync_runtime,
        health_service,
        token_lifecycle,
        broker_snapshot_repository,
        debt_schedule_repository: None,
        rate_fixing_repository: None,
        mcp_key_repository: None,
        dca_repository: None,
        ai_environment,
        user_repository,
        revolut_repository,
        revolut_oauth_config,
        snaptrade_config,
    }))
}
