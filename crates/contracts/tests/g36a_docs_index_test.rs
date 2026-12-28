//! Integration tests for G36a docs index, source verification, Z329 rejections, and rollback.

use std::collections::BTreeMap;

use aifina_sdk_contracts::{
    COMPATIBLE_A2_RU_ORDER_URI, DocsIndexError, DocsIndexSnapshot, ENT_ORDER_SAVE_ABILITY,
    ENT_ORDER_SAVE_COMMAND, canonical_docs_snapshot_sha256, extract_verified_snippet,
    publish_docs_candidate, search_docs_entries, sha256_hex,
};

const DOCS_INDEX_JSON: &str = include_str!("../../../contracts/aifina-a2-docs-index-v1.json");
const SALES_ORDER_CONTRACT_JSON: &str =
    include_str!("../../../contracts/sales-order-v1.contract.json");
const DOC_A1_RU: &str = include_str!("../../../docs/aifina/A1/ru/ent-order-save.md");
const DOC_A2_RU: &str = include_str!("../../../docs/aifina/A2/ru/ent-order-save.md");
const DOC_A2_EN: &str = include_str!("../../../docs/aifina/A2/en/ent-order-save.md");

fn load_snapshot() -> Result<DocsIndexSnapshot, Box<dyn std::error::Error>> {
    Ok(serde_json::from_str(DOCS_INDEX_JSON)?)
}

fn article_digests() -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    map.insert(
        "docs/aifina/A1/ru/ent-order-save.md".to_owned(),
        sha256_hex(DOC_A1_RU.as_bytes()),
    );
    map.insert(
        "docs/aifina/A2/ru/ent-order-save.md".to_owned(),
        sha256_hex(DOC_A2_RU.as_bytes()),
    );
    map.insert(
        "docs/aifina/A2/en/ent-order-save.md".to_owned(),
        sha256_hex(DOC_A2_EN.as_bytes()),
    );
    map
}

#[test]
fn a2_docs_index_matches_articles_schema_and_workflow() -> Result<(), Box<dyn std::error::Error>> {
    let snapshot = load_snapshot()?;
    let schema_sha = sha256_hex(SALES_ORDER_CONTRACT_JSON.as_bytes());
    let digests = article_digests();

    assert_eq!(snapshot.index_schema_version, 1);
    assert_eq!(snapshot.sdk_release, "A2");
    assert!(!snapshot.publish_allowed);
    assert_eq!(snapshot.entries.len(), 3);

    // Every entry matches its real markdown file digest, schema digest, and has no HTTP route.
    for entry in &snapshot.entries {
        let expected_article = digests
            .get(&entry.article.path)
            .ok_or("missing embedded doc file")?;
        assert_eq!(&entry.article.content_sha256, expected_article);
        assert_eq!(entry.schema_ref.sha256, schema_sha);
        assert_eq!(entry.operation_key, ENT_ORDER_SAVE_COMMAND);
        assert_eq!(entry.required_ability, ENT_ORDER_SAVE_ABILITY);
        assert!(entry.http_binding.is_none());
        assert!(entry.http_na_reason.is_some());
    }

    // "Заказ → добавить поле" links ability, slots, sample П v4, CLI profile, and limitations.
    let wf = &snapshot.order_add_field_workflow;
    assert_eq!(wf.required_ability, ENT_ORDER_SAVE_ABILITY);
    assert!(
        wf.confirmed_slots
            .iter()
            .any(|s| s == "doc.sales_invoice.header.right")
    );
    assert_eq!(wf.fallback_slot, "doc.common.extra_attributes");
    assert!(
        wf.forbidden_third_party_slots
            .iter()
            .any(|s| s == "nav.sidebar.after")
    );
    assert_eq!(wf.sample_p.original_label, "Куратор");
    assert_eq!(wf.sample_p.fixed_label, "Куратор заказа");
    assert_eq!(wf.sample_p.sample_value, "Анна");
    assert_eq!(
        wf.conditional_examples.http_client_g23,
        "clients/aifina-sdk-client"
    );
    assert_eq!(
        wf.conditional_examples.flutter_window_g24,
        "examples/flutter-grid"
    );
    assert_eq!(wf.conditional_examples.vue_window_g25, "examples/vue-grid");
    assert!(wf.placement_limitations.len() >= 5);

    // Z329 search on A2 finds "Куратор" and ent.order.save without falling back to A1 or latest.
    let ru_curator = search_docs_entries(&snapshot, "A2", "ru", "Куратор");
    assert_eq!(ru_curator.len(), 1);
    assert_eq!(
        ru_curator[0].article.canonical_uri,
        COMPATIBLE_A2_RU_ORDER_URI
    );

    let a1_search = search_docs_entries(&snapshot, "A1", "ru", "ent.order.save");
    assert_eq!(a1_search.len(), 1);
    assert_eq!(a1_search[0].sdk_release, "A1");
    assert!(search_docs_entries(&snapshot, "A2", "ru", "nonexistent-op").is_empty());

    // Self-publish succeeds cleanly and produces deterministic JCS SHA-256.
    let first = publish_docs_candidate(&snapshot, &snapshot, &schema_sha, &digests)
        .map_err(|rej| rej.error.to_string())?;
    let second = publish_docs_candidate(&snapshot, &snapshot, &schema_sha, &digests)
        .map_err(|rej| rej.error.to_string())?;
    assert_eq!(
        canonical_docs_snapshot_sha256(&first)?,
        canonical_docs_snapshot_sha256(&second)?
    );
    Ok(())
}

