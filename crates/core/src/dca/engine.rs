//! Monthly closing engine of the DCA programme (DFC-DCA-001 §7 and §8).
//!
//! Two methods coexist in the published history:
//! - `V1Liability` (August and September 2026): subscriptions were carried as a
//!   liability at nominal value and the price was chained on the NAV variation.
//! - `V2Capital` (from October 2026, BR-07 to BR-12): subscriptions are capital
//!   and buy units, split by the cut-off day into groups A and B.

use chrono::{Datelike, Duration, NaiveDate};
use rust_decimal::{Decimal, RoundingStrategy};
use rust_decimal_macros::dec;
use serde::{Deserialize, Serialize};

use crate::errors::{Error, Result, ValidationError};

/// Management fee provisioned each month: 3 % a year (BR-13).
pub const MONTHLY_FEE_RATE: Decimal = dec!(0.0025);

const UNIT_DECIMALS: u32 = 6;
const AMOUNT_DECIMALS: u32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClosingMethod {
    V1Liability,
    V2Capital,
}

impl ClosingMethod {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::V1Liability => "v1_liability",
            Self::V2Capital => "v2_capital",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "v1_liability" => Some(Self::V1Liability),
            "v2_capital" => Some(Self::V2Capital),
            _ => None,
        }
    }
}

/// Group of a payment inside the closing that processes it (BR-10).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CutoffGroup {
    /// Cashed in the closing month on or before the cut-off day, priced at this closing.
    A,
    /// Cashed in the previous month after the cut-off day, priced at the previous closing.
    B,
}

impl CutoffGroup {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::A => "A",
            Self::B => "B",
        }
    }
}

/// Amounts and prices: two decimals, half away from zero.
pub fn round_amount(value: Decimal) -> Decimal {
    value.round_dp_with_strategy(AMOUNT_DECIMALS, RoundingStrategy::MidpointAwayFromZero)
}

/// Units bought by `amount_gbp` at `price`, at six decimals. The legacy
/// method rounded them; the capital method truncates them, the residue staying
/// in the treasury (BR-11). Both reproduce the published closings.
pub fn units_for(amount_gbp: Decimal, price: Decimal, method: ClosingMethod) -> Decimal {
    let units = amount_gbp / price;
    let strategy = match method {
        ClosingMethod::V1Liability => RoundingStrategy::MidpointAwayFromZero,
        ClosingMethod::V2Capital => RoundingStrategy::ToZero,
    };
    units.round_dp_with_strategy(UNIT_DECIMALS, strategy)
}

pub fn first_of_month(date: NaiveDate) -> NaiveDate {
    date.with_day(1).unwrap_or(date)
}

pub fn next_month(date: NaiveDate) -> NaiveDate {
    let first = first_of_month(date);
    let (year, month) = if first.month() == 12 {
        (first.year() + 1, 1)
    } else {
        (first.year(), first.month() + 1)
    };
    NaiveDate::from_ymd_opt(year, month, 1).unwrap_or(first)
}

pub fn previous_month(date: NaiveDate) -> NaiveDate {
    first_of_month(first_of_month(date) - Duration::days(1))
}

/// Closing date of a period: the last calendar day of its month (BR-05).
pub fn month_end(date: NaiveDate) -> NaiveDate {
    next_month(date) - Duration::days(1)
}

