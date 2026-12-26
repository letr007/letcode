use super::*;

type Row = (DialogItem, ConfigFieldRef);

impl TuiRuntime {
    pub(super) fn unset_config_field(
        &self,
        doc: &toml_edit::DocumentMut,
        path: &[String],
    ) -> ConfigFieldRef {
        let refs = path.iter().map(String::as_str).collect::<Vec<_>>();
        if configuration::field_is_array(&refs) {
            ConfigFieldRef::List(path.to_vec())
        } else if Self::config_field_values(doc, path).is_some() {
            ConfigFieldRef::Choice(path.to_vec())
        } else if configuration::default_value(&refs).is_some_and(|item| item.is_table()) {
            ConfigFieldRef::Table(path.to_vec())
        } else {
            ConfigFieldRef::NewField(path.to_vec())
        }
    }

    pub(super) fn open_unset_field(&mut self, path: Vec<String>) {
        let refs = path.iter().map(String::as_str).collect::<Vec<_>>();
        if configuration::field_kind(&refs) == Some(ConfigEntryKind::Bool) {
            self.toggle_config_bool(
                &path,
                configuration::declared_default(&refs).as_deref() == Some("true"),
            );
        } else {
            self.begin_config_edit(&path);
        }
    }

    fn action_row(&self, action: ConfigAction, key: &str, value: String, scope: &str) -> Row {
        let mut item = DialogItem::new(
            format!("@{key}"),
            self.state.t(&format!("config.{key}")),
            Some(value),
        )
        .with_section(self.state.t(scope))
        .with_description(Some(self.state.t(&format!("{scope}_hint"))))
        .with_right_detail("▸");
        let pending = self
            .queued_settings()
            .find_map(|setting| match (action, setting) {
                (ConfigAction::Model, SessionSetting::SetModel(id)) => Some(id.clone()),
                (ConfigAction::Reasoning, SessionSetting::SetReasoningEffort(e)) => {
                    Some(e.as_str().to_string())
                }
                (ConfigAction::Permission, SessionSetting::SetPermissionMode(mode)) => {
                    Some(mode.as_str().to_string())
                }
                (ConfigAction::Fast, SessionSetting::SetFastMode(tier)) => {
                    Some(tier.map(|t| t.as_str()).unwrap_or("off").into())
                }
                _ => None,
            });
        if let Some(value) = pending {
            item.config_source = Some(self.state.t_fmt("config.queued", &[("value", &value)]));
        }
        (item, ConfigFieldRef::Action(action))
    }

    pub(super) fn session_rows_for_config(&self, doc: &toml_edit::DocumentMut) -> Rows {
        let scope = "config.session";
        let mut rows = vec![self.action_row(
            ConfigAction::Model,
            "current_model",
            self.state.model_label.clone(),
            scope,
        )];
        if !self.active_reasoning_efforts().is_empty() {
            let id = self
                .state
                .reasoning_effort_label
                .as_deref()
                .unwrap_or("off");
            rows.push(
                self.action_row(
                    ConfigAction::Reasoning,
                    "effort",
                    self.state
                        .t_opt(&format!("config.effort_value.{id}"))
                        .unwrap_or_else(|| id.into()),
                    scope,
                ),
            );
        }
        let tier = self.state.fast_mode_tier.as_deref().unwrap_or("off");
        rows.push(self.action_row(
            ConfigAction::Fast,
            "speed",
            self.state.t(&format!("runtime.fast_mode_{tier}")),
            scope,
        ));
        let (provider, model) = self
            .state
            .model_id
            .split_once('/')
            .unwrap_or((&self.state.provider_label, &self.state.model_id));
        if Self::config_model_names(doc, provider)
            .is_some_and(|models| models.iter().any(|id| id == model))
        {
            let path = vec![
                "providers".into(),
                provider.into(),
                "models".into(),
                model.into(),
            ];
            rows.push((
                DialogItem::new(
                    "@model_defaults",
                    self.state.t("config.model_defaults"),
                    Some(format!("{provider}/{model}")),
                )
                .with_section(self.state.t("config.section_common"))
                .with_right_detail("›"),
                ConfigFieldRef::Table(path),
            ));
        }
        rows.into_iter().unzip()
    }

