//! Integration tests for G39b (reproducible packing), G39c (staged rejection), and G39d
//! (resumable HTTP Range download & recovery) — Z331 and Z332.

use std::collections::BTreeSet;
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use aifina_sdk_client::{HTTP_MIDDLEWARE_ORDER, MONEY_CANARY_MINOR, SUPPORTED_API_VERSION};
use aifina_sdk_kit::downloader::{DownloadOutcome, ResumableDownloadRequest, download_and_install};
use aifina_sdk_kit::installer::{
    InstallOutcome, InstallerPolicy, read_active_pointer, read_install_ledger, stage_and_install,
    verify_directory_against_manifest,
};
use aifina_sdk_kit::manifest::{
    A2_KIT_RELEASE, AIFINA_SDK_OWNER, DEFAULT_TARGET_TRIPLE, KitComponent, KitProfileV1,
    PUBLIC_KIOTA_LOCK_PATH, PUBLIC_OPENAPI_GEN_CONFIG_PATH, PUBLIC_OPENAPI_PATH,
    PUBLIC_UNIFFI_TOML_PATH, SdkPackageInputPaths, build_external_signature_envelope, sha256_hex,
    verify_sdk_package_inputs,
};
use aifina_sdk_kit::packer::{
    compare_packed_artifacts, create_canonical_tar, extract_and_verify_canonical_tar,
    pack_a2_kit_from_repo, pack_explicit_files,
};

fn unique_temp_dir(label: &str) -> Result<PathBuf, Box<dyn std::error::Error>> {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "aifina-sdk-g39-{label}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .to_path_buf()
}

fn default_policy(publisher: &str) -> InstallerPolicy {
    let mut trusted = BTreeSet::new();
    trusted.insert(publisher.to_owned());
    InstallerPolicy {
        trusted_publishers: trusted,
        expected_product: AIFINA_SDK_OWNER.to_owned(),
        expected_sdk_release: A2_KIT_RELEASE.to_owned(),
        expected_target_triple: DEFAULT_TARGET_TRIPLE.to_owned(),
        expected_language: "rust".to_owned(),
    }
}

fn sample_profile(release: &str, target: &str) -> KitProfileV1 {
    KitProfileV1 {
        product: AIFINA_SDK_OWNER.to_owned(),
        sdk_release: release.to_owned(),
        previous_release: "A1".to_owned(),
        target_triple: target.to_owned(),
        language: "rust".to_owned(),
        erp_sdk_rev: "4f8a044b08d43077ac7f4514da4ce864873b2046".to_owned(),
        erp_sdk_crate_version: "0.2.0".to_owned(),
        erp_sdk_kit_label: "0.2.0-dev".to_owned(),
        consumer_baseline_rev: "455fb1e0a33e6ef9c99574444cbfaa47f9718092".to_owned(),
        rustc_version: "1.99.1".to_owned(),
        publish_allowed: false,
        license: "Apache-2.0".to_owned(),
        distribution_rights: "open_source_commit_and_archive_only".to_owned(),
    }
}

