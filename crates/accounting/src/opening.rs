//! Balanced opening-balance journal generation and exact minor-unit 3-gate reconciliation.

use std::collections::{BTreeMap, BTreeSet};

use erp_sdk_core::{CurrencyCode, Money, PrefixedUlid, ProblemDetails};
use erp_sdk_workflow::{LedgerLeg, PostingSide};
use serde::{Deserialize, Serialize};

/// Single opening balance line to load through a bridge/suspense account (e.g. `"000"`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpeningBalanceItem {
    /// Target account code (e.g. `"41.01"`, `"51"`, `"60.01"`).
    pub account_code: String,
    /// Opening balance side (`Debit` or `Credit`).
    pub side: PostingSide,
    /// Strictly positive opening amount in functional currency.
    pub amount: Money,
    /// Optional analytical dimension tags.
    #[serde(default)]
    pub dimensions: BTreeMap<String, String>,
}

/// Builds balanced double-entry opening legs routed against `bridge_account` (e.g. `"000"`).
///
/// Each item emits one leg on `item.account_code` and a balancing leg on `bridge_account`
/// only for the net residual (if non-zero), or rejects when zero/negative amounts or mismatched
/// currencies are supplied.
pub fn build_opening_balance_legs(
    items: &[OpeningBalanceItem],
    bridge_account: &str,
    currency: CurrencyCode,
) -> Result<Vec<LedgerLeg>, ProblemDetails> {
    if items.is_empty() {
        return Err(ProblemDetails::from_code(
            "aifina.opening.empty",
            "opening balance batch must contain at least one item",
        )
        .with_status(422));
    }
    if bridge_account.trim().is_empty() {
        return Err(ProblemDetails::from_code(
            "aifina.opening.invalid_bridge",
            "bridge_account must be non-empty",
        )
        .with_status(422));
    }

    let mut legs = Vec::with_capacity(items.len() + 1);
    let mut debit_total: i128 = 0;
    let mut credit_total: i128 = 0;
    let mut seq: u64 = 1;

    for item in items {
        if item.account_code.trim().is_empty() {
            return Err(ProblemDetails::from_code(
                "aifina.opening.invalid_account",
                "opening balance account_code must be non-empty",
            )
            .with_status(422));
        }
        if item.amount.currency != currency {
            return Err(ProblemDetails::from_code(
                "aifina.money.currency_mismatch",
                format!(
                    "opening balance currency mismatch for `{}`: expected {currency}, got {}",
                    item.account_code, item.amount.currency
                ),
            )
            .with_status(422));
        }
        if item.amount.minor <= 0 {
            return Err(ProblemDetails::from_code(
                "aifina.opening.non_positive_amount",
                format!(
                    "opening balance amount for `{}` must be strictly positive",
                    item.account_code
                ),
            )
            .with_status(422));
        }
        match item.side {
            PostingSide::Debit => {
                debit_total = debit_total
                    .checked_add(i128::from(item.amount.minor))
                    .ok_or_else(|| {
                        ProblemDetails::from_code("aifina.money.overflow", "debit total overflow")
                            .with_status(422)
                    })?;
            }
            PostingSide::Credit => {
                credit_total = credit_total
                    .checked_add(i128::from(item.amount.minor))
                    .ok_or_else(|| {
                        ProblemDetails::from_code("aifina.money.overflow", "credit total overflow")
                            .with_status(422)
                    })?;
            }
        }
        let line_id = PrefixedUlid::from_parts("jln", 1_700_000_000_000, 0, seq).map_err(|e| {
            ProblemDetails::from_code("aifina.opening.invalid_id", e.to_string()).with_status(422)
        })?;
        seq = seq.checked_add(1).ok_or_else(|| {
            ProblemDetails::from_code("aifina.opening.overflow", "line sequence overflow")
                .with_status(422)
        })?;
        legs.push(LedgerLeg {
            line_id,
            account_code: item.account_code.clone(),
            side: item.side,
            amount: item.amount,
            memo: format!("Opening balance {}", item.account_code),
            dimensions: item.dimensions.clone(),
        });
    }

    if debit_total != credit_total {
        let (bridge_side, diff) = if debit_total > credit_total {
            (
                PostingSide::Credit,
                debit_total.checked_sub(credit_total).ok_or_else(|| {
                    ProblemDetails::from_code("aifina.money.overflow", "bridge diff underflow")
                        .with_status(422)
                })?,
            )
        } else {
            (
                PostingSide::Debit,
                credit_total.checked_sub(debit_total).ok_or_else(|| {
                    ProblemDetails::from_code("aifina.money.overflow", "bridge diff underflow")
                        .with_status(422)
                })?,
            )
        };
        let minor = i64::try_from(diff).map_err(|_| {
            ProblemDetails::from_code("aifina.money.overflow", "bridge residual exceeds i64")
                .with_status(422)
        })?;
        let amount = Money::new(minor, currency).map_err(|e| {
            ProblemDetails::from_code("aifina.money.invalid", e.to_string()).with_status(422)
        })?;
        let line_id = PrefixedUlid::from_parts("jln", 1_700_000_000_000, 0, seq).map_err(|e| {
            ProblemDetails::from_code("aifina.opening.invalid_id", e.to_string()).with_status(422)
        })?;
        legs.push(LedgerLeg {
            line_id,
            account_code: bridge_account.to_owned(),
            side: bridge_side,
            amount,
            memo: format!("Opening balance bridge ({bridge_account})"),
            dimensions: BTreeMap::new(),
        });
    }

    Ok(legs)
}

