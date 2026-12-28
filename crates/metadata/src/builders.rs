//! Ergonomic fluent builders for declarative catalogs, documents, and registers.

use erp_sdk_core::{AccessRequirement, ProblemDetails};
use erp_sdk_metadata::{
    AccumulationKind, AccumulationRegisterSpec, BalanceGuardMode, CalculationRegisterSpec,
    CatalogSpec, DocumentSpec, FieldSpec, FieldType, InfoRegisterSpec, MetadataBundle,
    NumberResetScope, NumberingSeriesSpec, TabularSectionSpec,
};

/// Creates a required/optional UTF-8 text field spec.
#[must_use]
pub fn field_text(key: &str, label: &str, max_len: u32, required: bool) -> FieldSpec {
    FieldSpec {
        key: key.to_owned(),
        label: label.to_owned(),
        field_type: FieldType::Text { max_len },
        required,
        indexed: false,
        unique: false,
        readonly: false,
        sensitive: false,
    }
}

/// Creates an exact integer minor-unit money field spec.
#[must_use]
pub fn field_money(key: &str, label: &str, required: bool) -> FieldSpec {
    FieldSpec {
        key: key.to_owned(),
        label: label.to_owned(),
        field_type: FieldType::Money,
        required,
        indexed: false,
        unique: false,
        readonly: false,
        sensitive: false,
    }
}

/// Creates a fixed-scale quantity (`10^-6`) field spec.
#[must_use]
pub fn field_qty(key: &str, label: &str, required: bool) -> FieldSpec {
    FieldSpec {
        key: key.to_owned(),
        label: label.to_owned(),
        field_type: FieldType::QtyMicro,
        required,
        indexed: false,
        unique: false,
        readonly: false,
        sensitive: false,
    }
}

/// Creates a timezone-independent calendar date field spec.
#[must_use]
pub fn field_date(key: &str, label: &str, required: bool) -> FieldSpec {
    FieldSpec {
        key: key.to_owned(),
        label: label.to_owned(),
        field_type: FieldType::BusinessDate,
        required,
        indexed: true,
        unique: false,
        readonly: false,
        sensitive: false,
    }
}

/// Creates an exact signed 64-bit integer field spec.
#[must_use]
pub fn field_int(key: &str, label: &str, required: bool) -> FieldSpec {
    FieldSpec {
        key: key.to_owned(),
        label: label.to_owned(),
        field_type: FieldType::Int64,
        required,
        indexed: false,
        unique: false,
        readonly: false,
        sensitive: false,
    }
}

/// Creates a boolean field spec.
#[must_use]
pub fn field_bool(key: &str, label: &str) -> FieldSpec {
    FieldSpec {
        key: key.to_owned(),
        label: label.to_owned(),
        field_type: FieldType::Bool,
        required: true,
        indexed: false,
        unique: false,
        readonly: false,
        sensitive: false,
    }
}

/// Creates a closed enum field spec.
#[must_use]
pub fn field_enum(key: &str, label: &str, variants: &[&str], required: bool) -> FieldSpec {
    FieldSpec {
        key: key.to_owned(),
        label: label.to_owned(),
        field_type: FieldType::Enum {
            variants: variants.iter().map(|s| (*s).to_owned()).collect(),
        },
        required,
        indexed: false,
        unique: false,
        readonly: false,
        sensitive: false,
    }
}

/// Creates a typed reference field pointing at `target_entity`.
#[must_use]
pub fn field_ref(key: &str, label: &str, target_entity: &str, required: bool) -> FieldSpec {
    FieldSpec {
        key: key.to_owned(),
        label: label.to_owned(),
        field_type: FieldType::Reference {
            target_entity: target_entity.to_owned(),
        },
        required,
        indexed: true,
        unique: false,
        readonly: false,
        sensitive: false,
    }
}

/// Fluent builder for a nested [`TabularSectionSpec`].
pub struct TabularSectionBuilder {
    spec: TabularSectionSpec,
}

impl TabularSectionBuilder {
    /// Starts a tabular section with `key` and display `label`.
    #[must_use]
    pub fn new(key: &str, label: &str) -> Self {
        Self {
            spec: TabularSectionSpec {
                key: key.to_owned(),
                label: label.to_owned(),
                fields: Vec::new(),
                min_rows: 0,
                max_rows: None,
            },
        }
    }

    /// Appends a column field.
    #[must_use]
    pub fn field(mut self, field: FieldSpec) -> Self {
        self.spec.fields.push(field);
        self
    }

