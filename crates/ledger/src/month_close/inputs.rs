//! Leaf typed input structures shared between ledger close, assets, and leases.

use erp_sdk_core::{PrefixedUlid, RationalRate};
use serde::{Deserialize, Serialize};

/// Balance-sheet nature determining temporary difference sign (`ASSET` vs `LIABILITY`/`CONTRA_ASSET`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum BalanceNature {
    /// Asset (`TD = BU - NU`).
    Asset,
    /// Liability (`TD = NU - BU`).
    Liability,
    /// Contra-asset (`TD = NU - BU`).
    ContraAsset,
}

impl BalanceNature {
    /// Canonical SQL literal.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Asset => "ASSET",
            Self::Liability => "LIABILITY",
            Self::ContraAsset => "CONTRA_ASSET",
        }
    }

    /// Computes signed temporary difference (`> 0` DTL, `< 0` DTA).
    #[must_use]
    pub fn signed_td(self, bu: i64, nu: i64) -> Option<i64> {
        match self {
            Self::Asset => bu.checked_sub(nu),
            Self::Liability | Self::ContraAsset => nu.checked_sub(bu),
        }
    }
}

/// Deferred-tax recognition channel (P&L vs OCI vs direct equity).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaxRecognitionChannel {
    /// Profit & loss channel (wire alias `"pnl_99"`).
    #[serde(rename = "pnl_99", alias = "pnl99", alias = "pnl")]
    Pnl,
    /// Other comprehensive income channel (wire alias `"oci_83"`).
    #[serde(rename = "oci_83", alias = "oci83", alias = "oci")]
    Oci,
    /// Direct equity channel (wire alias `"equity_84"`).
    #[serde(rename = "equity_84", alias = "equity84", alias = "equity")]
    Equity,
}

impl TaxRecognitionChannel {
    /// Canonical SQL literal.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pnl => "pnl_99",
            Self::Oci => "oci_83",
            Self::Equity => "equity_84",
        }
    }
}

/// Stage 1A asset depreciation or lease interest input.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AssetScheduleInput<Amount = i64> {
    /// Asset or lease ULID.
    pub object_id: PrefixedUlid,
    /// Kind (`FA_DEPR`, `INTANGIBLE_AMORT`, `LEASE_INTEREST`).
    pub kind: String,
    /// Monthly book minor units.
    pub bu_minor: Amount,
    /// Monthly tax minor units.
    pub nu_minor: Amount,
    /// Whether required schedule is configured (false blocks precheck).
    pub schedule_present: bool,
}

/// Per-object balance-sheet deferred-tax valuation input.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DeferredTaxObjectInput<Amount = i64> {
    /// Deferred-tax category code.
    #[serde(rename = "pbu18Category", alias = "taxCategory")]
    pub pbu18_category: String,
    /// Recognition channel.
    #[serde(rename = "pbu18Origin", alias = "recognitionChannel")]
    pub pbu18_origin: TaxRecognitionChannel,
    /// Object kind (`FA_ASSET`, `PROVISION_96`, `OPEN_ITEM_FX`, ...).
    pub object_kind: String,
    /// Balance nature.
    pub balance_nature: BalanceNature,
    /// Underlying object ULID.
    pub object_ulid: PrefixedUlid,
    /// Book carrying value.
    pub carrying_bu_minor: Amount,
    /// Tax carrying value.
    pub carrying_nu_minor: Amount,
    /// Opening temporary difference from prior period.
    pub opening_td_minor: Amount,
    /// Applicable profit tax rate.
    pub rate: RationalRate,
    /// Prior period rate if changed.
    #[serde(default)]
    pub prior_rate: Option<RationalRate>,
    /// Optional source document ULID.
    #[serde(default)]
    pub source_document_id: Option<PrefixedUlid>,
}
