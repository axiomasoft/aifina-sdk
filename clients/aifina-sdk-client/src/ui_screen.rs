//! G23a — `GET /api/v1/ui/screens/{screen_key}?after={cursor}` request builder, strict page/refusal
//! decoder, and deduplicating cursor accumulator.
//!
//! Wire shape verified directly against:
//! - `aifina/crates/aifina-api/src/routes/ui_schema.rs` (`ui_screen_get`, `Page { after }`)
//! - `aifina/crates/aifina-studio/src/adapters/persona.rs` (`studio.chief_workbench` response)
//! - `aifina/crates/aifina-docs/src/workbench.rs` (`docs.workbench.drafts` page, `=` inclusive cursor)
//! - `aifina/crates/aifina-api/src/wire/mod.rs` (`jcs_problem_response`, `application/problem+json`)

use std::collections::BTreeSet;

use erp_sdk_core::{
    BusinessDate, CommandReceiptId, DocumentId, OrgId, ProblemDetails, WireMoney, scan_json_strict,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    ClientError, HttpRequest, HttpResponse, JSON_MEDIA_TYPE, SUPPORTED_API_VERSION,
    content_type_matches, decode_problem_response, headers_from, percent_encode,
};

/// Route prefix for `ui_screen_get`.
pub const UI_SCREEN_PATH_PREFIX: &str = "/api/v1/ui/screens/";

/// Draft line item inside a workbench draft (`workbench.rs`: `{"id": l.id, "amount": l.totals.gross}`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UiScreenDraftLine {
    /// Line identifier (`DocumentId` or prefixed line ULID represented as string).
    pub id: String,
    /// Exact currency-tagged amount (`minor` strictly canonical decimal string, zero floats).
    pub amount: WireMoney,
}

/// Draft row emitted by `docs.workbench.drafts` (`workbench.rs:94-100`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UiScreenDraftItem {
    /// Primary document identifier (`doc_...`).
    pub id: DocumentId,
    /// Owning organization identifier (`org_...`).
    pub org_id: OrgId,
    /// Economic calendar date (`YYYY-MM-DD`, no timezone shift).
    pub date: BusinessDate,
    /// Seller title document number (may be empty string).
    pub number: String,
    /// Optional OCR bounding boxes.
    #[serde(default)]
    pub ocr_boxes: Vec<Value>,
    /// Ordered document lines with exact `WireMoney` amounts.
    pub lines: Vec<UiScreenDraftLine>,
    /// Optional resources map.
    #[serde(default)]
    pub resources: Value,
    /// Optimistic draft revision counter.
    pub revision: i64,
    /// Suggested command receipt ULID (`cmd_...`).
    pub cmd_id: CommandReceiptId,
    /// Suggested idempotency key (`post-cmd_...`).
    pub idempotency_key: String,
    /// Optional RSBU posting preview forwarded by `persona.rs`.
    #[serde(
        rename = "rsbu_preview",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub rsbu_preview: Option<Value>,
    /// Optional management posting preview forwarded by `persona.rs`.
    #[serde(
        rename = "mgmt_preview",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub mgmt_preview: Option<Value>,
}

/// Compiled screen page payload emitted by `persona.rs:220-255` for `studio.chief_workbench`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UiScreenPage {
    /// Compiled AXF screen document.
    pub screen: Value,
    /// Visible draft rows for the requested page (max 3 per `workbench.rs`).
    pub drafts: Vec<UiScreenDraftItem>,
    /// Optional posting dimension choices.
    #[serde(default)]
    pub dimensions: Vec<Value>,
    /// Active organization identifier (`org_...`).
    pub org_id: OrgId,
    /// Authorization policy version (`p<N>`).
    pub permissions_version: String,
    /// Whether the caller may create a draft.
    pub can_create_draft: bool,
    /// Screen navigation descriptor.
    #[serde(default)]
    pub navigation: Option<Value>,
    /// Optional section endpoint references.
    #[serde(default)]
    pub section_endpoints: Option<Value>,
    /// Keyset continuation cursor (`d.id` of the last row when `has_more` is true).
    #[serde(default)]
    pub next_cursor: Option<String>,
    /// Total draft count (only present when unfiltered per `workbench.rs:107-130`).
    #[serde(default)]
    pub queue_count: Option<u64>,
    /// `true` only when the full queue fits in this page without continuation.
    #[serde(default)]
    pub queue_complete: Option<bool>,
    /// `true` only when an unfiltered query explicitly confirmed zero drafts.
    #[serde(default)]
    pub queue_empty_confirmed: Option<bool>,
}

