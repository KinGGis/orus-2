//! DCA programme of the shareholders module (specs DFC-DCA-001 / 002).
//!
//! Every operation is an "action" of a single registry, served to the admin UI
//! through `POST /dca/actions/{name}` and to AI agents as `dca_<name>` MCP tools,
//! so both always expose exactly the same capabilities.

use std::sync::Arc;

use axum::{
    body::Bytes,
    extract::{DefaultBodyLimit, Path, State},
    http::{header, HeaderMap, HeaderValue},
    response::{IntoResponse, Response},
    routing::{get, post, put},
    Extension, Json, Router,
};
use serde_json::{json, Map, Value};
use wealthfolio_storage_postgres::dca::DcaRepository;

use crate::{
    auth::SessionUser,
    error::{ApiError, ApiResult},
    main_lib::AppState,
};

pub const MCP_PREFIX: &str = "dca_";
const UI_ACTOR: &str = "admin-ui";

pub struct DcaAction {
    pub name: &'static str,
    pub description: &'static str,
    pub write: bool,
    pub schema: Value,
}

fn object(properties: Value, required: &[&str]) -> Value {
    json!({ "type": "object", "properties": properties, "required": required })
}

fn string(description: &str) -> Value {
    json!({ "type": "string", "description": description })
}

fn number(description: &str) -> Value {
    json!({ "type": "number", "description": description })
}

fn choice(values: &[&str]) -> Value {
    json!({ "type": "string", "enum": values })
}

fn merge(base: Value, extra: Value) -> Value {
    let mut map: Map<String, Value> = base.as_object().cloned().unwrap_or_default();
    if let Some(extra) = extra.as_object() {
        map.extend(extra.clone());
    }
    Value::Object(map)
}

const PERIOD: &str = "Closing month, YYYY-MM (or any date of the month)";
const PAYMENT_STATUSES: [&str; 5] = ["expected", "cashed", "unmatched", "rejected", "refunded"];
const SOURCE_QUALITIES: [&str; 3] = ["primary_auditable", "primary_partial", "secondary"];
const RECEIVABLE_STATUSES: [&str; 4] = ["not_applicable", "open", "settled", "impaired"];
const DOCUMENT_TYPES: [&str; 3] = ["nav_closing", "statement", "other"];
const SUPPORT_STATUSES: [&str; 3] = ["open", "answered", "closed"];

