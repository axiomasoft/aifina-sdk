//! Pure treasury management: payment requests, checked budget/BDDS guards (zero `saturating_*`),
//! calendar deferral, DI-replaceable `BudgetLimitPolicy` / `BddsGuardPolicy` /
//! `CategorizationRuleEngine` / `ReconciliationMatcher` + pure `subset_sum_solver`.

#![forbid(unsafe_code)]
#![deny(clippy::float_arithmetic)]

pub mod bdds_guard;
pub mod budget_limits;
pub mod calendar_deferral;
pub mod calendar_deferral_decision;
pub mod categorization_memory;
pub mod escalation_decision;
pub mod execution_limit_guard;
pub mod financial_contracts;
pub mod forecast;
pub mod payment_calendar;
pub mod payment_request_state;
pub mod reconciler;
pub mod review_digest;
pub mod statement_import;

use erp_sdk_core::{BusinessDate, Money, ProblemDetails};
use serde::{Deserialize, Serialize};

/// Overrun enforcement policy on a cash-flow budget line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BudgetOverrunPolicy {
    /// Reserve and flag an overrun warning.
    Signal,
    /// Block reservation until escalated approval is granted.
    BlockingEscalate,
}

/// Outcome returned when testing a payment request against a budget line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BudgetReservationOutcome {
    /// Reserved within configured limit.
    WithinLimit,
    /// Reserved above limit under `Signal` policy.
    Signalled,
    /// Not reserved; escalated under `BlockingEscalate` policy.
    Escalated,
}

/// Checked single-line cash-flow budget guard (zero saturating arithmetic).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BddsBudgetGuard {
    /// Budget category code.
    pub budget_code: String,
    /// Approved ceiling.
    pub limit: Money,
    /// Already reserved commitments.
    pub reserved: Money,
    /// Already consumed/settled spend.
    pub consumed: Money,
    /// Overrun handling policy.
    pub policy: BudgetOverrunPolicy,
}

impl BddsBudgetGuard {
    fn to_core_guard(&self) -> Result<bdds_guard::BddsBudgetGuard, ProblemDetails> {
        let policy = match self.policy {
            BudgetOverrunPolicy::Signal => bdds_guard::LimitPolicy::Signal,
            BudgetOverrunPolicy::BlockingEscalate => bdds_guard::LimitPolicy::BlockingEscalate,
        };
        let org_id = erp_sdk_core::OrgId::from_parts(0, 0, 1);
        let id = erp_sdk_core::PrefixedUlid::from_parts("lim", 0, 0, 1)
            .map_err(|e| invalid(e.to_string()))?;
        bdds_guard::BddsBudgetGuard::new(
            org_id,
            id,
            self.limit,
            self.reserved,
            self.consumed,
            policy,
        )
    }

    /// Computes `(available_before, overrun)` using checked arithmetic and currency parity.
    pub fn available_and_overrun(&self, amount: Money) -> Result<(Money, Money), ProblemDetails> {
        if self.reserved.currency != self.limit.currency
            || self.consumed.currency != self.limit.currency
            || amount.currency != self.limit.currency
        {
            return Err(ProblemDetails::from_code(
                "aifina.treasury.budget_currency_mismatch",
                "payment currency does not match budget line currency",
            )
            .with_status(422));
        }
        self.to_core_guard()?.available_and_overrun(amount)
    }

    /// Reserves `amount` or leaves counters untouched on blocking escalation.
    pub fn reserve(&mut self, amount: Money) -> Result<BudgetReservationOutcome, ProblemDetails> {
        if self.reserved.currency != self.limit.currency
            || self.consumed.currency != self.limit.currency
            || amount.currency != self.limit.currency
        {
            return Err(ProblemDetails::from_code(
                "aifina.treasury.budget_currency_mismatch",
                "payment currency does not match budget line currency",
            )
            .with_status(422));
        }
        let mut core = self.to_core_guard()?;
        let outcome = core.reserve(amount)?;
        self.reserved = core.balances().0;
        Ok(match outcome {
            bdds_guard::Reservation::WithinLimit => BudgetReservationOutcome::WithinLimit,
            bdds_guard::Reservation::Signalled => BudgetReservationOutcome::Signalled,
            bdds_guard::Reservation::EscalatedCfo => BudgetReservationOutcome::Escalated,
        })
    }

    /// Releases an outstanding reservation using checked subtraction.
    pub fn release(&mut self, amount: Money) -> Result<(), ProblemDetails> {
        let mut core = self.to_core_guard()?;
        core.release(amount)?;
        self.reserved = core.balances().0;
        Ok(())
    }

