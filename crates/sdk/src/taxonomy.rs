//! Canonical AiFina UI slots, navigation groups, personas, entitlement slots, and problem helper.

use erp_sdk_core::{AccessRequirement, MenuGroupDescriptor, ProblemDetails, UiSlotDeclaration};
use serde::{Deserialize, Serialize};

/// Current `aifina-sdk` crate version for compatibility checks.
pub const AIFINA_SDK_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Canonical AiFina UI extension slot identifiers.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AifinaSlot {
    /// Right header area of the sales invoice form (`doc.sales_invoice.header.right`).
    DocSalesInvoiceHeaderRight,
    /// Additional tab strip on the sales invoice form (`doc.sales_invoice.tabs`).
    DocSalesInvoiceTabs,
    /// Toolbar action strip on the sales invoice form (`doc.sales_invoice.toolbar`).
    DocSalesInvoiceToolbar,
    /// Right header area of the waybill form (`doc.waybill.header.right`).
    DocWaybillHeaderRight,
    /// Additional tab strip on the waybill form (`doc.waybill.tabs`).
    DocWaybillTabs,
    /// Fallback slot for deprecated/unknown document slots (`doc.common.extra_attributes`).
    DocCommonExtraAttributes,
    /// Extensions hub navigation area (`nav.extensions.hub`).
    NavExtensionsHub,
    /// First-party-only root sidebar tail (`nav.sidebar.after`).
    NavSidebarAfter,
    /// Top dashboard KPI/widget strip (`dashboard.top`).
    DashboardTop,
    /// Global header action bar (`header.actions`).
    HeaderActions,
    /// Custom dot-separated slot identifier (`2..=6` segments).
    Custom(String),
}

impl AifinaSlot {
    /// Returns the canonical dot-separated slot string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::DocSalesInvoiceHeaderRight => "doc.sales_invoice.header.right",
            Self::DocSalesInvoiceTabs => "doc.sales_invoice.tabs",
            Self::DocSalesInvoiceToolbar => "doc.sales_invoice.toolbar",
            Self::DocWaybillHeaderRight => "doc.waybill.header.right",
            Self::DocWaybillTabs => "doc.waybill.tabs",
            Self::DocCommonExtraAttributes => "doc.common.extra_attributes",
            Self::NavExtensionsHub => "nav.extensions.hub",
            Self::NavSidebarAfter => "nav.sidebar.after",
            Self::DashboardTop => "dashboard.top",
            Self::HeaderActions => "header.actions",
            Self::Custom(s) => s.as_str(),
        }
    }

    /// Returns all built-in host UI slot declarations enforced by [`crate::AifinaHost`].
    #[must_use]
    pub fn builtin_declarations() -> Vec<UiSlotDeclaration> {
        vec![
            UiSlotDeclaration {
                slot_id: Self::DocCommonExtraAttributes.as_str().to_owned(),
                description: "Fallback slot for document extra attributes".to_owned(),
                allow_third_party: true,
                deprecated: false,
                fallback_slot_id: None,
                max_contributions: 0,
            },
            UiSlotDeclaration {
                slot_id: Self::DocSalesInvoiceHeaderRight.as_str().to_owned(),
                description: "Sales invoice header right extension area".to_owned(),
                allow_third_party: true,
                deprecated: false,
                fallback_slot_id: Some(Self::DocCommonExtraAttributes.as_str().to_owned()),
                max_contributions: 8,
            },
            UiSlotDeclaration {
                slot_id: Self::DocSalesInvoiceTabs.as_str().to_owned(),
                description: "Sales invoice extra tabs".to_owned(),
                allow_third_party: true,
                deprecated: false,
                fallback_slot_id: Some(Self::DocCommonExtraAttributes.as_str().to_owned()),
                max_contributions: 8,
            },
            UiSlotDeclaration {
                slot_id: Self::DocSalesInvoiceToolbar.as_str().to_owned(),
                description: "Sales invoice toolbar actions".to_owned(),
                allow_third_party: true,
                deprecated: false,
                fallback_slot_id: Some(Self::DocCommonExtraAttributes.as_str().to_owned()),
                max_contributions: 6,
            },
            UiSlotDeclaration {
                slot_id: Self::DocWaybillHeaderRight.as_str().to_owned(),
                description: "Waybill header right extension area".to_owned(),
                allow_third_party: true,
                deprecated: false,
                fallback_slot_id: Some(Self::DocCommonExtraAttributes.as_str().to_owned()),
                max_contributions: 8,
            },
            UiSlotDeclaration {
                slot_id: Self::DocWaybillTabs.as_str().to_owned(),
                description: "Waybill extra tabs".to_owned(),
                allow_third_party: true,
                deprecated: false,
                fallback_slot_id: Some(Self::DocCommonExtraAttributes.as_str().to_owned()),
                max_contributions: 8,
            },
            UiSlotDeclaration {
                slot_id: Self::NavExtensionsHub.as_str().to_owned(),
                description: "Extensions hub navigation area".to_owned(),
                allow_third_party: true,
                deprecated: false,
                fallback_slot_id: None,
                max_contributions: 0,
            },
            UiSlotDeclaration {
                slot_id: Self::NavSidebarAfter.as_str().to_owned(),
                description: "Root sidebar slot reserved for first-party modules".to_owned(),
                allow_third_party: false,
                deprecated: false,
                fallback_slot_id: None,
                max_contributions: 0,
            },
            UiSlotDeclaration {
                slot_id: Self::DashboardTop.as_str().to_owned(),
                description: "Dashboard top widget strip".to_owned(),
                allow_third_party: true,
                deprecated: false,
                fallback_slot_id: None,
                max_contributions: 6,
            },
            UiSlotDeclaration {
                slot_id: Self::HeaderActions.as_str().to_owned(),
                description: "Header global actions".to_owned(),
                allow_third_party: true,
                deprecated: false,
                fallback_slot_id: None,
                max_contributions: 6,
            },
        ]
    }
}

