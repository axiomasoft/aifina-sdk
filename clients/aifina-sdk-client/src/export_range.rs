//! G23c — `POST /api/v1/reports/export/pdf` (`streaming_artifact`, `200` / `206` byte-range replay)
//! without applying a JSON decoder to binary streams.
//!
//! Wire shapes verified directly against:
//! - `aifina/crates/aifina-api/src/router/export.rs:298-372` (`response`, `replay_chunks`)
//! - `aifina/crates/aifina-api/src/routes/reports.rs:55-68` (`pdf`)
//! - `aifina/crates/aifina-api/src/wire/mod.rs:249-275` (`requested_byte_range`, `416 bytes */<len>`)

use erp_sdk_core::{ProblemDetails, canonicalize_jcs_bytes};
use serde_json::Value;

use crate::{
    ClientError, HttpRequest, HttpResponse, JSON_MEDIA_TYPE, SUPPORTED_API_VERSION,
    content_type_matches, decode_problem_response, headers_from, sha256_hex,
    validate_idempotency_key,
};

/// Route for `POST /api/v1/reports/export/pdf`.
pub const EXPORT_PDF_PATH: &str = "/api/v1/reports/export/pdf";

/// Allowed binary media types emitted by `reports/report_stream.rs` (`application/pdf` or `application/zip`).
const ALLOWED_EXPORT_MEDIA_TYPES: [&str; 3] = [
    "application/pdf",
    "application/zip",
    "application/octet-stream",
];

/// Parsed single `Content-Range: bytes <start>-<end>/<total>` header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ByteRange {
    /// Inclusive starting byte offset.
    pub start: u64,
    /// Inclusive ending byte offset.
    pub end: u64,
    /// Total artifact length in bytes.
    pub total: u64,
}

impl ByteRange {
    /// Expected number of bytes carried by this range slice.
    #[must_use]
    pub fn len(self) -> u64 {
        self.end - self.start + 1
    }

    /// Always `false` for a valid inclusive `start..=end` byte range.
    #[must_use]
    pub fn is_empty(self) -> bool {
        self.start > self.end
    }
}

/// Kind of accepted export response chunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportChunkKind {
    /// Full `200 OK` response covering `0..total_length`.
    Full,
    /// Partial `206 Partial Content` byte range.
    Partial(ByteRange),
}

/// Result of pushing a single HTTP response into [`RangeAssembler`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExportStep {
    /// Accepted binary chunk (never passed through a JSON decoder).
    Accepted {
        /// Whether this chunk was `200 Full` or `206 Partial`.
        kind: ExportChunkKind,
        /// Number of previously missing bytes newly filled.
        new_bytes: usize,
        /// Number of overlapping retry bytes verified identical and deduplicated.
        overlap_deduped: usize,
        /// Whether the server served this response from custody replay (`X-Idempotency-Replayed: true`).
        replayed: bool,
    },
    /// Host rejected the requested range with `416 Range Not Satisfiable`.
    RangeNotSatisfiable {
        /// Optional `bytes */<total>` length advertised by the host.
        total_length: Option<u64>,
        /// Decoded RFC 9457 Problem Details.
        problem: Box<ProblemDetails>,
    },
}

/// Completed, contiguous, SHA-256-verified export artifact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedExport {
    /// Verified artifact bytes (exact match to full `200` download).
    pub bytes: Vec<u8>,
    /// Binary media type (`application/pdf`, `application/zip`, or `application/octet-stream`).
    pub content_type: String,
    /// Pinned snapshot watermark (`X-Pinned-Watermark`).
    pub pinned_watermark: String,
    /// Lowercase hex SHA-256 verified against `X-Artifact-Sha256`.
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PinnedObject {
    content_type: String,
    total_length: u64,
    sha256: String,
    pinned_watermark: String,
}

/// Builds a `POST /api/v1/reports/export/pdf` request with optional `Range: bytes=<start>-<end>`.
pub fn build_export_pdf_request(
    idempotency_key: &str,
    query: &Value,
    range: Option<(u64, u64)>,
) -> Result<HttpRequest, ClientError> {
    let key = validate_idempotency_key(idempotency_key)?;
    if !query.is_object() {
        return Err(ClientError::InvalidRequest(
            "export pdf body must be a JSON object".to_owned(),
        ));
    }
    let body = canonicalize_jcs_bytes(query)
        .map_err(|e| ClientError::UnexpectedPayload(format!("JCS canonicalization failed: {e}")))?;
    let mut headers = headers_from(&[
        (
            "accept",
            "application/pdf, application/zip, application/octet-stream",
        ),
        ("content-type", "application/json; charset=utf-8"),
        ("idempotency-key", key),
        ("aifina-version", SUPPORTED_API_VERSION),
    ]);
    if let Some((start, end)) = range {
        if start > end {
            return Err(ClientError::InvalidRange(format!(
                "range start {start} exceeds end {end}"
            )));
        }
        headers.insert("range".to_owned(), format!("bytes={start}-{end}"));
    }
    Ok(HttpRequest {
        method: "POST",
        target: EXPORT_PDF_PATH.to_owned(),
        headers,
        body,
    })
}