#[test]
fn g39b_exported_sdk_package_inputs_match_baseline_and_client()
-> Result<(), Box<dyn std::error::Error>> {
    let root = repo_root();
    let inputs = SdkPackageInputPaths {
        openapi: root.join(PUBLIC_OPENAPI_PATH),
        kiota_lock: root.join(PUBLIC_KIOTA_LOCK_PATH),
        openapi_gen_config: root.join(PUBLIC_OPENAPI_GEN_CONFIG_PATH),
        uniffi_toml: root.join(PUBLIC_UNIFFI_TOML_PATH),
    };
    let report = verify_sdk_package_inputs(&inputs)?;
    assert_eq!(
        report.openapi_sha256,
        "e2ba83cb7a2a93896bdddf09da84ab6506c11479edc20ba1231f1db07f4c8220"
    );
    assert_eq!(
        report.kiota_lock_sha256,
        "6b4551318cd24930aa4c5f879d92ce5ac56e0c7d7792090b300e4684ecbffe0a"
    );
    assert_eq!(
        report.openapi_gen_config_sha256,
        "49ff8ecc5f7dc3469a8ef551a97816806138b0abf63a5fb9de2515944658b4e2"
    );
    assert_eq!(
        report.uniffi_toml_sha256,
        "4e5f37a35a60ef7fd752ca7ec4b30dcf540c2620a67296c50978661d865fb777"
    );
    assert!(!report.kiota_description_hash_matches_openapi);
    assert_eq!(report.openapi_2xx_total, 118);
    assert_eq!(report.openapi_2xx_missing_content, 111);
    assert_eq!(report.money_canary, MONEY_CANARY_MINOR);
    assert!(report.client_middleware_order_matches);
    assert!(report.client_api_version_matches);
    assert_eq!(report.uniffi_sections.len(), 6);
    assert!(!report.generator_binaries_bundled);
    assert_eq!(
        report.details["kiota"]["apiVersionHeader"],
        SUPPORTED_API_VERSION
    );
    assert_eq!(
        report.details["kiota"]["middlewareOrder"],
        serde_json::json!(HTTP_MIDDLEWARE_ORDER)
    );

    // Negative: banned generator vendor and forbidden ms extension rejected.
    let tmp = unique_temp_dir("banned")?;
    let bad_ts = tmp.join("openapi-generator-config.json");
    let orig_ts = fs::read_to_string(&inputs.openapi_gen_config)?;
    let banned = ["speak", "easy"].concat();
    fs::write(&bad_ts, orig_ts.replace("typescript-fetch", &banned))?;
    let bad_inputs = SdkPackageInputPaths {
        openapi_gen_config: bad_ts,
        ..inputs.clone()
    };
    let err = verify_sdk_package_inputs(&bad_inputs)
        .err()
        .ok_or("expected banned vendor rejection")?;
    assert_eq!(err.code, "aifina.kit.banned_generator");
    let _ = fs::remove_dir_all(&tmp);
    Ok(())
}