    pub(super) fn general_rows(&self) -> Rows {
        let scope = "config.preferences";
        let switch = |on: bool| {
            self.state.t(if on {
                "config.enabled"
            } else {
                "config.disabled"
            })
        };
        let sidebar = if !self.state.sidebar_hidden && !self.state.sidebar_forced_open {
            self.state.t("config.auto")
        } else {
            switch(!self.state.sidebar_hidden)
        };
        [
            self.action_row(
                ConfigAction::Theme,
                "theme",
                self.state.theme_id.clone(),
                scope,
            ),
            self.action_row(
                ConfigAction::Language,
                "language",
                match self.state.language() {
                    Language::En => "English",
                    Language::ZhCn => "简体中文",
                }
                .into(),
                scope,
            ),
            self.action_row(
                ConfigAction::Display,
                "display_mode",
                self.state.t(&format!(
                    "runtime.display_level_{}",
                    self.state.display_mode.as_str()
                )),
                scope,
            ),
            self.action_row(ConfigAction::Sidebar, "sidebar", sidebar, scope),
            self.action_row(
                ConfigAction::Scrollbar,
                "scrollbar",
                switch(self.state.transcript_scrollbar_visible),
                scope,
            ),
        ]
        .into_iter()
        .unzip()
    }

    pub(super) fn group_rows(
        &self,
        doc: &toml_edit::DocumentMut,
        path: &[String],
        names: &[&str],
        section: &str,
    ) -> Vec<Row> {
        let (items, fields) = self.config_level_items(doc, path);
        let mut rows = items
            .into_iter()
            .zip(fields)
            .filter(|(item, _)| names.is_empty() || names.contains(&item.label.as_str()))
            .collect::<Vec<_>>();
        rows.sort_by_key(|(item, _)| names.iter().position(|name| *name == item.label));
        for (item, _) in &mut rows {
            item.section = Some(self.state.t(section));
        }
        rows
    }

    pub(super) fn safety_rows(&self, doc: &toml_edit::DocumentMut) -> Rows {
        let mode = &self.state.permission_mode_label;
        let mut rows = vec![
            self.action_row(
                ConfigAction::Permission,
                "permission",
                self.state
                    .t_opt(&format!("permission.mode_{mode}"))
                    .unwrap_or_else(|| mode.clone()),
                "config.session",
            ),
        ];
        rows.extend(self.group_rows(doc, &[], &["permissions", "fake"], "config.file"));
        rows.extend(self.group_rows(doc, &["global".into()], &["redact"], "config.file"));
        rows.into_iter().unzip()
    }

    pub(super) fn agent_rows(&self, doc: &toml_edit::DocumentMut) -> Rows {
        let mut rows = self.group_rows(doc, &[], &["subagents"], "config.file");
        rows.extend(self.group_rows(
            doc,
            &["global".into()],
            &["submit_while_running"],
            "config.file",
        ));
        rows.extend(self.group_rows(doc, &["agents".into()], &[], "config.experts"));
        rows.into_iter().unzip()
    }

