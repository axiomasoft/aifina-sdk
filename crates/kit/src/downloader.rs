//! Resumable kit downloader with trusted pre-pinned manifest expectations, Range/version guards,
//! mixed-version rejection, and lost-response-after-switch recovery (G39d, Z332).

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::time::Duration;

use erp_sdk_core::canonicalize_jcs_string;
use serde::{Deserialize, Serialize};

use crate::installer::{
    ActiveKitPointer, InstallOutcome, InstallerPolicy, read_active_pointer, stage_and_install,
};
use crate::manifest::{ExternalSignatureEnvelope, KitError, sha256_hex};

const DOWNLOAD_STATE_FILE: &str = "download.meta.json";
const PARTIAL_ARCHIVE_FILE: &str = "candidate.tar.part";
const COMPLETE_ARCHIVE_FILE: &str = "candidate.tar";
const RECOVERY_HINT: &str = "Restart download from the original trusted kit URL and manifest.";

/// Trusted expectations persisted to disk BEFORE the first byte of the archive is fetched.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DownloadState {
    /// Original authorized channel URL.
    pub url: String,
    /// Expected immutable kit version.
    pub expected_version: String,
    /// Expected exact archive byte length.
    pub expected_size: u64,
    /// Expected SHA-256 hex digest of the complete archive.
    pub expected_payload_sha256: String,
    /// Expected SHA-256 hex digest of the trusted manifest JSON.
    pub expected_manifest_sha256: String,
    /// Optional ETag pinned from the first accepted response.
    pub expected_etag: Option<String>,
    /// Verified bytes currently saved in `candidate.tar.part`.
    pub bytes_received: u64,
    /// SHA-256 hex digest of the saved prefix in `candidate.tar.part`.
    pub part_sha256: String,
}

/// Request parameters for [`download_and_install`].
#[derive(Debug, Clone)]
pub struct ResumableDownloadRequest<'a> {
    /// Authorized plain HTTP URL (`http://host:port/path`).
    pub url: &'a str,
    /// Local installer/download state directory.
    pub state_dir: &'a Path,
    /// Expected immutable kit version from trusted manifest.
    pub expected_version: &'a str,
    /// Expected exact archive byte length from trusted manifest.
    pub expected_size: u64,
    /// Expected SHA-256 of the complete archive from trusted manifest.
    pub expected_payload_sha256: &'a str,
    /// Trusted canonical `manifest.json` bytes.
    pub manifest_bytes: &'a [u8],
    /// Detached external signature envelope.
    pub envelope: &'a ExternalSignatureEnvelope,
    /// Installer trust & profile policy.
    pub policy: &'a InstallerPolicy,
}

/// Outcome returned by [`download_and_install`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadOutcome {
    /// Archive downloaded completely (possibly across resumed ranges), verified, and installed.
    Installed {
        /// Newly committed active pointer.
        pointer: ActiveKitPointer,
        /// Whether this attempt resumed from a verified partial prefix.
        resumed_from_offset: u64,
        /// Whether the partial buffer had to be discarded and restarted from byte 0.
        restarted_from_zero: bool,
    },
    /// Active pointer already matched the exact trusted version and digests (e.g. after lost response).
    RecoveredAlreadyActive(ActiveKitPointer),
    /// Download interrupted mid-stream; verified prefix saved for safe continuation.
    Interrupted {
        /// Verified bytes retained on disk for next Range continuation.
        bytes_received: u64,
        /// Total expected archive byte length.
        expected_size: u64,
    },
}

struct ParsedHttpUrl {
    host_header: String,
    connect_addr: String,
    path: String,
}

