//! Read-only agent/MCP index derived from verified G36a docs rows (`aifina-sdk`, G36c).
//!
//! Strictly separates:
//! 1. `articleRef` — immutable documentation link (`docs://...`),
//! 2. `declaredTool` — MCP tool description checked against the installed catalog,
//! 3. `permittedAction` — command permission metadata for a role (`doc.primary.draft`).
//!
//! Invariants enforced across all operations:
//! - The index never adds tools beyond the installed MCP tool catalog.
//! - The index never grants permissions.
//! - Unknown tool versions are marked `UnknownVersion` with `callable = false` and never invoked.
//! - Searching the index never executes `ent.order.save` or invokes any MCP tool.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::docs_index::{DocsIndexSnapshot, ENT_ORDER_SAVE_ABILITY, ENT_ORDER_SAVE_COMMAND};

/// Installed MCP tool name used for SDK path inspection in A2.
pub const DEFAULT_INSPECT_TOOL_NAME: &str = "aifina_inspect_sdk";

/// Installed developer MCP tool catalog pinned by `aifina@455fb1e0a33e`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct McpToolCatalog {
    /// Source JSON Schema path inside `aifina`.
    pub schema_path: String,
    /// Installed catalog version (`"v1"`).
    pub version: String,
    /// SHA-256 hex digest of the installed JSON Schema file.
    pub schema_sha256: String,
    /// Consumer (`aifina`) commit SHA where the catalog was verified.
    pub source_rev: String,
    /// Exact allowlist of installed MCP tool names.
    pub tools: Vec<String>,
}

/// Verification state of a declared MCP tool relative to the installed catalog.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentToolStatus {
    /// Tool name, version, and schema digest match the installed catalog.
    Known,
    /// Tool version or schema digest does not match the installed catalog; invocation is blocked.
    UnknownVersion,
    /// Entry references a command or foreign name that is not an installed MCP tool.
    NotAnMcpTool,
}

/// Documentation link component inside an [`AgentIndexEntry`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentArticleRef {
    /// Canonical immutable URI (`docs://aifina/A2/ru/ent.order.save/v1.1.0`).
    pub canonical_uri: String,
    /// Repo-relative markdown path.
    pub path: String,
    /// Article version (`1.0.0`, `1.1.0`).
    pub article_version: String,
    /// SHA-256 hex digest of the markdown file.
    pub content_sha256: String,
    /// Whether the article is readable for the evaluated caller.
    pub readable: bool,
    /// Support state from the source docs index row.
    pub support_state: String,
}

/// Declared MCP tool component inside an [`AgentIndexEntry`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentDeclaredTool {
    /// Declared MCP tool name (`aifina_inspect_sdk`).
    pub name: String,
    /// Declared tool schema version (`"v1"`).
    pub declared_version: String,
    /// Declared tool schema SHA-256 digest.
    pub schema_sha256: String,
    /// Status relative to the installed [`McpToolCatalog`].
    pub status: AgentToolStatus,
    /// Whether the declared tool is read-only.
    pub read_only: bool,
    /// Whether calling is permitted in this record (`false` for read-only index and unknown versions).
    pub callable: bool,
    /// Explicit limitation note (e.g., OpenAPI paths only in A2).
    pub limitation: String,
}

/// Effectively permitted action component inside an [`AgentIndexEntry`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentPermittedAction {
    /// Underlying command key (`ent.order.save`).
    pub command_key: String,
    /// Ability required by the host (`doc.primary.draft`).
    pub required_ability: String,
    /// Whether the role holds `required_ability` (always `false` in the static index).
    pub allowed: bool,
    /// Always `false` for search/index reads.
    pub executes_command: bool,
    /// Explanation of why action is permitted or withheld.
    pub reason: String,
}

/// Single agent-facing record derived from a verified [`crate::docs_index::DocsIndexEntry`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentIndexEntry {
    /// Stable entry identifier (identical to source docs index row).
    pub entry_id: String,
    /// Stable operation key (`ent.order.save`).
    pub operation_key: String,
    /// Installed SDK release (`A1`, `A2`).
    pub sdk_release: String,
    /// Documentation language (`ru`, `en`).
    pub language: String,
    /// Searchable keywords copied from the docs row.
    pub keywords: Vec<String>,
    /// Documentation link component.
    pub article_ref: AgentArticleRef,
    /// Declared MCP tool component.
    pub declared_tool: AgentDeclaredTool,
    /// Permitted action metadata component.
    pub permitted_action: AgentPermittedAction,
}