    pub(super) fn provider_rows(&self, doc: &toml_edit::DocumentMut, path: &[String]) -> Rows {
        let (items, fields) = self.config_level_items(doc, path);
        let mut rows = items.into_iter().zip(fields).collect::<Vec<_>>();
        let account = Self::config_text(doc, &["providers", &path[1], "auth", "account"]);
        let flat_url = Self::config_text(doc, &["providers", &path[1], "base_url"]).is_some();
        let flat_key = ["api_key", "api_key_env"]
            .iter()
            .any(|key| Self::config_text(doc, &["providers", &path[1], key]).is_some());
        rows.retain(|(item, _)| match item.label.as_str() {
            "base_url" => flat_url,
            "api_key" | "api_key_env" => flat_key,
            _ => true,
        });
        let mut nested = path.to_vec();
        nested.push("endpoints".into());
        if !flat_url {
            rows.extend(self.group_rows(doc, &nested, &["base_url"], "config.section_connection"));
        }
        nested[2] = "auth".into();
        rows.extend(self.group_rows(
            doc,
            &nested,
            if flat_key {
                &["type", "name"]
            } else {
                &["type", "name", "credential", "credential_env"]
            },
            "config.section_auth",
        ));
        if let Some(id) = account {
            let label = self
                .config_path
                .as_deref()
                .and_then(|p| {
                    crate::model::chatgpt::profiles(&configuration::config_dir_of(p)).ok()
                })
                .and_then(|profiles| profiles.into_iter().find(|p| p.id == id))
                .map(|p| {
                    if p.signed_in {
                        p.label
                    } else {
                        self.state.t("chatgpt.signed_out")
                    }
                })
                .unwrap_or_else(|| self.state.t("chatgpt.unknown_account"));
            rows.push((
                DialogItem::new("@chatgpt", self.state.t("chatgpt.manage"), Some(label))
                    .with_description(Some(self.state.t("chatgpt.plan")))
                    .with_right_detail("›"),
                ConfigFieldRef::Action(ConfigAction::ChatGpt),
            ));
        }
        rows.push(self.import_row());
        let order = |(item, field): &Row| match item.label.as_str() {
            _ if *field == ConfigFieldRef::Action(ConfigAction::ChatGpt) => {
                (0, "config.section_auth")
            }
            "base_url" => (0, "config.section_connection"),
            "protocol" => (1, "config.section_connection"),
            "type" => (2, "config.section_auth"),
            "name" => (3, "config.section_auth"),
            "credential" | "api_key" => (4, "config.section_auth"),
            "credential_env" | "api_key_env" => (5, "config.section_auth"),
            _ if *field == ConfigFieldRef::Action(ConfigAction::Import) => {
                (6, "config.section_models")
            }
            "model" => (7, "config.section_models"),
            "models" => (8, "config.section_models"),
            _ => (9, "config.tab_advanced"),
        };
        rows.sort_by_key(|row| order(row).0);
        for row in &mut rows {
            let section = order(row).1;
            let (item, field) = row;
            item.section = Some(self.state.t(section));
            match item.label.as_str() {
                "model" if item.detail.is_none() => {
                    item.detail = Some(self.state.t("config.enter_model"))
                }
                "base_url" => item.description = Some(self.state.t("config.url_hint")),
                _ => {}
            }
            if matches!(field, ConfigFieldRef::NewField(_)) {
                item.right_detail = None
            }
        }
        rows.into_iter().unzip()
    }

    fn import_row(&self) -> Row {
        self.action_row(
            ConfigAction::Import,
            "import_models",
            "/models".into(),
            "config.import",
        )
    }

    pub(super) fn catalog_rows(&self, doc: &toml_edit::DocumentMut, path: &[String]) -> Rows {
        let mut rows = self.group_rows(doc, path, &[], "config.section_models");
        let provider = &path[1];
        let default = Self::config_provider_default_model(doc, provider);
        if let Some(id) = &default
            && !id.is_empty()
            && !rows.iter().any(|(item, _)| item.label == *id)
        {
            let mut model_path = path.to_vec();
            model_path.push(id.clone());
            rows.insert(
                0,
                (
                    DialogItem::new(model_path.join("/"), id, None)
                        .with_section(self.state.t("config.section_models"))
                        .with_right_detail("›"),
                    ConfigFieldRef::Table(model_path),
                ),
            );
        }
        let config = self.resolve_config_draft(doc);
        for (item, field) in &mut rows {
            if let ConfigFieldRef::Table(p) = field {
                item.config_present = true;
                if default.as_ref() == Some(&p[3]) {
                    item.config_source = Some(self.state.t("config.default"))
                }
                if let Some(size) = config
                    .as_ref()
                    .and_then(|c| c.runtime_catalog.route(provider, &p[3]))
                    .and_then(|r| r.context_window)
                {
                    let context = self
                        .state
                        .t_fmt("config.context", &[("size", &size.to_string())]);
                    item.detail = Some(match item.detail.take() {
                        Some(name) => format!("{name} · {context}"),
                        None => context,
                    });
                }
            }
        }
        rows.sort_by_key(|(item, _)| item.config_source.is_none());
        rows.push(self.import_row());
        rows.into_iter().unzip()
    }