pub fn actions() -> Vec<DcaAction> {
    let period = || string(PERIOD);
    let payment_fields = json!({
        "userId": string("Shareholder id (omit for an unidentified payment)"),
        "amount": number("Amount received, in the payment currency"),
        "currency": string("GBP, EUR or USD (default GBP)"),
        "valueDate": string("Value date YYYY-MM-DD; drives the cut-off (day <= cut-off: same month, else next month)"),
        "fxRate": number("Rate to GBP (GBP per unit) when not GBP"),
        "amountGbp": number("GBP value, if already known"),
        "status": choice(&PAYMENT_STATUSES),
        "period": string("Override of the closing month the payment belongs to"),
        "expectedAmount": number("Expected amount"),
        "bankReference": string("Bank reference"),
        "receivingAccount": string("Receiving account"),
        "externalId": string("Bank transaction id"),
        "notes": string("Notes")
    });
    let charge_fields = json!({
        "label": string("Label of the charge"),
        "amount": number("Amount in its currency"),
        "currency": string("Currency (default GBP)"),
        "fxRate": number("Rate to GBP"),
        "amountGbp": number("GBP value, if known"),
        "allocation": choice(&["fund", "reinvoiced"]),
        "receivableStatus": choice(&RECEIVABLE_STATUSES),
        "receivableGbp": number("Receivable amount in GBP (reinvoiced charges)"),
        "chargeDate": string("Date YYYY-MM-DD"),
        "category": string("Category"),
        "counterparty": string("Counterparty"),
        "relatedParty": json!({ "type": "boolean" }),
        "decision": string("Decision reference"),
        "notes": string("Notes")
    });

    vec![
        // ---- Reads ----------------------------------------------------------
        DcaAction {
            name: "get_overview",
            description: "DCA programme dashboard: parameters, last closings, units in circulation, subscribers, open alerts count.",
            write: false,
            schema: object(json!({}), &[]),
        },
        DcaAction {
            name: "find_shareholders",
            description: "Search Orus shareholders (name or email) to get the userId of a subscriber.",
            write: false,
            schema: object(json!({ "query": string("Name or email fragment") }), &[]),
        },
        DcaAction {
            name: "list_subscribers",
            description: "DCA subscribers with commitment, certification (type, expiry, validity) and units held.",
            write: false,
            schema: object(
                json!({ "status": choice(&["prospect", "certified", "active", "suspended", "exited"]) }),
                &[],
            ),
        },
        DcaAction {
            name: "list_payments",
            description: "Subscription payments, filterable by closing month, status and subscriber.",
            write: false,
            schema: object(
                json!({ "period": period(), "status": choice(&PAYMENT_STATUSES), "userId": string("Shareholder id") }),
                &[],
            ),
        },
        DcaAction {
            name: "list_closings",
            description: "All monthly closings (NAV, unit price, units, fees, status draft/validated/published).",
            write: false,
            schema: object(json!({}), &[]),
        },
        DcaAction {
            name: "get_closing",
            description: "Full detail of one closing: pocket valuations, payments of groups A and B, controls.",
            write: false,
            schema: object(json!({ "period": period() }), &["period"]),
        },
        DcaAction {
            name: "get_register",
            description: "Unit register (ledger) with holdings per subscriber and the INV-3 gap between ledger and closing.",
            write: false,
            schema: object(json!({ "userId": string("Restrict to one shareholder") }), &[]),
        },
        DcaAction {
            name: "list_charges",
            description: "Programme charges, with reinvoiced receivables.",
            write: false,
            schema: object(
                json!({ "period": period(), "openReceivablesOnly": json!({ "type": "boolean" }) }),
                &[],
            ),
        },
        DcaAction {
            name: "list_internal_flows",
            description: "Transfers between pockets, with their costs.",
            write: false,
            schema: object(json!({ "period": period() }), &[]),
        },
        DcaAction {
            name: "list_pockets",
            description: "Pockets (sub-portfolios) composing the programme assets, with their latest valuation.",
            write: false,
            schema: object(json!({}), &[]),
        },
        DcaAction {
            name: "get_alerts",
            description: "Evaluates the control rules (AL-xx, REG-xx) and returns open alerts with their severity.",
            write: false,
            schema: object(json!({}), &[]),
        },
        DcaAction {
            name: "list_distributions",
            description: "Log of programme documents sent to shareholders.",
            write: false,
            schema: object(json!({ "userId": string("Shareholder id") }), &[]),
        },
        // ---- Writes ---------------------------------------------------------
        DcaAction {
            name: "update_program",
            description: "Updates programme parameters (cut-off day, fees, thresholds, conversion, status).",
            write: true,
            schema: object(
                json!({
                    "cutoffDay": json!({ "type": "integer", "minimum": 1, "maximum": 28 }),
                    "managementFeePct": number("Annual management fee, %"),
                    "performanceFeePct": number("Performance fee, %"),
                    "hurdleRatePct": number("Hurdle rate, %"),
                    "minMonthlyAmount": number("Minimum monthly subscription"),
                    "restatementThresholdPct": number("Restatement threshold, %"),
                    "reconciliationThresholdPct": number("Reconciliation threshold, %"),
                    "receivableThresholdClosings": json!({ "type": "integer" }),
                    "transferCostThresholdPct": number("Transfer cost threshold, %"),
                    "annualCostBudgetPct": number("Annual cost budget, %"),
                    "paymentReminderDays": json!({ "type": "integer" }),
                    "lockupYears": json!({ "type": "integer" }),
                    "conversionRatio": number("Conversion ratio: shares of the destination security per unit"),
                    "conversionDate": string("YYYY-MM-DD"),
                    "endMonth": string("YYYY-MM"),
                    "dilutionAlertThresholdPct": number("BR-33: alert when the projected dilution of current holders exceeds this %"),
                    "destinationTicker": string("Security the units are converted into at settlement"),
                    "g0Limits": json!({
                        "type": "object",
                        "description": "G0 limits checked before settlement (DFC-PARAM-001); only the keys given are changed",
                        "properties": {
                            "maxGrossLeverage": number("Max gross leverage, e.g. 2"),
                            "maxGrossExposurePct": number("Max gross exposure, %"),
                            "concentrationSoftPct": number("Concentration warning, %"),
                            "concentrationHardPct": number("Concentration hard limit, %"),
                            "drawdownStopPct": number("Drawdown stop, negative %")
                        }
                    }),
                    "status": string("Programme status"),
                    "notes": string("Notes")
                }),
                &[],
            ),
        },
        DcaAction {
            name: "upsert_subscriber",
            description: "Creates or updates the DCA subscription of a shareholder and their investor certification.",
            write: true,
            schema: object(
                json!({
                    "userId": string("Shareholder id (see find_shareholders)"),
                    "certificationType": choice(&["hnw", "sophisticated", "existing_shareholder"]),
                    "certificationDate": string("YYYY-MM-DD"),
                    "certificationExpiresAt": string("YYYY-MM-DD"),
                    "subscriberStatus": choice(&["prospect", "certified", "active", "suspended", "exited"]),
                    "commitmentStatus": choice(&["active", "suspended", "terminated"]),
                    "monthlyAmount": number("Monthly commitment"),
                    "currency": string("Commitment currency"),
                    "paymentCurrency": string("Payment currency"),
                    "startMonth": string("YYYY-MM"),
                    "endMonth": string("YYYY-MM"),
                    "entryDate": string("YYYY-MM-DD"),
                    "bankReference": string("Bank reference"),
                    "notes": string("Notes")
                }),
                &["userId"],
            ),
        },
        DcaAction {
            name: "record_payment",
            description: "Records a received subscription payment. Without userId it is kept as 'unmatched' until attributed.",
            write: true,
            schema: object(payment_fields.clone(), &["amount", "valueDate"]),
        },
        DcaAction {
            name: "update_payment",
            description: "Corrects or matches a payment (set userId to attribute it). Not allowed once its closing is published.",
            write: true,
            schema: object(merge(json!({ "paymentId": string("Payment id") }), payment_fields), &["paymentId"]),
        },
        DcaAction {
            name: "upsert_pocket",
            description: "Creates or updates a pocket (sub-portfolio) of the programme assets.",
            write: true,
            schema: object(
                json!({
                    "code": string("Unique pocket code"),
                    "label": string("Label"),
                    "nativeCurrency": string("Currency of the pocket"),
                    "valuationSource": string("Where the value comes from"),
                    "sourceQuality": choice(&SOURCE_QUALITIES),
                    "inOperationalScope": json!({ "type": "boolean" }),
                    "accountIds": json!({ "type": "array", "items": { "type": "string" } }),
                    "sortOrder": json!({ "type": "integer" })
                }),
                &["code"],
            ),
        },
        DcaAction {
            name: "set_pocket_valuation",
            description: "Values a pocket for a closing (GBP value, or native amount and rate). Frozen once published.",
            write: true,
            schema: object(
                json!({
                    "period": period(),
                    "pocketCode": string("Pocket code"),
                    "valueGbp": number("Value in GBP"),
                    "nativeAmount": number("Value in the pocket currency"),
                    "fxRate": number("Rate to GBP"),
                    "sourceQuality": choice(&SOURCE_QUALITIES),
                    "quoteDate": string("YYYY-MM-DD"),
                    "source": string("Source"),
                    "limitComment": string("Known limits of the valuation")
                }),
                &["period", "pocketCode"],
            ),
        },
        DcaAction {
            name: "record_charge",
            description: "Records a programme charge (borne by the fund or reinvoiced).",
            write: true,
            schema: object(merge(json!({ "period": period() }), charge_fields.clone()), &["period", "label", "amount"]),
        },
        DcaAction {
            name: "update_charge",
            description: "Updates a charge, e.g. settles a reinvoiced receivable.",
            write: true,
            schema: object(merge(json!({ "chargeId": string("Charge id") }), charge_fields), &["chargeId"]),
        },
        DcaAction {
            name: "record_internal_flow",
            description: "Records a transfer between two pockets and its costs (warns above the cost threshold).",
            write: true,
            schema: object(
                json!({
                    "period": period(),
                    "fromPocket": string("Source pocket code"),
                    "toPocket": string("Destination pocket code"),
                    "amount": number("Amount"),
                    "currency": string("Currency (default GBP)"),
                    "fxRate": number("Rate to GBP"),
                    "amountGbp": number("GBP value"),
                    "fees": number("Transfer costs"),
                    "feesCurrency": string("Currency of the costs"),
                    "feesFxRate": number("Rate to GBP of the costs"),
                    "feesGbp": number("Costs in GBP"),
                    "flowDate": string("YYYY-MM-DD"),
                    "justification": string("Why the transfer was made"),
                    "notes": string("Notes")
                }),
                &["period", "fromPocket", "toPocket", "amount"],
            ),
        },
        DcaAction {
            name: "update_internal_flow",
            description: "Updates the justification, date or notes of a transfer.",
            write: true,
            schema: object(
                json!({
                    "flowId": string("Flow id"),
                    "justification": string("Justification"),
                    "flowDate": string("YYYY-MM-DD"),
                    "notes": string("Notes")
                }),
                &["flowId"],
            ),
        },
        DcaAction {
            name: "compute_closing",
            description: "Computes (or recomputes) the draft closing of a month: NAV, unit price, units issued, fees, controls. \
                The previous closing must be published and every pocket valued.",
            write: true,
            schema: object(
                json!({
                    "period": period(),
                    "method": choice(&["v2_capital", "v1_liability"]),
                    "fxEurGbp": number("EUR->GBP closing rate"),
                    "fxUsdGbp": number("USD->GBP closing rate"),
                    "feesPaidGbp": number("Fees actually paid this month"),
                    "provisional": json!({ "type": "boolean" }),
                    "anomalyComment": string("Comment on anomalies"),
                    "documentReference": string("NAV statement reference")
                }),
                &["period"],
            ),
        },
        DcaAction {
            name: "validate_closing",
            description: "Validates a draft closing (four-eyes step before publication).",
            write: true,
            schema: object(json!({ "period": period(), "anomalyComment": string("Comment") }), &["period"]),
        },
        DcaAction {
            name: "reset_closing",
            description: "Sends a validated closing back to draft.",
            write: true,
            schema: object(json!({ "period": period() }), &["period"]),
        },
        DcaAction {
            name: "publish_closing",
            description: "Publishes a validated closing: issues the units to subscribers in the register. Irreversible.",
            write: true,
            schema: object(
                json!({ "period": period(), "documentReference": string("NAV statement reference") }),
                &["period"],
            ),
        },
        DcaAction {
            name: "attribute_units",
            description: "Attributes to a shareholder an unidentified payment (paymentId) or unallocated register line (ledgerId).",
            write: true,
            schema: object(
                json!({
                    "userId": string("Shareholder id"),
                    "paymentId": string("Payment id"),
                    "ledgerId": string("Register line id")
                }),
                &["userId"],
            ),
        },
        DcaAction {
            name: "reverse_unit_entry",
            description: "Reverses a register line with a compensating entry, optionally reassigning it to another shareholder.",
            write: true,
            schema: object(
                json!({
                    "ledgerId": string("Register line id"),
                    "reason": string("Reason of the reversal"),
                    "reassignToUserId": string("New holder")
                }),
                &["ledgerId", "reason"],
            ),
        },
        DcaAction {
            name: "log_distribution",
            description: "Logs a programme document sent to a shareholder (refused without a valid certification).",
            write: true,
            schema: object(
                json!({
                    "userId": string("Shareholder id"),
                    "documentType": string("e.g. nav_statement, unit_statement, term_sheet"),
                    "documentReference": string("Document reference"),
                    "period": period(),
                    "channel": string("email, portal…"),
                    "notes": string("Notes")
                }),
                &["userId", "documentType"],
            ),
        },
        // ---- Forecast (DFC-DCA-002 §3.2.5) -----------------------------------
        DcaAction {
            name: "list_forecasts",
            description: "History of the forecasts computed, with their scenarios.",
            write: false,
            schema: object(json!({}), &[]),
        },
        DcaAction {
            name: "get_forecast",
            description: "A stored forecast (default the latest): hypotheses, realised performance, \
                provisional estimate and the month-by-month projection of each scenario.",
            write: false,
            schema: object(json!({ "id": string("Forecast id") }), &[]),
        },
        DcaAction {
            name: "compute_forecast",
            description: "Projects the programme from the latest published closing to its end month, for at least \
                three performance scenarios: collection (active commitments with attrition, plus the pipeline \
                weighted by probability), unit price, units created, NAV, dilution of current holders, viability \
                of the cost budget and cash need. Hypotheses not given are taken from the previous forecast; \
                every computation is stored. The same hypotheses within 24 h return the stored forecast unless force.",
            write: true,
            schema: object(
                json!({
                    "scenarios": json!({
                        "type": "array",
                        "minItems": 3,
                        "description": "e.g. haut +2, central +0.4, bas -1 (% per month)",
                        "items": object(
                            json!({ "name": string("Scenario name"), "monthlyReturnPct": number("Monthly return, %") }),
                            &["name", "monthlyReturnPct"],
                        )
                    }),
                    "annualAttritionPct": number("Share of the commitments lost per year, %"),
                    "pipelineProbabilities": json!({
                        "type": "object",
                        "description": "Conversion probability (%) of each prospect or certified subscriber, keyed by userId or name",
                        "additionalProperties": { "type": "number" }
                    }),
                    "pipelineProbabilityPct": number("Default conversion probability of the pipeline, %"),
                    "pipeline": json!({
                        "type": "array",
                        "description": "Extra prospects not yet in Orus",
                        "items": object(
                            json!({
                                "label": string("Prospect"),
                                "monthlyAmountGbp": number("Monthly amount, GBP"),
                                "probabilityPct": number("Conversion probability, %"),
                                "startMonth": string("YYYY-MM-01"),
                                "endMonth": string("YYYY-MM-01")
                            }),
                            &["label", "monthlyAmountGbp", "probabilityPct"],
                        )
                    }),
                    "monthlyFixedChargesGbp": number("Fixed charges per month, GBP (default: average of the last 12 months)"),
                    "cashGbp": number("Starting cash, GBP (default: latest treasury valuation)"),
                    "minCashGbp": number("Minimum cash reserve, GBP"),
                    "dilutionAlertPct": number("Dilution alert threshold, % (default: programme parameter)"),
                    "horizonMonths": json!({ "type": "integer", "description": "Months projected (default: to the programme end month)" }),
                    "force": json!({ "type": "boolean", "description": "Recompute even if an identical forecast is less than 24 h old" })
                }),
                &[],
            ),
        },
        // ---- Settlement (DFC-DCA-002 §3.2.6) ---------------------------------
        DcaAction {
            name: "list_settlements",
            description: "Settlement batches (conversion of the units into the destination security).",
            write: false,
            schema: object(json!({}), &[]),
        },
        DcaAction {
            name: "get_settlement",
            description: "A settlement batch (default the current one) with its order lines, limit checks and cash need.",
            write: false,
            schema: object(json!({ "batchId": string("Batch id") }), &[]),
        },
        DcaAction {
            name: "get_settlement_orders",
            description: "Broker order file (CSV) of an approved settlement batch.",
            write: false,
            schema: object(json!({ "batchId": string("Batch id") }), &[]),
        },
        DcaAction {
            name: "plan_settlement",
            description: "Plans (or refreshes the planned) settlement: one line per holder of the register valued at \
                the latest published price, order sizes from the conversion ratio or the execution price, and the \
                cash need (alert above 50% of the NAV).",
            write: true,
            schema: object(
                json!({
                    "batchName": string("Batch name"),
                    "conversionDate": string("YYYY-MM-DD (default: programme conversion date)"),
                    "ticker": string("Destination security (default: programme destinationTicker)"),
                    "pricePerUnitGbp": number("Unit price used (default: latest published)"),
                    "executionPriceGbp": number("Expected price of the destination security, GBP"),
                    "conversionRatio": number("Shares per unit (default: programme parameter)"),
                    "cashAvailableGbp": number("Cash available, GBP (default: latest treasury valuation)"),
                    "notes": string("Notes")
                }),
                &[],
            ),
        },
        DcaAction {
            name: "check_settlement_limits",
            description: "Checks the five G0 limits after creation of the position (leverage, exposure, concentration, \
                drawdown, cost budget). A breached or missing metric blocks the approval (LIMIT_VIOLATED).",
            write: true,
            schema: object(
                json!({
                    "batchId": string("Batch id (default: current)"),
                    "grossLeverage": number("Gross leverage after creation"),
                    "grossExposurePct": number("Gross exposure after creation, %"),
                    "maxConcentrationPct": number("Largest position after creation, % of NAV"),
                    "drawdownPct": number("Current drawdown, % (negative)"),
                    "costRatioPct": number("Annual costs over NAV, % (default: last 12 months)")
                }),
                &[],
            ),
        },
        DcaAction {
            name: "approve_settlement",
            description: "CIO approval of the planned settlement; needs the limits checked without breach and every unit attributed.",
            write: true,
            schema: object(json!({ "batchId": string("Batch id (default: current)") }), &[]),
        },
        DcaAction {
            name: "start_settlement_execution",
            description: "Marks the approved settlement as being executed at the broker.",
            write: true,
            schema: object(json!({ "batchId": string("Batch id (default: current)") }), &[]),
        },
        DcaAction {
            name: "record_settlement_fill",
            description: "Records the broker execution of one order line.",
            write: true,
            schema: object(
                json!({
                    "itemId": string("Order line id"),
                    "orderStatus": choice(&["FILLED", "PARTIAL", "REJECTED"]),
                    "orderId": string("Broker order id"),
                    "fillPrice": number("Fill price"),
                    "fillQuantity": number("Quantity filled"),
                    "commissionGbp": number("Commission, GBP"),
                    "filledAt": string("Execution time, ISO 8601 (default now)"),
                    "notes": string("Notes")
                }),
                &["itemId", "orderStatus"],
            ),
        },
        DcaAction {
            name: "confirm_settlement_item",
            description: "Confirms a FILLED order line; the batch completes when every line is confirmed.",
            write: true,
            schema: object(json!({ "itemId": string("Order line id") }), &["itemId"]),
        },
        DcaAction {
            name: "cancel_settlement",
            description: "Cancels (reverses) a settlement batch that is not completed.",
            write: true,
            schema: object(
                json!({ "batchId": string("Batch id (default: current)"), "reason": string("Reason") }),
                &["reason"],
            ),
        },
        // ---- Investor portal (DFC-DCA-002 §3.1) ------------------------------
        DcaAction {
            name: "get_investor_portal",
            description: "What a subscriber sees in their portal: position, payments, closings and the documents \
                they may download.",
            write: false,
            schema: object(json!({ "userId": string("Shareholder id") }), &["userId"]),
        },
        DcaAction {
            name: "list_documents",
            description: "Programme documents deposited for the investor portal (without their content).",
            write: false,
            schema: object(
                json!({
                    "userId": string("Only the statements of this shareholder"),
                    "documentType": choice(&DOCUMENT_TYPES),
                    "period": period()
                }),
                &[],
            ),
        },
        DcaAction {
            name: "upload_document",
            description: "Deposits a programme document in the investor portal: a NAV closing (arrêté) for every \
                subscriber, or a personal statement (userId). Content in base64, 5 MB max; subscribers download it \
                only with a valid certification, and every download is audited.",
            write: true,
            schema: object(
                json!({
                    "documentType": choice(&DOCUMENT_TYPES),
                    "fileName": string("File name, e.g. DFC-NAV-DCA-2026-001.pdf"),
                    "contentBase64": string("File content in base64 (a data: URL is accepted)"),
                    "mimeType": string("Default application/pdf"),
                    "period": period(),
                    "userId": string("Shareholder id, for a personal statement"),
                    "title": string("Title shown to the investor (default: file name)"),
                    "reference": string("Document reference, e.g. DFC-NAV-DCA-2026-001"),
                    "published": json!({ "type": "boolean", "description": "Visible in the portal (default true)" })
                }),
                &["documentType", "fileName", "contentBase64"],
            ),
        },
        DcaAction {
            name: "update_document",
            description: "Renames, re-references, publishes or withdraws a portal document.",
            write: true,
            schema: object(
                json!({
                    "id": string("Document id"),
                    "title": string("Title"),
                    "reference": string("Reference"),
                    "published": json!({ "type": "boolean", "description": "Visible in the portal" })
                }),
                &["id"],
            ),
        },
        DcaAction {
            name: "delete_document",
            description: "Deletes a portal document.",
            write: true,
            schema: object(json!({ "id": string("Document id") }), &["id"]),
        },
        DcaAction {
            name: "list_faq",
            description: "FAQ entries of the investor portal.",
            write: false,
            schema: object(json!({}), &[]),
        },
        DcaAction {
            name: "upsert_faq",
            description: "Creates (without id) or updates an FAQ entry of the investor portal.",
            write: true,
            schema: object(
                json!({
                    "id": string("Entry id, to update"),
                    "question": string("Question"),
                    "answer": string("Answer"),
                    "sortOrder": json!({ "type": "integer", "description": "Display order" }),
                    "published": json!({ "type": "boolean", "description": "Visible in the portal (default true)" })
                }),
                &[],
            ),
        },
        DcaAction {
            name: "delete_faq",
            description: "Deletes an FAQ entry.",
            write: true,
            schema: object(json!({ "id": string("Entry id") }), &["id"]),
        },
        DcaAction {
            name: "list_support_requests",
            description: "Support requests sent by subscribers from the portal.",
            write: false,
            schema: object(
                json!({ "status": choice(&SUPPORT_STATUSES), "userId": string("Shareholder id") }),
                &[],
            ),
        },
        DcaAction {
            name: "respond_support_request",
            description: "Answers a support request (shown to the subscriber in the portal) or changes its status.",
            write: true,
            schema: object(
                json!({
                    "id": string("Request id"),
                    "response": string("Answer to the subscriber"),
                    "status": choice(&SUPPORT_STATUSES)
                }),
                &["id"],
            ),
        },
        DcaAction {
            name: "list_investor_preferences",
            description: "Communication preferences of the subscribers (language, frequency, channels, delivery).",
            write: false,
            schema: object(json!({ "userId": string("Shareholder id") }), &[]),
        },
        DcaAction {
            name: "list_portal_audit",
            description: "Audit trail of the investor portal: dashboard views, downloads, preference changes, \
                support requests.",
            write: false,
            schema: object(
                json!({
                    "userId": string("Shareholder id"),
                    "action": choice(&["view_dashboard", "download_document", "change_prefs", "contact_support"]),
                    "limit": json!({ "type": "integer", "description": "Max entries (default 200, max 1000)" })
                }),
                &[],
            ),
        },
    ]
}

