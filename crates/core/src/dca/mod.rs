//! DCA programme - monthly subscriptions buying units of the operational
//! portfolio (DFC-DCA-001). This module holds the pure rules: the monthly
//! closing engine and the controls/alerts; persistence lives in the storage crate.

mod alerts;
mod engine;

pub use alerts::{
    evaluate_alerts, AlertParams, AlertSeverity, AlertSnapshot, ClosingFacts, DcaAlert, FlowFacts,
    PaymentFacts, ReceivableFacts, SubscriberFacts, ValuationFacts,
};
pub use engine::{
    classify_payment, compute_closing, first_of_month, month_end, next_month, previous_month,
    round_amount, units_for, ClosingInput, ClosingMethod, ClosingResult, CutoffGroup, PaymentInput,
    PreviousClosing, UnitAllocation, MONTHLY_FEE_RATE,
};
