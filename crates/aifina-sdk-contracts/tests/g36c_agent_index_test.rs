//! Integration tests for G36c read-only agent/MCP index derived from G36a rows.

use aifina_sdk_contracts::{
    AgentIndexError, AgentIndexSnapshot, AgentSearchRequest, AgentToolStatus,
    COMPATIBLE_A2_RU_ORDER_URI, DocsIndexSnapshot, ENT_ORDER_SAVE_ABILITY,
    build_agent_index_from_docs, evaluate_agent_record, search_agent_index,
    validate_agent_index_entry, validate_agent_index_snapshot,
};

const DOCS_INDEX_JSON: &str = include_str!("../../../contracts/aifina-a2-docs-index-v1.json");
const AGENT_INDEX_JSON: &str = include_str!("../../../contracts/aifina-a2-agent-index-v1.json");

fn load_pair() -> Result<(DocsIndexSnapshot, AgentIndexSnapshot), Box<dyn std::error::Error>> {
    let docs: DocsIndexSnapshot = serde_json::from_str(DOCS_INDEX_JSON)?;
    let agent: AgentIndexSnapshot = serde_json::from_str(AGENT_INDEX_JSON)?;
    Ok((docs, agent))
}

#[test]
fn agent_index_is_derived_from_same_docs_rows_and_preserves_invariants()
-> Result<(), Box<dyn std::error::Error>> {
    let (docs, agent) = load_pair()?;
    let catalog = agent.installed_mcp_catalog.clone();

    assert_eq!(catalog.version, "v1");
    assert_eq!(catalog.tools.len(), 15);
    assert!(!agent.adds_tools);
    assert!(!agent.grants_permissions);
    assert!(!agent.search_executes_command);

    let rebuilt = build_agent_index_from_docs(&docs, &catalog)?;
    assert_eq!(rebuilt, agent);

    validate_agent_index_snapshot(&agent, &catalog)?;
    for entry in &agent.entries {
        assert!(!entry.declared_tool.callable);
        assert!(entry.declared_tool.read_only);
        assert!(!entry.permitted_action.allowed);
        assert!(!entry.permitted_action.executes_command);
        assert_eq!(
            entry.permitted_action.required_ability,
            ENT_ORDER_SAVE_ABILITY
        );
    }
    Ok(())
}

#[test]
fn search_separates_article_tool_and_action_without_executing_commands()
-> Result<(), Box<dyn std::error::Error>> {
    let (_, agent) = load_pair()?;
    let catalog = agent.installed_mcp_catalog.clone();
    let mut log = Vec::new();

    // Authorized role: action metadata allowed=true, yet search executes zero commands/tools.
    let auth = search_agent_index(
        &agent,
        &catalog,
        &AgentSearchRequest {
            sdk_release: "A2",
            language: "ru",
            query: "Куратор",
            role: "order_manager",
            can_read: true,
            can_edit: true,
        },
        &mut log,
    )?;
    assert_eq!(auth.matches.len(), 1);
    assert_eq!(auth.tool_invocation_count, 0);
    assert_eq!(auth.command_execution_count, 0);
    let m = &auth.matches[0];
    assert_eq!(m.article_ref.canonical_uri, COMPATIBLE_A2_RU_ORDER_URI);
    assert!(m.article_ref.readable);
    assert_eq!(m.declared_tool.status, AgentToolStatus::Known);
    assert!(!m.declared_tool.callable);
    assert!(m.permitted_action.allowed);
    assert!(!m.permitted_action.executes_command);

    // Readonly role: article stays readable, action withheld citing doc.primary.draft.
    let ro = search_agent_index(
        &agent,
        &catalog,
        &AgentSearchRequest {
            sdk_release: "A2",
            language: "ru",
            query: "ent.order.save",
            role: "readonly",
            can_read: true,
            can_edit: false,
        },
        &mut log,
    )?;
    assert_eq!(ro.matches.len(), 1);
    assert!(ro.matches[0].article_ref.readable);
    assert!(!ro.matches[0].permitted_action.allowed);
    assert!(
        ro.matches[0]
            .permitted_action
            .reason
            .contains(ENT_ORDER_SAVE_ABILITY)
    );
    assert_eq!(ro.command_execution_count, 0);

    // Denied role: neither article nor action allowed, zero invocations.
    let denied = search_agent_index(
        &agent,
        &catalog,
        &AgentSearchRequest {
            sdk_release: "A2",
            language: "ru",
            query: "ent.order.save",
            role: "denied",
            can_read: false,
            can_edit: false,
        },
        &mut log,
    )?;
    assert_eq!(denied.matches.len(), 1);
    assert!(!denied.matches[0].article_ref.readable);
    assert!(!denied.matches[0].permitted_action.allowed);
    assert_eq!(denied.tool_invocation_count, 0);
    assert_eq!(denied.command_execution_count, 0);

    assert_eq!(log.len(), 3);
    assert!(log.iter().all(|e| !e.tool_invoked && !e.command_executed));
    Ok(())
}

