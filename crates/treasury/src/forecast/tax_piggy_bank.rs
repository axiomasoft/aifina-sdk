//! Tax-account credit allocation and deterministic cash commitments.

use std::collections::BTreeSet;

use erp_sdk_core::{BusinessDate, Money, PrefixedUlid, ProblemDetails, WireMoney};

use super::query::{CashGapForecastQuery, Quantiles, TraceEntry, WorkCalendar, unsigned};
use crate::bdds_guard::invalid;
use crate::financial_contracts::ContractInstallment;
use crate::payment_request_state::PaymentRequestState;

/// Origin determines eligibility for inclusion in cash and tax credit allocation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OutflowKind {
    /// Outstanding tax-account obligation.
    EnsTax,
    /// Unsettled remainder of a payment request.
    Request(PaymentRequestState),
    /// Dated payroll obligation.
    Payroll,
    /// Contractual debit including principal and interest.
    Contract,
}

/// One outstanding obligation, supplied once even when backed by a linked request.
pub struct ScheduledOutflow {
    /// Source obligation.
    pub source_id: PrefixedUlid,
    /// Scheduled payment date.
    pub due_day: BusinessDate,
    /// Nonnegative open amount.
    pub outstanding: Money,
    /// Schedule source.
    pub kind: OutflowKind,
}

impl ScheduledOutflow {
    /// Consume a debit installment produced by FinancialContractScheduleService.
    pub fn from_installment(row: &ContractInstallment) -> Result<Self, ProblemDetails> {
        let cash = row.movement.cash;
        if cash.minor > 0 {
            return Err(invalid("Expected a payable contract installment"));
        }
        Ok(Self {
            source_id: row.movement.id.clone(),
            due_day: row.day,
            outstanding: Money::zero(cash.currency)
                .checked_sub(cash)
                .map_err(invalid)?,
            kind: OutflowKind::Contract,
        })
    }
}

/// Allocates available tax-account credit once, in payment order.
pub struct TaxPiggyBankService;

impl TaxPiggyBankService {
    /// Return net tax reserve and exact dated debits. Overdue open items fall on the
    /// first forecast day and tax debits roll forward to a working day.
    pub fn schedule(
        query: &CashGapForecastQuery,
        calendar: &WorkCalendar,
        credit: Money,
        rows: &[ScheduledOutflow],
    ) -> Result<(WireMoney, Vec<TraceEntry>), ProblemDetails> {
        let first = query.as_of_day.checked_add_days(1).map_err(invalid)?;
        let end = query.end()?;
        let mut credit = unsigned(credit, query.currency)?;
        let mut reserve = 0;
        let mut entries = Vec::new();
        let mut seen = BTreeSet::new();
        let mut ordered: Vec<_> = rows.iter().collect();
        ordered.sort_by_key(|row| (row.due_day, &row.source_id));
        for row in ordered {
            if !seen.insert(&row.source_id) {
                return Err(invalid("Duplicate outflow source"));
            }
            let mut due = row.due_day.max(first);
            let mut amount = unsigned(row.outstanding, query.currency)?;
            if due > end {
                continue;
            }
            let reason = match row.kind {
                OutflowKind::EnsTax => {
                    due = calendar.payment_workday(due)?;
                    if due > end {
                        continue;
                    }
                    let funded = credit.min(amount);
                    credit -= funded;
                    amount -= funded;
                    reserve += amount;
                    "ens_reserve"
                }
                OutflowKind::Request(
                    PaymentRequestState::ApprovedInCalendar | PaymentRequestState::PartiallyPaid,
                ) => "approved_request",
                OutflowKind::Request(_) => continue,
                OutflowKind::Payroll => "payroll",
                OutflowKind::Contract => "contract_installment",
            };
            entries.push(TraceEntry {
                day: due,
                source_id: Some(row.source_id.clone()),
                reason,
                contribution: Quantiles::from_minor([-amount; 3], query.currency)?,
            });
        }
        Ok((
            WireMoney::new(i64::try_from(reserve).map_err(invalid)?, query.currency),
            entries,
        ))
    }
}
