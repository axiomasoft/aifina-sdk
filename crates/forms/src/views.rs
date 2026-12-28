//! Advanced typed UI specifications: safe [`UiRuleExpr`] AST, [`LookupPickerSpec`],
//! [`ListViewBuilder`], [`DocumentJournalBuilder`], and [`DashboardBuilder`].
//! Strictly zero floats, zero forbidden boundary keys, zero arbitrary JS.

use erp_sdk_core::{AccessRequirement, BusinessDate, ProblemDetails, jcs_sha256_hex};
use erp_sdk_metadata::{UiActionEmphasis, UiActionSpec, UiGridColumn};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const FORBIDDEN_KEYS: &[&str] = &[
    "org_id",
    "orgId",
    "tenant_id",
    "tenantId",
    "actor_id",
    "actorId",
    "policy_epoch",
    "policyEpoch",
];

/// Safe declarative UI visibility/read-only/required expression AST (compiles to CEL string).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum UiRuleExpr {
    /// Equality test against a string/bool/integer literal.
    FieldEq {
        /// Field binding key.
        field: String,
        /// JSON literal (zero floats).
        value: Value,
    },
    /// Inequality test.
    FieldNe {
        /// Field binding key.
        field: String,
        /// JSON literal.
        value: Value,
    },
    /// Empty/null test.
    IsEmpty {
        /// Field binding key.
        field: String,
    },
    /// Set membership test.
    In {
        /// Field binding key.
        field: String,
        /// Allowed values.
        values: Vec<String>,
    },
    /// Caller ability check.
    HasAbility {
        /// Dotted ability key.
        ability: String,
    },
    /// Logical conjunction (`&&`).
    And {
        /// Child expressions.
        items: Vec<UiRuleExpr>,
    },
    /// Logical disjunction (`||`).
    Or {
        /// Child expressions.
        items: Vec<UiRuleExpr>,
    },
    /// Logical negation (`!`).
    Not {
        /// Negated expression.
        item: Box<UiRuleExpr>,
    },
}

impl UiRuleExpr {
    /// Validates absence of forbidden boundary keys and floating-point literals.
    pub fn validate(&self) -> Result<(), ProblemDetails> {
        match self {
            Self::FieldEq { field, value } | Self::FieldNe { field, value } => {
                check_safe_field(field)?;
                if value.as_f64().is_some() && !value.is_i64() && !value.is_u64() {
                    return Err(invalid(
                        "floating-point literals are forbidden in UiRuleExpr",
                    ));
                }
                Ok(())
            }
            Self::IsEmpty { field } => check_safe_field(field),
            Self::In { field, values } => {
                check_safe_field(field)?;
                if values.is_empty() {
                    return Err(invalid("UiRuleExpr::In requires at least one value"));
                }
                Ok(())
            }
            Self::HasAbility { ability } => {
                if ability.trim().is_empty() {
                    return Err(invalid("ability key must not be empty"));
                }
                Ok(())
            }
            Self::And { items } | Self::Or { items } => {
                for item in items {
                    item.validate()?;
                }
                Ok(())
            }
            Self::Not { item } => item.validate(),
        }
    }

    /// Compiles this validated AST into a deterministic CEL expression string.
    pub fn to_cel(&self) -> Result<String, ProblemDetails> {
        self.validate()?;
        Ok(match self {
            Self::FieldEq { field, value } => format!("{field} == {value}"),
            Self::FieldNe { field, value } => format!("{field} != {value}"),
            Self::IsEmpty { field } => format!("{field} == null || {field} == \"\""),
            Self::In { field, values } => {
                let items: Vec<String> = values.iter().map(|v| format!("\"{v}\"")).collect();
                format!("{field} in [{}]", items.join(", "))
            }
            Self::HasAbility { ability } => format!("hasAbility(\"{ability}\")"),
            Self::And { items } => format!(
                "({})",
                items
                    .iter()
                    .map(Self::to_cel)
                    .collect::<Result<Vec<_>, _>>()?
                    .join(" && ")
            ),
            Self::Or { items } => format!(
                "({})",
                items
                    .iter()
                    .map(Self::to_cel)
                    .collect::<Result<Vec<_>, _>>()?
                    .join(" || ")
            ),
            Self::Not { item } => format!("!({})", item.to_cel()?),
        })
    }
}

/// Typed reference picker specification for catalog/document lookup fields.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LookupPickerSpec {
    /// Target catalog or document entity key.
    pub target_entity: String,
    /// Primary display column key.
    pub display_field: String,
    /// Additional columns shown in picker dropdown.
    #[serde(default)]
    pub preview_columns: Vec<String>,
    /// Fields matched during incremental typeahead search.
    #[serde(default)]
    pub search_fields: Vec<String>,
    /// Optional quick-create command key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quick_create_command: Option<String>,
    /// Whether multi-value selection is enabled.
    #[serde(default)]
    pub multi_select: bool,
    /// Optional dynamic filter expression.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter_expr: Option<UiRuleExpr>,
}