    fn resolve_config_draft(
        &self,
        doc: &toml_edit::DocumentMut,
    ) -> Option<configuration::AppConfig> {
        configuration::AppConfig::load_from_str_at_path(
            self.config_path.as_deref()?,
            &doc.to_string(),
        )
        .ok()
    }

    pub(super) fn model_rows(&self, doc: &toml_edit::DocumentMut, path: &[String]) -> Rows {
        let mut rows = self.group_rows(doc, path, &[], "config.section_basic");
        for (key, names) in [
            (
                "capabilities",
                &["tools", "reasoning", "input_images", "input_pdf"][..],
            ),
            ("generation", &["reasoning_effort", "max_output_tokens"][..]),
        ] {
            let mut nested = path.to_vec();
            nested.push(key.into());
            rows.extend(self.group_rows(doc, &nested, names, &format!("config.field.{key}")));
        }
        let config = self.resolve_config_draft(doc);
        let route = config
            .as_ref()
            .and_then(|c| c.runtime_catalog.route(&path[1], &path[3]));
        for (item, field) in &mut rows {
            let Some(p) = field.path() else { continue };
            let key = p[4..].join(".");
            if p.len() == 5
                && !matches!(
                    key.as_str(),
                    "display" | "context_window" | "input_limit" | "output_limit" | "protocol"
                )
            {
                item.section = Some(self.state.t("config.tab_advanced"));
            }
            let Some(r) = route else {
                item.config_source = Some(self.state.t("config.unresolved"));
                continue;
            };
            if key == "protocol" {
                item.detail = Some(r.protocol_id.as_str().into());
                item.config_source = Some(self.state.t(if Self::config_path_present(doc, p) {
                    "config.source.model"
                } else if Self::config_text(doc, &["providers", &path[1], "protocol"]).is_some() {
                    "config.source.provider"
                } else {
                    "config.source.letcode"
                }));
            }
            let Some(source) = r.metadata_sources.get(&key) else {
                continue;
            };
            let value = match key.as_str() {
                "context_window" => r.context_window.map(|v| v.to_string()),
                "input_limit" => r.input_limit.map(|v| v.to_string()),
                "output_limit" => r.output_limit.map(|v| v.to_string()),
                "generation.reasoning_effort" => r.generation_defaults.reasoning_effort.clone(),
                "generation.max_output_tokens" => r
                    .generation_defaults
                    .max_output_tokens
                    .map(|v| v.to_string()),
                "capabilities.tools" => Some(r.capabilities.tools.to_string()),
                "capabilities.reasoning" => Some(r.capabilities.reasoning.to_string()),
                "capabilities.input_images" => Some(r.capabilities.input_images.to_string()),
                "capabilities.input_pdf" => Some(r.capabilities.input_pdf.to_string()),
                _ => None,
            };
            if value.is_some() {
                item.detail = value;
            } else if item.detail.is_none() {
                continue;
            }
            item.config_source = Some(
                self.state
                    .t_opt(&format!("config.source.{source}"))
                    .unwrap_or_else(|| source.clone()),
            );
        }
        let advanced = self.state.t("config.tab_advanced");
        rows.sort_by_key(|(item, field)| match field.path().map(|p| p[4].as_str()) {
            _ if item.section.as_deref() == Some(advanced.as_str()) => 3,
            Some("capabilities") => 1,
            Some("generation") => 2,
            _ => 0,
        });
        rows.into_iter().unzip()
    }
}
