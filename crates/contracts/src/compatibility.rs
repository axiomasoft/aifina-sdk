//! Compatibility pair evaluation for `aifina-sdk` contracts and pinned `erp-sdk` base types.

use serde::{Deserialize, Serialize};

/// A candidate pairing between an `aifina-sdk` contract version and an upstream `erp-sdk` pin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CompatibilityPair {
    /// Contract schema version (`sales_order_contract_version`).
    pub sales_order_contract_version: u32,
    /// Upstream `erp-sdk` crate version (`0.2.0`).
    pub erp_sdk_crate_version: String,
    /// Full upstream `erp-sdk` commit SHA.
    pub erp_sdk_rev: String,
    /// Consumer reference commit SHA (`aifina`).
    pub consumer_rev: String,
    /// Whether `publish = true` was attempted while registry decision remains open.
    pub publish_requested: bool,
}

/// Outcome of evaluating a [`CompatibilityPair`] against the pinned G20a contract baseline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompatibilityDecision {
    /// Exact pinned match with `publish = false`.
    Compatible,
    /// Rejected before consumer switch, naming the first incompatible axis.
    Incompatible {
        /// First axis that differs from the pinned contract baseline.
        first_diff_axis: &'static str,
        /// Expected pinned value.
        expected: String,
        /// Actual candidate value.
        actual: String,
    },
}

/// Evaluates whether `pair` matches the pinned G20a contract baseline.
///
/// Any mismatch under the same crate version (`0.2.0` with a different commit SHA), unsupported
/// contract version, consumer drift, or disallowed publication fails closed with the first
/// differing axis.
#[must_use]
pub fn evaluate_compatibility_pair(pair: &CompatibilityPair) -> CompatibilityDecision {
    if pair.sales_order_contract_version != crate::SALES_ORDER_CONTRACT_VERSION {
        return CompatibilityDecision::Incompatible {
            first_diff_axis: "salesOrderContractVersion",
            expected: crate::SALES_ORDER_CONTRACT_VERSION.to_string(),
            actual: pair.sales_order_contract_version.to_string(),
        };
    }
    if pair.erp_sdk_crate_version != crate::UPSTREAM_ERP_SDK_CRATE_VERSION {
        return CompatibilityDecision::Incompatible {
            first_diff_axis: "erpSdkCrateVersion",
            expected: crate::UPSTREAM_ERP_SDK_CRATE_VERSION.to_owned(),
            actual: pair.erp_sdk_crate_version.clone(),
        };
    }
    if pair.erp_sdk_rev != crate::UPSTREAM_ERP_SDK_REV {
        return CompatibilityDecision::Incompatible {
            first_diff_axis: "erpSdkRev",
            expected: crate::UPSTREAM_ERP_SDK_REV.to_owned(),
            actual: pair.erp_sdk_rev.clone(),
        };
    }
    if pair.consumer_rev != crate::CONSUMER_BASELINE_REV {
        return CompatibilityDecision::Incompatible {
            first_diff_axis: "consumerRev",
            expected: crate::CONSUMER_BASELINE_REV.to_owned(),
            actual: pair.consumer_rev.clone(),
        };
    }
    if pair.publish_requested {
        return CompatibilityDecision::Incompatible {
            first_diff_axis: "publishAllowed",
            expected: "false".to_owned(),
            actual: "true".to_owned(),
        };
    }
    CompatibilityDecision::Compatible
}
