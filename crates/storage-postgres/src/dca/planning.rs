//! P2 of the DCA programme (DFC-DCA-002 §3.2.5 and §3.2.6): versioned
//! forecasts and the settlement of the units into the destination security.

use chrono::{Datelike, NaiveDate, Utc};
use diesel::PgConnection;
use rust_decimal::Decimal;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use wealthfolio_core::dca::{
    cash_need, check_g0_limits, next_month, realised_performance, round_amount, run_forecast,
    settlement_lines, ForecastCommitment, ForecastInput, ForecastProspect, ForecastScenario,
    G0Limits, G0Metrics, LimitStatus, SettlementHolding, LIMIT_VIOLATED, MIN_SCENARIOS,
};
use wealthfolio_core::{Error, Result};

use super::{
    actor, dec_arg, execute, fetch, fetch_as, fetch_required, fund_assets, invalid, parse_decimal,
    str_arg, transaction, DcaRepository, NAME_SQL,
};

/// A forecast is reused when its hypotheses are unchanged and it is recent (DCA-002 §3.2.5.3).
const FORECAST_CACHE_SECONDS: f64 = 86_400.0;
/// BR-AD-03: a cash need above this share of the NAV means borrowing.
const CASH_NEED_ALERT_PCT: Decimal = Decimal::from_parts(50, 0, 0, false, 0);
const ORDER_STATUSES: [&str; 3] = ["FILLED", "PARTIAL", "REJECTED"];

const FORECAST_JSON: &str = "jsonb_build_object('id', id, 'createdAt', created_at,
    'createdBy', created_by, 'basePeriod', base_period, 'firstMonth', first_month,
    'horizonMonths', horizon_months, 'hypotheses', hypotheses, 'results', results)";

const UNASSIGNED_NAME: &str = "Parts non attribuées";

fn dec_of(value: &Value, field: &str) -> Option<Decimal> {
    match value.get(field)? {
        Value::String(s) => parse_decimal(s),
        Value::Number(n) => parse_decimal(&n.to_string()),
        _ => None,
    }
}

fn text_of(value: &Value, field: &str) -> Option<String> {
    value.get(field).and_then(Value::as_str).map(str::to_string)
}

fn date_of(value: &Value, field: &str) -> Option<NaiveDate> {
    value
        .get(field)
        .and_then(Value::as_str)
        .and_then(|s| NaiveDate::parse_from_str(s.get(..10)?, "%Y-%m-%d").ok())
}

fn json_arg<T: serde::de::DeserializeOwned>(args: &Value, field: &str) -> Result<Option<T>> {
    match args.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => serde_json::from_value(v.clone())
            .map(Some)
            .map_err(|e| invalid(format!("{field} is invalid: {e}"))),
    }
}

fn months_between(from: NaiveDate, to: NaiveDate) -> i32 {
    (to.year() - from.year()) * 12 + to.month() as i32 - from.month() as i32 + 1
}

fn text(value: Option<Decimal>) -> Value {
    value.map_or(Value::Null, |d| json!(d.normalize().to_string()))
}

fn csv_field(value: &str) -> String {
    if value.contains([',', '"', '\n']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SettlementProgram {
    conversion_date: Option<NaiveDate>,
    conversion_ratio: Option<String>,
    destination_ticker: Option<String>,
    g0_limits: Option<Value>,
    annual_cost_budget_pct: Option<String>,
}

impl SettlementProgram {
    fn limits(&self) -> G0Limits {
        self.g0_limits
            .clone()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default()
    }
}

/// The batch named by `batchId`, else the latest one that is not reversed.
fn resolve_batch(conn: &mut PgConnection, args: &Value) -> Result<Option<Value>> {
    fetch(
        conn,
        "SELECT jsonb_build_object('id', id, 'status', status, 'limitChecks', limit_checks) AS result
         FROM dca_settlement_batches
         WHERE (($1->>'batchId') IS NULL AND status <> 'reversed') OR id::text = $1->>'batchId'
         ORDER BY created_at DESC LIMIT 1",
        &json!({ "batchId": str_arg(args, "batchId") }),
    )
}

fn require_batch(conn: &mut PgConnection, args: &Value, statuses: &[&str]) -> Result<Value> {
    let batch = resolve_batch(conn, args)?.ok_or_else(|| {
        invalid("No settlement batch: run plan_settlement first, or give batchId")
    })?;
    let status = batch["status"].as_str().unwrap_or_default();
    if !statuses.contains(&status) {
        return Err(invalid(format!(
            "The settlement batch is {status}; this action needs: {}",
            statuses.join(" or ")
        )));
    }
    Ok(batch)
}

fn load_settlement(conn: &mut PgConnection, batch_id: &str) -> Result<Value> {
    let mut batch = fetch_required(
        conn,
        "SELECT to_jsonb(b) || jsonb_build_object('items', (
                SELECT COALESCE(jsonb_agg(to_jsonb(i) ORDER BY i.amount_gbp DESC, i.holder_name), '[]')
                FROM dca_settlement_items i WHERE i.batch_id = b.id)) AS result
         FROM dca_settlement_batches b WHERE b.id::text = $1->>'batchId'",
        &json!({ "batchId": batch_id }),
        "Settlement batch not found",
    )?;
    let need = cash_need(
        dec_of(&batch, "amount_gbp_total").unwrap_or_default(),
        dec_of(&batch, "cash_available_gbp").unwrap_or_default(),
        dec_of(&batch, "nav_gbp"),
        CASH_NEED_ALERT_PCT,
    );
    batch["cashNeed"] = json!(need);
    Ok(batch)
}