/// Parses a single `Content-Range: bytes <start>-<end>/<total>` header strictly.
pub fn parse_content_range(raw: &str) -> Result<ByteRange, ClientError> {
    let rest = raw
        .trim()
        .strip_prefix("bytes ")
        .ok_or_else(|| ClientError::InvalidRange(format!("missing 'bytes ' prefix: {raw}")))?;
    let (span, total_str) = rest
        .split_once('/')
        .ok_or_else(|| ClientError::InvalidRange(format!("missing '/' total: {raw}")))?;
    let (start_str, end_str) = span
        .split_once('-')
        .ok_or_else(|| ClientError::InvalidRange(format!("missing '-' bounds: {raw}")))?;
    let start = start_str
        .parse::<u64>()
        .map_err(|_| ClientError::InvalidRange(format!("invalid range start: {raw}")))?;
    let end = end_str
        .parse::<u64>()
        .map_err(|_| ClientError::InvalidRange(format!("invalid range end: {raw}")))?;
    let total = total_str
        .parse::<u64>()
        .map_err(|_| ClientError::InvalidRange(format!("invalid range total: {raw}")))?;
    if total == 0 || start > end || end >= total {
        return Err(ClientError::InvalidRange(format!(
            "unsatisfiable Content-Range bounds {start}-{end}/{total}"
        )));
    }
    Ok(ByteRange { start, end, total })
}

fn parse_unsatisfiable_total(raw: Option<&str>) -> Option<u64> {
    let val = raw?.trim().strip_prefix("bytes */")?;
    val.parse::<u64>().ok()
}