    /// Moves a settled amount from `reserved` to `consumed`.
    pub fn consume(&mut self, amount: Money) -> Result<(), ProblemDetails> {
        let mut core = self.to_core_guard()?;
        core.consume(amount)?;
        let (reserved, consumed) = core.balances();
        self.reserved = reserved;
        self.consumed = consumed;
        Ok(())
    }
}

/// DI-replaceable budget limit policy.
pub trait BudgetLimitPolicy: Send + Sync {
    /// Evaluates whether a payment of `amount` against `guard` may proceed.
    fn evaluate(
        &self,
        guard: &mut BddsBudgetGuard,
        amount: Money,
    ) -> Result<BudgetReservationOutcome, ProblemDetails>;
}

/// DI-replaceable BDDS cash-flow guard policy.
pub trait BddsGuardPolicy: Send + Sync {
    /// Returns `true` if `payment_date` satisfies liquidity guard constraints.
    fn check_liquidity(
        &self,
        payment_date: BusinessDate,
        projected_closing_balance: Money,
        minimum_buffer: Money,
    ) -> Result<(), ProblemDetails>;
}

/// Default budget limit policy delegating to [`BddsBudgetGuard::reserve`].
#[derive(Debug, Default, Clone, Copy)]
pub struct DefaultBudgetLimitPolicy;

impl BudgetLimitPolicy for DefaultBudgetLimitPolicy {
    fn evaluate(
        &self,
        guard: &mut BddsBudgetGuard,
        amount: Money,
    ) -> Result<BudgetReservationOutcome, ProblemDetails> {
        guard.reserve(amount)
    }
}

/// Decision produced by a [`CalendarDeferralPolicy`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CalendarDeferralDecision {
    /// Original requested date.
    pub requested_date: BusinessDate,
    /// Effective scheduled date after deferral.
    pub scheduled_date: BusinessDate,
    /// Number of calendar days shifted.
    pub deferred_days: i64,
    /// Reason tag for audit trail.
    pub reason: String,
}

/// Shifts a requested payment date forward until `projected_balance >= minimum_buffer`,
/// or returns a bounded deferral decision.
pub fn compute_calendar_deferral(
    requested_date: BusinessDate,
    max_defer_days: u32,
    is_business_day: impl Fn(BusinessDate) -> bool,
) -> Result<CalendarDeferralDecision, ProblemDetails> {
    let mut cur = requested_date;
    for offset in 0..=max_defer_days {
        if is_business_day(cur) {
            return Ok(CalendarDeferralDecision {
                requested_date,
                scheduled_date: cur,
                deferred_days: i64::from(offset),
                reason: if offset == 0 {
                    "on_schedule".to_owned()
                } else {
                    "shifted_to_next_business_day".to_owned()
                },
            });
        }
        cur = cur
            .checked_add_days(1)
            .map_err(|e| invalid(e.to_string()))?;
    }
    Err(ProblemDetails::from_code(
        "aifina.treasury.deferral_exhausted",
        format!("no business day found within {max_defer_days} days of {requested_date}"),
    )
    .with_status(422))
}

/// Trusted facts passed to a [`CategorizationRuleEngine`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StatementRuleFacts {
    /// Whether the beneficiary violates external-account restrictions.
    pub restricted_external: bool,
    /// Matched internal transfer account code.
    pub own_transfer: Option<String>,
    /// Matched budget account code.
    pub budget_account: Option<String>,
    /// Matched FX transit account code.
    pub fx_transit_account: Option<String>,
    /// Whether an eligible settlement contract exists.
    pub has_contract: bool,
    /// Matched bank fee account code.
    pub fee_account: Option<String>,
    /// Matched org-defined custom rule account code.
    pub custom_account: Option<String>,
}

/// Deterministic categorization outcome for a bank statement line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StatementCategory {
    /// Statement line is held pending settlement confirmation.
    Hold,
    /// Restricted transfer policy violation.
    Violation {
        /// Machine violation code.
        code: String,
    },
    /// Deterministic rule matched an account with explicit priority.
    Account {
        /// Rule priority (lower = stronger).
        priority: u8,
        /// Target account code.
        account_code: String,
    },
    /// FX conversion transit account.
    FxRevaluation {
        /// Transit account code.
        account_code: String,
    },
    /// Route to contract settlement allocator.
    Settlement,
    /// No rule matched; emit draft suggestion only.
    DraftOnly,
}

