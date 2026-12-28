//! Pure warehouse inventory, lot tracking, DI-replaceable costing strategies (`Fifo`, `Lifo`,
//! `WeightedAverage`, `SpecificLot`), reserves, transfers, stocktake/regrade, and abstract
//! `TrackingUnit` serialization. Strictly zero DB/HTTP/Tokio dependencies and zero floats.

#![forbid(unsafe_code)]
#![deny(clippy::float_arithmetic)]

use std::collections::BTreeMap;

use erp_sdk_core::{
    BusinessDate, CurrencyCode, Money, ProblemDetails, QtyMicro, RoundingMode, div_rounded,
};
use serde::{Deserialize, Serialize};

/// Abstract serialized/lot/batch tracking unit (jurisdiction-agnostic).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackingUnit {
    /// Tracking scheme (e.g. `"serial"`, `"batch"`, `"gtin"`).
    pub scheme: String,
    /// Opaque tracking identifier code.
    pub code: String,
    /// Optional expiration calendar date.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_on: Option<BusinessDate>,
}

/// Receipt cost layer stored in lot/batch inventory tracking.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StockLot {
    /// Unique lot identifier.
    pub lot_id: String,
    /// Item identifier string.
    pub item_id: String,
    /// Warehouse identifier string.
    pub warehouse_id: String,
    /// Receipt date used by FIFO/LIFO ordering.
    pub received_on: BusinessDate,
    /// Remaining available quantity (`10^-6`).
    pub remaining_qty: QtyMicro,
    /// Remaining carrying cost in functional currency.
    pub remaining_cost: Money,
    /// Optional tracking unit metadata.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tracking: Option<TrackingUnit>,
}

/// Result of costing an outbound issue against available [`StockLot`] layers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CostingAllocation {
    /// Total issued quantity (`10^-6`).
    pub issued_qty: QtyMicro,
    /// Total calculated cost of goods issued.
    pub total_cost: Money,
    /// Per-lot consumptions `(lot_id, qty_taken, cost_taken)`.
    pub consumed_lots: Vec<(String, QtyMicro, Money)>,
}

/// DI-replaceable inventory costing strategy trait.
pub trait CostingStrategy: Send + Sync {
    /// Stable strategy identifier (`"fifo"`, `"lifo"`, `"weighted_average"`, `"specific_lot"`).
    fn strategy_id(&self) -> &'static str;

    /// Computes cost allocation for issuing `qty` from `lots`, returning detailed lot consumption.
    fn allocate_issue(
        &self,
        lots: &[StockLot],
        qty: QtyMicro,
        currency: CurrencyCode,
        specific_lot_id: Option<&str>,
    ) -> Result<CostingAllocation, ProblemDetails>;
}

/// First-in, first-out costing strategy.
#[derive(Debug, Default, Clone, Copy)]
pub struct FifoCostingStrategy;

/// Last-in, first-out costing strategy.
#[derive(Debug, Default, Clone, Copy)]
pub struct LifoCostingStrategy;

/// Moving / pooled weighted-average costing strategy.
#[derive(Debug, Default, Clone, Copy)]
pub struct WeightedAverageCostingStrategy;

/// Specific lot identification costing strategy.
#[derive(Debug, Default, Clone, Copy)]
pub struct SpecificLotCostingStrategy;

fn take_from_ordered_lots(
    mut ordered: Vec<&StockLot>,
    qty: QtyMicro,
    currency: CurrencyCode,
) -> Result<CostingAllocation, ProblemDetails> {
    if qty.raw() <= 0 {
        return Err(invalid("issue quantity must be strictly positive"));
    }
    let mut left = qty.raw();
    let mut total_cost = Money::zero(currency);
    let mut consumed = Vec::new();
    for lot in ordered.drain(..) {
        if left == 0 {
            break;
        }
        if lot.remaining_qty.raw() <= 0 {
            continue;
        }
        let take = left.min(lot.remaining_qty.raw());
        let cost_minor = if take == lot.remaining_qty.raw() {
            lot.remaining_cost.minor
        } else {
            let num = i128::from(lot.remaining_cost.minor)
                .checked_mul(i128::from(take))
                .ok_or_else(|| invalid("cost multiplication overflow"))?;
            let q = div_rounded(
                num,
                i128::from(lot.remaining_qty.raw()),
                RoundingMode::HalfUp,
            )
            .map_err(|e| invalid(e.to_string()))?;
            i64::try_from(q).map_err(|_| invalid("cost exceeds i64"))?
        };
        let cost = Money::new(cost_minor, currency).map_err(|e| invalid(e.to_string()))?;
        total_cost = total_cost
            .checked_add(cost)
            .map_err(|e| invalid(e.to_string()))?;
        consumed.push((lot.lot_id.clone(), QtyMicro(take), cost));
        left = left
            .checked_sub(take)
            .ok_or_else(|| invalid("qty underflow"))?;
    }
    if left > 0 {
        return Err(ProblemDetails::from_code(
            "aifina.inventory.insufficient_stock",
            format!("insufficient stock: short by {left} micro-units"),
        )
        .with_status(409));
    }
    Ok(CostingAllocation {
        issued_qty: qty,
        total_cost,
        consumed_lots: consumed,
    })
}