/// Strictly separated outcome of decoding a single `ui_screen_get` HTTP response.
///
/// Errors (`401`/`403`/`404`/`409`/`422`/`426`/`503`) NEVER collapse into an empty page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiScreenOutcome {
    /// Valid HTTP `200` screen page (may have 0 drafts when `next_cursor` is `None`).
    Page(UiScreenPage),
    /// Explicit HTTP refusal / error (`application/problem+json`), carrying zero draft rows.
    Refused {
        /// HTTP status code returned by the host.
        status: u16,
        /// Decoded RFC 9457 Problem Details.
        problem: ProblemDetails,
    },
}

/// Final result of traversing one or more `ui_screen_get` pages via `after` cursor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiScreenCollection {
    /// All pages traversed cleanly until `next_cursor == None` with deduplicated rows.
    Complete {
        /// Deduplicated draft rows in server order (`d.id` ascending).
        rows: Vec<UiScreenDraftItem>,
        /// Number of HTTP page responses consumed.
        pages_fetched: usize,
        /// Number of duplicate rows skipped due to repeated/overlapping `after` cursor.
        duplicates_skipped: usize,
        /// Total count reported on the first page (if unfiltered).
        queue_count: Option<u64>,
        /// Confirmed empty queue flag from the first page (if unfiltered).
        queue_empty_confirmed: bool,
    },
    /// Traversal halted due to an HTTP refusal (e.g. `403`, `503`); zero draft rows returned.
    Refused {
        /// HTTP status code of the refusing response.
        status: u16,
        /// Decoded RFC 9457 Problem Details.
        problem: Box<ProblemDetails>,
        /// Zero-based page index where refusal occurred.
        page_index: usize,
    },
}

/// Builds a `GET /api/v1/ui/screens/{screen_key}[?after=...]` request.
pub fn build_ui_screen_request(
    screen_key: &str,
    after: Option<&str>,
) -> Result<HttpRequest, ClientError> {
    if screen_key.is_empty()
        || screen_key.contains('/')
        || screen_key.contains('?')
        || screen_key.contains('#')
    {
        return Err(ClientError::InvalidRequest(format!(
            "invalid screen_key: {screen_key}"
        )));
    }
    let mut target = format!("{UI_SCREEN_PATH_PREFIX}{}", percent_encode(screen_key));
    if let Some(cursor) = after.filter(|s| !s.is_empty()) {
        if cursor.len() > 160 {
            return Err(ClientError::InvalidRequest(
                "after cursor exceeds workbench limit (160 bytes)".to_owned(),
            ));
        }
        target.push_str("?after=");
        target.push_str(&percent_encode(cursor));
    }
    Ok(HttpRequest {
        method: "GET",
        target,
        headers: headers_from(&[
            ("accept", JSON_MEDIA_TYPE),
            ("aifina-version", SUPPORTED_API_VERSION),
        ]),
        body: Vec::new(),
    })
}

