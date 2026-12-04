//! PostgreSQL persistence of the DCA programme (DFC-DCA-001): subscribers,
//! payments, pockets, monthly closings, the unit register, charges, internal
//! flows and the distribution log. The tables belong to the Orus schema, so
//! every action is written in SQL and exchanges JSON.

use std::str::FromStr;
use std::sync::Arc;

use chrono::{NaiveDate, Utc};
use diesel::prelude::*;
use diesel::sql_types::{Jsonb, Nullable};
use rust_decimal::Decimal;
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::db::{get_connection, DbPool};

mod planning;
mod portal;
pub use portal::DcaDocumentFile;
use wealthfolio_core::dca::{
    classify_payment, compute_closing, evaluate_alerts, first_of_month, month_end, previous_month,
    AlertParams, AlertSnapshot, ClosingFacts, ClosingInput, ClosingMethod, CutoffGroup, FlowFacts,
    PaymentFacts, PaymentInput, PreviousClosing, ReceivableFacts, SubscriberFacts, UnitAllocation,
    ValuationFacts,
};
use wealthfolio_core::errors::ValidationError;
use wealthfolio_core::{Error, Result};

/// Display name of a shareholder: compliance identity, else profile name, else email.
/// Expects `p` (profiles) and `c` (shareholder_compliance_info) in scope.
const NAME_SQL: &str =
    "COALESCE(NULLIF(trim(concat_ws(' ', c.first_name, c.last_name)), ''), p.full_name, p.email)";

const LATEST_PRICE_SQL: &str =
    "(SELECT share_value FROM dca_nav_monthly WHERE status = 'published' ORDER BY period DESC LIMIT 1)";

const CERTIFICATION_TYPES: [&str; 3] = ["hnw", "sophisticated", "existing_shareholder"];
const SUBSCRIBER_STATUSES: [&str; 5] = ["prospect", "certified", "active", "suspended", "exited"];
const COMMITMENT_STATUSES: [&str; 3] = ["active", "suspended", "terminated"];
const PAYMENT_STATUSES: [&str; 5] = ["expected", "cashed", "unmatched", "rejected", "refunded"];
const SOURCE_QUALITIES: [&str; 3] = ["primary_auditable", "primary_partial", "secondary"];
const RECEIVABLE_STATUSES: [&str; 4] = ["not_applicable", "open", "settled", "impaired"];

#[derive(QueryableByName)]
struct JsonRow {
    #[diesel(sql_type = Nullable<Jsonb>)]
    result: Option<Value>,
}

struct TxError(Error);

impl From<diesel::result::Error> for TxError {
    fn from(err: diesel::result::Error) -> Self {
        TxError(repo_err(err))
    }
}

fn repo_err(err: diesel::result::Error) -> Error {
    Error::Repository(err.to_string())
}

fn invalid(message: impl Into<String>) -> Error {
    Error::Validation(ValidationError::InvalidInput(message.into()))
}

fn transaction<T>(
    conn: &mut PgConnection,
    f: impl FnOnce(&mut PgConnection) -> Result<T>,
) -> Result<T> {
    conn.transaction::<T, TxError, _>(|c| f(c).map_err(TxError))
        .map_err(|TxError(e)| e)
}

/// Runs a statement taking its parameters as one JSONB (`$1`) and returning a
/// single `result` JSONB column.
fn fetch(conn: &mut PgConnection, sql: &str, params: &Value) -> Result<Option<Value>> {
    let rows: Vec<JsonRow> = diesel::sql_query(sql)
        .bind::<Jsonb, _>(params.clone())
        .load(conn)
        .map_err(repo_err)?;
    Ok(rows.into_iter().next().and_then(|row| row.result))
}

fn fetch_required(
    conn: &mut PgConnection,
    sql: &str,
    params: &Value,
    missing: &str,
) -> Result<Value> {
    fetch(conn, sql, params)?.ok_or_else(|| invalid(missing))
}

fn fetch_as<T: DeserializeOwned>(conn: &mut PgConnection, sql: &str, params: &Value) -> Result<T> {
    let value = fetch(conn, sql, params)?.unwrap_or(Value::Null);
    serde_json::from_value(value)
        .map_err(|e| Error::Repository(format!("Unexpected DCA data: {e}")))
}

fn execute(conn: &mut PgConnection, sql: &str, params: &Value) -> Result<usize> {
    diesel::sql_query(sql)
        .bind::<Jsonb, _>(params.clone())
        .execute(conn)
        .map_err(repo_err)
}

// ---------------------------------------------------------------------------
// Argument helpers
// ---------------------------------------------------------------------------

fn str_arg<'a>(args: &'a Value, field: &str) -> Option<&'a str> {
    args.get(field)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn required_str<'a>(args: &'a Value, field: &str) -> Result<&'a str> {
    str_arg(args, field).ok_or_else(|| invalid(format!("Missing {field}")))
}

fn parse_decimal(text: &str) -> Option<Decimal> {
    Decimal::from_str(text)
        .or_else(|_| Decimal::from_scientific(text))
        .ok()
}

fn dec_arg(args: &Value, field: &str) -> Result<Option<Decimal>> {
    match args.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => parse_decimal(&n.to_string())
            .map(Some)
            .ok_or_else(|| invalid(format!("{field} is not a number"))),
        Some(Value::String(s)) => parse_decimal(s.trim())
            .map(Some)
            .ok_or_else(|| invalid(format!("{field} is not a number"))),
        _ => Err(invalid(format!("{field} is not a number"))),
    }
}

fn required_dec(args: &Value, field: &str) -> Result<Decimal> {
    dec_arg(args, field)?.ok_or_else(|| invalid(format!("Missing {field}")))
}

fn date_arg(args: &Value, field: &str) -> Result<Option<NaiveDate>> {
    str_arg(args, field)
        .map(|s| {
            NaiveDate::parse_from_str(s, "%Y-%m-%d")
                .map_err(|_| invalid(format!("{field} must be YYYY-MM-DD")))
        })
        .transpose()
}

/// A closing month, given as `YYYY-MM` or any date of the month.
fn period_arg(args: &Value, field: &str) -> Result<Option<NaiveDate>> {
    str_arg(args, field)
        .map(|s| {
            let date = if s.len() == 7 {
                format!("{s}-01")
            } else {
                s.to_string()
            };
            NaiveDate::parse_from_str(&date, "%Y-%m-%d")
                .map(first_of_month)
                .map_err(|_| invalid(format!("{field} must be YYYY-MM or YYYY-MM-DD")))
        })
        .transpose()
}

fn required_period(args: &Value, field: &str) -> Result<NaiveDate> {
    period_arg(args, field)?.ok_or_else(|| invalid(format!("Missing {field}")))
}

fn enum_arg<'a>(args: &'a Value, field: &str, allowed: &[&str]) -> Result<Option<&'a str>> {
    match str_arg(args, field) {
        Some(value) if !allowed.contains(&value) => Err(invalid(format!(
            "{field} must be one of: {}",
            allowed.join(", ")
        ))),
        other => Ok(other),
    }
}

fn currency_arg(args: &Value, field: &str) -> Result<Option<String>> {
    match str_arg(args, field) {
        Some(c) if c.len() == 3 && c.chars().all(|ch| ch.is_ascii_alphabetic()) => {
            Ok(Some(c.to_ascii_uppercase()))
        }
        Some(_) => Err(invalid(format!(
            "{field} must be a 3-letter ISO currency code"
        ))),
        None => Ok(None),
    }
}

fn opt_text(value: Option<Decimal>) -> Value {
    value.map_or(Value::Null, |d| json!(d.to_string()))
}

/// Converts an amount to GBP: GBP as is, else the explicit GBP amount, else with the rate given.
fn to_gbp(
    amount: Decimal,
    currency: &str,
    amount_gbp: Option<Decimal>,
    fx_rate: Option<Decimal>,
) -> Option<Decimal> {
    if currency == "GBP" {
        Some(amount)
    } else {
        amount_gbp.or_else(|| fx_rate.map(|rate| amount * rate))
    }
}

fn actor(args: &Value, default_actor: &str) -> String {
    str_arg(args, "actor").unwrap_or(default_actor).to_string()
}

// ---------------------------------------------------------------------------
// Rows read back from SQL
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProgramParams {
    cutoff_day: u32,
    reconciliation_threshold_pct: String,
    receivable_threshold_closings: i64,
    transfer_cost_threshold_pct: String,
    annual_cost_budget_pct: String,
}

impl ProgramParams {
    fn alert_params(&self) -> AlertParams {
        let dec = |s: &str| parse_decimal(s).unwrap_or_default();
        AlertParams {
            cutoff_day: self.cutoff_day,
            reconciliation_threshold_pct: dec(&self.reconciliation_threshold_pct),
            receivable_threshold_closings: self.receivable_threshold_closings,
            transfer_cost_threshold_pct: dec(&self.transfer_cost_threshold_pct),
            annual_cost_budget_pct: dec(&self.annual_cost_budget_pct),
        }
    }
}

const PROGRAM_PARAMS_SQL: &str = "SELECT jsonb_build_object(
    'cutoffDay', cutoff_day,
    'reconciliationThresholdPct', reconciliation_threshold_pct::text,
    'receivableThresholdClosings', receivable_threshold_closings,
    'transferCostThresholdPct', transfer_cost_threshold_pct::text,
    'annualCostBudgetPct', annual_cost_budget_pct::text) AS result
    FROM dca_program ORDER BY created_at LIMIT 1";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClosingRow {
    status: String,
    price: Option<String>,
    nav: Option<String>,
    total_assets: Option<String>,
    accrued_fees: Option<String>,
    units_close: Option<String>,
    fx_eur_gbp: Option<String>,
    fx_usd_gbp: Option<String>,
    reconciliation_gap: Option<String>,
    anomaly_comment: Option<String>,
    controls: Option<Value>,
}

const CLOSING_ROW_SQL: &str = "SELECT jsonb_build_object(
    'status', status, 'price', share_value::text, 'nav', fund_nav::text,
    'totalAssets', total_assets_gbp::text, 'accruedFees', COALESCE(accrued_fees_gbp, 0)::text,
    'unitsClose', units_close::text, 'fxEurGbp', fx_eur_gbp::text, 'fxUsdGbp', fx_usd_gbp::text,
    'reconciliationGap', reconciliation_gap_gbp::text, 'anomalyComment', anomaly_comment,
    'controls', controls) AS result
    FROM dca_nav_monthly WHERE period = ($1->>'period')::date";

fn dec_opt(value: &Option<String>) -> Option<Decimal> {
    value.as_deref().and_then(parse_decimal)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PaymentRow {
    id: String,
    user_id: Option<String>,
    status: String,
    currency: String,
    amount: String,
    amount_gbp: Option<String>,
    cutoff_group: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ShareholderRow {
    certification_type: Option<String>,
    certification_expires_at: Option<NaiveDate>,
}

fn load_closing(conn: &mut PgConnection, period: NaiveDate) -> Result<Option<ClosingRow>> {
    fetch_as(conn, CLOSING_ROW_SQL, &json!({ "period": period }))
}

fn require_closing(conn: &mut PgConnection, period: NaiveDate) -> Result<ClosingRow> {
    load_closing(conn, period)?.ok_or_else(|| invalid(format!("No closing for {period}")))
}

fn ensure_closing_row(conn: &mut PgConnection, period: NaiveDate) -> Result<()> {
    execute(
        conn,
        "INSERT INTO dca_nav_monthly (period, status, closing_date)
         VALUES (($1->>'period')::date, 'draft', ($1->>'closingDate')::date)
         ON CONFLICT (period) DO NOTHING",
        &json!({ "period": period, "closingDate": month_end(period) }),
    )?;
    Ok(())
}

fn ensure_open_closing(conn: &mut PgConnection, period: NaiveDate) -> Result<ClosingRow> {
    ensure_closing_row(conn, period)?;
    let closing = require_closing(conn, period)?;
    match closing.status.as_str() {
        "published" => Err(invalid(format!(
            "Closing {period} is published and cannot be changed"
        ))),
        "validated" => Err(invalid(format!(
            "Closing {period} is validated: reset it to draft before changing its data"
        ))),
        _ => Ok(closing),
    }
}

fn load_shareholder(conn: &mut PgConnection, user_id: &str) -> Result<ShareholderRow> {
    fetch_as::<Option<ShareholderRow>>(
        conn,
        "SELECT jsonb_build_object('certificationType', c.certification_type,
                'certificationExpiresAt', c.certification_expires_at) AS result
         FROM profiles p LEFT JOIN shareholder_compliance_info c ON c.user_id = p.id
         WHERE p.id::text = $1->>'userId'",
        &json!({ "userId": user_id }),
    )?
    .ok_or_else(|| invalid(format!("No Orus shareholder with id {user_id}")))
}

fn certification_valid(row: &ShareholderRow, today: NaiveDate) -> bool {
    row.certification_type.is_some() && row.certification_expires_at.is_none_or(|d| d >= today)
}

fn period_payments(conn: &mut PgConnection, period: NaiveDate) -> Result<Vec<PaymentRow>> {
    fetch_as(
        conn,
        "SELECT COALESCE(jsonb_agg(jsonb_build_object('id', id, 'userId', user_id, 'status', status,
                'currency', currency, 'amount', received_amount::text, 'amountGbp', amount_gbp::text,
                'cutoffGroup', cutoff_group) ORDER BY value_date, created_at), '[]') AS result
         FROM dca_contributions
         WHERE period = ($1->>'period')::date AND status IN ('cashed', 'unmatched')",
        &json!({ "period": period }),
    )
}