fn parse_http_url(url: &str) -> Result<ParsedHttpUrl, KitError> {
    let rest = url.strip_prefix("http://").ok_or_else(|| {
        KitError::new(
            "aifina.kit.unsupported_url_scheme",
            "downloader",
            url,
            "aifina-sdk",
            "only http:// URLs are supported by the built-in std::net Range downloader",
            RECOVERY_HINT,
        )
    })?;
    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    if authority.is_empty() || authority.contains('@') {
        return Err(KitError::new(
            "aifina.kit.invalid_url",
            "downloader",
            url,
            "aifina-sdk",
            "URL authority is empty or contains credentials",
            RECOVERY_HINT,
        ));
    }
    let connect_addr = if authority.contains(':') {
        authority.to_owned()
    } else {
        format!("{authority}:80")
    };
    Ok(ParsedHttpUrl {
        host_header: authority.to_owned(),
        connect_addr,
        path: path.to_owned(),
    })
}

fn save_state(path: &Path, state: &DownloadState) -> Result<(), KitError> {
    let json = canonicalize_jcs_string(state).map_err(|e| {
        KitError::new(
            "aifina.kit.jcs_error",
            "download_state",
            DOWNLOAD_STATE_FILE,
            "aifina-sdk",
            e.to_string(),
            RECOVERY_HINT,
        )
    })?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, json.as_bytes()).map_err(|e| {
        KitError::new(
            "aifina.kit.state_write_failed",
            "download_state",
            DOWNLOAD_STATE_FILE,
            "aifina-sdk",
            e.to_string(),
            RECOVERY_HINT,
        )
    })?;
    fs::rename(&tmp, path).map_err(|e| {
        KitError::new(
            "aifina.kit.state_rename_failed",
            "download_state",
            DOWNLOAD_STATE_FILE,
            "aifina-sdk",
            e.to_string(),
            RECOVERY_HINT,
        )
    })?;
    Ok(())
}

fn discard_partial(part_path: &Path, state_path: &Path, state: &mut DownloadState) {
    let _ = fs::remove_file(part_path);
    state.bytes_received = 0;
    state.part_sha256 = sha256_hex(&[]);
    state.expected_etag = None;
    let _ = save_state(state_path, state);
}

fn parse_content_range(header: &str) -> Option<(u64, u64, u64)> {
    let spec = header.trim().strip_prefix("bytes ")?;
    let (range_part, total_part) = spec.split_once('/')?;
    let (start_s, end_s) = range_part.split_once('-')?;
    let start = start_s.parse::<u64>().ok()?;
    let end = end_s.parse::<u64>().ok()?;
    let total = total_part.parse::<u64>().ok()?;
    if end < start || end >= total {
        return None;
    }
    Some((start, end, total))
}

struct HttpReply {
    status: u16,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
    truncated: bool,
}

fn fetch_range(parsed: &ParsedHttpUrl, offset: u64) -> Result<HttpReply, KitError> {
    let mut stream = TcpStream::connect(&parsed.connect_addr).map_err(|e| {
        KitError::new(
            "aifina.kit.download_connect_failed",
            "downloader",
            &parsed.connect_addr,
            "aifina-sdk",
            e.to_string(),
            RECOVERY_HINT,
        )
    })?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

    let mut req = format!(
        "GET {} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n",
        parsed.path, parsed.host_header
    );
    if offset > 0 {
        req.push_str(&format!("Range: bytes={offset}-\r\n"));
    }
    req.push_str("\r\n");

    stream.write_all(req.as_bytes()).map_err(|e| {
        KitError::new(
            "aifina.kit.download_write_failed",
            "downloader",
            &parsed.path,
            "aifina-sdk",
            e.to_string(),
            RECOVERY_HINT,
        )
    })?;

    let mut raw = Vec::new();
    let mut buf = [0u8; 8192];
    let mut read_err = false;
    loop {
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => raw.extend_from_slice(&buf[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => {
                read_err = true;
                break;
            }
        }
    }

    let Some(header_end) = raw.windows(4).position(|w| w == b"\r\n\r\n") else {
        return Err(KitError::new(
            "aifina.kit.download_incomplete_headers",
            "downloader",
            &parsed.path,
            "aifina-sdk",
            "connection closed before complete HTTP response headers",
            RECOVERY_HINT,
        ));
    };
    let head = String::from_utf8_lossy(&raw[..header_end]);
    let mut lines = head.split("\r\n");
    let status_line = lines.next().unwrap_or("");
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| {
            KitError::new(
                "aifina.kit.download_invalid_status",
                "downloader",
                &parsed.path,
                "aifina-sdk",
                format!("invalid HTTP status line '{status_line}'"),
                RECOVERY_HINT,
            )
        })?;
    let mut headers = BTreeMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
        }
    }
    let body = raw[header_end + 4..].to_vec();
    let expected_len = headers
        .get("content-length")
        .and_then(|s| s.parse::<usize>().ok());
    let truncated = read_err || expected_len.is_some_and(|n| body.len() < n);
    Ok(HttpReply {
        status,
        headers,
        body,
        truncated,
    })
}