fn is_valid_sha256_hex(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn validate_export_media_type(header: Option<&str>) -> Result<String, ClientError> {
    let raw = header.ok_or_else(|| {
        ClientError::UnexpectedContentType("missing Content-Type on binary export".to_owned())
    })?;
    let media = raw
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    if media == JSON_MEDIA_TYPE {
        return Err(ClientError::UnexpectedContentType(
            "JSON content-type is forbidden on binary export 200/206 stream".to_owned(),
        ));
    }
    if !ALLOWED_EXPORT_MEDIA_TYPES.contains(&media.as_str()) {
        return Err(ClientError::UnexpectedContentType(format!(
            "unsupported binary export Content-Type: {media}"
        )));
    }
    Ok(media)
}

/// Stateful byte-range assembler that deduplicates overlapping retries, verifies object identity
/// (`X-Artifact-Sha256`, `X-Pinned-Watermark`, `total_length`, `Content-Type`), discards mixed
/// buffers immediately on object change, and never invokes a JSON decoder on binary streams.
#[derive(Debug, Default)]
pub struct RangeAssembler {
    pinned: Option<PinnedObject>,
    bytes: Vec<u8>,
    present: Vec<bool>,
}

impl RangeAssembler {
    /// Creates an empty assembler.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Discards any partially assembled buffer (used after object change or abort).
    pub fn reset(&mut self) {
        self.pinned = None;
        self.bytes.clear();
        self.present.clear();
    }

    /// Number of unique bytes currently assembled.
    #[must_use]
    pub fn assembled_len(&self) -> usize {
        self.present.iter().filter(|&&b| b).count()
    }

    /// Incorporates one `200`, `206`, or `416` HTTP response from the export endpoint.
    ///
    /// On any object identity mismatch (`X-Artifact-Sha256`, `X-Pinned-Watermark`, total length,
    /// `Content-Type`, or conflicting overlapping byte), clears the partial buffer and returns
    /// [`ClientError::ObjectChanged`] so the caller re-requests the full `200` report.
    pub fn push(&mut self, resp: &HttpResponse) -> Result<ExportStep, ClientError> {
        if resp.status == 416 {
            let problem = decode_problem_response(resp)?;
            return Ok(ExportStep::RangeNotSatisfiable {
                total_length: parse_unsatisfiable_total(resp.header("content-range")),
                problem: Box::new(problem),
            });
        }
        if !matches!(resp.status, 200 | 206) {
            if content_type_matches(resp.header("content-type"), "application/problem+json") {
                let problem = decode_problem_response(resp)?;
                return Err(ClientError::UnexpectedStatus {
                    status: resp.status,
                    reason: format!("export failed with {}: {}", problem.code, problem.detail),
                });
            }
            return Err(ClientError::UnexpectedStatus {
                status: resp.status,
                reason: "export allows only 200, 206, or 416 problem+json".to_owned(),
            });
        }

        let content_type = validate_export_media_type(resp.header("content-type"))?;
        let sha256 = resp
            .header("x-artifact-sha256")
            .ok_or_else(|| {
                ClientError::UnexpectedPayload(
                    "missing X-Artifact-Sha256 on export response".to_owned(),
                )
            })?
            .to_ascii_lowercase();
        if !is_valid_sha256_hex(&sha256) {
            return Err(ClientError::UnexpectedPayload(format!(
                "invalid X-Artifact-Sha256 header: {sha256}"
            )));
        }
        let watermark = resp
            .header("x-pinned-watermark")
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                ClientError::UnexpectedPayload(
                    "missing X-Pinned-Watermark on export response".to_owned(),
                )
            })?
            .to_owned();
        let replayed = resp.header("x-idempotency-replayed") == Some("true");

        let (kind, offset, total_length) = if resp.status == 206 {
            let cr = resp.header("content-range").ok_or_else(|| {
                ClientError::InvalidRange("missing Content-Range on 206 response".to_owned())
            })?;
            let range = parse_content_range(cr)?;
            let expected_len = usize::try_from(range.len()).map_err(|_| {
                ClientError::InvalidRange("range length overflows usize".to_owned())
            })?;
            if resp.body.len() != expected_len {
                return Err(ClientError::InvalidRange(format!(
                    "206 body length {} != Content-Range length {}",
                    resp.body.len(),
                    expected_len
                )));
            }
            (ExportChunkKind::Partial(range), range.start, range.total)
        } else {
            if let Some(cl_raw) = resp.header("content-length") {
                let cl = cl_raw.parse::<usize>().map_err(|_| {
                    ClientError::InvalidRange(format!("invalid Content-Length: {cl_raw}"))
                })?;
                if cl != resp.body.len() {
                    return Err(ClientError::InvalidRange(format!(
                        "200 body length {} != Content-Length {}",
                        resp.body.len(),
                        cl
                    )));
                }
            }
            (ExportChunkKind::Full, 0, resp.body.len() as u64)
        };

        let incoming = PinnedObject {
            content_type,
            total_length,
            sha256,
            pinned_watermark: watermark,
        };

        if let Some(pinned) = &self.pinned {
            if pinned.sha256 != incoming.sha256 {
                let expected = pinned.sha256.clone();
                self.reset();
                return Err(ClientError::ObjectChanged {
                    axis: "sha256",
                    expected,
                    actual: incoming.sha256,
                });
            }
            if pinned.pinned_watermark != incoming.pinned_watermark {
                let expected = pinned.pinned_watermark.clone();
                self.reset();
                return Err(ClientError::ObjectChanged {
                    axis: "watermark",
                    expected,
                    actual: incoming.pinned_watermark,
                });
            }
            if pinned.total_length != incoming.total_length {
                let expected = pinned.total_length.to_string();
                self.reset();
                return Err(ClientError::ObjectChanged {
                    axis: "length",
                    expected,
                    actual: incoming.total_length.to_string(),
                });
            }
            if pinned.content_type != incoming.content_type {
                let expected = pinned.content_type.clone();
                self.reset();
                return Err(ClientError::ObjectChanged {
                    axis: "contentType",
                    expected,
                    actual: incoming.content_type,
                });
            }
        } else {
            let total_usize = usize::try_from(incoming.total_length).map_err(|_| {
                ClientError::InvalidRange("export total length overflows usize".to_owned())
            })?;
            self.bytes = vec![0u8; total_usize];
            self.present = vec![false; total_usize];
            self.pinned = Some(incoming);
        }

        let start_idx = usize::try_from(offset)
            .map_err(|_| ClientError::InvalidRange("offset overflows usize".to_owned()))?;
        let mut new_bytes = 0usize;
        let mut overlap_deduped = 0usize;
        for (i, &byte) in resp.body.iter().enumerate() {
            let idx = start_idx + i;
            if self.present[idx] {
                if self.bytes[idx] != byte {
                    let expected = format!("0x{:02x}@{idx}", self.bytes[idx]);
                    let actual = format!("0x{byte:02x}@{idx}");
                    self.reset();
                    return Err(ClientError::ObjectChanged {
                        axis: "overlapBytes",
                        expected,
                        actual,
                    });
                }
                overlap_deduped += 1;
            } else {
                self.bytes[idx] = byte;
                self.present[idx] = true;
                new_bytes += 1;
            }
        }

        Ok(ExportStep::Accepted {
            kind,
            new_bytes,
            overlap_deduped,
            replayed,
        })
    }

    /// Finalizes assembly after verifying zero gaps and exact SHA-256 match against
    /// `X-Artifact-Sha256`. Also supports proven empty `200` binary artifacts (`bytes.is_empty()`).
    pub fn finalize(self) -> Result<VerifiedExport, ClientError> {
        let pinned = self
            .pinned
            .ok_or_else(|| ClientError::ExportIntegrity("no export chunk received".to_owned()))?;
        if let Some(missing_idx) = self.present.iter().position(|&b| !b) {
            return Err(ClientError::ExportIntegrity(format!(
                "missing byte at offset {missing_idx} of {}",
                pinned.total_length
            )));
        }
        let actual_sha = sha256_hex(&self.bytes);
        if actual_sha != pinned.sha256 {
            return Err(ClientError::ExportIntegrity(format!(
                "SHA-256 mismatch: expected {}, actual {actual_sha}",
                pinned.sha256
            )));
        }
        Ok(VerifiedExport {
            bytes: self.bytes,
            content_type: pinned.content_type,
            pinned_watermark: pinned.pinned_watermark,
            sha256: actual_sha,
        })
    }
}
