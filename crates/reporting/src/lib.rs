//! Pure analytical reporting schemas, HMAC-SHA256 JCS `DrilldownUri` codec, `WhatIfOverlay`
//! contracts, and declarative `PrintTemplateContract` descriptors. Strictly zero DB/HTTP/Tokio.

#![forbid(unsafe_code)]
#![deny(clippy::float_arithmetic)]

use std::collections::{BTreeMap, BTreeSet};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as BASE64};
use erp_sdk_core::{
    ActorId, CurrencyCode, DateRange, Money, OrgId, PrefixedUlid, ProblemDetails,
    canonicalize_jcs_bytes,
};
use erp_sdk_metadata::{PrintOutputFormat, QueryDslSpec};
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;

const DRILLDOWN_PREFIX: &str = "aifina://drilldown/v1?payload=";

/// Declarative analytical report definition supporting datasets, groupings, computed fields,
/// conditional formatting, cross-tab pivots, and typed [`QueryDslSpec`] queries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportSchema {
    /// Unique dotted report key.
    pub report_key: String,
    /// Human-readable title.
    pub title: String,
    /// Backing typed Query DSL specification.
    pub query: QueryDslSpec,
    /// Row grouping keys.
    #[serde(default)]
    pub row_groups: Vec<String>,
    /// Optional cross-tab column grouping keys.
    #[serde(default)]
    pub column_groups: Vec<String>,
    /// Named computed field expressions (zero-float).
    #[serde(default)]
    pub computed_fields: BTreeMap<String, String>,
    /// Declarative conditional formatting rules.
    #[serde(default)]
    pub formatting_rules: Vec<ConditionalFormatRule>,
}

/// Conditional highlight rule applied to report output cells.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConditionalFormatRule {
    /// Target column key.
    pub column_key: String,
    /// Zero-float predicate expression.
    pub predicate: String,
    /// Semantic style token (`"positive"`, `"warning"`, `"negative"`, `"muted"`).
    pub style_token: String,
}

/// Declarative printable artifact specification (Typst PDF/A, XLSX, barcode/QR overlays).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrintTemplateContract {
    /// Template key (e.g. `"mini_erp.invoice_pdf"`).
    pub template_key: String,
    /// Target entity key.
    pub entity_key: String,
    /// Human title.
    pub title: String,
    /// Supported output formats.
    pub formats: Vec<PrintOutputFormat>,
    /// Whether embedded QR/barcode verification blocks are enabled.
    #[serde(default)]
    pub include_verification_code: bool,
}

/// Authorized scope embedded inside a signed `DrilldownUri`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DrilldownScope {
    /// Owning organization ID.
    pub org_id: OrgId,
    /// Actor whose visible detail produced the cell.
    pub actor_id: ActorId,
    /// Logical book/register scope identifier.
    pub book: String,
    /// Target account code.
    pub account_code: String,
    /// Functional currency.
    pub currency: CurrencyCode,
    /// Inclusive period covered by the cell.
    pub period: DateRange,
}

/// Payload signed inside a `DrilldownUri`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DrilldownPayload {
    /// Authorized scope.
    pub scope: DrilldownScope,
    /// Pinned monotonic commit watermark serialized as decimal string for RFC 8785 precision.
    pub pinned_watermark: String,
    /// Contributing journal/document line IDs.
    pub line_ids: BTreeSet<PrefixedUlid>,
}

/// Signed URL-safe HMAC-SHA256 drilldown URI codec.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DrilldownUri;

impl DrilldownUri {
    /// Encodes and signs a [`DrilldownPayload`] into an `aifina://drilldown/v1?...` URI.
    pub fn encode_and_sign(
        payload: &DrilldownPayload,
        signing_key: &[u8; 32],
    ) -> Result<String, ProblemDetails> {
        let jcs = canonicalize_jcs_bytes(payload).map_err(|e| invalid(e.to_string()))?;
        let mut mac =
            Hmac::<Sha256>::new_from_slice(signing_key).map_err(|e| invalid(e.to_string()))?;
        mac.update(&jcs);
        let sig = BASE64.encode(mac.finalize().into_bytes());
        let mut uri = String::with_capacity(DRILLDOWN_PREFIX.len() + jcs.len() * 2 + sig.len() + 8);
        uri.push_str(DRILLDOWN_PREFIX);
        BASE64.encode_string(&jcs, &mut uri);
        uri.push_str("&sig=");
        uri.push_str(&sig);
        Ok(uri)
    }