fn missing_pockets(conn: &mut PgConnection, period: NaiveDate) -> Result<Vec<String>> {
    fetch_as(
        conn,
        "SELECT COALESCE(jsonb_agg(pk.code ORDER BY pk.sort_order), '[]') AS result
         FROM dca_pockets pk
         WHERE pk.in_operational_scope AND NOT EXISTS (
             SELECT 1 FROM dca_pocket_valuations v
             WHERE v.period = ($1->>'period')::date AND v.pocket_code = pk.code)",
        &json!({ "period": period }),
    )
}

fn valued_total(conn: &mut PgConnection, period: NaiveDate) -> Result<Option<Decimal>> {
    let total: Option<String> = fetch_as(
        conn,
        "SELECT to_jsonb(sum(v.value_gbp)::text) AS result
         FROM dca_pocket_valuations v JOIN dca_pockets pk ON pk.code = v.pocket_code
         WHERE pk.in_operational_scope AND v.period = ($1->>'period')::date",
        &json!({ "period": period }),
    )?;
    Ok(total.as_deref().and_then(parse_decimal))
}

fn stored_allocations(closing: &ClosingRow) -> Result<Vec<UnitAllocation>> {
    let allocations = closing
        .controls
        .as_ref()
        .and_then(|c| c.get("allocations"))
        .cloned()
        .ok_or_else(|| invalid("The closing has not been computed: run compute_closing first"))?;
    serde_json::from_value(allocations).map_err(|e| Error::Repository(e.to_string()))
}

/// The computed closing still matches its inputs: valuations and processed payments.
fn check_closing_inputs(
    conn: &mut PgConnection,
    period: NaiveDate,
    closing: &ClosingRow,
) -> Result<Vec<UnitAllocation>> {
    let allocations = stored_allocations(closing)?;
    let missing = missing_pockets(conn, period)?;
    if !missing.is_empty() {
        return Err(invalid(format!(
            "AL-11: pockets not valued: {}",
            missing.join(", ")
        )));
    }
    if valued_total(conn, period)? != dec_opt(&closing.total_assets) {
        return Err(invalid(
            "Pocket valuations changed since the computation: run compute_closing again",
        ));
    }
    let payments = period_payments(conn, period)?;
    let mut current: Vec<&str> = payments.iter().map(|p| p.id.as_str()).collect();
    let mut computed: Vec<&str> = allocations.iter().map(|a| a.payment_id.as_str()).collect();
    current.sort_unstable();
    computed.sort_unstable();
    if current != computed {
        return Err(invalid(
            "Payments of the period changed since the computation: run compute_closing again",
        ));
    }
    if let Some(p) = payments
        .iter()
        .find(|p| p.status == "unmatched" || p.user_id.is_none())
    {
        return Err(invalid(format!(
            "AL-02: payment {} ({} {}) is not matched to a subscriber",
            p.id, p.amount, p.currency
        )));
    }
    Ok(allocations)
}

// ---------------------------------------------------------------------------
// Repository
// ---------------------------------------------------------------------------

pub struct DcaRepository {
    pool: Arc<DbPool>,
}

impl DcaRepository {
    pub fn new(pool: Arc<DbPool>) -> Self {
        Self { pool }
    }

    fn conn(&self) -> Result<crate::db::DbConnection> {
        get_connection(&self.pool)
    }

    // ----- Reads -------------------------------------------------------------