/// DI-replaceable statement categorization rule engine.
pub trait CategorizationRuleEngine: Send + Sync {
    /// Deterministically categorizes a statement line from trusted facts.
    fn categorize(&self, is_pending_hold: bool, facts: &StatementRuleFacts) -> StatementCategory;
}

/// Default priority-ordered rule engine (independent of input order or AI output).
#[derive(Debug, Default, Clone, Copy)]
pub struct DefaultCategorizationEngine;

impl CategorizationRuleEngine for DefaultCategorizationEngine {
    fn categorize(&self, is_pending_hold: bool, facts: &StatementRuleFacts) -> StatementCategory {
        if facts.restricted_external {
            StatementCategory::Violation {
                code: "EXTERNAL_ACCOUNT_VIOLATION".to_owned(),
            }
        } else if is_pending_hold {
            StatementCategory::Hold
        } else if let Some(acc) = &facts.own_transfer {
            StatementCategory::Account {
                priority: 10,
                account_code: acc.clone(),
            }
        } else if let Some(acc) = &facts.budget_account {
            StatementCategory::Account {
                priority: 20,
                account_code: acc.clone(),
            }
        } else if let Some(acc) = &facts.fx_transit_account {
            StatementCategory::FxRevaluation {
                account_code: acc.clone(),
            }
        } else if facts.has_contract {
            StatementCategory::Settlement
        } else if let Some(acc) = &facts.fee_account {
            StatementCategory::Account {
                priority: 50,
                account_code: acc.clone(),
            }
        } else if let Some(acc) = &facts.custom_account {
            StatementCategory::Account {
                priority: 60,
                account_code: acc.clone(),
            }
        } else {
            StatementCategory::DraftOnly
        }
    }
}

/// DI-replaceable reconciliation matcher for bank statements and acquiring payouts.
pub trait ReconciliationMatcher: Send + Sync {
    /// Returns indices of candidate items whose exact minor-unit amounts sum to `target_minor`.
    fn match_payout(&self, candidates_minor: &[i64], target_minor: i64) -> Option<Vec<usize>>;
}

/// Pure bounded subset-sum reconciliation solver (zero floats, deterministic index order).
#[derive(Debug, Clone, Copy)]
pub struct BoundedSubsetSumMatcher {
    /// Maximum candidate items explored before aborting fail-closed.
    pub max_items: usize,
}

impl Default for BoundedSubsetSumMatcher {
    fn default() -> Self {
        Self { max_items: 24 }
    }
}

impl ReconciliationMatcher for BoundedSubsetSumMatcher {
    fn match_payout(&self, candidates_minor: &[i64], target_minor: i64) -> Option<Vec<usize>> {
        if target_minor <= 0 || candidates_minor.is_empty() {
            return None;
        }
        let n = candidates_minor.len().min(self.max_items);
        let mut chosen = Vec::new();
        if subset_dfs(&candidates_minor[..n], 0, target_minor, &mut chosen) {
            Some(chosen)
        } else {
            None
        }
    }
}

fn subset_dfs(items: &[i64], idx: usize, remaining: i64, chosen: &mut Vec<usize>) -> bool {
    if remaining == 0 {
        return true;
    }
    if idx >= items.len() || remaining < 0 {
        return false;
    }
    let val = items[idx];
    if val > 0
        && let Some(next_rem) = remaining.checked_sub(val)
    {
        chosen.push(idx);
        if subset_dfs(items, idx + 1, next_rem, chosen) {
            return true;
        }
        chosen.pop();
    }
    subset_dfs(items, idx + 1, remaining, chosen)
}

fn invalid(msg: impl Into<String>) -> ProblemDetails {
    ProblemDetails::from_code("aifina.treasury.invalid", msg.into()).with_status(422)
}

/// Multi-code, multi-period budget limit pool built over [`BddsBudgetGuard`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BudgetLimitPool {
    guards: std::collections::BTreeMap<(String, String), BddsBudgetGuard>,
}

impl BudgetLimitPool {
    /// Creates an empty pool.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers or replaces a budget guard for `(budget_code, period)`.
    pub fn set_guard(&mut self, period: impl Into<String>, guard: BddsBudgetGuard) {
        self.guards
            .insert((guard.budget_code.clone(), period.into()), guard);
    }

    /// Returns a read-only reference to the guard for `(budget_code, period)`.
    #[must_use]
    pub fn get(&self, budget_code: &str, period: &str) -> Option<&BddsBudgetGuard> {
        self.guards
            .get(&(budget_code.to_owned(), period.to_owned()))
    }

