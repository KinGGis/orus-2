//! Classification hints derived from IBKR's own contract data.
//!
//! IBKR positions arrive as bare tickers, so the market-data enrichment that
//! classifies other assets never resolves them. These helpers turn what IBKR
//! does know (listing exchange, description, investment themes) into taxonomy
//! decisions.

use serde_json::Value;

/// Contract metadata from `search_contracts`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct IbkrContractInfo {
    pub exchange: Option<String>,
    pub description: Option<String>,
    /// Country of the *listing*, not of the issuer.
    pub country_code: Option<String>,
}

/// Pick the result of a `search_contracts` payload matching `contract_id`.
pub fn parse_contract_info(payload: &Value, contract_id: i64) -> Option<IbkrContractInfo> {
    let result =
        payload.get("results")?.as_array()?.iter().find(|r| {
            r.get("underlying_contract_id").and_then(Value::as_i64) == Some(contract_id)
        })?;
    let text = |key: &str| {
        result
            .get(key)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(String::from)
    };
    Some(IbkrContractInfo {
        exchange: text("exchange"),
        description: text("description"),
        country_code: text("country_code"),
    })
}

/// Theme names of a `get_company_themes` payload, in IBKR's ranking order.
pub fn parse_theme_names(payload: &Value) -> Vec<String> {
    payload
        .get("linked_themes")
        .and_then(Value::as_array)
        .map(|themes| {
            themes
                .iter()
                .filter_map(|t| t.get("name").and_then(Value::as_str).map(String::from))
                .collect()
        })
        .unwrap_or_default()
}

/// Yahoo resolves non-US listings only with the exchange suffix, which our
/// quote context derives from the MIC.
pub fn exchange_to_mic(exchange: &str) -> Option<&'static str> {
    match exchange.to_uppercase().as_str() {
        "SBF" => Some("XPAR"),
        "LSE" | "LSEETF" => Some("XLON"),
        "IBIS" | "IBIS2" => Some("XETR"),
        "FWB" | "FWB2" => Some("XFRA"),
        "AEB" => Some("XAMS"),
        "BVME" | "BVME.ETF" => Some("XMIL"),
        "EBS" | "SWX" => Some("XSWX"),
        "ENEXT.BE" => Some("XBRU"),
        "BM" => Some("XMAD"),
        "SFB" => Some("XSTO"),
        "CPH" => Some("XCSE"),
        "OSE" => Some("XOSL"),
        "HEX" => Some("XHEL"),
        "VSE" => Some("XWBO"),
        "SEHK" => Some("XHKG"),
        "ASX" => Some("XASX"),
        "TSEJ" => Some("XTKS"),
        "TSE" => Some("XTSE"),
        _ => None,
    }
}

/// Venues listing foreign shares as a secondary line: their country says
/// nothing about the issuer (Seiko Epson trades in Frankfurt).
fn is_secondary_venue(exchange: &str) -> bool {
    matches!(
        exchange.to_uppercase().as_str(),
        "FWB" | "FWB2" | "SWB" | "PINK" | "VALUE"
    )
}

/// Listing country, when it can stand for the issuer's country.
pub fn issuer_country_code(info: &IbkrContractInfo) -> Option<&str> {
    let description = info.description.as_deref().unwrap_or_default();
    if is_depositary_receipt(description) || looks_like_fund(description) {
        return None;
    }
    if info.exchange.as_deref().is_some_and(is_secondary_venue) {
        return None;
    }
    info.country_code.as_deref()
}

fn tokens(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(str::to_uppercase)
}

/// "SANOFI-ADR", "NATWEST GROUP PLC -SPON ADR", "AEGON LTD-NY REG SHR".
pub fn is_depositary_receipt(description: &str) -> bool {
    tokens(description).any(|t| t == "ADR" || t == "GDR")
        || description.to_uppercase().contains("NY REG")
}

const FUND_MARKERS: &[&str] = &[
    "ETF",
    "UCITS",
    "ISHARES",
    "AMUNDI",
    "VANGUARD",
    "XTRACKERS",
    "LYXOR",
    "INVESCO",
    "SPDR",
    "WISDOMTREE",
];

pub fn looks_like_fund(description: &str) -> bool {
    tokens(description).any(|t| FUND_MARKERS.contains(&t.as_str()))
}

