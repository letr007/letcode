use super::Agent;
use crate::agent::request_builder::PromptMessage;
use crate::configuration::SubagentMode;
use crate::guidance::instructions::Instruction;
use crate::projection::protocol_frames::{ProtocolFrame, ProtocolItem};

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
