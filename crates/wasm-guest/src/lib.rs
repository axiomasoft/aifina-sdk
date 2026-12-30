//! Zero-dependency, `#![no_std]`, zero-float guest SDK for dynamic AiFina WASM plugins
//! targeting the canonical `aifina:sdk/plugin@1.0.0` WIT contract.

#![no_std]
#![forbid(unsafe_code)]
#![deny(missing_docs)]

extern crate alloc;

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write as _;

/// Canonical WIT world identifier for dynamic AiFina SDK plugins.
pub const CANONICAL_AIFINA_PLUGIN_WORLD: &str = "aifina:sdk/plugin@1.0.0";

/// Embedded WIT contract source for `aifina:sdk@1.0.0`.
pub const AIFINA_SDK_PLUGIN_WIT: &str =
    include_str!("../../../contracts/wit/aifina-sdk-plugin-1.0.wit");

/// Exact integer monetary value in ISO-4217 minor units (strictly zero floating point).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginMoney {
    /// Exact signed integer minor units.
    pub minor: i64,
    /// Three-letter ISO-4217 currency code (e.g. `"RUB"`, `"USD"`).
    pub currency: String,
}

impl PluginMoney {
    /// Creates a new exact monetary amount.
    #[must_use]
    pub fn new(minor: i64, currency: impl Into<String>) -> Self {
        Self {
            minor,
            currency: currency.into(),
        }
    }

    /// Serializes as canonical JSON `{"currency":"...","minor":123}`.
    #[must_use]
    pub fn to_canonical_json(&self) -> String {
        let mut out = String::new();
        out.push_str("{\"currency\":");
        push_escaped_json_string(&mut out, &self.currency);
        out.push_str(",\"minor\":");
        let _ = write!(out, "{}", self.minor);
        out.push('}');
        out
    }
}

/// Additive register movement computed by a plugin posting hook.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginMovement {
    /// Target accumulation register key (e.g. `"wasm.bonus_accrual"`).
    pub register_key: String,
    /// Movement record kind (`"receipt"`, `"expense"`, or `"turnover"`).
    pub record_kind: String,
    /// Exact monetary amount.
    pub amount: PluginMoney,
    /// Exact quantity in micro-units (`10^-6`).
    pub qty_micro: i64,
    /// Canonical JSON object string of register dimensions.
    pub dimensions_jcs: String,
}

impl PluginMovement {
    /// Serializes as canonical JSON with keys in lexicographical order.
    #[must_use]
    pub fn to_canonical_json(&self) -> String {
        let dims = if self.dimensions_jcs.trim().is_empty() {
            "{}"
        } else {
            self.dimensions_jcs.as_str()
        };
        let mut out = String::new();
        out.push_str("{\"amount\":");
        out.push_str(&self.amount.to_canonical_json());
        out.push_str(",\"dimensions\":");
        out.push_str(dims);
        out.push_str(",\"qtyMicro\":");
        let _ = write!(out, "{}", self.qty_micro);
        out.push_str(",\"recordKind\":");
        push_escaped_json_string(&mut out, &self.record_kind);
        out.push_str(",\"registerKey\":");
        push_escaped_json_string(&mut out, &self.register_key);
        out.push('}');
        out
    }
}

/// Additive balanced general-ledger line emitted by a plugin posting hook.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginLedgerLine {
    /// Debit account code.
    pub account_debit: String,
    /// Credit account code.
    pub account_credit: String,
    /// Exact monetary amount.
    pub amount: PluginMoney,
    /// Human-readable posting memo.
    pub memo: String,
}

impl PluginLedgerLine {
    /// Serializes as canonical JSON with keys in lexicographical order.
    #[must_use]
    pub fn to_canonical_json(&self) -> String {
        let mut out = String::new();
        out.push_str("{\"accountCredit\":");
        push_escaped_json_string(&mut out, &self.account_credit);
        out.push_str(",\"accountDebit\":");
        push_escaped_json_string(&mut out, &self.account_debit);
        out.push_str(",\"amount\":");
        out.push_str(&self.amount.to_canonical_json());
        out.push_str(",\"memo\":");
        push_escaped_json_string(&mut out, &self.memo);
        out.push('}');
        out
    }
}

/// Complete delta returned from `posting-hook.build-movements`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PluginPostingDelta {
    /// Additive register movements.
    pub movements: Vec<PluginMovement>,
    /// Additive balanced ledger lines.
    pub ledger_lines: Vec<PluginLedgerLine>,
}

