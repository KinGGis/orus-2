//! DCA programme - monthly subscriptions buying units of the operational
//! portfolio (DFC-DCA-001). This module holds the pure rules: the monthly
//! closing engine, the controls/alerts, the forecast and the settlement sizing;
//! persistence lives in the storage crate.

mod alerts;
mod engine;
mod forecast;
mod settlement;

pub use alerts::{
    evaluate_alerts, AlertParams, AlertSeverity, AlertSnapshot, ClosingFacts, DcaAlert, FlowFacts,
    PaymentFacts, ReceivableFacts, SubscriberFacts, ValuationFacts,
};
pub use engine::{
    classify_payment, compute_closing, first_of_month, month_end, next_month, previous_month,
    round_amount, units_for, ClosingInput, ClosingMethod, ClosingResult, CutoffGroup, PaymentInput,
    PreviousClosing, UnitAllocation, MONTHLY_FEE_RATE,
};
pub use forecast::{
    projected_collection, realised_performance, run_forecast, CashProjection, ForecastCommitment,
    ForecastInput, ForecastMonth, ForecastProspect, ForecastResult, ForecastScenario,
    RealisedPerformance, ScenarioProjection, MAX_HORIZON_MONTHS, MIN_SCENARIOS,
};
pub use settlement::{
    cash_need, check_g0_limits, settlement_lines, CashNeed, G0Limits, G0Metrics, LimitCheck,
    LimitStatus, SettlementHolding, SettlementLine, LIMIT_VIOLATED,
};
