use super::{
    CommandIntent, InputAction, PanelMode, SessionCommand, SessionEngine, SessionEngineIngress,
    TerminalDrawer, ToastKind, TuiRuntime, TuiState, command_dispatch, map_key_event,
    map_mouse_event, next_submission_id, render,
};
use crate::frontend::tui::components::layout::SIDEBAR_MIN_TERMINAL_WIDTH;
use crate::projection::user_content::UserMessageSubmission;
use crate::session::SessionEngineProjection;
use anyhow::Result;
use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind,
};
use std::{io, time::Instant};
use tokio::task::JoinSet;

#[derive(Default)]
pub(super) struct Side {
    pub(super) panel_request: Option<PanelMode>,
    pane: Option<Box<Pane>>,
    outgoing: Option<Box<TuiState>>,
    split: render::side::Split,
    terminal_width: u16,
    closing: JoinSet<()>,
}

struct Pane {
    runtime: TuiRuntime,
    backend: Backend,
    focused: bool,
    stats: bool,
    confirm: Option<Close>,
}

enum Backend {
    Opening {
        job: JoinSet<Result<(SessionEngine, SessionEngineProjection)>>,
        question: String,
    },
    Failed,
    Ready {
        engine: SessionEngine,
        ingress: SessionEngineIngress,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Close {
    Escape,
    Toggle,
}

impl Side {
    pub(super) fn is_open(&self) -> bool {
        self.pane.is_some()
    }

    pub(super) fn animating(&self) -> bool {
        self.split.animating()
            || self.outgoing.is_some()
            || self
                .pane
                .as_ref()
                .is_some_and(|pane| !pane.stats && pane.runtime.state.animating_turn_process())
    }

    pub(super) fn close(&mut self) {
        let Some(pane) = self.pane.take() else { return };
        self.split.reset_drag();
        if self.split.visible() {
            self.outgoing = Some(Box::new(pane.runtime.state));
        }
        match pane.backend {
            Backend::Failed => {}
            Backend::Ready { ingress, engine } => {
                let _ = ingress.shutdown();
                self.closing.spawn(join(engine));
            }
            Backend::Opening { mut job, .. } => {
                self.closing.spawn(async move {
                    if let Some(Ok(Ok((mut engine, _)))) = job.join_next().await {
                        let _ = engine.take_ingress().shutdown();
                        join(engine).await;
                    }
                });
            }
        }
    }

    pub(super) async fn shutdown(&mut self) {
        self.close();
        while let Some(result) = self.closing.join_next().await {
            report_cleanup(result);
        }
    }

    fn resize(&mut self, width: u16) {
        self.terminal_width = width;
        self.split.reset_drag();
        if width < SIDEBAR_MIN_TERMINAL_WIDTH
            && let Some(pane) = &mut self.pane
        {
            pane.stats = false;
        }
    }

    pub(super) fn show_stats(&mut self, mode: PanelMode) -> bool {
        let Some(pane) = &mut self.pane else {
            return false;
        };
        self.split.reset_drag();
        let visible = match mode {
            PanelMode::Toggle => !pane.stats,
            PanelMode::Visible => true,
            PanelMode::Hidden => false,
        };
        if visible && self.terminal_width < SIDEBAR_MIN_TERMINAL_WIDTH {
            let state = &mut pane.runtime.state;
            state.show_toast(state.t("side.narrow"), ToastKind::Info);
        } else {
            pane.stats = visible;
        }
        pane.confirm = None;
        true
    }
}

async fn join(engine: SessionEngine) {
    if let Err(error) = engine.join().await {
        tracing::warn!(%error, "side conversation failed");
    }
}

fn report_cleanup(result: Result<(), tokio::task::JoinError>) {
    if let Err(error) = result {
        tracing::warn!(%error, "side conversation cleanup failed");
    }
}

impl Pane {
    fn handle(&mut self, action: InputAction, allow_submit: bool) -> Result<()> {
        if allow_submit && !matches!(action, InputAction::ChildPrefix) {
            self.confirm = None;
        }
        let rt = &mut self.runtime;
        if matches!(
            action,
            InputAction::Submit
                | InputAction::ShowPermission
                | InputAction::ShowMcp
                | InputAction::ShowThoughts
                | InputAction::ShowSkills
                | InputAction::ShowContext
        ) {
            match self.backend {
                Backend::Opening { .. } => {
                    rt.show_toast(rt.state.t("side.opening"), ToastKind::Info);
                    return Ok(());
                }
                Backend::Failed => {
                    rt.show_toast(
                        rt.state.t("runtime.session_engine_unavailable"),
                        ToastKind::Error,
                    );
                    return Ok(());
                }
                Backend::Ready { .. } => {}
            }
        }
        let command = if action == InputAction::Interrupt {
            Some(rt.interrupt_now())
        } else {
            rt.handle_input_action(action)?
        };
        if let Some(command) = command
            && let Backend::Ready { ingress, .. } = &self.backend
        {
            command_dispatch::dispatch_command(rt, command, ingress, allow_submit);
        }
        Ok(())
    }

    fn busy(&self) -> bool {
        self.runtime.has_cancellable_work()
            || !self.runtime.active_user_shells.is_empty()
            || !self.runtime.state.background_shells.is_empty()
    }

    fn has_draft(&self) -> bool {
        !self.runtime.state.input_buffer.is_empty()
            || !self.runtime.state.composer_tokens.is_empty()
            || matches!(&self.backend, Backend::Opening { question, .. } if !question.is_empty())
    }

    fn submit(&mut self, question: String) {
        let Backend::Ready { ingress, .. } = &self.backend else {
            return;
        };
        if question.is_empty() {
            return;
        }
        let rt = &mut self.runtime;
        let draft = rt.state.take_composer();
        rt.state.set_input(&question);
        let prompt = UserMessageSubmission::new(next_submission_id(), question.into());
        rt.record_prompt_submission(prompt.clone(), rt.engine_turn_is_active());
        command_dispatch::dispatch_command(rt, SessionCommand::SubmitPrompt(prompt), ingress, true);
        if rt.state.input_buffer.is_empty() {
            rt.state.restore_composer(draft);
        }
    }

    fn poll(&mut self) -> Result<()> {
        if let Backend::Opening { job, question } = &mut self.backend {
            let Some(result) = job.try_join_next() else {
                return Ok(());
            };
            let (mut engine, projection) = result??;
            let ingress = engine.take_ingress();
            let rt = &mut self.runtime;
            rt.manager = ingress.manager().clone();
            rt.displayed_instance = Some(ingress.instance_id());
            rt.session_transport_rx = engine.take_event_egress().into_receiver();
            rt.state.session_id = Some(projection.session_id);
            rt.state
                .set_model(projection.model_id, projection.model_label);
            rt.state
                .set_permission_mode_label(projection.permission_mode_label);
            rt.state.set_fake_client(projection.fake_client);
            rt.state.redact_enabled = projection.redact_enabled;
            rt.state.set_fast_mode_tier(
                projection
                    .fast_mode_tier
                    .map(|tier| tier.as_str().to_owned()),
            );
            rt.state.toast = None;
            let question = std::mem::take(question);
            self.backend = Backend::Ready { engine, ingress };
            self.submit(question);
        }
        if matches!(self.backend, Backend::Ready { .. }) {
            self.runtime.try_drain_session_events();
        }
        Ok(())
    }
}

impl TuiRuntime {
    pub(super) fn accepts_side_command(&mut self, intent: &CommandIntent) -> bool {
        let problem = match intent {
            CommandIntent::Child(_) if self.side.is_open() || self.state.is_side => "side.child",
            _ if self.state.is_side && !crate::frontend::tui::slash::available_in_side(intent) => {
                "side.unavailable"
            }
            CommandIntent::Side(question)
                if self.side.pane.as_ref().is_some_and(|pane| {
                    !question.is_empty()
                        && (!matches!(pane.backend, Backend::Ready { .. })
                            || pane.has_draft()
                            || pane.runtime.state.pending_question.is_some()
                            || pane.runtime.state.pending_permission.is_some())
                }) =>
            {
                "side.busy"
            }
            _ => return true,
        };
        self.show_toast(self.state.t(problem), ToastKind::Info);
        false
    }

    pub(super) fn open_side(&mut self, question: String) -> bool {
        if let Some(pane) = &mut self.side.pane {
            pane.stats = false;
            pane.focused = true;
            pane.submit(question);
            return true;
        }
        if self.state.is_read_only_child_view() {
            self.show_toast(self.state.t("side.child"), ToastKind::Info);
            return false;
        }
        let Some(handle) = self
            .state
            .session_id
            .as_deref()
            .and_then(|id| self.manager.get(id))
            .filter(|handle| Some(handle.instance_id()) == self.displayed_instance)
        else {
            self.show_toast(
                self.state.t("runtime.session_engine_unavailable"),
                ToastKind::Error,
            );
            return false;
        };
        let mut job = JoinSet::new();
        job.spawn_blocking(move || handle.open_side());
        let mut state = TuiState::new(
            self.state.model_id.clone(),
            self.state.model_label.clone(),
            self.state.permission_mode_label.clone(),
        );
        state.is_side = true;
        state.mark_session_active();
        state.set_provider_label(self.state.provider_label.clone());
        state.set_model_context_window(
            self.state
                .model_token_usage
                .as_ref()
                .map(|usage| usage.context_window_tokens),
        );
        state.set_reasoning_effort_label(self.state.reasoning_effort_label.clone());
        state.set_language(self.state.language);
        state.set_terminal_bg(self.state.terminal_background());
        state.set_active_theme(self.state.theme_id.clone(), self.state.custom_theme);
        state.set_skill_cards(self.state.skill_cards.clone());
        state.set_display_mode(self.state.display_mode);
        state.set_tool_output_expanded(self.state.tool_output_expanded);
        state.set_transcript_scrollbar_visible(self.state.transcript_scrollbar_visible);
        state.show_toast(state.t("side.opening"), ToastKind::Info);
        let runtime = TuiRuntime::new(
            self.manager.clone(),
            state,
            tokio::sync::mpsc::unbounded_channel().1,
            self.available_models.clone(),
            Vec::new(),
            self.preferences_dir.clone(),
        );
        if self.side.outgoing.take().is_none() {
            self.side.terminal_width = self.state.last_terminal_width;
        }
        self.state.skin.panel.cancel_drag();
        self.side.pane = Some(Box::new(Pane {
            runtime,
            backend: Backend::Opening { job, question },
            focused: true,
            stats: false,
            confirm: None,
        }));
        true
    }

    pub(super) fn toggle_side(&mut self) {
        match &mut self.side.pane {
            None => {
                self.open_side(String::new());
            }
            Some(pane) if pane.stats => {
                pane.stats = false;
                pane.focused = true;
            }
            Some(_) => self.request_close(Close::Toggle),
        }
    }

    fn request_close(&mut self, via: Close) {
        let Some(pane) = &mut self.side.pane else {
            return;
        };
        if (pane.has_draft() || pane.busy()) && pane.confirm != Some(via) {
            pane.focused = true;
            pane.confirm = Some(via);
            let key = match via {
                Close::Escape => "side.draft",
                Close::Toggle => "side.close",
            };
            pane.runtime
                .show_toast(pane.runtime.state.t(key), ToastKind::Info);
        } else {
            self.side.close();
        }
    }

    pub(super) fn poll_side(&mut self) {
        while let Some(result) = self.side.closing.try_join_next() {
            report_cleanup(result);
        }
        let Some(pane) = &mut self.side.pane else {
            return;
        };
        if let Err(error) = pane.poll() {
            let Backend::Opening { question, .. } =
                std::mem::replace(&mut pane.backend, Backend::Failed)
            else {
                unreachable!()
            };
            let message = self
                .state
                .t_fmt("side.failed", &[("error", &error.to_string())]);
            if !pane.has_draft() && (question.is_empty() || self.state.input_buffer.is_empty()) {
                if !question.is_empty() {
                    self.state.set_input(format!("/btw {question}"));
                }
                self.side.close();
                self.show_toast(message, ToastKind::Error);
            } else {
                let state = &mut pane.runtime.state;
                state.toast = None;
                if !question.is_empty() {
                    state
                        .timeline
                        .push_restored_message(crate::frontend::tui::MessageRole::User, question);
                }
                state
                    .timeline
                    .push_error(crate::session::ErrorEvent::new(message));
            }
        }
    }

    pub(super) fn tick_side(&mut self) -> Result<()> {
        if let Some(pane) = &mut self.side.pane {
            pane.runtime.handle_input_action(InputAction::Tick)?;
            if pane.runtime.state.toast().is_none() {
                pane.confirm = None;
            }
        }
        Ok(())
    }
}

impl TuiRuntime {
    pub(super) fn draw_workspace(&mut self, drawer: &mut TerminalDrawer<'_>) -> io::Result<()> {
        if !self.side.is_open() && self.side.outgoing.is_none() {
            return self.draw(drawer);
        }
        let now = Instant::now();
        self.prepare_draw(now);
        drawer.draw_frame(|paint, graphics| self.side.paint(paint, &mut self.state, graphics, now))
    }
}

impl Side {
    fn paint(
        &mut self,
        paint: &mut crate::frontend::tui::Paint<'_>,
        main: &mut TuiState,
        graphics: bool,
        now: Instant,
    ) -> Option<(u16, u16)> {
        if paint.area().width != self.terminal_width {
            self.resize(paint.area().width);
        }
        main.graphics_enabled = graphics;
        let show_side = self.pane.as_ref().is_some_and(|pane| !pane.stats);
        if show_side && main.skin.panel.visible() {
            with_sidebar(main, false, |state| render::paint_at(paint, state, now));
            return main.composer_cursor_position;
        }

        let was_visible = self.split.visible();
        self.split.layout(
            paint.area(),
            main.theme().skin.workspace.side,
            show_side,
            now,
        );
        if !show_side && !self.split.visible() {
            self.outgoing = None;
            // The first layout initializes the sidebar at the supplied width.
            with_sidebar(main, !was_visible, |state| {
                render::paint_at(paint, state, now)
            });
            return main.composer_cursor_position;
        }
        let (side, focused) = if let Some(pane) = &mut self.pane {
            pane.runtime.prepare_draw(now);
            (&mut pane.runtime.state, show_side && pane.focused)
        } else {
            (self.outgoing.as_deref_mut()?, false)
        };
        if side.theme_id != main.theme_id || side.custom_theme != main.custom_theme {
            side.set_active_theme(main.theme_id.clone(), main.custom_theme);
        }
        if side.language != main.language {
            side.set_language(main.language);
        }
        side.graphics_enabled = graphics;
        self.split.paint(paint, main, side, focused);
        if focused {
            side.composer_cursor_position
        } else {
            main.composer_cursor_position
        }
    }
}

fn with_sidebar<T>(main: &mut TuiState, open: bool, apply: impl FnOnce(&mut TuiState) -> T) -> T {
    let original = (main.sidebar_hidden, main.sidebar_forced_open);
    (main.sidebar_hidden, main.sidebar_forced_open) = (!open, open);
    let result = apply(main);
    (main.sidebar_hidden, main.sidebar_forced_open) = original;
    result
}

fn workspace_key(state: &mut TuiState, key: KeyEvent, split: bool) -> InputAction {
    let waiting = state.pending_permission.is_some() || state.pending_question.is_some();
    if !split && (!waiting || state.is_read_only_child_view()) {
        return map_key_event(state, key);
    }
    if state.child_navigation_prefix {
        // A prompt arriving between Ctrl-X and its suffix must not consume the suffix as an answer.
        let stacked = split && state.theme().skin.workspace.side.stacked();
        let action = match key.code {
            KeyCode::Left if split => InputAction::ChildPrev,
            KeyCode::Right if split => InputAction::ChildNext,
            KeyCode::Up if stacked => InputAction::ChildPrev,
            KeyCode::Down if stacked => InputAction::ChildNext,
            KeyCode::Char('w' | 'W') => InputAction::ToggleSide,
            KeyCode::Char('b' | 'B') if split => InputAction::ToggleSidebar,
            _ if waiting || state.dialog_is_open() || state.slash_panel_is_open() => {
                InputAction::NoOp
            }
            _ => map_key_event(state, key),
        };
        state.child_navigation_prefix = false;
        return action;
    }
    if key.code == KeyCode::Char('x') && key.modifiers.contains(KeyModifiers::CONTROL)
        || key.code == KeyCode::Char('\u{18}')
    {
        return InputAction::ChildPrefix;
    }
    if key.code == KeyCode::Esc && state.text_selection.is_some() {
        return InputAction::ClearSelection;
    }
    map_key_event(state, key)
}

pub(super) fn process_terminal_event(
    main: &mut TuiRuntime,
    event: Event,
    ingress: &SessionEngineIngress,
) -> Result<()> {
    if let Event::Key(key) = event
        && key.kind != KeyEventKind::Press
    {
        return Ok(());
    }
    if matches!(event, Event::Resize(_, _) | Event::FocusLost) {
        main.state.skin.panel.suspend();
        if let Event::Resize(width, _) = event {
            main.side.resize(width);
        } else {
            main.side.split.reset_drag();
        }
        return Ok(());
    }
    if let Event::Mouse(mouse) = event {
        if main.side.outgoing.is_some() && main.side.split.side_at(mouse.column, mouse.row) {
            return Ok(());
        }
        if let Some(pane) = &main.side.pane
            && ((!pane.stats && main.state.skin.panel.visible())
                || (pane.stats
                    && main.side.split.visible()
                    && main.side.split.side_at(mouse.column, mouse.row)))
        {
            return Ok(());
        }
    }
    let allow_submit = matches!(event, Event::Key(_));
    let Some(pane) = &mut main.side.pane else {
        let command = match event {
            Event::Key(key) => {
                let action = workspace_key(&mut main.state, key, false);
                main.handle_input_action(action)?
            }
            Event::Mouse(mouse) => main.handle_input_action(map_mouse_event(&main.state, mouse))?,
            Event::Paste(text) => main.paste_text(text)?,
            _ => None,
        };
        if let Some(command) = command {
            command_dispatch::dispatch_command(main, command, ingress, allow_submit);
        }
        return Ok(());
    };
    let mut route_side = pane.focused && !pane.stats;
    if let Event::Mouse(mouse) = event
        && !pane.stats
    {
        if main.side.split.close_clicked(mouse) {
            main.state.child_navigation_prefix = false;
            pane.runtime.state.child_navigation_prefix = false;
            main.request_close(Close::Toggle);
            return Ok(());
        }
        if main.side.split.handle_divider(mouse) {
            return Ok(());
        }
        if !matches!(mouse.kind, MouseEventKind::Drag(_) | MouseEventKind::Up(_)) {
            route_side = main.side.split.side_at(mouse.column, mouse.row);
        }
        if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
            pane.focused = route_side;
            pane.confirm = None;
            main.state.child_navigation_prefix = false;
            pane.runtime.state.child_navigation_prefix = false;
        }
    }
    let stats = pane.stats;
    let rt = if route_side {
        &mut pane.runtime
    } else {
        &mut *main
    };
    let prefixed = rt.state.child_navigation_prefix;
    let action = match event {
        Event::Key(key) => workspace_key(&mut rt.state, key, true),
        Event::Mouse(mouse) if stats => {
            with_sidebar(&mut rt.state, true, |state| map_mouse_event(state, mouse))
        }
        Event::Mouse(mouse) => map_mouse_event(&rt.state, mouse),
        Event::Paste(text) => {
            rt.paste_text(text)?;
            if let Some(pane) = &mut main.side.pane {
                pane.confirm = None;
            }
            return Ok(());
        }
        _ => return Ok(()),
    };
    match action {
        InputAction::ToggleSide => main.toggle_side(),
        InputAction::ToggleSidebar => {
            main.side.show_stats(PanelMode::Toggle);
        }
        InputAction::ChildPrev | InputAction::ChildNext if prefixed => {
            let pane = main.side.pane.as_mut().unwrap();
            let side_first = main.state.theme().skin.workspace.side.side_first();
            pane.focused = if side_first {
                action == InputAction::ChildPrev
            } else {
                action == InputAction::ChildNext
            };
            pane.stats = false;
            pane.confirm = None;
        }
        InputAction::ChildFirst
        | InputAction::ChildPrev
        | InputAction::ChildNext
        | InputAction::ChildParent => {
            rt.show_toast(rt.state.t("side.child"), ToastKind::Info);
        }
        InputAction::Interrupt if route_side && !rt.has_cancellable_work() => {
            main.request_close(Close::Escape);
        }
        InputAction::Quit if route_side && !rt.engine_turn_is_active() => {
            main.request_close(Close::Toggle)
        }
        InputAction::ShowModel
        | InputAction::ShowReasoning
        | InputAction::CycleReasoningEffort
        | InputAction::ShowAgents
            if route_side =>
        {
            rt.show_toast(rt.state.t("side.unavailable"), ToastKind::Info);
        }
        _ if route_side => {
            let pane = main.side.pane.as_mut().unwrap();
            pane.handle(action, allow_submit)?;
            if std::mem::take(&mut pane.runtime.state.quit_requested) {
                main.request_close(Close::Toggle);
            } else if let Some(mode) = pane.runtime.side.panel_request.take() {
                main.side.show_stats(mode);
            }
        }
        _ => {
            if let Some(command) = main.handle_input_action(action)? {
                command_dispatch::dispatch_command(main, command, ingress, allow_submit);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "../../../../tests/internal/frontend/tui/runtime/side/side_tests.rs"]
mod tests;
