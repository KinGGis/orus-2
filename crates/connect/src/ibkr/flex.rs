//! Cash movements from IBKR's Flex Web Service.
//!
//! The MCP server only exposes market trades, so dividends, withholding tax,
//! interest and fees come from an Activity Flex Query the user configures
//! once in IBKR (section "Cash Transactions"). The service is two-step: a
//! `SendRequest` returns a reference code, then `GetStatement` returns the XML
//! report once IBKR has generated it.

use std::time::Duration;

use quick_xml::events::Event;
use quick_xml::Reader;

use wealthfolio_core::errors::{Error, Result};

use super::client::IBKR_SOURCE_SYSTEM;
use crate::broker::{
    AccountUniversalActivity, AccountUniversalActivityCurrency, AccountUniversalActivitySymbol,
};

const FLEX_BASE_URL: &str =
    "https://ndcdyn.interactivebrokers.com/AccountManagement/FlexWebService";
/// IBKR rejects requests without a user agent.
const FLEX_USER_AGENT: &str = "Orus/1.0";
/// IBKR allows one request per second per token.
const POLL_INTERVAL: Duration = Duration::from_secs(3);
const MAX_POLLS: usize = 20;
/// Error codes IBKR documents as "try again shortly".
const RETRYABLE_CODES: [&str; 9] = [
    "1001", "1004", "1005", "1006", "1007", "1008", "1009", "1018", "1019",
];

/// Credentials of the Flex Web Service.
#[derive(Debug, Clone)]
pub struct FlexConfig {
    pub token: String,
    pub query_id: String,
}

/// A `CashTransaction` row of the Flex report, as IBKR spells it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FlexCashTransaction {
    pub transaction_id: Option<String>,
    pub tx_type: String,
    pub amount: f64,
    pub currency: Option<String>,
    pub symbol: Option<String>,
    pub description: Option<String>,
    pub date: Option<String>,
    pub level_of_detail: Option<String>,
}

/// Download the Flex report and return its cash movements as activities.
pub async fn fetch_cash_activities(
    http: &reqwest::Client,
    config: &FlexConfig,
) -> Result<Vec<AccountUniversalActivity>> {
    let xml = fetch_statement(http, config).await?;
    let activities: Vec<_> = parse_cash_transactions(&xml)?
        .iter()
        .filter_map(map_cash_transaction)
        .collect();
    log::info!("IBKR Flex: loaded {} cash movements", activities.len());
    Ok(activities)
}

async fn fetch_statement(http: &reqwest::Client, config: &FlexConfig) -> Result<String> {
    let sent = get_text(
        http,
        &format!("{FLEX_BASE_URL}/SendRequest"),
        &[("t", &config.token), ("q", &config.query_id), ("v", "3")],
    )
    .await?;
    let envelope = parse_envelope(&sent)?;
    if envelope.status.as_deref() != Some("Success") {
        return Err(flex_error(&envelope));
    }
    let reference = envelope
        .reference_code
        .ok_or_else(|| Error::Unexpected("IBKR Flex: no reference code".to_string()))?;
    let url = envelope
        .url
        .unwrap_or_else(|| format!("{FLEX_BASE_URL}/GetStatement"));

    for _ in 0..MAX_POLLS {
        tokio::time::sleep(POLL_INTERVAL).await;
        let body = get_text(
            http,
            &url,
            &[("t", &config.token), ("q", &reference), ("v", "3")],
        )
        .await?;
        if !body.contains("<FlexStatementResponse") {
            return Ok(body);
        }
        let envelope = parse_envelope(&body)?;
        let retryable = envelope
            .error_code
            .as_deref()
            .is_some_and(|code| RETRYABLE_CODES.contains(&code));
        if !retryable {
            return Err(flex_error(&envelope));
        }
    }
    Err(Error::Unexpected(
        "IBKR Flex: the report was still being generated after a minute".to_string(),
    ))
}

async fn get_text(http: &reqwest::Client, url: &str, query: &[(&str, &str)]) -> Result<String> {
    let response = http
        .get(url)
        .query(query)
        .header(reqwest::header::USER_AGENT, FLEX_USER_AGENT)
        .send()
        .await
        .map_err(|e| Error::Unexpected(format!("IBKR Flex request failed: {e}")))?;
    let status = response.status();
    let body = response
        .text()
        .await
        .map_err(|e| Error::Unexpected(format!("IBKR Flex response unreadable: {e}")))?;
    if !status.is_success() {
        return Err(Error::Unexpected(format!("IBKR Flex answered {status}")));
    }
    Ok(body)
}

#[derive(Debug, Default)]
struct FlexEnvelope {
    status: Option<String>,
    reference_code: Option<String>,
    url: Option<String>,
    error_code: Option<String>,
    error_message: Option<String>,
}

fn flex_error(envelope: &FlexEnvelope) -> Error {
    Error::Unexpected(format!(
        "IBKR Flex error {}: {}",
        envelope.error_code.as_deref().unwrap_or("?"),
        envelope.error_message.as_deref().unwrap_or("unknown")
    ))
}

