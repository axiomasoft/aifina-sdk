//! Pure jurisdiction-agnostic tax core: regime definitions, effective-dated rational rate
//! brackets, inclusive/exclusive/line/document calculation, tax register entries, amended
//! periods, and the pluggable [`TaxPackHook`] / [`TaxCalculator`] extension point.
//! Strictly zero country rules, zero DB/HTTP/Tokio deps, and zero floats.

#![forbid(unsafe_code)]
#![deny(clippy::float_arithmetic)]

pub mod application;
pub mod domain;
pub mod ports;

use erp_sdk_core::{
    BusinessDate, CurrencyCode, Money, ProblemDetails, RationalRate, RoundingMode, TenantCtx,
    div_rounded,
};
use erp_sdk_ports::BoxFuture;
use serde::{Deserialize, Serialize};

/// Effective-dated tax rate interval (`[effective_from, effective_to)`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaxRateBracket {
    /// Rate identifier (e.g. `"standard"`, `"reduced"`, `"zero"`).
    pub rate_code: String,
    /// Exact rational rate (e.g. `20/100`).
    pub rate: RationalRate,
    /// Inclusive start date.
    pub effective_from: BusinessDate,
    /// Optional exclusive end date.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effective_to: Option<BusinessDate>,
}

impl TaxRateBracket {
    /// Returns `true` if this bracket applies on calendar date `as_of`.
    #[must_use]
    pub fn is_active_on(&self, as_of: BusinessDate) -> bool {
        as_of >= self.effective_from && self.effective_to.is_none_or(|end| as_of < end)
    }
}

/// Jurisdiction-neutral tax regime definition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaxRegimeDefinition {
    /// Unique regime code (e.g. `"standard_vat"`, `"sales_tax_tier_a"`).
    pub regime_code: String,
    /// Display title.
    pub title: String,
    /// Functional tax currency.
    pub currency: CurrencyCode,
    /// Default rounding rule applied during tax extraction/addition.
    pub rounding: RoundingMode,
    /// Effective-dated rate brackets.
    pub brackets: Vec<TaxRateBracket>,
}

impl TaxRegimeDefinition {
    /// Resolves the active rate bracket for `rate_code` on `as_of`.
    #[must_use]
    pub fn resolve_rate(&self, rate_code: &str, as_of: BusinessDate) -> Option<&TaxRateBracket> {
        self.brackets
            .iter()
            .find(|b| b.rate_code == rate_code && b.is_active_on(as_of))
    }
}

/// Exact net/tax/gross decomposition for a line or document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaxQuote {
    /// Amount excluding tax.
    pub net: Money,
    /// Computed tax amount.
    pub tax: Money,
    /// Gross total (`net + tax`).
    pub gross: Money,
    /// Applied rational rate.
    pub rate: RationalRate,
}

/// Computes exact tax for a single line (exclusive or inclusive) using checked integer math.
pub fn compute_tax_amount(
    amount: Money,
    rate: RationalRate,
    inclusive: bool,
    rounding: RoundingMode,
) -> Result<TaxQuote, ProblemDetails> {
    if amount.minor < 0 || rate.num() < 0 || rate.den() <= 0 {
        return Err(invalid(
            "tax amount and rate must be non-negative with positive denominator",
        ));
    }
    let a = i128::from(amount.minor);
    let num = i128::from(rate.num());
    let den = i128::from(rate.den());
    let (net_i128, tax_i128, gross_i128) = if inclusive {
        let total_den = den
            .checked_add(num)
            .ok_or_else(|| invalid("tax den overflow"))?;
        let tax_num = a
            .checked_mul(num)
            .ok_or_else(|| invalid("tax num overflow"))?;
        let tax = div_rounded(tax_num, total_den, rounding).map_err(|e| invalid(e.to_string()))?;
        let net = a
            .checked_sub(tax)
            .ok_or_else(|| invalid("tax net underflow"))?;
        (net, tax, a)
    } else {
        let tax = domain::calculator::calculate(amount, rate, rounding, 2)
            .map_err(|e| invalid(e.to_string()))?;
        let gross = amount
            .checked_add(tax)
            .map_err(|e| invalid(e.to_string()))?;
        (a, i128::from(tax.minor), i128::from(gross.minor))
    };
    Ok(TaxQuote {
        net: to_money(net_i128, amount.currency)?,
        tax: to_money(tax_i128, amount.currency)?,
        gross: to_money(gross_i128, amount.currency)?,
        rate,
    })
}

/// Aggregates line-level [`TaxQuote`]s into a document-level total verifying matching currencies.
pub fn aggregate_document_taxes(
    quotes: &[TaxQuote],
    currency: CurrencyCode,
) -> Result<TaxQuote, ProblemDetails> {
    let mut net = Money::zero(currency);
    let mut tax = Money::zero(currency);
    let mut gross = Money::zero(currency);
    for q in quotes {
        net = net.checked_add(q.net).map_err(|e| invalid(e.to_string()))?;
        tax = tax.checked_add(q.tax).map_err(|e| invalid(e.to_string()))?;
        gross = gross
            .checked_add(q.gross)
            .map_err(|e| invalid(e.to_string()))?;
    }
    Ok(TaxQuote {
        net,
        tax,
        gross,
        rate: RationalRate::new(0, 1).map_err(|e| invalid(e.to_string()))?,
    })
}