#[test]
fn verified_snippet_extraction_enforces_full_and_slice_digests() {
    let synthetic = "line1\nline2\nline3\nline4\n";
    let full_sha = sha256_hex(synthetic.as_bytes());
    let frag_sha = sha256_hex("line2\nline3\n".as_bytes());

    let ok = extract_verified_snippet(synthetic, 2, 3, &full_sha, &frag_sha);
    assert_eq!(ok.ok().as_deref(), Some("line2\nline3\n"));

    let bad_full = extract_verified_snippet(synthetic, 2, 3, "0000", &frag_sha);
    assert!(matches!(
        bad_full,
        Err(DocsIndexError::ArchiveDigestMismatch { .. })
    ));

    let bad_frag = extract_verified_snippet(synthetic, 2, 3, &full_sha, "0000");
    assert!(matches!(
        bad_frag,
        Err(DocsIndexError::FragmentDigestMismatch { .. })
    ));

    let bad_range = extract_verified_snippet(synthetic, 3, 2, &full_sha, &frag_sha);
    assert!(matches!(
        bad_range,
        Err(DocsIndexError::InvalidLineRange { .. })
    ));
}

fn expect_rejected(
    res: Result<
        aifina_sdk_contracts::DocsIndexSnapshot,
        Box<aifina_sdk_contracts::DocsIndexPublishRejection>,
    >,
    label: &str,
) -> Result<Box<aifina_sdk_contracts::DocsIndexPublishRejection>, Box<dyn std::error::Error>> {
    match res {
        Err(rej) => Ok(rej),
        Ok(_) => Err(format!("expected rejection: {label}").into()),
    }
}