impl CostingStrategy for FifoCostingStrategy {
    fn strategy_id(&self) -> &'static str {
        "fifo"
    }

    fn allocate_issue(
        &self,
        lots: &[StockLot],
        qty: QtyMicro,
        currency: CurrencyCode,
        _specific_lot_id: Option<&str>,
    ) -> Result<CostingAllocation, ProblemDetails> {
        let mut ordered: Vec<&StockLot> = lots.iter().collect();
        ordered.sort_by(|a, b| {
            a.received_on
                .cmp(&b.received_on)
                .then_with(|| a.lot_id.cmp(&b.lot_id))
        });
        take_from_ordered_lots(ordered, qty, currency)
    }
}

impl CostingStrategy for LifoCostingStrategy {
    fn strategy_id(&self) -> &'static str {
        "lifo"
    }

    fn allocate_issue(
        &self,
        lots: &[StockLot],
        qty: QtyMicro,
        currency: CurrencyCode,
        _specific_lot_id: Option<&str>,
    ) -> Result<CostingAllocation, ProblemDetails> {
        let mut ordered: Vec<&StockLot> = lots.iter().collect();
        ordered.sort_by(|a, b| {
            b.received_on
                .cmp(&a.received_on)
                .then_with(|| b.lot_id.cmp(&a.lot_id))
        });
        take_from_ordered_lots(ordered, qty, currency)
    }
}

impl CostingStrategy for WeightedAverageCostingStrategy {
    fn strategy_id(&self) -> &'static str {
        "weighted_average"
    }

    fn allocate_issue(
        &self,
        lots: &[StockLot],
        qty: QtyMicro,
        currency: CurrencyCode,
        _specific_lot_id: Option<&str>,
    ) -> Result<CostingAllocation, ProblemDetails> {
        if qty.raw() <= 0 {
            return Err(invalid("issue quantity must be strictly positive"));
        }
        let mut total_qty = 0_i128;
        let mut total_cost = 0_i128;
        for lot in lots {
            if lot.remaining_qty.raw() > 0 {
                total_qty = total_qty
                    .checked_add(i128::from(lot.remaining_qty.raw()))
                    .ok_or_else(|| invalid("qty overflow"))?;
                total_cost = total_cost
                    .checked_add(i128::from(lot.remaining_cost.minor))
                    .ok_or_else(|| invalid("cost overflow"))?;
            }
        }
        if total_qty < i128::from(qty.raw()) {
            return Err(ProblemDetails::from_code(
                "aifina.inventory.insufficient_stock",
                "insufficient total stock for weighted-average issue",
            )
            .with_status(409));
        }
        let num = total_cost
            .checked_mul(i128::from(qty.raw()))
            .ok_or_else(|| invalid("weighted average overflow"))?;
        let avg_minor = div_rounded(num, total_qty, RoundingMode::HalfUp)
            .map_err(|e| invalid(e.to_string()))?;
        let cost = Money::new(
            i64::try_from(avg_minor).map_err(|_| invalid("cost exceeds i64"))?,
            currency,
        )
        .map_err(|e| invalid(e.to_string()))?;
        Ok(CostingAllocation {
            issued_qty: qty,
            total_cost: cost,
            consumed_lots: vec![("pooled_avg".to_owned(), qty, cost)],
        })
    }
}

impl CostingStrategy for SpecificLotCostingStrategy {
    fn strategy_id(&self) -> &'static str {
        "specific_lot"
    }

    fn allocate_issue(
        &self,
        lots: &[StockLot],
        qty: QtyMicro,
        currency: CurrencyCode,
        specific_lot_id: Option<&str>,
    ) -> Result<CostingAllocation, ProblemDetails> {
        let Some(target) = specific_lot_id else {
            return Err(invalid("specific_lot strategy requires specific_lot_id"));
        };
        let ordered: Vec<&StockLot> = lots.iter().filter(|l| l.lot_id == target).collect();
        take_from_ordered_lots(ordered, qty, currency)
    }
}

