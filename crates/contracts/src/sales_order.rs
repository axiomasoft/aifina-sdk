//! Enterprise `ent_sales_order` contract descriptor and DTOs.
//!
//! Separates the static **description** of `economicDate` ([`EconomicDateFieldDescriptor`]) from
//! the typed calendar date **value** ([`erp_sdk_core::BusinessDate`], zero timezone shift).
//! Validation rules mirror `aifina/configs/enterprise/src/orders.rs` (lines 7–56) and
//! `aifina/configs/enterprise/enterprise-config.v2.yaml` without depending on any database,
//! runtime, or product crate.

use std::collections::BTreeMap;

use erp_sdk_core::{BusinessDate, PrefixedUlid, QtyMicro, QtyScaled11};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Inclusive lower year bound enforced by `configs/enterprise/src/orders.rs`.
pub const SALES_ORDER_MIN_YEAR: i16 = 1900;

/// Inclusive upper year bound enforced by `configs/enterprise/src/orders.rs`.
pub const SALES_ORDER_MAX_YEAR: i16 = 2999;

/// Maximum number of lines declared in `enterprise-config.v2.yaml` (`maxRows: 1000`).
pub const MAX_SALES_ORDER_LINES: usize = 1000;

/// Exact conversion divisor from `QtyScaled11` (`10^11`) to `QtyMicro` (`10^6`).
const QTY_SCALED11_TO_MICRO_DIVISOR: i128 = QtyScaled11::SCALE / (QtyMicro::SCALE as i128);

/// Static schema description of the `economicDate` field.
///
/// Kept intentionally separate from the runtime value [`BusinessDate`] so consumers can inspect
/// wire format, timezone policy, range, and ownership without constructing an order instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EconomicDateFieldDescriptor {
    /// Wire JSON field name on `SalesOrderDraftDto`.
    pub wire_field: &'static str,
    /// Schema key declared in `enterprise-config.v2.yaml`.
    pub schema_key: &'static str,
    /// Stable IR field identifier from `enterprise-config.v2.yaml`.
    pub ir_uid: &'static str,
    /// Logical scalar kind in the contract schema.
    pub kind: &'static str,
    /// Canonical wire string format (`YYYY-MM-DD`).
    pub wire_format: &'static str,
    /// Calendar date policy: no timezone offset or UTC instant conversion.
    pub timezone_policy: &'static str,
    /// Inclusive minimum calendar year.
    pub year_min: i16,
    /// Inclusive maximum calendar year.
    pub year_max: i16,
    /// Whether the field is required.
    pub required: bool,
    /// Whether the field is indexed in the host document store.
    pub indexed: bool,
    /// Owner of this contract field descriptor.
    pub schema_owner: &'static str,
    /// Owner of the underlying scalar Rust type.
    pub base_type_owner: &'static str,
    /// Fully qualified path of the single reused base type.
    pub base_type: &'static str,
}

/// Canonical descriptor for `ent_sales_order.economicDate`.
pub const ECONOMIC_DATE_DESCRIPTOR: EconomicDateFieldDescriptor = EconomicDateFieldDescriptor {
    wire_field: "economicDate",
    schema_key: "economic_date",
    ir_uid: "019a0000-0000-7000-8000-000000000009",
    kind: "business_date",
    wire_format: "YYYY-MM-DD",
    timezone_policy: "calendar_date_no_tz_shift",
    year_min: SALES_ORDER_MIN_YEAR,
    year_max: SALES_ORDER_MAX_YEAR,
    required: true,
    indexed: true,
    schema_owner: crate::CONTRACT_OWNER,
    base_type_owner: crate::BASE_TYPE_OWNER,
    base_type: "erp_sdk_core::money::BusinessDate",
};

