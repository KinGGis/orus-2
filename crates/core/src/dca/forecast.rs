//! Forecast of the programme (DFC-DCA-001 §9, DFC-DCA-002 §3.2.5): for each
//! performance scenario, projects month by month the collection, the unit
//! price, the units created, the assets, the dilution of the holders at the
//! start of the projection and the ratio of fixed charges to the cost budget.
//! The forecast is projective (BR-FC-05): it only applies its hypotheses.

use chrono::NaiveDate;
use rust_decimal::{Decimal, MathematicalOps, RoundingStrategy};
use rust_decimal_macros::dec;
use serde::{Deserialize, Serialize};

use super::engine::{next_month, round_amount};
use crate::errors::ValidationError;
use crate::{Error, Result};

/// BR-30 / BR-FC-01: never a single-value projection.
pub const MIN_SCENARIOS: usize = 3;
/// BR-31: no annualised return before twelve monthly returns.
pub const MIN_RETURNS_FOR_ANNUALISATION: usize = 12;
pub const MAX_HORIZON_MONTHS: u32 = 120;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForecastScenario {
    pub name: String,
    pub monthly_return_pct: Decimal,
}

/// An active commitment, in GBP per month, until `end_month` included.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForecastCommitment {
    pub label: String,
    pub monthly_amount_gbp: Decimal,
    pub end_month: Option<NaiveDate>,
}

