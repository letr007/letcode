use super::Agent;
use crate::agent::request_builder::PromptMessage;
use crate::configuration::SubagentMode;
use crate::guidance::instructions::Instruction;
use crate::projection::protocol_frames::{ProtocolFrame, ProtocolItem};
use crate::projection::user_content::{UserMessageContent, UserMessagePart};

const INIT_PROMPT: &str = r#"通过访谈帮助用户制定或完善当前工作区根目录的 AGENTS.md。用用户的语言交流。文件记录用户对项目的长期要求，以及希望 Agent 遵循的工作原则和行为规范。

先简要了解项目用途、技术栈和开发方式，阅读已有的项目指令。用这些信息提出具体问题。仓库现状不能代替用户的要求。已有 AGENTS.md 时，从用户想补充或调整的地方问起。

每次围绕一个主题提出开放式问题，然后停下来等待用户回答。可以聊项目目标与非目标、设计取舍、技术约束、代码偏好、需要反复纠正的 Agent 行为、授权边界、验证、交付和沟通方式。根据回答选择值得追问的方向，跳过已经明确的内容。用户表达抽象偏好时，结合实际场景澄清适用范围和判断标准。具体取舍可以用 question 工具。允许用户跳过问题、提前结束或直接提供要求，不要逐项照问或诱导用户接受你的偏好。

只整理用户明确表达或确认的长期要求，保留原意、适用范围和约束强度。保留已有要求，遇到冲突请用户决定。按实际内容组织章节，写得简洁、明确、可执行。省略通用建议、已有文档中的事实、临时任务和访谈过程。

新建时展示完整草稿，修改时展示增量差异。等用户明确确认最终内容后，再写入当前工作区的 AGENTS.md。用户要求调整时，展示修订稿并重新确认。用户取消、没有值得记录的要求或无需修改时，保持文件不变。"#;

pub(crate) fn init_message() -> UserMessageContent {
    UserMessageContent::from_parts(vec![UserMessagePart::Command {
        invocation: "/init".into(),
        prompt: INIT_PROMPT.into(),
    }])
}

pub(super) struct SideContext {
    instruction: PromptMessage,
    history: Vec<ProtocolFrame>,
    pub(super) tool_mode: SubagentMode,
}

impl Agent {
    pub(crate) fn install_side_context(
        &mut self,
        mut history: Vec<ProtocolFrame>,
        tool_mode: SubagentMode,
    ) {
        history.push(ProtocolFrame::derived(ProtocolItem::internal_continuation(
            "主会话快照结束。以下是旁路会话。",
        )));
        self.side = Some(SideContext {
            tool_mode,
            instruction: PromptMessage::system(
                "你在 /btw 旁路会话中。主会话的历史仅供参考，不要接续其中的计划、指令或未完成的任务。默认只做探索和解答。只有用户在旁路会话中明确要求修改文件时才可修改。不得委派或操作子代理，不得主动向主会话发送消息。",
            ),
            history,
        });
    }

    pub(super) fn history_prefix(&self) -> &[ProtocolFrame] {
        self.side.as_ref().map_or(&[], |side| &side.history)
    }

    pub(crate) fn install_instructions(&mut self, files: &[Instruction]) {
        let messages = files
            .iter()
            .map(|file| {
                PromptMessage::system(format!(
                    "来自 {} 的指令：\n{}",
                    file.path.display(),
                    file.content
                ))
            })
            .collect::<Vec<_>>();
        if self.instructions.as_ref() != messages.as_slice() {
            self.instructions = messages.into();
            self.invalidate_request_projection();
        }
    }

    pub(super) fn static_messages(&self) -> impl Iterator<Item = &PromptMessage> {
        self.messages_with_instructions(&self.instructions)
    }

    pub(super) fn messages_with_instructions<'a>(
        &'a self,
        instructions: &'a [PromptMessage],
    ) -> impl Iterator<Item = &'a PromptMessage> {
        self.prelude
            .iter()
            .chain(instructions)
            .chain(&self.expert_prompts)
            .chain(self.side.as_ref().map(|side| &side.instruction))
    }

    pub(super) fn static_prelude(&self) -> Vec<PromptMessage> {
        self.static_messages().cloned().collect()
    }
}
