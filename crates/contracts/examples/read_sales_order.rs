//! Example: read a valid sales-order DTO and reject wrong `economicDate` types.

use aifina_sdk_contracts::{ECONOMIC_DATE_DESCRIPTOR, SalesOrderDraftDto};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let valid_json = include_str!("../../../examples/sales-order-valid.json");
    let invalid_type_json = include_str!("../../../examples/sales-order-invalid-date-type.json");
    let invalid_tz_json = include_str!("../../../examples/sales-order-invalid-tz-shift.json");

    println!(
        "descriptor: wire_field={} kind={} format={} timezone_policy={} range={}..={} owner={} base_type={}",
        ECONOMIC_DATE_DESCRIPTOR.wire_field,
        ECONOMIC_DATE_DESCRIPTOR.kind,
        ECONOMIC_DATE_DESCRIPTOR.wire_format,
        ECONOMIC_DATE_DESCRIPTOR.timezone_policy,
        ECONOMIC_DATE_DESCRIPTOR.year_min,
        ECONOMIC_DATE_DESCRIPTOR.year_max,
        ECONOMIC_DATE_DESCRIPTOR.schema_owner,
        ECONOMIC_DATE_DESCRIPTOR.base_type,
    );

    let ok_order = SalesOrderDraftDto::parse_json(valid_json)?;
    println!(
        "read ok: id={} economicDate={} qtyMicro={:?}",
        ok_order.dto.id, ok_order.economic_date_canonical, ok_order.item_qty_micro
    );

    match SalesOrderDraftDto::parse_json(invalid_type_json) {
        Ok(_) => return Err("expected integer economicDate to be rejected".into()),
        Err(err) => println!("rejected wrong type: {err}"),
    }

    match SalesOrderDraftDto::parse_json(invalid_tz_json) {
        Ok(_) => return Err("expected datetime with timezone offset to be rejected".into()),
        Err(err) => println!("rejected tz shift: {err}"),
    }

    Ok(())
}