impl PluginPostingDelta {
    /// Serializes as canonical JSON with keys in lexicographical order.
    #[must_use]
    pub fn to_canonical_json(&self) -> String {
        let mut out = String::new();
        out.push_str("{\"ledgerLines\":[");
        for (i, line) in self.ledger_lines.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            out.push_str(&line.to_canonical_json());
        }
        out.push_str("],\"movements\":[");
        for (i, mv) in self.movements.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            out.push_str(&mv.to_canonical_json());
        }
        out.push_str("]}");
        out
    }
}

/// Declarative plugin manifest returned from `plugin-lifecycle.describe-manifest`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginManifestDescriptor {
    /// Unique canonical module identifier (e.g. `"vendor.wasm_bonus_hook"`).
    pub module_id: String,
    /// SemVer module version.
    pub version: String,
    /// Human-readable display name.
    pub name: String,
    /// Short summary description.
    pub description: String,
    /// Document kinds intercepted by this plugin's posting hooks.
    pub doc_kinds: Vec<String>,
    /// Command keys handled by `handle-command`.
    pub commands: Vec<String>,
    /// Event topic patterns handled by `on-event`.
    pub event_topics: Vec<String>,
}

impl PluginManifestDescriptor {
    /// Serializes as canonical JSON with keys in lexicographical order.
    #[must_use]
    pub fn to_canonical_json(&self) -> String {
        let mut out = String::new();
        out.push_str("{\"commands\":");
        push_json_string_array(&mut out, &self.commands);
        out.push_str(",\"description\":");
        push_escaped_json_string(&mut out, &self.description);
        out.push_str(",\"docKinds\":");
        push_json_string_array(&mut out, &self.doc_kinds);
        out.push_str(",\"eventTopics\":");
        push_json_string_array(&mut out, &self.event_topics);
        out.push_str(",\"moduleId\":");
        push_escaped_json_string(&mut out, &self.module_id);
        out.push_str(",\"name\":");
        push_escaped_json_string(&mut out, &self.name);
        out.push_str(",\"version\":");
        push_escaped_json_string(&mut out, &self.version);
        out.push('}');
        out
    }
}

/// Structured error returned by a plugin handler as canonical JSON.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginError {
    /// Machine-readable error code.
    pub code: String,
    /// Diagnostic explanation string.
    pub detail: String,
}

impl PluginError {
    /// Creates a new plugin error.
    #[must_use]
    pub fn new(code: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            detail: detail.into(),
        }
    }

    /// Serializes as canonical JSON `{"code":"...","detail":"..."}`.
    #[must_use]
    pub fn to_canonical_json(&self) -> String {
        let mut out = String::new();
        out.push_str("{\"code\":");
        push_escaped_json_string(&mut out, &self.code);
        out.push_str(",\"detail\":");
        push_escaped_json_string(&mut out, &self.detail);
        out.push('}');
        out
    }
}

/// Idiomatic Rust trait implemented by dynamic AiFina WASM plugins.
pub trait AifinaWasmPlugin {
    /// Returns the plugin's [`PluginManifestDescriptor`].
    fn describe_manifest() -> PluginManifestDescriptor;
    /// Returns canonical JCS metadata bundle JSON.
    fn describe_metadata() -> String {
        String::from("{}")
    }
    /// Handles a dynamic command call.
    fn handle_command(
        _command_key: &str,
        _payload_jcs: &str,
        _tenant_ctx_jcs: &str,
    ) -> Result<String, PluginError> {
        Err(PluginError::new(
            "aifina.wasm.command_not_found",
            "command is not implemented by this plugin",
        ))
    }
    /// Handles a subscribed domain/integration event.
    fn on_event(_event_envelope_jcs: &str, _tenant_ctx_jcs: &str) -> Result<(), PluginError> {
        Ok(())
    }
    /// Validates a document before posting.
    fn before_post(_doc_jcs: &str, _ctx_jcs: &str) -> Result<(), PluginError> {
        Ok(())
    }
    /// Computes additive register movements and balanced ledger lines.
    fn build_movements(_doc_jcs: &str, _ctx_jcs: &str) -> Result<PluginPostingDelta, PluginError> {
        Ok(PluginPostingDelta::default())
    }
    /// Non-mutating post-commit hook.
    fn after_post(_doc_jcs: &str, _ctx_jcs: &str) -> Result<(), PluginError> {
        Ok(())
    }
    /// Validates or vetoes unposting/reversal.
    fn before_unpost(_doc_jcs: &str, _ctx_jcs: &str) -> Result<(), PluginError> {
        Ok(())
    }
    /// Validates document structure before save.
    fn validate_document(_doc_jcs: &str, _ctx_jcs: &str) -> Result<String, PluginError> {
        Ok(String::from("{\"valid\":true}"))
    }
}

/// Escapes and wraps `input` as a JSON string literal.
#[must_use]
pub fn escape_json_string(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 2);
    push_escaped_json_string(&mut out, input);
    out
}

