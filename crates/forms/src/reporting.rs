//! Fluent builders for analytical analytical reports and printable document templates.

use erp_sdk_core::{AccessRequirement, ProblemDetails};
use erp_sdk_metadata::reporting::{
    PrintOutputFormat, PrintTemplateSpec, ReportAggregate, ReportFilterSpec, ReportMeasureSpec,
    ReportSpec,
};
use erp_sdk_metadata::schema::FieldType;

/// Fluent builder for [`ReportSpec`].
pub struct ReportDefinitionBuilder {
    spec: ReportSpec,
}

impl ReportDefinitionBuilder {
    /// Starts a report definition backed by `source_key`.
    #[must_use]
    pub fn new(key: &str, title: &str, source_key: &str) -> Self {
        Self {
            spec: ReportSpec {
                key: key.to_owned(),
                title: title.to_owned(),
                source_key: source_key.to_owned(),
                dimensions: Vec::new(),
                measures: Vec::new(),
                filters: Vec::new(),
                formats: vec!["json".to_owned(), "xlsx".to_owned()],
                access: AccessRequirement::authenticated(),
            },
        }
    }

    /// Adds a grouping dimension key.
    #[must_use]
    pub fn dimension(mut self, key: &str) -> Self {
        self.spec.dimensions.push(key.to_owned());
        self
    }

    /// Adds an aggregated measure.
    #[must_use]
    pub fn measure(mut self, key: &str, label: &str, aggregate: ReportAggregate) -> Self {
        self.spec.measures.push(ReportMeasureSpec {
            key: key.to_owned(),
            label: label.to_owned(),
            aggregate,
        });
        self
    }

    /// Adds a report filter parameter.
    #[must_use]
    pub fn filter(mut self, key: &str, label: &str, field_type: FieldType, required: bool) -> Self {
        self.spec.filters.push(ReportFilterSpec {
            key: key.to_owned(),
            label: label.to_owned(),
            field_type,
            required,
        });
        self
    }

    /// Sets supported output format tokens.
    #[must_use]
    pub fn formats(mut self, formats: &[&str]) -> Self {
        self.spec.formats = formats.iter().map(|s| (*s).to_owned()).collect();
        self
    }

    /// Sets required access guard.
    #[must_use]
    pub fn access(mut self, access: AccessRequirement) -> Self {
        self.spec.access = access;
        self
    }

    /// Validates and builds the [`ReportSpec`].
    pub fn build(self) -> Result<ReportSpec, ProblemDetails> {
        erp_sdk_metadata::validate_dotted_key(&self.spec.key)?;
        if self.spec.source_key.trim().is_empty() {
            return Err(ProblemDetails::from_code(
                "aifina.validation.invalid_payload",
                "report source_key must be non-empty",
            )
            .with_status(400));
        }
        Ok(self.spec)
    }
}

/// Fluent builder for [`PrintTemplateSpec`].
pub struct PrintTemplateBuilder {
    spec: PrintTemplateSpec,
}

impl PrintTemplateBuilder {
    /// Starts a print template definition.
    #[must_use]
    pub fn new(template_key: &str, title: &str, template_source_ref: &str) -> Self {
        Self {
            spec: PrintTemplateSpec {
                template_key: template_key.to_owned(),
                title: title.to_owned(),
                doc_kinds: Vec::new(),
                formats: vec![PrintOutputFormat::PdfA2u],
                template_source_ref: template_source_ref.to_owned(),
                required_params: Vec::new(),
                access: AccessRequirement::authenticated(),
            },
        }
    }

    /// Attaches a supported document kind.
    #[must_use]
    pub fn for_doc_kind(mut self, doc_kind: &str) -> Self {
        self.spec.doc_kinds.push(doc_kind.to_owned());
        self
    }

    /// Configures supported output formats.
    #[must_use]
    pub fn formats(mut self, formats: &[PrintOutputFormat]) -> Self {
        self.spec.formats = formats.to_vec();
        self
    }

    /// Declares a required template parameter key.
    #[must_use]
    pub fn required_param(mut self, param: &str) -> Self {
        self.spec.required_params.push(param.to_owned());
        self
    }

    /// Sets required access guard.
    #[must_use]
    pub fn access(mut self, access: AccessRequirement) -> Self {
        self.spec.access = access;
        self
    }

    /// Validates and builds the [`PrintTemplateSpec`].
    pub fn build(self) -> Result<PrintTemplateSpec, ProblemDetails> {
        erp_sdk_metadata::validate_dotted_key(&self.spec.template_key)?;
        if self.spec.template_source_ref.trim().is_empty() {
            return Err(ProblemDetails::from_code(
                "aifina.validation.invalid_payload",
                "print template_source_ref must be non-empty",
            )
            .with_status(400));
        }
        Ok(self.spec)
    }
}