/// Closing period that processes a payment cashed on `value_date`, and its
/// group (BR-09): on or before the cut-off it is processed in its own month,
/// after it in the next month at the price of its own month.
pub fn classify_payment(value_date: NaiveDate, cutoff_day: u32) -> (NaiveDate, CutoffGroup) {
    if value_date.day() <= cutoff_day {
        (first_of_month(value_date), CutoffGroup::A)
    } else {
        (next_month(value_date), CutoffGroup::B)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviousClosing {
    pub price: Decimal,
    pub nav: Decimal,
    pub total_assets: Decimal,
    pub accrued_fees: Decimal,
    pub units_close: Decimal,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PaymentInput {
    pub payment_id: String,
    pub user_id: Option<String>,
    /// Amount converted at the closing rate of the month it was cashed in, unrounded.
    pub amount_gbp: Decimal,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClosingInput {
    pub method: ClosingMethod,
    pub previous: PreviousClosing,
    /// Total assets of the operational portfolio before fees, subscription cash included.
    pub total_assets: Decimal,
    /// Opening assets of the fee base. Defaults to the previous total assets,
    /// plus the group B cash under the capital method.
    #[serde(default)]
    pub opening_assets: Option<Decimal>,
    /// Accrued fees actually paid out this month.
    #[serde(default)]
    pub fees_paid: Decimal,
    #[serde(default)]
    pub group_a: Vec<PaymentInput>,
    #[serde(default)]
    pub group_b: Vec<PaymentInput>,
    /// Legacy method only: outstanding subscriptions revalued at this closing.
    #[serde(default)]
    pub subscription_liability: Decimal,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UnitAllocation {
    pub payment_id: String,
    pub user_id: Option<String>,
    pub group: CutoffGroup,
    pub amount_gbp: Decimal,
    pub price: Decimal,
    pub units: Decimal,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClosingResult {
    pub method: ClosingMethod,
    pub total_assets: Decimal,
    pub opening_assets: Decimal,
    pub management_fee: Decimal,
    pub accrued_fees: Decimal,
    pub subscription_liability: Decimal,
    pub nav: Decimal,
    pub price: Decimal,
    /// Price variation of the month, in percent.
    pub return_pct: Decimal,
    pub group_a_gbp: Decimal,
    pub group_b_gbp: Decimal,
    pub units_open: Decimal,
    pub units_group_b: Decimal,
    pub units_group_a: Decimal,
    pub units_close: Decimal,
    pub allocations: Vec<UnitAllocation>,
}

fn invalid(message: &str) -> Error {
    Error::Validation(ValidationError::InvalidInput(message.to_string()))
}

fn allocate(
    payments: &[PaymentInput],
    group: CutoffGroup,
    price: Decimal,
    method: ClosingMethod,
) -> Vec<UnitAllocation> {
    payments
        .iter()
        .map(|p| UnitAllocation {
            payment_id: p.payment_id.clone(),
            user_id: p.user_id.clone(),
            group,
            amount_gbp: p.amount_gbp,
            price,
            units: units_for(p.amount_gbp, price, method),
        })
        .collect()
}

fn total_units(allocations: &[UnitAllocation]) -> Decimal {
    allocations.iter().map(|a| a.units).sum()
}

/// Computes a monthly closing from the previous one (BR-10 to BR-13).
pub fn compute_closing(input: &ClosingInput) -> Result<ClosingResult> {
    let previous = &input.previous;
    if previous.price <= Decimal::ZERO {
        return Err(invalid("The previous closing has no price"));
    }
    if input
        .group_a
        .iter()
        .chain(&input.group_b)
        .any(|p| p.amount_gbp <= Decimal::ZERO)
    {
        return Err(invalid(
            "Every processed payment needs a positive GBP amount",
        ));
    }
    let group_a_gbp: Decimal = input.group_a.iter().map(|p| p.amount_gbp).sum();
    let group_b_gbp: Decimal = input.group_b.iter().map(|p| p.amount_gbp).sum();

    let opening_assets = input.opening_assets.unwrap_or(match input.method {
        ClosingMethod::V1Liability => previous.total_assets,
        ClosingMethod::V2Capital => round_amount(previous.total_assets + group_b_gbp),
    });
    let management_fee =
        round_amount(MONTHLY_FEE_RATE * (opening_assets + input.total_assets) / dec!(2));
    let accrued_fees = previous.accrued_fees + management_fee - input.fees_paid;

    let (nav, price, subscription_liability, units_open, allocations) = match input.method {
        ClosingMethod::V1Liability => {
            if !input.group_b.is_empty() {
                return Err(invalid("The liability method has no group B"));
            }
            if previous.nav <= Decimal::ZERO {
                return Err(invalid("The previous closing has no NAV"));
            }
            let liability = round_amount(input.subscription_liability);
            let nav = input.total_assets - accrued_fees - liability;
            let price = round_amount(previous.price * nav / previous.nav);
            let allocations = allocate(&input.group_a, CutoffGroup::A, price, input.method);
            (nav, price, liability, previous.units_close, allocations)
        }
        ClosingMethod::V2Capital => {
            let mut allocations =
                allocate(&input.group_b, CutoffGroup::B, previous.price, input.method);
            let units_open = previous.units_close + total_units(&allocations);
            if units_open <= Decimal::ZERO {
                return Err(invalid("No units outstanding at the opening of the month"));
            }
            let price = round_amount(
                (input.total_assets - accrued_fees - round_amount(group_a_gbp)) / units_open,
            );
            if price <= Decimal::ZERO {
                return Err(invalid("The computed unit price is not positive"));
            }
            allocations.extend(allocate(
                &input.group_a,
                CutoffGroup::A,
                price,
                input.method,
            ));
            (
                input.total_assets - accrued_fees,
                price,
                Decimal::ZERO,
                units_open,
                allocations,
            )
        }
    };

    let units_group_b = total_units(
        &allocations
            .iter()
            .filter(|a| a.group == CutoffGroup::B)
            .cloned()
            .collect::<Vec<_>>(),
    );
    let units_group_a = total_units(
        &allocations
            .iter()
            .filter(|a| a.group == CutoffGroup::A)
            .cloned()
            .collect::<Vec<_>>(),
    );
    let return_pct = ((price / previous.price - Decimal::ONE) * dec!(100))
        .round_dp_with_strategy(4, RoundingStrategy::MidpointAwayFromZero);

    Ok(ClosingResult {
        method: input.method,
        total_assets: input.total_assets,
        opening_assets,
        management_fee,
        accrued_fees,
        subscription_liability,
        nav,
        price,
        return_pct,
        group_a_gbp,
        group_b_gbp,
        units_open,
        units_group_b,
        units_group_a,
        units_close: units_open + units_group_a,
        allocations,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn payment(id: &str, amount_gbp: Decimal) -> PaymentInput {
        PaymentInput {
            payment_id: id.to_string(),
            user_id: None,
            amount_gbp,
        }
    }

    fn date(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    fn as_previous(result: &ClosingResult) -> PreviousClosing {
        PreviousClosing {
            price: result.price,
            nav: result.nav,
            total_assets: result.total_assets,
            accrued_fees: result.accrued_fees,
            units_close: result.units_close,
        }
    }

    /// Replays the published closings DFC-NAV-DCA-2026-001 to 003.
    #[test]
    fn reproduces_the_published_closings() {
        let july = PreviousClosing {
            price: dec!(1000),
            nav: dec!(3580.35),
            total_assets: dec!(3580.35),
            accrued_fees: dec!(0),
            units_close: dec!(3.580350),
        };

        let august = compute_closing(&ClosingInput {
            method: ClosingMethod::V1Liability,
            previous: july,
            total_assets: dec!(4031.93),
            opening_assets: None,
            fees_paid: dec!(0),
            group_a: vec![payment("aug", dec!(300) * dec!(0.85742))],
            group_b: vec![],
            subscription_liability: dec!(300) * dec!(0.85742),
        })
        .unwrap();
        assert_eq!(august.management_fee, dec!(9.52));
        assert_eq!(august.nav, dec!(3765.18));
        assert_eq!(august.price, dec!(1051.62));
        assert_eq!(august.units_close, dec!(3.824950));

        let september = compute_closing(&ClosingInput {
            method: ClosingMethod::V1Liability,
            previous: as_previous(&august),
            total_assets: dec!(4195.19),
            opening_assets: None,
            fees_paid: dec!(0),
            group_a: vec![],
            group_b: vec![],
            subscription_liability: dec!(300) * dec!(0.85413),
        })
        .unwrap();
        assert_eq!(september.management_fee, dec!(10.28));
        assert_eq!(september.accrued_fees, dec!(19.80));
        assert_eq!(september.nav, dec!(3919.15));
        assert_eq!(september.price, dec!(1094.62));
        assert_eq!(september.units_close, dec!(3.824950));

        let october = compute_closing(&ClosingInput {
            method: ClosingMethod::V2Capital,
            previous: as_previous(&september),
            total_assets: dec!(4838.07),
            opening_assets: None,
            fees_paid: dec!(0),
            group_a: vec![payment("oct", dec!(300) * dec!(0.83340))],
            group_b: vec![payment("sep-end", dec!(1050) * dec!(0.85413))],
            subscription_liability: dec!(0),
        })
        .unwrap();
        assert_eq!(october.opening_assets, dec!(5092.03));
        assert_eq!(october.management_fee, dec!(12.41));
        assert_eq!(october.accrued_fees, dec!(32.21));
        assert_eq!(october.units_group_b, dec!(0.819313));
        assert_eq!(october.units_open, dec!(4.644263));
        assert_eq!(october.price, dec!(980.96));
        assert_eq!(october.units_group_a, dec!(0.254872));
        assert_eq!(october.units_close, dec!(4.899135));
        // INV-1: NAV = units x price, to the rounding precision.
        assert!((october.nav - october.units_close * october.price).abs() < dec!(0.05));
    }

    #[test]
    fn classifies_payments_around_the_cutoff() {
        assert_eq!(
            classify_payment(date(2026, 10, 25), 25),
            (date(2026, 10, 1), CutoffGroup::A)
        );
        assert_eq!(
            classify_payment(date(2026, 9, 28), 25),
            (date(2026, 10, 1), CutoffGroup::B)
        );
        assert_eq!(
            classify_payment(date(2026, 12, 30), 25),
            (date(2027, 1, 1), CutoffGroup::B)
        );
    }

    #[test]
    fn rejects_a_closing_without_units() {
        let input = ClosingInput {
            method: ClosingMethod::V2Capital,
            previous: PreviousClosing {
                price: dec!(1000),
                nav: dec!(0),
                total_assets: dec!(0),
                accrued_fees: dec!(0),
                units_close: dec!(0),
            },
            total_assets: dec!(100),
            opening_assets: None,
            fees_paid: dec!(0),
            group_a: vec![payment("a", dec!(100))],
            group_b: vec![],
            subscription_liability: dec!(0),
        };
        assert!(compute_closing(&input).is_err());
    }
}