/// Validated dynamic list view definition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BuiltListView {
    /// Schema ID.
    pub schema_id: String,
    /// Target entity key.
    pub entity_key: String,
    /// View title.
    pub title: String,
    /// Semantic query backing rows.
    pub query_ref: String,
    /// Columns in display order.
    pub columns: Vec<UiGridColumn>,
    /// Enable hierarchical tree mode.
    pub tree_mode: bool,
    /// Default cursor page size (`1..=500`).
    pub page_size: u32,
    /// Row/bulk toolbar actions.
    pub actions: Vec<UiActionSpec>,
    /// Required access rule.
    pub access: AccessRequirement,
    /// Canonical JCS SHA-256 hex digest.
    pub sha256_hex: String,
}

/// Fluent builder for a dynamic list screen (`BuiltListView`).
pub struct ListViewBuilder {
    entity_key: String,
    title: String,
    query_ref: String,
    columns: Vec<UiGridColumn>,
    tree_mode: bool,
    page_size: u32,
    actions: Vec<UiActionSpec>,
    access: AccessRequirement,
}

impl ListViewBuilder {
    /// Starts a list view builder for `entity_key`.
    #[must_use]
    pub fn new(entity_key: &str, title: &str, query_ref: &str) -> Self {
        Self {
            entity_key: entity_key.to_owned(),
            title: title.to_owned(),
            query_ref: query_ref.to_owned(),
            columns: Vec::new(),
            tree_mode: false,
            page_size: 50,
            actions: Vec::new(),
            access: AccessRequirement::authenticated(),
        }
    }

    /// Adds a column to the list grid.
    #[must_use]
    pub fn column(mut self, col: UiGridColumn) -> Self {
        self.columns.push(col);
        self
    }

    /// Enables hierarchical tree rendering for tree catalogs.
    #[must_use]
    pub const fn tree_mode(mut self) -> Self {
        self.tree_mode = true;
        self
    }

    /// Sets default page size (`1..=500`).
    #[must_use]
    pub const fn page_size(mut self, size: u32) -> Self {
        self.page_size = size;
        self
    }

    /// Adds a bulk/row toolbar action.
    #[must_use]
    pub fn action(
        mut self,
        id: &str,
        label: &str,
        command: &str,
        emphasis: UiActionEmphasis,
    ) -> Self {
        self.actions.push(UiActionSpec {
            action_id: id.to_owned(),
            label: label.to_owned(),
            command: command.to_owned(),
            emphasis,
            required_ability: None,
        });
        self
    }

    /// Sets required access policy.
    #[must_use]
    pub fn access(mut self, access: AccessRequirement) -> Self {
        self.access = access;
        self
    }

    /// Validates and builds [`BuiltListView`].
    pub fn build(self) -> Result<BuiltListView, ProblemDetails> {
        if self.columns.is_empty() || self.page_size == 0 || self.page_size > 500 {
            return Err(invalid(
                "list view requires >= 1 column and page_size in 1..=500",
            ));
        }
        let schema_id = format!("{}.list", self.entity_key);
        let payload = json!({
            "schemaId": schema_id,
            "entityKey": self.entity_key,
            "title": self.title,
            "queryRef": self.query_ref,
            "columns": self.columns,
            "treeMode": self.tree_mode,
            "pageSize": self.page_size,
            "actions": self.actions,
        });
        let sha256_hex = jcs_sha256_hex(&payload).map_err(|e| invalid(e.to_string()))?;
        Ok(BuiltListView {
            schema_id,
            entity_key: self.entity_key,
            title: self.title,
            query_ref: self.query_ref,
            columns: self.columns,
            tree_mode: self.tree_mode,
            page_size: self.page_size,
            actions: self.actions,
            access: self.access,
            sha256_hex,
        })
    }
}

/// Multi-kind document journal specification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BuiltDocumentJournal {
    /// Journal identifier.
    pub journal_key: String,
    /// Display title.
    pub title: String,
    /// Included document kind keys.
    pub doc_kinds: Vec<String>,
    /// Optional default inclusive start date filter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_from_date: Option<BusinessDate>,
    /// Standard journal columns.
    pub columns: Vec<UiGridColumn>,
    /// Required access rule.
    pub access: AccessRequirement,
}

/// Fluent builder for multi-document journals (`DocumentJournalBuilder`).
pub struct DocumentJournalBuilder {
    journal_key: String,
    title: String,
    doc_kinds: Vec<String>,
    default_from_date: Option<BusinessDate>,
    columns: Vec<UiGridColumn>,
    access: AccessRequirement,
}

