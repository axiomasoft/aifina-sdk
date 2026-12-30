//! Fixed-asset commissioning, temporal estimates, and exact zero-float depreciation engines.

pub mod capex_and_commissioning;
pub mod commands;
pub mod depreciation_engine;
pub mod model;
pub mod temporal_revision;

pub use capex_and_commissioning::*;
pub use commands::*;
pub use depreciation_engine::*;
pub use model::*;
pub use temporal_revision::*;

use erp_sdk_core::{BusinessDate, Money, ProblemDetails, QtyScaled11};
use serde::{Deserialize, Serialize};

/// One unit (`10^18`) for internal fixed-point lease discounting factors.
pub const FIXED_SCALE_18: i128 = crate::lease::fixed_discount_math::SCALE;

/// Convenience cash-flow entry passed to [`present_value_act365`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LeaseCashFlow {
    /// Contractual payment due date.
    pub due_on: BusinessDate,
    /// Contractual cash flow amount.
    pub amount: Money,
}

/// Supported fixed-asset depreciation methods mapped to [`DepreciationMethod`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssetDepreciationMethod {
    /// Straight-line over useful life in months.
    Linear,
    /// Sum-of-the-years'-digits diminishing balance.
    Diminishing,
    /// Units of production relative to expected lifetime output.
    UnitsOfProd(QtyScaled11),
}

/// Convenience depreciation schedule input delegating directly to [`depreciate`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetScheduleInput {
    /// Asset identifier string.
    pub asset_id: String,
    /// Schedule start date (month-start effective date).
    pub start_date: BusinessDate,
    /// Opening carrying basis.
    pub opening_basis: Money,
    /// Salvage residual value.
    pub salvage_value: Money,
    /// Useful life in months.
    pub useful_life_months: u32,
    /// Depreciation method.
    pub method: AssetDepreciationMethod,
}

/// Convenience output entry returned by [`depreciate_period`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetDepreciationPeriodEntry {
    /// Asset identifier string.
    pub asset_id: String,
    /// Period-end calendar date.
    pub period_end: BusinessDate,
    /// Charge for this period.
    pub charge: Money,
    /// Remaining net book value after this charge.
    pub closing_nbv: Money,
}

/// Calculates one month's depreciation by delegating directly to [`depreciation_engine::depreciate`].
pub fn depreciate_period(
    input: &AssetScheduleInput,
    period_end: BusinessDate,
    output_before: i128,
    output_after: i128,
) -> Result<AssetDepreciationPeriodEntry, ProblemDetails> {
    use erp_sdk_core::{OrgId, domain::temporal::ValidInterval};

    let method = match input.method {
        AssetDepreciationMethod::Linear => DepreciationMethod::Linear,
        AssetDepreciationMethod::Diminishing => DepreciationMethod::Diminishing,
        AssetDepreciationMethod::UnitsOfProd(q) => DepreciationMethod::UnitsOfProd(q),
    };
    let asset_id = input
        .asset_id
        .parse()
        .unwrap_or_else(|_| aifina_sdk_domain::ids::AssetId::from_parts(0, 0, 1));
    let rev = AssetRevision {
        key: AssetKey {
            org_id: OrgId::from_parts(0, 0, 1),
            asset_id,
        },
        class: AssetClass::Fixed,
        valid: ValidInterval {
            valid_from: input.start_date,
            valid_to: None,
        },
        opening: input.opening_basis,
        estimate: BookEstimate {
            salvage: input.salvage_value,
            months: input.useful_life_months,
            method,
        },
        tax: TaxSchedule {
            start: input.start_date,
            basis: input.opening_basis,
            months: input.useful_life_months,
        },
    };
    let entry = depreciate(
        &rev,
        period_end,
        Production {
            before: output_before,
            after: output_after,
        },
    )
    .map_err(|e| {
        ProblemDetails::from_code("aifina.assets.invalid", format!("{e:?}")).with_status(422)
    })?;
    Ok(AssetDepreciationPeriodEntry {
        asset_id: input.asset_id.clone(),
        period_end,
        charge: entry.bu,
        closing_nbv: entry.closing_nbv,
    })
}

/// Convenience wrapper re-exporting [`crate::lease::fixed_discount_math::mul_div_i128`].
pub use crate::lease::fixed_discount_math::mul_div_i128;

/// Convenience wrapper delegating Act/365 present value calculation directly to [`crate::lease::discounting_engine::measure`].
pub fn present_value_act365(
    flows: &[LeaseCashFlow],
    commencement: BusinessDate,
    annual_rate: erp_sdk_core::RationalRate,
) -> Result<Money, ProblemDetails> {
    let Some(first) = flows.first() else {
        return Ok(Money::zero(erp_sdk_core::CurrencyCode::USD));
    };
    let zero_vat = Money::zero(first.amount.currency);
    let installments = flows
        .iter()
        .map(|f| crate::lease::Installment {
            until: f.due_on,
            net: f.amount,
            vat: zero_vat,
        })
        .collect();
    let terms = crate::lease::LeaseTerms {
        start: commencement,
        installments,
        timing: crate::lease::PaymentTiming::Arrears,
        mode: crate::lease::LeaseMode::Discounted,
        discount: crate::lease::DiscountMethod::DailyAct365(annual_rate),
        rounding: erp_sdk_core::RoundingMode::HalfUp,
    };
    let schedule = crate::lease::discounting_engine::measure(&terms).map_err(|e| {
        ProblemDetails::from_code("aifina.lease.invalid", format!("{e:?}")).with_status(422)
    })?;
    schedule
        .periods
        .first()
        .map(|p| p.opening.liability)
        .ok_or_else(|| ProblemDetails::from_code("aifina.lease.invalid", "empty lease schedule"))
}