    /// Verifies the HMAC-SHA256 signature and decodes a [`DrilldownPayload`].
    pub fn verify_and_decode(
        uri: &str,
        signing_key: &[u8; 32],
    ) -> Result<DrilldownPayload, ProblemDetails> {
        let rest = uri
            .strip_prefix(DRILLDOWN_PREFIX)
            .ok_or_else(|| invalid("invalid drilldown URI prefix"))?;
        let (payload_b64, sig_b64) = rest
            .split_once("&sig=")
            .ok_or_else(|| invalid("missing drilldown signature"))?;
        let payload_bytes = BASE64
            .decode(payload_b64)
            .map_err(|e| invalid(format!("invalid payload encoding: {e}")))?;
        let sig_bytes = BASE64
            .decode(sig_b64)
            .map_err(|e| invalid(format!("invalid signature encoding: {e}")))?;
        let mut mac =
            Hmac::<Sha256>::new_from_slice(signing_key).map_err(|e| invalid(e.to_string()))?;
        mac.update(&payload_bytes);
        mac.verify_slice(&sig_bytes).map_err(|_| {
            ProblemDetails::from_code(
                "aifina.reporting.invalid_drilldown_signature",
                "drilldown URI signature verification failed",
            )
            .with_status(403)
        })?;
        serde_json::from_slice(&payload_bytes)
            .map_err(|e| invalid(format!("invalid drilldown JSON: {e}")))
    }
}

/// Ephemeral what-if overlay delta applied over ledger balances without mutating DB state.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WhatIfOverlay {
    /// Scenario identifier.
    pub scenario_id: String,
    /// Signed balance adjustments keyed by account code.
    pub account_adjustments: BTreeMap<String, Money>,
}

impl WhatIfOverlay {
    /// Applies scenario adjustments onto a base account-balance map (pure, non-mutating).
    pub fn apply_onto(
        &self,
        base: &BTreeMap<String, Money>,
    ) -> Result<BTreeMap<String, Money>, ProblemDetails> {
        let mut out = base.clone();
        for (acc, delta) in &self.account_adjustments {
            let next = match out.get(acc) {
                Some(cur) => cur
                    .checked_add(*delta)
                    .map_err(|e| invalid(e.to_string()))?,
                None => *delta,
            };
            out.insert(acc.clone(), next);
        }
        Ok(out)
    }
}

fn invalid(msg: impl Into<String>) -> ProblemDetails {
    ProblemDetails::from_code("aifina.reporting.invalid", msg.into()).with_status(400)
}

#[cfg(test)]
mod tests {
    use super::*;
    use erp_sdk_core::BusinessDate;

    #[test]
    fn drilldown_uri_roundtrip_tamper_reject_and_whatif_overlay()
    -> Result<(), Box<dyn std::error::Error>> {
        let key = [7u8; 32];
        let payload = DrilldownPayload {
            scope: DrilldownScope {
                org_id: OrgId::from_parts(1_700_000_000_000, 0, 1),
                actor_id: ActorId::from_parts(1_700_000_000_000, 0, 2),
                book: "statutory".to_owned(),
                account_code: "41.01".to_owned(),
                currency: CurrencyCode::USD,
                period: DateRange::new(
                    BusinessDate::new(2026, 1, 1)?,
                    BusinessDate::new(2026, 1, 31)?,
                )?,
            },
            pinned_watermark: "42".to_owned(),
            line_ids: BTreeSet::new(),
        };
        let uri = DrilldownUri::encode_and_sign(&payload, &key)?;
        let decoded = DrilldownUri::verify_and_decode(&uri, &key)?;
        assert_eq!(decoded, payload);
        assert!(DrilldownUri::verify_and_decode(&uri, &[8u8; 32]).is_err());

        let mut base = BTreeMap::new();
        base.insert("41.01".to_owned(), Money::new(50_000, CurrencyCode::USD)?);
        let mut overlay = WhatIfOverlay {
            scenario_id: "upside".to_owned(),
            account_adjustments: BTreeMap::new(),
        };
        overlay
            .account_adjustments
            .insert("41.01".to_owned(), Money::new(10_000, CurrencyCode::USD)?);
        let simulated = overlay.apply_onto(&base)?;
        assert_eq!(simulated["41.01"].minor, 60_000);
        assert_eq!(base["41.01"].minor, 50_000);
        Ok(())
    }
}