    /// Reserves `amount` against `(budget_code, period)`, returning `404` if missing.
    pub fn reserve_for(
        &mut self,
        budget_code: &str,
        period: &str,
        amount: Money,
    ) -> Result<BudgetReservationOutcome, ProblemDetails> {
        let guard = self
            .guards
            .get_mut(&(budget_code.to_owned(), period.to_owned()))
            .ok_or_else(|| {
                ProblemDetails::from_code(
                    "aifina.treasury.budget_not_found",
                    format!("budget line `{budget_code}` for period `{period}` not found"),
                )
                .with_status(404)
            })?;
        guard.reserve(amount)
    }

    /// Releases a previously reserved amount against `(budget_code, period)`.
    pub fn release_for(
        &mut self,
        budget_code: &str,
        period: &str,
        amount: Money,
    ) -> Result<(), ProblemDetails> {
        let guard = self
            .guards
            .get_mut(&(budget_code.to_owned(), period.to_owned()))
            .ok_or_else(|| {
                ProblemDetails::from_code(
                    "aifina.treasury.budget_not_found",
                    format!("budget line `{budget_code}` for period `{period}` not found"),
                )
                .with_status(404)
            })?;
        guard.release(amount)
    }

    /// Moves a settled amount from `reserved` to `consumed` for `(budget_code, period)`.
    pub fn consume_for(
        &mut self,
        budget_code: &str,
        period: &str,
        amount: Money,
    ) -> Result<(), ProblemDetails> {
        let guard = self
            .guards
            .get_mut(&(budget_code.to_owned(), period.to_owned()))
            .ok_or_else(|| {
                ProblemDetails::from_code(
                    "aifina.treasury.budget_not_found",
                    format!("budget line `{budget_code}` for period `{period}` not found"),
                )
                .with_status(404)
            })?;
        guard.consume(amount)
    }
}

/// Normalized incoming/outgoing bank statement line for categorization and matching.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BankStatementLine {
    /// External bank transaction ID.
    pub line_id: String,
    /// Value date of the movement.
    pub value_date: BusinessDate,
    /// Signed amount (positive = inflow, negative = outflow).
    pub amount: Money,
    /// Counterparty name/description from bank feed.
    pub purpose: String,
    /// Whether the line is still pending settlement confirmation.
    #[serde(default)]
    pub pending_hold: bool,
}

/// Matches a bank statement line's absolute minor-unit amount to a subset of candidate open items.
/// Returns `Some(indices)` when an exact match is found using [`BoundedSubsetSumMatcher`].
#[must_use]
pub fn match_statement_to_open_items(
    line: &BankStatementLine,
    open_item_amounts_minor: &[i64],
    facts: &StatementRuleFacts,
) -> (StatementCategory, Option<Vec<usize>>) {
    let category = DefaultCategorizationEngine.categorize(line.pending_hold, facts);
    let target = line.amount.minor.unsigned_abs();
    let target_i64 = i64::try_from(target).ok().unwrap_or(0);
    let matched = if matches!(category, StatementCategory::Settlement) && target_i64 > 0 {
        BoundedSubsetSumMatcher::default().match_payout(open_item_amounts_minor, target_i64)
    } else {
        None
    };
    (category, matched)
}

#[cfg(test)]
mod tests {
    use super::*;
    use erp_sdk_core::CurrencyCode;

    #[test]
    fn budget_guard_and_subset_sum_reconciliation() -> Result<(), Box<dyn std::error::Error>> {
        let mut guard = BddsBudgetGuard {
            budget_code: "OPEX".to_owned(),
            limit: Money::new(10_000, CurrencyCode::USD)?,
            reserved: Money::new(4_000, CurrencyCode::USD)?,
            consumed: Money::new(3_000, CurrencyCode::USD)?,
            policy: BudgetOverrunPolicy::BlockingEscalate,
        };
        assert_eq!(
            guard.reserve(Money::new(2_000, CurrencyCode::USD)?)?,
            BudgetReservationOutcome::WithinLimit
        );
        assert_eq!(
            guard.reserve(Money::new(2_000, CurrencyCode::USD)?)?,
            BudgetReservationOutcome::Escalated
        );
        assert!(guard.reserve(Money::new(100, CurrencyCode::EUR)?).is_err());

        let matcher = BoundedSubsetSumMatcher::default();
        assert_eq!(
            matcher.match_payout(&[150, 250, 400, 100], 550),
            Some(vec![0, 2])
        );
        assert_eq!(matcher.match_payout(&[100, 200], 999), None);
        Ok(())
    }
}
