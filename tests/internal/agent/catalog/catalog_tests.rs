use super::*;

#[test]
fn writable_templates_match_catalog_contracts() {
    for internal in ["reviewer", "historian"] {
        assert!(crate::tool::subagent::subagent_tool_name_for_agent_name(internal).is_none());
    }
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
            crate::tool::classify_tool(entry.tool_name),
            if writable {
                crate::tool::ToolPermissionClass::Write
            } else {
                crate::tool::ToolPermissionClass::Preview
            }
        );
        assert_eq!(
            crate::tool::tool_class(entry.tool_name).unwrap().effect,
            if writable {
                crate::tool::ToolEffectKind::Write
            } else {
                crate::tool::ToolEffectKind::Read
            }
        );
    }
}