pub fn find_action(name: &str) -> Option<DcaAction> {
    actions().into_iter().find(|a| a.name == name)
}

fn dispatch(
    repo: &DcaRepository,
    name: &str,
    args: &Value,
    actor: &str,
) -> wealthfolio_core::Result<Value> {
    match name {
        "get_overview" => repo.get_overview(),
        "find_shareholders" => repo.find_shareholders(args),
        "list_subscribers" => repo.list_subscribers(args),
        "list_payments" => repo.list_payments(args),
        "list_closings" => repo.list_closings(),
        "get_closing" => repo.get_closing(args),
        "get_register" => repo.get_register(args),
        "list_charges" => repo.list_charges(args),
        "list_internal_flows" => repo.list_internal_flows(args),
        "list_pockets" => repo.list_pockets(),
        "get_alerts" => repo.get_alerts(),
        "list_distributions" => repo.list_distributions(args),
        "update_program" => repo.update_program(args),
        "upsert_subscriber" => repo.upsert_subscriber(args),
        "record_payment" => repo.record_payment(args),
        "update_payment" => repo.update_payment(args, actor),
        "upsert_pocket" => repo.upsert_pocket(args),
        "set_pocket_valuation" => repo.set_pocket_valuation(args),
        "record_charge" => repo.record_charge(args, actor),
        "update_charge" => repo.update_charge(args),
        "record_internal_flow" => repo.record_internal_flow(args, actor),
        "update_internal_flow" => repo.update_internal_flow(args),
        "compute_closing" => repo.compute_closing(args),
        "validate_closing" => repo.validate_closing(args, actor),
        "reset_closing" => repo.reset_closing(args),
        "publish_closing" => repo.publish_closing(args, actor),
        "attribute_units" => repo.attribute_units(args),
        "reverse_unit_entry" => repo.reverse_unit_entry(args, actor),
        "log_distribution" => repo.log_distribution(args, actor),
        "list_forecasts" => repo.list_forecasts(),
        "get_forecast" => repo.get_forecast(args),
        "compute_forecast" => repo.compute_forecast(args, actor),
        "list_settlements" => repo.list_settlements(),
        "get_settlement" => repo.get_settlement(args),
        "get_settlement_orders" => repo.get_settlement_orders(args),
        "plan_settlement" => repo.plan_settlement(args, actor),
        "check_settlement_limits" => repo.check_settlement_limits(args, actor),
        "approve_settlement" => repo.approve_settlement(args, actor),
        "start_settlement_execution" => repo.start_settlement_execution(args),
        "record_settlement_fill" => repo.record_settlement_fill(args),
        "confirm_settlement_item" => repo.confirm_settlement_item(args, actor),
        "cancel_settlement" => repo.cancel_settlement(args, actor),
        "get_investor_portal" => repo.preview_investor_portal(args),
        "list_documents" => repo.list_documents(args),
        "upload_document" => repo.upload_document(args, actor),
        "update_document" => repo.update_document(args),
        "delete_document" => repo.delete_document(args),
        "list_faq" => repo.list_faq(),
        "upsert_faq" => repo.upsert_faq(args),
        "delete_faq" => repo.delete_faq(args),
        "list_support_requests" => repo.list_support_requests(args),
        "respond_support_request" => repo.respond_support_request(args, actor),
        "list_investor_preferences" => repo.list_investor_preferences(args),
        "list_portal_audit" => repo.list_portal_audit(args),
        other => Err(wealthfolio_core::Error::Unexpected(format!(
            "Unknown DCA action {other}"
        ))),
    }
}

