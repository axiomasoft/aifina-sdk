//! Contract, boundary, compatibility-pair, and legacy-reader equivalence tests for G20a.

use aifina_sdk_contracts::{
    BASE_TYPE_OWNER, BusinessDate, CONSUMER_BASELINE_REV, CONTRACT_OWNER, CompatibilityDecision,
    CompatibilityPair, ECONOMIC_DATE_DESCRIPTOR, MAX_SALES_ORDER_LINES, QtyMicro, QtyScaled11,
    SALES_ORDER_CONTRACT_DESCRIPTOR, SALES_ORDER_CONTRACT_VERSION, SalesOrderDraftDto,
    SalesOrderLineDto, UPSTREAM_ERP_SDK_CRATE_VERSION, UPSTREAM_ERP_SDK_REV,
    evaluate_compatibility_pair, exact_qty_micro, validate_economic_date,
};
use serde::Deserialize;
use serde_json::{Value, json};

const VALID_ORDER_JSON: &str = include_str!("../../../examples/sales-order-valid.json");
const INVALID_DATE_TYPE_JSON: &str =
    include_str!("../../../examples/sales-order-invalid-date-type.json");
const INVALID_TZ_SHIFT_JSON: &str =
    include_str!("../../../examples/sales-order-invalid-tz-shift.json");
const CONTRACT_JSON: &str = include_str!("../../../contracts/sales-order-v1.contract.json");

fn base_order_value() -> Value {
    json!({
        "id": "ord_01J00000000000000000000001",
        "stageId": "csg_01J00000000000000000000001",
        "economicDate": "2026-06-14",
        "expectedRevision": 0,
        "release": false,
        "lines": [
            {
                "itemId": "sku_01J00000000000000000000001",
                "quantity": "1250000000000"
            }
        ]
    })
}

#[test]
fn valid_order_fixture_roundtrips_without_timezone_shift() -> Result<(), Box<dyn std::error::Error>>
{
    let validated = SalesOrderDraftDto::parse_json(VALID_ORDER_JSON)?;
    assert_eq!(validated.economic_date_canonical, "2026-06-14");
    assert_eq!(validated.dto.economic_date.to_string(), "2026-06-14");

    // Same calendar date after UTC midnight roundtrip (no local TZ shift).
    let midnight_ms = validated.dto.economic_date.to_utc_midnight_ms()?;
    assert_eq!(
        BusinessDate::from_utc_ms(midnight_ms)?,
        validated.dto.economic_date
    );

    // Exact micro quantity: 12.5 * 10^11 / 10^5 = 12_500_000 (12.5 * 10^6).
    assert_eq!(
        validated
            .item_qty_micro
            .get("sku_01J00000000000000000000001"),
        Some(&QtyMicro(12_500_000))
    );

    // Legacy Enterprise import path (`orders.rs:49`: `BusinessDate::deserialize(&v["economicDate"])`).
    let raw: Value = serde_json::from_str(VALID_ORDER_JSON)?;
    let legacy_date = BusinessDate::deserialize(&raw["economicDate"])?;
    assert_eq!(legacy_date, validated.dto.economic_date);

    // Wire roundtrip preserves canonical string format for both date and quantity.
    let reserialized = serde_json::to_string(&validated.dto)?;
    let reparsed = SalesOrderDraftDto::parse_json(&reserialized)?;
    assert_eq!(reparsed, validated);
    Ok(())
}

