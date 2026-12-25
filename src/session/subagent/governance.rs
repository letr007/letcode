use crate::agent::AgentTemplate;
use crate::configuration::ModelRoute;
use crate::tool::NormalizedSubagentInput;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentRunGovernance {
    pub timeout_secs: Option<u64>,
    pub max_tool_calls: Option<usize>,
    pub model: Option<ModelRoute>,
    pub input: NormalizedSubagentInput,
}

impl SubagentRunGovernance {
    pub(crate) fn from_template_and_input(
        template: &AgentTemplate,
        input: NormalizedSubagentInput,
        model: Option<ModelRoute>,
    ) -> Self {
        Self {
            timeout_secs: input.effective_timeout_secs(template.timeout_secs),
            max_tool_calls: input.effective_max_tool_calls(template.max_tool_calls),
            model,
            input,
        }
    }
}