/// Asset class of a fund, from its name when it says more than "ETF".
pub fn fund_asset_class(description: &str) -> Option<&'static str> {
    let upper = description.to_uppercase();
    if ["BOND", "TREASURY", "GOVT", "AGGREGATE", "OBLIG"]
        .iter()
        .any(|k| upper.contains(k))
    {
        return Some("FIXED_INCOME");
    }
    if ["GOLD", "SILVER", "COMMODIT"]
        .iter()
        .any(|k| upper.contains(k))
    {
        return Some("COMMODITIES");
    }
    None
}

/// Ordered: the first keyword found in a theme decides its GICS sector, so
/// the specific entries precede the generic ones they contain.
const THEME_KEYWORDS: &[(&str, &str)] = &[
    ("renewable", "55"),
    ("utilit", "55"),
    ("real estate", "60"),
    ("reit", "60"),
    // GICS files discounters and warehouse clubs under Consumer Staples.
    ("general merchandise", "30"),
    ("discount retail", "30"),
    ("grocery", "30"),
    ("beverage", "30"),
    ("food", "30"),
    ("coffee", "30"),
    ("fragrance", "30"),
    ("beauty", "30"),
    ("personal care", "30"),
    ("consumer goods", "30"),
    ("tobacco", "30"),
    ("household", "30"),
    ("drug", "35"),
    ("pharma", "35"),
    ("biotech", "35"),
    ("medical", "35"),
    ("health", "35"),
    ("clinical", "35"),
    ("oncolog", "35"),
    ("diagnostic", "35"),
    ("bank", "40"),
    ("insurance", "40"),
    ("lending", "40"),
    ("credit", "40"),
    ("payment", "40"),
    ("investment", "40"),
    ("asset management", "40"),
    ("market intermediation", "40"),
    ("annuit", "40"),
    ("mortgage", "40"),
    ("brokerage", "40"),
    ("semiconductor", "45"),
    ("software", "45"),
    ("cloud", "45"),
    ("computing", "45"),
    ("cybersecurity", "45"),
    ("telecom", "50"),
    ("media", "50"),
    ("search engine", "50"),
    ("internet", "50"),
    ("digital marketing", "50"),
    ("advertising", "50"),
    ("entertainment", "50"),
    ("oil", "10"),
    ("natural gas", "10"),
    ("energy", "10"),
    ("mining", "15"),
    ("metal", "15"),
    ("chemical", "15"),
    ("steel", "15"),
    ("aerospace", "20"),
    ("defense", "20"),
    ("machinery", "20"),
    ("power distribution", "20"),
    ("electrical equipment", "20"),
    ("building", "20"),
    ("construction", "20"),
    ("industrial", "20"),
    ("airline", "20"),
    ("logistics", "20"),
    ("retail", "25"),
    ("luxury", "25"),
    ("apparel", "25"),
    ("automo", "25"),
    ("hotel", "25"),
    ("restaurant", "25"),
];

fn theme_to_gics(theme: &str) -> Option<&'static str> {
    let lower = theme.to_lowercase();
    THEME_KEYWORDS
        .iter()
        .find(|(keyword, _)| lower.contains(keyword))
        .map(|(_, gics)| *gics)
}