/// Runs an action on a blocking thread (the repository uses synchronous diesel).
pub async fn run_action(
    state: &AppState,
    name: &str,
    args: Value,
    actor: &str,
) -> ApiResult<Value> {
    if find_action(name).is_none() {
        return Err(ApiError::NotFound);
    }
    let repo = state.dca_repository.clone().ok_or_else(|| {
        ApiError::NotImplemented("The DCA module requires the PostgreSQL storage".to_string())
    })?;
    let args = if args.is_null() { json!({}) } else { args };
    let (name, actor) = (name.to_string(), actor.to_string());
    tokio::task::spawn_blocking(move || dispatch(&repo, &name, &args, &actor))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
        .map_err(ApiError::from)
}

/// Documents are uploaded in base64 (up to 5 MB once decoded).
pub const MAX_ACTION_BODY_BYTES: usize = 10 * 1024 * 1024;

pub fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/dca/actions", get(list_actions))
        .route(
            "/dca/actions/{name}",
            post(post_action).layer(DefaultBodyLimit::max(MAX_ACTION_BODY_BYTES)),
        )
        .route("/dca/me", get(get_me))
        .route("/dca/me/documents/{id}", get(get_my_document))
        .route("/dca/me/preferences", put(put_my_preferences))
        .route("/dca/me/support", post(post_my_support_request))
}

