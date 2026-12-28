//! Fluent Rust builders emitting validated `axioma.ui/v2` forms and slot fragments.

use erp_sdk_core::{ProblemDetails, validate_ui_contribution_schema};
use erp_sdk_metadata::forms::{
    UiActionEmphasis, UiActionSpec, UiFieldKind, UiFormDocument, UiGridColumn, UiNode,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Validated, immutable Managed Forms 2.0 artifact produced by [`FormBuilder`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BuiltForm {
    /// Typed form AST.
    pub document: UiFormDocument,
    /// Canonical `axioma.ui/v2` JSON payload.
    pub schema: Value,
    /// Deterministic RFC 8785 JCS SHA-256 hex digest.
    pub sha256_hex: String,
}

impl BuiltForm {
    /// Returns a validated UI slot contribution fragment compatible with `validate_ui_contribution_schema`.
    pub fn as_slot_payload(&self) -> Result<Value, ProblemDetails> {
        let root = self.schema.get("root").cloned().ok_or_else(|| {
            ProblemDetails::from_code("aifina.validation.invalid_payload", "missing form root")
                .with_status(400)
        })?;
        validate_ui_contribution_schema(&root)?;
        Ok(root)
    }
}

/// Fluent builder for a typed [`UiNode::Field`].
#[derive(Debug, Clone)]
pub struct FieldBuilder {
    id: String,
    bind: String,
    field_kind: UiFieldKind,
    label: String,
    required: bool,
    readonly: bool,
    visible_if: Option<String>,
    readonly_if: Option<String>,
    reference_catalog: Option<String>,
}

impl FieldBuilder {
    fn new(id: &str, bind: &str, field_kind: UiFieldKind, label: &str) -> Self {
        Self {
            id: id.to_owned(),
            bind: bind.to_owned(),
            field_kind,
            label: label.to_owned(),
            required: false,
            readonly: false,
            visible_if: None,
            readonly_if: None,
            reference_catalog: None,
        }
    }

    /// Creates a text field.
    #[must_use]
    pub fn text(id: &str, bind: &str, label: &str) -> Self {
        Self::new(id, bind, UiFieldKind::Text, label)
    }

    /// Creates an exact money field.
    #[must_use]
    pub fn money(id: &str, bind: &str, label: &str) -> Self {
        Self::new(id, bind, UiFieldKind::Money, label)
    }

    /// Creates a quantity field.
    #[must_use]
    pub fn qty(id: &str, bind: &str, label: &str) -> Self {
        Self::new(id, bind, UiFieldKind::Qty, label)
    }

    /// Creates a calendar date field.
    #[must_use]
    pub fn date(id: &str, bind: &str, label: &str) -> Self {
        Self::new(id, bind, UiFieldKind::Date, label)
    }

    /// Creates a boolean toggle field.
    #[must_use]
    pub fn bool_toggle(id: &str, bind: &str, label: &str) -> Self {
        Self::new(id, bind, UiFieldKind::Bool, label)
    }

    /// Creates a closed enum selector field.
    #[must_use]
    pub fn enum_select(id: &str, bind: &str, label: &str) -> Self {
        Self::new(id, bind, UiFieldKind::Enum, label)
    }

    /// Creates a catalog/document reference picker field.
    #[must_use]
    pub fn reference(id: &str, bind: &str, label: &str, catalog_key: &str) -> Self {
        Self::new(id, bind, UiFieldKind::Reference, label).reference_catalog(catalog_key)
    }

    /// Marks the field required.
    #[must_use]
    pub const fn required(mut self) -> Self {
        self.required = true;
        self
    }

    /// Marks the field read-only.
    #[must_use]
    pub const fn readonly(mut self) -> Self {
        self.readonly = true;
        self
    }

    /// Sets conditional visibility CEL expression.
    #[must_use]
    pub fn visible_if(mut self, expr: &str) -> Self {
        self.visible_if = Some(expr.to_owned());
        self
    }

    /// Sets conditional read-only CEL expression.
    #[must_use]
    pub fn readonly_if(mut self, expr: &str) -> Self {
        self.readonly_if = Some(expr.to_owned());
        self
    }

    /// Sets the target catalog entity key for reference pickers.
    #[must_use]
    pub fn reference_catalog(mut self, catalog_key: &str) -> Self {
        self.reference_catalog = Some(catalog_key.to_owned());
        self
    }

    /// Finalizes the [`UiNode::Field`].
    #[must_use]
    pub fn build(self) -> UiNode {
        UiNode::Field {
            id: self.id,
            bind: self.bind,
            field_kind: self.field_kind,
            label: self.label,
            required: self.required,
            readonly: self.readonly,
            visible_if: self.visible_if,
            readonly_if: self.readonly_if,
            reference_catalog: self.reference_catalog,
        }
    }
}

/// Fluent builder for a grouped [`UiNode::Section`].
#[derive(Debug, Clone)]
pub struct SectionBuilder {
    id: String,
    title: String,
    children: Vec<UiNode>,
}

impl SectionBuilder {
    /// Starts a section container.
    #[must_use]
    pub fn new(id: &str, title: &str) -> Self {
        Self {
            id: id.to_owned(),
            title: title.to_owned(),
            children: Vec::new(),
        }
    }

    /// Appends a field.
    #[must_use]
    pub fn field(mut self, field: FieldBuilder) -> Self {
        self.children.push(field.build());
        self
    }

    /// Appends any child node.
    #[must_use]
    pub fn node(mut self, node: UiNode) -> Self {
        self.children.push(node);
        self
    }

    /// Finalizes the section node.
    #[must_use]
    pub fn build(self) -> UiNode {
        UiNode::Section {
            id: self.id,
            title: self.title,
            children: self.children,
        }
    }
}

/// Fluent builder for an editable [`UiNode::TabularPart`].
#[derive(Debug, Clone)]
pub struct TabularSectionBuilder {
    id: String,
    bind: String,
    title: String,
    columns: Vec<UiGridColumn>,
    allow_add: bool,
    allow_remove: bool,
    footer_totals: Vec<String>,
}

impl TabularSectionBuilder {
    /// Starts an editable tabular section bound to `bind` (e.g. `"/lines"`).
    #[must_use]
    pub fn new(id: &str, bind: &str, title: &str) -> Self {
        Self {
            id: id.to_owned(),
            bind: bind.to_owned(),
            title: title.to_owned(),
            columns: Vec::new(),
            allow_add: true,
            allow_remove: true,
            footer_totals: Vec::new(),
        }
    }

    /// Adds a column.
    #[must_use]
    pub fn column(mut self, key: &str, title: &str, kind: UiFieldKind, sortable: bool) -> Self {
        self.columns.push(UiGridColumn {
            key: key.to_owned(),
            title: title.to_owned(),
            kind,
            sortable,
        });
        self
    }

    /// Configures row add/remove buttons.
    #[must_use]
    pub const fn allow_mutations(mut self, allow_add: bool, allow_remove: bool) -> Self {
        self.allow_add = allow_add;
        self.allow_remove = allow_remove;
        self
    }

    /// Adds a footer total column key.
    #[must_use]
    pub fn footer_total(mut self, key: &str) -> Self {
        self.footer_totals.push(key.to_owned());
        self
    }

    /// Finalizes the tabular part node.
    #[must_use]
    pub fn build(self) -> UiNode {
        UiNode::TabularPart {
            id: self.id,
            bind: self.bind,
            title: self.title,
            columns: self.columns,
            allow_add: self.allow_add,
            allow_remove: self.allow_remove,
            footer_totals: self.footer_totals,
        }
    }
}

/// Fluent builder for a query-backed [`UiNode::DataGrid`].
#[derive(Debug, Clone)]
pub struct DataGridBuilder {
    id: String,
    query_ref: String,
    columns: Vec<UiGridColumn>,
}

impl DataGridBuilder {
    /// Starts a server-paged data grid.
    #[must_use]
    pub fn new(id: &str, query_ref: &str) -> Self {
        Self {
            id: id.to_owned(),
            query_ref: query_ref.to_owned(),
            columns: Vec::new(),
        }
    }

    /// Adds a column definition.
    #[must_use]
    pub fn column(mut self, key: &str, title: &str, kind: UiFieldKind, sortable: bool) -> Self {
        self.columns.push(UiGridColumn {
            key: key.to_owned(),
            title: title.to_owned(),
            kind,
            sortable,
        });
        self
    }

    /// Finalizes the data grid node.
    #[must_use]
    pub fn build(self) -> UiNode {
        UiNode::DataGrid {
            id: self.id,
            query_ref: self.query_ref,
            columns: self.columns,
        }
    }
}

/// Fluent builder for a command [`UiNode::Toolbar`].
#[derive(Debug, Clone)]
pub struct ToolbarBuilder {
    id: String,
    actions: Vec<UiActionSpec>,
}

impl ToolbarBuilder {
    /// Starts a toolbar node.
    #[must_use]
    pub fn new(id: &str) -> Self {
        Self {
            id: id.to_owned(),
            actions: Vec::new(),
        }
    }

    /// Adds a primary commit action.
    #[must_use]
    pub fn primary(
        mut self,
        action_id: &str,
        label: &str,
        command: &str,
        required_ability: Option<&str>,
    ) -> Self {
        self.actions.push(UiActionSpec {
            action_id: action_id.to_owned(),
            label: label.to_owned(),
            command: command.to_owned(),
            emphasis: UiActionEmphasis::Primary,
            required_ability: required_ability.map(ToOwned::to_owned),
        });
        self
    }

    /// Adds a secondary action.
    #[must_use]
    pub fn secondary(
        mut self,
        action_id: &str,
        label: &str,
        command: &str,
        required_ability: Option<&str>,
    ) -> Self {
        self.actions.push(UiActionSpec {
            action_id: action_id.to_owned(),
            label: label.to_owned(),
            command: command.to_owned(),
            emphasis: UiActionEmphasis::Secondary,
            required_ability: required_ability.map(ToOwned::to_owned),
        });
        self
    }

    /// Adds a danger/reversal action.
    #[must_use]
    pub fn danger(
        mut self,
        action_id: &str,
        label: &str,
        command: &str,
        required_ability: Option<&str>,
    ) -> Self {
        self.actions.push(UiActionSpec {
            action_id: action_id.to_owned(),
            label: label.to_owned(),
            command: command.to_owned(),
            emphasis: UiActionEmphasis::Danger,
            required_ability: required_ability.map(ToOwned::to_owned),
        });
        self
    }

    /// Finalizes the toolbar node.
    #[must_use]
    pub fn build(self) -> UiNode {
        UiNode::Toolbar {
            id: self.id,
            actions: self.actions,
        }
    }
}

/// Top-level builder for validated `axioma.ui/v2` forms and slot fragments.
#[derive(Debug, Clone)]
pub struct FormBuilder {
    schema_id: String,
    entity_ref: String,
    title: String,
    named_slots: Vec<String>,
    nodes: Vec<UiNode>,
}

impl FormBuilder {
    /// Starts a business document form.
    #[must_use]
    pub fn document_form(schema_id: &str, entity_ref: &str) -> Self {
        Self::new(schema_id, entity_ref)
    }

    /// Starts a catalog card form.
    #[must_use]
    pub fn catalog_form(schema_id: &str, entity_ref: &str) -> Self {
        Self::new(schema_id, entity_ref)
    }

    /// Starts a list screen form.
    #[must_use]
    pub fn list_form(schema_id: &str, entity_ref: &str) -> Self {
        Self::new(schema_id, entity_ref)
    }

    /// Starts a reusable UI slot contribution fragment.
    #[must_use]
    pub fn slot_fragment(schema_id: &str, entity_ref: &str) -> Self {
        Self::new(schema_id, entity_ref)
    }

    fn new(schema_id: &str, entity_ref: &str) -> Self {
        Self {
            schema_id: schema_id.to_owned(),
            entity_ref: entity_ref.to_owned(),
            title: String::new(),
            named_slots: Vec::new(),
            nodes: Vec::new(),
        }
    }

    /// Sets the form title.
    #[must_use]
    pub fn title(mut self, title: &str) -> Self {
        self.title = title.to_owned();
        self
    }

    /// Declares a named insertion slot.
    #[must_use]
    pub fn slot(mut self, slot_id: &str) -> Self {
        self.named_slots.push(slot_id.to_owned());
        self
    }

    /// Appends a section.
    #[must_use]
    pub fn section(mut self, section: SectionBuilder) -> Self {
        self.nodes.push(section.build());
        self
    }

    /// Appends a field.
    #[must_use]
    pub fn field(mut self, field: FieldBuilder) -> Self {
        self.nodes.push(field.build());
        self
    }

    /// Appends an editable tabular section.
    #[must_use]
    pub fn tabular_section(mut self, section: TabularSectionBuilder) -> Self {
        self.nodes.push(section.build());
        self
    }

    /// Appends a server-paged data grid.
    #[must_use]
    pub fn data_grid(mut self, grid: DataGridBuilder) -> Self {
        self.nodes.push(grid.build());
        self
    }

    /// Appends a command toolbar.
    #[must_use]
    pub fn toolbar(mut self, toolbar: ToolbarBuilder) -> Self {
        self.nodes.push(toolbar.build());
        self
    }

    /// Appends an approval workflow banner.
    #[must_use]
    pub fn approval_banner(mut self, id: &str, route_key: &str, title: &str) -> Self {
        self.nodes.push(UiNode::ApprovalBanner {
            id: id.to_owned(),
            route_key: route_key.to_owned(),
            title: title.to_owned(),
        });
        self
    }

    /// Appends a status badge.
    #[must_use]
    pub fn badge(mut self, id: &str, bind: &str, label: &str) -> Self {
        self.nodes.push(UiNode::Badge {
            id: id.to_owned(),
            bind: bind.to_owned(),
            label: label.to_owned(),
        });
        self
    }

    /// Appends a slot placeholder referencing a previously declared slot.
    #[must_use]
    pub fn slot_placeholder(mut self, id: &str, slot_id: &str) -> Self {
        self.nodes.push(UiNode::SlotPlaceholder {
            id: id.to_owned(),
            slot: slot_id.to_owned(),
        });
        self
    }

    /// Validates invariants and compiles canonical `axioma.ui/v2` JSON + SHA-256 digest.
    pub fn build(self) -> Result<BuiltForm, ProblemDetails> {
        let document = UiFormDocument {
            schema_id: self.schema_id,
            entity_ref: self.entity_ref,
            title: self.title,
            named_slots: self.named_slots,
            nodes: self.nodes,
        };
        let schema = document.to_ui_schema_v2_value()?;
        let sha256_hex = document.canonical_sha256_hex()?;
        Ok(BuiltForm {
            document,
            schema,
            sha256_hex,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_full_document_form_and_slot_fragment() -> Result<(), Box<dyn std::error::Error>> {
        let form = FormBuilder::document_form("proc.receipt.form", "procurement.goods_receipt")
            .title("Goods Receipt")
            .badge("b_status", "/status", "Status")
            .approval_banner("ap_banner", "procurement.goods_receipt", "Approval")
            .toolbar(
                ToolbarBuilder::new("tb_main")
                    .primary(
                        "post",
                        "Post",
                        "procurement.receipt.post",
                        Some("doc.primary.commit"),
                    )
                    .secondary("print", "Print", "procurement.receipt.print", None)
                    .danger(
                        "reverse",
                        "Reverse",
                        "procurement.receipt.reverse",
                        Some("doc.primary.commit"),
                    ),
            )
            .section(
                SectionBuilder::new("sec_header", "Header")
                    .field(FieldBuilder::date("f_date", "/economicDate", "Date").required())
                    .field(
                        FieldBuilder::reference("f_party", "/partyId", "Supplier", "core.party")
                            .required(),
                    )
                    .field(FieldBuilder::money("f_total", "/total", "Total").readonly()),
            )
            .tabular_section(
                TabularSectionBuilder::new("tbl_lines", "/lines", "Items")
                    .column("itemId", "Item", UiFieldKind::Reference, true)
                    .column("qty", "Qty", UiFieldKind::Qty, false)
                    .column("amount", "Amount", UiFieldKind::Money, false)
                    .footer_total("amount"),
            )
            .build()?;

        assert_eq!(form.schema["schemaVersion"], "axioma.ui/v2");
        assert_eq!(form.sha256_hex.len(), 64);
        assert!(form.as_slot_payload().is_ok());

        let dup_err = FormBuilder::document_form("bad.form", "bad.doc")
            .field(FieldBuilder::text("same", "/a", "A"))
            .field(FieldBuilder::text("same", "/b", "B"))
            .build();
        assert!(dup_err.is_err());
        Ok(())
    }
}
