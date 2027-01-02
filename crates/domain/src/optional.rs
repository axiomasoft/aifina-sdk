//! Optional domain operations. Hosts subtract implemented overrides for diagnostics.

/// Fully qualified methods whose default implementation returns HTTP 501.
pub const OPTIONAL_DOMAIN_METHODS: &[&str] = &[
    "LedgerPostingPort::list_journal_entries",
    "OrgDirectoryPort::upsert_org",
    "OrgDirectoryPort::upsert_direction",
    "PartyDirectoryPort::upsert_party",
    "PartyDirectoryPort::upsert_contract",
    "PartyDirectoryPort::archive_party",
    "StockCatalogPort::upsert_item",
    "StockCatalogPort::upsert_warehouse",
    "AccountPlanPort::upsert_account",
    "CurrencyRatePort::set_rate",
    "DocumentStorePort::archive_draft",
    "TaxCalculationPort::set_active_regime",
    "TreasuryPort::set_budget_limit",
    "TreasuryPort::transition_payment_request",
    "AssetDirectoryPort::upsert_asset",
    "ReportQueryPort::run_query_dsl",
];

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catalog_matches_all_domain_fallbacks() -> std::io::Result<()> {
        let mut found = Vec::new();
        let mut files = std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/src"))?
            .map(|r| r.map(|e| e.path()))
            .collect::<Result<Vec<_>, _>>()?;
        files.sort();
        for path in files {
            if path.extension().is_none_or(|ext| ext != "rs") || path.ends_with("optional.rs") {
                continue;
            }
            let source = std::fs::read_to_string(path)?;
            let (mut port, mut method) = ("", "");
            for line in source.lines() {
                if let Some(name) = line.strip_prefix("pub trait ") {
                    port = name.split([':', ' ']).next().unwrap_or_default();
                }
                if let Some(name) = line.strip_prefix("    fn ") {
                    method = name.split(['<', '(']).next().unwrap_or_default();
                }
                if line.contains(".with_status(501)") {
                    found.push(format!("{port}::{method}"));
                }
            }
        }
        assert_eq!(found, OPTIONAL_DOMAIN_METHODS);
        Ok(())
    }
}