/// Canonical top-level navigation menu groups in AiFina.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AifinaNavGroup {
    /// Core operations & sales.
    Operations,
    /// General ledger & chart of accounts.
    Ledger,
    /// Banking, payments & cash management.
    Treasury,
    /// Tax & statutory compliance.
    Tax,
    /// Primary documents & archive.
    Documents,
    /// Reports & analytics.
    Analytics,
    /// Installed extensions & marketplace hub.
    Extensions,
    /// Organization & platform administration.
    Admin,
    /// Custom group identifier.
    Custom(String),
}

impl AifinaNavGroup {
    /// Returns the canonical group identifier string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Operations => "operations",
            Self::Ledger => "ledger",
            Self::Treasury => "treasury",
            Self::Tax => "tax",
            Self::Documents => "documents",
            Self::Analytics => "analytics",
            Self::Extensions => "extensions",
            Self::Admin => "admin",
            Self::Custom(s) => s.as_str(),
        }
    }

    /// Returns the declarative menu group descriptor.
    #[must_use]
    pub fn descriptor(&self) -> MenuGroupDescriptor {
        let (title, order, icon) = match self {
            Self::Operations => ("Operations", 10, "briefcase"),
            Self::Ledger => ("Ledger", 20, "book"),
            Self::Treasury => ("Treasury", 30, "landmark"),
            Self::Tax => ("Tax", 40, "shield"),
            Self::Documents => ("Documents", 50, "file-text"),
            Self::Analytics => ("Analytics", 60, "bar-chart"),
            Self::Extensions => ("Extensions", 70, "puzzle"),
            Self::Admin => ("Admin", 80, "settings"),
            Self::Custom(s) => (s.as_str(), 90, "layers"),
        };
        MenuGroupDescriptor {
            id: self.as_str().to_owned(),
            title: title.to_owned(),
            icon: Some(icon.to_owned()),
            order,
            access: AccessRequirement::authenticated(),
        }
    }

    /// Returns all standard built-in AiFina navigation groups.
    #[must_use]
    pub fn builtins() -> Vec<MenuGroupDescriptor> {
        [
            Self::Operations,
            Self::Ledger,
            Self::Treasury,
            Self::Tax,
            Self::Documents,
            Self::Analytics,
            Self::Extensions,
            Self::Admin,
        ]
        .iter()
        .map(Self::descriptor)
        .collect()
    }
}

/// Built-in AiFina persona identifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AifinaPersona {
    /// Business owner persona.
    Owner,
    /// Chief accountant persona.
    ChiefAccountant,
    /// Primary document accountant persona.
    PrimaryAccountant,
    /// Organization administrator persona.
    OrgAdmin,
    /// Instance administrator persona.
    InstanceAdmin,
    /// Treasury / payment operator persona.
    TreasuryOperator,
    /// Payroll specialist persona.
    PayrollSpecialist,
    /// Read-only auditor persona.
    Auditor,
}

impl AifinaPersona {
    /// Returns the canonical persona slug string.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::ChiefAccountant => "chief_accountant",
            Self::PrimaryAccountant => "primary_accountant",
            Self::OrgAdmin => "org_admin",
            Self::InstanceAdmin => "instance_admin",
            Self::TreasuryOperator => "treasury_operator",
            Self::PayrollSpecialist => "payroll_specialist",
            Self::Auditor => "auditor",
        }
    }
}

/// Canonical commercial entitlement slots for AiFina modules.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AifinaEntitlementSlot {
    /// Core AiFina platform.
    AppCore,
    /// Enterprise vertical configuration.
    ConfEnterprise,
    /// Trade vertical configuration.
    ConfTrade,
    /// Payroll vertical configuration.
    ConfPayroll,
    /// Construction vertical configuration.
    ConfConstruction,
    /// Holding consolidation configuration.
    ConfHolding,
    /// Marketplaces vertical configuration.
    ConfMarketplaces,
    /// AI assistant module.
    ModAiAssistant,
    /// Studio low-code module.
    ModStudio,
    /// Advanced analytics module.
    ModAnalytics,
    /// Custom entitlement slot key.
    Custom(String),
}

impl AifinaEntitlementSlot {
    /// Returns the canonical entitlement slot identifier string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::AppCore => "app:aifina_core",
            Self::ConfEnterprise => "conf:enterprise",
            Self::ConfTrade => "conf:trade",
            Self::ConfPayroll => "conf:payroll",
            Self::ConfConstruction => "conf:construction",
            Self::ConfHolding => "conf:holding",
            Self::ConfMarketplaces => "conf:marketplaces",
            Self::ModAiAssistant => "mod:ai_assistant",
            Self::ModStudio => "mod:studio",
            Self::ModAnalytics => "mod:analytics",
            Self::Custom(s) => s.as_str(),
        }
    }
}

/// Builds an AiFina-branded RFC 9457 [`ProblemDetails`] (`urn:aifina:problem:*`).
#[must_use]
pub fn aifina_problem(code: &str, status: u16, detail: impl Into<String>) -> ProblemDetails {
    let urn_suffix = code
        .strip_prefix("aifina.")
        .unwrap_or(code)
        .replace('.', ":")
        .replace('_', "-");
    let mut problem = ProblemDetails::from_code(code, detail).with_status(status);
    problem.problem_type = format!("urn:aifina:problem:{urn_suffix}");
    problem
}