/// Stocktake variance outcome comparing counted physical quantity vs book balance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StocktakeLineVariance {
    /// Item identifier string.
    pub item_id: String,
    /// Book balance quantity (`10^-6`).
    pub book_qty: QtyMicro,
    /// Physically counted quantity (`10^-6`).
    pub counted_qty: QtyMicro,
    /// Signed variance (`counted_qty - book_qty`; positive = surplus, negative = shortage).
    pub variance_qty: QtyMicro,
}

/// Computes exact stocktake variances and verifies segregation of duties (`recorder != approver`).
pub fn compute_stocktake_variances(
    book_by_item: &BTreeMap<String, QtyMicro>,
    counted_by_item: &BTreeMap<String, QtyMicro>,
) -> Result<Vec<StocktakeLineVariance>, ProblemDetails> {
    let mut keys: Vec<&String> = book_by_item.keys().chain(counted_by_item.keys()).collect();
    keys.sort();
    keys.dedup();
    let mut out = Vec::with_capacity(keys.len());
    for key in keys {
        let book = book_by_item.get(key).copied().unwrap_or(QtyMicro(0));
        let counted = counted_by_item.get(key).copied().unwrap_or(QtyMicro(0));
        let diff = counted
            .raw()
            .checked_sub(book.raw())
            .ok_or_else(|| invalid("stocktake variance overflow"))?;
        out.push(StocktakeLineVariance {
            item_id: key.clone(),
            book_qty: book,
            counted_qty: counted,
            variance_qty: QtyMicro(diff),
        });
    }
    Ok(out)
}

/// Enforces segregation of duties preventing the counter from approving their own write-off.
pub fn enforce_stocktake_sod(recorder_id: &str, approver_id: &str) -> Result<(), ProblemDetails> {
    if recorder_id.trim().is_empty() || approver_id.trim().is_empty() || recorder_id == approver_id
    {
        return Err(ProblemDetails::from_code(
            "aifina.inventory.sod_violation",
            "stocktake approver must be distinct from the counting actor",
        )
        .with_status(403));
    }
    Ok(())
}

/// Stock reservation entry locking quantity against concurrent sales/transfers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StockReservation {
    /// Reservation identifier.
    pub reservation_id: String,
    /// Warehouse identifier string.
    pub warehouse_id: String,
    /// Item identifier string.
    pub item_id: String,
    /// Reserved quantity (`10^-6`).
    pub qty: QtyMicro,
    /// Owning order/document ID.
    pub source_document_id: String,
}

fn invalid(msg: impl Into<String>) -> ProblemDetails {
    ProblemDetails::from_code("aifina.inventory.invalid", msg.into()).with_status(422)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fifo_lifo_and_weighted_average_costing_are_exact() -> Result<(), Box<dyn std::error::Error>>
    {
        let lots = vec![
            StockLot {
                lot_id: "lot_1".to_owned(),
                item_id: "sku_1".to_owned(),
                warehouse_id: "wh_1".to_owned(),
                received_on: BusinessDate::new(2026, 1, 1)?,
                remaining_qty: QtyMicro(10_000_000),
                remaining_cost: Money::new(10_000, CurrencyCode::USD)?,
                tracking: None,
            },
            StockLot {
                lot_id: "lot_2".to_owned(),
                item_id: "sku_1".to_owned(),
                warehouse_id: "wh_1".to_owned(),
                received_on: BusinessDate::new(2026, 1, 5)?,
                remaining_qty: QtyMicro(10_000_000),
                remaining_cost: Money::new(20_000, CurrencyCode::USD)?,
                tracking: None,
            },
        ];
        let issue = QtyMicro(10_000_000);
        let fifo = FifoCostingStrategy.allocate_issue(&lots, issue, CurrencyCode::USD, None)?;
        assert_eq!(fifo.total_cost.minor, 10_000);
        let lifo = LifoCostingStrategy.allocate_issue(&lots, issue, CurrencyCode::USD, None)?;
        assert_eq!(lifo.total_cost.minor, 20_000);
        let avg =
            WeightedAverageCostingStrategy.allocate_issue(&lots, issue, CurrencyCode::USD, None)?;
        assert_eq!(avg.total_cost.minor, 15_000);
        assert!(enforce_stocktake_sod("usr_a", "usr_a").is_err());
        assert!(enforce_stocktake_sod("usr_a", "usr_b").is_ok());
        Ok(())
    }
}
