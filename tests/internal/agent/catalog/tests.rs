use super::*;

#[test]
fn writable_templates_match_catalog_contracts() {
    for entry in SUBAGENT_CATALOG {
        let template = AgentTemplate::from_name(entry.agent_name).expect("catalog template");
        let writable = matches!(entry.agent_name, "fixer" | "general");
        assert_eq!(template.can_write, writable);
        assert_eq!(template.permission_mode, PermissionMode::Default);
        assert_eq!(
            template.tool_scope,
            if writable {
                ToolScope::FullAccess
            } else {
                ToolScope::ReadOnlyExplorer
            }
        );
        assert_eq!(
            crate::permission::classify_tool(entry.tool_name),
            if writable {
                crate::permission::ToolPermissionClass::Write
            } else {
                crate::permission::ToolPermissionClass::Preview
            }
        );
        assert_eq!(
            crate::tool::tool_class(entry.tool_name).unwrap().effect,
            if writable {
                crate::permission::ToolEffectKind::Write
            } else {
                crate::permission::ToolEffectKind::Read
            }
        );
    }
}
