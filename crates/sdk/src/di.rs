//! Configuration-driven DI override helpers for AiFina hosts and modules.

use std::any::Any;
use std::collections::BTreeMap;
use std::marker::PhantomData;
use std::sync::Arc;

use erp_sdk_core::{ModuleId, ProblemDetails};
use erp_sdk_runtime::{OverrideSource, RuntimeConfig, ServiceContainer};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Declarative AiFina runtime configuration for feature flags, settings, and DI overrides.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AifinaRuntimeConfig {
    /// Global feature flag overrides (`flag_key -> enabled`).
    #[serde(default)]
    pub feature_flags: BTreeMap<String, bool>,
    /// Per-module settings (`module_id -> { setting_key -> value }`).
    #[serde(default)]
    pub module_settings: BTreeMap<String, BTreeMap<String, Value>>,
    /// Explicit service implementation overrides (`service_key -> impl_name`).
    #[serde(default)]
    pub service_overrides: BTreeMap<String, String>,
}

impl From<AifinaRuntimeConfig> for RuntimeConfig {
    fn from(cfg: AifinaRuntimeConfig) -> Self {
        Self {
            feature_flags: cfg.feature_flags,
            module_settings: cfg.module_settings,
            service_overrides: cfg.service_overrides,
        }
    }
}

/// Typed extension-point descriptor wrapping a DI `service_key` and trait type `T`.
#[derive(Debug)]
pub struct ExtensionPoint<T: Any + Send + Sync + ?Sized> {
    service_key: &'static str,
    _marker: PhantomData<fn() -> Arc<T>>,
}

impl<T: Any + Send + Sync + ?Sized> Clone for ExtensionPoint<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T: Any + Send + Sync + ?Sized> Copy for ExtensionPoint<T> {}

impl<T: Any + Send + Sync + ?Sized> ExtensionPoint<T> {
    /// Declares a named extension point for service trait `T`.
    #[must_use]
    pub const fn new(service_key: &'static str) -> Self {
        Self {
            service_key,
            _marker: PhantomData,
        }
    }

    /// Returns the logical DI service key.
    #[must_use]
    pub const fn key(self) -> &'static str {
        self.service_key
    }

    /// Registers a default implementation.
    pub fn register_default(
        self,
        container: &ServiceContainer,
        implementation: Arc<T>,
    ) -> Result<(), ProblemDetails> {
        container.register_default(self.service_key, implementation)
    }

    /// Registers a named module-provided implementation.
    pub fn register_module_impl(
        self,
        container: &ServiceContainer,
        module_id: ModuleId,
        impl_name: impl Into<String>,
        implementation: Arc<T>,
    ) -> Result<(), ProblemDetails> {
        container.register_named(
            self.service_key,
            impl_name,
            OverrideSource::Module(module_id),
            implementation,
        )
    }

    /// Registers a named config-tier override implementation and activates it.
    pub fn register_config_override(
        self,
        container: &ServiceContainer,
        impl_name: impl Into<String>,
        implementation: Arc<T>,
    ) -> Result<(), ProblemDetails> {
        let name = impl_name.into();
        container.register_named(
            self.service_key,
            name.clone(),
            OverrideSource::Config(name.clone()),
            implementation,
        )?;
        container.select_override(self.service_key, name)
    }

    /// Resolves the active implementation from `container`.
    #[must_use]
    pub fn resolve(self, container: &ServiceContainer) -> Option<Arc<T>> {
        container.resolve::<T>()
    }

    /// Resolves the active implementation or returns an RFC 9457 error.
    pub fn resolve_required(self, container: &ServiceContainer) -> Result<Arc<T>, ProblemDetails> {
        container.resolve_required::<T>(self.service_key)
    }
}