/// A prospect of the pipeline, weighted by its conversion probability.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForecastProspect {
    pub label: String,
    pub monthly_amount_gbp: Decimal,
    pub probability_pct: Decimal,
    pub start_month: Option<NaiveDate>,
    pub end_month: Option<NaiveDate>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForecastInput {
    pub first_month: NaiveDate,
    pub horizon_months: u32,
    /// Units in circulation at the start: the holders whose dilution is measured.
    pub units: Decimal,
    /// Unit price of the latest published closing.
    pub price: Decimal,
    pub cash_gbp: Decimal,
    pub min_cash_gbp: Decimal,
    pub commitments: Vec<ForecastCommitment>,
    pub pipeline: Vec<ForecastProspect>,
    /// Yearly share of the commitments lost, applied linearly (BR-FC-03).
    pub annual_attrition_pct: Decimal,
    pub monthly_fixed_charges_gbp: Decimal,
    pub annual_cost_budget_pct: Decimal,
    pub dilution_alert_pct: Option<Decimal>,
    pub scenarios: Vec<ForecastScenario>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForecastMonth {
    pub month: NaiveDate,
    pub collection_gbp: Decimal,
    pub price: Decimal,
    pub units_created: Decimal,
    pub units: Decimal,
    pub nav_gbp: Decimal,
    /// Units created since the start, as a % of the starting units.
    pub dilution_pct: Decimal,
    /// Share of the units still held by the starting holders.
    pub historical_share_pct: Decimal,
    /// Annualised fixed charges over the projected assets.
    pub charges_ratio_pct: Option<Decimal>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScenarioProjection {
    pub name: String,
    pub monthly_return_pct: Decimal,
    pub months: Vec<ForecastMonth>,
    pub collection_total_gbp: Decimal,
    pub units_created_total: Decimal,
    pub nav_end_gbp: Decimal,
    pub price_end: Decimal,
    pub dilution_end_pct: Decimal,
    /// First month from which the charges stay within the budget.
    pub viability_month: Option<NaiveDate>,
    pub months_over_budget: usize,
    /// First month where the dilution exceeds the alert threshold (BR-33).
    pub dilution_alert_month: Option<NaiveDate>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CashProjection {
    pub start_gbp: Decimal,
    pub min_balance_gbp: Decimal,
    pub min_balance_month: Option<NaiveDate>,
    pub required_reserve_gbp: Decimal,
    /// External funding needed to keep the reserve while paying the charges.
    pub need_gbp: Decimal,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForecastResult {
    pub first_month: NaiveDate,
    pub last_month: NaiveDate,
    pub horizon_months: u32,
    pub scenarios: Vec<ScenarioProjection>,
    pub cash: CashProjection,
}

/// Realised performance of the published closings (BR-32), annualised only
/// with at least twelve monthly returns (BR-31).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RealisedPerformance {
    pub closings: usize,
    pub monthly_returns: usize,
    pub first_price: Option<Decimal>,
    pub last_price: Option<Decimal>,
    pub cumulative_return_pct: Option<Decimal>,
    pub average_monthly_return_pct: Option<Decimal>,
    pub annualised_return_pct: Option<Decimal>,
    pub annualisation_note: Option<String>,
}

fn invalid(message: impl Into<String>) -> Error {
    Error::Validation(ValidationError::InvalidInput(message.into()))
}

fn pct(value: Decimal) -> Decimal {
    value.round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero)
}

fn units6(value: Decimal) -> Decimal {
    value.round_dp_with_strategy(6, RoundingStrategy::MidpointAwayFromZero)
}

fn validate(input: &ForecastInput) -> Result<()> {
    if input.scenarios.len() < MIN_SCENARIOS {
        return Err(invalid(format!(
            "A forecast needs at least {MIN_SCENARIOS} named scenarios (BR-30)"
        )));
    }
    let mut names: Vec<_> = input
        .scenarios
        .iter()
        .map(|s| s.name.trim().to_lowercase())
        .collect();
    if names.iter().any(String::is_empty) {
        return Err(invalid("Every scenario must be named (BR-30)"));
    }
    names.sort();
    names.dedup();
    if names.len() != input.scenarios.len() {
        return Err(invalid("Scenario names must be unique"));
    }
    if input
        .scenarios
        .iter()
        .any(|s| s.monthly_return_pct <= dec!(-100))
    {
        return Err(invalid("A monthly return must be above -100%"));
    }
    if input.horizon_months == 0 || input.horizon_months > MAX_HORIZON_MONTHS {
        return Err(invalid(format!(
            "The horizon must be between 1 and {MAX_HORIZON_MONTHS} months"
        )));
    }
    if input.price <= Decimal::ZERO {
        return Err(invalid("The starting unit price must be positive"));
    }
    if input.units < Decimal::ZERO {
        return Err(invalid("The starting units cannot be negative"));
    }
    if !(Decimal::ZERO..=dec!(100)).contains(&input.annual_attrition_pct) {
        return Err(invalid("The attrition rate must be between 0 and 100%"));
    }
    if input.monthly_fixed_charges_gbp < Decimal::ZERO {
        return Err(invalid("The fixed charges cannot be negative"));
    }
    for prospect in &input.pipeline {
        if !(Decimal::ZERO..=dec!(100)).contains(&prospect.probability_pct) {
            return Err(invalid(format!(
                "The probability of {} must be between 0 and 100%",
                prospect.label
            )));
        }
    }
    if input
        .commitments
        .iter()
        .map(|c| c.monthly_amount_gbp)
        .chain(input.pipeline.iter().map(|p| p.monthly_amount_gbp))
        .any(|amount| amount < Decimal::ZERO)
    {
        return Err(invalid("Monthly amounts cannot be negative"));
    }
    Ok(())
}

fn active(month: NaiveDate, start: Option<NaiveDate>, end: Option<NaiveDate>) -> bool {
    start.is_none_or(|s| month >= s) && end.is_none_or(|e| month <= e)
}

/// BR-FC-04: active commitments less linear attrition, plus the pipeline
/// weighted by probability. `elapsed` is 0 for the first projected month.
pub fn projected_collection(input: &ForecastInput, month: NaiveDate, elapsed: u32) -> Decimal {
    let attrition = input.annual_attrition_pct / dec!(100) * Decimal::from(elapsed) / dec!(12);
    let kept = (Decimal::ONE - attrition).max(Decimal::ZERO);
    let committed: Decimal = input
        .commitments
        .iter()
        .filter(|c| active(month, None, c.end_month))
        .map(|c| c.monthly_amount_gbp)
        .sum();
    let pipeline: Decimal = input
        .pipeline
        .iter()
        .filter(|p| active(month, p.start_month, p.end_month))
        .map(|p| p.monthly_amount_gbp * p.probability_pct / dec!(100))
        .sum();
    committed * kept + pipeline
}

fn project_scenario(input: &ForecastInput, scenario: &ForecastScenario) -> ScenarioProjection {
    let growth = Decimal::ONE + scenario.monthly_return_pct / dec!(100);
    let annual_charges = input.monthly_fixed_charges_gbp * dec!(12);
    let mut price = input.price;
    let mut units = input.units;
    let mut month = input.first_month;
    let mut months = Vec::with_capacity(input.horizon_months as usize);
    let mut collection_total = Decimal::ZERO;
    let mut created_total = Decimal::ZERO;

    for elapsed in 0..input.horizon_months {
        price *= growth;
        let collection = projected_collection(input, month, elapsed);
        let created = collection / price;
        units += created;
        created_total += created;
        collection_total += collection;
        let nav = units * price;
        let dilution = if input.units > Decimal::ZERO {
            created_total / input.units * dec!(100)
        } else {
            Decimal::ZERO
        };
        let historical_share = if units > Decimal::ZERO {
            input.units / units * dec!(100)
        } else {
            dec!(100)
        };
        let ratio = (nav > Decimal::ZERO).then(|| pct(annual_charges / nav * dec!(100)));
        months.push(ForecastMonth {
            month,
            collection_gbp: round_amount(collection),
            price: round_amount(price),
            units_created: units6(created),
            units: units6(units),
            nav_gbp: round_amount(nav),
            dilution_pct: pct(dilution),
            historical_share_pct: pct(historical_share),
            charges_ratio_pct: ratio,
        });
        month = next_month(month);
    }

    let over_budget = |m: &ForecastMonth| {
        m.charges_ratio_pct
            .is_none_or(|ratio| ratio > input.annual_cost_budget_pct)
    };
    let viability_month = months
        .iter()
        .rposition(over_budget)
        .map_or(Some(0), |last| Some(last + 1))
        .and_then(|index| months.get(index))
        .map(|m| m.month);
    let dilution_alert_month = input.dilution_alert_pct.and_then(|threshold| {
        months
            .iter()
            .find(|m| m.dilution_pct > threshold)
            .map(|m| m.month)
    });
    let last = months.last();
    ScenarioProjection {
        name: scenario.name.trim().to_string(),
        monthly_return_pct: scenario.monthly_return_pct,
        collection_total_gbp: round_amount(collection_total),
        units_created_total: units6(created_total),
        nav_end_gbp: last.map_or(Decimal::ZERO, |m| m.nav_gbp),
        price_end: last.map_or(input.price, |m| m.price),
        dilution_end_pct: last.map_or(Decimal::ZERO, |m| m.dilution_pct),
        viability_month,
        months_over_budget: months.iter().filter(|m| over_budget(m)).count(),
        dilution_alert_month,
        months,
    }
}

/// Collections are invested in the pockets; the fixed charges are paid from the treasury.
fn project_cash(input: &ForecastInput) -> CashProjection {
    let mut balance = input.cash_gbp;
    let mut min_balance = balance;
    let mut min_month = None;
    let mut month = input.first_month;
    for _ in 0..input.horizon_months {
        balance -= input.monthly_fixed_charges_gbp;
        if balance < min_balance {
            min_balance = balance;
            min_month = Some(month);
        }
        month = next_month(month);
    }
    CashProjection {
        start_gbp: round_amount(input.cash_gbp),
        min_balance_gbp: round_amount(min_balance),
        min_balance_month: min_month,
        required_reserve_gbp: round_amount(input.min_cash_gbp),
        need_gbp: round_amount((input.min_cash_gbp - min_balance).max(Decimal::ZERO)),
    }
}

pub fn run_forecast(input: &ForecastInput) -> Result<ForecastResult> {
    validate(input)?;
    let scenarios: Vec<_> = input
        .scenarios
        .iter()
        .map(|s| project_scenario(input, s))
        .collect();
    let last_month = scenarios[0]
        .months
        .last()
        .map_or(input.first_month, |m| m.month);
    Ok(ForecastResult {
        first_month: input.first_month,
        last_month,
        horizon_months: input.horizon_months,
        scenarios,
        cash: project_cash(input),
    })
}

/// `prices` are the unit prices of the published closings, oldest first.
pub fn realised_performance(prices: &[Decimal]) -> RealisedPerformance {
    let returns: Vec<Decimal> = prices
        .windows(2)
        .filter(|w| w[0] > Decimal::ZERO)
        .map(|w| w[1] / w[0] - Decimal::ONE)
        .collect();
    let first = prices.first().copied();
    let last = prices.last().copied();
    let cumulative = match (first, last) {
        (Some(f), Some(l)) if f > Decimal::ZERO => Some(l / f - Decimal::ONE),
        _ => None,
    };
    let average = (!returns.is_empty())
        .then(|| returns.iter().sum::<Decimal>() / Decimal::from(returns.len()));
    let enough = returns.len() >= MIN_RETURNS_FOR_ANNUALISATION;
    let annualised = cumulative.filter(|_| enough).and_then(|c| {
        let years = Decimal::from(returns.len()) / dec!(12);
        (Decimal::ONE + c)
            .checked_powd(Decimal::ONE / years)
            .map(|g| g - Decimal::ONE)
    });
    RealisedPerformance {
        closings: prices.len(),
        monthly_returns: returns.len(),
        first_price: first,
        last_price: last,
        cumulative_return_pct: cumulative.map(|c| pct(c * dec!(100))),
        average_monthly_return_pct: average.map(|a| pct(a * dec!(100))),
        annualised_return_pct: annualised.map(|a| pct(a * dec!(100))),
        annualisation_note: (!enough).then(|| {
            format!(
                "Not annualised: {} monthly returns, at least {MIN_RETURNS_FOR_ANNUALISATION} required (BR-31)",
                returns.len()
            )
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(y: i32, m: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, 1).unwrap()
    }

    fn scenarios() -> Vec<ForecastScenario> {
        [("haut", dec!(2)), ("central", dec!(0.4)), ("bas", dec!(-1))]
            .into_iter()
            .map(|(name, r)| ForecastScenario {
                name: name.to_string(),
                monthly_return_pct: r,
            })
            .collect()
    }

    fn input() -> ForecastInput {
        ForecastInput {
            first_month: date(2026, 11),
            horizon_months: 14,
            units: dec!(4.899135),
            price: dec!(980.96),
            cash_gbp: dec!(698.60),
            min_cash_gbp: dec!(100),
            commitments: vec![ForecastCommitment {
                label: "A".into(),
                monthly_amount_gbp: dec!(1000),
                end_month: None,
            }],
            pipeline: vec![ForecastProspect {
                label: "P".into(),
                monthly_amount_gbp: dec!(500),
                probability_pct: dec!(60),
                start_month: Some(date(2027, 1)),
                end_month: None,
            }],
            annual_attrition_pct: dec!(12),
            monthly_fixed_charges_gbp: dec!(50),
            annual_cost_budget_pct: dec!(1.5),
            dilution_alert_pct: Some(dec!(100)),
            scenarios: scenarios(),
        }
    }

    #[test]
    fn needs_three_named_scenarios() {
        let mut two = input();
        two.scenarios.pop();
        assert!(run_forecast(&two).is_err());
        let mut duplicate = input();
        duplicate.scenarios[2].name = "Central".into();
        assert!(run_forecast(&duplicate).is_err());
    }

    #[test]
    fn collection_applies_linear_attrition_and_weighted_pipeline() {
        let input = input();
        // First month: full commitment, prospect not started yet.
        assert_eq!(projected_collection(&input, date(2026, 11), 0), dec!(1000));
        // Third month: 12%/year => 2% lost after two months, prospect at 60%.
        assert_eq!(
            projected_collection(&input, date(2027, 1), 2),
            dec!(980) + dec!(300)
        );
        // Attrition never turns the collection negative.
        assert_eq!(
            projected_collection(&input, date(2026, 11), 200),
            Decimal::ZERO
        );
    }

    #[test]
    fn units_follow_the_scenario_price() {
        let result = run_forecast(&input()).unwrap();
        assert_eq!(result.scenarios.len(), 3);
        let central = &result.scenarios[1];
        let first = &central.months[0];
        // 980.96 * 1.004 = 984.88384
        assert_eq!(first.price, dec!(984.88));
        assert_eq!(first.units_created, dec!(1.015348));
        assert_eq!(central.months.len(), 14);
        assert_eq!(result.last_month, date(2027, 12));
        // A higher return creates fewer units for the same collection.
        assert!(result.scenarios[0].units_created_total < result.scenarios[2].units_created_total);
        assert!(result.scenarios[0].nav_end_gbp > result.scenarios[2].nav_end_gbp);
    }

    #[test]
    fn viability_is_the_month_charges_stay_within_budget() {
        // 600 GBP of yearly charges need 40 000 GBP of assets: never viable here.
        let result = run_forecast(&input()).unwrap();
        assert_eq!(result.scenarios[1].viability_month, None);
        assert_eq!(result.scenarios[1].months_over_budget, 14);
        // 120 GBP a year: 2.06%, 1.75%, then 1.47% in January 2027 and below.
        let mut cheaper = input();
        cheaper.monthly_fixed_charges_gbp = dec!(10);
        let central = &run_forecast(&cheaper).unwrap().scenarios[1];
        assert_eq!(central.months[0].charges_ratio_pct, Some(dec!(2.06)));
        assert_eq!(central.viability_month, Some(date(2027, 1)));
        assert_eq!(central.months_over_budget, 2);
    }

    #[test]
    fn dilution_alert_and_cash_need() {
        let result = run_forecast(&input()).unwrap();
        let central = &result.scenarios[1];
        let alert = central.dilution_alert_month.expect("dilution above 100%");
        let month = central.months.iter().find(|m| m.month == alert).unwrap();
        assert!(month.dilution_pct > dec!(100));
        // 698.60 - 14 * 50 = -1.40, the reserve is 100.
        assert_eq!(result.cash.min_balance_gbp, dec!(-1.40));
        assert_eq!(result.cash.need_gbp, dec!(101.40));
    }

    #[test]
    fn annualisation_needs_twelve_returns() {
        let short = realised_performance(&[dec!(1000), dec!(1051.62), dec!(1094.62), dec!(980.96)]);
        assert_eq!(short.monthly_returns, 3);
        assert_eq!(short.cumulative_return_pct, Some(dec!(-1.90)));
        assert!(short.annualised_return_pct.is_none());
        assert!(short.annualisation_note.is_some());
        let prices: Vec<Decimal> = (0..13)
            .map(|i| dec!(1000) + Decimal::from(i * 10))
            .collect();
        let long = realised_performance(&prices);
        assert_eq!(long.annualised_return_pct, Some(dec!(12.00)));
    }
}
