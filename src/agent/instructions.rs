use super::Agent;
use crate::agent::request_builder::PromptMessage;
use crate::guidance::instructions::Instruction;

impl Agent {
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
    }

    pub(super) fn static_prelude(&self) -> Vec<PromptMessage> {
        self.static_messages().cloned().collect()
    }
}