impl DocumentJournalBuilder {
    /// Starts a document journal builder.
    #[must_use]
    pub fn new(journal_key: &str, title: &str) -> Self {
        Self {
            journal_key: journal_key.to_owned(),
            title: title.to_owned(),
            doc_kinds: Vec::new(),
            default_from_date: None,
            columns: Vec::new(),
            access: AccessRequirement::authenticated(),
        }
    }

    /// Adds a document kind displayed in this journal.
    #[must_use]
    pub fn doc_kind(mut self, kind: &str) -> Self {
        self.doc_kinds.push(kind.to_owned());
        self
    }

    /// Adds a journal column.
    #[must_use]
    pub fn column(mut self, col: UiGridColumn) -> Self {
        self.columns.push(col);
        self
    }

    /// Sets default starting date filter.
    #[must_use]
    pub const fn default_from(mut self, date: BusinessDate) -> Self {
        self.default_from_date = Some(date);
        self
    }

    /// Validates and builds [`BuiltDocumentJournal`].
    pub fn build(self) -> Result<BuiltDocumentJournal, ProblemDetails> {
        if self.doc_kinds.is_empty() {
            return Err(invalid("document journal requires at least one doc_kind"));
        }
        Ok(BuiltDocumentJournal {
            journal_key: self.journal_key,
            title: self.title,
            doc_kinds: self.doc_kinds,
            default_from_date: self.default_from_date,
            columns: self.columns,
            access: self.access,
        })
    }
}

/// Widget kind supported on declarative module dashboards.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DashboardWidgetSpec {
    /// KPI counter card backed by a semantic metric key.
    Kpi {
        /// Unique widget ID.
        id: String,
        /// Display label.
        label: String,
        /// Query/metric key.
        metric_key: String,
    },
    /// Embedded analytical report preview.
    Report {
        /// Unique widget ID.
        id: String,
        /// Display label.
        label: String,
        /// Report key.
        report_key: String,
    },
    /// Embedded dynamic list preview.
    List {
        /// Unique widget ID.
        id: String,
        /// Display label.
        label: String,
        /// Query ref.
        query_ref: String,
    },
}

/// Validated module dashboard layout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BuiltDashboard {
    /// Dashboard identifier.
    pub dashboard_key: String,
    /// Display title.
    pub title: String,
    /// Ordered widgets (`<= 12`).
    pub widgets: Vec<DashboardWidgetSpec>,
    /// Required access rule.
    pub access: AccessRequirement,
}

/// Fluent builder for declarative dashboards (`DashboardBuilder`).
pub struct DashboardBuilder {
    dashboard_key: String,
    title: String,
    widgets: Vec<DashboardWidgetSpec>,
    access: AccessRequirement,
}

impl DashboardBuilder {
    /// Starts a dashboard builder.
    #[must_use]
    pub fn new(dashboard_key: &str, title: &str) -> Self {
        Self {
            dashboard_key: dashboard_key.to_owned(),
            title: title.to_owned(),
            widgets: Vec::new(),
            access: AccessRequirement::authenticated(),
        }
    }

    /// Adds a KPI widget.
    #[must_use]
    pub fn kpi(mut self, id: &str, label: &str, metric_key: &str) -> Self {
        self.widgets.push(DashboardWidgetSpec::Kpi {
            id: id.to_owned(),
            label: label.to_owned(),
            metric_key: metric_key.to_owned(),
        });
        self
    }

    /// Adds a report preview widget.
    #[must_use]
    pub fn report(mut self, id: &str, label: &str, report_key: &str) -> Self {
        self.widgets.push(DashboardWidgetSpec::Report {
            id: id.to_owned(),
            label: label.to_owned(),
            report_key: report_key.to_owned(),
        });
        self
    }

    /// Adds a list preview widget.
    #[must_use]
    pub fn list(mut self, id: &str, label: &str, query_ref: &str) -> Self {
        self.widgets.push(DashboardWidgetSpec::List {
            id: id.to_owned(),
            label: label.to_owned(),
            query_ref: query_ref.to_owned(),
        });
        self
    }

    /// Validates and builds [`BuiltDashboard`].
    pub fn build(self) -> Result<BuiltDashboard, ProblemDetails> {
        if self.widgets.is_empty() || self.widgets.len() > 12 {
            return Err(invalid("dashboard must contain between 1 and 12 widgets"));
        }
        Ok(BuiltDashboard {
            dashboard_key: self.dashboard_key,
            title: self.title,
            widgets: self.widgets,
            access: self.access,
        })
    }
}

fn check_safe_field(field: &str) -> Result<(), ProblemDetails> {
    if field.trim().is_empty() || FORBIDDEN_KEYS.contains(&field) || field.contains("xpath") {
        return Err(invalid(format!(
            "forbidden or empty field `{field}` in UiRuleExpr"
        )));
    }
    Ok(())
}

fn invalid(msg: impl Into<String>) -> ProblemDetails {
    ProblemDetails::from_code("aifina.forms.invalid", msg.into()).with_status(400)
}
