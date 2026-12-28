//! Validated cross-module metadata registry for discovery, schema checks, and runtime guards.

use erp_sdk_core::ProblemDetails;
use erp_sdk_metadata::{
    AccumulationRegisterSpec, CalculationRegisterSpec, CatalogSpec, DocumentSpec, InfoRegisterSpec,
    MetadataBundle, ModuleLinkSpec,
};

/// Collects and validates metadata objects contributed by all installed AiFina modules.
#[derive(Debug, Clone, Default)]
pub struct MetadataRegistry {
    bundle: MetadataBundle,
}

impl MetadataRegistry {
    /// Creates an empty registry.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Merges a module's [`MetadataBundle`] and re-validates referential integrity.
    pub fn merge_and_validate(
        &mut self,
        incoming: MetadataBundle,
    ) -> Result<String, ProblemDetails> {
        let mut candidate = self.bundle.clone();
        candidate.extend_from(incoming);
        let digest = candidate.validate()?;
        self.bundle = candidate;
        Ok(digest)
    }

    /// Returns a catalog specification by key.
    #[must_use]
    pub fn catalog(&self, key: &str) -> Option<&CatalogSpec> {
        self.bundle.catalogs.iter().find(|c| c.key == key)
    }

    /// Returns a document specification by key.
    #[must_use]
    pub fn document(&self, key: &str) -> Option<&DocumentSpec> {
        self.bundle.documents.iter().find(|d| d.key == key)
    }

    /// Returns an accumulation register specification by key.
    #[must_use]
    pub fn accumulation_register(&self, key: &str) -> Option<&AccumulationRegisterSpec> {
        self.bundle
            .accumulation_registers
            .iter()
            .find(|r| r.key == key)
    }

    /// Returns an info register specification by key.
    #[must_use]
    pub fn info_register(&self, key: &str) -> Option<&InfoRegisterSpec> {
        self.bundle.info_registers.iter().find(|r| r.key == key)
    }

    /// Returns a calculation register specification by key.
    #[must_use]
    pub fn calculation_register(&self, key: &str) -> Option<&CalculationRegisterSpec> {
        self.bundle
            .calculation_registers
            .iter()
            .find(|r| r.key == key)
    }

    /// Returns all registered module links originating from `source_entity`.
    #[must_use]
    pub fn links_from(&self, source_entity: &str) -> Vec<&ModuleLinkSpec> {
        self.bundle
            .module_links
            .iter()
            .filter(|l| l.source_entity == source_entity)
            .collect()
    }

    /// Returns the complete underlying [`MetadataBundle`].
    #[must_use]
    pub const fn bundle(&self) -> &MetadataBundle {
        &self.bundle
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builders::*;
    use erp_sdk_metadata::NumberResetScope;

    #[test]
    fn merges_and_validates_cross_entity_metadata() -> Result<(), Box<dyn std::error::Error>> {
        let mut reg = MetadataRegistry::new();
        let project = CatalogBuilder::new("enterprise.project", "Project")
            .hierarchical()
            .field(field_text("title", "Title", 120, true))
            .build()?;
        let backlog = AccumulationRegisterBuilder::new("enterprise.backlog", "Order Backlog")
            .balances()
            .forbid_negative()
            .dimension(field_ref("project", "Project", "enterprise.project", true))
            .money_resource("amount", "Amount")
            .build()?;
        let order = DocumentBuilder::new("enterprise.sales_order", "Sales Order")
            .numbering("SO-", true, NumberResetScope::Yearly, 6)
            .header_field(field_ref("project", "Project", "enterprise.project", false))
            .tabular_section(
                TabularSectionBuilder::new("lines", "Lines")
                    .field(field_money("total", "Line Total", true))
                    .min_rows(1)
                    .build(),
            )
            .posts_to_ledger()
            .target_register("enterprise.backlog")
            .build()?;

        let digest = reg.merge_and_validate(MetadataBundle {
            catalogs: vec![project],
            documents: vec![order],
            accumulation_registers: vec![backlog],
            ..MetadataBundle::default()
        })?;
        assert_eq!(digest.len(), 64);
        assert!(reg.document("enterprise.sales_order").is_some());
        assert!(reg.catalog("enterprise.project").is_some());
        Ok(())
    }
}