/// Resource of the admin permission matrix (`role_permissions`) gating the programme.
const PERMISSION_RESOURCE: &str = "dca";

/// Returns the audit actor when the user's role holds the "dca" permission of
/// the admin permission matrix: `view` for reads, `edit` for writes. The
/// superadmin always may. Servers without Orus authentication (local/password
/// mode) have a single operator.
async fn authorize(state: &AppState, user: Option<&SessionUser>, write: bool) -> ApiResult<String> {
    if state.orus_auth.is_none() {
        return Ok(UI_ACTOR.to_string());
    }
    let permission = if write { "edit" } else { "view" };
    let denied = || {
        ApiError::Forbidden(format!(
            "Your role has no '{permission}' permission on the DCA programme"
        ))
    };
    let user = user.ok_or_else(denied)?;
    let actor = user
        .user_id
        .as_ref()
        .map_or_else(|| UI_ACTOR.to_string(), |id| format!("user:{id}"));
    if user.has_role(&["superadmin"]) {
        return Ok(actor);
    }
    let role = user.role.clone().ok_or_else(denied)?;
    let repo = state.dca_repository.clone().ok_or_else(|| {
        ApiError::NotImplemented("The DCA module requires the PostgreSQL storage".to_string())
    })?;
    let allowed = tokio::task::spawn_blocking(move || {
        repo.has_permission(&role, PERMISSION_RESOURCE, permission)
    })
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?
    .map_err(ApiError::from)?;
    if allowed {
        Ok(actor)
    } else {
        Err(denied())
    }
}

