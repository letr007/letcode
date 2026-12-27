use super::*;

impl TuiRuntime {
    pub(in crate::frontend::tui::runtime) fn accept_config_selection(
        &mut self,
    ) -> Result<Option<SessionCommand>> {
        let Some(dialog) = self.state.dialog() else {
            return Ok(None);
        };
        if dialog.config_close_selected.is_some() {
            self.handle_config_editor_accept();
            return Ok(None);
        }
        let index = dialog.config_detail_selected;
        if let Some(panel) = dialog.config_panel.clone() {
            match panel {
                ConfigPanel::Import(provider) => self.apply_model_import(&provider),
                ConfigPanel::Remove(path) if index == 1 => {
                    self.collapse_config_field();
                    self.remove_config_entry(&path);
                }
                _ => self.collapse_config_field(),
            }
            return Ok(None);
        }
        let Some(ConfigFieldRef::Action(action)) = self.selected_config_field() else {
            self.handle_config_editor_accept();
            return Ok(None);
        };
        if dialog.config_expanded.is_none() {
            self.open_control(action);
            return Ok(None);
        }
        let Some(item) = dialog.config_detail_items.get(index) else {
            return Ok(None);
        };
        let id = item.id.clone();
        self.collapse_config_field();
        let result =
            match action {
                ConfigAction::Model => self.handle_model_selection(id)?,
                ConfigAction::Reasoning => Some(self.set_reasoning_effort_command(
                    model_catalog::parse_catalog_reasoning_effort(&id),
                )),
                ConfigAction::Permission => Some(self.set_permission_mode_command(
                    PermissionMode::parse(&id).expect("permission option"),
                )),
                ConfigAction::Fast => Some(SubmittedCommand::Runtime(SessionCommand::SetFastMode(
                    crate::model::service_tier::FastModeTier::parse(&id),
                ))),
                ConfigAction::Theme => {
                    self.apply_theme_selection(&id);
                    None
                }
                ConfigAction::Language => Some(self.handle_language_command(Some(id))),
                ConfigAction::Display => {
                    self.apply_display_mode(DisplayMode::parse(&id).expect("display option"));
                    None
                }
                _ => None,
            };
        self.refresh_config_dialog();
        Ok(match result {
            Some(SubmittedCommand::Runtime(command)) => Some(command),
            _ => None,
        })
    }

    fn open_control(&mut self, action: ConfigAction) {
        let (items, selected) = match action {
            ConfigAction::Permission | ConfigAction::Fast | ConfigAction::Display => {
                let picker = match action {
                    ConfigAction::Permission => self.permission_picker(),
                    ConfigAction::Fast => self.fast_picker(),
                    _ => self.display_picker(),
                };
                (picker.items, picker.selected)
            }
            ConfigAction::Model => {
                let items = self.model_dialog_items();
                let selected = items
                    .iter()
                    .position(|item| item.id == self.selected_model_id())
                    .unwrap_or_default();
                (items, selected)
            }
            ConfigAction::Reasoning => {
                let efforts = self.active_reasoning_efforts();
                let current = self
                    .current_reasoning_effort()
                    .unwrap_or(ModelReasoningEffort::None);
                let selected = efforts
                    .iter()
                    .position(|e| *e == current)
                    .unwrap_or_default();
                let items = efforts
                    .iter()
                    .map(|e| {
                        let id = e.as_str();
                        DialogItem::new(
                            id,
                            self.state
                                .t_opt(&format!("config.effort_value.{id}"))
                                .unwrap_or_else(|| id.into()),
                            None,
                        )
                    })
                    .collect();
                (items, selected)
            }
            ConfigAction::Theme => {
                let items = self.theme_items();
                let selected = items
                    .iter()
                    .position(|item| item.id == self.state.theme_id)
                    .unwrap_or_default();
                (items, selected)
            }
            ConfigAction::Language => (
                vec![
                    DialogItem::new("en", "English", None),
                    DialogItem::new("zh-CN", "简体中文", None),
                ],
                usize::from(self.state.language() == Language::ZhCn),
            ),
            ConfigAction::Sidebar => {
                self.handle_panel_command(PanelMode::Toggle);
                self.refresh_config_dialog();
                return;
            }
            ConfigAction::Scrollbar => {
                self.handle_transcript_scrollbar_command(TranscriptScrollbarMode::Toggle);
                self.refresh_config_dialog();
                return;
            }
            ConfigAction::ChatGpt => {
                let provider = self.state.dialog().and_then(|d| d.config_path.get(1));
                let bound = provider.and_then(|p| {
                    Self::config_text(
                        self.config_draft.as_ref()?,
                        &["providers", p, "auth", "account"],
                    )
                });
                if let Some(path) = self.config_path.as_deref() {
                    self.chatgpt.start(&mut self.state, path, bound);
                }
                return;
            }
            ConfigAction::Import => {
                self.start_model_import();
                return;
            }
        };
        if let Some(dialog) = self.state.dialog_mut() {
            dialog.config_expanded = Some(dialog.selected);
            dialog.config_detail_items = items;
            dialog.config_detail_selected = selected;
        }
    }
}
