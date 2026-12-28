//! Pure fixed-asset depreciation engine and exact `i128` 18-decimal-place lease discounting math.

use erp_sdk_core::{
    BusinessDate, Money, ProblemDetails, QtyScaled11, RationalRate, RoundingMode, div_rounded,
};
use serde::{Deserialize, Serialize};

/// One unit (`10^18`) for internal fixed-point lease discounting factors.
pub const FIXED_SCALE_18: i128 = 1_000_000_000_000_000_000;

/// Supported fixed-asset depreciation methods.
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

/// Pure depreciation schedule input parameters.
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

/// Calculated depreciation charge for a single month-end period.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetDepreciationEntry {
    /// Asset identifier string.
    pub asset_id: String,
    /// Period-end calendar date.
    pub period_end: BusinessDate,
    /// Charge for this period.
    pub charge: Money,
    /// Remaining net book value after this charge.
    pub closing_nbv: Money,
}

fn month_number(date: BusinessDate) -> i32 {
    let d = date.inner();
    i32::from(d.year()) * 12 + i32::from(d.month())
}

fn share(total: Money, elapsed: i128, denominator: i128) -> Result<Money, ProblemDetails> {
    let n = i128::from(total.minor)
        .checked_mul(elapsed)
        .ok_or_else(|| invalid("depreciation overflow"))?;
    let minor =
        div_rounded(n, denominator, RoundingMode::HalfUp).map_err(|e| invalid(e.to_string()))?;
    let m64 = i64::try_from(minor).map_err(|_| invalid("depreciation exceeds i64"))?;
    Money::new(m64, total.currency).map_err(|e| invalid(e.to_string()))
}

fn balance_before(
    input: &AssetScheduleInput,
    month: BusinessDate,
    cumulative_output: i128,
) -> Result<Money, ProblemDetails> {
    let n = i128::from(input.useful_life_months);
    let k = i128::from(month_number(month) - month_number(input.start_date)).clamp(0, n);
    let (weight, total) = match input.method {
        AssetDepreciationMethod::Linear => (k, n),
        AssetDepreciationMethod::Diminishing => (k * (2 * n - k + 1), n * (n + 1)),
        AssetDepreciationMethod::UnitsOfProd(expected) => {
            if expected.raw() <= 0 || cumulative_output < 0 {
                return Err(invalid(
                    "expected output must be positive and cumulative non-negative",
                ));
            }
            (cumulative_output.min(expected.raw()), expected.raw())
        }
    };
    let basis_minor = (input.opening_basis.minor - input.salvage_value.minor).max(0);
    let basis = Money::new(basis_minor, input.opening_basis.currency)
        .map_err(|e| invalid(e.to_string()))?;
    input
        .opening_basis
        .checked_sub(share(basis, weight, total)?)
        .map_err(|e| invalid(e.to_string()))
}

/// Calculates one month's depreciation as the difference of two rounded cumulative targets.
pub fn depreciate_period(
    input: &AssetScheduleInput,
    period_end: BusinessDate,
    output_before: i128,
    output_after: i128,
) -> Result<AssetDepreciationEntry, ProblemDetails> {
    if input.useful_life_months == 0
        || input.opening_basis.minor < 0
        || input.salvage_value.minor < 0
        || input.opening_basis.currency != input.salvage_value.currency
    {
        return Err(invalid("invalid asset depreciation schedule"));
    }
    if output_before < 0 || output_after < output_before {
        return Err(invalid(
            "cumulative production must be non-negative and non-decreasing",
        ));
    }
    let next = period_end
        .checked_add_days(1)
        .map_err(|e| invalid(e.to_string()))?;
    let opening = balance_before(input, period_end, output_before)?;
    let closing = balance_before(input, next, output_after)?;
    let charge = opening
        .checked_sub(closing)
        .map_err(|e| invalid(e.to_string()))?;
    Ok(AssetDepreciationEntry {
        asset_id: input.asset_id.clone(),
        period_end,
        charge,
        closing_nbv: closing,
    })
}

/// Single lease cash-flow item for ACT/365 present-value discounting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LeaseCashFlow {
    /// Elapsed calendar days from lease commencement (`>= 0`).
    pub days_from_start: i128,
    /// Payment amount in minor units.
    pub amount_minor: i64,
}

/// Exact signed `floor_zero((a * b) / den)` using 256-bit intermediate product on overflow.
pub fn mul_div_i128(a: i128, b: i128, den: i128) -> Result<i128, ProblemDetails> {
    if den <= 0 {
        return Err(invalid("positive divisor required"));
    }
    if let Some(product) = a.checked_mul(b) {
        return Ok(product / den);
    }
    let negative = (a < 0) != (b < 0);
    let [low, high] = wide_product(a.unsigned_abs(), b.unsigned_abs());
    let divisor = den.unsigned_abs();
    if high >= divisor {
        return Err(invalid("mul_div_i128 overflow"));
    }
    let mut remainder = high;
    let mut quotient = 0_u128;
    for bit in (0..128).rev() {
        remainder = (remainder << 1) | ((low >> bit) & 1);
        if remainder >= divisor {
            remainder -= divisor;
            quotient |= 1 << bit;
        }
    }
    if negative && quotient == i128::MIN.unsigned_abs() {
        return Ok(i128::MIN);
    }
    let value = i128::try_from(quotient).map_err(|_| invalid("mul_div_i128 overflow"))?;
    Ok(if negative { -value } else { value })
}

