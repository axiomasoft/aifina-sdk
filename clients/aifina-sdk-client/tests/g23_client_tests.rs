//! Integration tests for G23a (Z316), G23b (Z316), G23c (Z317), and G23d (Z317).
//!
//! Uses a real loopback HTTP/1.1 `std::net::TcpListener` on `127.0.0.1:0` with zero new crates,
//! zero mocks of the contract decoders, and zero `unwrap`/`expect`/`panic`.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;

use aifina_sdk_client::{
    ActionResultOutcome, ActionResultState, BASELINE_OPENAPI_2XX_MISSING_CONTENT,
    BASELINE_OPENAPI_2XX_TOTAL, ClientError, DraftWriteOutcome, EmptyContentStatus,
    ExportChunkKind, ExportStep, HEAD_OPENAPI_2XX_MISSING_CONTENT, HEAD_OPENAPI_2XX_TOTAL,
    HttpResponse, MONEY_CANARY_MINOR, OperationContentRule, RangeAssembler, UiScreenCollection,
    UiScreenOutcome, aifina_g23_content_rules, build_action_result_request,
    build_create_draft_request, build_export_pdf_request, build_ui_screen_request,
    collect_screen_pages, compute_intent_digest, decode_action_result_response,
    decode_draft_write_response, decode_money_dto, decode_ui_screen_response,
    guard_content_response, headers_from, send_http_request, validate_idempotency_key,
};
use erp_sdk_core::{CurrencyCode, WireMoney, canonicalize_jcs_bytes, jcs_sha256_hex};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

type TestResult = Result<(), Box<dyn std::error::Error>>;

const ORG_ID: &str = "org_01ARZ3NDEKTSV4RRFFQ69G5FAV";
const DOC_1: &str = "doc_01ARZ3NDEKTSV4RRFFQ69G5FA1";
const DOC_2: &str = "doc_01ARZ3NDEKTSV4RRFFQ69G5FA2";
const DOC_3: &str = "doc_01ARZ3NDEKTSV4RRFFQ69G5FA3";
const DOC_4: &str = "doc_01ARZ3NDEKTSV4RRFFQ69G5FA4";
const CMD_1: &str = "cmd_01ARZ3NDEKTSV4RRFFQ69G5FC1";
const CMD_2: &str = "cmd_01ARZ3NDEKTSV4RRFFQ69G5FC2";
const CMD_3: &str = "cmd_01ARZ3NDEKTSV4RRFFQ69G5FC3";
const CMD_4: &str = "cmd_01ARZ3NDEKTSV4RRFFQ69G5FC4";
const REQ_1: &str = "cmd_01ARZ3NDEKTSV4RRFFQ69G5FR1";

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn read_full_http_request(stream: &mut std::net::TcpStream) -> String {
    let mut data = Vec::new();
    let mut buf = [0u8; 4096];
    let mut header_end = None;
    let mut expected_total = None;
    while let Ok(n) = stream.read(&mut buf) {
        if n == 0 {
            break;
        }
        data.extend_from_slice(&buf[..n]);
        if header_end.is_none()
            && let Some(pos) = data.windows(4).position(|w| w == b"\r\n\r\n")
        {
            let head_end = pos + 4;
            header_end = Some(head_end);
            let head_str = String::from_utf8_lossy(&data[..pos]);
            let cl = head_str
                .lines()
                .find_map(|line| {
                    let (k, v) = line.split_once(':')?;
                    k.trim()
                        .eq_ignore_ascii_case("content-length")
                        .then(|| v.trim().parse::<usize>().ok())
                        .flatten()
                })
                .unwrap_or(0);
            expected_total = Some(head_end + cl);
        }
        if let Some(total) = expected_total
            && data.len() >= total
        {
            break;
        }
    }
    String::from_utf8_lossy(&data).into_owned()
}

type OneShotServer = Result<(String, thread::JoinHandle<Vec<String>>), Box<dyn std::error::Error>>;

fn spawn_one_shot_sequence(responses: Vec<Vec<u8>>) -> OneShotServer {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let addr = listener.local_addr()?.to_string();
    let handle = thread::spawn(move || {
        let mut seen_targets = Vec::new();
        for raw_resp in responses {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
            let req_text = read_full_http_request(&mut stream);
            if let Some(first_line) = req_text.lines().next() {
                seen_targets.push(first_line.to_owned());
            }
            let _ = stream.write_all(&raw_resp);
            let _ = stream.flush();
        }
        seen_targets
    });
    Ok((addr, handle))
}

fn http_bytes(status: u16, reason: &str, headers: &[(&str, &str)], body: &[u8]) -> Vec<u8> {
    let mut out = format!(
        "HTTP/1.1 {status} {reason}\r\nConnection: close\r\nContent-Length: {}\r\n",
        body.len()
    );
    for (k, v) in headers {
        out.push_str(k);
        out.push_str(": ");
        out.push_str(v);
        out.push_str("\r\n");
    }
    out.push_str("\r\n");
    let mut bytes = out.into_bytes();
    bytes.extend_from_slice(body);
    bytes
}

fn problem_json(status: u16, code: &str, title: &str, detail: &str) -> Result<Vec<u8>, String> {
    let body = json!({
        "type": format!("urn:aifina:problem:{}", code.replace('.', ":")),
        "title": title,
        "status": status,
        "detail": detail,
        "code": code,
        "category": if status == 403 { "auth" } else if status == 503 { "infra" } else { "validation" },
        "retryable": status == 503,
        "ownerActionRequired": false,
        "sameKey": status == 503
    });
    canonicalize_jcs_bytes(&body).map_err(|e| e.to_string())
}

