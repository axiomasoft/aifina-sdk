//! Pure spreadsheet/CSV export preparation utilities with formula-injection neutralization
//! and zero-float decimal formatting.

use erp_sdk_core::Money;
use serde::{Deserialize, Serialize};

/// Safe export cell value ready for streaming XLSX or CSV serialization.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum ExportCell {
    /// Sanitized UTF-8 string (neutralized against Excel formula injection).
    Text(String),
    /// Exact decimal string formatted from integer minor units (e.g. `"1234.50"`).
    DecimalString(String),
    /// Exact signed integer.
    Int(i64),
    /// Empty cell.
    Empty,
}

/// Tabular export sheet produced by pure report engines before handing bytes to a writer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TabularExportSheet {
    /// Sheet title.
    pub title: String,
    /// Ordered column headers.
    pub headers: Vec<String>,
    /// Data rows aligned with `headers`.
    pub rows: Vec<Vec<ExportCell>>,
}

/// Neutralizes spreadsheet formula injection (`=`, `+`, `-`, `@`, `\t`, `\r`) by prefixing `'`.
#[must_use]
pub fn sanitize_spreadsheet_cell(raw: &str) -> String {
    if matches!(
        raw.as_bytes().first(),
        Some(b'=' | b'+' | b'-' | b'@' | b'\t' | b'\r')
    ) {
        format!("'{raw}")
    } else {
        raw.to_owned()
    }
}

/// Formats integer minor-unit [`Money`] as an exact decimal string without floating-point math.
#[must_use]
pub fn format_minor_decimal(money: Money) -> String {
    let decimals = money
        .currency
        .try_scale()
        .map_or(2u8, |s| s.decimals());
    if decimals == 0 {
        return money.minor.to_string();
    }
    let sign = if money.minor < 0 { "-" } else { "" };
    let abs = money.minor.unsigned_abs();
    let factor = 10u128.pow(u32::from(decimals));
    let whole = u128::from(abs) / factor;
    let frac = u128::from(abs) % factor;
    let width = usize::from(decimals);
    format!("{sign}{whole}.{frac:0width$}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use erp_sdk_core::CurrencyCode;

    #[test]
    fn sanitizes_formulas_and_formats_exact_decimals() -> Result<(), Box<dyn std::error::Error>> {
        assert_eq!(sanitize_spreadsheet_cell("=CMD|'/C calc'!A0"), "'=CMD|'/C calc'!A0");
        assert_eq!(sanitize_spreadsheet_cell("+1+1"), "'+1+1");
        assert_eq!(sanitize_spreadsheet_cell("-100"), "'-100");
        assert_eq!(sanitize_spreadsheet_cell("@SUM(A1)"), "'@SUM(A1)");
        assert_eq!(sanitize_spreadsheet_cell("Normal Title"), "Normal Title");

        assert_eq!(format_minor_decimal(Money::new(12_345, CurrencyCode::USD)?), "123.45");
        assert_eq!(format_minor_decimal(Money::new(-5, CurrencyCode::RUB)?), "-0.05");
        assert_eq!(format_minor_decimal(Money::new(0, CurrencyCode::EUR)?), "0.00");
        Ok(())
    }
}