fn validate_response_identity(
    reply: &HttpReply,
    state: &DownloadState,
    url: &str,
) -> Result<(), KitError> {
    if let Some(ver) = reply.headers.get("x-kit-version")
        && ver != &state.expected_version
    {
        return Err(KitError::new(
            "aifina.kit.mixed_version_rejected",
            "downloader",
            url,
            "aifina-sdk",
            format!(
                "channel returned version '{ver}', expected '{}'; partial copy discarded",
                state.expected_version
            ),
            RECOVERY_HINT,
        ));
    }
    if let Some(dig) = reply.headers.get("x-kit-digest")
        && dig != &state.expected_payload_sha256
    {
        return Err(KitError::new(
            "aifina.kit.mixed_version_rejected",
            "downloader",
            url,
            "aifina-sdk",
            format!(
                "channel returned digest '{dig}', expected '{}'; partial copy discarded",
                state.expected_payload_sha256
            ),
            RECOVERY_HINT,
        ));
    }
    if let (Some(expected_etag), Some(actual_etag)) =
        (&state.expected_etag, reply.headers.get("etag"))
        && expected_etag != actual_etag
    {
        return Err(KitError::new(
            "aifina.kit.mixed_version_rejected",
            "downloader",
            url,
            "aifina-sdk",
            format!(
                "channel ETag changed from '{expected_etag}' to '{actual_etag}'; partial copy discarded"
            ),
            RECOVERY_HINT,
        ));
    }
    Ok(())
}