/// Exact minor-unit reconciliation mismatch reported by [`ThreeGateOpeningRecon`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountParityMismatch {
    /// Account code where balances differ.
    pub account_code: String,
    /// Expected signed minor units (`debit - credit`).
    pub expected_minor: i64,
    /// Actual signed minor units (`debit - credit`).
    pub actual_minor: i64,
}

/// Pure exact-kopeck/cent OSV reconciliation helper for opening-balance migration verification.
#[derive(Debug, Clone, Copy, Default)]
pub struct ThreeGateOpeningRecon;

impl ThreeGateOpeningRecon {
    /// Verifies exact signed minor-unit equality per account between expected and actual maps.
    pub fn verify_osv_parity(
        expected_by_account: &BTreeMap<String, i64>,
        actual_by_account: &BTreeMap<String, i64>,
    ) -> Result<(), ProblemDetails> {
        let mut keys: BTreeSet<&String> = BTreeSet::new();
        keys.extend(expected_by_account.keys());
        keys.extend(actual_by_account.keys());
        let mut mismatches = Vec::new();
        for key in keys {
            let exp = expected_by_account.get(key).copied().unwrap_or(0);
            let act = actual_by_account.get(key).copied().unwrap_or(0);
            if exp != act {
                mismatches.push(AccountParityMismatch {
                    account_code: key.clone(),
                    expected_minor: exp,
                    actual_minor: act,
                });
            }
        }
        if !mismatches.is_empty() {
            return Err(ProblemDetails::from_code(
                "aifina.opening.osv_parity_mismatch",
                format!(
                    "opening balance OSV parity failed on {} account(s): first=`{}` (expected {}, actual {})",
                    mismatches.len(),
                    mismatches[0].account_code,
                    mismatches[0].expected_minor,
                    mismatches[0].actual_minor
                ),
            )
            .with_status(422));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::posting::validate_balanced_legs;

    #[test]
    fn opening_balances_bridge_residual_and_verify_parity() -> Result<(), Box<dyn std::error::Error>>
    {
        let items = vec![
            OpeningBalanceItem {
                account_code: "51".to_owned(),
                side: PostingSide::Debit,
                amount: Money::new(500_000, CurrencyCode::USD)?,
                dimensions: BTreeMap::new(),
            },
            OpeningBalanceItem {
                account_code: "41.01".to_owned(),
                side: PostingSide::Debit,
                amount: Money::new(200_000, CurrencyCode::USD)?,
                dimensions: BTreeMap::new(),
            },
            OpeningBalanceItem {
                account_code: "60.01".to_owned(),
                side: PostingSide::Credit,
                amount: Money::new(100_000, CurrencyCode::USD)?,
                dimensions: BTreeMap::new(),
            },
        ];
        let legs = build_opening_balance_legs(&items, "000", CurrencyCode::USD)?;
        assert_eq!(legs.len(), 4);
        assert_eq!(legs[3].account_code, "000");
        assert_eq!(legs[3].side, PostingSide::Credit);
        assert_eq!(legs[3].amount.minor, 600_000);
        validate_balanced_legs(&legs)?;

        let expected = BTreeMap::from([("51".to_owned(), 500_000), ("41.01".to_owned(), 200_000)]);
        ThreeGateOpeningRecon::verify_osv_parity(&expected, &expected)?;
        let actual = BTreeMap::from([("51".to_owned(), 500_000), ("41.01".to_owned(), 199_999)]);
        assert!(ThreeGateOpeningRecon::verify_osv_parity(&expected, &actual).is_err());
        Ok(())
    }
}