async fn list_actions(
    State(state): State<Arc<AppState>>,
    user: Option<Extension<SessionUser>>,
) -> ApiResult<Json<Value>> {
    authorize(&state, user.as_deref(), false).await?;
    Ok(Json(Value::Array(
        actions()
            .into_iter()
            .map(|a| json!({ "name": a.name, "description": a.description, "write": a.write, "inputSchema": a.schema }))
            .collect(),
    )))
}

async fn post_action(
    State(state): State<Arc<AppState>>,
    user: Option<Extension<SessionUser>>,
    Path(name): Path<String>,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    let write = find_action(&name).ok_or(ApiError::NotFound)?.write;
    let actor = authorize(&state, user.as_deref(), write).await?;
    let args = if body.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&body)
            .map_err(|e| ApiError::BadRequest(format!("Invalid JSON body: {e}")))?
    };
    run_action(&state, &name, args, &actor).await.map(Json)
}

/// Client address as forwarded by the hosting proxy, for the portal audit.
fn client_ip(headers: &HeaderMap) -> Option<String> {
    headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(',').next())
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// Runs an investor-portal operation for the signed-in subscriber, whatever
/// their role: it only ever reads or writes their own data.
async fn for_investor<T: Send + 'static>(
    state: &AppState,
    user: Option<Extension<SessionUser>>,
    headers: &HeaderMap,
    f: impl FnOnce(&DcaRepository, &str, Option<&str>) -> wealthfolio_core::Result<T> + Send + 'static,
) -> ApiResult<T> {
    let user_id = user
        .and_then(|Extension(u)| u.user_id)
        .ok_or_else(|| ApiError::Forbidden("No Orus user in this session".to_string()))?;
    let repo = state.dca_repository.clone().ok_or_else(|| {
        ApiError::NotImplemented("The DCA module requires the PostgreSQL storage".to_string())
    })?;
    let ip = client_ip(headers);
    tokio::task::spawn_blocking(move || f(&repo, &user_id, ip.as_deref()))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
        .map_err(ApiError::from)
}

