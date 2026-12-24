use super::*;

impl TuiRuntime {
    pub(super) fn submit_pending_question(&mut self) {
        let unanswered_tab = self
            .state
            .pending_question
            .as_ref()
            .and_then(PendingQuestionState::first_unanswered_tab);

        if let Some(tab_index) = unanswered_tab {
            if let Some(question) = self.state.pending_question.as_mut() {
                question.focus_tab(tab_index);
            }
            self.state.show_toast(
                self.state.t("runtime.answer_all_questions"),
                ToastKind::Info,
            );
            return;
        }

        let Some(question) = self.state.pending_question.as_ref() else {
            self.state
                .show_toast(self.state.t("runtime.no_question_pending"), ToastKind::Info);
            return;
        };
        if question.has_invalid_single_response() {
            self.state
                .show_toast(self.state.t("runtime.single_select_only"), ToastKind::Info);
            return;
        }

        let response = question.build_response();
        self.state.toast = None;
        self.respond_to_interaction(|manager, id| manager.answer_question(id, response));
    }

    pub(super) fn insert_pending_question_text(&mut self, text: &str) {
        if let Some(question) = self
            .state
            .pending_question
            .as_mut()
            .filter(|question| question.editing_custom)
            .and_then(PendingQuestionState::current_question_mut)
        {
            question.insert_custom_edit(text);
        }
    }

    pub(super) fn backspace_pending_question_text(&mut self) {
        if let Some(question) = self
            .state
            .pending_question
            .as_mut()
            .and_then(PendingQuestionState::current_question_mut)
        {
            question.backspace_custom_edit();
        }
    }

    pub(super) fn delete_pending_question_text(&mut self) {
        if let Some(question) = self
            .state
            .pending_question
            .as_mut()
            .and_then(PendingQuestionState::current_question_mut)
        {
            question.delete_custom_edit();
        }
    }

    pub(super) fn move_pending_question_cursor_left(&mut self) {
        if let Some(question) = self
            .state
            .pending_question
            .as_mut()
            .and_then(PendingQuestionState::current_question_mut)
        {
            question.move_custom_cursor_left();
        }
    }

    pub(super) fn move_pending_question_cursor_right(&mut self) {
        if let Some(question) = self
            .state
            .pending_question
            .as_mut()
            .and_then(PendingQuestionState::current_question_mut)
        {
            question.move_custom_cursor_right();
        }
    }

    pub(super) fn move_pending_question_cursor_home(&mut self) {
        if let Some(question) = self
            .state
            .pending_question
            .as_mut()
            .and_then(PendingQuestionState::current_question_mut)
        {
            question.move_custom_cursor_home();
        }
    }

    pub(super) fn move_pending_question_cursor_end(&mut self) {
        if let Some(question) = self
            .state
            .pending_question
            .as_mut()
            .and_then(PendingQuestionState::current_question_mut)
        {
            question.move_custom_cursor_end();
        }
    }
}
