//! Pure AR/AP open-item settlement allocation (FIFO) with exact integer math.

use erp_sdk_core::{BusinessDate, Money, ProblemDetails};
use serde::{Deserialize, Serialize};

/// Open receivable or payable item awaiting settlement allocation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenItem {
    /// Unique open-item identifier.
    pub item_id: String,
    /// Counterparty identifier string.
    pub party_id: String,
    /// Optional contract identifier string.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contract_id: Option<String>,
    /// Originating invoice/bill document ID string.
    pub document_id: String,
    /// Due date used for deterministic FIFO ordering.
    pub due_date: BusinessDate,
    /// Original billed amount.
    pub original_amount: Money,
    /// Remaining unsettled amount (`>= 0`).
    pub open_amount: Money,
}

/// Allocation applied against a single [`OpenItem`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettlementAllocation {
    /// Target open-item ID.
    pub open_item_id: String,
    /// Exact amount applied to this item.
    pub applied_amount: Money,
    /// Remaining open balance on this item after allocation.
    pub remaining_after: Money,
}

/// Allocates `payment` across `open_items` in deterministic `(due_date, item_id)` FIFO order.
///
/// Returns `(allocations, unallocated_advance)` where `sum(applied) + unallocated_advance == payment`.
pub fn allocate_fifo(
    open_items: &[OpenItem],
    payment: Money,
) -> Result<(Vec<SettlementAllocation>, Money), ProblemDetails> {
    if payment.minor <= 0 {
        return Err(ProblemDetails::from_code(
            "aifina.settlement.invalid_amount",
            "payment amount must be strictly positive",
        )
        .with_status(422));
    }

    let mut ordered: Vec<&OpenItem> = open_items.iter().collect();
    ordered.sort_by(|a, b| a.due_date.cmp(&b.due_date).then_with(|| a.item_id.cmp(&b.item_id)));

    let mut remaining = payment.minor;
    let mut allocations = Vec::new();
    for item in ordered {
        if remaining == 0 {
            break;
        }
        if item.open_amount.currency != payment.currency {
            return Err(ProblemDetails::from_code(
                "aifina.money.currency_mismatch",
                format!(
                    "open item `{}` currency {} does not match payment currency {}",
                    item.item_id, item.open_amount.currency, payment.currency
                ),
            )
            .with_status(422));
        }
        if item.open_amount.minor <= 0 {
            continue;
        }
        let apply = remaining.min(item.open_amount.minor);
        let left_item = item
            .open_amount
            .minor
            .checked_sub(apply)
            .ok_or_else(|| {
                ProblemDetails::from_code("aifina.money.overflow", "open item underflow")
                    .with_status(422)
            })?;
        remaining = remaining.checked_sub(apply).ok_or_else(|| {
            ProblemDetails::from_code("aifina.money.overflow", "payment remaining underflow")
                .with_status(422)
        })?;
        let applied_amount = Money::new(apply, payment.currency).map_err(|e| {
            ProblemDetails::from_code("aifina.money.invalid", e.to_string()).with_status(422)
        })?;
        let remaining_after = Money::new(left_item, payment.currency).map_err(|e| {
            ProblemDetails::from_code("aifina.money.invalid", e.to_string()).with_status(422)
        })?;
        allocations.push(SettlementAllocation {
            open_item_id: item.item_id.clone(),
            applied_amount,
            remaining_after,
        });
    }

    let advance = Money::new(remaining, payment.currency).map_err(|e| {
        ProblemDetails::from_code("aifina.money.invalid", e.to_string()).with_status(422)
    })?;
    Ok((allocations, advance))
}

#[cfg(test)]
mod tests {
    use super::*;
    use erp_sdk_core::CurrencyCode;

    #[test]
    fn allocates_fifo_with_partial_and_advance_remainder() -> Result<(), Box<dyn std::error::Error>>
    {
        let items = vec![
            OpenItem {
                item_id: "oi_2".to_owned(),
                party_id: "pty_1".to_owned(),
                contract_id: None,
                document_id: "doc_2".to_owned(),
                due_date: BusinessDate::new(2026, 4, 20)?,
                original_amount: Money::new(50_000, CurrencyCode::USD)?,
                open_amount: Money::new(50_000, CurrencyCode::USD)?,
            },
            OpenItem {
                item_id: "oi_1".to_owned(),
                party_id: "pty_1".to_owned(),
                contract_id: None,
                document_id: "doc_1".to_owned(),
                due_date: BusinessDate::new(2026, 4, 10)?,
                original_amount: Money::new(30_000, CurrencyCode::USD)?,
                open_amount: Money::new(30_000, CurrencyCode::USD)?,
            },
        ];
        let (allocs, advance) = allocate_fifo(&items, Money::new(95_000, CurrencyCode::USD)?)?;
        assert_eq!(allocs.len(), 2);
        assert_eq!(allocs[0].open_item_id, "oi_1");
        assert_eq!(allocs[0].applied_amount.minor, 30_000);
        assert_eq!(allocs[0].remaining_after.minor, 0);
        assert_eq!(allocs[1].open_item_id, "oi_2");
        assert_eq!(allocs[1].applied_amount.minor, 50_000);
        assert_eq!(allocs[1].remaining_after.minor, 0);
        assert_eq!(advance.minor, 15_000);
        Ok(())
    }
}