/// Decodes a single `ui_screen_get` response strictly.
///
/// Rejects empty `200` bodies, non-JSON `200` responses, unsafe integer literals (such as unquoted
/// `9007199254740993`), unknown top-level/line fields, and non-problem error payloads.
pub fn decode_ui_screen_response(resp: &HttpResponse) -> Result<UiScreenOutcome, ClientError> {
    match resp.status {
        200 => {
            if !content_type_matches(resp.header("content-type"), JSON_MEDIA_TYPE) {
                return Err(ClientError::UnexpectedContentType(format!(
                    "ui_screen_get 200 requires {JSON_MEDIA_TYPE}, got {:?}",
                    resp.header("content-type")
                )));
            }
            if resp.body.is_empty() {
                return Err(ClientError::UnexpectedPayload(
                    "ui_screen_get returned empty 200 body; refusing to guess empty page"
                        .to_owned(),
                ));
            }
            scan_json_strict(&resp.body).map_err(|e| ClientError::UnsafeJson(e.to_string()))?;
            let page = serde_json::from_slice::<UiScreenPage>(&resp.body).map_err(|e| {
                ClientError::UnexpectedPayload(format!("invalid UiScreenPage: {e}"))
            })?;
            Ok(UiScreenOutcome::Page(page))
        }
        400..=599 => {
            let problem = decode_problem_response(resp)?;
            Ok(UiScreenOutcome::Refused {
                status: resp.status,
                problem,
            })
        }
        other => Err(ClientError::UnexpectedStatus {
            status: other,
            reason: "ui_screen_get allows only 200 or 4xx/5xx problem+json".to_owned(),
        }),
    }
}

/// Traverses paginated `ui_screen_get` responses using the `after` cursor until `next_cursor` is
/// `None`.
///
/// Guarantees:
/// - Repeating or overlapping `after` (e.g. `={last_id}` inclusive query in `workbench.rs:42`)
///   does not duplicate or skip any row.
/// - Any refusal (`403`/`503`/etc.) aborts traversal immediately and returns
///   [`UiScreenCollection::Refused`] with zero leaked rows.
/// - A non-advancing / previously seen `next_cursor` returns [`ClientError::CursorStall`].
pub fn collect_screen_pages(
    initial_after: Option<&str>,
    mut fetch: impl FnMut(Option<&str>) -> Result<HttpResponse, ClientError>,
) -> Result<UiScreenCollection, ClientError> {
    let mut rows = Vec::new();
    let mut seen_ids = BTreeSet::new();
    let mut seen_cursors = BTreeSet::new();
    let mut next_after = initial_after.map(ToOwned::to_owned);
    let mut pages_fetched = 0usize;
    let mut duplicates_skipped = 0usize;
    let mut queue_count = None;
    let mut queue_empty_confirmed = false;

    loop {
        if let Some(ref cursor) = next_after
            && !seen_cursors.insert(cursor.clone())
        {
            return Err(ClientError::CursorStall(cursor.clone()));
        }

        let resp = fetch(next_after.as_deref())?;
        let outcome = decode_ui_screen_response(&resp)?;
        match outcome {
            UiScreenOutcome::Refused { status, problem } => {
                return Ok(UiScreenCollection::Refused {
                    status,
                    problem: Box::new(problem),
                    page_index: pages_fetched,
                });
            }
            UiScreenOutcome::Page(page) => {
                if pages_fetched == 0 {
                    queue_count = page.queue_count;
                    queue_empty_confirmed = page.queue_empty_confirmed.unwrap_or(false);
                }
                pages_fetched += 1;
                for item in page.drafts {
                    if seen_ids.insert(item.id.as_str().to_owned()) {
                        rows.push(item);
                    } else {
                        duplicates_skipped += 1;
                    }
                }
                match page.next_cursor {
                    Some(cursor) if !cursor.is_empty() => next_after = Some(cursor),
                    _ => {
                        return Ok(UiScreenCollection::Complete {
                            rows,
                            pages_fetched,
                            duplicates_skipped,
                            queue_count,
                            queue_empty_confirmed,
                        });
                    }
                }
            }
        }
    }
}