#[test]
fn invalid_date_types_and_timezone_suffixes_are_rejected() {
    assert!(SalesOrderDraftDto::parse_json(INVALID_DATE_TYPE_JSON).is_err());
    assert!(SalesOrderDraftDto::parse_json(INVALID_TZ_SHIFT_JSON).is_err());

    let bad_dates = [
        json!(20260614),
        json!(true),
        json!(null),
        json!("2026-6-14"),
        json!("2026-06-14T00:00:00Z"),
        json!("2026-06-14T00:00:00+03:00"),
        json!("2026-06-14 00:00:00"),
        json!("2023-02-29"),
        json!("1899-12-31"),
        json!("3000-01-01"),
    ];
    for bad in bad_dates {
        let mut order = base_order_value();
        order["economicDate"] = bad.clone();
        let raw = order.to_string();
        assert!(
            SalesOrderDraftDto::parse_json(&raw).is_err(),
            "expected economicDate={bad} to be rejected"
        );
    }

    // Legacy `orders.rs:49` path also rejects wrong type on the same fixture.
    let invalid_raw: Result<Value, _> = serde_json::from_str(INVALID_DATE_TYPE_JSON);
    if let Ok(v) = invalid_raw {
        assert!(BusinessDate::deserialize(&v["economicDate"]).is_err());
    }
}

#[test]
fn economic_date_boundaries_match_enterprise_range() -> Result<(), Box<dyn std::error::Error>> {
    assert!(validate_economic_date(BusinessDate::parse("1900-01-01")?).is_ok());
    assert!(validate_economic_date(BusinessDate::parse("2999-12-31")?).is_ok());
    assert!(validate_economic_date(BusinessDate::parse("2024-02-29")?).is_ok());
    assert!(validate_economic_date(BusinessDate::parse("1899-12-31")?).is_err());
    assert!(validate_economic_date(BusinessDate::parse("3000-01-01")?).is_err());
    Ok(())
}

#[test]
fn quantity_prefix_revision_and_line_constraints_enforced() -> Result<(), Box<dyn std::error::Error>>
{
    assert_eq!(exact_qty_micro(QtyScaled11(100_000))?, QtyMicro(1));
    assert!(exact_qty_micro(QtyScaled11(100_001)).is_err());

    // Numeric quantity (instead of decimal string) must fail.
    let mut numeric_qty = base_order_value();
    numeric_qty["lines"][0]["quantity"] = json!(100000);
    assert!(SalesOrderDraftDto::parse_json(&numeric_qty.to_string()).is_err());

    // Zero and negative quantities fail `qty_micro > 0`.
    for bad_qty in ["0", "-100000"] {
        let mut order = base_order_value();
        order["lines"][0]["quantity"] = json!(bad_qty);
        assert!(SalesOrderDraftDto::parse_json(&order.to_string()).is_err());
    }

    // Wrong ULID prefixes fail.
    let mut bad_id = base_order_value();
    bad_id["id"] = json!("doc_01J00000000000000000000001");
    assert!(SalesOrderDraftDto::parse_json(&bad_id.to_string()).is_err());

    let mut bad_stage = base_order_value();
    bad_stage["stageId"] = json!("ord_01J00000000000000000000001");
    assert!(SalesOrderDraftDto::parse_json(&bad_stage.to_string()).is_err());

    let mut bad_item = base_order_value();
    bad_item["lines"][0]["itemId"] = json!("doc_01J00000000000000000000001");
    assert!(SalesOrderDraftDto::parse_json(&bad_item.to_string()).is_err());

    // Negative revision fails.
    let mut bad_rev = base_order_value();
    bad_rev["expectedRevision"] = json!(-1);
    assert!(SalesOrderDraftDto::parse_json(&bad_rev.to_string()).is_err());

    // Empty lines and duplicate itemId fail.
    let mut empty_lines = base_order_value();
    empty_lines["lines"] = json!([]);
    assert!(SalesOrderDraftDto::parse_json(&empty_lines.to_string()).is_err());

    let mut dup_item = base_order_value();
    dup_item["lines"] = json!([
        {"itemId": "sku_01J00000000000000000000001", "quantity": "100000"},
        {"itemId": "sku_01J00000000000000000000001", "quantity": "200000"}
    ]);
    assert!(SalesOrderDraftDto::parse_json(&dup_item.to_string()).is_err());

    // Unknown field is rejected (`deny_unknown_fields`).
    let mut extra_field = base_order_value();
    extra_field["timezone"] = json!("Europe/Moscow");
    assert!(SalesOrderDraftDto::parse_json(&extra_field.to_string()).is_err());

    // > MAX_SALES_ORDER_LINES fails.
    let over_limit: Vec<SalesOrderLineDto> = (0..=MAX_SALES_ORDER_LINES)
        .map(|idx| SalesOrderLineDto {
            item_id: format!("sku_01J000000000000000000{:05}", idx),
            quantity: QtyScaled11(100_000),
        })
        .collect();
    let dto = SalesOrderDraftDto {
        id: "ord_01J00000000000000000000001".to_owned(),
        stage_id: "csg_01J00000000000000000000001".to_owned(),
        economic_date: BusinessDate::parse("2026-06-14")?,
        expected_revision: 0,
        release: false,
        lines: over_limit,
    };
    assert!(dto.validate().is_err());
    Ok(())
}

