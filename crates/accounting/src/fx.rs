//! Pure exact-rational FX currency conversion and period-end revaluation (zero floats).

use erp_sdk_core::{CurrencyCode, Money, ProblemDetails, RationalRate, RoundingMode, div_rounded};
use serde::{Deserialize, Serialize};

/// Result of converting a monetary amount using an exact rational exchange rate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FxConversionResult {
    /// Source monetary amount.
    pub source: Money,
    /// Converted amount in target currency.
    pub converted: Money,
    /// Rate applied (`target / source`).
    pub rate: RationalRate,
    /// Rounding policy applied.
    pub rounding: RoundingMode,
}

/// Period-end revaluation delta for a foreign-currency monetary balance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FxRevaluationEntry {
    /// Original foreign-currency balance.
    pub foreign_balance: Money,
    /// Prior carrying value in functional currency.
    pub prior_carrying: Money,
    /// Revalued carrying value at closing rate in functional currency.
    pub new_carrying: Money,
    /// Signed difference (`new_carrying - prior_carrying`; positive = gain on asset).
    pub delta: Money,
}

/// Converts `amount` to `target_currency` using exact `i128` rational arithmetic.
pub fn convert_currency(
    amount: Money,
    target_currency: CurrencyCode,
    rate: RationalRate,
    rounding: RoundingMode,
) -> Result<FxConversionResult, ProblemDetails> {
    if rate.num() <= 0 || rate.den() <= 0 {
        return Err(ProblemDetails::from_code(
            "aifina.accounting.invalid_fx_rate",
            "FX rate numerator and denominator must be strictly positive",
        )
        .with_status(422));
    }
    let converted_minor = if amount.currency == target_currency {
        amount.minor
    } else {
        let num = i128::from(amount.minor)
            .checked_mul(i128::from(rate.num()))
            .ok_or_else(overflow)?;
        let rounded = div_rounded(num, i128::from(rate.den()), rounding).map_err(|e| {
            ProblemDetails::from_code("aifina.accounting.fx_overflow", e.to_string())
                .with_status(422)
        })?;
        i64::try_from(rounded).map_err(|_| overflow())?
    };
    let converted = Money::new(converted_minor, target_currency).map_err(|e| {
        ProblemDetails::from_code("aifina.accounting.fx_invalid_money", e.to_string())
            .with_status(422)
    })?;
    Ok(FxConversionResult {
        source: amount,
        converted,
        rate,
        rounding,
    })
}

/// Computes the period-end FX revaluation delta comparing `prior_carrying` against
/// `foreign_balance` converted at `closing_rate`.
pub fn revalue_monetary_balance(
    foreign_balance: Money,
    prior_carrying: Money,
    closing_rate: RationalRate,
    rounding: RoundingMode,
) -> Result<FxRevaluationEntry, ProblemDetails> {
    let conv = convert_currency(
        foreign_balance,
        prior_carrying.currency,
        closing_rate,
        rounding,
    )?;
    let delta = conv.converted.checked_sub(prior_carrying).map_err(|e| {
        ProblemDetails::from_code("aifina.accounting.fx_overflow", e.to_string()).with_status(422)
    })?;
    Ok(FxRevaluationEntry {
        foreign_balance,
        prior_carrying,
        new_carrying: conv.converted,
        delta,
    })
}

fn overflow() -> ProblemDetails {
    ProblemDetails::from_code(
        "aifina.accounting.fx_overflow",
        "checked integer overflow during FX conversion",
    )
    .with_status(422)
}