fn push_escaped_json_string(out: &mut String, input: &str) {
    out.push('"');
    for ch in input.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn push_json_string_array(out: &mut String, items: &[String]) {
    out.push('[');
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        push_escaped_json_string(out, item);
    }
    out.push(']');
}

fn find_json_value_start<'a>(json: &'a str, key: &str) -> Option<&'a str> {
    let mut pattern = String::with_capacity(key.len() + 2);
    push_escaped_json_string(&mut pattern, key);
    let mut search = json;
    while let Some(pos) = search.find(&pattern) {
        let after_key = &search[pos + pattern.len()..];
        let trimmed = after_key.trim_start();
        if let Some(rest) = trimmed.strip_prefix(':') {
            return Some(rest.trim_start());
        }
        search = after_key;
    }
    None
}

/// Extracts an unescaped string field value by `key` from a JSON object string (`no_std`, zero floats).
#[must_use]
pub fn extract_json_string(jcs: &str, key: &str) -> Option<String> {
    let rest = find_json_value_start(jcs, key)?;
    let inner = rest.strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '"' => return Some(out),
            '\\' => match chars.next()? {
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                '/' => out.push('/'),
                'u' => {
                    let mut hex_buf = String::with_capacity(4);
                    for _ in 0..4 {
                        hex_buf.push(chars.next()?);
                    }
                    let code = u32::from_str_radix(&hex_buf, 16).ok()?;
                    out.push(char::from_u32(code)?);
                }
                _ => return None,
            },
            c => out.push(c),
        }
    }
    None
}

/// Extracts a signed 64-bit integer field value (encoded as JSON integer or numeric string).
#[must_use]
pub fn extract_json_i64(jcs: &str, key: &str) -> Option<i64> {
    let rest = find_json_value_start(jcs, key)?;
    if let Some(quoted) = rest.strip_prefix('"') {
        let end = quoted.find('"')?;
        return quoted[..end].parse::<i64>().ok();
    }
    let bytes = rest.as_bytes();
    let mut end = 0usize;
    if bytes.first() == Some(&b'-') {
        end = 1;
    }
    while end < bytes.len() && bytes[end].is_ascii_digit() {
        end += 1;
    }
    if end == 0 || (end == 1 && bytes[0] == b'-') {
        return None;
    }
    rest[..end].parse::<i64>().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::ToString;
    use alloc::vec;

    #[test]
    fn canonical_json_and_extractors_zero_float() {
        let manifest = PluginManifestDescriptor {
            module_id: "vendor.wasm_bonus_hook".to_string(),
            version: "1.0.0".to_string(),
            name: "Bonus Hook".to_string(),
            description: "Exact 5% integer bonus".to_string(),
            doc_kinds: vec!["enterprise.sales_order".to_string()],
            commands: vec!["wasm.bonus.ping".to_string()],
            event_topics: vec!["doc.posted".to_string()],
        };
        let mj = manifest.to_canonical_json();
        assert_eq!(
            extract_json_string(&mj, "moduleId").as_deref(),
            Some("vendor.wasm_bonus_hook")
        );
        assert_eq!(
            extract_json_string(&mj, "version").as_deref(),
            Some("1.0.0")
        );

        let delta = PluginPostingDelta {
            movements: vec![PluginMovement {
                register_key: "wasm.bonus_accrual".to_string(),
                record_kind: "receipt".to_string(),
                amount: PluginMoney::new(1000, "RUB"),
                qty_micro: 1_000_000,
                dimensions_jcs: "{\"source\":\"wasm_plugin\"}".to_string(),
            }],
            ledger_lines: Vec::new(),
        };
        let dj = delta.to_canonical_json();
        assert_eq!(extract_json_i64(&dj, "minor"), Some(1000));
        assert_eq!(extract_json_i64(&dj, "qtyMicro"), Some(1_000_000));
        assert_eq!(
            extract_json_string(&dj, "registerKey").as_deref(),
            Some("wasm.bonus_accrual")
        );

        let neg = "{\"totalMinor\":-500,\"currency\":\"RUB\"}";
        assert_eq!(extract_json_i64(neg, "totalMinor"), Some(-500));
        let quoted = "{\"totalMinor\":\"20000\"}";
        assert_eq!(extract_json_i64(quoted, "totalMinor"), Some(20_000));
        assert!(AIFINA_SDK_PLUGIN_WIT.contains("package aifina:sdk@1.0.0;"));
        let code_only: String = AIFINA_SDK_PLUGIN_WIT
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect();
        assert!(!code_only.contains("f32"));
        assert!(!code_only.contains("f64"));
        assert_eq!(CANONICAL_AIFINA_PLUGIN_WORLD, "aifina:sdk/plugin@1.0.0");
    }
}