/// GICS sector most of the company's top three themes point to; ties go to
/// the better-ranked theme. A single theme can mislead: Legrand's first one
/// is "Data Centers", its business is power equipment.
pub fn themes_to_gics(themes: &[String]) -> Option<&'static str> {
    let sectors: Vec<&'static str> = themes
        .iter()
        .take(3)
        .filter_map(|t| theme_to_gics(t))
        .collect();
    sectors.iter().copied().max_by_key(|candidate| {
        let votes = sectors.iter().filter(|s| *s == candidate).count();
        let first_rank = sectors
            .iter()
            .position(|s| s == candidate)
            .unwrap_or(usize::MAX);
        (votes, std::cmp::Reverse(first_rank))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn themes(names: &[&str]) -> Vec<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn themes_map_to_the_expected_gics_sector() {
        let cases = [
            (
                vec!["Medicinal Drugs", "Oncology Drugs", "Biologic Drugs"],
                "35",
            ),
            (
                vec![
                    "Diversified Mining",
                    "Precious Metals Mining",
                    "Silver Mining",
                ],
                "15",
            ),
            (
                vec!["Market Intermediation", "Credit Cards", "Credit & Lending"],
                "40",
            ),
            (
                vec![
                    "General Merchandise Retail",
                    "Discount Retail",
                    "Grocery Retail",
                ],
                "30",
            ),
            (
                vec![
                    "Discount Retail",
                    "General Merchandise Retail",
                    "Retail Media",
                ],
                "30",
            ),
            (
                vec![
                    "Life Insurance",
                    "Mortgage Investment",
                    "Risk Transfer Insurance",
                ],
                "40",
            ),
            (
                vec![
                    "Search Engine Services",
                    "Digital Marketing Technology",
                    "Cloud Infrastructure",
                ],
                "50",
            ),
            (
                vec![
                    "Fragrance",
                    "Beauty & Personal Care Products",
                    "Consumer Goods Distribution",
                ],
                "30",
            ),
            (
                vec![
                    "Coffee",
                    "Beverage Manufacturing",
                    "Consumer Goods Distribution",
                ],
                "30",
            ),
            (
                vec![
                    "Data Centers",
                    "Power Distribution Equipment",
                    "Building Components",
                ],
                "20",
            ),
        ];
        for (names, expected) in cases {
            assert_eq!(themes_to_gics(&themes(&names)), Some(expected), "{names:?}");
        }
    }

    #[test]
    fn no_theme_means_no_sector() {
        assert_eq!(themes_to_gics(&[]), None);
        assert_eq!(themes_to_gics(&themes(&["Data Centers"])), None);
    }

    #[test]
    fn detects_depositary_receipts_and_funds() {
        assert!(is_depositary_receipt("SANOFI-ADR"));
        assert!(is_depositary_receipt("NATWEST GROUP PLC -SPON ADR"));
        assert!(is_depositary_receipt("AEGON LTD-NY REG SHR"));
        assert!(!is_depositary_receipt("LEGRAND SA"));
        assert!(!is_depositary_receipt("ADRIATIC METALS"));
        assert!(looks_like_fund("ISHARES FTSE MIB ACC"));
        assert!(looks_like_fund("AMUNDI CAC 40"));
        assert!(!looks_like_fund("COSTCO WHOLESALE CORP"));
    }

    #[test]
    fn listing_country_is_used_only_when_it_is_the_issuers() {
        let info = |exchange: &str, description: &str, country: &str| IbkrContractInfo {
            exchange: Some(exchange.into()),
            description: Some(description.into()),
            country_code: Some(country.into()),
        };
        assert_eq!(
            issuer_country_code(&info("SBF", "LEGRAND SA", "FR")),
            Some("FR")
        );
        assert_eq!(issuer_country_code(&info("NYSE", "SANOFI-ADR", "US")), None);
        assert_eq!(
            issuer_country_code(&info("FWB", "SEIKO EPSON CORP", "DE")),
            None
        );
        assert_eq!(
            issuer_country_code(&info("BVME", "ISHARES FTSE MIB ACC", "DE")),
            None
        );
    }

    #[test]
    fn parses_the_contract_matching_the_position() {
        let payload = json!({"results": [
            {"underlying_contract_id": 35150706, "exchange": "LSE", "description": "BLOOMSBURY PUBLISHING PLC", "country_code": "GB"},
            {"underlying_contract_id": 5111, "exchange": "NYSE", "description": "BRISTOL-MYERS SQUIBB CO", "country_code": "US"},
            {"issuer": "e1416559", "description": "Bristol-Myers Squibb Co"}
        ]});
        let info = parse_contract_info(&payload, 5111).unwrap();
        assert_eq!(info.exchange.as_deref(), Some("NYSE"));
        assert_eq!(info.country_code.as_deref(), Some("US"));
        assert_eq!(parse_contract_info(&payload, 1), None);

        let themes =
            json!({"linked_themes": [{"name": "Medicinal Drugs"}, {"name": "Oncology Drugs"}]});
        assert_eq!(
            parse_theme_names(&themes),
            vec!["Medicinal Drugs", "Oncology Drugs"]
        );
        assert!(parse_theme_names(&json!({"code": -32400})).is_empty());
    }

    #[test]
    fn fund_class_follows_its_name() {
        assert_eq!(
            fund_asset_class("ISHARES CORE EURO GOVT BOND"),
            Some("FIXED_INCOME")
        );
        assert_eq!(
            fund_asset_class("WISDOMTREE PHYSICAL GOLD"),
            Some("COMMODITIES")
        );
        assert_eq!(fund_asset_class("AMUNDI CAC 40"), None);
    }
}