/// Complete local read-only agent index snapshot (`contracts/aifina-a2-agent-index-v1.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentIndexSnapshot {
    /// Schema version (`1`).
    pub agent_index_schema_version: u32,
    /// Snapshot identifier.
    pub snapshot_id: String,
    /// Source docs snapshot identifier from G36a.
    pub derived_from_docs_snapshot: String,
    /// Owner (`aifina-sdk`).
    pub owner: String,
    /// Product key (`aifina`).
    pub product: String,
    /// Active SDK release (`A2`).
    pub sdk_release: String,
    /// Must remain `false`.
    pub adds_tools: bool,
    /// Must remain `false`.
    pub grants_permissions: bool,
    /// Must remain `false`.
    pub search_executes_command: bool,
    /// Pinned installed MCP tool catalog.
    pub installed_mcp_catalog: McpToolCatalog,
    /// Derived agent records.
    pub entries: Vec<AgentIndexEntry>,
}

/// Search request issued by an agent against the local read-only index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentSearchRequest<'a> {
    /// SDK release filter (`A1`, `A2`).
    pub sdk_release: &'a str,
    /// Language filter (`ru`, `en`).
    pub language: &'a str,
    /// Search query (`"Куратор"`, `"ent.order.save"`, etc.).
    pub query: &'a str,
    /// Caller role (`"order_manager"`, `"readonly"`, `"viewer"`, `"denied"`, ...).
    pub role: &'a str,
    /// Whether the caller may read documentation metadata.
    pub can_read: bool,
    /// Whether the caller holds `doc.primary.draft`.
    pub can_edit: bool,
}

/// Read-only audit entry recorded during search verification (proves 0 command/tool calls).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentInvocationLog {
    /// Entry identifier matched by search.
    pub entry_id: String,
    /// Whether a tool was invoked (always `false`).
    pub tool_invoked: bool,
    /// Whether a command was executed (always `false`).
    pub command_executed: bool,
    /// Declared tool status observed at search time.
    pub observed_tool_status: AgentToolStatus,
}

/// Search response returned by [`search_agent_index`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentSearchResponse {
    /// Evaluated matching records with separated article/tool/action views.
    pub matches: Vec<AgentIndexEntry>,
    /// Number of MCP tool invocations executed during this search (always `0`).
    pub tool_invocation_count: usize,
    /// Number of backend commands executed during this search (always `0`).
    pub command_execution_count: usize,
}

/// Validation errors for the agent MCP index (G36c).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum AgentIndexError {
    /// Agent index attempted to add tools or grant permissions.
    #[error("agent index violates read-only invariant: {0}")]
    ReadOnlyInvariantViolated(&'static str),
    /// Declared tool is not in the installed MCP catalog.
    #[error("foreign or unknown MCP tool '{0}' is not in installed catalog")]
    ForeignToolForbidden(String),
    /// A command key (e.g. `ent.order.save`) was disguised as an MCP tool.
    #[error("command key '{0}' must not be registered as an MCP tool")]
    CommandAsToolForbidden(String),
    /// Unknown/mismatched tool version was illegally marked callable.
    #[error("tool '{name}' version '{version}' is unverified and must not be callable")]
    UnverifiedToolCallableForbidden {
        /// Tool name.
        name: String,
        /// Unverified version label.
        version: String,
    },
    /// Permitted action illegally claimed `executesCommand = true`.
    #[error("agent index entry '{0}' must not execute commands")]
    ExecutionFlagForbidden(String),
}

