//! Settlement of December 2027 (DFC-DCA-002 §3.2.6): the units of each
//! subscriber are converted into the destination security. This module sizes
//! the orders, checks the five G0 limits after creation (BR-AD-02) and the
//! cash need (BR-AD-03). The G0 limits come from DFC-PARAM-001 and are
//! programme parameters until that document is available.

use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use serde::{Deserialize, Serialize};

use super::engine::round_amount;

/// Blocking anomaly code of BR-AD-02.
pub const LIMIT_VIOLATED: &str = "LIMIT_VIOLATED";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct G0Limits {
    pub max_gross_leverage: Decimal,
    pub max_gross_exposure_pct: Decimal,
    pub concentration_soft_pct: Decimal,
    pub concentration_hard_pct: Decimal,
    /// Drawdown stop, negative (e.g. -10).
    pub drawdown_stop_pct: Decimal,
}

impl Default for G0Limits {
    /// Values shown in DFC-DCA-002 §3.2.6.2, pending DFC-PARAM-001.
    fn default() -> Self {
        Self {
            max_gross_leverage: dec!(2.00),
            max_gross_exposure_pct: dec!(200),
            concentration_soft_pct: dec!(10),
            concentration_hard_pct: dec!(11),
            drawdown_stop_pct: dec!(-10),
        }
    }
}