fn wide_product(a: u128, b: u128) -> [u128; 2] {
    const MASK: u128 = u64::MAX as u128;
    let (a0, a1) = (a & MASK, a >> 64);
    let (b0, b1) = (b & MASK, b >> 64);
    let low = a0 * b0;
    let cross = a1 * b0 + (low >> 64);
    let middle = a0 * b1 + (cross & MASK);
    [
        (middle << 64) | (low & MASK),
        a1 * b1 + (cross >> 64) + (middle >> 64),
    ]
}

fn log_growth(rate: i128) -> Result<i128, ProblemDetails> {
    let mut x = FIXED_SCALE_18
        .checked_add(rate)
        .ok_or_else(|| invalid("rate overflow"))?;
    let mut log = 0_i128;
    while x >= 2 * FIXED_SCALE_18 {
        x /= 2;
        log += 693_147_180_559_945_309;
    }
    let z = mul_div_i128(x - FIXED_SCALE_18, FIXED_SCALE_18, x + FIXED_SCALE_18)?;
    let z2 = mul_div_i128(z, z, FIXED_SCALE_18)?;
    let mut term = z;
    let mut odd = 1_i128;
    while term / odd > 0 {
        log += 2 * (term / odd);
        term = mul_div_i128(term, z2, FIXED_SCALE_18)?;
        odd += 2;
    }
    Ok(log)
}

fn exp_fixed(mut x: i128) -> Result<i128, ProblemDetails> {
    let mut squares = 0u32;
    while x > FIXED_SCALE_18 / 2 {
        x /= 2;
        squares += 1;
    }
    let (mut sum, mut term) = (FIXED_SCALE_18, FIXED_SCALE_18);
    for n in 1.. {
        term = mul_div_i128(term, x, FIXED_SCALE_18 * n)?;
        if term == 0 {
            break;
        }
        sum += term;
    }
    for _ in 0..squares {
        sum = mul_div_i128(sum, sum, FIXED_SCALE_18)?;
    }
    Ok(sum)
}

/// Computes exact ACT/365 present value of `flows` at annual rational `discount_rate`.
pub fn present_value_act365(
    flows: &[LeaseCashFlow],
    discount_rate: RationalRate,
) -> Result<i64, ProblemDetails> {
    if discount_rate.num() < 0 || discount_rate.den() <= 0 {
        return Err(invalid("discount rate must be non-negative"));
    }
    let rate_scaled = mul_div_i128(
        i128::from(discount_rate.num()),
        FIXED_SCALE_18,
        i128::from(discount_rate.den()),
    )?;
    let ln_1_r = log_growth(rate_scaled)?;
    let mut pv_scaled = 0_i128;
    for flow in flows {
        if flow.days_from_start < 0 {
            return Err(invalid("days_from_start must be non-negative"));
        }
        let factor = if flow.days_from_start == 0 {
            FIXED_SCALE_18
        } else {
            exp_fixed(mul_div_i128(ln_1_r, flow.days_from_start, 365)?)?
        };
        let disc = mul_div_i128(i128::from(flow.amount_minor), FIXED_SCALE_18, factor)?;
        pv_scaled = pv_scaled
            .checked_add(disc)
            .ok_or_else(|| invalid("PV sum overflow"))?;
    }
    i64::try_from(pv_scaled).map_err(|_| invalid("PV exceeds i64"))
}

fn invalid(msg: impl Into<String>) -> ProblemDetails {
    ProblemDetails::from_code("aifina.accounting.invalid_asset", msg.into()).with_status(422)
}

#[cfg(test)]
mod tests {
    use super::*;
    use erp_sdk_core::CurrencyCode;

    #[test]
    fn linear_depreciation_and_act365_pv_exact() -> Result<(), Box<dyn std::error::Error>> {
        let input = AssetScheduleInput {
            asset_id: "ast_01".to_owned(),
            start_date: BusinessDate::new(2026, 1, 1)?,
            opening_basis: Money::new(120_000, CurrencyCode::RUB)?,
            salvage_value: Money::new(0, CurrencyCode::RUB)?,
            useful_life_months: 12,
            method: AssetDepreciationMethod::Linear,
        };
        let e = depreciate_period(&input, BusinessDate::new(2026, 1, 31)?, 0, 0)?;
        assert_eq!(e.charge.minor, 10_000);
        assert_eq!(e.closing_nbv.minor, 110_000);

        let pv = present_value_act365(
            &[LeaseCashFlow {
                days_from_start: 365,
                amount_minor: 110_000,
            }],
            RationalRate::new(10, 100)?,
        )?;
        assert!((pv - 100_000).abs() <= 1);
        Ok(())
    }
}