/// Derives a read-only [`AgentIndexSnapshot`] from a verified G36a [`DocsIndexSnapshot`] and the
/// installed [`McpToolCatalog`].
pub fn build_agent_index_from_docs(
    docs: &DocsIndexSnapshot,
    catalog: &McpToolCatalog,
) -> Result<AgentIndexSnapshot, AgentIndexError> {
    if !catalog.tools.iter().any(|t| t == DEFAULT_INSPECT_TOOL_NAME) {
        return Err(AgentIndexError::ForeignToolForbidden(
            DEFAULT_INSPECT_TOOL_NAME.to_owned(),
        ));
    }

    let entries = docs
        .entries
        .iter()
        .map(|row| AgentIndexEntry {
            entry_id: row.entry_id.clone(),
            operation_key: row.operation_key.clone(),
            sdk_release: row.sdk_release.clone(),
            language: row.language.clone(),
            keywords: row.keywords.clone(),
            article_ref: AgentArticleRef {
                canonical_uri: row.article.canonical_uri.clone(),
                path: row.article.path.clone(),
                article_version: row.article_version.clone(),
                content_sha256: row.article.content_sha256.clone(),
                readable: true,
                support_state: row.support_state.clone(),
            },
            declared_tool: AgentDeclaredTool {
                name: DEFAULT_INSPECT_TOOL_NAME.to_owned(),
                declared_version: catalog.version.clone(),
                schema_sha256: catalog.schema_sha256.clone(),
                status: AgentToolStatus::Known,
                read_only: true,
                callable: false,
                limitation:
                    "aifina_inspect_sdk searches OpenAPI paths only and does not expose command ent.order.save"
                        .to_owned(),
            },
            permitted_action: AgentPermittedAction {
                command_key: row.operation_key.clone(),
                required_ability: row.required_ability.clone(),
                allowed: false,
                executes_command: false,
                reason: "Static read-only index never grants or executes ent.order.save."
                    .to_owned(),
            },
        })
        .collect();

    Ok(AgentIndexSnapshot {
        agent_index_schema_version: 1,
        snapshot_id: format!(
            "aifina-{}-agent-index-v1-{}",
            docs.sdk_release.to_ascii_lowercase(),
            docs.consumer_baseline
                .rev
                .chars()
                .take(12)
                .collect::<String>()
        ),
        derived_from_docs_snapshot: docs.snapshot_id.clone(),
        owner: docs.owner.clone(),
        product: docs.product.clone(),
        sdk_release: docs.sdk_release.clone(),
        adds_tools: false,
        grants_permissions: false,
        search_executes_command: false,
        installed_mcp_catalog: catalog.clone(),
        entries,
    })
}

/// Validates a single [`AgentIndexEntry`] against the installed [`McpToolCatalog`].
pub fn validate_agent_index_entry(
    entry: &AgentIndexEntry,
    catalog: &McpToolCatalog,
) -> Result<(), AgentIndexError> {
    if entry.permitted_action.executes_command {
        return Err(AgentIndexError::ExecutionFlagForbidden(
            entry.entry_id.clone(),
        ));
    }
    if entry.declared_tool.name == ENT_ORDER_SAVE_COMMAND {
        return Err(AgentIndexError::CommandAsToolForbidden(
            entry.declared_tool.name.clone(),
        ));
    }
    let known_tools: BTreeSet<&str> = catalog.tools.iter().map(String::as_str).collect();
    if !known_tools.contains(entry.declared_tool.name.as_str()) {
        return Err(AgentIndexError::ForeignToolForbidden(
            entry.declared_tool.name.clone(),
        ));
    }
    let version_matches = entry.declared_tool.declared_version == catalog.version
        && entry.declared_tool.schema_sha256 == catalog.schema_sha256;
    if !version_matches && entry.declared_tool.callable {
        return Err(AgentIndexError::UnverifiedToolCallableForbidden {
            name: entry.declared_tool.name.clone(),
            version: entry.declared_tool.declared_version.clone(),
        });
    }
    Ok(())
}

/// Validates the entire [`AgentIndexSnapshot`] invariants and every entry against `catalog`.
pub fn validate_agent_index_snapshot(
    snapshot: &AgentIndexSnapshot,
    catalog: &McpToolCatalog,
) -> Result<(), AgentIndexError> {
    if snapshot.adds_tools {
        return Err(AgentIndexError::ReadOnlyInvariantViolated("addsTools"));
    }
    if snapshot.grants_permissions {
        return Err(AgentIndexError::ReadOnlyInvariantViolated(
            "grantsPermissions",
        ));
    }
    if snapshot.search_executes_command {
        return Err(AgentIndexError::ReadOnlyInvariantViolated(
            "searchExecutesCommand",
        ));
    }
    let allowed: BTreeSet<&str> = catalog.tools.iter().map(String::as_str).collect();
    for tool in &snapshot.installed_mcp_catalog.tools {
        if !allowed.contains(tool.as_str()) {
            return Err(AgentIndexError::ForeignToolForbidden(tool.clone()));
        }
    }
    for entry in &snapshot.entries {
        validate_agent_index_entry(entry, catalog)?;
    }
    Ok(())
}