    /// Sets minimum row count.
    #[must_use]
    pub const fn min_rows(mut self, min_rows: u32) -> Self {
        self.spec.min_rows = min_rows;
        self
    }

    /// Sets maximum row count.
    #[must_use]
    pub const fn max_rows(mut self, max_rows: u32) -> Self {
        self.spec.max_rows = Some(max_rows);
        self
    }

    /// Builds the [`TabularSectionSpec`].
    #[must_use]
    pub fn build(self) -> TabularSectionSpec {
        self.spec
    }
}

/// Fluent builder for a [`CatalogSpec`].
pub struct CatalogBuilder {
    spec: CatalogSpec,
}

impl CatalogBuilder {
    /// Starts a catalog specification with dotted `key` and `label`.
    #[must_use]
    pub fn new(key: &str, label: &str) -> Self {
        Self {
            spec: CatalogSpec {
                key: key.to_owned(),
                label: label.to_owned(),
                hierarchical: false,
                hierarchy_mode: erp_sdk_metadata::CatalogHierarchyMode::None,
                owner_catalog: None,
                code_length: 16,
                fields: Vec::new(),
                tabular_sections: Vec::new(),
                numbering: None,
                access: AccessRequirement::authenticated(),
            },
        }
    }

    /// Enables parent/child hierarchy folders.
    #[must_use]
    pub const fn hierarchical(mut self) -> Self {
        self.spec.hierarchical = true;
        self.spec.hierarchy_mode = erp_sdk_metadata::CatalogHierarchyMode::GroupsAndItems;
        self
    }

    /// Sets explicit hierarchy mode (`None`, `GroupsAndItems`, `ItemsOnly`).
    #[must_use]
    pub const fn hierarchy_mode(mut self, mode: erp_sdk_metadata::CatalogHierarchyMode) -> Self {
        self.spec.hierarchy_mode = mode;
        self.spec.hierarchical = !matches!(mode, erp_sdk_metadata::CatalogHierarchyMode::None);
        self
    }

    /// Declares this catalog as subordinate to `owner_catalog_key`.
    #[must_use]
    pub fn owner_catalog(mut self, owner_catalog_key: &str) -> Self {
        self.spec.owner_catalog = Some(owner_catalog_key.to_owned());
        self
    }

    /// Configures maximum code length.
    #[must_use]
    pub const fn code_length(mut self, len: u8) -> Self {
        self.spec.code_length = len;
        self
    }

    /// Appends a header attribute field.
    #[must_use]
    pub fn field(mut self, field: FieldSpec) -> Self {
        self.spec.fields.push(field);
        self
    }

    /// Appends a money attribute field.
    #[must_use]
    pub fn money_field(self, key: &str, label: &str, required: bool) -> Self {
        self.field(field_money(key, label, required))
    }

    /// Appends a reference attribute field.
    #[must_use]
    pub fn ref_field(self, key: &str, label: &str, target_entity: &str, required: bool) -> Self {
        self.field(field_ref(key, label, target_entity, required))
    }

    /// Appends a nested tabular section.
    #[must_use]
    pub fn tabular_section(mut self, section: TabularSectionSpec) -> Self {
        self.spec.tabular_sections.push(section);
        self
    }

    /// Configures automatic numbering.
    #[must_use]
    pub fn numbering(
        mut self,
        prefix: &str,
        gapless: bool,
        reset_scope: NumberResetScope,
        min_width: u8,
    ) -> Self {
        self.spec.numbering = Some(NumberingSeriesSpec {
            prefix: prefix.to_owned(),
            gapless,
            reset_scope,
            min_width,
            per_org_scope: true,
            collision_policy: erp_sdk_metadata::NumberCollisionPolicy::Reject,
        });
        self
    }

    /// Sets read access requirement.
    #[must_use]
    pub fn access(mut self, access: AccessRequirement) -> Self {
        self.spec.access = access;
        self
    }

    /// Validates and builds the [`CatalogSpec`].
    pub fn build(self) -> Result<CatalogSpec, ProblemDetails> {
        let probe = MetadataBundle {
            catalogs: vec![self.spec.clone()],
            ..MetadataBundle::default()
        };
        // Only reject structural/key issues here; cross-entity refs are verified by MetadataRegistry.
        erp_sdk_metadata::validate_dotted_key(&self.spec.key)?;
        if probe.catalogs[0].label.trim().is_empty() {
            return Err(ProblemDetails::from_code(
                "aifina.validation.invalid_payload",
                "catalog label must be non-empty",
            )
            .with_status(400));
        }
        Ok(self.spec)
    }
}