/// Downloads a kit archive resumable by HTTP `Range`, rejects mixed-version continuations,
/// restarts cleanly if the partial file fails integrity checks, verifies the complete archive
/// digest, and hands it to [`stage_and_install`].
///
/// Before connecting, checks `active.json` so a retry after a lost response following an atomic
/// switch returns [`DownloadOutcome::RecoveredAlreadyActive`] without creating a duplicate install.
pub fn download_and_install(
    req: &ResumableDownloadRequest<'_>,
) -> Result<DownloadOutcome, KitError> {
    fs::create_dir_all(req.state_dir).map_err(|e| {
        KitError::new(
            "aifina.kit.state_init_failed",
            "downloader",
            req.state_dir.display().to_string(),
            "aifina-sdk",
            e.to_string(),
            RECOVERY_HINT,
        )
    })?;

    let manifest_sha256 = sha256_hex(req.manifest_bytes);

    // Z332: lost-response recovery — check active pointer first!
    if let Some(active) = read_active_pointer(req.state_dir)?
        && active.kit_version == req.expected_version
        && active.payload_digest_sha256 == req.expected_payload_sha256
        && active.manifest_sha256 == manifest_sha256
    {
        return Ok(DownloadOutcome::RecoveredAlreadyActive(active));
    }

    let state_path = req.state_dir.join(DOWNLOAD_STATE_FILE);
    let part_path = req.state_dir.join(PARTIAL_ARCHIVE_FILE);
    let complete_path = req.state_dir.join(COMPLETE_ARCHIVE_FILE);

    let mut restarted_from_zero = false;
    let mut state = if state_path.exists() {
        let raw = fs::read(&state_path).map_err(|e| {
            KitError::new(
                "aifina.kit.state_read_failed",
                "download_state",
                DOWNLOAD_STATE_FILE,
                "aifina-sdk",
                e.to_string(),
                RECOVERY_HINT,
            )
        })?;
        match serde_json::from_slice::<DownloadState>(&raw) {
            Ok(existing)
                if existing.url == req.url
                    && existing.expected_version == req.expected_version
                    && existing.expected_size == req.expected_size
                    && existing.expected_payload_sha256 == req.expected_payload_sha256
                    && existing.expected_manifest_sha256 == manifest_sha256 =>
            {
                existing
            }
            _ => {
                restarted_from_zero = true;
                DownloadState {
                    url: req.url.to_owned(),
                    expected_version: req.expected_version.to_owned(),
                    expected_size: req.expected_size,
                    expected_payload_sha256: req.expected_payload_sha256.to_owned(),
                    expected_manifest_sha256: manifest_sha256.clone(),
                    expected_etag: None,
                    bytes_received: 0,
                    part_sha256: sha256_hex(&[]),
                }
            }
        }
    } else {
        DownloadState {
            url: req.url.to_owned(),
            expected_version: req.expected_version.to_owned(),
            expected_size: req.expected_size,
            expected_payload_sha256: req.expected_payload_sha256.to_owned(),
            expected_manifest_sha256: manifest_sha256.clone(),
            expected_etag: None,
            bytes_received: 0,
            part_sha256: sha256_hex(&[]),
        }
    };

    // Persist expected size, version, and digest BEFORE fetching the first byte.
    save_state(&state_path, &state)?;

    // Validate integrity of any saved partial bytes before requesting Range continuation.
    if state.bytes_received > 0 {
        let part_valid = fs::read(&part_path)
            .ok()
            .filter(|b| {
                b.len() as u64 == state.bytes_received && sha256_hex(b) == state.part_sha256
            })
            .is_some();
        if !part_valid || state.bytes_received > state.expected_size {
            discard_partial(&part_path, &state_path, &mut state);
            restarted_from_zero = true;
        }
    }

    let resumed_from_offset = state.bytes_received;
    let parsed = parse_http_url(req.url)?;
    let reply = fetch_range(&parsed, state.bytes_received)?;

    if reply.status == 416 {
        discard_partial(&part_path, &state_path, &mut state);
        return Err(KitError::new(
            "aifina.kit.range_reset",
            "downloader",
            req.url,
            "aifina-sdk",
            "server returned 416 Range Not Satisfiable; partial copy discarded",
            RECOVERY_HINT,
        ));
    }
    if reply.status != 200 && reply.status != 206 {
        return Err(KitError::new(
            "aifina.kit.download_http_error",
            "downloader",
            req.url,
            "aifina-sdk",
            format!("unexpected HTTP status {}", reply.status),
            RECOVERY_HINT,
        ));
    }

    // Verify channel artifact still matches the exact pinned version/digest/ETag.
    if let Err(err) = validate_response_identity(&reply, &state, req.url) {
        discard_partial(&part_path, &state_path, &mut state);
        return Err(err);
    }

    if state.expected_etag.is_none() {
        state.expected_etag = reply.headers.get("etag").cloned();
    }

    if reply.status == 206 {
        let Some(cr) = reply.headers.get("content-range") else {
            discard_partial(&part_path, &state_path, &mut state);
            return Err(KitError::new(
                "aifina.kit.invalid_content_range",
                "downloader",
                req.url,
                "aifina-sdk",
                "206 response missing Content-Range header",
                RECOVERY_HINT,
            ));
        };
        let Some((start, _end, total)) = parse_content_range(cr) else {
            discard_partial(&part_path, &state_path, &mut state);
            return Err(KitError::new(
                "aifina.kit.invalid_content_range",
                "downloader",
                req.url,
                "aifina-sdk",
                format!("malformed Content-Range '{cr}'"),
                RECOVERY_HINT,
            ));
        };
        if start != state.bytes_received || total != state.expected_size {
            discard_partial(&part_path, &state_path, &mut state);
            return Err(KitError::new(
                "aifina.kit.mixed_version_rejected",
                "downloader",
                req.url,
                "aifina-sdk",
                format!(
                    "Content-Range start={start}/total={total} does not match expected offset={}/size={}",
                    state.bytes_received, state.expected_size
                ),
                RECOVERY_HINT,
            ));
        }
        let mut f = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&part_path)
            .map_err(|e| {
                KitError::new(
                    "aifina.kit.part_write_failed",
                    "downloader",
                    PARTIAL_ARCHIVE_FILE,
                    "aifina-sdk",
                    e.to_string(),
                    RECOVERY_HINT,
                )
            })?;
        f.write_all(&reply.body).map_err(|e| {
            KitError::new(
                "aifina.kit.part_write_failed",
                "downloader",
                PARTIAL_ARCHIVE_FILE,
                "aifina-sdk",
                e.to_string(),
                RECOVERY_HINT,
            )
        })?;
    } else {
        // 200 OK full payload response: reset partial file from byte 0.
        if let Some(cl) = reply
            .headers
            .get("content-length")
            .and_then(|s| s.parse::<u64>().ok())
            && cl != state.expected_size
        {
            discard_partial(&part_path, &state_path, &mut state);
            return Err(KitError::new(
                "aifina.kit.mixed_version_rejected",
                "downloader",
                req.url,
                "aifina-sdk",
                format!(
                    "200 Content-Length={cl} does not match expected size={}",
                    state.expected_size
                ),
                RECOVERY_HINT,
            ));
        }
        if state.bytes_received > 0 {
            restarted_from_zero = true;
        }
        fs::write(&part_path, &reply.body).map_err(|e| {
            KitError::new(
                "aifina.kit.part_write_failed",
                "downloader",
                PARTIAL_ARCHIVE_FILE,
                "aifina-sdk",
                e.to_string(),
                RECOVERY_HINT,
            )
        })?;
    }

    let current_bytes = fs::read(&part_path).map_err(|e| {
        KitError::new(
            "aifina.kit.part_read_failed",
            "downloader",
            PARTIAL_ARCHIVE_FILE,
            "aifina-sdk",
            e.to_string(),
            RECOVERY_HINT,
        )
    })?;
    state.bytes_received = current_bytes.len() as u64;
    state.part_sha256 = sha256_hex(&current_bytes);
    save_state(&state_path, &state)?;

    if state.bytes_received < state.expected_size || reply.truncated {
        return Ok(DownloadOutcome::Interrupted {
            bytes_received: state.bytes_received,
            expected_size: state.expected_size,
        });
    }

    if state.bytes_received > state.expected_size
        || state.part_sha256 != req.expected_payload_sha256
    {
        discard_partial(&part_path, &state_path, &mut state);
        return Err(KitError::new(
            "aifina.kit.download_digest_mismatch",
            "downloader",
            req.url,
            "aifina-sdk",
            "completed download size or SHA-256 mismatch; partial copy discarded",
            RECOVERY_HINT,
        ));
    }

    fs::rename(&part_path, &complete_path).map_err(|e| {
        KitError::new(
            "aifina.kit.archive_commit_failed",
            "downloader",
            COMPLETE_ARCHIVE_FILE,
            "aifina-sdk",
            e.to_string(),
            RECOVERY_HINT,
        )
    })?;
    let archive_bytes = fs::read(&complete_path).map_err(|e| {
        KitError::new(
            "aifina.kit.archive_read_failed",
            "downloader",
            COMPLETE_ARCHIVE_FILE,
            "aifina-sdk",
            e.to_string(),
            RECOVERY_HINT,
        )
    })?;
    let _ = fs::remove_file(&state_path);

    let outcome = stage_and_install(
        req.state_dir,
        &archive_bytes,
        req.manifest_bytes,
        req.envelope,
        req.policy,
    )?;
    let pointer = match outcome {
        InstallOutcome::Installed(p) | InstallOutcome::AlreadyInstalled(p) => p,
    };
    Ok(DownloadOutcome::Installed {
        pointer,
        resumed_from_offset,
        restarted_from_zero,
    })
}