#[test]
fn descriptor_and_contract_json_agree_on_single_owner() -> Result<(), Box<dyn std::error::Error>> {
    let contract: Value = serde_json::from_str(CONTRACT_JSON)?;
    assert_eq!(contract["owner"], CONTRACT_OWNER);
    assert_eq!(contract["baseTypeOwner"], BASE_TYPE_OWNER);
    assert_eq!(contract["publishAllowed"], false);
    assert_eq!(
        contract["contractVersion"],
        json!(SALES_ORDER_CONTRACT_VERSION)
    );
    assert_eq!(contract["upstreamErpSdk"]["rev"], UPSTREAM_ERP_SDK_REV);
    assert_eq!(
        contract["upstreamErpSdk"]["crateVersion"],
        UPSTREAM_ERP_SDK_CRATE_VERSION
    );
    assert_eq!(contract["consumerBaseline"]["rev"], CONSUMER_BASELINE_REV);

    let ed = &contract["fields"]["economicDate"];
    assert_eq!(ed["schemaKey"], ECONOMIC_DATE_DESCRIPTOR.schema_key);
    assert_eq!(ed["irUid"], ECONOMIC_DATE_DESCRIPTOR.ir_uid);
    assert_eq!(ed["wireFormat"], ECONOMIC_DATE_DESCRIPTOR.wire_format);
    assert_eq!(
        ed["timezonePolicy"],
        ECONOMIC_DATE_DESCRIPTOR.timezone_policy
    );
    assert_eq!(ed["yearMin"], json!(ECONOMIC_DATE_DESCRIPTOR.year_min));
    assert_eq!(ed["yearMax"], json!(ECONOMIC_DATE_DESCRIPTOR.year_max));
    assert_eq!(ed["baseType"], ECONOMIC_DATE_DESCRIPTOR.base_type);

    assert_eq!(
        SALES_ORDER_CONTRACT_DESCRIPTOR.economic_date,
        ECONOMIC_DATE_DESCRIPTOR
    );
    Ok(())
}

#[test]
fn compatibility_pairs_match_contract_json() -> Result<(), Box<dyn std::error::Error>> {
    let contract: Value = serde_json::from_str(CONTRACT_JSON)?;
    let positive: CompatibilityPair =
        serde_json::from_value(contract["compatibilityPairs"]["positive"].clone())?;
    assert_eq!(
        evaluate_compatibility_pair(&positive),
        CompatibilityDecision::Compatible
    );

    let incompatible = contract["compatibilityPairs"]["incompatible"]
        .as_array()
        .ok_or("missing incompatible pairs array")?;
    assert!(!incompatible.is_empty());
    for entry in incompatible {
        let expected_axis = entry["expectedFirstDiffAxis"]
            .as_str()
            .ok_or("missing expectedFirstDiffAxis")?;
        let pair: CompatibilityPair = serde_json::from_value(entry["pair"].clone())?;
        match evaluate_compatibility_pair(&pair) {
            CompatibilityDecision::Incompatible {
                first_diff_axis, ..
            } => assert_eq!(first_diff_axis, expected_axis),
            CompatibilityDecision::Compatible => {
                return Err(format!("pair expected incompatible on {expected_axis}").into());
            }
        }
    }
    Ok(())
}