/// Fluent builder for a [`DocumentSpec`].
pub struct DocumentBuilder {
    spec: DocumentSpec,
}

impl DocumentBuilder {
    /// Starts a document specification with dotted `key` and `label`.
    #[must_use]
    pub fn new(key: &str, label: &str) -> Self {
        Self {
            spec: DocumentSpec {
                key: key.to_owned(),
                label: label.to_owned(),
                numbering: None,
                header_fields: Vec::new(),
                tabular_sections: Vec::new(),
                posts_to_ledger: false,
                target_registers: Vec::new(),
                movements: None,
                required_capability: None,
                print_templates: Vec::new(),
                access: AccessRequirement::authenticated(),
            },
        }
    }

    /// Declares structured register and ledger movements emitted on post.
    #[must_use]
    pub fn movements(mut self, movements: erp_sdk_metadata::DocumentMovementsSpec) -> Self {
        self.spec.movements = Some(movements);
        self
    }

    /// Configures automatic numbering.
    #[must_use]
    pub fn numbering(
        mut self,
        prefix: &str,
        gapless: bool,
        reset_scope: NumberResetScope,
        min_width: u8,
    ) -> Self {
        self.spec.numbering = Some(NumberingSeriesSpec {
            prefix: prefix.to_owned(),
            gapless,
            reset_scope,
            min_width,
            per_org_scope: true,
            collision_policy: erp_sdk_metadata::NumberCollisionPolicy::Reject,
        });
        self
    }

    /// Appends a header field.
    #[must_use]
    pub fn header_field(mut self, field: FieldSpec) -> Self {
        self.spec.header_fields.push(field);
        self
    }

    /// Appends a nested tabular section.
    #[must_use]
    pub fn tabular_section(mut self, section: TabularSectionSpec) -> Self {
        self.spec.tabular_sections.push(section);
        self
    }

    /// Marks the document as posting balanced double-entry legs to the general ledger.
    #[must_use]
    pub const fn posts_to_ledger(mut self) -> Self {
        self.spec.posts_to_ledger = true;
        self
    }

    /// Declares a register updated when this document posts.
    #[must_use]
    pub fn target_register(mut self, register_key: &str) -> Self {
        self.spec.target_registers.push(register_key.to_owned());
        self
    }

    /// Requires an optional configuration capability to create new instances.
    #[must_use]
    pub fn requires_capability(mut self, capability: &str) -> Self {
        self.spec.required_capability = Some(capability.to_owned());
        self
    }

    /// Attaches a print template key.
    #[must_use]
    pub fn print_template(mut self, template_key: &str) -> Self {
        self.spec.print_templates.push(template_key.to_owned());
        self
    }

    /// Sets default access requirement.
    #[must_use]
    pub fn access(mut self, access: AccessRequirement) -> Self {
        self.spec.access = access;
        self
    }

    /// Builds the [`DocumentSpec`].
    pub fn build(self) -> Result<DocumentSpec, ProblemDetails> {
        erp_sdk_metadata::validate_dotted_key(&self.spec.key)?;
        if self.spec.label.trim().is_empty() {
            return Err(ProblemDetails::from_code(
                "aifina.validation.invalid_payload",
                "document label must be non-empty",
            )
            .with_status(400));
        }
        Ok(self.spec)
    }
}

/// Fluent builder for an [`AccumulationRegisterSpec`].
pub struct AccumulationRegisterBuilder {
    spec: AccumulationRegisterSpec,
}

impl AccumulationRegisterBuilder {
    /// Starts an accumulation register specification.
    #[must_use]
    pub fn new(key: &str, label: &str) -> Self {
        Self {
            spec: AccumulationRegisterSpec {
                key: key.to_owned(),
                label: label.to_owned(),
                kind: AccumulationKind::Balances,
                balance_guard: BalanceGuardMode::ForbidNegative,
                dimensions: Vec::new(),
                resources: Vec::new(),
            },
        }
    }

    /// Sets mode to running balances.
    #[must_use]
    pub const fn balances(mut self) -> Self {
        self.spec.kind = AccumulationKind::Balances;
        self
    }

    /// Sets mode to period turnovers.
    #[must_use]
    pub const fn turnovers(mut self) -> Self {
        self.spec.kind = AccumulationKind::Turnovers;
        self
    }