/// Portfolio metrics after the creation of the destination position.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct G0Metrics {
    pub gross_leverage: Option<Decimal>,
    pub gross_exposure_pct: Option<Decimal>,
    pub max_concentration_pct: Option<Decimal>,
    pub drawdown_pct: Option<Decimal>,
    pub cost_ratio_pct: Option<Decimal>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LimitStatus {
    Ok,
    Warning,
    Violated,
    Missing,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LimitCheck {
    pub code: &'static str,
    pub label: &'static str,
    pub value: Option<Decimal>,
    pub limit: Decimal,
    pub status: LimitStatus,
}

/// The five G0 limits. A missing metric is not a pass: the CIO validates all five.
pub fn check_g0_limits(
    limits: &G0Limits,
    cost_budget_pct: Decimal,
    metrics: &G0Metrics,
) -> Vec<LimitCheck> {
    let at_most = |value: Option<Decimal>, limit: Decimal| match value {
        None => LimitStatus::Missing,
        Some(v) if v > limit => LimitStatus::Violated,
        Some(_) => LimitStatus::Ok,
    };
    let concentration = match metrics.max_concentration_pct {
        None => LimitStatus::Missing,
        Some(v) if v > limits.concentration_hard_pct => LimitStatus::Violated,
        Some(v) if v > limits.concentration_soft_pct => LimitStatus::Warning,
        Some(_) => LimitStatus::Ok,
    };
    let drawdown = match metrics.drawdown_pct {
        None => LimitStatus::Missing,
        Some(v) if v <= limits.drawdown_stop_pct => LimitStatus::Violated,
        Some(_) => LimitStatus::Ok,
    };
    vec![
        LimitCheck {
            code: "gross_leverage",
            label: "Levier brut",
            value: metrics.gross_leverage,
            limit: limits.max_gross_leverage,
            status: at_most(metrics.gross_leverage, limits.max_gross_leverage),
        },
        LimitCheck {
            code: "gross_exposure",
            label: "Exposition brute (%)",
            value: metrics.gross_exposure_pct,
            limit: limits.max_gross_exposure_pct,
            status: at_most(metrics.gross_exposure_pct, limits.max_gross_exposure_pct),
        },
        LimitCheck {
            code: "concentration",
            label: "Concentration (%)",
            value: metrics.max_concentration_pct,
            limit: limits.concentration_hard_pct,
            status: concentration,
        },
        LimitCheck {
            code: "drawdown",
            label: "Drawdown (%)",
            value: metrics.drawdown_pct,
            limit: limits.drawdown_stop_pct,
            status: drawdown,
        },
        LimitCheck {
            code: "cost_budget",
            label: "Budget de frais annuel (%)",
            value: metrics.cost_ratio_pct,
            limit: cost_budget_pct,
            status: at_most(metrics.cost_ratio_pct, cost_budget_pct),
        },
    ]
}

/// Units held by one subscriber (`user_id` is None for unattributed units).
#[derive(Debug, Clone, PartialEq)]
pub struct SettlementHolding {
    pub user_id: Option<String>,
    pub name: String,
    pub units: Decimal,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettlementLine {
    pub user_id: Option<String>,
    pub name: String,
    pub units: Decimal,
    pub amount_gbp: Decimal,
    /// Whole shares of the destination security, when a ratio or a price is known.
    pub order_size: Option<Decimal>,
}

/// One line per holder with units: value at `unit_price`, and order size from
/// the conversion ratio (shares per unit) or else from the execution price.
pub fn settlement_lines(
    holdings: &[SettlementHolding],
    unit_price: Decimal,
    conversion_ratio: Option<Decimal>,
    execution_price: Option<Decimal>,
) -> Vec<SettlementLine> {
    holdings
        .iter()
        .filter(|h| h.units > Decimal::ZERO)
        .map(|h| {
            let amount = round_amount(h.units * unit_price);
            let order_size = conversion_ratio
                .filter(|r| *r > Decimal::ZERO)
                .map(|r| (h.units * r).floor())
                .or_else(|| {
                    execution_price
                        .filter(|p| *p > Decimal::ZERO)
                        .map(|p| (amount / p).floor())
                });
            SettlementLine {
                user_id: h.user_id.clone(),
                name: h.name.clone(),
                units: h.units,
                amount_gbp: amount,
                order_size,
            }
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CashNeed {
    pub amount_to_buy_gbp: Decimal,
    pub cash_available_gbp: Decimal,
    pub need_gbp: Decimal,
    pub need_pct_of_nav: Option<Decimal>,
    /// BR-AD-03: a need above this share of the NAV means borrowing.
    pub alert: bool,
}

pub fn cash_need(
    amount_to_buy: Decimal,
    cash_available: Decimal,
    nav: Option<Decimal>,
    alert_pct: Decimal,
) -> CashNeed {
    let need = (amount_to_buy - cash_available).max(Decimal::ZERO);
    let share = nav
        .filter(|n| *n > Decimal::ZERO)
        .map(|n| (need / n * dec!(100)).round_dp(2));
    CashNeed {
        amount_to_buy_gbp: round_amount(amount_to_buy),
        cash_available_gbp: round_amount(cash_available),
        need_gbp: round_amount(need),
        need_pct_of_nav: share,
        alert: share.is_some_and(|s| s > alert_pct),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn holding(name: &str, units: Decimal) -> SettlementHolding {
        SettlementHolding {
            user_id: Some(name.to_lowercase()),
            name: name.to_string(),
            units,
        }
    }

    #[test]
    fn limits_follow_the_spec_example() {
        let metrics = G0Metrics {
            gross_leverage: Some(dec!(1.24)),
            gross_exposure_pct: Some(dec!(118)),
            max_concentration_pct: Some(dec!(10.8)),
            drawdown_pct: Some(dec!(-1.9)),
            cost_ratio_pct: Some(dec!(1.5)),
        };
        let checks = check_g0_limits(&G0Limits::default(), dec!(1.5), &metrics);
        let statuses: Vec<_> = checks.iter().map(|c| c.status).collect();
        assert_eq!(
            statuses,
            [
                LimitStatus::Ok,
                LimitStatus::Ok,
                LimitStatus::Warning,
                LimitStatus::Ok,
                LimitStatus::Ok
            ]
        );
    }

    #[test]
    fn breaches_and_missing_metrics_are_reported() {
        let metrics = G0Metrics {
            gross_leverage: Some(dec!(2.1)),
            max_concentration_pct: Some(dec!(11.5)),
            drawdown_pct: Some(dec!(-10)),
            ..G0Metrics::default()
        };
        let checks = check_g0_limits(&G0Limits::default(), dec!(1.5), &metrics);
        assert_eq!(checks[0].status, LimitStatus::Violated);
        assert_eq!(checks[1].status, LimitStatus::Missing);
        assert_eq!(checks[2].status, LimitStatus::Violated);
        assert_eq!(checks[3].status, LimitStatus::Violated);
        assert_eq!(checks[4].status, LimitStatus::Missing);
    }

    #[test]
    fn lines_are_sized_by_ratio_or_price() {
        let holdings = [
            holding("John", dec!(50.123456)),
            holding("Empty", Decimal::ZERO),
        ];
        let by_price = settlement_lines(&holdings, dec!(980), None, Some(dec!(982.37)));
        assert_eq!(by_price.len(), 1);
        assert_eq!(by_price[0].amount_gbp, dec!(49120.99));
        assert_eq!(by_price[0].order_size, Some(dec!(50)));
        let by_ratio = settlement_lines(&holdings, dec!(980), Some(dec!(2)), Some(dec!(982.37)));
        assert_eq!(by_ratio[0].order_size, Some(dec!(100)));
        let without_size = settlement_lines(&holdings, dec!(980), None, None);
        assert_eq!(without_size[0].order_size, None);
    }

    #[test]
    fn cash_need_alerts_above_half_the_nav() {
        let need = cash_need(dec!(93326), dec!(15000), Some(dec!(150000)), dec!(50));
        assert_eq!(need.need_gbp, dec!(78326));
        assert_eq!(need.need_pct_of_nav, Some(dec!(52.22)));
        assert!(need.alert);
        let covered = cash_need(dec!(1000), dec!(5000), Some(dec!(150000)), dec!(50));
        assert_eq!(covered.need_gbp, Decimal::ZERO);
        assert!(!covered.alert);
    }
}