#[test]
fn g39b_two_builds_produce_identical_payload_independent_of_signature()
-> Result<(), Box<dyn std::error::Error>> {
    let root = repo_root();
    let a = pack_a2_kit_from_repo(&root, "axioma-release-signer", "builder-a-sig", "1.99.1")?;
    let b = pack_a2_kit_from_repo(&root, "axioma-release-signer", "builder-b-sig", "1.99.1")?;

    let cmp = compare_packed_artifacts(&a, &b);
    assert!(cmp.entries_identical);
    assert!(cmp.payload_digest_identical);
    assert!(cmp.archive_bytes_identical);
    assert!(cmp.signature_labels_differ);
    assert_ne!(
        a.signature_envelope.signature_binding,
        b.signature_envelope.signature_binding
    );

    // Confirm tar extraction round-trips cleanly and no private refs or empty rights exist.
    let files = extract_and_verify_canonical_tar(&a.archive_bytes)?;
    assert_eq!(files.len(), a.manifest.entry_count);
    assert!(files.contains_key("sdk-package-report.json"));
    assert!(files.contains_key("contracts/upstream-g38/shared-index-v1.json"));
    assert!(files.contains_key(PUBLIC_OPENAPI_PATH));

    // Reversed input order produces identical bytes.
    let items_ab = vec![
        (
            "z/last.txt".to_owned(),
            KitComponent::Example,
            "Apache-2.0".to_owned(),
            "open_source_commit_and_archive_only".to_owned(),
            b"last".to_vec(),
        ),
        (
            "a/first.txt".to_owned(),
            KitComponent::Example,
            "Apache-2.0".to_owned(),
            "open_source_commit_and_archive_only".to_owned(),
            b"first".to_vec(),
        ),
    ];
    let mut items_ba = items_ab.clone();
    items_ba.reverse();
    let p_ab = pack_explicit_files(
        "test-v1",
        sample_profile("A2", DEFAULT_TARGET_TRIPLE),
        items_ab,
        "pub",
        "sig-1",
        vec![],
    )?;
    let p_ba = pack_explicit_files(
        "test-v1",
        sample_profile("A2", DEFAULT_TARGET_TRIPLE),
        items_ba,
        "pub",
        "sig-2",
        vec![],
    )?;
    assert_eq!(p_ab.archive_bytes, p_ba.archive_bytes);
    assert_eq!(
        p_ab.manifest.payload_digest_sha256,
        p_ba.manifest.payload_digest_sha256
    );

    // Reject private URLs, traversal, and empty distribution rights.
    let priv_err = pack_explicit_files(
        "test-v1",
        sample_profile("A2", DEFAULT_TARGET_TRIPLE),
        vec![(
            "examples/bad.json".to_owned(),
            KitComponent::Example,
            "Apache-2.0".to_owned(),
            "open_source_commit_and_archive_only".to_owned(),
            format!(r#"{{"url":"http://{}/x"}}"#, ["127.0", ".0.1"].concat()).into_bytes(),
        )],
        "pub",
        "sig",
        vec![],
    )
    .err()
    .ok_or("expected private reference rejection")?;
    assert_eq!(priv_err.code, "aifina.kit.private_reference_forbidden");

    let rights_err = pack_explicit_files(
        "test-v1",
        sample_profile("A2", DEFAULT_TARGET_TRIPLE),
        vec![(
            "examples/ok.json".to_owned(),
            KitComponent::Example,
            "Apache-2.0".to_owned(),
            "   ".to_owned(),
            b"{}".to_vec(),
        )],
        "pub",
        "sig",
        vec![],
    )
    .err()
    .ok_or("expected empty distribution rights rejection")?;
    assert_eq!(rights_err.code, "aifina.kit.empty_distribution_rights");

    let trav_err = create_canonical_tar(&[("../escape.txt".to_owned(), b"x".to_vec())])
        .err()
        .ok_or("expected path traversal rejection")?;
    assert_eq!(trav_err.code, "aifina.kit.path_traversal");
    Ok(())
}

#[test]
fn g39c_staged_installer_rejects_defects_without_touching_active_version()
-> Result<(), Box<dyn std::error::Error>> {
    let state_dir = unique_temp_dir("installer")?;
    let policy = default_policy("axioma-release-signer");

    // 1. Install a valid prior active version (A2-0.0.9).
    let prior = pack_explicit_files(
        "aifina-sdk-A2-0.0.9",
        sample_profile("A2", DEFAULT_TARGET_TRIPLE),
        vec![(
            "examples/sales-order-valid.json".to_owned(),
            KitComponent::Example,
            "Apache-2.0".to_owned(),
            "open_source_commit_and_archive_only".to_owned(),
            br#"{"version":"prior"}"#.to_vec(),
        )],
        "axioma-release-signer",
        "sig-prior",
        vec![],
    )?;
    let prior_out = stage_and_install(
        &state_dir,
        &prior.archive_bytes,
        &prior.manifest_bytes,
        &prior.signature_envelope,
        &policy,
    )?;
    let prior_ptr = match prior_out {
        InstallOutcome::Installed(p) => p,
        InstallOutcome::AlreadyInstalled(_) => return Err("expected fresh prior install".into()),
    };
    assert_eq!(read_install_ledger(&state_dir)?.install_count, 1);

    // 2. Pack complete candidate A2-0.1.0 from repo.
    let root = repo_root();
    let candidate = pack_a2_kit_from_repo(&root, "axioma-release-signer", "sig-cand", "1.99.1")?;
    let orig_files = extract_and_verify_canonical_tar(&candidate.archive_bytes)?;

    // 3. Defect A: remove a package source file (transitive/core crate entry).
    let missing_path = "crates/aifina-sdk-contracts/src/sales_order.rs";
    let missing_tar = create_canonical_tar(
        &orig_files
            .iter()
            .filter(|(k, _)| k.as_str() != missing_path)
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect::<Vec<_>>(),
    )?;
    let err_missing = stage_and_install(
        &state_dir,
        &missing_tar,
        &candidate.manifest_bytes,
        &candidate.signature_envelope,
        &policy,
    )
    .err()
    .ok_or("expected missing entry rejection")?;
    assert_eq!(err_missing.code, "aifina.kit.missing_archive_entry");
    assert_eq!(err_missing.path, missing_path);
    assert_eq!(err_missing.owner, AIFINA_SDK_OWNER);
    assert!(!err_missing.recovery_path.is_empty());
    assert_eq!(read_active_pointer(&state_dir)?, Some(prior_ptr.clone()));

    // 4. Defect B: flip one byte in example JSON.
    let example_path = "examples/sales-order-valid.json";
    let tampered_tar = create_canonical_tar(
        &orig_files
            .iter()
            .map(|(k, v)| {
                let mut data = v.clone();
                if k == example_path {
                    data[0] ^= 0x01;
                }
                (k.clone(), data)
            })
            .collect::<Vec<_>>(),
    )?;
    let err_tampered = stage_and_install(
        &state_dir,
        &tampered_tar,
        &candidate.manifest_bytes,
        &candidate.signature_envelope,
        &policy,
    )
    .err()
    .ok_or("expected tampered example rejection")?;
    assert_eq!(err_tampered.code, "aifina.kit.entry_digest_mismatch");
    assert_eq!(err_tampered.path, example_path);
    assert_eq!(err_tampered.owner, AIFINA_SDK_OWNER);
    assert_eq!(read_active_pointer(&state_dir)?, Some(prior_ptr.clone()));

    // 5. Defect C: incompatible profile (wrong target triple).
    let bad_profile_art = pack_explicit_files(
        "aifina-sdk-A2-bad-profile",
        sample_profile("A2", "aarch64-apple-darwin"),
        vec![(
            "examples/sales-order-valid.json".to_owned(),
            KitComponent::Example,
            "Apache-2.0".to_owned(),
            "open_source_commit_and_archive_only".to_owned(),
            b"{}".to_vec(),
        )],
        "axioma-release-signer",
        "sig-bad-profile",
        vec![],
    )?;
    let err_prof = stage_and_install(
        &state_dir,
        &bad_profile_art.archive_bytes,
        &bad_profile_art.manifest_bytes,
        &bad_profile_art.signature_envelope,
        &policy,
    )
    .err()
    .ok_or("expected incompatible profile rejection")?;
    assert_eq!(err_prof.code, "aifina.kit.incompatible_profile");
    assert_eq!(read_active_pointer(&state_dir)?, Some(prior_ptr.clone()));

    // 6. Defect D: untrusted publisher.
    let mut bad_pub_env = candidate.signature_envelope.clone();
    bad_pub_env.publisher_id = "evil-publisher".to_owned();
    let err_pub = stage_and_install(
        &state_dir,
        &candidate.archive_bytes,
        &candidate.manifest_bytes,
        &bad_pub_env,
        &policy,
    )
    .err()
    .ok_or("expected untrusted publisher rejection")?;
    assert_eq!(err_pub.code, "aifina.kit.untrusted_publisher");
    assert_eq!(read_active_pointer(&state_dir)?, Some(prior_ptr.clone()));

    // 7. Defect E: same version with different payload digest rejected.
    let conflict = pack_explicit_files(
        "aifina-sdk-A2-0.0.9",
        sample_profile("A2", DEFAULT_TARGET_TRIPLE),
        vec![(
            "examples/sales-order-valid.json".to_owned(),
            KitComponent::Example,
            "Apache-2.0".to_owned(),
            "open_source_commit_and_archive_only".to_owned(),
            br#"{"version":"tampered"}"#.to_vec(),
        )],
        "axioma-release-signer",
        "sig-conflict",
        vec![],
    )?;
    let err_conflict = stage_and_install(
        &state_dir,
        &conflict.archive_bytes,
        &conflict.manifest_bytes,
        &conflict.signature_envelope,
        &policy,
    )
    .err()
    .ok_or("expected same-version conflict")?;
    assert_eq!(
        err_conflict.code,
        "aifina.kit.same_version_different_content"
    );
    assert_eq!(read_active_pointer(&state_dir)?, Some(prior_ptr.clone()));
    assert_eq!(read_install_ledger(&state_dir)?.install_count, 1);

    // Confirm prior installed files are completely intact.
    verify_directory_against_manifest(
        &state_dir.join("versions").join(&prior_ptr.active_slot),
        &prior.manifest,
    )?;

    // 8. Restore complete candidate and install atomically; retry is idempotent.
    let ok_out = stage_and_install(
        &state_dir,
        &candidate.archive_bytes,
        &candidate.manifest_bytes,
        &candidate.signature_envelope,
        &policy,
    )?;
    let active = match ok_out {
        InstallOutcome::Installed(p) => p,
        InstallOutcome::AlreadyInstalled(_) => return Err("expected fresh A2 install".into()),
    };
    assert_eq!(
        active.previous_version.as_deref(),
        Some("aifina-sdk-A2-0.0.9")
    );
    assert_eq!(read_install_ledger(&state_dir)?.install_count, 2);

    let retry = stage_and_install(
        &state_dir,
        &candidate.archive_bytes,
        &candidate.manifest_bytes,
        &candidate.signature_envelope,
        &policy,
    )?;
    assert_eq!(retry, InstallOutcome::AlreadyInstalled(active));
    assert_eq!(read_install_ledger(&state_dir)?.install_count, 2);

    let _ = fs::remove_dir_all(&state_dir);
    Ok(())
}

#[test]
fn g39d_resumable_download_rejects_mixed_version_and_recovers_after_switch()
-> Result<(), Box<dyn std::error::Error>> {
    let state_dir = unique_temp_dir("download")?;
    let policy = default_policy("axioma-release-signer");
    let root = repo_root();
    let candidate = pack_a2_kit_from_repo(&root, "axioma-release-signer", "sig-dl", "1.99.1")?;
    let payload = candidate.archive_bytes.clone();
    let total_len = payload.len();
    let split = total_len / 2;
    let payload_sha = candidate.manifest.payload_digest_sha256.clone();
    let kit_ver = candidate.manifest.kit_version.clone();

    // Start a real loopback HTTP/1.1 Range server scripting:
    // req 1: 200 OK truncated at `split` bytes (simulate dropped connection)
    // req 2: 206 Partial Content with WRONG X-Kit-Version (mixed-version attack)
    // req 3: 200 OK truncated at `split` bytes (fresh restart after partial discarded)
    // req 4: 206 Partial Content serving exact remaining tail [split..total_len]
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let addr = listener.local_addr()?;
    let url = format!("http://{addr}/kits/aifina-sdk-a2.tar");
    let step = Arc::new(AtomicUsize::new(0));
    let server_step = Arc::clone(&step);
    let server_payload = payload.clone();
    let server_sha = payload_sha.clone();
    let server_ver = kit_ver.clone();

    let server = thread::spawn(move || {
        for stream_res in listener.incoming().take(4) {
            let Ok(mut stream) = stream_res else { break };
            let mut req_buf = [0u8; 4096];
            let n = stream.read(&mut req_buf).unwrap_or(0);
            let req_text = String::from_utf8_lossy(&req_buf[..n]);
            let req_no = server_step.fetch_add(1, Ordering::SeqCst);
            let range_start = req_text
                .lines()
                .find(|l| l.to_ascii_lowercase().starts_with("range:"))
                .and_then(|l| l.split("bytes=").nth(1))
                .and_then(|r| r.split('-').next())
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(0);

            match req_no {
                0 | 2 => {
                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {total_len}\r\nETag: \"v1-{}\"\r\nX-Kit-Version: {server_ver}\r\nX-Kit-Digest: {server_sha}\r\nConnection: close\r\n\r\n",
                        &server_sha[..8]
                    );
                    let _ = stream.write_all(hdr.as_bytes());
                    let _ = stream.write_all(&server_payload[..split]);
                }
                1 => {
                    // Mixed-version continuation injected on the channel!
                    let end = total_len - 1;
                    let tail = &server_payload[range_start..];
                    let hdr = format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {range_start}-{end}/{total_len}\r\nContent-Length: {}\r\nETag: \"wrong-etag\"\r\nX-Kit-Version: aifina-sdk-A2-MIXED\r\nX-Kit-Digest: {}\r\nConnection: close\r\n\r\n",
                        tail.len(),
                        sha256_hex(b"other-version")
                    );
                    let _ = stream.write_all(hdr.as_bytes());
                    let _ = stream.write_all(tail);
                }
                _ => {
                    let end = total_len - 1;
                    let tail = &server_payload[range_start..];
                    let hdr = format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {range_start}-{end}/{total_len}\r\nContent-Length: {}\r\nETag: \"v1-{}\"\r\nX-Kit-Version: {server_ver}\r\nX-Kit-Digest: {server_sha}\r\nConnection: close\r\n\r\n",
                        tail.len(),
                        &server_sha[..8]
                    );
                    let _ = stream.write_all(hdr.as_bytes());
                    let _ = stream.write_all(tail);
                }
            }
            let _ = stream.flush();
        }
    });

    let req = ResumableDownloadRequest {
        url: &url,
        state_dir: &state_dir,
        expected_version: &kit_ver,
        expected_size: total_len as u64,
        expected_payload_sha256: &payload_sha,
        manifest_bytes: &candidate.manifest_bytes,
        envelope: &candidate.signature_envelope,
        policy: &policy,
    };

    // Attempt 1: interrupted mid-stream -> state persisted, active.json absent.
    let out1 = download_and_install(&req)?;
    assert_eq!(
        out1,
        DownloadOutcome::Interrupted {
            bytes_received: split as u64,
            expected_size: total_len as u64,
        }
    );
    assert!(read_active_pointer(&state_dir)?.is_none());
    assert!(state_dir.join("download.meta.json").is_file());

    // Attempt 2: mixed-version continuation rejected, partial discarded, active.json still absent.
    let err2 = download_and_install(&req)
        .err()
        .ok_or("expected mixed-version rejection")?;
    assert_eq!(err2.code, "aifina.kit.mixed_version_rejected");
    assert!(!state_dir.join("candidate.tar.part").exists());
    assert!(read_active_pointer(&state_dir)?.is_none());

    // Attempt 3: clean restart from 0, interrupted at `split`.
    let out3 = download_and_install(&req)?;
    assert_eq!(
        out3,
        DownloadOutcome::Interrupted {
            bytes_received: split as u64,
            expected_size: total_len as u64,
        }
    );

    // Attempt 4: clean Range continuation -> verifies complete SHA-256 -> atomic install.
    let out4 = download_and_install(&req)?;
    let installed_ptr = match out4 {
        DownloadOutcome::Installed {
            pointer,
            resumed_from_offset,
            restarted_from_zero,
        } => {
            assert_eq!(resumed_from_offset, split as u64);
            assert!(!restarted_from_zero);
            pointer
        }
        other => return Err(format!("expected Installed, got {other:?}").into()),
    };
    assert_eq!(read_install_ledger(&state_dir)?.install_count, 1);
    let _ = server.join();

    // Attempt 5 (Z332 lost response after switch): even with server stopped, retry reads
    // active.json and returns RecoveredAlreadyActive with install_count still 1.
    let out5 = download_and_install(&req)?;
    assert_eq!(out5, DownloadOutcome::RecoveredAlreadyActive(installed_ptr));
    assert_eq!(read_install_ledger(&state_dir)?.install_count, 1);

    // Corrupted partial restart check (separate state dir & 1-shot 200 OK server).
    let state_dir_corrupt = unique_temp_dir("download-corrupt")?;
    let listener2 = TcpListener::bind("127.0.0.1:0")?;
    let addr2 = listener2.local_addr()?;
    let url2 = format!("http://{addr2}/kits/aifina-sdk-a2.tar");
    let srv2_payload = payload.clone();
    let srv2_sha = payload_sha.clone();
    let srv2_ver = kit_ver.clone();
    let srv2 = thread::spawn(move || {
        if let Ok((mut s, _)) = listener2.accept() {
            let mut b = [0u8; 2048];
            let _ = s.read(&mut b);
            let hdr = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {total_len}\r\nETag: \"v1-{}\"\r\nX-Kit-Version: {srv2_ver}\r\nX-Kit-Digest: {srv2_sha}\r\nConnection: close\r\n\r\n",
                &srv2_sha[..8]
            );
            let _ = s.write_all(hdr.as_bytes());
            let _ = s.write_all(&srv2_payload);
            let _ = s.flush();
        }
    });
    // Seed a corrupted partial file & matching metadata length.
    let bad_part = b"corrupted-partial-bytes".to_vec();
    fs::write(state_dir_corrupt.join("candidate.tar.part"), &bad_part)?;
    let stale_state = serde_json::json!({
        "url": url2,
        "expectedVersion": kit_ver,
        "expectedSize": total_len,
        "expectedPayloadSha256": payload_sha,
        "expectedManifestSha256": sha256_hex(&candidate.manifest_bytes),
        "expectedEtag": null,
        "bytesReceived": bad_part.len(),
        "partSha256": sha256_hex(b"different-expected-hash"),
    });
    fs::write(
        state_dir_corrupt.join("download.meta.json"),
        serde_json::to_vec(&stale_state)?,
    )?;
    let env2 = build_external_signature_envelope(
        "axioma-release-signer",
        "sig-dl",
        &candidate.manifest_bytes,
        &payload_sha,
    );
    let req2 = ResumableDownloadRequest {
        url: &url2,
        state_dir: &state_dir_corrupt,
        expected_version: &kit_ver,
        expected_size: total_len as u64,
        expected_payload_sha256: &payload_sha,
        manifest_bytes: &candidate.manifest_bytes,
        envelope: &env2,
        policy: &policy,
    };
    let out_corrupt = download_and_install(&req2)?;
    match out_corrupt {
        DownloadOutcome::Installed {
            resumed_from_offset,
            restarted_from_zero,
            ..
        } => {
            assert_eq!(resumed_from_offset, 0);
            assert!(restarted_from_zero);
        }
        other => return Err(format!("expected restart+install, got {other:?}").into()),
    }
    let _ = srv2.join();

    let _ = fs::remove_dir_all(&state_dir);
    let _ = fs::remove_dir_all(&state_dir_corrupt);
    Ok(())
}