fn draft_item(id: &str, cmd: &str, minor: &str) -> Value {
    json!({
        "id": id,
        "orgId": ORG_ID,
        "date": "2026-06-14",
        "number": "INV-01",
        "ocrBoxes": [],
        "lines": [
            {
                "id": format!("lin-{id}"),
                "amount": {
                    "currency": "RUB",
                    "minor": minor
                }
            }
        ],
        "resources": {},
        "revision": 1,
        "cmdId": cmd,
        "idempotencyKey": format!("post-{cmd}")
    })
}

fn screen_page(
    drafts: Vec<Value>,
    next_cursor: Option<&str>,
    queue_count: Option<u64>,
    queue_complete: Option<bool>,
    queue_empty_confirmed: Option<bool>,
) -> Value {
    let mut page = json!({
        "screen": {"key": "studio.chief_workbench"},
        "drafts": drafts,
        "dimensions": [],
        "orgId": ORG_ID,
        "permissionsVersion": "p7",
        "canCreateDraft": true,
        "navigation": {"screenId": "aifina.chief_accountant.primary_docs"},
        "sectionEndpoints": {"assets_stock": "/api/v1/assets/explain-balance"}
    });
    if let Some(obj) = page.as_object_mut() {
        if let Some(c) = next_cursor {
            obj.insert("nextCursor".into(), json!(c));
        }
        if let Some(n) = queue_count {
            obj.insert("queueCount".into(), json!(n));
        }
        if let Some(done) = queue_complete {
            obj.insert("queueComplete".into(), json!(done));
        }
        if let Some(empty) = queue_empty_confirmed {
            obj.insert("queueEmptyConfirmed".into(), json!(empty));
        }
    }
    page
}