fn parse_envelope(xml: &str) -> Result<FlexEnvelope> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);
    let mut envelope = FlexEnvelope::default();
    let mut current: Option<String> = None;
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                current = Some(String::from_utf8_lossy(e.name().as_ref()).into_owned());
            }
            Ok(Event::Text(t)) => {
                let text = t
                    .decode()
                    .map_err(|e| Error::Unexpected(format!("IBKR Flex XML: {e}")))?
                    .into_owned();
                match current.as_deref() {
                    Some("Status") => envelope.status = Some(text),
                    Some("ReferenceCode") => envelope.reference_code = Some(text),
                    Some("Url") => envelope.url = Some(text),
                    Some("ErrorCode") => envelope.error_code = Some(text),
                    Some("ErrorMessage") => envelope.error_message = Some(text),
                    _ => {}
                }
            }
            Ok(Event::End(_)) => current = None,
            Ok(Event::Eof) => break,
            Err(e) => return Err(Error::Unexpected(format!("IBKR Flex XML: {e}"))),
            _ => {}
        }
    }
    Ok(envelope)
}

/// Extract every detail `CashTransaction` row of a Flex statement.
pub fn parse_cash_transactions(xml: &str) -> Result<Vec<FlexCashTransaction>> {
    let mut reader = Reader::from_str(xml);
    let mut rows = Vec::new();
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) | Ok(Event::Empty(e))
                if e.name().as_ref() == b"CashTransaction" =>
            {
                let mut row = FlexCashTransaction::default();
                for attr in e.attributes().flatten() {
                    let value = attr
                        .unescape_value()
                        .map_err(|e| Error::Unexpected(format!("IBKR Flex XML: {e}")))?
                        .trim()
                        .to_string();
                    let value = (!value.is_empty()).then_some(value);
                    match attr.key.as_ref() {
                        b"transactionID" => row.transaction_id = value,
                        b"type" => row.tx_type = value.unwrap_or_default(),
                        b"amount" => row.amount = value.and_then(|v| v.parse().ok()).unwrap_or(0.0),
                        b"currency" => row.currency = value,
                        b"symbol" => row.symbol = value,
                        b"description" => row.description = value,
                        b"dateTime" => row.date = value.or(row.date.take()),
                        b"settleDate" => row.date = row.date.take().or(value),
                        b"levelOfDetail" => row.level_of_detail = value,
                        _ => {}
                    }
                }
                // A query may include summary rows next to the details; keeping
                // both would count every movement twice.
                let is_detail = row
                    .level_of_detail
                    .as_deref()
                    .is_none_or(|level| level.eq_ignore_ascii_case("DETAIL"));
                if is_detail {
                    rows.push(row);
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(Error::Unexpected(format!("IBKR Flex XML: {e}"))),
            _ => {}
        }
    }
    Ok(rows)
}

/// Activity type for an IBKR cash transaction. Amounts are signed by IBKR and
/// stored unsigned here, so the direction picks the type.
///
/// Deposits and withdrawals are left out: the NAV import already derives
/// external flows from IBKR's own returns, and importing them twice would
/// double the net contribution.
fn classify(tx_type: &str, amount: f64) -> Option<(&'static str, Option<&'static str>)> {
    let kind = tx_type.to_ascii_lowercase();
    let inflow = amount > 0.0;
    if kind.contains("deposit") || kind.contains("withdrawal") || amount == 0.0 {
        return None;
    }
    if kind.contains("withholding") {
        return Some(if inflow {
            ("CREDIT", Some("REFUND"))
        } else {
            ("TAX", None)
        });
    }
    if kind.contains("dividend") {
        return Some(if inflow {
            ("DIVIDEND", None)
        } else {
            ("FEE", None)
        });
    }
    if kind.contains("interest") {
        return Some(if inflow {
            ("INTEREST", None)
        } else {
            ("FEE", None)
        });
    }
    if kind.contains("fee") || kind.contains("commission") {
        return Some(if inflow {
            ("CREDIT", Some("REBATE"))
        } else {
            ("FEE", None)
        });
    }
    None
}

/// `yyyyMMdd`, `yyyyMMdd;HHmmss` or `yyyy-MM-dd[...]` to `yyyy-MM-dd`.
fn normalize_date(raw: &str) -> Option<String> {
    let digits: String = raw.chars().take_while(|c| *c != ';' && *c != ' ').collect();
    let compact: String = digits.chars().filter(char::is_ascii_digit).collect();
    if compact.len() < 8 {
        return None;
    }
    Some(format!(
        "{}-{}-{}",
        &compact[..4],
        &compact[4..6],
        &compact[6..8]
    ))
}

fn activity_uuid(key: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(format!("{IBKR_SOURCE_SYSTEM}:cash:{key}").as_bytes());
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    uuid::Builder::from_custom_bytes(bytes)
        .into_uuid()
        .to_string()
}