/// Entry recorded in a jurisdiction-agnostic tax register.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaxRegisterEntry {
    /// Register key (e.g. `"output_tax"`, `"input_credit"`).
    pub register_key: String,
    /// Source document identifier.
    pub source_document_id: String,
    /// Economic date of the taxable event.
    pub economic_date: BusinessDate,
    /// Revision number (`0` = original filing, `>= 1` = amended return).
    pub amendment_seq: u32,
    /// Taxable base net amount.
    pub base_amount: Money,
    /// Tax amount.
    pub tax_amount: Money,
}

/// Amended-period delta comparing a restated filing against the prior filed revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AmendedPeriodDelta {
    /// Period identifier (`"YYYY-MM"` or `"YYYY-QN"`).
    pub period_key: String,
    /// Prior revision number.
    pub from_revision: u32,
    /// New revision number.
    pub to_revision: u32,
    /// Signed difference (`new_tax - prior_tax`).
    pub tax_delta: Money,
}

/// Computes the signed tax delta for an amended period filing.
pub fn compute_amendment_delta(
    period_key: impl Into<String>,
    from_revision: u32,
    to_revision: u32,
    prior_tax: Money,
    restated_tax: Money,
) -> Result<AmendedPeriodDelta, ProblemDetails> {
    if to_revision <= from_revision {
        return Err(invalid(
            "amended revision must strictly exceed prior revision",
        ));
    }
    let tax_delta = restated_tax
        .checked_sub(prior_tax)
        .map_err(|e| invalid(e.to_string()))?;
    Ok(AmendedPeriodDelta {
        period_key: period_key.into(),
        from_revision,
        to_revision,
        tax_delta,
    })
}

/// DI-replaceable country/vertical tax calculator hook (country packs plug in here).
pub trait TaxPackHook: Send + Sync {
    /// Pack identifier (e.g. `"pack.vat_standard"`).
    fn pack_id(&self) -> &str;

    /// Computes exact line tax applying pack-specific exemptions or brackets.
    fn compute_line<'a>(
        &'a self,
        ctx: &'a TenantCtx,
        amount: Money,
        rate: RationalRate,
        inclusive: bool,
        rounding: RoundingMode,
    ) -> BoxFuture<'a, Result<TaxQuote, ProblemDetails>>;
}

/// Convenience trait alias matching SDK terminology.
pub trait TaxCalculator: TaxPackHook {}
impl<T: TaxPackHook + ?Sized> TaxCalculator for T {}

/// Pure default calculator performing standard rational tax extraction/addition.
#[derive(Debug, Default, Clone, Copy)]
pub struct DefaultTaxCalculator;

impl TaxPackHook for DefaultTaxCalculator {
    fn pack_id(&self) -> &str {
        "aifina.tax_core.default"
    }

    fn compute_line<'a>(
        &'a self,
        _ctx: &'a TenantCtx,
        amount: Money,
        rate: RationalRate,
        inclusive: bool,
        rounding: RoundingMode,
    ) -> BoxFuture<'a, Result<TaxQuote, ProblemDetails>> {
        Box::pin(async move { compute_tax_amount(amount, rate, inclusive, rounding) })
    }
}

fn to_money(minor: i128, currency: CurrencyCode) -> Result<Money, ProblemDetails> {
    let m64 = i64::try_from(minor).map_err(|_| invalid("tax amount exceeds i64"))?;
    Money::new(m64, currency).map_err(|e| invalid(e.to_string()))
}

fn invalid(msg: impl Into<String>) -> ProblemDetails {
    ProblemDetails::from_code("aifina.tax.invalid", msg.into()).with_status(422)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exclusive_inclusive_and_amendment_delta_are_exact() -> Result<(), Box<dyn std::error::Error>>
    {
        let rate = RationalRate::new(20, 100)?;
        let excl = compute_tax_amount(
            Money::new(10_000, CurrencyCode::USD)?,
            rate,
            false,
            RoundingMode::HalfUp,
        )?;
        assert_eq!(excl.tax.minor, 2_000);
        assert_eq!(excl.gross.minor, 12_000);

        let incl = compute_tax_amount(
            Money::new(12_000, CurrencyCode::USD)?,
            rate,
            true,
            RoundingMode::HalfUp,
        )?;
        assert_eq!(incl.net.minor, 10_000);
        assert_eq!(incl.tax.minor, 2_000);

        let delta = compute_amendment_delta(
            "2026-Q1",
            0,
            1,
            Money::new(2_000, CurrencyCode::USD)?,
            Money::new(2_500, CurrencyCode::USD)?,
        )?;
        assert_eq!(delta.tax_delta.minor, 500);
        Ok(())
    }
}
