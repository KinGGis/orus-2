//! Controls and alerts of the DCA programme (DFC-DCA-001 §10).
//! AL-08 is enforced when a distribution is logged; AL-10 needs DFC-PARAM-001.

use chrono::{Datelike, Duration, NaiveDate, Weekday};
use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use serde::{Deserialize, Serialize};

use super::engine::{first_of_month, month_end, previous_month};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlertSeverity {
    Info,
    Warning,
    Blocking,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DcaAlert {
    pub code: String,
    pub severity: AlertSeverity,
    pub message: String,
    /// Identifier of the record concerned (subscriber, payment, period...).
    pub reference: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AlertParams {
    pub cutoff_day: u32,
    pub reconciliation_threshold_pct: Decimal,
    pub receivable_threshold_closings: i64,
    pub transfer_cost_threshold_pct: Decimal,
    pub annual_cost_budget_pct: Decimal,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubscriberFacts {
    pub user_id: String,
    pub name: String,
    pub subscriber_status: String,
    pub commitment_status: String,
    pub certification_expires_at: Option<NaiveDate>,
    /// Whether a payment of this subscriber has a value date in the current month.
    pub paid_this_month: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PaymentFacts {
    pub id: String,
    pub status: String,
    pub has_subscriber: bool,
    pub amount: Decimal,
    pub currency: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClosingFacts {
    pub period: NaiveDate,
    pub status: String,
    pub total_assets: Option<Decimal>,
    /// Gap between the valued assets and the reconciled balances, when known.
    pub reconciliation_gap: Option<Decimal>,
    pub anomaly_comment: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ValuationFacts {
    pub period: NaiveDate,
    /// In-scope pockets without a valuation for the period.
    pub missing_pockets: Vec<String>,
    /// Valued pockets whose source is secondary.
    pub secondary_pockets: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReceivableFacts {
    pub id: String,
    pub label: String,
    pub opened_period: NaiveDate,
    pub has_decision: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FlowFacts {
    pub id: String,
    pub amount_gbp: Decimal,
    pub fees_gbp: Decimal,
    pub has_justification: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AlertSnapshot {
    pub today: NaiveDate,
    pub params: AlertParams,
    pub subscribers: Vec<SubscriberFacts>,
    pub payments: Vec<PaymentFacts>,
    pub closings: Vec<ClosingFacts>,
    /// Valuation coverage of the closings not yet published.
    pub valuations: Vec<ValuationFacts>,
    pub open_receivables: Vec<ReceivableFacts>,
    pub flows: Vec<FlowFacts>,
    /// Programme costs charged over the last twelve months, in GBP.
    pub annual_costs_gbp: Decimal,
    pub latest_nav: Option<Decimal>,
    pub unattributed_units: Decimal,
}

fn alert(
    code: &str,
    severity: AlertSeverity,
    message: String,
    reference: Option<String>,
) -> DcaAlert {
    DcaAlert {
        code: code.to_string(),
        severity,
        message,
        reference,
    }
}

fn add_business_days(date: NaiveDate, days: u32) -> NaiveDate {
    let mut current = date;
    let mut remaining = days;
    while remaining > 0 {
        current += Duration::days(1);
        if !matches!(current.weekday(), Weekday::Sat | Weekday::Sun) {
            remaining -= 1;
        }
    }
    current
}

fn months_between(from: NaiveDate, to: NaiveDate) -> i64 {
    i64::from(to.year() - from.year()) * 12 + i64::from(to.month()) - i64::from(from.month())
}

pub fn evaluate_alerts(snapshot: &AlertSnapshot) -> Vec<DcaAlert> {
    use AlertSeverity::*;
    let params = &snapshot.params;
    let today = snapshot.today;
    let mut alerts = Vec::new();

    for s in &snapshot.subscribers {
        if s.subscriber_status == "active"
            && s.commitment_status == "active"
            && today.day() > params.cutoff_day
            && !s.paid_this_month
        {
            alerts.push(alert(
                "AL-01",
                Info,
                format!("{}: no payment received this month", s.name),
                Some(s.user_id.clone()),
            ));
        }
        if let Some(expiry) = s.certification_expires_at {
            if expiry < today
                && s.subscriber_status != "suspended"
                && s.subscriber_status != "exited"
            {
                alerts.push(alert(
                    "AL-09",
                    Warning,
                    format!(
                        "{}: certification expired on {expiry}, the subscriber must be suspended",
                        s.name
                    ),
                    Some(s.user_id.clone()),
                ));
            }
        }
    }

    for p in &snapshot.payments {
        if p.status == "unmatched" || (p.status == "cashed" && !p.has_subscriber) {
            alerts.push(alert(
                "AL-02",
                Blocking,
                format!(
                    "Cashed payment of {} {} is not matched to a subscriber",
                    p.amount, p.currency
                ),
                Some(p.id.clone()),
            ));
        }
    }

    for c in &snapshot.closings {
        if c.status == "published" {
            continue;
        }
        if let (Some(gap), Some(assets)) = (c.reconciliation_gap, c.total_assets) {
            let limit = assets.abs() * params.reconciliation_threshold_pct / dec!(100);
            let commented = c
                .anomaly_comment
                .as_deref()
                .is_some_and(|t| !t.trim().is_empty());
            if gap.abs() > limit && !commented {
                alerts.push(alert(
                    "AL-03",
                    Blocking,
                    format!(
                        "Closing {}: reconciliation gap of {gap} GBP exceeds the threshold",
                        c.period
                    ),
                    Some(c.period.to_string()),
                ));
            }
        }
    }

    let last_month = previous_month(first_of_month(today));
    let deadline = add_business_days(month_end(last_month), 5);
    let published = snapshot
        .closings
        .iter()
        .any(|c| c.period == last_month && c.status == "published");
    if today > deadline && !published {
        alerts.push(alert(
            "AL-05",
            Warning,
            format!("Closing {last_month} is not published five business days after month end"),
            Some(last_month.to_string()),
        ));
    }

    for v in &snapshot.valuations {
        for pocket in &v.missing_pockets {
            alerts.push(alert(
                "AL-11",
                Blocking,
                format!("Closing {}: pocket {pocket} is not valued", v.period),
                Some(v.period.to_string()),
            ));
        }
        for pocket in &v.secondary_pockets {
            alerts.push(alert(
                "AL-12",
                Info,
                format!(
                    "Closing {}: pocket {pocket} is valued from a secondary source",
                    v.period
                ),
                Some(v.period.to_string()),
            ));
        }
    }

    for r in &snapshot.open_receivables {
        let age = months_between(r.opened_period, first_of_month(today));
        if age >= params.receivable_threshold_closings && !r.has_decision {
            alerts.push(alert(
                "AL-04",
                Blocking,
                format!(
                    "Receivable \"{}\" is open for {age} closings without a decision",
                    r.label
                ),
                Some(r.id.clone()),
            ));
        }
    }

    for f in &snapshot.flows {
        if f.amount_gbp > Decimal::ZERO
            && f.fees_gbp * dec!(100) / f.amount_gbp > params.transfer_cost_threshold_pct
            && !f.has_justification
        {
            alerts.push(alert(
                "AL-07",
                Warning,
                format!(
                    "Internal flow costs {} GBP on {} GBP, a justification is required",
                    f.fees_gbp, f.amount_gbp
                ),
                Some(f.id.clone()),
            ));
        }
    }

    if let Some(nav) = snapshot.latest_nav.filter(|n| *n > Decimal::ZERO) {
        let budget = nav * params.annual_cost_budget_pct / dec!(100);
        if snapshot.annual_costs_gbp > budget {
            alerts.push(alert(
                "AL-06",
                Warning,
                format!(
                    "Costs of the last twelve months ({} GBP) exceed the annual budget ({} GBP)",
                    snapshot.annual_costs_gbp,
                    budget.round_dp(2)
                ),
                None,
            ));
        }
    }

    if snapshot.unattributed_units > Decimal::ZERO {
        alerts.push(alert(
            "REG-01",
            Info,
            format!(
                "{} units are not attributed to a subscriber",
                snapshot.unattributed_units
            ),
            None,
        ));
    }

    alerts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    fn snapshot() -> AlertSnapshot {
        AlertSnapshot {
            today: date(2026, 11, 3),
            params: AlertParams {
                cutoff_day: 25,
                reconciliation_threshold_pct: dec!(0.1),
                receivable_threshold_closings: 2,
                transfer_cost_threshold_pct: dec!(1),
                annual_cost_budget_pct: dec!(1.5),
            },
            subscribers: vec![],
            payments: vec![],
            closings: vec![ClosingFacts {
                period: date(2026, 10, 1),
                status: "published".into(),
                total_assets: Some(dec!(4838.07)),
                reconciliation_gap: None,
                anomaly_comment: None,
            }],
            valuations: vec![],
            open_receivables: vec![],
            flows: vec![],
            annual_costs_gbp: dec!(0),
            latest_nav: Some(dec!(4805.86)),
            unattributed_units: dec!(0),
        }
    }

    fn codes(s: &AlertSnapshot) -> Vec<String> {
        evaluate_alerts(s).into_iter().map(|a| a.code).collect()
    }

    #[test]
    fn a_clean_programme_raises_nothing() {
        assert!(codes(&snapshot()).is_empty());
    }

    #[test]
    fn october_transfer_fees_and_receivable_raise_alerts() {
        let mut s = snapshot();
        s.flows.push(FlowFacts {
            id: "oct-flow".into(),
            amount_gbp: dec!(373.41),
            fees_gbp: dec!(23.85) * dec!(0.83340),
            has_justification: false,
        });
        s.open_receivables.push(ReceivableFacts {
            id: "sep-reinvoice".into(),
            label: "Re-invoiced charges".into(),
            opened_period: date(2026, 9, 1),
            has_decision: false,
        });
        s.unattributed_units = dec!(4.899135);
        assert_eq!(codes(&s), vec!["AL-04", "AL-07", "REG-01"]);
    }

    #[test]
    fn late_unpublished_closing_and_unmatched_payment() {
        let mut s = snapshot();
        s.today = date(2026, 12, 9);
        s.payments.push(PaymentFacts {
            id: "p1".into(),
            status: "unmatched".into(),
            has_subscriber: false,
            amount: dec!(300),
            currency: "EUR".into(),
        });
        assert_eq!(codes(&s), vec!["AL-02", "AL-05"]);
    }
}