    /// Forbids negative balances on write.
    #[must_use]
    pub const fn forbid_negative(mut self) -> Self {
        self.spec.balance_guard = BalanceGuardMode::ForbidNegative;
        self
    }

    /// Allows temporary negative balances.
    #[must_use]
    pub const fn allow_negative(mut self) -> Self {
        self.spec.balance_guard = BalanceGuardMode::AllowNegative;
        self
    }

    /// Adds a grouping dimension.
    #[must_use]
    pub fn dimension(mut self, field: FieldSpec) -> Self {
        self.spec.dimensions.push(field);
        self
    }

    /// Adds an exact [`Money`](erp_sdk_core::Money) resource.
    #[must_use]
    pub fn money_resource(mut self, key: &str, label: &str) -> Self {
        self.spec.resources.push(field_money(key, label, true));
        self
    }

    /// Adds a fixed-scale quantity resource.
    #[must_use]
    pub fn qty_resource(mut self, key: &str, label: &str) -> Self {
        self.spec.resources.push(field_qty(key, label, true));
        self
    }

    /// Builds the [`AccumulationRegisterSpec`].
    pub fn build(self) -> Result<AccumulationRegisterSpec, ProblemDetails> {
        erp_sdk_metadata::validate_dotted_key(&self.spec.key)?;
        Ok(self.spec)
    }
}

/// Fluent builder for an [`InfoRegisterSpec`].
pub struct InfoRegisterBuilder {
    spec: InfoRegisterSpec,
}

impl InfoRegisterBuilder {
    /// Starts an information register specification.
    #[must_use]
    pub fn new(key: &str, label: &str) -> Self {
        Self {
            spec: InfoRegisterSpec {
                key: key.to_owned(),
                label: label.to_owned(),
                bitemporal: false,
                dimensions: Vec::new(),
                attributes: Vec::new(),
            },
        }
    }

    /// Enables bitemporal (`valid_from` + `known_at`) history tracking.
    #[must_use]
    pub const fn bitemporal(mut self) -> Self {
        self.spec.bitemporal = true;
        self
    }

    /// Adds a slice key dimension.
    #[must_use]
    pub fn dimension(mut self, field: FieldSpec) -> Self {
        self.spec.dimensions.push(field);
        self
    }

    /// Adds a stored attribute.
    #[must_use]
    pub fn attribute(mut self, field: FieldSpec) -> Self {
        self.spec.attributes.push(field);
        self
    }

    /// Builds the [`InfoRegisterSpec`].
    pub fn build(self) -> Result<InfoRegisterSpec, ProblemDetails> {
        erp_sdk_metadata::validate_dotted_key(&self.spec.key)?;
        Ok(self.spec)
    }
}

/// Fluent builder for a [`CalculationRegisterSpec`].
pub struct CalculationRegisterBuilder {
    spec: CalculationRegisterSpec,
}

impl CalculationRegisterBuilder {
    /// Starts a calculation register specification.
    #[must_use]
    pub fn new(key: &str, label: &str) -> Self {
        Self {
            spec: CalculationRegisterSpec {
                key: key.to_owned(),
                label: label.to_owned(),
                period_granularity: "month".to_owned(),
                dimensions: Vec::new(),
                resources: Vec::new(),
                displaces: Vec::new(),
            },
        }
    }

    /// Sets period granularity (e.g. `"month"`, `"day"`).
    #[must_use]
    pub fn period_granularity(mut self, granularity: &str) -> Self {
        self.spec.period_granularity = granularity.to_owned();
        self
    }

    /// Adds a key dimension.
    #[must_use]
    pub fn dimension(mut self, field: FieldSpec) -> Self {
        self.spec.dimensions.push(field);
        self
    }

    /// Adds a numeric/money resource.
    #[must_use]
    pub fn resource(mut self, field: FieldSpec) -> Self {
        self.spec.resources.push(field);
        self
    }

    /// Declares a displaced calculation kind.
    #[must_use]
    pub fn displaces(mut self, kind: &str) -> Self {
        self.spec.displaces.push(kind.to_owned());
        self
    }

    /// Builds the [`CalculationRegisterSpec`].
    pub fn build(self) -> Result<CalculationRegisterSpec, ProblemDetails> {
        erp_sdk_metadata::validate_dotted_key(&self.spec.key)?;
        Ok(self.spec)
    }
}
