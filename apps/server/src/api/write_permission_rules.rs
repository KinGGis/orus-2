#[derive(Debug, PartialEq, Eq)]
pub(super) enum Requirement {
    Handler,
    Permission(&'static str, &'static str),
    Superadmin,
}

pub(super) fn requirement(method: &str, path: &str) -> Requirement {
    let path = path.strip_prefix("/api/v1").unwrap_or(path);
    if matches!(method, "GET" | "HEAD" | "OPTIONS") {
        return Requirement::Handler;
    }

    // These POST endpoints calculate or validate data without persisting it.
    if method == "POST" && matches!(path,
        "/activities/search" | "/activities/import/check" | "/activities/import/parse"
        | "/activities/import/check-duplicates" | "/snapshots/import/check"
        | "/market-data/quotes/latest" | "/market-data/quotes/check"
        | "/performance/accounts/simple" | "/performance/history" | "/performance/summary"
    ) {
        return Requirement::Handler;
    }

    // DCA handlers distinguish read actions, fund writes and the current investor's data.
    if path == "/dca/me/preferences" || path == "/dca/me/support"
        || path.starts_with("/dca/actions/")
    {
        return Requirement::Handler;
    }

    let permission = if path == "/assets" || path.starts_with("/assets/") {
        Some(("stocks", crud_action(method)))
    } else if path == "/activities" || path.starts_with("/activities/")
        || path == "/snapshots" || path.starts_with("/snapshots/")
        || path == "/alternative-assets" || path.starts_with("/alternative-assets/")
    {
        let action = if path.starts_with("/snapshots")
            || path.contains("/link-liability") || path.ends_with("/metadata")
            || path.ends_with("/valuation")
        {
            "edit"
        } else {
            crud_action(method)
        };
        Some(("positions", action))
    } else if path.starts_with("/taxonomies/assignments") {
        Some(("positions", "edit"))
    } else if path == "/exchange-rates" || path.starts_with("/exchange-rates/") {
        Some(("cash", crud_action(method)))
    } else if path.starts_with("/private-debt/") {
        Some(("debt", "create"))
    } else if path == "/portfolio/update" || path == "/portfolio/recalculate" {
        Some(("positions", "edit"))
    } else if path.starts_with("/market-data/sync") {
        Some(("sync", "market-data"))
    } else if path.starts_with("/market-data/quotes/") {
        Some(("stocks", if method == "DELETE" { "delete" } else { "edit" }))
    } else if path.starts_with("/dfc/revolut/") {
        Some(("sync", "revolut"))
    } else if path.starts_with("/dfc/ibkr/") {
        Some(("sync", "ibkr"))
    } else if path == "/dfc/users" || path.starts_with("/dfc/users/") {
        Some(("admin", "manage-users"))
    } else if path == "/accounts" || path.starts_with("/accounts/")
        || path == "/settings" || path.starts_with("/settings/")
        || path == "/goals" || path.starts_with("/goals/")
        || path == "/limits" || path.starts_with("/limits/")
        || path == "/taxonomies" || path.starts_with("/taxonomies/")
        || path.starts_with("/providers/") || path.starts_with("/ai/providers/")
        || path.starts_with("/dfc/snaptrade/") || path.starts_with("/connect/")
    {
        Some(("settings", "edit"))
    } else {
        None
    };
    match permission {
        Some((resource, action)) => Requirement::Permission(resource, action),
        None => Requirement::Superadmin,
    }
}

fn crud_action(method: &str) -> &'static str {
    match method {
        "POST" => "create",
        "DELETE" => "delete",
        _ => "edit",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_fund_writes_and_read_only_posts() {
        assert_eq!(requirement("POST", "/api/v1/assets"), Requirement::Permission("stocks", "create"));
        assert_eq!(requirement("PUT", "/assets/profile/123"), Requirement::Permission("stocks", "edit"));
        assert_eq!(requirement("DELETE", "/assets/123"), Requirement::Permission("stocks", "delete"));
        assert_eq!(requirement("POST", "/activities"), Requirement::Permission("positions", "create"));
        assert_eq!(requirement("POST", "/snapshots"), Requirement::Permission("positions", "edit"));
        assert_eq!(requirement("POST", "/performance/history"), Requirement::Handler);
        assert_eq!(requirement("POST", "/activities/search"), Requirement::Handler);
        assert_eq!(requirement("POST", "/dca/me/support"), Requirement::Handler);
        assert_eq!(requirement("POST", "/unclassified"), Requirement::Superadmin);
    }
}