#[test]
fn g23a_paginates_deduplicates_preserves_money_canary_and_separates_refusal() -> TestResult {
    // 1. Exact money canary roundtrip as string; reject unquoted integer (> 2^53 - 1).
    let valid_money = format!(r#"{{"currency":"RUB","minor":"{MONEY_CANARY_MINOR}"}}"#);
    let parsed_money = decode_money_dto(valid_money.as_bytes())?;
    assert_eq!(parsed_money.currency, CurrencyCode::parse("RUB")?);
    assert_eq!(parsed_money.minor, 9_007_199_254_740_993_i64);
    assert_eq!(
        serde_json::to_string(&parsed_money)?,
        format!(r#"{{"currency":"RUB","minor":"{MONEY_CANARY_MINOR}"}}"#)
    );
    for bad in [
        format!(r#"{{"currency":"RUB","minor":{MONEY_CANARY_MINOR}}}"#),
        r#"{"currency":"RUB","minor":"01"}"#.to_owned(),
        r#"{"currency":"RUB","minor":"-0"}"#.to_owned(),
        r#"{"currency":"RUB","minor":"1.5"}"#.to_owned(),
        r#"{"currency":"RUB","minor":"1","extra":true}"#.to_owned(),
    ] {
        assert!(
            decode_money_dto(bad.as_bytes()).is_err(),
            "must reject invalid money payload: {bad}"
        );
    }

    // 2. Real loopback HTTP/1.1: page 1 (DOC_1..DOC_3), page 2 with overlapping DOC_3 + DOC_4,
    //    then return-check page with confirmed empty end.
    let p1 = canonicalize_jcs_bytes(&screen_page(
        vec![
            draft_item(DOC_1, CMD_1, MONEY_CANARY_MINOR),
            draft_item(DOC_2, CMD_2, "10000"),
            draft_item(DOC_3, CMD_3, "25000"),
        ],
        Some(&format!("={DOC_3}")),
        Some(4),
        Some(false),
        Some(false),
    ))?;
    let p2 = canonicalize_jcs_bytes(&screen_page(
        vec![
            draft_item(DOC_3, CMD_3, "25000"),
            draft_item(DOC_4, CMD_4, "50000"),
        ],
        None,
        None,
        Some(false),
        Some(false),
    ))?;
    let (addr, handle) = spawn_one_shot_sequence(vec![
        http_bytes(
            200,
            "OK",
            &[("Content-Type", "application/json; charset=utf-8")],
            &p1,
        ),
        http_bytes(
            200,
            "OK",
            &[("Content-Type", "application/json; charset=utf-8")],
            &p2,
        ),
    ])?;

    let collected = collect_screen_pages(None, |after| {
        let req = build_ui_screen_request("studio.chief_workbench", after)?;
        send_http_request(&addr, &req)
    })?;
    let targets = handle.join().map_err(|_| "server thread panicked")?;
    assert_eq!(targets.len(), 2);
    assert!(targets[0].starts_with("GET /api/v1/ui/screens/studio.chief_workbench HTTP/1.1"));
    assert!(targets[1].contains("?after=%3Ddoc_01ARZ3NDEKTSV4RRFFQ69G5FA3"));

    match collected {
        UiScreenCollection::Complete {
            rows,
            pages_fetched,
            duplicates_skipped,
            queue_count,
            queue_empty_confirmed,
        } => {
            assert_eq!(pages_fetched, 2);
            assert_eq!(duplicates_skipped, 1);
            assert_eq!(queue_count, Some(4));
            assert!(!queue_empty_confirmed);
            let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
            assert_eq!(ids, vec![DOC_1, DOC_2, DOC_3, DOC_4]);
            assert_eq!(
                rows[0].lines[0].amount,
                WireMoney::new(9_007_199_254_740_993_i64, CurrencyCode::parse("RUB")?)
            );
        }
        UiScreenCollection::Refused { .. } => return Err("expected Complete pages".into()),
    }

    // 3. Confirmed empty end vs 403 refusal vs 503 vs unknown format vs version 426.
    let empty_resp = HttpResponse {
        status: 200,
        headers: headers_from(&[("content-type", "application/json; charset=utf-8")]),
        body: canonicalize_jcs_bytes(&screen_page(vec![], None, Some(0), Some(true), Some(true)))?,
    };
    match decode_ui_screen_response(&empty_resp)? {
        UiScreenOutcome::Page(page) => {
            assert!(page.drafts.is_empty());
            assert_eq!(page.queue_empty_confirmed, Some(true));
        }
        UiScreenOutcome::Refused { .. } => return Err("expected empty Page".into()),
    }

    for (status, code) in [
        (403, "aifina.auth.permission_denied"),
        (503, "aifina.infra.upstream_unavailable"),
        (426, "aifina.contract.incompatible_version"),
    ] {
        let prob_resp = HttpResponse {
            status,
            headers: headers_from(&[("content-type", "application/problem+json; charset=utf-8")]),
            body: problem_json(status, code, "Refused", "access or version refusal")?,
        };
        match decode_ui_screen_response(&prob_resp)? {
            UiScreenOutcome::Refused { status: s, problem } => {
                assert_eq!(s, status);
                assert_eq!(problem.code, code);
            }
            UiScreenOutcome::Page(_) => return Err("refusal must never decode as Page".into()),
        }
    }

    // Mid-pagination 403 must abort without leaking partial rows as complete.
    let refusal_mid = collect_screen_pages(None, |after| {
        if after.is_none() {
            Ok(HttpResponse {
                status: 200,
                headers: headers_from(&[("content-type", "application/json; charset=utf-8")]),
                body: p1.clone(),
            })
        } else {
            Ok(HttpResponse {
                status: 403,
                headers: headers_from(&[(
                    "content-type",
                    "application/problem+json; charset=utf-8",
                )]),
                body: problem_json(403, "aifina.auth.permission_denied", "Forbidden", "revoked")
                    .map_err(ClientError::UnexpectedPayload)?,
            })
        }
    })?;
    assert!(matches!(
        refusal_mid,
        UiScreenCollection::Refused {
            status: 403,
            page_index: 1,
            ..
        }
    ));

    // Unknown extra field and empty 200 body must fail closed.
    let mut bad_page = screen_page(vec![], None, Some(0), Some(true), Some(true));
    if let Some(obj) = bad_page.as_object_mut() {
        obj.insert("unknownExtraField".into(), json!(123));
    }
    let bad_resp = HttpResponse {
        status: 200,
        headers: headers_from(&[("content-type", "application/json; charset=utf-8")]),
        body: canonicalize_jcs_bytes(&bad_page)?,
    };
    assert!(matches!(
        decode_ui_screen_response(&bad_resp),
        Err(ClientError::UnexpectedPayload(_))
    ));
    let empty_200 = HttpResponse {
        status: 200,
        headers: headers_from(&[("content-type", "application/json; charset=utf-8")]),
        body: Vec::new(),
    };
    assert!(matches!(
        decode_ui_screen_response(&empty_200),
        Err(ClientError::UnexpectedPayload(_))
    ));

    // Stalled cursor must fail closed.
    let stall = collect_screen_pages(None, |_| {
        Ok(HttpResponse {
            status: 200,
            headers: headers_from(&[("content-type", "application/json; charset=utf-8")]),
            body: p1.clone(),
        })
    });
    assert!(matches!(stall, Err(ClientError::CursorStall(_))));
    Ok(())
}

#[test]
fn g23a_decodes_persona_snake_case_previews_and_rejects_conflicts() -> TestResult {
    let rsbu = json!([{
        "debit_account": "41",
        "credit_account": "60",
        "amount": {
            "currency": "RUB",
            "minor": MONEY_CANARY_MINOR
        }
    }]);
    let mgmt = json!([{
        "debit_account": "41",
        "credit_account": "60",
        "amount": {
            "currency": "RUB",
            "minor": "25000"
        }
    }]);

    // 1. Real persona.rs:199-207 snake_case preview keys must decode and round-trip verbatim.
    let mut draft_with_previews = draft_item(DOC_1, CMD_1, MONEY_CANARY_MINOR);
    if let Some(obj) = draft_with_previews.as_object_mut() {
        obj.insert("rsbu_preview".into(), rsbu.clone());
        obj.insert("mgmt_preview".into(), mgmt.clone());
    }
    let persona_resp = HttpResponse {
        status: 200,
        headers: headers_from(&[("content-type", "application/json; charset=utf-8")]),
        body: canonicalize_jcs_bytes(&screen_page(
            vec![draft_with_previews.clone()],
            None,
            Some(1),
            Some(true),
            Some(false),
        ))?,
    };
    let page = match decode_ui_screen_response(&persona_resp)? {
        UiScreenOutcome::Page(page) => page,
        UiScreenOutcome::Refused { .. } => {
            return Err("expected Page for persona.rs snake_case previews".into());
        }
    };
    assert_eq!(page.drafts.len(), 1);
    assert_eq!(page.drafts[0].rsbu_preview.as_ref(), Some(&rsbu));
    assert_eq!(page.drafts[0].mgmt_preview.as_ref(), Some(&mgmt));

    let reserialized = serde_json::to_value(&page.drafts[0])?;
    assert_eq!(reserialized.get("rsbu_preview"), Some(&rsbu));
    assert_eq!(reserialized.get("mgmt_preview"), Some(&mgmt));
    assert!(reserialized.get("rsbuPreview").is_none());
    assert!(reserialized.get("mgmtPreview").is_none());

    // 2. Omitted preview keys (when statutory/mgmt read is denied) stay None and are omitted.
    let without_previews = HttpResponse {
        status: 200,
        headers: headers_from(&[("content-type", "application/json; charset=utf-8")]),
        body: canonicalize_jcs_bytes(&screen_page(
            vec![draft_item(DOC_2, CMD_2, "10000")],
            None,
            Some(1),
            Some(true),
            Some(false),
        ))?,
    };
    let page_without = match decode_ui_screen_response(&without_previews)? {
        UiScreenOutcome::Page(page) => page,
        UiScreenOutcome::Refused { .. } => return Err("expected Page without previews".into()),
    };
    assert_eq!(page_without.drafts[0].rsbu_preview, None);
    assert_eq!(page_without.drafts[0].mgmt_preview, None);
    let reserialized_without = serde_json::to_value(&page_without.drafts[0])?;
    assert!(reserialized_without.get("rsbu_preview").is_none());
    assert!(reserialized_without.get("mgmt_preview").is_none());

    // 3. Reject camelCase-only keys, conflicting camelCase+snake_case duplicates, and unknown fields.
    for (label, extra_fields) in [
        ("camelCase rsbuPreview only", vec![("rsbuPreview", &rsbu)]),
        ("camelCase mgmtPreview only", vec![("mgmtPreview", &mgmt)]),
        (
            "conflicting rsbu_preview + rsbuPreview",
            vec![("rsbu_preview", &rsbu), ("rsbuPreview", &rsbu)],
        ),
        (
            "conflicting mgmt_preview + mgmtPreview",
            vec![("mgmt_preview", &mgmt), ("mgmtPreview", &mgmt)],
        ),
        (
            "unknownExtraField on draft item",
            vec![("unknownExtraField", &rsbu)],
        ),
    ] {
        let mut draft = draft_item(DOC_1, CMD_1, MONEY_CANARY_MINOR);
        if let Some(obj) = draft.as_object_mut() {
            for (k, v) in extra_fields {
                obj.insert(k.into(), v.clone());
            }
        }
        let resp = HttpResponse {
            status: 200,
            headers: headers_from(&[("content-type", "application/json; charset=utf-8")]),
            body: canonicalize_jcs_bytes(&screen_page(
                vec![draft],
                None,
                Some(1),
                Some(true),
                Some(false),
            ))?,
        };
        assert!(
            matches!(
                decode_ui_screen_response(&resp),
                Err(ClientError::UnexpectedPayload(_))
            ),
            "must reject {label}"
        );
    }

    // 4. Raw duplicate snake_case key must fail lexical I-JSON validation (scan_json_strict).
    let mut dup_raw = String::from_utf8(canonicalize_jcs_bytes(&draft_with_previews)?)?;
    if let Some(tail) = dup_raw.strip_suffix('}') {
        dup_raw = format!(r#"{tail},"rsbu_preview":[]}}"#);
    }
    let dup_page_body = format!(
        r#"{{"screen":{{"key":"studio.chief_workbench"}},"drafts":[{dup_raw}],"dimensions":[],"orgId":"{ORG_ID}","permissionsVersion":"p7","canCreateDraft":true}}"#
    );
    let dup_resp = HttpResponse {
        status: 200,
        headers: headers_from(&[("content-type", "application/json; charset=utf-8")]),
        body: dup_page_body.into_bytes(),
    };
    assert!(matches!(
        decode_ui_screen_response(&dup_resp),
        Err(ClientError::UnsafeJson(_))
    ));
    Ok(())
}

#[test]
fn g23b_handles_dropped_write_replay_conflict_and_revocation() -> TestResult {
    // Reject literal 3-char "k16" per aifina/crates/aifina-api/src/idempotency/fingerprint.rs.
    assert!(matches!(
        validate_idempotency_key("k16"),
        Err(ClientError::InvalidIdempotencyKey(_))
    ));
    assert!(matches!(
        validate_idempotency_key("has whitespace in key"),
        Err(ClientError::InvalidIdempotencyKey(_))
    ));
    let key = "draft-attempt-aifina-16";
    assert_eq!(validate_idempotency_key(key)?, key);

    let payload_a = json!({
        "directionId": "dir_01ARZ3NDEKTSV4RRFFQ69G5FD1",
        "document": {"header": {"id": DOC_1, "economicDate": "2026-06-14"}}
    });
    let payload_b = json!({
        "directionId": "dir_01ARZ3NDEKTSV4RRFFQ69G5FD2",
        "document": {"header": {"id": DOC_2, "economicDate": "2026-06-15"}}
    });
    let digest_a = compute_intent_digest(&payload_a)?;
    let digest_b = jcs_sha256_hex(&payload_b)?;
    assert_ne!(digest_a, digest_b);

    let frozen_201 = canonicalize_jcs_bytes(&json!({
        "data": {"aggregateId": DOC_1},
        "meta": {
            "requestId": REQ_1,
            "cmdReceiptId": CMD_1,
            "idempotencyReplayed": false,
            "policyEpoch": 7,
            "nextCursor": null
        }
    }))?;
    let action_ok_body = canonicalize_jcs_bytes(&json!({
        "contractVersion": "1",
        "envelopeKind": "action_result",
        "orgId": ORG_ID,
        "role": "chief_accountant",
        "policyEpoch": 7,
        "attemptKey": key,
        "intentDigest": digest_a,
        "receiptId": CMD_1,
        "objectId": DOC_1,
        "result": "accepted",
        "effects": 1,
        "idempotencyReplayed": true
    }))?;

    // Stateful server counting committed effects across drop -> status read -> replay -> conflict -> revoke.
    let effects = Arc::new(Mutex::new(0u64));
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let addr = listener.local_addr()?.to_string();
    let effects_srv = Arc::clone(&effects);
    let frozen_srv = frozen_201.clone();
    let action_srv = action_ok_body.clone();
    let handle = thread::spawn(move || {
        // 1: Commit and drop response mid-body (simulates network loss after DB commit).
        // 2: Recovery read by attemptKey -> 200 accepted (effects=1).
        // 3: Identical retry -> 201 frozen body + X-Idempotency-Replayed: true (effects stays 1).
        // 4: Different goal payload with same key -> 422 fingerprint_mismatch (effects stays 1).
        // 5: Recovery read after policy_epoch bump (revoked) -> 403 permission_revoked.
        // 6: Recovery read with wrong intentDigest -> 409 payload_mismatch.
        for step in 0..6 {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
            let _ = read_full_http_request(&mut stream);
            let resp = match step {
                0 => {
                    if let Ok(mut e) = effects_srv.lock() {
                        *e += 1;
                    }
                    // Truncate after first 12 bytes while advertising full Content-Length.
                    let full = http_bytes(
                        201,
                        "Created",
                        &[
                            ("Content-Type", "application/json; charset=utf-8"),
                            ("X-Idempotency-Replayed", "false"),
                        ],
                        &frozen_srv,
                    );
                    full[..full.len().saturating_sub(25)].to_vec()
                }
                1 => http_bytes(
                    200,
                    "OK",
                    &[
                        ("Content-Type", "application/json; charset=utf-8"),
                        ("X-Idempotency-Replayed", "true"),
                    ],
                    &action_srv,
                ),
                2 => http_bytes(
                    201,
                    "Created",
                    &[
                        ("Content-Type", "application/json; charset=utf-8"),
                        ("X-Idempotency-Replayed", "true"),
                    ],
                    &frozen_srv,
                ),
                3 => {
                    let body = problem_json(
                        422,
                        "aifina.idempotency.fingerprint_mismatch",
                        "Fingerprint mismatch",
                        "Idempotency-Key reused with different {b,m,o,p,q,r} request tuple",
                    )
                    .unwrap_or_default();
                    http_bytes(
                        422,
                        "Unprocessable Entity",
                        &[("Content-Type", "application/problem+json; charset=utf-8")],
                        &body,
                    )
                }
                4 => {
                    let body = problem_json(
                        403,
                        "aifina.auth.permission_revoked",
                        "Permission revoked",
                        "details withheld after policy_epoch change",
                    )
                    .unwrap_or_default();
                    http_bytes(
                        403,
                        "Forbidden",
                        &[("Content-Type", "application/problem+json; charset=utf-8")],
                        &body,
                    )
                }
                _ => {
                    let body = problem_json(
                        409,
                        "aifina.idempotency.payload_mismatch",
                        "Payload mismatch",
                        "attemptKey is bound to a different payload intentDigest",
                    )
                    .unwrap_or_default();
                    http_bytes(
                        409,
                        "Conflict",
                        &[("Content-Type", "application/problem+json; charset=utf-8")],
                        &body,
                    )
                }
            };
            let _ = stream.write_all(&resp);
            let _ = stream.flush();
        }
    });

    // Step 1: Response dropped after commit.
    let req_create_a = build_create_draft_request(key, &payload_a)?;
    let drop_err = send_http_request(&addr, &req_create_a);
    assert!(matches!(drop_err, Err(ClientError::Transport(_))));

    // Step 2: Read status by original key and goal.
    let req_status =
        build_action_result_request(key, Some("doc.create"), Some(&digest_a), Some(7))?;
    let resp_status = send_http_request(&addr, &req_status)?;
    match decode_action_result_response(&resp_status, key, ORG_ID, "chief_accountant", &digest_a)? {
        ActionResultOutcome::Found(env) => {
            assert_eq!(env.result, ActionResultState::Accepted);
            assert_eq!(env.effects, 1);
            assert!(env.idempotency_replayed);
            assert_eq!(env.object_id.as_ref().map(|d| d.as_str()), Some(DOC_1));
            assert_eq!(env.receipt_id.as_ref().map(|c| c.as_str()), Some(CMD_1));
        }
        other => return Err(format!("expected Found action result, got {other:?}").into()),
    }

    // Step 3: Retry identical request -> 201 replayed, same aggregateId, effects == 1.
    let resp_replay = send_http_request(&addr, &req_create_a)?;
    match decode_draft_write_response(key, &resp_replay)? {
        DraftWriteOutcome::Created(receipt) => {
            assert!(receipt.replayed);
            assert_eq!(receipt.aggregate_id.as_str(), DOC_1);
            assert_eq!(receipt.cmd_receipt_id.as_str(), CMD_1);
        }
        other => return Err(format!("expected replayed Created, got {other:?}").into()),
    }

    // Step 4: Retry with different goal -> 422 fingerprint_mismatch, effects == 1.
    let req_create_b = build_create_draft_request(key, &payload_b)?;
    let resp_conflict = send_http_request(&addr, &req_create_b)?;
    match decode_draft_write_response(key, &resp_conflict)? {
        DraftWriteOutcome::Conflict { status, problem } => {
            assert_eq!(status, 422);
            assert_eq!(problem.code, "aifina.idempotency.fingerprint_mismatch");
        }
        other => return Err(format!("expected Conflict 422, got {other:?}").into()),
    }

    // Step 5: Revoked scope hides status (403 permission_revoked).
    let req_revoked =
        build_action_result_request(key, Some("doc.create"), Some(&digest_a), Some(8))?;
    let resp_revoked = send_http_request(&addr, &req_revoked)?;
    match decode_action_result_response(&resp_revoked, key, ORG_ID, "chief_accountant", &digest_a)?
    {
        ActionResultOutcome::Withheld { status, problem } => {
            assert_eq!(status, 403);
            assert_eq!(problem.code, "aifina.auth.permission_revoked");
            assert!(!problem.detail.contains(DOC_1));
            assert!(!problem.detail.contains(CMD_1));
        }
        other => return Err(format!("expected Withheld 403, got {other:?}").into()),
    }

    // Step 6: Querying status with wrong goal digest -> 409 payload_mismatch.
    let req_wrong_goal =
        build_action_result_request(key, Some("doc.create"), Some(&digest_b), Some(7))?;
    let resp_wrong_goal = send_http_request(&addr, &req_wrong_goal)?;
    match decode_action_result_response(
        &resp_wrong_goal,
        key,
        ORG_ID,
        "chief_accountant",
        &digest_b,
    )? {
        ActionResultOutcome::Conflict { status, problem } => {
            assert_eq!(status, 409);
            assert_eq!(problem.code, "aifina.idempotency.payload_mismatch");
        }
        other => return Err(format!("expected Conflict 409, got {other:?}").into()),
    }

    handle.join().map_err(|_| "server thread panicked")?;
    let total_effects = effects.lock().map_err(|_| "mutex poisoned")?;
    assert_eq!(*total_effects, 1);

    // Client also fails closed if a spoofed 200 echoes a mismatched orgId.
    let mismatch_err = decode_action_result_response(
        &HttpResponse {
            status: 200,
            headers: headers_from(&[("content-type", "application/json; charset=utf-8")]),
            body: action_ok_body,
        },
        key,
        "org_01ARZ3NDEKTSV4RRFFQ69G5FAZ",
        "chief_accountant",
        &digest_a,
    );
    assert!(matches!(
        mismatch_err,
        Err(ClientError::BindingMismatch { field: "orgId", .. })
    ));
    Ok(())
}

#[test]
fn g23c_reassembles_overlapping_pdf_ranges_without_json_decoding() -> TestResult {
    // Non-UTF-8 binary payload starting with `{` so any accidental JSON decode would fail.
    let mut pdf_bytes = b"{%PDF-1.4\n".to_vec();
    for i in 0..140u8 {
        pdf_bytes.push(i.wrapping_mul(37).wrapping_add(0x80));
    }
    pdf_bytes.extend_from_slice(b"\n%%EOF\n");
    let total = pdf_bytes.len();
    let pdf_sha = sha256_hex(&pdf_bytes);
    let key = "export-pdf-attempt-16";
    let query = json!({"viewKey": "reports.balance", "limit": 50});

    let c1_end = 49usize;
    let c2_start = 40usize; // overlaps bytes 40..=49
    let c2_end = 99usize;
    let c3_start = 100usize;
    let c3_end = total - 1;

    let (addr, handle) = spawn_one_shot_sequence(vec![
        // Full 200 response
        http_bytes(
            200,
            "OK",
            &[
                ("Content-Type", "application/pdf"),
                ("Accept-Ranges", "bytes"),
                ("X-Artifact-Sha256", &pdf_sha),
                ("X-Pinned-Watermark", "wm_7"),
                ("X-Idempotency-Replayed", "false"),
            ],
            &pdf_bytes,
        ),
        // Partial 206 chunk 1 (0-49)
        http_bytes(
            206,
            "Partial Content",
            &[
                ("Content-Type", "application/pdf"),
                ("Content-Range", &format!("bytes 0-{c1_end}/{total}")),
                ("X-Artifact-Sha256", &pdf_sha),
                ("X-Pinned-Watermark", "wm_7"),
                ("X-Idempotency-Replayed", "true"),
            ],
            &pdf_bytes[..=c1_end],
        ),
        // Partial 206 chunk 2 overlapping (40-99)
        http_bytes(
            206,
            "Partial Content",
            &[
                ("Content-Type", "application/pdf"),
                (
                    "Content-Range",
                    &format!("bytes {c2_start}-{c2_end}/{total}"),
                ),
                ("X-Artifact-Sha256", &pdf_sha),
                ("X-Pinned-Watermark", "wm_7"),
                ("X-Idempotency-Replayed", "true"),
            ],
            &pdf_bytes[c2_start..=c2_end],
        ),
        // Partial 206 chunk 3 (100..end)
        http_bytes(
            206,
            "Partial Content",
            &[
                ("Content-Type", "application/pdf"),
                (
                    "Content-Range",
                    &format!("bytes {c3_start}-{c3_end}/{total}"),
                ),
                ("X-Artifact-Sha256", &pdf_sha),
                ("X-Pinned-Watermark", "wm_7"),
                ("X-Idempotency-Replayed", "true"),
            ],
            &pdf_bytes[c3_start..=c3_end],
        ),
    ])?;

    // Full 200 download
    let mut full_asm = RangeAssembler::new();
    let full_resp = send_http_request(&addr, &build_export_pdf_request(key, &query, None)?)?;
    assert!(matches!(
        full_asm.push(&full_resp)?,
        ExportStep::Accepted {
            kind: ExportChunkKind::Full,
            ..
        }
    ));
    let full = full_asm.finalize()?;

    // Reassembled 206 download with overlapping retry
    let mut part_asm = RangeAssembler::new();
    let s1 = part_asm.push(&send_http_request(
        &addr,
        &build_export_pdf_request(key, &query, Some((0, c1_end as u64)))?,
    )?)?;
    assert!(matches!(
        s1,
        ExportStep::Accepted {
            new_bytes: 50,
            overlap_deduped: 0,
            replayed: true,
            ..
        }
    ));
    let s2 = part_asm.push(&send_http_request(
        &addr,
        &build_export_pdf_request(key, &query, Some((c2_start as u64, c2_end as u64)))?,
    )?)?;
    assert!(matches!(
        s2,
        ExportStep::Accepted {
            new_bytes: 50,
            overlap_deduped: 10,
            replayed: true,
            ..
        }
    ));
    let s3 = part_asm.push(&send_http_request(
        &addr,
        &build_export_pdf_request(key, &query, Some((c3_start as u64, c3_end as u64)))?,
    )?)?;
    assert!(matches!(
        s3,
        ExportStep::Accepted {
            overlap_deduped: 0,
            ..
        }
    ));
    let reassembled = part_asm.finalize()?;
    handle.join().map_err(|_| "server thread panicked")?;

    assert_eq!(full.bytes, reassembled.bytes);
    assert_eq!(full.sha256, reassembled.sha256);
    assert_eq!(reassembled.bytes.len(), total);

    // Object mutation mid-download discards partial buffer.
    let mut drift_asm = RangeAssembler::new();
    let _ = drift_asm.push(&HttpResponse {
        status: 206,
        headers: headers_from(&[
            ("content-type", "application/pdf"),
            ("content-range", &format!("bytes 0-9/{total}")),
            ("x-artifact-sha256", &pdf_sha),
            ("x-pinned-watermark", "wm_7"),
        ]),
        body: pdf_bytes[..10].to_vec(),
    })?;
    assert_eq!(drift_asm.assembled_len(), 10);
    let other_sha = sha256_hex(b"different-object");
    let err_change = drift_asm.push(&HttpResponse {
        status: 206,
        headers: headers_from(&[
            ("content-type", "application/pdf"),
            ("content-range", &format!("bytes 10-19/{total}")),
            ("x-artifact-sha256", &other_sha),
            ("x-pinned-watermark", "wm_8"),
        ]),
        body: pdf_bytes[10..20].to_vec(),
    });
    assert!(matches!(
        err_change,
        Err(ClientError::ObjectChanged { axis: "sha256", .. })
    ));
    assert_eq!(drift_asm.assembled_len(), 0);

    // Overlapping byte mismatch also discards partial buffer.
    let mut bad_overlap = RangeAssembler::new();
    let _ = bad_overlap.push(&HttpResponse {
        status: 206,
        headers: headers_from(&[
            ("content-type", "application/pdf"),
            ("content-range", &format!("bytes 0-9/{total}")),
            ("x-artifact-sha256", &pdf_sha),
            ("x-pinned-watermark", "wm_7"),
        ]),
        body: pdf_bytes[..10].to_vec(),
    })?;
    let mut tampered = pdf_bytes[5..15].to_vec();
    tampered[0] ^= 0xFF;
    let err_overlap = bad_overlap.push(&HttpResponse {
        status: 206,
        headers: headers_from(&[
            ("content-type", "application/pdf"),
            ("content-range", &format!("bytes 5-14/{total}")),
            ("x-artifact-sha256", &pdf_sha),
            ("x-pinned-watermark", "wm_7"),
        ]),
        body: tampered,
    });
    assert!(matches!(
        err_overlap,
        Err(ClientError::ObjectChanged {
            axis: "overlapBytes",
            ..
        })
    ));
    assert_eq!(bad_overlap.assembled_len(), 0);

    // Proven empty binary 200 succeeds without JSON parsing.
    let empty_sha = sha256_hex(&[]);
    let mut empty_asm = RangeAssembler::new();
    let _ = empty_asm.push(&HttpResponse {
        status: 200,
        headers: headers_from(&[
            ("content-type", "application/pdf"),
            ("content-length", "0"),
            ("x-artifact-sha256", &empty_sha),
            ("x-pinned-watermark", "wm_7"),
        ]),
        body: Vec::new(),
    })?;
    assert!(empty_asm.finalize()?.bytes.is_empty());

    // Reject JSON content-type on binary 200 stream and missing X-Artifact-Sha256.
    let mut json_asm = RangeAssembler::new();
    assert!(matches!(
        json_asm.push(&HttpResponse {
            status: 200,
            headers: headers_from(&[
                ("content-type", "application/json"),
                ("x-artifact-sha256", &empty_sha),
                ("x-pinned-watermark", "wm_7"),
            ]),
            body: b"{}".to_vec(),
        }),
        Err(ClientError::UnexpectedContentType(_))
    ));
    let mut missing_sha_asm = RangeAssembler::new();
    assert!(matches!(
        missing_sha_asm.push(&HttpResponse {
            status: 200,
            headers: headers_from(&[
                ("content-type", "application/pdf"),
                ("x-pinned-watermark", "wm_7"),
            ]),
            body: pdf_bytes.clone(),
        }),
        Err(ClientError::UnexpectedPayload(_))
    ));

    // 416 Range Not Satisfiable with bytes */<total>
    let mut r416_asm = RangeAssembler::new();
    let r416 = r416_asm.push(&HttpResponse {
        status: 416,
        headers: headers_from(&[
            ("content-type", "application/problem+json; charset=utf-8"),
            ("content-range", &format!("bytes */{total}")),
        ]),
        body: problem_json(
            416,
            "aifina.http.range_not_satisfiable",
            "Range Not Satisfiable",
            "Expected one satisfiable byte range",
        )?,
    })?;
    assert!(matches!(
        r416,
        ExportStep::RangeNotSatisfiable {
            total_length: Some(len),
            ..
        } if len == total as u64
    ));

    // Incomplete range assembly fails finalize().
    let mut gap_asm = RangeAssembler::new();
    let _ = gap_asm.push(&HttpResponse {
        status: 206,
        headers: headers_from(&[
            ("content-type", "application/pdf"),
            ("content-range", &format!("bytes 0-9/{total}")),
            ("x-artifact-sha256", &pdf_sha),
            ("x-pinned-watermark", "wm_7"),
        ]),
        body: pdf_bytes[..10].to_vec(),
    })?;
    assert!(matches!(
        gap_asm.finalize(),
        Err(ClientError::ExportIntegrity(_))
    ));
    Ok(())
}

#[test]
fn g23d_forbids_guessing_from_missing_openapi_content() -> TestResult {
    assert_eq!(BASELINE_OPENAPI_2XX_TOTAL, 118);
    assert_eq!(BASELINE_OPENAPI_2XX_MISSING_CONTENT, 111);
    assert_eq!(HEAD_OPENAPI_2XX_TOTAL, 151);
    assert_eq!(HEAD_OPENAPI_2XX_MISSING_CONTENT, 139);

    let rules = aifina_g23_content_rules();
    // All four G23a-G23c missing-content statuses must be classified as HandlerGap, never ProvenEmpty.
    for (op_id, status) in [
        ("ui_screen_get", 200u16),
        ("primary_doc_create", 201u16),
        ("pdf", 200u16),
        ("pdf", 206u16),
    ] {
        let rule = rules
            .iter()
            .find(|r| r.operation_id == op_id && r.status == status)
            .ok_or_else(|| format!("missing rule for {op_id} {status}"))?;
        assert!(matches!(
            rule.content_status,
            EmptyContentStatus::HandlerGap { .. }
        ));
        // Empty body on a HandlerGap MUST fail closed.
        let empty_resp = HttpResponse {
            status,
            headers: BTreeMap::new(),
            body: Vec::new(),
        };
        assert!(matches!(
            guard_content_response(rule, &empty_resp),
            Err(ClientError::UnexpectedPayload(_))
        ));
    }

    // Unproven route with no source MUST fail closed even on HTTP 200 and 204.
    for status in [200u16, 204u16] {
        let unknown = OperationContentRule {
            operation_id: "unproven_op",
            method: "POST",
            path: "/api/v1/unproven",
            status,
            content_status: EmptyContentStatus::UnknownNoSource,
        };
        let resp = HttpResponse {
            status,
            headers: BTreeMap::new(),
            body: Vec::new(),
        };
        assert!(matches!(
            guard_content_response(&unknown, &resp),
            Err(ClientError::EmptyContentUnproven { .. })
        ));
    }

    // Fixture-only ProvenEmpty accepts empty body and rejects unexpected non-empty body before DTO.
    let proven_empty = OperationContentRule {
        operation_id: "fixture_ack",
        method: "DELETE",
        path: "/api/v1/fixture/{id}",
        status: 204,
        content_status: EmptyContentStatus::ProvenEmpty {
            source_ref: "fixture-only (no empty 204 route exists in aifina-v1.openapi.json)",
        },
    };
    assert!(
        guard_content_response(
            &proven_empty,
            &HttpResponse {
                status: 204,
                headers: BTreeMap::new(),
                body: Vec::new(),
            },
        )
        .is_ok()
    );
    assert!(matches!(
        guard_content_response(
            &proven_empty,
            &HttpResponse {
                status: 204,
                headers: headers_from(&[("content-type", "application/json")]),
                body: br#"{"unexpected":true}"#.to_vec(),
            },
        ),
        Err(ClientError::UnexpectedNonEmptyBody { len: 19, .. })
    ));

    // Return check: documented ui_screen_get decoder still parses its handler-documented payload.
    let rule_screen = rules
        .iter()
        .find(|r| r.operation_id == "ui_screen_get")
        .ok_or("missing ui_screen_get rule")?;
    let documented = HttpResponse {
        status: 200,
        headers: headers_from(&[("content-type", "application/json; charset=utf-8")]),
        body: canonicalize_jcs_bytes(&screen_page(
            vec![draft_item(DOC_1, CMD_1, MONEY_CANARY_MINOR)],
            None,
            Some(1),
            Some(true),
            Some(false),
        ))?,
    };
    guard_content_response(rule_screen, &documented)?;
    assert!(matches!(
        decode_ui_screen_response(&documented)?,
        UiScreenOutcome::Page(_)
    ));
    Ok(())
}
