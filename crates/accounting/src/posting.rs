//! Balanced compound double-entry posting templates, validation, and reversal generation.

use std::collections::BTreeMap;

use erp_sdk_core::{BusinessDate, CurrencyCode, Money, ProblemDetails};
use erp_sdk_workflow::{LedgerLeg, PostingSide};
use serde::{Deserialize, Serialize};

/// Single debit or credit line inside a [`BalancedJournalDraft`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JournalLineSpec {
    /// Target postable account code.
    pub account_code: String,
    /// Posting side (`Debit` or `Credit`).
    pub side: PostingSide,
    /// Strictly positive monetary amount.
    pub amount: Money,
    /// Optional memo description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memo: Option<String>,
}

/// Reusable double-entry template binding a debit account to a credit account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PostingTemplate {
    /// Template key (e.g. `"sales.revenue"`).
    pub template_key: String,
    /// Debit account code.
    pub debit_account: String,
    /// Credit account code.
    pub credit_account: String,
    /// Default memo.
    pub memo: String,
}

impl PostingTemplate {
    /// Emits a balanced 2-leg draft for `amount`.
    pub fn instantiate(
        &self,
        economic_date: BusinessDate,
        amount: Money,
    ) -> Result<BalancedJournalDraft, ProblemDetails> {
        if amount.minor <= 0 {
            return Err(ProblemDetails::from_code(
                "aifina.accounting.invalid_amount",
                "posting template amount must be strictly positive",
            )
            .with_status(422));
        }
        let draft = BalancedJournalDraft {
            economic_date,
            lines: vec![
                JournalLineSpec {
                    account_code: self.debit_account.clone(),
                    side: PostingSide::Debit,
                    amount,
                    memo: Some(self.memo.clone()),
                },
                JournalLineSpec {
                    account_code: self.credit_account.clone(),
                    side: PostingSide::Credit,
                    amount,
                    memo: Some(self.memo.clone()),
                },
            ],
        };
        draft.validate()?;
        Ok(draft)
    }
}

/// Draft compound journal entry validated for strict double-entry equality per currency.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BalancedJournalDraft {
    /// Economic posting date.
    pub economic_date: BusinessDate,
    /// Debit/credit lines.
    pub lines: Vec<JournalLineSpec>,
}

impl BalancedJournalDraft {
    /// Checks non-empty legs, positive amounts, and `sum(Debit) == sum(Credit)` per currency.
    pub fn validate(&self) -> Result<BTreeMap<CurrencyCode, Money>, ProblemDetails> {
        if self.lines.is_empty() {
            return Err(ProblemDetails::from_code(
                "aifina.accounting.empty_journal",
                "journal draft must contain at least two lines",
            )
            .with_status(422));
        }
        let mut debits: BTreeMap<CurrencyCode, i128> = BTreeMap::new();
        let mut credits: BTreeMap<CurrencyCode, i128> = BTreeMap::new();
        for line in &self.lines {
            if line.account_code.trim().is_empty() || line.amount.minor <= 0 {
                return Err(ProblemDetails::from_code(
                    "aifina.accounting.invalid_line",
                    "journal line requires non-empty account code and strictly positive amount",
                )
                .with_status(422));
            }
            let bucket = match line.side {
                PostingSide::Debit => debits.entry(line.amount.currency).or_insert(0),
                PostingSide::Credit => credits.entry(line.amount.currency).or_insert(0),
            };
            *bucket = bucket
                .checked_add(i128::from(line.amount.minor))
                .ok_or_else(|| {
                    ProblemDetails::from_code(
                        "aifina.accounting.overflow",
                        "checked sum overflow validating journal",
                    )
                    .with_status(422)
                })?;
        }
        let mut totals = BTreeMap::new();
        for (ccy, dr) in &debits {
            let cr = credits.get(ccy).copied().unwrap_or(0);
            if *dr != cr {
                return Err(ProblemDetails::from_code(
                    "aifina.accounting.unbalanced_journal",
                    format!("unbalanced journal in {ccy}: debit={dr} != credit={cr}"),
                )
                .with_status(422));
            }
            let total_i64 = i64::try_from(*dr).map_err(|_| {
                ProblemDetails::from_code(
                    "aifina.accounting.overflow",
                    "journal total exceeds i64 safe money bounds",
                )
                .with_status(422)
            })?;
            totals.insert(
                *ccy,
                Money::new(total_i64, *ccy).map_err(|e| {
                    ProblemDetails::from_code("aifina.accounting.invalid_money", e.to_string())
                        .with_status(422)
                })?,
            );
        }
        if debits.len() != credits.len() {
            return Err(ProblemDetails::from_code(
                "aifina.accounting.unbalanced_journal",
                "journal has credits in a currency with zero debits",
            )
            .with_status(422));
        }
        Ok(totals)
    }
}

/// Validates a slice of workflow [`LedgerLeg`]s for exact checked `Debit == Credit` per currency.
pub fn validate_balanced_legs(
    legs: &[LedgerLeg],
) -> Result<BTreeMap<CurrencyCode, Money>, ProblemDetails> {
    let lines: Vec<JournalLineSpec> = legs
        .iter()
        .map(|l| JournalLineSpec {
            account_code: l.account_code.clone(),
            side: l.side,
            amount: l.amount,
            memo: Some(l.memo.clone()),
        })
        .collect();
    BalancedJournalDraft {
        economic_date: BusinessDate::new(2000, 1, 1).map_err(|e| {
            ProblemDetails::from_code("aifina.accounting.invalid_date", e.to_string())
                .with_status(400)
        })?,
        lines,
    }
    .validate()
}

/// Produces exact opposite reversal legs preserving amounts, currencies, and analytical dimensions.
#[must_use]
pub fn build_reversal_legs(legs: &[LedgerLeg]) -> Vec<LedgerLeg> {
    legs.iter()
        .map(|l| LedgerLeg {
            line_id: l.line_id.clone(),
            account_code: l.account_code.clone(),
            side: match l.side {
                PostingSide::Debit => PostingSide::Credit,
                PostingSide::Credit => PostingSide::Debit,
            },
            amount: l.amount,
            memo: format!("Reversal: {}", l.memo),
            dimensions: l.dimensions.clone(),
        })
        .collect()
}