#[test]
fn unknown_version_foreign_tool_and_invariant_tampers_are_blocked()
-> Result<(), Box<dyn std::error::Error>> {
    let (_, agent) = load_pair()?;
    let catalog = agent.installed_mcp_catalog.clone();
    let base_entry = &agent.entries[1];

    // 1. Unknown tool version is marked unknown_version without calling.
    let mut bad_ver = base_entry.clone();
    bad_ver.declared_tool.declared_version = "v99".to_owned();
    let evaluated = evaluate_agent_record(&bad_ver, &catalog, "order_manager", true, true);
    assert_eq!(
        evaluated.declared_tool.status,
        AgentToolStatus::UnknownVersion
    );
    assert!(!evaluated.declared_tool.callable);
    assert!(!evaluated.permitted_action.allowed);

    bad_ver.declared_tool.callable = true;
    assert!(matches!(
        validate_agent_index_entry(&bad_ver, &catalog),
        Err(AgentIndexError::UnverifiedToolCallableForbidden { .. })
    ));

    // 2. Foreign tool name is blocked and never added to catalog.
    let mut foreign = base_entry.clone();
    foreign.declared_tool.name = "aifina_exec_order".to_owned();
    let foreign_eval = evaluate_agent_record(&foreign, &catalog, "order_manager", true, true);
    assert_eq!(
        foreign_eval.declared_tool.status,
        AgentToolStatus::NotAnMcpTool
    );
    assert!(!foreign_eval.declared_tool.callable);
    assert!(!foreign_eval.permitted_action.allowed);
    assert!(matches!(
        validate_agent_index_entry(&foreign, &catalog),
        Err(AgentIndexError::ForeignToolForbidden(_))
    ));

    // 3. Command ent.order.save disguised as MCP tool is rejected.
    let mut cmd_as_tool = base_entry.clone();
    cmd_as_tool.declared_tool.name = "ent.order.save".to_owned();
    assert!(matches!(
        validate_agent_index_entry(&cmd_as_tool, &catalog),
        Err(AgentIndexError::CommandAsToolForbidden(_))
    ));

    // 4. Read-only invariant tampers rejected.
    let mut adds_tools = agent.clone();
    adds_tools.adds_tools = true;
    assert!(matches!(
        validate_agent_index_snapshot(&adds_tools, &catalog),
        Err(AgentIndexError::ReadOnlyInvariantViolated("addsTools"))
    ));

    let mut grants_perms = agent.clone();
    grants_perms.grants_permissions = true;
    assert!(matches!(
        validate_agent_index_snapshot(&grants_perms, &catalog),
        Err(AgentIndexError::ReadOnlyInvariantViolated(
            "grantsPermissions"
        ))
    ));

    let mut exec_flag = base_entry.clone();
    exec_flag.permitted_action.executes_command = true;
    assert!(matches!(
        validate_agent_index_entry(&exec_flag, &catalog),
        Err(AgentIndexError::ExecutionFlagForbidden(_))
    ));

    // 5. Rollback to previous A1 index without permission: repeat search records zero calls.
    let mut rollback_log = Vec::new();
    let rb = search_agent_index(
        &agent,
        &catalog,
        &AgentSearchRequest {
            sdk_release: "A1",
            language: "ru",
            query: "ent.order.save",
            role: "readonly",
            can_read: true,
            can_edit: false,
        },
        &mut rollback_log,
    )?;
    assert_eq!(rb.matches.len(), 1);
    assert_eq!(
        rb.matches[0].article_ref.canonical_uri,
        "docs://aifina/A1/ru/ent.order.save/v1.0.0"
    );
    assert!(!rb.matches[0].permitted_action.allowed);
    assert_eq!(rb.tool_invocation_count, 0);
    assert_eq!(rb.command_execution_count, 0);
    assert_eq!(rollback_log.len(), 1);
    assert!(!rollback_log[0].tool_invoked && !rollback_log[0].command_executed);
    Ok(())
}