#[test]
fn same_name_version_drift_main_ref_and_broken_schema_block_publish_and_rollback()
-> Result<(), Box<dyn std::error::Error>> {
    let active = load_snapshot()?;
    let schema_sha = sha256_hex(SALES_ORDER_CONTRACT_JSON.as_bytes());
    let digests = article_digests();
    let active_digest = canonical_docs_snapshot_sha256(&active)?;

    // 1. Same-named example from next release (A3).
    let mut next_release = active.clone();
    next_release.sdk_release = "A3".to_owned();
    let err = expect_rejected(
        publish_docs_candidate(&active, &next_release, &schema_sha, &digests),
        "A3 candidate must be rejected",
    )?;
    assert!(matches!(
        err.error,
        DocsIndexError::SameNameVersionMismatch {
            axis: "sdkRelease",
            ..
        }
    ));
    assert_eq!(err.compatible_example_uri, COMPATIBLE_A2_RU_ORDER_URI);
    assert_eq!(
        canonical_docs_snapshot_sha256(&err.retained_snapshot)?,
        active_digest
    );

    // 2. Same-named example substituted from later revision 8b2edf272de9 under A2 label.
    let mut substituted = active.clone();
    substituted.entries[1].example_ref.git_rev =
        "8b2edf272de93e4842d7d62b0f53f886712e3d3e".to_owned();
    let err = expect_rejected(
        publish_docs_candidate(&active, &substituted, &schema_sha, &digests),
        "substituted revision must be rejected",
    )?;
    assert!(matches!(
        err.error,
        DocsIndexError::SameNameVersionMismatch {
            axis: "exampleRef.gitRev",
            ..
        }
    ));
    assert_eq!(
        err.error.compatible_example(),
        Some(COMPATIBLE_A2_RU_ORDER_URI)
    );
    assert_eq!(
        canonical_docs_snapshot_sha256(&err.retained_snapshot)?,
        active_digest
    );

    // 3. Mutable `main` reference forbidden.
    let mut main_drift = active.clone();
    main_drift.entries[1].source_ref =
        "git+https://github.com/axiomasoft/aifina.git?rev=main".to_owned();
    let err = expect_rejected(
        publish_docs_candidate(&active, &main_drift, &schema_sha, &digests),
        "main ref must be rejected",
    )?;
    assert!(matches!(
        err.error,
        DocsIndexError::MainBranchDriftForbidden { .. }
    ));
    assert_eq!(
        canonical_docs_snapshot_sha256(&err.retained_snapshot)?,
        active_digest
    );

    // 4. Broken schema link.
    let mut broken_schema = active.clone();
    broken_schema.entries[1].schema_ref.sha256 =
        "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff".to_owned();
    let err = expect_rejected(
        publish_docs_candidate(&active, &broken_schema, &schema_sha, &digests),
        "broken schema link must be rejected",
    )?;
    assert!(matches!(err.error, DocsIndexError::BrokenSchemaLink { .. }));
    assert_eq!(
        canonical_docs_snapshot_sha256(&err.retained_snapshot)?,
        active_digest
    );

    // 5. Invented HTTP binding on command ent.order.save.
    let mut invented_http = active.clone();
    invented_http.entries[1].http_binding = Some("POST /api/v1/ent/order/save".to_owned());
    let err = expect_rejected(
        publish_docs_candidate(&active, &invented_http, &schema_sha, &digests),
        "invented HTTP binding must be rejected",
    )?;
    assert!(matches!(
        err.error,
        DocsIndexError::InventedHttpBinding { .. }
    ));

    // 6. Duplicate 7-tuple entry collision.
    let mut dup = active.clone();
    let cloned = dup.entries[1].clone();
    dup.entries.push(cloned);
    let err = expect_rejected(
        publish_docs_candidate(&active, &dup, &schema_sha, &digests),
        "duplicate entry must be rejected",
    )?;
    assert!(matches!(err.error, DocsIndexError::AmbiguousEntry { .. }));

    // 7. Disallowed publishAllowed=true.
    let mut pub_true = active.clone();
    pub_true.publish_allowed = true;
    let err = expect_rejected(
        publish_docs_candidate(&active, &pub_true, &schema_sha, &digests),
        "publishAllowed=true must be rejected",
    )?;
    assert!(matches!(err.error, DocsIndexError::PublishForbidden));

    // 8. Recovery: restore clean archive and verify byte-identical canonical snapshot digest.
    let restored = publish_docs_candidate(&err.retained_snapshot, &active, &schema_sha, &digests)
        .map_err(|rej| rej.error.to_string())?;
    assert_eq!(canonical_docs_snapshot_sha256(&restored)?, active_digest);
    Ok(())
}