/// Evaluates an [`AgentIndexEntry`] for a caller role against the installed [`McpToolCatalog`].
///
/// Unknown versions are marked [`AgentToolStatus::UnknownVersion`] with `callable = false` and
/// `permitted_action.allowed = false`. Roles without `doc.primary.draft` retain read-only access
/// to the article (unless `denied` / `!can_read`) while `permitted_action.allowed` remains `false`.
#[must_use]
pub fn evaluate_agent_record(
    entry: &AgentIndexEntry,
    catalog: &McpToolCatalog,
    role: &str,
    can_read: bool,
    can_edit: bool,
) -> AgentIndexEntry {
    let mut out = entry.clone();
    let installed: BTreeSet<&str> = catalog.tools.iter().map(String::as_str).collect();
    let readable = can_read && role != "denied";
    out.article_ref.readable = readable;
    out.permitted_action.executes_command = false;

    if out.declared_tool.name == ENT_ORDER_SAVE_COMMAND
        || !installed.contains(out.declared_tool.name.as_str())
    {
        out.declared_tool.status = AgentToolStatus::NotAnMcpTool;
        out.declared_tool.callable = false;
        out.permitted_action.allowed = false;
        out.permitted_action.reason =
            "Declared tool is not present in installed MCP catalog; invocation blocked.".to_owned();
        return out;
    }

    let version_matches = out.declared_tool.declared_version == catalog.version
        && out.declared_tool.schema_sha256 == catalog.schema_sha256;
    if !version_matches {
        out.declared_tool.status = AgentToolStatus::UnknownVersion;
        out.declared_tool.callable = false;
        out.permitted_action.allowed = false;
        out.permitted_action.reason = format!(
            "Declared tool version '{}' does not match installed version '{}'; marked unknown_version without calling.",
            out.declared_tool.declared_version, catalog.version
        );
        return out;
    }

    out.declared_tool.status = AgentToolStatus::Known;
    // Search index never triggers direct execution.
    out.declared_tool.callable = false;

    if !readable {
        out.permitted_action.allowed = false;
        out.permitted_action.reason = format!("Role '{role}' cannot read SDK metadata.");
    } else if !can_edit || matches!(role, "readonly" | "viewer") {
        out.permitted_action.allowed = false;
        out.permitted_action.reason =
            format!("Role '{role}' lacks {ENT_ORDER_SAVE_ABILITY}; mutating command is withheld.");
    } else {
        out.permitted_action.allowed = true;
        out.permitted_action.reason = format!(
            "Role '{role}' holds {ENT_ORDER_SAVE_ABILITY} (metadata only; search does not execute command)."
        );
    }
    out
}

/// Performs a strictly read-only search over `snapshot` scoped to `req.sdk_release` and
/// `req.language`. Never invokes any MCP tool or executes `ent.order.save`.
pub fn search_agent_index(
    snapshot: &AgentIndexSnapshot,
    catalog: &McpToolCatalog,
    req: &AgentSearchRequest<'_>,
    log: &mut Vec<AgentInvocationLog>,
) -> Result<AgentSearchResponse, AgentIndexError> {
    if snapshot.adds_tools {
        return Err(AgentIndexError::ReadOnlyInvariantViolated("addsTools"));
    }
    if snapshot.grants_permissions {
        return Err(AgentIndexError::ReadOnlyInvariantViolated(
            "grantsPermissions",
        ));
    }
    if snapshot.search_executes_command {
        return Err(AgentIndexError::ReadOnlyInvariantViolated(
            "searchExecutesCommand",
        ));
    }

    let needle = req.query.to_lowercase();
    let mut matches = Vec::new();
    for entry in &snapshot.entries {
        if entry.sdk_release != req.sdk_release || entry.language != req.language {
            continue;
        }
        let hit = entry.operation_key.to_lowercase().contains(&needle)
            || entry
                .keywords
                .iter()
                .any(|kw| kw.to_lowercase().contains(&needle));
        if !hit {
            continue;
        }
        let evaluated = evaluate_agent_record(entry, catalog, req.role, req.can_read, req.can_edit);
        log.push(AgentInvocationLog {
            entry_id: evaluated.entry_id.clone(),
            tool_invoked: false,
            command_executed: false,
            observed_tool_status: evaluated.declared_tool.status,
        });
        matches.push(evaluated);
    }

    Ok(AgentSearchResponse {
        matches,
        tool_invocation_count: 0,
        command_execution_count: 0,
    })
}