/// Static contract descriptor for `ent_sales_order` v1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SalesOrderContractDescriptor {
    /// Contract schema version (`1`).
    pub contract_version: u32,
    /// Document key declared in `enterprise-config.v2.yaml`.
    pub document_key: &'static str,
    /// Stable IR document identifier from `enterprise-config.v2.yaml`.
    pub ir_uid: &'static str,
    /// Prefixed ULID prefix for order IDs (`ord`).
    pub id_prefix: &'static str,
    /// Prefixed ULID prefix for contract stage IDs (`csg`).
    pub stage_id_prefix: &'static str,
    /// Prefixed ULID prefix for line item IDs (`sku`).
    pub item_id_prefix: &'static str,
    /// Maximum allowed line rows (`1000`).
    pub max_lines: usize,
    /// Quantity predicate (`qty_micro > 0`).
    pub quantity_cel_expr: &'static str,
    /// Descriptor for `economicDate`.
    pub economic_date: EconomicDateFieldDescriptor,
    /// Owner of this contract schema.
    pub schema_owner: &'static str,
    /// Owner of the reused scalar base types.
    pub base_type_owner: &'static str,
}

/// Canonical contract descriptor for `ent_sales_order` v1.
pub const SALES_ORDER_CONTRACT_DESCRIPTOR: SalesOrderContractDescriptor =
    SalesOrderContractDescriptor {
        contract_version: crate::SALES_ORDER_CONTRACT_VERSION,
        document_key: "ent_sales_order",
        ir_uid: "019a0000-0000-7000-8000-000000000007",
        id_prefix: "ord",
        stage_id_prefix: "csg",
        item_id_prefix: "sku",
        max_lines: MAX_SALES_ORDER_LINES,
        quantity_cel_expr: "qty_micro > 0",
        economic_date: ECONOMIC_DATE_DESCRIPTOR,
        schema_owner: crate::CONTRACT_OWNER,
        base_type_owner: crate::BASE_TYPE_OWNER,
    };

/// Structured error returned when parsing or validating a sales-order DTO.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ContractError {
    /// Wire JSON failed deserialization or violated field type rules.
    #[error("{code} ({field}): {message}")]
    InvalidPayload {
        /// Stable machine-readable error code.
        code: &'static str,
        /// Field path within the DTO.
        field: &'static str,
        /// Human-readable reason without secrets or customer data.
        message: String,
    },
}

impl ContractError {
    /// Machine-readable error code (`aifina.enterprise.invalid`).
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::InvalidPayload { code, .. } => code,
        }
    }

    /// Field path associated with the rejection.
    #[must_use]
    pub const fn field(&self) -> &'static str {
        match self {
            Self::InvalidPayload { field, .. } => field,
        }
    }

    fn invalid(field: &'static str, message: impl Into<String>) -> Self {
        Self::InvalidPayload {
            code: "aifina.enterprise.invalid",
            field,
            message: message.into(),
        }
    }
}

/// Validates that a [`BusinessDate`] falls within Enterprise's accepted calendar range
/// (`1900..=2999`) without introducing any timezone offset or instant conversion.
pub fn validate_economic_date(day: BusinessDate) -> Result<BusinessDate, ContractError> {
    let year = day.inner().year();
    if !(SALES_ORDER_MIN_YEAR..=SALES_ORDER_MAX_YEAR).contains(&year) {
        return Err(ContractError::invalid(
            "economicDate",
            format!(
                "year {year} outside allowed range {SALES_ORDER_MIN_YEAR}..={SALES_ORDER_MAX_YEAR}"
            ),
        ));
    }
    Ok(day)
}

/// Converts a primary-document [`QtyScaled11`] (`10^11`) into an exact warehouse [`QtyMicro`]
/// (`10^6`), matching `aifina_ledger::domain::balance::exact_micro`.
pub fn exact_qty_micro(qty: QtyScaled11) -> Result<QtyMicro, ContractError> {
    if qty.raw() % QTY_SCALED11_TO_MICRO_DIVISOR != 0 {
        return Err(ContractError::invalid(
            "lines[].quantity",
            "quantity is not exactly representable in micro units (10^6)",
        ));
    }
    i64::try_from(qty.raw() / QTY_SCALED11_TO_MICRO_DIVISOR)
        .map(QtyMicro)
        .map_err(|_| ContractError::invalid("lines[].quantity", "quantity exceeds i64"))
}