fn map_cash_transaction(tx: &FlexCashTransaction) -> Option<AccountUniversalActivity> {
    let Some((activity_type, subtype)) = classify(&tx.tx_type, tx.amount) else {
        log::info!(
            "IBKR Flex: skipped cash transaction of type '{}'",
            tx.tx_type
        );
        return None;
    };
    let date = tx.date.as_deref().and_then(normalize_date)?;
    let key = tx.transaction_id.clone().unwrap_or_else(|| {
        format!(
            "{}|{}|{}|{}|{}",
            date,
            tx.tx_type,
            tx.amount,
            tx.currency.as_deref().unwrap_or(""),
            tx.description.as_deref().unwrap_or("")
        )
    });
    let currency = tx
        .currency
        .clone()
        .map(|code| AccountUniversalActivityCurrency {
            code: Some(code),
            ..Default::default()
        });

    Some(AccountUniversalActivity {
        id: Some(activity_uuid(&key)),
        symbol: tx
            .symbol
            .clone()
            .map(|symbol| AccountUniversalActivitySymbol {
                symbol: Some(symbol.clone()),
                raw_symbol: Some(symbol),
                currency: currency.clone(),
                ..Default::default()
            }),
        amount: Some(tx.amount),
        currency,
        activity_type: Some(activity_type.to_string()),
        subtype: subtype.map(str::to_string),
        raw_type: Some(tx.tx_type.clone()),
        description: tx.description.clone(),
        trade_date: Some(format!("{date}T00:00:00Z")),
        settlement_date: Some(format!("{date}T00:00:00Z")),
        institution: Some("Interactive Brokers".to_string()),
        external_reference_id: Some(key.clone()),
        provider_type: Some(IBKR_SOURCE_SYSTEM.to_string()),
        source_system: Some(IBKR_SOURCE_SYSTEM.to_string()),
        source_record_id: Some(format!("cash:{key}")),
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const STATEMENT: &str = r#"<FlexQueryResponse queryName="Orus" type="AF">
<FlexStatements count="1"><FlexStatement accountId="U1">
<CashTransactions>
<CashTransaction currency="USD" symbol="AAPL" description="AAPL CASH DIVIDEND" dateTime="20261114;202000" amount="12.5" type="Dividends" transactionID="101" levelOfDetail="DETAIL" />
<CashTransaction currency="USD" symbol="AAPL" description="AAPL - US TAX" dateTime="20261114" amount="-1.88" type="Withholding Tax" transactionID="102" levelOfDetail="DETAIL" />
<CashTransaction currency="USD" symbol="" description="USD DEBIT INT FOR NOV-2026" dateTime="2026-12-03" amount="-4.10" type="Broker Interest Paid" transactionID="103" levelOfDetail="DETAIL" />
<CashTransaction currency="USD" description="SUMMARY" dateTime="20261130" amount="-4.10" type="Broker Interest Paid" levelOfDetail="SUMMARY" />
<CashTransaction currency="GBP" description="CASH RECEIPTS" dateTime="20261105" amount="1000" type="Deposits/Withdrawals" transactionID="104" />
</CashTransactions>
</FlexStatement></FlexStatements></FlexQueryResponse>"#;

    #[test]
    fn parses_detail_rows_only() {
        let rows = parse_cash_transactions(STATEMENT).unwrap();
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0].tx_type, "Dividends");
        assert_eq!(rows[1].amount, -1.88);
        assert_eq!(rows[2].symbol, None);
    }

    #[test]
    fn maps_income_and_charges_but_not_deposits() {
        let activities: Vec<_> = parse_cash_transactions(STATEMENT)
            .unwrap()
            .iter()
            .filter_map(map_cash_transaction)
            .collect();
        let types: Vec<_> = activities
            .iter()
            .map(|a| a.activity_type.as_deref().unwrap())
            .collect();
        assert_eq!(types, ["DIVIDEND", "TAX", "FEE"]);
        assert_eq!(
            activities[0].trade_date.as_deref(),
            Some("2026-11-14T00:00:00Z")
        );
        assert_eq!(
            activities[2].trade_date.as_deref(),
            Some("2026-12-03T00:00:00Z")
        );
        assert_eq!(
            activities[1].id,
            map_cash_transaction(&parse_cash_transactions(STATEMENT).unwrap()[1])
                .unwrap()
                .id
        );
    }

    #[test]
    fn reversals_and_refunds_follow_the_sign() {
        assert_eq!(
            classify("Withholding Tax", 2.0),
            Some(("CREDIT", Some("REFUND")))
        );
        assert_eq!(
            classify("Broker Interest Received", 1.0),
            Some(("INTEREST", None))
        );
        assert_eq!(classify("Other Fees", -3.0), Some(("FEE", None)));
        assert_eq!(classify("Price Adjustments", -3.0), None);
    }

    #[test]
    fn reads_the_send_request_envelope() {
        let env = parse_envelope(
            "<FlexStatementResponse timestamp=\"x\"><Status>Warn</Status><ErrorCode>1019</ErrorCode><ErrorMessage>Statement generation in progress.</ErrorMessage></FlexStatementResponse>",
        )
        .unwrap();
        assert_eq!(env.status.as_deref(), Some("Warn"));
        assert_eq!(env.error_code.as_deref(), Some("1019"));
    }
}