impl DcaRepository {
    // ----- Permissions --------------------------------------------------------

    /// Resolve permissions from the current database role, not the role cached in a session.
    pub fn user_has_permission(&self, user_id: &str, resource: &str, action: &str) -> Result<bool> {
        let mut conn = self.conn()?;
        let allowed = fetch(
            &mut conn,
            "SELECT to_jsonb(EXISTS (
                SELECT 1 FROM user_roles ur
                WHERE ur.user_id::text = $1->>'user_id'
                  AND (ur.role::text = 'superadmin'
                    OR (ur.role::text IN ('admin', 'portfolio_manager', 'trader')
                      AND EXISTS (
                        SELECT 1 FROM role_permissions rp
                        WHERE rp.role = ur.role AND rp.resource = $1->>'resource'
                          AND rp.action = $1->>'action' AND rp.allowed
                      )))
            )) AS result",
            &json!({ "user_id": user_id, "resource": resource, "action": action }),
        )?;
        Ok(allowed.and_then(|v| v.as_bool()).unwrap_or(false))
    }

    pub fn user_is_admin(&self, user_id: &str) -> Result<bool> {
        let mut conn = self.conn()?;
        let allowed = fetch(
            &mut conn,
            "SELECT to_jsonb(EXISTS (
                SELECT 1 FROM user_roles
                WHERE user_id::text = $1->>'user_id'
                  AND role::text IN ('admin', 'superadmin')
            )) AS result",
            &json!({ "user_id": user_id }),
        )?;
        Ok(allowed.and_then(|v| v.as_bool()).unwrap_or(false))
    }

    /// The admin permission matrix (`role_permissions`); a missing row denies.
    pub fn has_permission(&self, role: &str, resource: &str, action: &str) -> Result<bool> {
        let mut conn = self.conn()?;
        let allowed = fetch(
            &mut conn,
            "SELECT to_jsonb(allowed) AS result FROM role_permissions
             WHERE role::text = $1->>'role' AND resource = $1->>'resource' AND action = $1->>'action'",
            &json!({ "role": role, "resource": resource, "action": action }),
        )?;
        Ok(allowed.and_then(|v| v.as_bool()).unwrap_or(false))
    }

    // ----- Forecast -----------------------------------------------------------

    /// Projects the programme from the latest published closing to its end,
    /// for at least three scenarios. Missing hypotheses are taken from the
    /// previous forecast; every computation is stored with its hypotheses.
    pub fn compute_forecast(&self, args: &Value, default_actor: &str) -> Result<Value> {
        let mut conn = self.conn()?;
        let previous = fetch(
            &mut conn,
            &format!(
                "SELECT {FORECAST_JSON} || jsonb_build_object('ageSeconds',
                     extract(epoch FROM now() - created_at)) AS result
                 FROM dca_forecasts ORDER BY created_at DESC LIMIT 1"
            ),
            &json!({}),
        )?;
        let previous_input: Option<ForecastInput> = previous
            .as_ref()
            .and_then(|p| serde_json::from_value(p["hypotheses"].clone()).ok());

        let facts = fetch(
            &mut conn,
            &format!(
                "WITH b AS (SELECT max(period) AS base FROM dca_nav_monthly WHERE status = 'published')
                 SELECT jsonb_build_object(
                    'program', (SELECT jsonb_build_object('endMonth', end_month,
                            'annualCostBudgetPct', annual_cost_budget_pct::text,
                            'dilutionAlertThresholdPct', dilution_alert_threshold_pct::text)
                        FROM dca_program ORDER BY created_at LIMIT 1),
                    'latest', (SELECT jsonb_build_object('period', period, 'price', share_value::text,
                            'units', units_close::text, 'fxEurGbp', fx_eur_gbp::text, 'fxUsdGbp', fx_usd_gbp::text)
                        FROM dca_nav_monthly WHERE period = b.base),
                    'prices', (SELECT COALESCE(jsonb_agg(share_value::text ORDER BY period), '[]')
                        FROM dca_nav_monthly WHERE status = 'published' AND share_value IS NOT NULL),
                    'estimate', (SELECT jsonb_build_object('period', period, 'status', status,
                            'price', share_value, 'navGbp', fund_nav, 'provisional', true)
                        FROM dca_nav_monthly WHERE status <> 'published' AND share_value IS NOT NULL
                          AND period > COALESCE(b.base, '1900-01-01') ORDER BY period LIMIT 1),
                    'subscriptions', (SELECT COALESCE(jsonb_agg(jsonb_build_object('userId', s.user_id,
                            'name', {NAME_SQL}, 'subscriberStatus', s.subscriber_status,
                            'amount', s.monthly_amount::text, 'currency', s.currency,
                            'startMonth', s.start_month, 'endMonth', s.end_month)), '[]')
                        FROM dca_subscriptions s
                        LEFT JOIN profiles p ON p.id = s.user_id
                        LEFT JOIN shareholder_compliance_info c ON c.user_id = s.user_id
                        WHERE s.monthly_amount > 0
                          AND ((s.status = 'active' AND s.subscriber_status = 'active')
                               OR s.subscriber_status IN ('prospect', 'certified'))),
                    'treasuryGbp', (SELECT controls->'assetBreakdown'->>'bankGbp'
                        FROM dca_nav_monthly WHERE period = b.base),
                    'monthlyFundChargesGbp', (SELECT (sum(ch.amount_gbp) / NULLIF((SELECT count(*)
                            FROM dca_nav_monthly n WHERE n.status = 'published'
                              AND n.period > b.base - INTERVAL '12 months'), 0))::text
                        FROM dca_charges ch WHERE ch.allocation = 'fund'
                          AND ch.period > b.base - INTERVAL '12 months' AND ch.period <= b.base)
                 ) AS result FROM b"
            ),
            &json!({}),
        )?
        .unwrap_or(Value::Null);

        let program = &facts["program"];
        let latest = &facts["latest"];
        let base_period = date_of(latest, "period")
            .ok_or_else(|| invalid("No published closing: the forecast starts from one"))?;
        let price = dec_of(latest, "price")
            .ok_or_else(|| invalid("The latest published closing has no unit price"))?;
        let units = dec_of(latest, "units").unwrap_or_default();
        let first_month = next_month(base_period);
        let mut warnings: Vec<String> = Vec::new();

        let horizon = match args.get("horizonMonths").and_then(Value::as_u64) {
            Some(h) => h as u32,
            None => {
                let end = date_of(program, "endMonth")
                    .ok_or_else(|| invalid("The programme has no end month: give horizonMonths"))?;
                let months = months_between(first_month, end);
                if months < 1 {
                    return Err(invalid(
                        "The programme end month is past: give horizonMonths",
                    ));
                }
                months as u32
            }
        };

        let scenarios: Vec<ForecastScenario> = match json_arg(args, "scenarios")? {
            Some(s) => s,
            None => previous_input
                .as_ref()
                .map(|p| p.scenarios.clone())
                .ok_or_else(|| {
                    invalid(format!(
                        "Give scenarios (at least {MIN_SCENARIOS}, e.g. haut +2, central +0.4, bas -1 % per month)"
                    ))
                })?,
        };

        let fx = |currency: &str| match currency {
            "GBP" => Some(Decimal::ONE),
            "EUR" => dec_of(latest, "fxEurGbp"),
            "USD" => dec_of(latest, "fxUsdGbp"),
            _ => None,
        };
        let probabilities = args.get("pipelineProbabilities").cloned();
        let default_probability = dec_arg(args, "pipelineProbabilityPct")?;
        let end_month = date_of(program, "endMonth");
        let mut commitments = Vec::new();
        let mut pipeline = Vec::new();
        for s in facts["subscriptions"].as_array().into_iter().flatten() {
            let name = text_of(s, "name").unwrap_or_default();
            let currency = text_of(s, "currency").unwrap_or_else(|| "GBP".to_string());
            let Some(amount) = dec_of(s, "amount") else {
                continue;
            };
            let Some(rate) = fx(&currency) else {
                warnings.push(format!(
                    "{name}: no {currency}/GBP rate on the latest closing, commitment ignored"
                ));
                continue;
            };
            let monthly = round_amount(amount * rate);
            let ends = date_of(s, "endMonth").or(end_month);
            if text_of(s, "subscriberStatus").as_deref() == Some("active") {
                commitments.push(ForecastCommitment {
                    label: name,
                    monthly_amount_gbp: monthly,
                    end_month: ends,
                });
                continue;
            }
            let user_id = text_of(s, "userId").unwrap_or_default();
            let probability = probabilities
                .as_ref()
                .and_then(|p| dec_of(p, &user_id).or_else(|| dec_of(p, &name)))
                .or(default_probability)
                .or_else(|| {
                    previous_input.as_ref().and_then(|p| {
                        p.pipeline
                            .iter()
                            .find(|x| x.label == name)
                            .map(|x| x.probability_pct)
                    })
                });
            let probability = probability.unwrap_or_else(|| {
                warnings.push(format!(
                    "{name}: no conversion probability, counted at 0% (pipelineProbabilities)"
                ));
                Decimal::ZERO
            });
            pipeline.push(ForecastProspect {
                label: name,
                monthly_amount_gbp: monthly,
                probability_pct: probability,
                start_month: date_of(s, "startMonth").filter(|m| *m > first_month),
                end_month: ends,
            });
        }
        if let Some(extra) = json_arg::<Vec<ForecastProspect>>(args, "pipeline")? {
            pipeline.extend(extra);
        }

        let from_previous = |pick: fn(&ForecastInput) -> Decimal| previous_input.as_ref().map(pick);
        let attrition = dec_arg(args, "annualAttritionPct")?
            .or_else(|| from_previous(|p| p.annual_attrition_pct))
            .unwrap_or_else(|| {
                warnings.push("No annualAttritionPct: attrition counted at 0%".to_string());
                Decimal::ZERO
            });
        let fixed_charges = dec_arg(args, "monthlyFixedChargesGbp")?
            .or_else(|| dec_of(&facts, "monthlyFundChargesGbp").map(round_amount))
            .or_else(|| from_previous(|p| p.monthly_fixed_charges_gbp))
            .unwrap_or_default();
        let cash = dec_arg(args, "cashGbp")?
            .or_else(|| dec_of(&facts, "treasuryGbp"))
            .or_else(|| from_previous(|p| p.cash_gbp))
            .unwrap_or_default();
        let min_cash = dec_arg(args, "minCashGbp")?
            .or_else(|| from_previous(|p| p.min_cash_gbp))
            .unwrap_or_default();

        let input = ForecastInput {
            first_month,
            horizon_months: horizon,
            units,
            price,
            cash_gbp: cash,
            min_cash_gbp: min_cash,
            commitments,
            pipeline,
            annual_attrition_pct: attrition,
            monthly_fixed_charges_gbp: fixed_charges,
            annual_cost_budget_pct: dec_of(program, "annualCostBudgetPct").unwrap_or_default(),
            dilution_alert_pct: dec_arg(args, "dilutionAlertPct")?
                .or_else(|| dec_of(program, "dilutionAlertThresholdPct")),
            scenarios,
        };
        if input.dilution_alert_pct.is_none() {
            warnings.push(
                "BR-33: no dilution alert threshold (update_program dilutionAlertThresholdPct)"
                    .to_string(),
            );
        }
        let hypotheses =
            serde_json::to_value(&input).map_err(|e| Error::Repository(e.to_string()))?;

        let force = args.get("force").and_then(Value::as_bool).unwrap_or(false);
        if let Some(mut cached) = previous.filter(|p| {
            !force
                && p["hypotheses"] == hypotheses
                && p["ageSeconds"]
                    .as_f64()
                    .is_some_and(|a| a < FORECAST_CACHE_SECONDS)
        }) {
            if let Some(map) = cached.as_object_mut() {
                map.remove("ageSeconds");
                map.insert("cached".to_string(), json!(true));
            }
            return Ok(cached);
        }

        let projection = run_forecast(&input)?;
        let prices: Vec<Decimal> = facts["prices"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|p| p.as_str().and_then(parse_decimal))
            .collect();
        let results = json!({
            "projection": projection,
            "realised": realised_performance(&prices),
            "estimate": facts["estimate"],
            "warnings": warnings,
        });
        let mut stored = fetch_required(
            &mut conn,
            &format!(
                "INSERT INTO dca_forecasts (base_period, first_month, horizon_months, hypotheses, results, created_by)
                 VALUES (($1->>'basePeriod')::date, ($1->>'firstMonth')::date, ($1->>'horizonMonths')::int,
                     $1->'hypotheses', $1->'results', $1->>'actor')
                 RETURNING {FORECAST_JSON} AS result"
            ),
            &json!({
                "basePeriod": base_period,
                "firstMonth": first_month,
                "horizonMonths": horizon,
                "hypotheses": hypotheses,
                "results": results,
                "actor": actor(args, default_actor),
            }),
            "The forecast could not be stored",
        )?;
        stored["cached"] = json!(false);
        Ok(stored)
    }

    pub fn list_forecasts(&self) -> Result<Value> {
        let mut conn = self.conn()?;
        let sql = "SELECT COALESCE(jsonb_agg(jsonb_build_object('id', id, 'createdAt', created_at,
                'createdBy', created_by, 'basePeriod', base_period, 'firstMonth', first_month,
                'horizonMonths', horizon_months, 'scenarios', hypotheses->'scenarios',
                'warnings', results->'warnings') ORDER BY created_at DESC), '[]') AS result
            FROM (SELECT * FROM dca_forecasts ORDER BY created_at DESC LIMIT 50) f";
        Ok(fetch(&mut conn, sql, &json!({}))?.unwrap_or(json!([])))
    }

    /// The forecast `id`, else the latest one.
    pub fn get_forecast(&self, args: &Value) -> Result<Value> {
        let mut conn = self.conn()?;
        let sql = format!(
            "SELECT {FORECAST_JSON} AS result FROM dca_forecasts
             WHERE ($1->>'id') IS NULL OR id::text = $1->>'id'
             ORDER BY created_at DESC LIMIT 1"
        );
        Ok(fetch(&mut conn, &sql, &json!({ "id": str_arg(args, "id") }))?.unwrap_or(Value::Null))
    }

    // ----- Settlement ---------------------------------------------------------

    fn settlement_program(conn: &mut PgConnection) -> Result<SettlementProgram> {
        fetch_as::<Option<SettlementProgram>>(
            conn,
            "SELECT jsonb_build_object('conversionDate', conversion_date,
                 'conversionRatio', conversion_ratio::text, 'destinationTicker', destination_ticker,
                 'g0Limits', g0_limits, 'annualCostBudgetPct', annual_cost_budget_pct::text) AS result
             FROM dca_program ORDER BY created_at LIMIT 1",
            &json!({}),
        )?
        .ok_or_else(|| invalid("The DCA programme is not configured"))
    }

    /// Creates the settlement batch, or refreshes the planned one: one line per
    /// holder of the register, valued at the latest published price.
    pub fn plan_settlement(&self, args: &Value, default_actor: &str) -> Result<Value> {
        let mut conn = self.conn()?;
        let program = Self::settlement_program(&mut conn)?;
        let facts = fetch(
            &mut conn,
            &format!(
                "WITH b AS (SELECT max(period) AS base FROM dca_nav_monthly WHERE status = 'published')
                 SELECT jsonb_build_object(
                    'period', b.base,
                    'price', (SELECT share_value::text FROM dca_nav_monthly WHERE period = b.base),
                    'nav', (SELECT fund_nav::text FROM dca_nav_monthly WHERE period = b.base),
                    'holders', (SELECT COALESCE(jsonb_agg(jsonb_build_object('userId', h.user_id,
                            'name', h.name, 'units', h.units::text) ORDER BY h.units DESC), '[]')
                        FROM (SELECT l.user_id, {NAME_SQL} AS name, sum(l.units) AS units
                              FROM dca_unit_ledger l
                              LEFT JOIN profiles p ON p.id = l.user_id
                              LEFT JOIN shareholder_compliance_info c ON c.user_id = l.user_id
                              GROUP BY l.user_id, p.full_name, p.email, c.first_name, c.last_name) h)
                 ) AS result FROM b"
            ),
            &json!({}),
        )?
        .unwrap_or(Value::Null);

        let price = dec_arg(args, "pricePerUnitGbp")?
            .or_else(|| dec_of(&facts, "price"))
            .ok_or_else(|| invalid("No published unit price: give pricePerUnitGbp"))?;
        let execution_price = dec_arg(args, "executionPriceGbp")?;
        let ratio = dec_arg(args, "conversionRatio")?
            .or_else(|| program.conversion_ratio.as_deref().and_then(parse_decimal));
        let ticker = str_arg(args, "ticker")
            .map(str::to_string)
            .or(program.destination_ticker.clone());
        let holdings: Vec<SettlementHolding> = facts["holders"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|h| SettlementHolding {
                user_id: text_of(h, "userId"),
                name: text_of(h, "name").unwrap_or_else(|| UNASSIGNED_NAME.to_string()),
                units: dec_of(h, "units").unwrap_or_default(),
            })
            .collect();
        let lines = settlement_lines(&holdings, price, ratio, execution_price);
        if lines.is_empty() {
            return Err(invalid("The unit register is empty: nothing to settle"));
        }
        let units_total: Decimal = lines.iter().map(|l| l.units).sum();
        let amount_total: Decimal = lines.iter().map(|l| l.amount_gbp).sum();
        let cash = match dec_arg(args, "cashAvailableGbp")? {
            Some(c) => c,
            None => {
                let (_, assets) =
                    fund_assets(&mut conn, Utc::now().date_naive(), true, None, None)?;
                dec_of(&assets, "bankGbp").unwrap_or_default()
            }
        };
        let nav = dec_of(&facts, "nav");
        let need = cash_need(amount_total, cash, nav, CASH_NEED_ALERT_PCT);

        let mut warnings = Vec::new();
        if let Some(u) = lines.iter().find(|l| l.user_id.is_none()) {
            warnings.push(format!(
                "{} units are not attributed to a holder: attribute them before approval",
                u.units
            ));
        }
        if ticker.is_none() {
            warnings.push("No destination ticker (update_program destinationTicker)".to_string());
        }
        if lines.iter().any(|l| l.order_size.is_none()) {
            warnings.push("Order sizes need conversionRatio or executionPriceGbp".to_string());
        }
        if need.alert {
            warnings.push(format!(
                "BR-AD-03: cash need {} GBP is above {}% of the NAV",
                need.need_gbp, CASH_NEED_ALERT_PCT
            ));
        }

        let params = json!({
            "batchName": str_arg(args, "batchName").map(str::to_string).unwrap_or_else(|| format!(
                "Règlement {}", program.conversion_date.map_or("DCA".to_string(), |d| d.to_string()))),
            "conversionDate": date_of(args, "conversionDate").or(program.conversion_date),
            "ticker": ticker,
            "pricePeriod": facts["period"],
            "price": text(Some(price)),
            "executionPrice": text(execution_price),
            "conversionRatio": text(ratio),
            "unitsTotal": text(Some(units_total)),
            "amountTotal": text(Some(amount_total)),
            "cash": text(Some(cash)),
            "need": text(Some(need.need_gbp)),
            "nav": text(nav),
            "notes": str_arg(args, "notes"),
            "actor": actor(args, default_actor),
            "lines": lines.iter().map(|l| json!({
                "userId": l.user_id,
                "name": l.name,
                "units": text(Some(l.units)),
                "amountGbp": text(Some(l.amount_gbp)),
                "orderSize": text(l.order_size),
            })).collect::<Vec<_>>(),
        });

        let batch_id = transaction(&mut conn, |conn| {
            let current = resolve_batch(conn, &json!({}))?;
            let mut params = params.clone();
            let id: String = match current {
                Some(b) if b["status"] == "planned" => {
                    params["batchId"] = b["id"].clone();
                    fetch_as(
                        conn,
                        "UPDATE dca_settlement_batches SET batch_name = $1->>'batchName',
                             conversion_date = ($1->>'conversionDate')::date, ticker = $1->>'ticker',
                             price_period = ($1->>'pricePeriod')::date,
                             price_per_unit_gbp = ($1->>'price')::numeric,
                             execution_price_gbp = ($1->>'executionPrice')::numeric,
                             conversion_ratio = ($1->>'conversionRatio')::numeric,
                             units_total = ($1->>'unitsTotal')::numeric,
                             amount_gbp_total = ($1->>'amountTotal')::numeric,
                             cash_available_gbp = ($1->>'cash')::numeric, cash_need_gbp = ($1->>'need')::numeric,
                             nav_gbp = ($1->>'nav')::numeric, notes = COALESCE($1->>'notes', notes),
                             limit_checks = NULL, limits_checked_at = NULL
                         WHERE id::text = $1->>'batchId' RETURNING to_jsonb(id::text) AS result",
                        &params,
                    )?
                }
                Some(b) => {
                    return Err(invalid(format!(
                        "A settlement batch is already {}: cancel_settlement it before planning again",
                        b["status"].as_str().unwrap_or_default()
                    )))
                }
                None => fetch_as(
                    conn,
                    "INSERT INTO dca_settlement_batches (batch_name, conversion_date, ticker, price_period,
                         price_per_unit_gbp, execution_price_gbp, conversion_ratio, units_total, amount_gbp_total,
                         cash_available_gbp, cash_need_gbp, nav_gbp, notes, created_by)
                     VALUES ($1->>'batchName', ($1->>'conversionDate')::date, $1->>'ticker',
                         ($1->>'pricePeriod')::date, ($1->>'price')::numeric, ($1->>'executionPrice')::numeric,
                         ($1->>'conversionRatio')::numeric, ($1->>'unitsTotal')::numeric,
                         ($1->>'amountTotal')::numeric, ($1->>'cash')::numeric, ($1->>'need')::numeric,
                         ($1->>'nav')::numeric, $1->>'notes', $1->>'actor')
                     RETURNING to_jsonb(id::text) AS result",
                    &params,
                )?,
            };
            params["batchId"] = json!(id);
            execute(
                conn,
                "DELETE FROM dca_settlement_items WHERE batch_id::text = $1->>'batchId'",
                &params,
            )?;
            execute(
                conn,
                "INSERT INTO dca_settlement_items (batch_id, user_id, holder_name, units, amount_gbp, ticker, order_size)
                 SELECT ($1->>'batchId')::uuid, (x->>'userId')::uuid, x->>'name', (x->>'units')::numeric,
                     (x->>'amountGbp')::numeric, $1->>'ticker', (x->>'orderSize')::numeric
                 FROM jsonb_array_elements($1->'lines') x",
                &params,
            )?;
            Ok(id)
        })?;
        let mut batch = load_settlement(&mut conn, &batch_id)?;
        batch["warnings"] = json!(warnings);
        Ok(batch)
    }

    /// The five G0 limits after creation of the position (BR-AD-02). Metrics
    /// come from the risk sources; the cost ratio defaults to the last twelve
    /// months of fund charges over the latest NAV.
    pub fn check_settlement_limits(&self, args: &Value, default_actor: &str) -> Result<Value> {
        let mut conn = self.conn()?;
        let batch = require_batch(&mut conn, args, &["planned"])?;
        let program = Self::settlement_program(&mut conn)?;
        let cost_ratio = match dec_arg(args, "costRatioPct")? {
            Some(r) => Some(r),
            None => {
                let costs = fetch(
                    &mut conn,
                    "WITH b AS (SELECT max(period) AS base FROM dca_nav_monthly WHERE status = 'published')
                     SELECT jsonb_build_object(
                        'nav', (SELECT fund_nav::text FROM dca_nav_monthly WHERE period = b.base),
                        'annualCosts', ((SELECT COALESCE(sum(amount_gbp), 0) FROM dca_charges
                                WHERE allocation = 'fund' AND period > b.base - INTERVAL '12 months'
                                  AND period <= b.base)
                            + (SELECT COALESCE(sum(fees_gbp), 0) FROM dca_internal_flows
                                WHERE period > b.base - INTERVAL '12 months' AND period <= b.base))::text
                     ) AS result FROM b",
                    &json!({}),
                )?
                .unwrap_or(Value::Null);
                match (dec_of(&costs, "annualCosts"), dec_of(&costs, "nav")) {
                    (Some(c), Some(n)) if n > Decimal::ZERO => {
                        Some((c / n * Decimal::ONE_HUNDRED).round_dp(2))
                    }
                    _ => None,
                }
            }
        };
        let metrics = G0Metrics {
            gross_leverage: dec_arg(args, "grossLeverage")?,
            gross_exposure_pct: dec_arg(args, "grossExposurePct")?,
            max_concentration_pct: dec_arg(args, "maxConcentrationPct")?,
            drawdown_pct: dec_arg(args, "drawdownPct")?,
            cost_ratio_pct: cost_ratio,
        };
        let limits = program.limits();
        let budget = program
            .annual_cost_budget_pct
            .as_deref()
            .and_then(parse_decimal)
            .unwrap_or_default();
        let checks = check_g0_limits(&limits, budget, &metrics);
        let blocking = checks
            .iter()
            .any(|c| matches!(c.status, LimitStatus::Violated | LimitStatus::Missing));
        let report = json!({
            "checks": checks,
            "blocking": blocking,
            "code": if blocking { Some(LIMIT_VIOLATED) } else { None },
            "metrics": metrics,
            "limits": limits,
            "checkedBy": actor(args, default_actor),
        });
        execute(
            &mut conn,
            "UPDATE dca_settlement_batches SET limit_checks = $1->'report', limits_checked_at = now()
             WHERE id::text = $1->>'batchId'",
            &json!({ "batchId": batch["id"], "report": report }),
        )?;
        let mut result = report;
        result["batchId"] = batch["id"].clone();
        Ok(result)
    }

    /// CIO approval: needs the five limits checked without breach (BR-AD-02)
    /// and every unit attributed.
    pub fn approve_settlement(&self, args: &Value, default_actor: &str) -> Result<Value> {
        let mut conn = self.conn()?;
        let batch = require_batch(&mut conn, args, &["planned"])?;
        let checks = &batch["limitChecks"];
        if checks.is_null() {
            return Err(invalid(
                "Run check_settlement_limits before approving the settlement",
            ));
        }
        if checks["blocking"].as_bool() != Some(false) {
            return Err(invalid(format!(
                "{LIMIT_VIOLATED}: a G0 limit is breached or not measured; approval is blocked"
            )));
        }
        let id = batch["id"].as_str().unwrap_or_default().to_string();
        let unattributed: i64 = fetch_as(
            &mut conn,
            "SELECT to_jsonb(count(*)) AS result FROM dca_settlement_items
             WHERE batch_id::text = $1->>'batchId' AND user_id IS NULL",
            &json!({ "batchId": id }),
        )?;
        if unattributed > 0 {
            return Err(invalid(
                "Some units are not attributed to a holder: attribute them, then plan_settlement again",
            ));
        }
        execute(
            &mut conn,
            "UPDATE dca_settlement_batches SET status = 'approved', approved_by = $1->>'actor',
                 approved_at = now() WHERE id::text = $1->>'batchId'",
            &json!({ "batchId": id, "actor": actor(args, default_actor) }),
        )?;
        load_settlement(&mut conn, &id)
    }

    pub fn start_settlement_execution(&self, args: &Value) -> Result<Value> {
        let mut conn = self.conn()?;
        let batch = require_batch(&mut conn, args, &["approved"])?;
        let id = batch["id"].as_str().unwrap_or_default().to_string();
        execute(
            &mut conn,
            "UPDATE dca_settlement_batches SET status = 'execution_in_progress',
                 execution_started_at = now() WHERE id::text = $1->>'batchId'",
            &json!({ "batchId": id }),
        )?;
        load_settlement(&mut conn, &id)
    }

    /// Records the broker fill of one order line.
    pub fn record_settlement_fill(&self, args: &Value) -> Result<Value> {
        let item_id = super::required_str(args, "itemId")?;
        let status = super::enum_arg(args, "orderStatus", &ORDER_STATUSES)?
            .ok_or_else(|| invalid("Missing orderStatus"))?;
        let mut conn = self.conn()?;
        let item = fetch_required(
            &mut conn,
            "SELECT jsonb_build_object('batchId', i.batch_id, 'batchStatus', b.status,
                 'confirmed', i.confirmed) AS result
             FROM dca_settlement_items i JOIN dca_settlement_batches b ON b.id = i.batch_id
             WHERE i.id::text = $1->>'itemId'",
            &json!({ "itemId": item_id }),
            "Settlement line not found",
        )?;
        if item["batchStatus"] != "execution_in_progress" {
            return Err(invalid(
                "Fills are recorded once the execution has started (start_settlement_execution)",
            ));
        }
        if item["confirmed"] == true {
            return Err(invalid("This line is already confirmed"));
        }
        execute(
            &mut conn,
            "UPDATE dca_settlement_items SET order_status = $1->>'status',
                 order_id = COALESCE($1->>'orderId', order_id),
                 fill_price = ($1->>'fillPrice')::numeric, fill_quantity = ($1->>'fillQuantity')::numeric,
                 commission_gbp = ($1->>'commissionGbp')::numeric,
                 filled_at = COALESCE(($1->>'filledAt')::timestamptz, now()),
                 notes = COALESCE($1->>'notes', notes)
             WHERE id::text = $1->>'itemId'",
            &json!({
                "itemId": item_id,
                "status": status,
                "orderId": str_arg(args, "orderId"),
                "fillPrice": text(dec_arg(args, "fillPrice")?),
                "fillQuantity": text(dec_arg(args, "fillQuantity")?),
                "commissionGbp": text(dec_arg(args, "commissionGbp")?),
                "filledAt": str_arg(args, "filledAt"),
                "notes": str_arg(args, "notes"),
            }),
        )?;
        load_settlement(&mut conn, item["batchId"].as_str().unwrap_or_default())
    }

    /// Confirms a filled line; the batch completes when every line is confirmed.
    pub fn confirm_settlement_item(&self, args: &Value, default_actor: &str) -> Result<Value> {
        let item_id = super::required_str(args, "itemId")?;
        let mut conn = self.conn()?;
        let batch_id = transaction(&mut conn, |conn| {
            let item = fetch_required(
                conn,
                "SELECT jsonb_build_object('batchId', i.batch_id, 'batchStatus', b.status,
                     'orderStatus', i.order_status) AS result
                 FROM dca_settlement_items i JOIN dca_settlement_batches b ON b.id = i.batch_id
                 WHERE i.id::text = $1->>'itemId'",
                &json!({ "itemId": item_id }),
                "Settlement line not found",
            )?;
            if item["batchStatus"] != "execution_in_progress" {
                return Err(invalid("The settlement execution has not started"));
            }
            if item["orderStatus"] != "FILLED" {
                return Err(invalid("Only a FILLED order can be confirmed"));
            }
            let params = json!({
                "itemId": item_id,
                "batchId": item["batchId"],
                "actor": actor(args, default_actor),
            });
            execute(
                conn,
                "UPDATE dca_settlement_items SET confirmed = true, confirmed_by = $1->>'actor',
                     confirmed_at = now() WHERE id::text = $1->>'itemId'",
                &params,
            )?;
            execute(
                conn,
                "UPDATE dca_settlement_batches SET status = 'completed', execution_completed_at = now()
                 WHERE id::text = $1->>'batchId' AND NOT EXISTS (
                     SELECT 1 FROM dca_settlement_items WHERE batch_id::text = $1->>'batchId' AND NOT confirmed)",
                &params,
            )?;
            Ok(item["batchId"].as_str().unwrap_or_default().to_string())
        })?;
        load_settlement(&mut conn, &batch_id)
    }

    pub fn cancel_settlement(&self, args: &Value, default_actor: &str) -> Result<Value> {
        let reason = super::required_str(args, "reason")?;
        let mut conn = self.conn()?;
        let batch = require_batch(
            &mut conn,
            args,
            &["planned", "approved", "execution_in_progress"],
        )?;
        let id = batch["id"].as_str().unwrap_or_default().to_string();
        execute(
            &mut conn,
            "UPDATE dca_settlement_batches SET status = 'reversed',
                 notes = concat_ws(E'\\n', notes, 'Annulé par ' || ($1->>'actor') || ' : ' || ($1->>'reason'))
             WHERE id::text = $1->>'batchId'",
            &json!({ "batchId": id, "reason": reason, "actor": actor(args, default_actor) }),
        )?;
        load_settlement(&mut conn, &id)
    }

    pub fn list_settlements(&self) -> Result<Value> {
        let mut conn = self.conn()?;
        let sql = "SELECT COALESCE(jsonb_agg(to_jsonb(b) || jsonb_build_object('items',
                (SELECT count(*) FROM dca_settlement_items i WHERE i.batch_id = b.id))
                ORDER BY b.created_at DESC), '[]') AS result
            FROM dca_settlement_batches b";
        Ok(fetch(&mut conn, sql, &json!({}))?.unwrap_or(json!([])))
    }

    /// The batch `batchId`, else the current one (latest not reversed).
    pub fn get_settlement(&self, args: &Value) -> Result<Value> {
        let mut conn = self.conn()?;
        match resolve_batch(&mut conn, args)? {
            Some(b) => load_settlement(&mut conn, b["id"].as_str().unwrap_or_default()),
            None => Ok(Value::Null),
        }
    }

    /// Broker order file of an approved batch (DCA-002 §3.2.6.3).
    pub fn get_settlement_orders(&self, args: &Value) -> Result<Value> {
        let mut conn = self.conn()?;
        let batch = require_batch(
            &mut conn,
            args,
            &["approved", "execution_in_progress", "completed"],
        )?;
        let data = fetch_required(
            &mut conn,
            "SELECT jsonb_build_object('name', b.batch_name, 'ticker', b.ticker,
                 'executionPrice', b.execution_price_gbp::text,
                 'items', (SELECT COALESCE(jsonb_agg(jsonb_build_object('name', i.holder_name,
                     'units', i.units::text, 'amount', i.amount_gbp::text, 'ticker', i.ticker,
                     'orderSize', i.order_size::text, 'fillPrice', i.fill_price::text,
                     'commission', i.commission_gbp::text) ORDER BY i.amount_gbp DESC), '[]')
                     FROM dca_settlement_items i WHERE i.batch_id = b.id)) AS result
             FROM dca_settlement_batches b WHERE b.id::text = $1->>'batchId'",
            &json!({ "batchId": batch["id"] }),
            "Settlement batch not found",
        )?;
        let field = |v: &Value, f: &str| text_of(v, f).unwrap_or_default();
        let mut csv = String::from(
            "Investor,Parts,Amount_GBP,Ticker,Order_Size,Execution_Price,Commission_GBP\n",
        );
        let execution_price = field(&data, "executionPrice");
        for item in data["items"].as_array().into_iter().flatten() {
            let price = text_of(item, "fillPrice").unwrap_or_else(|| execution_price.clone());
            let ticker = text_of(item, "ticker").unwrap_or_else(|| field(&data, "ticker"));
            let row = [
                field(item, "name"),
                field(item, "units"),
                field(item, "amount"),
                ticker,
                field(item, "orderSize"),
                price,
                field(item, "commission"),
            ];
            let row: Vec<String> = row.iter().map(|v| csv_field(v)).collect();
            csv.push_str(&row.join(","));
            csv.push('\n');
        }
        let mut result = Map::new();
        result.insert("batchId".to_string(), batch["id"].clone());
        result.insert(
            "filename".to_string(),
            json!(format!("{}.csv", field(&data, "name").replace(' ', "_"))),
        );
        result.insert("csv".to_string(), json!(csv));
        Ok(Value::Object(result))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn horizon_runs_to_the_end_month_included() {
        let d = |y, m| NaiveDate::from_ymd_opt(y, m, 1).unwrap();
        assert_eq!(months_between(d(2026, 11), d(2027, 12)), 14);
        assert_eq!(months_between(d(2027, 12), d(2027, 12)), 1);
        assert_eq!(months_between(d(2028, 1), d(2027, 12)), 0);
    }

    #[test]
    fn csv_fields_are_quoted_when_needed() {
        assert_eq!(csv_field("John Smith"), "John Smith");
        assert_eq!(csv_field("Smith, John"), "\"Smith, John\"");
        assert_eq!(csv_field("a\"b"), "\"a\"\"b\"");
    }
}