/// One sales-order line item using [`QtyScaled11`] directly from `axioma-core`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SalesOrderLineDto {
    /// Stock item identifier (`sku_...`).
    pub item_id: String,
    /// Primary-document quantity scaled by `10^11`, serialized as a decimal string.
    pub quantity: QtyScaled11,
}

/// Wire DTO for an Enterprise sales order draft (`ent_sales_order` v1).
///
/// The `economic_date` field holds [`erp_sdk_core::BusinessDate`] directly (`YYYY-MM-DD`, zero
/// timezone shift). No alternate date struct is defined in this crate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SalesOrderDraftDto {
    /// Order identifier (`ord_...`).
    pub id: String,
    /// Contract stage identifier (`csg_...`).
    pub stage_id: String,
    /// Calendar economic date (`YYYY-MM-DD`, backed by `erp_sdk_core::BusinessDate`).
    pub economic_date: BusinessDate,
    /// Optimistic concurrency revision (`0` for a new order).
    pub expected_revision: i64,
    /// Whether this order releases previously reserved stock instead of adding a reserve.
    pub release: bool,
    /// Line items (`1..=1000`, unique `itemId`, `qty_micro > 0`).
    pub lines: Vec<SalesOrderLineDto>,
}

/// Validated sales-order draft with normalized micro quantities per unique `itemId`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedSalesOrderDraft {
    /// Original validated DTO.
    pub dto: SalesOrderDraftDto,
    /// Canonical `YYYY-MM-DD` representation of `economicDate`.
    pub economic_date_canonical: String,
    /// Exact warehouse reserve quantities (`qty_micro > 0`) keyed by `itemId`.
    pub item_qty_micro: BTreeMap<String, QtyMicro>,
}

impl SalesOrderDraftDto {
    /// Parses a JSON payload into [`SalesOrderDraftDto`] and enforces all contract invariants.
    pub fn parse_json(raw_json: &str) -> Result<ValidatedSalesOrderDraft, ContractError> {
        let dto: Self = serde_json::from_str(raw_json)
            .map_err(|err| ContractError::invalid("$", format!("invalid JSON DTO: {err}")))?;
        dto.validate()
    }

    /// Validates identifiers, `economicDate` range, revision, line count, uniqueness, and
    /// `qty_micro > 0` rules mirroring `configs/enterprise/src/orders.rs`.
    pub fn validate(&self) -> Result<ValidatedSalesOrderDraft, ContractError> {
        PrefixedUlid::parse_with_prefix("ord", &self.id)
            .map_err(|err| ContractError::invalid("id", err.to_string()))?;
        PrefixedUlid::parse_with_prefix("csg", &self.stage_id)
            .map_err(|err| ContractError::invalid("stageId", err.to_string()))?;
        let day = validate_economic_date(self.economic_date)?;
        if self.expected_revision < 0 {
            return Err(ContractError::invalid(
                "expectedRevision",
                "expectedRevision must be >= 0",
            ));
        }
        if !(1..=MAX_SALES_ORDER_LINES).contains(&self.lines.len()) {
            return Err(ContractError::invalid(
                "lines",
                format!("lines length must be in 1..={MAX_SALES_ORDER_LINES}"),
            ));
        }
        let mut item_qty_micro = BTreeMap::new();
        for line in &self.lines {
            PrefixedUlid::parse_with_prefix("sku", &line.item_id)
                .map_err(|err| ContractError::invalid("lines[].itemId", err.to_string()))?;
            let micro = exact_qty_micro(line.quantity)?;
            if micro.raw() <= 0 {
                return Err(ContractError::invalid(
                    "lines[].quantity",
                    "qty_micro must be > 0",
                ));
            }
            if item_qty_micro.insert(line.item_id.clone(), micro).is_some() {
                return Err(ContractError::invalid(
                    "lines[].itemId",
                    "duplicate itemId in lines",
                ));
            }
        }
        Ok(ValidatedSalesOrderDraft {
            dto: self.clone(),
            economic_date_canonical: day.to_string(),
            item_qty_micro,
        })
    }
}
