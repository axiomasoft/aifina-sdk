//! Pure chart-of-accounts profile loader and canonical analytical dimension set hashing.

use std::collections::{BTreeMap, BTreeSet};

use erp_sdk_core::{ProblemDetails, canonicalize_jcs_bytes};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Balance-sheet classification of a chart-of-accounts entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountKindSpec {
    /// Asset account.
    Asset,
    /// Liability account.
    Liability,
    /// Equity account.
    Equity,
    /// Revenue account.
    Revenue,
    /// Expense account.
    Expense,
    /// Off-balance memorandum account.
    OffBalance,
}

/// Single account specification inside a [`ChartOfAccountsProfile`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountPlanEntry {
    /// Canonical dotted account code (e.g. `"41.01"`).
    pub code: String,
    /// Human-readable title.
    pub title: String,
    /// Account balance-sheet classification.
    pub kind: AccountKindSpec,
    /// Optional parent group account code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_code: Option<String>,
    /// Required analytical dimension keys (max 16).
    #[serde(default)]
    pub dimension_keys: Vec<String>,
    /// Whether direct journal postings are permitted.
    pub postable: bool,
    /// Whether multi-currency balances are tracked.
    #[serde(default)]
    pub currency_enabled: bool,
}

/// Jurisdiction-agnostic Chart of Accounts profile loaded from canonical JSON.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChartOfAccountsProfile {
    /// Profile identifier (e.g. `"standard_erp_v1"`).
    pub profile_id: String,
    /// Ordered account entries.
    pub accounts: Vec<AccountPlanEntry>,
}

impl ChartOfAccountsProfile {
    /// Parses and validates a JSON Chart of Accounts profile.
    pub fn from_json_str(raw: &str) -> Result<Self, ProblemDetails> {
        let profile: Self = serde_json::from_str(raw).map_err(|e| {
            ProblemDetails::from_code("aifina.accounting.invalid_coa", e.to_string())
                .with_status(400)
        })?;
        profile.validate()?;
        Ok(profile)
    }

    /// Validates unique account codes, dimension limits (`<= 16`), and valid parent codes.
    pub fn validate(&self) -> Result<(), ProblemDetails> {
        if self.profile_id.trim().is_empty() {
            return Err(ProblemDetails::from_code(
                "aifina.accounting.invalid_coa",
                "profile_id must not be empty",
            )
            .with_status(400));
        }
        let mut codes = BTreeSet::new();
        for acc in &self.accounts {
            if acc.code.trim().is_empty() || !codes.insert(acc.code.as_str()) {
                return Err(ProblemDetails::from_code(
                    "aifina.accounting.invalid_coa",
                    format!("empty or duplicate account code `{}`", acc.code),
                )
                .with_status(400));
            }
            if acc.dimension_keys.len() > 16 {
                return Err(ProblemDetails::from_code(
                    "aifina.accounting.dimension_count_exceeded",
                    format!("account `{}` exceeds 16 analytical dimensions", acc.code),
                )
                .with_status(422));
            }
        }
        for acc in &self.accounts {
            if let Some(parent) = &acc.parent_code
                && !codes.contains(parent.as_str())
            {
                return Err(ProblemDetails::from_code(
                    "aifina.accounting.invalid_coa",
                    format!(
                        "account `{}` references unknown parent `{parent}`",
                        acc.code
                    ),
                )
                .with_status(400));
            }
        }
        Ok(())
    }

    /// Looks up an account definition by canonical code.
    #[must_use]
    pub fn find(&self, code: &str) -> Option<&AccountPlanEntry> {
        self.accounts.iter().find(|a| a.code == code)
    }
}

/// Canonical analytical dimension key-value tuple (`1..=16` entries).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DimensionTuple {
    /// Sorted dimension key to typed identifier mapping.
    pub entries: BTreeMap<String, String>,
}

/// Computes a deterministic SHA-256 hex digest over a canonical JCS dimension tuple.
/// Returns `Ok(None)` when `entries` is empty so storage keeps `dimension_set_id = NULL`.
pub fn canonical_dimension_digest_hex(
    tuple: &DimensionTuple,
) -> Result<Option<String>, ProblemDetails> {
    if tuple.entries.is_empty() {
        return Ok(None);
    }
    if tuple.entries.len() > 16 {
        return Err(ProblemDetails::from_code(
            "aifina.accounting.dimension_count_exceeded",
            "dimension tuple cannot exceed 16 entries",
        )
        .with_status(422));
    }
    let jcs = canonicalize_jcs_bytes(&tuple.entries).map_err(|e| {
        ProblemDetails::from_code("aifina.accounting.invalid_dimensions", e.to_string())
            .with_status(400)
    })?;
    let digest = Sha256::digest(&jcs);
    Ok(Some(hex::encode(digest)))
}