/// Investor portal dashboard (DFC-DCA-002 §3.1.2).
async fn get_me(
    State(state): State<Arc<AppState>>,
    user: Option<Extension<SessionUser>>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    for_investor(&state, user, &headers, |repo, user_id, ip| {
        repo.get_investor_portal(user_id, ip)
    })
    .await
    .map(Json)
}

async fn get_my_document(
    State(state): State<Arc<AppState>>,
    user: Option<Extension<SessionUser>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let file = for_investor(&state, user, &headers, move |repo, user_id, ip| {
        repo.get_investor_document(user_id, &id, ip)
    })
    .await?;
    let file_name: String = file
        .file_name
        .chars()
        .map(|c| {
            if c.is_ascii_graphic() && c != '"' && c != '\\' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let content_type = HeaderValue::from_str(&file.mime_type)
        .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream"));
    let disposition = HeaderValue::from_str(&format!("attachment; filename=\"{file_name}\""))
        .unwrap_or_else(|_| HeaderValue::from_static("attachment"));
    Ok((
        [
            (header::CONTENT_TYPE, content_type),
            (header::CONTENT_DISPOSITION, disposition),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
        ],
        file.content,
    )
        .into_response())
}

async fn put_my_preferences(
    State(state): State<Arc<AppState>>,
    user: Option<Extension<SessionUser>>,
    headers: HeaderMap,
    Json(args): Json<Value>,
) -> ApiResult<Json<Value>> {
    for_investor(&state, user, &headers, move |repo, user_id, ip| {
        repo.update_investor_preferences(user_id, &args, ip)
    })
    .await
    .map(Json)
}

async fn post_my_support_request(
    State(state): State<Arc<AppState>>,
    user: Option<Extension<SessionUser>>,
    headers: HeaderMap,
    Json(args): Json<Value>,
) -> ApiResult<Json<Value>> {
    for_investor(&state, user, &headers, move |repo, user_id, ip| {
        repo.create_support_request(user_id, &args, ip)
    })
    .await
    .map(Json)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_action_is_dispatched_and_unique() {
        let names: Vec<_> = actions().iter().map(|a| a.name).collect();
        let mut sorted = names.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), names.len(), "duplicate DCA action");
        let source = include_str!("dca.rs");
        for name in names {
            assert!(
                source.contains(&format!("\"{name}\" => repo.")),
                "{name} is not dispatched"
            );
        }
    }

    #[test]
    fn reads_and_writes_are_flagged() {
        for action in actions() {
            let reads = action.name.starts_with("get_")
                || action.name.starts_with("list_")
                || action.name.starts_with("find_");
            assert_eq!(action.write, !reads, "{}", action.name);
            assert_eq!(action.schema["type"], "object");
        }
    }
}