    pub fn get_overview(&self) -> Result<Value> {
        let mut conn = self.conn()?;
        let sql = format!(
            "SELECT jsonb_build_object(
                'program', (SELECT to_jsonb(p) FROM dca_program p ORDER BY created_at LIMIT 1),
                'latestClosing', (SELECT to_jsonb(n) - 'controls' FROM dca_nav_monthly n
                                  WHERE status = 'published' ORDER BY period DESC LIMIT 1),
                'openClosing', (SELECT to_jsonb(n) - 'controls' FROM dca_nav_monthly n
                                WHERE status <> 'published' AND period > COALESCE((SELECT max(period)
                                      FROM dca_nav_monthly WHERE status = 'published'), '1900-01-01')
                                ORDER BY period LIMIT 1),
                'subscribersByStatus', (SELECT COALESCE(jsonb_object_agg(subscriber_status, n), '{{}}')
                                        FROM (SELECT subscriber_status, count(*) n FROM dca_subscriptions
                                              GROUP BY 1) s),
                'activeMonthlyCommitment', (SELECT COALESCE(sum(monthly_amount), 0) FROM dca_subscriptions
                                            WHERE status = 'active' AND subscriber_status = 'active'),
                'unitsOutstanding', (SELECT COALESCE(sum(units), 0) FROM dca_unit_ledger),
                'unattributedUnits', (SELECT COALESCE(sum(units), 0) FROM dca_unit_ledger WHERE user_id IS NULL),
                'latestPrice', {LATEST_PRICE_SQL},
                'unmatchedPayments', (SELECT count(*) FROM dca_contributions
                                      WHERE status = 'unmatched' OR (status = 'cashed' AND user_id IS NULL)),
                'openReceivables', (SELECT count(*) FROM dca_charges WHERE receivable_status = 'open')
            ) AS result"
        );
        Ok(fetch(&mut conn, &sql, &json!({}))?.unwrap_or(Value::Null))
    }

    pub fn find_shareholders(&self, args: &Value) -> Result<Value> {
        let mut conn = self.conn()?;
        let sql = format!(
            "SELECT COALESCE(jsonb_agg(x ORDER BY x.name), '[]') AS result FROM (
                SELECT p.id AS \"userId\", {NAME_SQL} AS name, p.email,
                       c.is_verified AS \"kycVerified\", c.certification_type AS \"certificationType\",
                       c.certification_expires_at AS \"certificationExpiresAt\",
                       EXISTS (SELECT 1 FROM shareholder_participations sp WHERE sp.user_id = p.id)
                           AS \"hasParticipation\",
                       s.subscriber_status AS \"dcaStatus\"
                FROM profiles p
                LEFT JOIN shareholder_compliance_info c ON c.user_id = p.id
                LEFT JOIN dca_subscriptions s ON s.user_id = p.id
                WHERE ($1->>'query') IS NULL
                   OR concat_ws(' ', p.full_name, p.email, c.first_name, c.last_name) ILIKE '%' || ($1->>'query') || '%'
                LIMIT 100) x"
        );
        Ok(
            fetch(&mut conn, &sql, &json!({ "query": str_arg(args, "query") }))?
                .unwrap_or(json!([])),
        )
    }

    pub fn list_subscribers(&self, args: &Value) -> Result<Value> {
        let status = enum_arg(args, "status", &SUBSCRIBER_STATUSES)?;
        let mut conn = self.conn()?;
        let sql = format!(
            "SELECT COALESCE(jsonb_agg(x ORDER BY x.name), '[]') AS result FROM (
                SELECT s.id, s.user_id AS \"userId\", {NAME_SQL} AS name, p.email,
                       s.subscriber_status AS \"subscriberStatus\", s.status AS \"commitmentStatus\",
                       s.monthly_amount AS \"monthlyAmount\", s.currency, s.payment_currency AS \"paymentCurrency\",
                       s.start_month AS \"startMonth\", s.end_month AS \"endMonth\", s.entry_date AS \"entryDate\",
                       s.bank_reference AS \"bankReference\", s.amount_history AS \"amountHistory\", s.notes,
                       c.is_verified AS \"kycVerified\", c.certification_type AS \"certificationType\",
                       c.certification_date AS \"certificationDate\",
                       c.certification_expires_at AS \"certificationExpiresAt\",
                       u.units, round(u.units * {LATEST_PRICE_SQL}, 2) AS \"valueGbp\",
                       k.paid_gbp AS \"paidGbp\", k.last_payment AS \"lastPaymentDate\"
                FROM dca_subscriptions s
                LEFT JOIN profiles p ON p.id = s.user_id
                LEFT JOIN shareholder_compliance_info c ON c.user_id = s.user_id
                LEFT JOIN LATERAL (SELECT COALESCE(sum(l.units), 0) AS units FROM dca_unit_ledger l
                                   WHERE l.user_id = s.user_id) u ON true
                LEFT JOIN LATERAL (SELECT COALESCE(sum(amount_gbp), 0) AS paid_gbp, max(value_date) AS last_payment
                                   FROM dca_contributions WHERE user_id = s.user_id AND status = 'cashed') k ON true
                WHERE ($1->>'status') IS NULL OR s.subscriber_status = $1->>'status') x"
        );
        Ok(fetch(&mut conn, &sql, &json!({ "status": status }))?.unwrap_or(json!([])))
    }

    pub fn list_payments(&self, args: &Value) -> Result<Value> {
        let params = json!({
            "period": period_arg(args, "period")?,
            "status": enum_arg(args, "status", &PAYMENT_STATUSES)?,
            "userId": str_arg(args, "userId"),
        });
        let mut conn = self.conn()?;
        let sql = format!(
            "SELECT COALESCE(jsonb_agg(x ORDER BY x.\"valueDate\" DESC NULLS LAST, x.\"createdAt\" DESC), '[]') AS result
             FROM (
                SELECT k.id, k.user_id AS \"userId\", {NAME_SQL} AS name, k.period,
                       k.value_date AS \"valueDate\", k.expected_amount AS \"expectedAmount\",
                       k.received_amount AS amount, k.currency, k.fx_rate AS \"fxRate\",
                       k.amount_gbp AS \"amountGbp\", k.cutoff_group AS \"cutoffGroup\",
                       k.price_period AS \"pricePeriod\", k.share_value_used AS price, k.fractions AS units,
                       k.status, k.bank_reference AS \"bankReference\",
                       k.receiving_account AS \"receivingAccount\", k.revolut_transaction_id AS \"externalId\",
                       k.notes, k.created_at AS \"createdAt\", n.status AS \"closingStatus\"
                FROM dca_contributions k
                LEFT JOIN profiles p ON p.id = k.user_id
                LEFT JOIN shareholder_compliance_info c ON c.user_id = k.user_id
                LEFT JOIN dca_nav_monthly n ON n.period = k.period
                WHERE (($1->>'period') IS NULL OR k.period = ($1->>'period')::date)
                  AND (($1->>'status') IS NULL OR k.status = $1->>'status')
                  AND (($1->>'userId') IS NULL OR k.user_id::text = $1->>'userId')) x"
        );
        Ok(fetch(&mut conn, &sql, &params)?.unwrap_or(json!([])))
    }

    pub fn list_closings(&self) -> Result<Value> {
        let mut conn = self.conn()?;
        let sql = "SELECT COALESCE(jsonb_agg(x ORDER BY x.period DESC), '[]') AS result FROM (
                SELECT n.period, n.closing_date AS \"closingDate\", n.status, n.method,
                       n.total_assets_gbp AS \"totalAssetsGbp\", n.accrued_fees_gbp AS \"accruedFeesGbp\",
                       n.fund_nav AS \"navGbp\", n.units_open AS \"unitsOpen\", n.units_close AS \"unitsClose\",
                       n.share_value AS price, n.fund_return_pct AS \"returnPct\", n.provisional,
                       n.document_reference AS \"documentReference\", n.locked_at AS \"publishedAt\",
                       n.validated_by AS \"validatedBy\", n.published_by AS \"publishedBy\",
                       (SELECT count(*) FROM dca_pocket_valuations v WHERE v.period = n.period) AS \"valuedPockets\"
                FROM dca_nav_monthly n
                WHERE n.status <> 'draft' OR n.share_value IS NOT NULL
                   OR EXISTS (SELECT 1 FROM dca_pocket_valuations v WHERE v.period = n.period)) x";
        Ok(fetch(&mut conn, sql, &json!({}))?.unwrap_or(json!([])))
    }

    pub fn get_closing(&self, args: &Value) -> Result<Value> {
        let period = required_period(args, "period")?;
        let mut conn = self.conn()?;
        let sql = "SELECT jsonb_build_object(
                'closing', to_jsonb(n),
                'valuations', (SELECT COALESCE(jsonb_agg(to_jsonb(v) || jsonb_build_object('label', pk.label,
                                      'inOperationalScope', pk.in_operational_scope) ORDER BY pk.sort_order), '[]')
                               FROM dca_pocket_valuations v JOIN dca_pockets pk ON pk.code = v.pocket_code
                               WHERE v.period = n.period),
                'missingPockets', (SELECT COALESCE(jsonb_agg(pk.code ORDER BY pk.sort_order), '[]')
                                   FROM dca_pockets pk WHERE pk.in_operational_scope AND NOT EXISTS (
                                       SELECT 1 FROM dca_pocket_valuations v
                                       WHERE v.period = n.period AND v.pocket_code = pk.code)),
                'payments', (SELECT COALESCE(jsonb_agg(to_jsonb(k) ORDER BY k.cutoff_group DESC, k.value_date), '[]')
                             FROM dca_contributions k WHERE k.period = n.period),
                'register', (SELECT COALESCE(jsonb_agg(to_jsonb(l) ORDER BY l.created_at), '[]')
                             FROM dca_unit_ledger l WHERE l.period = n.period),
                'charges', (SELECT COALESCE(jsonb_agg(to_jsonb(ch) ORDER BY ch.created_at), '[]')
                            FROM dca_charges ch WHERE ch.period = n.period),
                'internalFlows', (SELECT COALESCE(jsonb_agg(to_jsonb(f) ORDER BY f.created_at), '[]')
                                  FROM dca_internal_flows f WHERE f.period = n.period)
            ) AS result
            FROM dca_nav_monthly n WHERE n.period = ($1->>'period')::date";
        fetch_required(
            &mut conn,
            sql,
            &json!({ "period": period }),
            &format!("No closing for {period}"),
        )
    }

    pub fn get_register(&self, args: &Value) -> Result<Value> {
        let mut conn = self.conn()?;
        let sql = format!(
            "SELECT jsonb_build_object(
                'lines', (SELECT COALESCE(jsonb_agg(jsonb_build_object(
                              'id', l.id, 'period', l.period, 'userId', l.user_id, 'name', {NAME_SQL},
                              'paymentId', l.payment_id, 'direction', l.direction, 'amountGbp', l.amount_gbp,
                              'price', l.price, 'units', l.units, 'reversesId', l.reverses_id,
                              'reason', l.reason, 'createdAt', l.created_at, 'createdBy', l.created_by)
                              ORDER BY l.period, l.created_at), '[]')
                          FROM dca_unit_ledger l
                          LEFT JOIN profiles p ON p.id = l.user_id
                          LEFT JOIN shareholder_compliance_info c ON c.user_id = l.user_id
                          WHERE ($1->>'userId') IS NULL OR l.user_id::text = $1->>'userId'),
                'holders', (SELECT COALESCE(jsonb_agg(h ORDER BY h.units DESC), '[]') FROM (
                              SELECT l.user_id AS \"userId\", {NAME_SQL} AS name, sum(l.units) AS units,
                                     round(sum(l.units) * {LATEST_PRICE_SQL}, 2) AS \"valueGbp\"
                              FROM dca_unit_ledger l
                              LEFT JOIN profiles p ON p.id = l.user_id
                              LEFT JOIN shareholder_compliance_info c ON c.user_id = l.user_id
                              GROUP BY l.user_id, p.full_name, p.email, c.first_name, c.last_name) h),
                'totalUnits', (SELECT COALESCE(sum(units), 0) FROM dca_unit_ledger),
                'latestPublished', (SELECT jsonb_build_object('period', period, 'price', share_value,
                                           'unitsClose', units_close)
                                    FROM dca_nav_monthly WHERE status = 'published' ORDER BY period DESC LIMIT 1)
            ) AS result"
        );
        let mut register = fetch(
            &mut conn,
            &sql,
            &json!({ "userId": str_arg(args, "userId") }),
        )?
        .unwrap_or(Value::Null);
        // INV-3: the register adds up to the units of the latest published closing.
        let total = register["totalUnits"].to_string();
        let close = register["latestPublished"]["unitsClose"].to_string();
        if let (Some(total), Some(close)) = (parse_decimal(&total), parse_decimal(&close)) {
            register["inv3Gap"] = json!(total - close);
        }
        Ok(register)
    }

    pub fn list_charges(&self, args: &Value) -> Result<Value> {
        let mut conn = self.conn()?;
        let sql = "SELECT COALESCE(jsonb_agg(to_jsonb(ch) ORDER BY ch.period DESC, ch.created_at), '[]') AS result
            FROM dca_charges ch
            WHERE (($1->>'period') IS NULL OR ch.period = ($1->>'period')::date)
              AND (NOT COALESCE(($1->>'openReceivablesOnly')::boolean, false) OR ch.receivable_status = 'open')";
        let params = json!({
            "period": period_arg(args, "period")?,
            "openReceivablesOnly": args.get("openReceivablesOnly").and_then(Value::as_bool),
        });
        Ok(fetch(&mut conn, sql, &params)?.unwrap_or(json!([])))
    }

    pub fn list_internal_flows(&self, args: &Value) -> Result<Value> {
        let mut conn = self.conn()?;
        let sql = "SELECT COALESCE(jsonb_agg(to_jsonb(f) ORDER BY f.period DESC, f.created_at), '[]') AS result
            FROM dca_internal_flows f WHERE ($1->>'period') IS NULL OR f.period = ($1->>'period')::date";
        Ok(fetch(
            &mut conn,
            sql,
            &json!({ "period": period_arg(args, "period")? }),
        )?
        .unwrap_or(json!([])))
    }

    pub fn list_pockets(&self) -> Result<Value> {
        let mut conn = self.conn()?;
        let sql =
            "SELECT COALESCE(jsonb_agg(to_jsonb(pk) || jsonb_build_object('latestValuation', (
                    SELECT to_jsonb(v) FROM dca_pocket_valuations v WHERE v.pocket_code = pk.code
                    ORDER BY v.period DESC LIMIT 1)) ORDER BY pk.sort_order), '[]') AS result
            FROM dca_pockets pk";
        Ok(fetch(&mut conn, sql, &json!({}))?.unwrap_or(json!([])))
    }

    pub fn get_alerts(&self) -> Result<Value> {
        let mut conn = self.conn()?;
        let today = Utc::now().date_naive();
        let params: ProgramParams =
            fetch_as::<Option<ProgramParams>>(&mut conn, PROGRAM_PARAMS_SQL, &json!({}))?
                .ok_or_else(|| invalid("The DCA programme is not configured"))?;
        let facts: Value = fetch(
            &mut conn,
            &format!(
                "SELECT jsonb_build_object(
                'subscribers', (SELECT COALESCE(jsonb_agg(jsonb_build_object(
                        'userId', s.user_id, 'name', {NAME_SQL}, 'subscriberStatus', s.subscriber_status,
                        'commitmentStatus', s.status, 'certificationExpiresAt', c.certification_expires_at,
                        'paidThisMonth', EXISTS (SELECT 1 FROM dca_contributions k WHERE k.user_id = s.user_id
                            AND k.status = 'cashed'
                            AND date_trunc('month', k.value_date) = date_trunc('month', ($1->>'today')::date)))), '[]')
                    FROM dca_subscriptions s LEFT JOIN profiles p ON p.id = s.user_id
                    LEFT JOIN shareholder_compliance_info c ON c.user_id = s.user_id),
                'payments', (SELECT COALESCE(jsonb_agg(jsonb_build_object('id', id, 'status', status,
                        'hasSubscriber', user_id IS NOT NULL, 'amount', received_amount::text, 'currency', currency)), '[]')
                    FROM dca_contributions WHERE status IN ('cashed', 'unmatched')),
                'closings', (SELECT COALESCE(jsonb_agg(jsonb_build_object('period', period, 'status', status,
                        'totalAssets', total_assets_gbp::text, 'reconciliationGap', reconciliation_gap_gbp::text,
                        'anomalyComment', anomaly_comment)), '[]')
                    FROM dca_nav_monthly WHERE status <> 'draft' OR share_value IS NOT NULL),
                'valuations', (SELECT COALESCE(jsonb_agg(jsonb_build_object('period', n.period,
                        'missingPockets', (SELECT COALESCE(jsonb_agg(pk.code), '[]') FROM dca_pockets pk
                            WHERE pk.in_operational_scope AND NOT EXISTS (SELECT 1 FROM dca_pocket_valuations v
                                WHERE v.period = n.period AND v.pocket_code = pk.code)),
                        'secondaryPockets', (SELECT COALESCE(jsonb_agg(v.pocket_code), '[]') FROM dca_pocket_valuations v
                            WHERE v.period = n.period AND v.source_quality = 'secondary'))), '[]')
                    FROM dca_nav_monthly n WHERE n.status <> 'published'
                      AND (n.share_value IS NOT NULL OR EXISTS (SELECT 1 FROM dca_pocket_valuations v
                           WHERE v.period = n.period))),
                'openReceivables', (SELECT COALESCE(jsonb_agg(jsonb_build_object('id', id, 'label', label,
                        'openedPeriod', COALESCE(opened_period, period),
                        'hasDecision', COALESCE(trim(decision), '') <> '')), '[]')
                    FROM dca_charges WHERE receivable_status = 'open'),
                'flows', (SELECT COALESCE(jsonb_agg(jsonb_build_object('id', id,
                        'amountGbp', COALESCE(amount_gbp, 0)::text, 'feesGbp', fees_gbp::text,
                        'hasJustification', COALESCE(trim(justification), '') <> '')), '[]')
                    FROM dca_internal_flows),
                'annualCostsGbp', ((SELECT COALESCE(sum(amount_gbp), 0) FROM dca_charges
                        WHERE allocation = 'fund' AND period > ($1->>'today')::date - INTERVAL '12 months')
                    + (SELECT COALESCE(sum(fees_gbp), 0) FROM dca_internal_flows
                        WHERE period > ($1->>'today')::date - INTERVAL '12 months'))::text,
                'latestNav', (SELECT fund_nav::text FROM dca_nav_monthly WHERE status = 'published'
                              ORDER BY period DESC LIMIT 1),
                'unattributedUnits', (SELECT COALESCE(sum(units), 0)::text FROM dca_unit_ledger WHERE user_id IS NULL)
            ) AS result"
            ),
            &json!({ "today": today }),
        )?
        .unwrap_or(Value::Null);

        let parse =
            |field: &str| -> Result<Value> { Ok(facts.get(field).cloned().unwrap_or(json!([]))) };
        let decimal_field = |field: &str| {
            facts
                .get(field)
                .and_then(Value::as_str)
                .and_then(parse_decimal)
        };
        let from = |value: Value| -> Result<Vec<Value>> {
            serde_json::from_value(value).map_err(|e| Error::Repository(e.to_string()))
        };
        let decimal_of =
            |v: &Value, field: &str| v.get(field).and_then(Value::as_str).and_then(parse_decimal);
        let text_of =
            |v: &Value, field: &str| v.get(field).and_then(Value::as_str).map(str::to_string);
        let date_of = |v: &Value, field: &str| {
            v.get(field)
                .and_then(Value::as_str)
                .and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok())
        };
        let strings_of = |v: &Value, field: &str| -> Vec<String> {
            v.get(field)
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default()
        };

        let snapshot = AlertSnapshot {
            today,
            params: params.alert_params(),
            subscribers: from(parse("subscribers")?)?
                .iter()
                .map(|v| SubscriberFacts {
                    user_id: text_of(v, "userId").unwrap_or_default(),
                    name: text_of(v, "name").unwrap_or_default(),
                    subscriber_status: text_of(v, "subscriberStatus").unwrap_or_default(),
                    commitment_status: text_of(v, "commitmentStatus").unwrap_or_default(),
                    certification_expires_at: date_of(v, "certificationExpiresAt"),
                    paid_this_month: v["paidThisMonth"].as_bool().unwrap_or(false),
                })
                .collect(),
            payments: from(parse("payments")?)?
                .iter()
                .map(|v| PaymentFacts {
                    id: text_of(v, "id").unwrap_or_default(),
                    status: text_of(v, "status").unwrap_or_default(),
                    has_subscriber: v["hasSubscriber"].as_bool().unwrap_or(false),
                    amount: decimal_of(v, "amount").unwrap_or_default(),
                    currency: text_of(v, "currency").unwrap_or_default(),
                })
                .collect(),
            closings: from(parse("closings")?)?
                .iter()
                .filter_map(|v| {
                    Some(ClosingFacts {
                        period: date_of(v, "period")?,
                        status: text_of(v, "status").unwrap_or_default(),
                        total_assets: decimal_of(v, "totalAssets"),
                        reconciliation_gap: decimal_of(v, "reconciliationGap"),
                        anomaly_comment: text_of(v, "anomalyComment"),
                    })
                })
                .collect(),
            valuations: from(parse("valuations")?)?
                .iter()
                .filter_map(|v| {
                    Some(ValuationFacts {
                        period: date_of(v, "period")?,
                        missing_pockets: strings_of(v, "missingPockets"),
                        secondary_pockets: strings_of(v, "secondaryPockets"),
                    })
                })
                .collect(),
            open_receivables: from(parse("openReceivables")?)?
                .iter()
                .filter_map(|v| {
                    Some(ReceivableFacts {
                        id: text_of(v, "id")?,
                        label: text_of(v, "label").unwrap_or_default(),
                        opened_period: date_of(v, "openedPeriod")?,
                        has_decision: v["hasDecision"].as_bool().unwrap_or(false),
                    })
                })
                .collect(),
            flows: from(parse("flows")?)?
                .iter()
                .map(|v| FlowFacts {
                    id: text_of(v, "id").unwrap_or_default(),
                    amount_gbp: decimal_of(v, "amountGbp").unwrap_or_default(),
                    fees_gbp: decimal_of(v, "feesGbp").unwrap_or_default(),
                    has_justification: v["hasJustification"].as_bool().unwrap_or(false),
                })
                .collect(),
            annual_costs_gbp: decimal_field("annualCostsGbp").unwrap_or_default(),
            latest_nav: decimal_field("latestNav"),
            unattributed_units: decimal_field("unattributedUnits").unwrap_or_default(),
        };
        let alerts = evaluate_alerts(&snapshot);
        Ok(json!({
            "evaluatedOn": today,
            "alerts": alerts,
            "notImplemented": ["AL-10: G0 limits need DFC-PARAM-001"],
        }))
    }

    // ----- Programme and subscribers ------------------------------------------

    pub fn update_program(&self, args: &Value) -> Result<Value> {
        if let Some(day) = args.get("cutoffDay").and_then(Value::as_i64) {
            if !(1..=28).contains(&day) {
                return Err(invalid("cutoffDay must be between 1 and 28"));
            }
        }
        if let Some(limits) = args.get("g0Limits").filter(|v| !v.is_null()) {
            const KEYS: [&str; 5] = [
                "maxGrossLeverage",
                "maxGrossExposurePct",
                "concentrationSoftPct",
                "concentrationHardPct",
                "drawdownStopPct",
            ];
            let valid = limits.as_object().is_some_and(|m| {
                m.iter()
                    .all(|(k, v)| KEYS.contains(&k.as_str()) && v.is_number())
            });
            if !valid {
                return Err(invalid(format!(
                    "g0Limits must be an object of numbers among: {}",
                    KEYS.join(", ")
                )));
            }
        }
        let mut conn = self.conn()?;
        let sql = "UPDATE dca_program SET
                cutoff_day = COALESCE(($1->>'cutoffDay')::int, cutoff_day),
                management_fee_pct = COALESCE(($1->>'managementFeePct')::numeric, management_fee_pct),
                performance_fee_pct = COALESCE(($1->>'performanceFeePct')::numeric, performance_fee_pct),
                hurdle_rate_pct = COALESCE(($1->>'hurdleRatePct')::numeric, hurdle_rate_pct),
                min_monthly_amount = COALESCE(($1->>'minMonthlyAmount')::numeric, min_monthly_amount),
                restatement_threshold_pct = COALESCE(($1->>'restatementThresholdPct')::numeric, restatement_threshold_pct),
                reconciliation_threshold_pct = COALESCE(($1->>'reconciliationThresholdPct')::numeric, reconciliation_threshold_pct),
                receivable_threshold_closings = COALESCE(($1->>'receivableThresholdClosings')::int, receivable_threshold_closings),
                transfer_cost_threshold_pct = COALESCE(($1->>'transferCostThresholdPct')::numeric, transfer_cost_threshold_pct),
                annual_cost_budget_pct = COALESCE(($1->>'annualCostBudgetPct')::numeric, annual_cost_budget_pct),
                payment_reminder_days = COALESCE(($1->>'paymentReminderDays')::int, payment_reminder_days),
                lockup_years = COALESCE(($1->>'lockupYears')::int, lockup_years),
                conversion_ratio = COALESCE(($1->>'conversionRatio')::numeric, conversion_ratio),
                dilution_alert_threshold_pct = COALESCE(($1->>'dilutionAlertThresholdPct')::numeric,
                    dilution_alert_threshold_pct),
                destination_ticker = COALESCE($1->>'destinationTicker', destination_ticker),
                g0_limits = CASE WHEN jsonb_typeof($1->'g0Limits') = 'object'
                    THEN g0_limits || ($1->'g0Limits') ELSE g0_limits END,
                conversion_date = COALESCE(($1->>'conversionDate')::date, conversion_date),
                end_month = COALESCE(($1->>'endMonth')::date, end_month),
                status = COALESCE($1->>'status', status),
                notes = COALESCE($1->>'notes', notes)
            WHERE id = (SELECT id FROM dca_program ORDER BY created_at LIMIT 1)
            RETURNING to_jsonb(dca_program.*) AS result";
        fetch_required(&mut conn, sql, args, "The DCA programme is not configured")
    }

    /// Creates or updates the subscription of a shareholder, and their certification.
    pub fn upsert_subscriber(&self, args: &Value) -> Result<Value> {
        let user_id = required_str(args, "userId")?;
        let certification_type = enum_arg(args, "certificationType", &CERTIFICATION_TYPES)?;
        let subscriber_status = enum_arg(args, "subscriberStatus", &SUBSCRIBER_STATUSES)?;
        let commitment_status = enum_arg(args, "commitmentStatus", &COMMITMENT_STATUSES)?;
        let monthly_amount = dec_arg(args, "monthlyAmount")?;
        if monthly_amount.is_some_and(|a| a < Decimal::ZERO) {
            return Err(invalid("monthlyAmount cannot be negative"));
        }
        let params = json!({
            "userId": user_id,
            "certificationType": certification_type,
            "certificationDate": date_arg(args, "certificationDate")?,
            "certificationExpiresAt": date_arg(args, "certificationExpiresAt")?,
            "subscriberStatus": subscriber_status,
            "commitmentStatus": commitment_status,
            "monthlyAmount": opt_text(monthly_amount),
            "currency": currency_arg(args, "currency")?,
            "paymentCurrency": currency_arg(args, "paymentCurrency")?,
            "startMonth": period_arg(args, "startMonth")?,
            "endMonth": period_arg(args, "endMonth")?,
            "entryDate": date_arg(args, "entryDate")?,
            "bankReference": str_arg(args, "bankReference"),
            "notes": str_arg(args, "notes"),
            "today": Utc::now().date_naive(),
        });
        let today = Utc::now().date_naive();
        let mut conn = self.conn()?;
        transaction(&mut conn, |conn| {
            load_shareholder(conn, user_id)?;
            if params["certificationType"].is_string()
                || params["certificationDate"].is_string()
                || params["certificationExpiresAt"].is_string()
            {
                execute(
                    conn,
                    "INSERT INTO shareholder_compliance_info (user_id, certification_type, certification_date,
                         certification_expires_at)
                     VALUES (($1->>'userId')::uuid, $1->>'certificationType', ($1->>'certificationDate')::date,
                         ($1->>'certificationExpiresAt')::date)
                     ON CONFLICT (user_id) DO UPDATE SET
                         certification_type = COALESCE(EXCLUDED.certification_type, shareholder_compliance_info.certification_type),
                         certification_date = COALESCE(EXCLUDED.certification_date, shareholder_compliance_info.certification_date),
                         certification_expires_at = COALESCE(EXCLUDED.certification_expires_at,
                             shareholder_compliance_info.certification_expires_at)",
                    &params,
                )?;
            }
            let shareholder = load_shareholder(conn, user_id)?;
            let target_status: Option<String> = fetch_as(
                conn,
                "SELECT to_jsonb(COALESCE($1->>'subscriberStatus',
                     (SELECT subscriber_status FROM dca_subscriptions WHERE user_id::text = $1->>'userId'))) AS result",
                &params,
            )?;
            // BR-26 and BR-27: an active subscriber holds a valid certification.
            if target_status.as_deref() == Some("active")
                && !certification_valid(&shareholder, today)
            {
                return Err(invalid(
                    "BR-26: the subscriber needs a valid certification (hnw, sophisticated or \
                     existing_shareholder, not expired) before becoming active",
                ));
            }
            if target_status.as_deref() == Some("certified")
                && shareholder.certification_type.is_none()
            {
                return Err(invalid("A certified subscriber needs a certificationType"));
            }
            fetch_required(
                conn,
                "INSERT INTO dca_subscriptions AS s (user_id, monthly_amount, currency, payment_currency,
                     start_month, end_month, status, subscriber_status, entry_date, bank_reference, notes,
                     amount_history)
                 VALUES (($1->>'userId')::uuid, COALESCE(($1->>'monthlyAmount')::numeric, 0),
                     COALESCE($1->>'currency', 'GBP'), COALESCE($1->>'paymentCurrency', 'GBP'),
                     COALESCE(($1->>'startMonth')::date, date_trunc('month', ($1->>'today')::date)::date),
                     ($1->>'endMonth')::date, COALESCE($1->>'commitmentStatus', 'active'),
                     COALESCE($1->>'subscriberStatus', 'prospect'), ($1->>'entryDate')::date,
                     $1->>'bankReference', $1->>'notes',
                     CASE WHEN $1->>'monthlyAmount' IS NULL THEN '[]'::jsonb
                          ELSE jsonb_build_array(jsonb_build_object('date', $1->>'today',
                               'amount', ($1->>'monthlyAmount')::numeric)) END)
                 ON CONFLICT (user_id) DO UPDATE SET
                     monthly_amount = COALESCE(($1->>'monthlyAmount')::numeric, s.monthly_amount),
                     currency = COALESCE($1->>'currency', s.currency),
                     payment_currency = COALESCE($1->>'paymentCurrency', s.payment_currency),
                     start_month = COALESCE(($1->>'startMonth')::date, s.start_month),
                     end_month = COALESCE(($1->>'endMonth')::date, s.end_month),
                     status = COALESCE($1->>'commitmentStatus', s.status),
                     subscriber_status = COALESCE($1->>'subscriberStatus', s.subscriber_status),
                     entry_date = COALESCE(($1->>'entryDate')::date, s.entry_date,
                         CASE WHEN $1->>'subscriberStatus' = 'active' THEN ($1->>'today')::date END),
                     bank_reference = COALESCE($1->>'bankReference', s.bank_reference),
                     notes = COALESCE($1->>'notes', s.notes),
                     amount_history = CASE
                         WHEN ($1->>'monthlyAmount')::numeric IS DISTINCT FROM s.monthly_amount
                              AND $1->>'monthlyAmount' IS NOT NULL
                         THEN s.amount_history || jsonb_build_array(jsonb_build_object('date', $1->>'today',
                              'from', s.monthly_amount, 'amount', ($1->>'monthlyAmount')::numeric))
                         ELSE s.amount_history END
                 RETURNING to_jsonb(s.*) AS result",
                &params,
                "The subscription could not be saved",
            )
        })
    }

    // ----- Payments -------------------------------------------------------------

    fn cutoff_day(conn: &mut PgConnection) -> Result<u32> {
        let params: ProgramParams =
            fetch_as::<Option<ProgramParams>>(conn, PROGRAM_PARAMS_SQL, &json!({}))?
                .ok_or_else(|| invalid("The DCA programme is not configured"))?;
        Ok(params.cutoff_day)
    }

    /// Records a payment. With a value date it is assigned to its closing and
    /// cut-off group (BR-09); without a subscriber a cashed payment is unmatched.
    pub fn record_payment(&self, args: &Value) -> Result<Value> {
        let amount = required_dec(args, "amount")?;
        if amount <= Decimal::ZERO {
            return Err(invalid("amount must be positive"));
        }
        let currency = currency_arg(args, "currency")?.unwrap_or_else(|| "GBP".to_string());
        let value_date = date_arg(args, "valueDate")?;
        let user_id = str_arg(args, "userId");
        let mut status = enum_arg(args, "status", &PAYMENT_STATUSES)?
            .unwrap_or(if value_date.is_some() {
                "cashed"
            } else {
                "expected"
            })
            .to_string();
        if status == "cashed" && user_id.is_none() {
            status = "unmatched".to_string();
        }
        if status == "unmatched" && user_id.is_some() {
            status = "cashed".to_string();
        }
        if matches!(status.as_str(), "cashed" | "unmatched") && value_date.is_none() {
            return Err(invalid("A cashed payment needs its valueDate"));
        }
        let fx_rate = dec_arg(args, "fxRate")?;
        let amount_gbp = to_gbp(amount, &currency, dec_arg(args, "amountGbp")?, fx_rate);

        let mut conn = self.conn()?;
        transaction(&mut conn, |conn| {
            if let Some(user_id) = user_id {
                load_shareholder(conn, user_id)?;
            }
            let (period, group, price_period) = match value_date {
                Some(date) => {
                    let (period, group) = classify_payment(date, Self::cutoff_day(conn)?);
                    (
                        Some(period),
                        Some(group.as_str()),
                        Some(first_of_month(date)),
                    )
                }
                None => (period_arg(args, "period")?, None, None),
            };
            let period = period.ok_or_else(|| invalid("An expected payment needs its period"))?;
            if matches!(status.as_str(), "cashed" | "unmatched") {
                ensure_open_closing(conn, period)?;
            }
            fetch_required(
                conn,
                "INSERT INTO dca_contributions (user_id, period, expected_amount, received_amount, currency,
                     value_date, fx_rate, amount_gbp, cutoff_group, price_period, status, bank_reference,
                     receiving_account, revolut_transaction_id, notes, matched_at)
                 VALUES (($1->>'userId')::uuid, ($1->>'period')::date,
                     COALESCE(($1->>'expectedAmount')::numeric, 0),
                     CASE WHEN $1->>'status' IN ('cashed', 'unmatched', 'refunded') THEN ($1->>'amount')::numeric
                          ELSE 0 END,
                     $1->>'currency', ($1->>'valueDate')::date, ($1->>'fxRate')::numeric,
                     ($1->>'amountGbp')::numeric, $1->>'cutoffGroup', ($1->>'pricePeriod')::date, $1->>'status',
                     $1->>'bankReference', $1->>'receivingAccount', $1->>'externalId', $1->>'notes',
                     CASE WHEN $1->>'userId' IS NOT NULL AND $1->>'status' = 'cashed' THEN now() END)
                 RETURNING to_jsonb(dca_contributions.*) AS result",
                &json!({
                    "userId": user_id,
                    "period": period,
                    "expectedAmount": opt_text(dec_arg(args, "expectedAmount")?.or(
                        (status == "expected").then_some(amount))),
                    "amount": amount.to_string(),
                    "currency": currency,
                    "valueDate": value_date,
                    "fxRate": opt_text(fx_rate),
                    "amountGbp": opt_text(amount_gbp),
                    "cutoffGroup": group,
                    "pricePeriod": price_period,
                    "status": status,
                    "bankReference": str_arg(args, "bankReference"),
                    "receivingAccount": str_arg(args, "receivingAccount"),
                    "externalId": str_arg(args, "externalId"),
                    "notes": str_arg(args, "notes"),
                }),
                "The payment could not be recorded",
            )
        })
    }

    /// Changes a payment. Once its closing is published only its subscriber can
    /// still be set, which also attributes the units it bought.
    pub fn update_payment(&self, args: &Value, default_actor: &str) -> Result<Value> {
        let id = required_str(args, "paymentId")?;
        let mut conn = self.conn()?;
        let current: Value = fetch_required(
            &mut conn,
            "SELECT to_jsonb(k) || jsonb_build_object('closingStatus', n.status,
                    'hasUnits', EXISTS (SELECT 1 FROM dca_unit_ledger l WHERE l.payment_id = k.id)) AS result
             FROM dca_contributions k LEFT JOIN dca_nav_monthly n ON n.period = k.period
             WHERE k.id::text = $1->>'id'",
            &json!({ "id": id }),
            &format!("No payment {id}"),
        )?;
        let locked = current["closingStatus"] == "published" || current["hasUnits"] == true;
        let changes_other_than_user = args
            .as_object()
            .map(|o| {
                o.keys()
                    .any(|k| !matches!(k.as_str(), "paymentId" | "userId" | "actor"))
            })
            .unwrap_or(false);
        if locked {
            if changes_other_than_user {
                return Err(invalid(
                    "The closing of this payment is published: only its subscriber (userId) can still be set",
                ));
            }
            let user_id = required_str(args, "userId")?;
            drop(conn);
            return self.attribute_units(
                &json!({ "paymentId": id, "userId": user_id, "actor": actor(args, default_actor) }),
            );
        }

        let user_id = str_arg(args, "userId").or_else(|| current["user_id"].as_str());
        let value_date = date_arg(args, "valueDate")?.or_else(|| {
            current["value_date"]
                .as_str()
                .and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok())
        });
        let currency = currency_arg(args, "currency")?
            .or_else(|| current["currency"].as_str().map(str::to_string))
            .unwrap_or_else(|| "GBP".to_string());
        let amount = match dec_arg(args, "amount")? {
            Some(a) => a,
            None => parse_decimal(&current["received_amount"].to_string()).unwrap_or_default(),
        };
        let fx_rate =
            dec_arg(args, "fxRate")?.or_else(|| parse_decimal(&current["fx_rate"].to_string()));
        let explicit_gbp = dec_arg(args, "amountGbp")?;
        let amount_gbp = if explicit_gbp.is_some()
            || args.get("fxRate").is_some()
            || args.get("amount").is_some()
            || args.get("currency").is_some()
        {
            to_gbp(amount, &currency, explicit_gbp, fx_rate)
        } else {
            parse_decimal(&current["amount_gbp"].to_string())
        };
        let mut status = enum_arg(args, "status", &PAYMENT_STATUSES)?
            .or_else(|| current["status"].as_str())
            .unwrap_or("expected")
            .to_string();
        if status == "expected" && args.get("valueDate").is_some() {
            status = "cashed".to_string();
        }
        if status == "cashed" && user_id.is_none() {
            status = "unmatched".to_string();
        }
        if status == "unmatched" && user_id.is_some() {
            status = "cashed".to_string();
        }
        if matches!(status.as_str(), "cashed" | "unmatched") && value_date.is_none() {
            return Err(invalid("A cashed payment needs its valueDate"));
        }

        transaction(&mut conn, |conn| {
            if let Some(user_id) = user_id {
                load_shareholder(conn, user_id)?;
            }
            let old_period = current["period"]
                .as_str()
                .and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok());
            let (period, group, price_period) = match value_date {
                Some(date) => {
                    let (period, group) = classify_payment(date, Self::cutoff_day(conn)?);
                    (
                        Some(period),
                        Some(group.as_str()),
                        Some(first_of_month(date)),
                    )
                }
                None => (period_arg(args, "period")?.or(old_period), None, None),
            };
            let period = period.ok_or_else(|| invalid("The payment needs a period"))?;
            if let Some(old) = old_period {
                ensure_open_closing(conn, old)?;
            }
            ensure_open_closing(conn, period)?;
            fetch_required(
                conn,
                "UPDATE dca_contributions SET
                     user_id = ($1->>'userId')::uuid, period = ($1->>'period')::date,
                     value_date = ($1->>'valueDate')::date, currency = $1->>'currency',
                     received_amount = ($1->>'amount')::numeric, fx_rate = ($1->>'fxRate')::numeric,
                     amount_gbp = ($1->>'amountGbp')::numeric, cutoff_group = $1->>'cutoffGroup',
                     price_period = ($1->>'pricePeriod')::date, status = $1->>'status',
                     expected_amount = COALESCE(($1->>'expectedAmount')::numeric, expected_amount),
                     bank_reference = COALESCE($1->>'bankReference', bank_reference),
                     receiving_account = COALESCE($1->>'receivingAccount', receiving_account),
                     revolut_transaction_id = COALESCE($1->>'externalId', revolut_transaction_id),
                     notes = COALESCE($1->>'notes', notes),
                     matched_at = CASE WHEN $1->>'status' = 'cashed' THEN COALESCE(matched_at, now()) END
                 WHERE id::text = $1->>'id'
                 RETURNING to_jsonb(dca_contributions.*) AS result",
                &json!({
                    "id": id,
                    "userId": user_id,
                    "period": period,
                    "valueDate": value_date,
                    "currency": currency,
                    "amount": amount.to_string(),
                    "fxRate": opt_text(fx_rate),
                    "amountGbp": opt_text(amount_gbp),
                    "cutoffGroup": group,
                    "pricePeriod": price_period,
                    "status": status,
                    "expectedAmount": opt_text(dec_arg(args, "expectedAmount")?),
                    "bankReference": str_arg(args, "bankReference"),
                    "receivingAccount": str_arg(args, "receivingAccount"),
                    "externalId": str_arg(args, "externalId"),
                    "notes": str_arg(args, "notes"),
                }),
                &format!("No payment {id}"),
            )
        })
    }

    // ----- Pockets and valuations -------------------------------------------------

    pub fn upsert_pocket(&self, args: &Value) -> Result<Value> {
        let code = required_str(args, "code")?;
        enum_arg(args, "sourceQuality", &SOURCE_QUALITIES)?;
        currency_arg(args, "nativeCurrency")?;
        let mut conn = self.conn()?;
        let sql = "INSERT INTO dca_pockets AS pk (code, label, native_currency, valuation_source, source_quality,
                in_operational_scope, account_ids, sort_order)
            VALUES ($1->>'code', COALESCE($1->>'label', $1->>'code'), COALESCE(upper($1->>'nativeCurrency'), 'GBP'),
                $1->>'valuationSource', COALESCE($1->>'sourceQuality', 'secondary'),
                COALESCE(($1->>'inOperationalScope')::boolean, true),
                ARRAY(SELECT jsonb_array_elements_text(COALESCE($1->'accountIds', '[]'))),
                COALESCE(($1->>'sortOrder')::int, (SELECT COALESCE(max(sort_order), 0) + 1 FROM dca_pockets)))
            ON CONFLICT (code) DO UPDATE SET
                label = COALESCE($1->>'label', pk.label),
                native_currency = COALESCE(upper($1->>'nativeCurrency'), pk.native_currency),
                valuation_source = COALESCE($1->>'valuationSource', pk.valuation_source),
                source_quality = COALESCE($1->>'sourceQuality', pk.source_quality),
                in_operational_scope = COALESCE(($1->>'inOperationalScope')::boolean, pk.in_operational_scope),
                account_ids = CASE WHEN $1 ? 'accountIds'
                    THEN ARRAY(SELECT jsonb_array_elements_text($1->'accountIds')) ELSE pk.account_ids END,
                sort_order = COALESCE(($1->>'sortOrder')::int, pk.sort_order)
            RETURNING to_jsonb(pk.*) AS result";
        let mut params = args.clone();
        params["code"] = json!(code);
        fetch_required(&mut conn, sql, &params, "The pocket could not be saved")
    }

    /// Values a pocket at a closing (INV-2). The GBP value is given, or derived
    /// from the native amount and its rate.
    pub fn set_pocket_valuation(&self, args: &Value) -> Result<Value> {
        let period = required_period(args, "period")?;
        let pocket = required_str(args, "pocketCode")?;
        let quality = enum_arg(args, "sourceQuality", &SOURCE_QUALITIES)?;
        let native_amount = dec_arg(args, "nativeAmount")?;
        let fx_rate = dec_arg(args, "fxRate")?;
        let mut conn = self.conn()?;
        transaction(&mut conn, |conn| {
            let native_currency: Option<String> = fetch_as(
                conn,
                "SELECT to_jsonb(native_currency) AS result FROM dca_pockets WHERE code = $1->>'code'",
                &json!({ "code": pocket }),
            )?;
            let native_currency =
                native_currency.ok_or_else(|| invalid(format!("Unknown pocket {pocket}")))?;
            let value_gbp = match dec_arg(args, "valueGbp")? {
                Some(v) => v,
                None => native_amount
                    .and_then(|a| to_gbp(a, &native_currency, None, fx_rate))
                    .ok_or_else(|| invalid("Give valueGbp, or nativeAmount with its fxRate"))?,
            };
            ensure_open_closing(conn, period)?;
            fetch_required(
                conn,
                "INSERT INTO dca_pocket_valuations AS v (period, pocket_code, native_amount, fx_rate, value_gbp,
                     quote_date, source, source_quality, limit_comment)
                 VALUES (($1->>'period')::date, $1->>'pocketCode', ($1->>'nativeAmount')::numeric,
                     ($1->>'fxRate')::numeric, ($1->>'valueGbp')::numeric, ($1->>'quoteDate')::date, $1->>'source',
                     COALESCE($1->>'sourceQuality', (SELECT source_quality FROM dca_pockets WHERE code = $1->>'pocketCode')),
                     $1->>'limitComment')
                 ON CONFLICT (period, pocket_code) DO UPDATE SET
                     native_amount = EXCLUDED.native_amount, fx_rate = EXCLUDED.fx_rate,
                     value_gbp = EXCLUDED.value_gbp, quote_date = EXCLUDED.quote_date,
                     source = COALESCE(EXCLUDED.source, v.source), source_quality = EXCLUDED.source_quality,
                     limit_comment = COALESCE(EXCLUDED.limit_comment, v.limit_comment)
                 RETURNING to_jsonb(v.*) AS result",
                &json!({
                    "period": period,
                    "pocketCode": pocket,
                    "nativeAmount": opt_text(native_amount),
                    "fxRate": opt_text(fx_rate),
                    "valueGbp": value_gbp.to_string(),
                    "quoteDate": date_arg(args, "quoteDate")?.unwrap_or(month_end(period)),
                    "source": str_arg(args, "source"),
                    "sourceQuality": quality,
                    "limitComment": str_arg(args, "limitComment"),
                }),
                "The valuation could not be saved",
            )
        })
    }

    // ----- Charges and internal flows ---------------------------------------------

    pub fn record_charge(&self, args: &Value, default_actor: &str) -> Result<Value> {
        let period = required_period(args, "period")?;
        let label = required_str(args, "label")?;
        let amount = required_dec(args, "amount")?;
        let currency = currency_arg(args, "currency")?.unwrap_or_else(|| "GBP".to_string());
        let allocation = enum_arg(args, "allocation", &["fund", "reinvoiced"])?.unwrap_or("fund");
        let amount_gbp = to_gbp(
            amount,
            &currency,
            dec_arg(args, "amountGbp")?,
            dec_arg(args, "fxRate")?,
        );
        let receivable_status = enum_arg(args, "receivableStatus", &RECEIVABLE_STATUSES)?
            .unwrap_or(if allocation == "reinvoiced" {
                "open"
            } else {
                "not_applicable"
            });
        let receivable_gbp = dec_arg(args, "receivableGbp")?.or_else(|| {
            (receivable_status == "open")
                .then_some(amount_gbp)
                .flatten()
        });
        let mut conn = self.conn()?;
        let sql = "INSERT INTO dca_charges (period, charge_date, label, category, amount, currency, amount_gbp,
                allocation, counterparty, related_party, receivable_status, receivable_gbp, opened_period,
                decision, notes, created_by)
            VALUES (($1->>'period')::date, ($1->>'chargeDate')::date, $1->>'label', $1->>'category',
                ($1->>'amount')::numeric, $1->>'currency', ($1->>'amountGbp')::numeric, $1->>'allocation',
                $1->>'counterparty', COALESCE(($1->>'relatedParty')::boolean, false), $1->>'receivableStatus',
                ($1->>'receivableGbp')::numeric,
                CASE WHEN $1->>'receivableStatus' = 'open' THEN ($1->>'period')::date END,
                $1->>'decision', $1->>'notes', $1->>'actor')
            RETURNING to_jsonb(dca_charges.*) AS result";
        let params = json!({
            "period": period,
            "chargeDate": date_arg(args, "chargeDate")?,
            "label": label,
            "category": str_arg(args, "category"),
            "amount": amount.to_string(),
            "currency": currency,
            "amountGbp": opt_text(amount_gbp),
            "allocation": allocation,
            "counterparty": str_arg(args, "counterparty"),
            "relatedParty": args.get("relatedParty").and_then(Value::as_bool),
            "receivableStatus": receivable_status,
            "receivableGbp": opt_text(receivable_gbp),
            "decision": str_arg(args, "decision"),
            "notes": str_arg(args, "notes"),
            "actor": actor(args, default_actor),
        });
        fetch_required(&mut conn, sql, &params, "The charge could not be recorded")
    }

    pub fn update_charge(&self, args: &Value) -> Result<Value> {
        let id = required_str(args, "chargeId")?;
        let params = json!({
            "id": id,
            "receivableStatus": enum_arg(args, "receivableStatus", &RECEIVABLE_STATUSES)?,
            "receivableGbp": opt_text(dec_arg(args, "receivableGbp")?),
            "amountGbp": opt_text(dec_arg(args, "amountGbp")?),
            "chargeDate": date_arg(args, "chargeDate")?,
            "label": str_arg(args, "label"),
            "category": str_arg(args, "category"),
            "counterparty": str_arg(args, "counterparty"),
            "decision": str_arg(args, "decision"),
            "notes": str_arg(args, "notes"),
        });
        let mut conn = self.conn()?;
        let sql = "UPDATE dca_charges SET
                receivable_status = COALESCE($1->>'receivableStatus', receivable_status),
                receivable_gbp = COALESCE(($1->>'receivableGbp')::numeric, receivable_gbp),
                opened_period = CASE WHEN $1->>'receivableStatus' = 'open' THEN COALESCE(opened_period, period)
                                     ELSE opened_period END,
                amount_gbp = COALESCE(($1->>'amountGbp')::numeric, amount_gbp),
                charge_date = COALESCE(($1->>'chargeDate')::date, charge_date),
                label = COALESCE($1->>'label', label),
                category = COALESCE($1->>'category', category),
                counterparty = COALESCE($1->>'counterparty', counterparty),
                decision = COALESCE($1->>'decision', decision),
                notes = COALESCE($1->>'notes', notes)
            WHERE id::text = $1->>'id'
            RETURNING to_jsonb(dca_charges.*) AS result";
        fetch_required(&mut conn, sql, &params, &format!("No charge {id}"))
    }

    /// Records a transfer between pockets (BR-19). Returns AL-07 when its cost
    /// exceeds the threshold without justification.
    pub fn record_internal_flow(&self, args: &Value, default_actor: &str) -> Result<Value> {
        let period = required_period(args, "period")?;
        let from = required_str(args, "fromPocket")?;
        let to = required_str(args, "toPocket")?;
        if from == to {
            return Err(invalid("fromPocket and toPocket must differ"));
        }
        let amount = required_dec(args, "amount")?;
        let currency = currency_arg(args, "currency")?.unwrap_or_else(|| "GBP".to_string());
        let fx_rate = dec_arg(args, "fxRate")?;
        let amount_gbp = to_gbp(amount, &currency, dec_arg(args, "amountGbp")?, fx_rate);
        let fees = dec_arg(args, "fees")?.unwrap_or_default();
        let fees_currency = currency_arg(args, "feesCurrency")?.unwrap_or_else(|| currency.clone());
        let fees_gbp = to_gbp(
            fees,
            &fees_currency,
            dec_arg(args, "feesGbp")?,
            dec_arg(args, "feesFxRate")?,
        )
        .or_else(|| {
            (fees_currency == currency)
                .then(|| fx_rate.map(|r| fees * r))
                .flatten()
        })
        .or_else(|| fees.is_zero().then_some(Decimal::ZERO))
        .ok_or_else(|| invalid("Give feesGbp or feesFxRate to convert the fees"))?;
        let mut conn = self.conn()?;
        let sql = "INSERT INTO dca_internal_flows (period, flow_date, from_pocket, to_pocket, amount, currency, fx_rate,
                amount_gbp, fees, fees_currency, fees_gbp, justification, notes, created_by)
            VALUES (($1->>'period')::date, ($1->>'flowDate')::date, $1->>'fromPocket', $1->>'toPocket',
                ($1->>'amount')::numeric, $1->>'currency', ($1->>'fxRate')::numeric, ($1->>'amountGbp')::numeric,
                ($1->>'fees')::numeric, $1->>'feesCurrency', ($1->>'feesGbp')::numeric, $1->>'justification',
                $1->>'notes', $1->>'actor')
            RETURNING to_jsonb(dca_internal_flows.*) AS result";
        let params = json!({
            "period": period,
            "flowDate": date_arg(args, "flowDate")?,
            "fromPocket": from,
            "toPocket": to,
            "amount": amount.to_string(),
            "currency": currency,
            "fxRate": opt_text(fx_rate),
            "amountGbp": opt_text(amount_gbp),
            "fees": fees.to_string(),
            "feesCurrency": fees_currency,
            "feesGbp": fees_gbp.to_string(),
            "justification": str_arg(args, "justification"),
            "notes": str_arg(args, "notes"),
            "actor": actor(args, default_actor),
        });
        let flow = fetch_required(&mut conn, sql, &params, "The flow could not be recorded")?;
        let threshold: Option<String> = fetch_as(
            &mut conn,
            "SELECT to_jsonb(transfer_cost_threshold_pct::text) AS result FROM dca_program ORDER BY created_at LIMIT 1",
            &json!({}),
        )?;
        let over_threshold = match (amount_gbp, threshold.as_deref().and_then(parse_decimal)) {
            (Some(gbp), Some(limit)) if gbp > Decimal::ZERO => {
                fees_gbp * Decimal::ONE_HUNDRED / gbp > limit
            }
            _ => false,
        };
        let warning = (over_threshold && str_arg(args, "justification").is_none())
            .then_some("AL-07: transfer cost above the threshold, record a justification with update_internal_flow");
        Ok(json!({ "flow": flow, "warning": warning }))
    }

    pub fn update_internal_flow(&self, args: &Value) -> Result<Value> {
        let id = required_str(args, "flowId")?;
        let mut conn = self.conn()?;
        let sql = "UPDATE dca_internal_flows SET
                justification = COALESCE($1->>'justification', justification),
                flow_date = COALESCE(($1->>'flowDate')::date, flow_date),
                notes = COALESCE($1->>'notes', notes)
            WHERE id::text = $1->>'id'
            RETURNING to_jsonb(dca_internal_flows.*) AS result";
        let params = json!({
            "id": id,
            "justification": str_arg(args, "justification"),
            "flowDate": date_arg(args, "flowDate")?,
            "notes": str_arg(args, "notes"),
        });
        fetch_required(&mut conn, sql, &params, &format!("No internal flow {id}"))
    }

    // ----- Closings ------------------------------------------------------------------

    /// Computes a closing as a draft from its pocket valuations and payments
    /// (BR-10 to BR-13). Nothing is published.
    pub fn compute_closing(&self, args: &Value) -> Result<Value> {
        let period = required_period(args, "period")?;
        let method = match str_arg(args, "method") {
            Some(m) => ClosingMethod::parse(m)
                .ok_or_else(|| invalid("method must be v2_capital or v1_liability"))?,
            None => ClosingMethod::V2Capital,
        };
        let mut conn = self.conn()?;
        transaction(&mut conn, |conn| {
            let closing = ensure_open_closing(conn, period)?;
            let previous_period = previous_month(period);
            let previous = load_closing(conn, previous_period)?
                .filter(|p| p.status == "published")
                .ok_or_else(|| {
                    invalid(format!(
                        "The previous closing {previous_period} must be published first"
                    ))
                })?;

            let missing = missing_pockets(conn, period)?;
            if !missing.is_empty() {
                return Err(invalid(format!(
                    "AL-11: pockets not valued: {}",
                    missing.join(", ")
                )));
            }
            let total_assets =
                valued_total(conn, period)?.ok_or_else(|| invalid("No pocket valued"))?;

            let fx_eur = dec_arg(args, "fxEurGbp")?.or_else(|| dec_opt(&closing.fx_eur_gbp));
            let fx_usd = dec_arg(args, "fxUsdGbp")?.or_else(|| dec_opt(&closing.fx_usd_gbp));
            // A payment is converted at the closing rate of the month it was cashed in (BR-03).
            let rate_for = |group: &str, currency: &str| -> Option<Decimal> {
                let (eur, usd) = if group == "B" {
                    (dec_opt(&previous.fx_eur_gbp), dec_opt(&previous.fx_usd_gbp))
                } else {
                    (fx_eur, fx_usd)
                };
                match currency {
                    "EUR" => eur,
                    "USD" => usd,
                    _ => None,
                }
            };

            let mut group_a = Vec::new();
            let mut group_b = Vec::new();
            for payment in period_payments(conn, period)? {
                let group = payment.cutoff_group.clone().ok_or_else(|| {
                    invalid(format!("Payment {} has no cut-off group", payment.id))
                })?;
                let amount_gbp = match dec_opt(&payment.amount_gbp) {
                    Some(gbp) => gbp,
                    None => {
                        let amount = parse_decimal(&payment.amount).unwrap_or_default();
                        let rate = rate_for(&group, &payment.currency).ok_or_else(|| {
                            invalid(format!(
                                "Payment {} in {} has no GBP amount and no closing rate: give fxEurGbp/fxUsdGbp \
                                 or set its amountGbp",
                                payment.id, payment.currency
                            ))
                        })?;
                        execute(
                            conn,
                            "UPDATE dca_contributions SET fx_rate = ($1->>'rate')::numeric,
                                 amount_gbp = ($1->>'gbp')::numeric WHERE id::text = $1->>'id'",
                            &json!({ "id": payment.id, "rate": rate.to_string(), "gbp": (amount * rate).to_string() }),
                        )?;
                        amount * rate
                    }
                };
                let input = PaymentInput {
                    payment_id: payment.id,
                    user_id: payment.user_id,
                    amount_gbp,
                };
                if group == "B" {
                    group_b.push(input);
                } else {
                    group_a.push(input);
                }
            }

            let previous_input = PreviousClosing {
                price: dec_opt(&previous.price)
                    .ok_or_else(|| invalid("The previous closing has no price"))?,
                nav: dec_opt(&previous.nav).unwrap_or_default(),
                total_assets: dec_opt(&previous.total_assets).unwrap_or_default(),
                accrued_fees: dec_opt(&previous.accrued_fees).unwrap_or_default(),
                units_close: dec_opt(&previous.units_close).unwrap_or_default(),
            };
            let result = compute_closing(&ClosingInput {
                method,
                previous: previous_input,
                total_assets,
                opening_assets: dec_arg(args, "openingAssetsGbp")?,
                fees_paid: dec_arg(args, "feesPaidGbp")?.unwrap_or_default(),
                group_a,
                group_b,
                subscription_liability: dec_arg(args, "subscriptionLiabilityGbp")?
                    .unwrap_or_default(),
            })?;
            let inv1_gap = result.nav - result.units_close * result.price;
            let controls = json!({
                "allocations": result.allocations,
                "inv1Gap": inv1_gap,
                "inv2TotalAssets": total_assets,
                "computedAt": Utc::now(),
            });
            let reconciliation_gap = dec_arg(args, "reconciliationGapGbp")?;
            let stored = fetch_required(
                conn,
                "UPDATE dca_nav_monthly SET
                     status = 'draft', closing_date = ($1->>'closingDate')::date, method = $1->>'method',
                     total_assets_gbp = ($1->>'totalAssets')::numeric,
                     opening_assets_gbp = ($1->>'openingAssets')::numeric,
                     management_fee_gbp = ($1->>'fee')::numeric, accrued_fees_gbp = ($1->>'accrued')::numeric,
                     fees_paid_gbp = ($1->>'feesPaid')::numeric,
                     subscription_liability_gbp = ($1->>'liability')::numeric,
                     fund_nav = ($1->>'nav')::numeric, share_value = ($1->>'price')::numeric,
                     suggested_share_value = ($1->>'price')::numeric, fund_return_pct = ($1->>'returnPct')::numeric,
                     units_open = ($1->>'unitsOpen')::numeric, units_group_b = ($1->>'unitsB')::numeric,
                     units_group_a = ($1->>'unitsA')::numeric, units_close = ($1->>'unitsClose')::numeric,
                     group_a_gbp = ($1->>'groupA')::numeric, group_b_gbp = ($1->>'groupB')::numeric,
                     fx_eur_gbp = ($1->>'fxEur')::numeric, fx_usd_gbp = ($1->>'fxUsd')::numeric,
                     gbp_eur_rate = COALESCE(round(1 / NULLIF(($1->>'fxEur')::numeric, 0), 6), gbp_eur_rate),
                     provisional = COALESCE(($1->>'provisional')::boolean, provisional),
                     reconciliation_gap_gbp = COALESCE(($1->>'reconciliationGap')::numeric, reconciliation_gap_gbp),
                     anomaly_comment = COALESCE($1->>'anomalyComment', anomaly_comment),
                     document_reference = COALESCE($1->>'documentReference', document_reference),
                     validated_at = NULL, validated_by = NULL, controls = $1->'controls'
                 WHERE period = ($1->>'period')::date
                 RETURNING to_jsonb(dca_nav_monthly.*) AS result",
                &json!({
                    "period": period,
                    "closingDate": month_end(period),
                    "method": method.as_str(),
                    "totalAssets": result.total_assets.to_string(),
                    "openingAssets": result.opening_assets.to_string(),
                    "fee": result.management_fee.to_string(),
                    "accrued": result.accrued_fees.to_string(),
                    "feesPaid": dec_arg(args, "feesPaidGbp")?.unwrap_or_default().to_string(),
                    "liability": result.subscription_liability.to_string(),
                    "nav": result.nav.to_string(),
                    "price": result.price.to_string(),
                    "returnPct": result.return_pct.to_string(),
                    "unitsOpen": result.units_open.to_string(),
                    "unitsB": result.units_group_b.to_string(),
                    "unitsA": result.units_group_a.to_string(),
                    "unitsClose": result.units_close.to_string(),
                    "groupA": result.group_a_gbp.to_string(),
                    "groupB": result.group_b_gbp.to_string(),
                    "fxEur": opt_text(fx_eur),
                    "fxUsd": opt_text(fx_usd),
                    "provisional": args.get("provisional").and_then(Value::as_bool),
                    "reconciliationGap": opt_text(reconciliation_gap),
                    "anomalyComment": str_arg(args, "anomalyComment"),
                    "documentReference": str_arg(args, "documentReference"),
                    "controls": controls,
                }),
                "The closing could not be saved",
            )?;
            Ok(json!({ "closing": stored, "result": result }))
        })
    }

    /// Human validation of a computed closing: every blocking control must pass.
    pub fn validate_closing(&self, args: &Value, default_actor: &str) -> Result<Value> {
        let period = required_period(args, "period")?;
        let comment = str_arg(args, "anomalyComment");
        let mut conn = self.conn()?;
        transaction(&mut conn, |conn| {
            let closing = require_closing(conn, period)?;
            if closing.status != "draft" {
                return Err(invalid(format!(
                    "Closing {period} is {}, not draft",
                    closing.status
                )));
            }
            check_closing_inputs(conn, period, &closing)?;
            let params: ProgramParams =
                fetch_as::<Option<ProgramParams>>(conn, PROGRAM_PARAMS_SQL, &json!({}))?
                    .ok_or_else(|| invalid("The DCA programme is not configured"))?;
            let alert_params = params.alert_params();
            // BR-06 / AL-03: a reconciliation gap above the threshold needs a written comment.
            if let (Some(gap), Some(assets)) = (
                dec_opt(&closing.reconciliation_gap),
                dec_opt(&closing.total_assets),
            ) {
                let limit =
                    assets.abs() * alert_params.reconciliation_threshold_pct / Decimal::ONE_HUNDRED;
                let commented = comment
                    .or(closing.anomaly_comment.as_deref())
                    .is_some_and(|c| !c.trim().is_empty());
                if gap.abs() > limit && !commented {
                    return Err(invalid(format!(
                        "AL-03: reconciliation gap of {gap} GBP above the threshold: an anomalyComment is required"
                    )));
                }
            }
            // AL-04: aged receivables need a recorded decision.
            let aged: Vec<String> = fetch_as(
                conn,
                "SELECT COALESCE(jsonb_agg(label), '[]') AS result FROM dca_charges
                 WHERE receivable_status = 'open' AND COALESCE(trim(decision), '') = ''
                   AND (date_part('year', age(($1->>'period')::date, COALESCE(opened_period, period))) * 12
                        + date_part('month', age(($1->>'period')::date, COALESCE(opened_period, period))))
                       >= ($1->>'threshold')::int",
                &json!({ "period": period, "threshold": alert_params.receivable_threshold_closings }),
            )?;
            if !aged.is_empty() {
                return Err(invalid(format!(
                    "AL-04: receivables open too long without a decision: {}. Record one with update_charge",
                    aged.join(", ")
                )));
            }
            fetch_required(
                conn,
                "UPDATE dca_nav_monthly SET status = 'validated', validated_at = now(),
                     validated_by = $1->>'actor', anomaly_comment = COALESCE($1->>'comment', anomaly_comment)
                 WHERE period = ($1->>'period')::date
                 RETURNING to_jsonb(dca_nav_monthly.*) - 'controls' AS result",
                &json!({ "period": period, "actor": actor(args, default_actor), "comment": comment }),
                "The closing could not be validated",
            )
        })
    }

    pub fn reset_closing(&self, args: &Value) -> Result<Value> {
        let period = required_period(args, "period")?;
        let mut conn = self.conn()?;
        let closing = require_closing(&mut conn, period)?;
        if closing.status == "published" {
            return Err(invalid(format!(
                "Closing {period} is published: it is never rewritten (BR-23), correct it in the next closing"
            )));
        }
        fetch_required(
            &mut conn,
            "UPDATE dca_nav_monthly SET status = 'draft', validated_at = NULL, validated_by = NULL
             WHERE period = ($1->>'period')::date
             RETURNING to_jsonb(dca_nav_monthly.*) - 'controls' AS result",
            &json!({ "period": period }),
            "The closing could not be reset",
        )
    }

    /// Publishes a validated closing: creates its register lines and freezes it.
    pub fn publish_closing(&self, args: &Value, default_actor: &str) -> Result<Value> {
        let period = required_period(args, "period")?;
        let who = actor(args, default_actor);
        let mut conn = self.conn()?;
        transaction(&mut conn, |conn| {
            let closing = require_closing(conn, period)?;
            if closing.status != "validated" {
                return Err(invalid(format!(
                    "Closing {period} is {}: it must be validated before publication",
                    closing.status
                )));
            }
            let previous_period = previous_month(period);
            if load_closing(conn, previous_period)?.is_none_or(|p| p.status != "published") {
                return Err(invalid(format!(
                    "The previous closing {previous_period} must be published first"
                )));
            }
            let allocations = check_closing_inputs(conn, period, &closing)?;
            let reason = match str_arg(args, "documentReference") {
                Some(reference) => format!("Arrêté {reference}"),
                None => format!("Arrêté {}", period.format("%Y-%m")),
            };
            for allocation in &allocations {
                let price_period = match allocation.group {
                    CutoffGroup::A => period,
                    CutoffGroup::B => previous_period,
                };
                execute(
                    conn,
                    "INSERT INTO dca_unit_ledger (period, user_id, payment_id, amount_gbp, price, units, reason, created_by)
                     SELECT ($1->>'period')::date, k.user_id, k.id, ($1->>'amountGbp')::numeric,
                            ($1->>'price')::numeric, ($1->>'units')::numeric, $1->>'reason', $1->>'actor'
                     FROM dca_contributions k WHERE k.id::text = $1->>'paymentId'",
                    &json!({
                        "period": period,
                        "paymentId": allocation.payment_id,
                        "amountGbp": allocation.amount_gbp.to_string(),
                        "price": allocation.price.to_string(),
                        "units": allocation.units.to_string(),
                        "reason": format!("{reason}, groupe {}", allocation.group.as_str()),
                        "actor": who,
                    }),
                )?;
                execute(
                    conn,
                    "UPDATE dca_contributions SET share_value_used = ($1->>'price')::numeric,
                         fractions = ($1->>'units')::numeric, price_period = ($1->>'pricePeriod')::date,
                         confirmed_at = now()
                     WHERE id::text = $1->>'paymentId'",
                    &json!({
                        "paymentId": allocation.payment_id,
                        "price": allocation.price.to_string(),
                        "units": allocation.units.to_string(),
                        "pricePeriod": price_period,
                    }),
                )?;
            }
            let published = fetch_required(
                conn,
                "UPDATE dca_nav_monthly SET status = 'published', locked_at = now(), published_by = $1->>'actor',
                     document_reference = COALESCE($1->>'documentReference', document_reference)
                 WHERE period = ($1->>'period')::date
                 RETURNING to_jsonb(dca_nav_monthly.*) - 'controls' AS result",
                &json!({ "period": period, "actor": who, "documentReference": str_arg(args, "documentReference") }),
                "The closing could not be published",
            )?;
            // INV-3: the register adds up to the units of the published closing.
            let register_total: Option<String> = fetch_as(
                conn,
                "SELECT to_jsonb(COALESCE(sum(units), 0)::text) AS result FROM dca_unit_ledger",
                &json!({}),
            )?;
            let register_total = register_total
                .as_deref()
                .and_then(parse_decimal)
                .unwrap_or_default();
            let units_close = dec_opt(&closing.units_close).unwrap_or_default();
            if register_total != units_close {
                return Err(invalid(format!(
                    "INV-3: the register holds {register_total} units but the closing {units_close}; \
                     publication cancelled"
                )));
            }
            Ok(json!({ "closing": published, "unitLinesCreated": allocations.len() }))
        })
    }

    // ----- Register ---------------------------------------------------------------------

    /// Attributes the units of a payment, or a register line, to a shareholder.
    pub fn attribute_units(&self, args: &Value) -> Result<Value> {
        let user_id = required_str(args, "userId")?;
        let payment_id = str_arg(args, "paymentId");
        let line_id = str_arg(args, "ledgerId");
        if payment_id.is_none() == line_id.is_none() {
            return Err(invalid("Give either paymentId or ledgerId"));
        }
        let mut conn = self.conn()?;
        transaction(&mut conn, |conn| {
            load_shareholder(conn, user_id)?;
            let params = json!({ "userId": user_id, "paymentId": payment_id, "ledgerId": line_id });
            let payment_updated = match payment_id {
                Some(_) => {
                    let owner: Option<Value> = fetch(
                        conn,
                        "SELECT jsonb_build_object('userId', user_id) AS result
                         FROM dca_contributions WHERE id::text = $1->>'paymentId'",
                        &params,
                    )?;
                    match owner.as_ref().map(|o| o["userId"].as_str()) {
                        None => return Err(invalid("Unknown paymentId")),
                        Some(Some(existing)) if existing != user_id => {
                            return Err(invalid(format!(
                                "This payment already belongs to {existing}: reverse its units with \
                                 reverse_unit_entry (reassignToUserId) instead"
                            )))
                        }
                        _ => {}
                    }
                    execute(
                        conn,
                        "UPDATE dca_contributions SET user_id = ($1->>'userId')::uuid,
                             status = CASE WHEN status = 'unmatched' THEN 'cashed' ELSE status END,
                             matched_at = COALESCE(matched_at, now())
                         WHERE id::text = $1->>'paymentId' AND user_id IS NULL",
                        &params,
                    )?
                }
                None => 0,
            };
            let lines = execute(
                conn,
                "UPDATE dca_unit_ledger SET user_id = ($1->>'userId')::uuid
                 WHERE user_id IS NULL AND (payment_id::text = $1->>'paymentId' OR id::text = $1->>'ledgerId')",
                &params,
            )?;
            if payment_updated == 0 && lines == 0 {
                return Err(invalid(
                    "Nothing to attribute: already attributed or unknown",
                ));
            }
            Ok(json!({ "paymentUpdated": payment_updated > 0, "registerLinesAttributed": lines }))
        })
    }

    /// Corrects the register by a reversal line (BR-12), optionally re-creating
    /// the same units for another shareholder.
    pub fn reverse_unit_entry(&self, args: &Value, default_actor: &str) -> Result<Value> {
        let line_id = required_str(args, "ledgerId")?;
        let reason = required_str(args, "reason")?;
        let reassign_to = str_arg(args, "reassignToUserId");
        let who = actor(args, default_actor);
        let mut conn = self.conn()?;
        transaction(&mut conn, |conn| {
            if let Some(user_id) = reassign_to {
                load_shareholder(conn, user_id)?;
            }
            let params =
                json!({ "id": line_id, "reason": reason, "actor": who, "reassignTo": reassign_to });
            let reversal = fetch_required(
                conn,
                "INSERT INTO dca_unit_ledger (period, user_id, payment_id, direction, amount_gbp, price, units,
                     reverses_id, reason, created_by)
                 SELECT l.period, l.user_id, l.payment_id, 'reversal', -l.amount_gbp, l.price, -l.units, l.id,
                        $1->>'reason', $1->>'actor'
                 FROM dca_unit_ledger l
                 WHERE l.id::text = $1->>'id' AND l.direction = 'creation'
                   AND NOT EXISTS (SELECT 1 FROM dca_unit_ledger r WHERE r.reverses_id = l.id)
                 RETURNING to_jsonb(dca_unit_ledger.*) AS result",
                &params,
                "Unknown register line, not a creation, or already reversed",
            )?;
            let replacement = match reassign_to {
                Some(_) => Some(fetch_required(
                    conn,
                    "INSERT INTO dca_unit_ledger (period, user_id, payment_id, amount_gbp, price, units, reason, created_by)
                     SELECT l.period, ($1->>'reassignTo')::uuid, l.payment_id, l.amount_gbp, l.price, l.units,
                            'Réattribution : ' || ($1->>'reason'), $1->>'actor'
                     FROM dca_unit_ledger l WHERE l.id::text = $1->>'id'
                     RETURNING to_jsonb(dca_unit_ledger.*) AS result",
                    &params,
                    "The replacement line could not be created",
                )?),
                None => None,
            };
            Ok(json!({
                "reversal": reversal,
                "replacement": replacement,
                "warning": replacement.is_none().then_some(
                    "Units were cancelled without replacement: the register no longer matches the latest \
                     published closing (INV-3) until the next closing accounts for it"),
            }))
        })
    }

    // ----- Distribution -------------------------------------------------------------------

    /// Logs the distribution of a document to a shareholder. Refused without a
    /// valid certification (BR-26, AL-08).
    pub fn log_distribution(&self, args: &Value, default_actor: &str) -> Result<Value> {
        let user_id = required_str(args, "userId")?;
        let document_type = required_str(args, "documentType")?;
        let today = Utc::now().date_naive();
        let mut conn = self.conn()?;
        let shareholder = load_shareholder(&mut conn, user_id)?;
        if !certification_valid(&shareholder, today) {
            return Err(invalid(
                "AL-08: this shareholder has no valid certification: programme documents cannot be sent",
            ));
        }
        fetch_required(
            &mut conn,
            "INSERT INTO dca_distribution_log (user_id, document_type, document_reference, period, channel,
                 certification_type, certification_expires_at, distributed_by, notes)
             VALUES (($1->>'userId')::uuid, $1->>'documentType', $1->>'documentReference', ($1->>'period')::date,
                 $1->>'channel', $1->>'certificationType', ($1->>'certificationExpiresAt')::date, $1->>'actor',
                 $1->>'notes')
             RETURNING to_jsonb(dca_distribution_log.*) AS result",
            &json!({
                "userId": user_id,
                "documentType": document_type,
                "documentReference": str_arg(args, "documentReference"),
                "period": period_arg(args, "period")?,
                "channel": str_arg(args, "channel"),
                "certificationType": shareholder.certification_type,
                "certificationExpiresAt": shareholder.certification_expires_at,
                "actor": actor(args, default_actor),
                "notes": str_arg(args, "notes"),
            }),
            "The distribution could not be logged",
        )
    }

    pub fn list_distributions(&self, args: &Value) -> Result<Value> {
        let mut conn = self.conn()?;
        let sql = format!(
            "SELECT COALESCE(jsonb_agg(to_jsonb(d) || jsonb_build_object('name', {NAME_SQL})
                ORDER BY d.distributed_at DESC), '[]') AS result
             FROM dca_distribution_log d
             LEFT JOIN profiles p ON p.id = d.user_id
             LEFT JOIN shareholder_compliance_info c ON c.user_id = d.user_id
             WHERE ($1->>'userId') IS NULL OR d.user_id::text = $1->>'userId'"
        );
        Ok(fetch(
            &mut conn,
            &sql,
            &json!({ "userId": str_arg(args, "userId") }),
        )?
        .unwrap_or(json!([])))
    }

    /// Everything a subscriber may see about their own position (investor portal).
    pub fn get_investor_view(&self, user_id: &str) -> Result<Value> {
        let mut conn = self.conn()?;
        let sql = format!(
            "SELECT jsonb_build_object(
                'subscription', (SELECT to_jsonb(s) - 'notes' FROM dca_subscriptions s
                                 WHERE s.user_id::text = $1->>'userId' LIMIT 1),
                'lines', (SELECT COALESCE(jsonb_agg(jsonb_build_object(
                              'period', l.period, 'direction', l.direction, 'amountGbp', l.amount_gbp,
                              'price', l.price, 'units', l.units, 'paymentId', l.payment_id,
                              'createdAt', l.created_at) ORDER BY l.period, l.created_at), '[]')
                          FROM dca_unit_ledger l WHERE l.user_id::text = $1->>'userId'),
                'units', (SELECT COALESCE(sum(units), 0) FROM dca_unit_ledger
                          WHERE user_id::text = $1->>'userId'),
                'invested', (SELECT COALESCE(sum(amount_gbp), 0) FROM dca_unit_ledger
                             WHERE user_id::text = $1->>'userId'),
                'price', {LATEST_PRICE_SQL},
                'period', (SELECT period FROM dca_nav_monthly WHERE status = 'published'
                           ORDER BY period DESC LIMIT 1),
                'payments', (SELECT COALESCE(jsonb_agg(jsonb_build_object(
                                 'period', k.period, 'valueDate', k.value_date, 'amount', k.received_amount,
                                 'currency', k.currency, 'amountGbp', k.amount_gbp, 'price', k.share_value_used,
                                 'units', k.fractions, 'status', k.status) ORDER BY k.value_date DESC NULLS LAST), '[]')
                             FROM dca_contributions k WHERE k.user_id::text = $1->>'userId'),
                'closings', (SELECT COALESCE(jsonb_agg(jsonb_build_object(
                                 'period', n.period, 'closingDate', n.closing_date, 'price', n.share_value,
                                 'returnPct', n.fund_return_pct, 'documentReference', n.document_reference)
                                 ORDER BY n.period DESC), '[]')
                             FROM dca_nav_monthly n WHERE n.status = 'published'),
                'distributions', (SELECT COALESCE(jsonb_agg(to_jsonb(d) ORDER BY d.distributed_at DESC), '[]')
                                  FROM dca_distribution_log d WHERE d.user_id::text = $1->>'userId')
            ) AS result"
        );
        Ok(fetch(&mut conn, &sql, &json!({ "userId": user_id }))?.unwrap_or(Value::Null))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;

    #[test]
    fn periods_accept_months_and_dates() {
        let p = |v: &str| period_arg(&json!({ "period": v }), "period").unwrap();
        assert_eq!(p("2026-10"), NaiveDate::from_ymd_opt(2026, 10, 1));
        assert_eq!(p("2026-10-31"), NaiveDate::from_ymd_opt(2026, 10, 1));
        assert!(period_arg(&json!({ "period": "10/2026" }), "period").is_err());
        assert_eq!(period_arg(&json!({}), "period").unwrap(), None);
    }

    #[test]
    fn decimals_accept_numbers_and_strings() {
        assert_eq!(
            dec_arg(&json!({ "a": 896.8365 }), "a").unwrap(),
            Some(dec!(896.8365))
        );
        assert_eq!(
            dec_arg(&json!({ "a": "0.85413" }), "a").unwrap(),
            Some(dec!(0.85413))
        );
        assert!(dec_arg(&json!({ "a": true }), "a").is_err());
    }

    #[test]
    fn amounts_are_converted_to_gbp() {
        assert_eq!(to_gbp(dec!(300), "GBP", None, None), Some(dec!(300)));
        assert_eq!(
            to_gbp(dec!(1050), "EUR", None, Some(dec!(0.85413))),
            Some(dec!(896.83650))
        );
        assert_eq!(
            to_gbp(dec!(300), "EUR", Some(dec!(250.02)), None),
            Some(dec!(250.02))
        );
        assert_eq!(to_gbp(dec!(300), "EUR", None, None), None);
    }

    #[test]
    fn certification_must_exist_and_not_be_expired() {
        let today = NaiveDate::from_ymd_opt(2026, 11, 1).unwrap();
        let row = |t: Option<&str>, e: Option<NaiveDate>| ShareholderRow {
            certification_type: t.map(str::to_string),
            certification_expires_at: e,
        };
        assert!(certification_valid(&row(Some("hnw"), None), today));
        assert!(!certification_valid(&row(None, None), today));
        assert!(!certification_valid(
            &row(Some("hnw"), NaiveDate::from_ymd_opt(2026, 10, 31)),
            today
        ));
    }
}
