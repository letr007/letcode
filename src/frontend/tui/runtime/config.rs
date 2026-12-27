use super::*;
use crate::configuration::{self, ConfigEntryKind};
mod changes;
mod controls;
mod import;
mod pages;
type Rows = (Vec<DialogItem>, Vec<ConfigFieldRef>);

impl TuiRuntime {
    pub(super) fn config_dialog_items(&self) -> (Vec<DialogItem>, Vec<ConfigFieldRef>) {
        let Some(document) = self.config_draft.as_ref() else {
            return (Vec::new(), Vec::new());
        };
        let query = self
            .state
            .dialog()
            .map(|dialog| dialog.query.trim().to_string())
            .unwrap_or_default();
        if !query.is_empty() {
            return self.config_search_items(document, &query);
        }
        let Some(dialog) = self.state.dialog() else {
            return self.config_overview_items(document);
        };
        match dialog.config_tab {
            ConfigTab::Overview if dialog.config_path.is_empty() => {
                self.config_overview_items(document)
            }
            ConfigTab::Safety if dialog.config_path.is_empty() => self.safety_rows(document),
            ConfigTab::General if dialog.config_path.is_empty() => self.general_rows(),
            ConfigTab::Agents if dialog.config_path == ["agents"] => self.agent_rows(document),
            ConfigTab::Providers
                if dialog.config_path.len() == 4 && dialog.config_path[2] == "models" =>
            {
                self.model_rows(document, &dialog.config_path)
            }
            ConfigTab::Providers
                if dialog.config_path.len() == 3 && dialog.config_path[2] == "models" =>
            {
                self.catalog_rows(document, &dialog.config_path)
            }
            ConfigTab::Advanced if dialog.config_path.is_empty() => {
                self.config_advanced_items(document)
            }
            ConfigTab::Providers if dialog.config_path.len() == 1 => {
                let (mut items, mut fields) =
                    self.config_level_items(document, &dialog.config_path);
                let active = Self::config_text(document, &["active_provider"]).or_else(|| {
                    Self::config_table_names(document, &["providers"])?
                        .into_iter()
                        .next()
                });
                if let Some(row) = items.iter_mut().find(|i| Some(&i.label) == active.as_ref()) {
                    row.config_source = Some(self.state.t("config.default"))
                }
                items.push(
                    DialogItem::new("@chatgpt", self.state.t("chatgpt.login"), None)
                        .with_description(Some(self.state.t("chatgpt.plan")))
                        .with_right_detail("›"),
                );
                fields.push(ConfigFieldRef::Action(ConfigAction::ChatGpt));
                (items, fields)
            }
            ConfigTab::Providers if dialog.config_path.len() == 2 => {
                self.provider_rows(document, &dialog.config_path)
            }
            ConfigTab::Mcp if dialog.config_path == ["mcp"] => {
                let mut rows = self.group_rows(document, &[], &["tools"], "config.file");
                rows.extend(self.group_rows(
                    document,
                    &dialog.config_path,
                    &[],
                    "config.field.mcp",
                ));
                rows.into_iter().unzip()
            }
            ConfigTab::Mcp if dialog.config_path.len() == 2 && dialog.config_path[0] == "mcp" => {
                self.config_mcp_items(document, &dialog.config_path)
            }
            _ => self.config_level_items(document, &dialog.config_path),
        }
    }

    pub(super) fn config_tab_path(tab: ConfigTab) -> Vec<String> {
        tab.root_path()
            .iter()
            .map(|part| part.to_string())
            .collect()
    }

    pub(super) fn config_overview_items(
        &self,
        document: &toml_edit::DocumentMut,
    ) -> (Vec<DialogItem>, Vec<ConfigFieldRef>) {
        let (mut items, fields) = self.config_filtered_root_items(
            document,
            &[
                "active_provider",
                "permissions",
                "subagents",
                "providers",
                "agents",
                "mcp",
            ],
        );
        if let Some(item) = items.iter_mut().find(|item| item.id == "active_provider")
            && let Some(provider) = item.detail.clone()
        {
            let label = provider_display_name(&provider);
            item.detail = Some(match Self::config_active_model(document) {
                Some(model) => format!("{label} · {model}"),
                None => label.into_owned(),
            });
        }
        if let Some(item) = items
            .iter_mut()
            .find(|item| item.id == "mcp" || item.id == "new/mcp")
            && let Some(summary) = self.config_mcp_summary(document)
        {
            item.detail = Some(summary);
        }
        for (index, item) in items.iter_mut().enumerate() {
            item.section = Some(
                self.state
                    .t(if index < 3 {
                        "config.section_common"
                    } else {
                        "config.section_manage"
                    })
                    .to_string(),
            );
        }
        let (mut session, mut actions) = self.session_rows_for_config(document);
        session.extend(items);
        actions.extend(fields);
        (session, actions)
    }

    pub(super) fn config_advanced_items(
        &self,
        document: &toml_edit::DocumentMut,
    ) -> (Vec<DialogItem>, Vec<ConfigFieldRef>) {
        self.config_filtered_root_items(document, &["global", "memory", "server"])
    }

    pub(super) fn config_filtered_root_items(
        &self,
        document: &toml_edit::DocumentMut,
        wanted: &[&str],
    ) -> (Vec<DialogItem>, Vec<ConfigFieldRef>) {
        let (items, fields) = self.config_level_items(document, &[]);
        let mut items = items.into_iter().map(Some).collect::<Vec<_>>();
        let mut fields = fields.into_iter().map(Some).collect::<Vec<_>>();
        let mut picked_items = Vec::new();
        let mut picked_fields = Vec::new();
        for name in wanted {
            let add_id = format!("new/{name}");
            let target = if items
                .iter()
                .any(|item| item.as_ref().is_some_and(|item| item.id == add_id))
            {
                add_id
            } else {
                (*name).to_string()
            };
            if let Some(index) = items
                .iter()
                .position(|item| item.as_ref().is_some_and(|item| item.id == target))
            {
                picked_items.push(items[index].take().expect("item"));
                picked_fields.push(fields[index].take().expect("field"));
            }
        }
        (picked_items, picked_fields)
    }

    pub(super) fn config_mcp_items(
        &self,
        document: &toml_edit::DocumentMut,
        level: &[String],
    ) -> (Vec<DialogItem>, Vec<ConfigFieldRef>) {
        let (items, fields) = self.config_level_items(document, level);
        let mut rows = items.into_iter().zip(fields).collect::<Vec<_>>();
        rows.sort_by_key(|(item, _)| Self::config_mcp_field_rank(&item.id));
        for (item, _) in &mut rows {
            let (section, _) = Self::config_mcp_field_rank(&item.id);
            item.section = Some(self.state.t(section).to_string());
        }
        rows.into_iter().unzip()
    }

    pub(super) fn config_mcp_field_rank(id: &str) -> (&'static str, u8) {
        match id.rsplit('/').next().unwrap_or_default() {
            "type" | "enabled" | "timeout" => ("config.section_basic", 0),
            "local" | "remote" => ("config.section_connection", 1),
            "command" | "environment" | "env" | "url" | "headers" | "oauth" => {
                ("config.section_connection", 2)
            }
            _ => ("config.section_other", 3),
        }
    }

    /// Rows for what is there, plus what the schema allows to add.
    pub(super) fn config_level_items(
        &self,
        document: &toml_edit::DocumentMut,
        level: &[String],
    ) -> (Vec<DialogItem>, Vec<ConfigFieldRef>) {
        let empty = toml_edit::Table::new();
        let table = Self::config_table(document, level).unwrap_or(&empty);
        let baseline = self.config_baseline_document();
        let mut items = Vec::new();
        let mut fields = Vec::new();
        let mut present: Vec<String> = Vec::new();
        for (key, item) in table.iter() {
            present.push(key.to_string());
            let path: Vec<String> = level
                .iter()
                .cloned()
                .chain(std::iter::once(key.to_string()))
                .collect();
            if !Self::config_entry_visible(document, &path) {
                continue;
            }
            let path_refs: Vec<&str> = path.iter().map(String::as_str).collect();
            match item {
                toml_edit::Item::Table(_)
                | toml_edit::Item::Value(toml_edit::Value::InlineTable(_)) => {
                    let row = DialogItem::new(
                        path.join("/"),
                        key.to_string(),
                        self.config_table_detail(document, &path),
                    )
                    .with_description(Self::config_description(&self.state, &path_refs))
                    .with_right_detail("›");
                    items.push(row);
                    fields.push(ConfigFieldRef::Table(path));
                }
                toml_edit::Item::Value(value) => {
                    let entry = crate::configuration::leaf_config_entry(&path, value);
                    let field = if entry.kind == crate::configuration::ConfigEntryKind::Array {
                        ConfigFieldRef::List(path.clone())
                    } else if Self::config_field_values(document, &path).is_some() {
                        ConfigFieldRef::Choice(path.clone())
                    } else {
                        ConfigFieldRef::Field(path.clone())
                    };
                    let affordance = Self::config_affordance(&entry, &field);
                    let row = DialogItem::new(path.join("/"), entry.label, Some(entry.display))
                        .with_description(Self::config_description(&self.state, &path_refs))
                        .with_modified(Self::config_field_modified(document, baseline, &path))
                        .with_right_detail(affordance);
                    items.push(row);
                    fields.push(field);
                }
                _ => {}
            }
        }
        for item in &mut items {
            item.config_present = true;
        }
        let level_refs: Vec<&str> = level.iter().map(String::as_str).collect();
        for name in crate::configuration::schema_properties(&level_refs) {
            if present.contains(&name) {
                continue;
            }
            let path: Vec<String> = level
                .iter()
                .cloned()
                .chain(std::iter::once(name.clone()))
                .collect();
            if !Self::config_entry_visible(document, &path) {
                continue;
            }
            let path_refs: Vec<&str> = path.iter().map(String::as_str).collect();
            let field = self.unset_config_field(document, &path);
            let affordance = match field {
                ConfigFieldRef::Choice(_) | ConfigFieldRef::List(_) => "▸",
                ConfigFieldRef::Table(_) => "›",
                _ => "＋",
            };
            let detail = Self::config_effective_missing_value(document, &path)
                .or_else(|| configuration::declared_default(&path_refs));
            let row = DialogItem::new(path.join("/"), name, detail)
                .with_modified(Self::config_field_modified(document, baseline, &path))
                .with_description(Self::config_description(&self.state, &path_refs))
                .with_right_detail(affordance);
            items.push(row);
            fields.push(field);
        }
        let level_refs: Vec<&str> = level.iter().map(String::as_str).collect();
        if level.is_empty() {
            for table in crate::configuration::entry_tables(&[]) {
                if document.get(&table).is_some() {
                    continue;
                }
                let row = DialogItem::new(
                    format!("new/{table}"),
                    self.state.t_fmt("config.new_entry", &[("table", &table)]),
                    None,
                )
                .with_description(Self::config_description(&self.state, &[table.as_str()]));
                items.push(row);
                fields.push(ConfigFieldRef::NewEntry(table));
            }
        } else if crate::configuration::table_accepts_entries(&level_refs) {
            let name = level.last().cloned().unwrap_or_default();
            let row = DialogItem::new(
                format!("new/{}", level.join("/")),
                self.state.t_fmt("config.new_entry", &[("table", &name)]),
                None,
            )
            .with_description(Self::config_description(&self.state, &level_refs));
            items.push(row);
            fields.push(ConfigFieldRef::NewEntry(level.join("/")));
        }
        (items, fields)
    }

    fn config_search_items(&self, document: &toml_edit::DocumentMut, query: &str) -> Rows {
        let needle = query.to_lowercase();
        let mut pending = vec![Vec::new()];
        let mut matches = Vec::new();
        while let Some(level) = pending.pop() {
            let (items, fields) = self.config_level_items(document, &level);
            for (mut item, field) in items.into_iter().zip(fields) {
                let Some(path) = field.path() else { continue };
                if matches!(field, ConfigFieldRef::Table(_)) {
                    pending.push(path.to_vec());
                }
                let key = path.join(".");
                let label = field.label(&self.state, &item).to_lowercase();
                let exact = key.to_lowercase() == needle
                    || item.label.to_lowercase() == needle
                    || label == needle;
                let named = label.contains(&needle) || key.to_lowercase().contains(&needle);
                if !named
                    && !item
                        .description
                        .as_ref()
                        .is_some_and(|s| s.to_lowercase().contains(&needle))
                {
                    continue;
                }
                let rank = (!exact, !named, !Self::config_path_present(document, path));
                item.id = key;
                item.section = Some(if level.is_empty() {
                    self.state.t("config.file")
                } else {
                    level.join(".")
                });
                matches.push((rank, (item, field)));
            }
        }
        for (items, fields) in [
            self.session_rows_for_config(document),
            self.general_rows(),
            self.safety_rows(document),
        ] {
            for (item, field) in items.into_iter().zip(fields) {
                if matches!(field, ConfigFieldRef::Action(_))
                    && item.label.to_lowercase().contains(&needle)
                {
                    matches.push((
                        (item.label.to_lowercase() != needle, false, false),
                        (item, field),
                    ));
                }
            }
        }
        matches.sort_by_key(|(rank, _)| *rank);
        matches.into_iter().map(|(_, row)| row).unzip()
    }

    pub(super) fn refresh_config_search(&mut self) {
        if self
            .state
            .dialog()
            .is_some_and(|dialog| dialog.kind == DialogKind::ConfigEditor)
        {
            if let Some(dialog) = self.state.dialog_mut() {
                if !dialog.query.is_empty() {
                    dialog.config_nav = false;
                    dialog.config_search_return.get_or_insert(dialog.selected);
                    dialog.selected = 0;
                }
                dialog.config_fields.clear();
            }
            self.refresh_config_dialog();
        }
    }

    pub(super) fn config_table<'a>(
        document: &'a toml_edit::DocumentMut,
        level: &[String],
    ) -> Option<&'a dyn toml_edit::TableLike> {
        let mut table: &dyn toml_edit::TableLike = document.as_table();
        for segment in level {
            table = table
                .get(segment)
                .and_then(toml_edit::Item::as_table_like)?;
        }
        Some(table)
    }

    pub(super) fn config_description(state: &TuiState, path: &[&str]) -> Option<String> {
        crate::configuration::field_schema(path).map(|(fallback, key)| {
            state
                .t_opt(&format!("config.schema.{key}"))
                .unwrap_or(fallback)
        })
    }

    pub(super) fn config_affordance(
        entry: &crate::configuration::ConfigEntry,
        field: &ConfigFieldRef,
    ) -> String {
        match field {
            ConfigFieldRef::Choice(_) | ConfigFieldRef::List(_) => return "▸".to_string(),
            _ => {}
        }
        if entry.kind == crate::configuration::ConfigEntryKind::Bool {
            return if entry.display == "true" {
                "[x]"
            } else {
                "[ ]"
            }
            .to_string();
        }
        String::new()
    }

    fn config_baseline_document(&self) -> Option<&toml_edit::DocumentMut> {
        self.config_draft_baseline
            .as_ref()
            .map(|base| &base.document)
    }

    pub(super) fn config_value_signature(
        document: &toml_edit::DocumentMut,
        path: &[String],
    ) -> Option<String> {
        let refs: Vec<&str> = path.iter().map(String::as_str).collect();
        if let Some((kind, display)) = crate::configuration::config_value_in(document, &refs) {
            return Some(format!("{kind:?}\u{1f}{display}"));
        }
        crate::configuration::config_array_in(document, &refs)
            .map(|values| format!("array\u{1f}{}", values.join("\u{1f}")))
    }

    pub(super) fn config_field_modified(
        document: &toml_edit::DocumentMut,
        baseline: Option<&toml_edit::DocumentMut>,
        path: &[String],
    ) -> bool {
        let Some(baseline) = baseline else {
            return false;
        };
        Self::config_value_signature(document, path) != Self::config_value_signature(baseline, path)
    }

    pub(super) fn config_child_table_count(
        document: &toml_edit::DocumentMut,
        path: &[String],
    ) -> usize {
        Self::config_table(document, path)
            .map(|table| {
                table
                    .iter()
                    .filter(|(_, item)| item.as_table_like().is_some())
                    .count()
            })
            .unwrap_or(0)
    }

    pub(super) fn config_table_detail(
        &self,
        document: &toml_edit::DocumentMut,
        path: &[String],
    ) -> Option<String> {
        let head = path.first().map(String::as_str);
        let name = path.get(1).map(String::as_str);
        match (head, path.len()) {
            (Some("providers"), 1) => {
                Some(self.config_count_text(Self::config_child_table_count(document, path)))
            }
            (Some("providers"), 2) => {
                let name = name?;
                let protocol = crate::configuration::config_value_in(
                    document,
                    &["providers", name, "protocol"],
                )
                .map(|(_, value)| value);
                let default_model = Self::config_provider_default_model(document, name);
                let models = Self::config_child_table_count(
                    document,
                    &[
                        "providers".to_string(),
                        name.to_string(),
                        "models".to_string(),
                    ],
                );
                let auth = Self::config_text(document, &["providers", name, "auth", "type"]);
                let mut parts = Vec::new();
                if let Some(protocol) = protocol {
                    parts.push(protocol);
                }
                if let Some(default_model) = default_model {
                    parts.push(default_model);
                }
                if let Some(auth) = auth {
                    parts.push(auth);
                }
                if models > 0 {
                    parts.push(
                        self.state
                            .t_fmt("config.model_count", &[("count", &models.to_string())]),
                    );
                }
                (!parts.is_empty()).then(|| parts.join(" · "))
            }
            (Some("providers"), 3) if path.get(2).is_some_and(|segment| segment == "models") => {
                Some(self.config_count_text(Self::config_child_table_count(document, path)))
            }
            (Some("providers"), 4) => {
                let model = path.get(3)?;
                let display = crate::configuration::config_value_in(
                    document,
                    &["providers", name?, "models", model, "display"],
                )
                .map(|(_, value)| value);
                let strategy = crate::configuration::config_value_in(
                    document,
                    &["providers", name?, "models", model, "strategy"],
                )
                .map(|(_, value)| value);
                let mut parts = Vec::new();
                if let Some(display) = display {
                    parts.push(display);
                }
                if let Some(strategy) = strategy {
                    parts.push(strategy);
                }
                (!parts.is_empty()).then(|| parts.join(" · "))
            }
            (Some("agents"), 1) => {
                Some(self.config_count_text(Self::config_child_table_count(document, path)))
            }
            (Some("agents"), 2) => {
                let name = name?;
                if Self::config_bool(document, &["agents", name, "follow_main"]) == Some(true) {
                    return Some(self.state.t("ui.follow_main"));
                }
                let provider =
                    crate::configuration::config_value_in(document, &["agents", name, "provider"])
                        .map(|(_, value)| value);
                let model =
                    crate::configuration::config_value_in(document, &["agents", name, "model"])
                        .map(|(_, value)| value);
                let route = match (provider, model) {
                    (Some(provider), Some(model)) => Some(format!("{provider}/{model}")),
                    _ => crate::configuration::config_array_in(
                        document,
                        &["agents", name, "allowed_models"],
                    )
                    .and_then(|values| values.into_iter().next())
                    .or_else(|| Some(self.state.t("config.follow_session"))),
                };
                let backend =
                    Self::config_text(document, &["agents", name, "backend"]).or_else(|| {
                        Self::config_effective_missing_value(
                            document,
                            &[
                                "agents".to_string(),
                                name.to_string(),
                                "backend".to_string(),
                            ],
                        )
                    });
                match (route, backend) {
                    (Some(route), Some(backend)) if backend != "chat" => {
                        Some(format!("{route} · {backend}"))
                    }
                    (Some(route), _) => Some(route),
                    (None, Some(backend)) if backend != "chat" => Some(backend),
                    _ => None,
                }
            }
            (Some("mcp"), 1) => {
                Some(self.config_count_text(Self::config_child_table_count(document, path)))
            }
            (Some("mcp"), 2) => {
                let name = name?;
                let local = Self::config_table(
                    document,
                    &["mcp".to_string(), name.to_string(), "local".to_string()],
                );
                let remote = Self::config_table(
                    document,
                    &["mcp".to_string(), name.to_string(), "remote".to_string()],
                );
                let kind = if local.is_some() {
                    "local".to_string()
                } else if remote.is_some() {
                    "remote".to_string()
                } else {
                    crate::configuration::config_value_in(document, &["mcp", name, "type"])
                        .map(|(_, value)| value)
                        .unwrap_or_else(|| "local".to_string())
                };
                let enabled =
                    crate::configuration::config_value_in(document, &["mcp", name, "enabled"])
                        .map(|(_, value)| value)
                        .unwrap_or_else(|| "true".to_string());
                let state = if enabled == "true" {
                    self.state.t("config.enabled")
                } else {
                    self.state.t("config.disabled")
                };
                let url = if kind == "remote" {
                    Self::config_text(document, &["mcp", name, "remote", "url"])
                        .or_else(|| Self::config_text(document, &["mcp", name, "url"]))
                } else {
                    None
                };
                let mut parts = vec![kind, state];
                if let Some(url) = url {
                    parts.push(url);
                }
                Some(parts.join(" · "))
            }
            (Some("permissions"), 1) => {
                crate::configuration::config_value_in(document, &["permissions", "mode"])
                    .map(|(_, value)| value)
            }
            (Some("subagents"), 1) => {
                crate::configuration::config_value_in(document, &["subagents", "mode"])
                    .map(|(_, value)| value)
            }
            _ => None,
        }
    }

    pub(super) fn config_count_text(&self, count: usize) -> String {
        self.state
            .t_fmt("config.count", &[("count", &count.to_string())])
    }

    pub(super) fn config_provider_default_model(
        document: &toml_edit::DocumentMut,
        provider: &str,
    ) -> Option<String> {
        Self::config_text(document, &["providers", provider, "model"]).or_else(|| {
            let mut models =
                Self::config_table_names(document, &["providers", provider, "models"])?.into_iter();
            let sole = models.next()?;
            models.next().is_none().then_some(sole)
        })
    }

    pub(super) fn config_active_model(document: &toml_edit::DocumentMut) -> Option<String> {
        let provider = Self::config_text(document, &["active_provider"]).or_else(|| {
            Self::config_table_names(document, &["providers"])?
                .into_iter()
                .next()
        })?;
        Self::config_provider_default_model(document, &provider)
    }

    pub(super) fn config_mcp_summary(&self, document: &toml_edit::DocumentMut) -> Option<String> {
        let table = Self::config_table(document, &["mcp".to_string()])?;
        let mut total = 0usize;
        let mut enabled = 0usize;
        for (name, item) in table.iter() {
            if item.as_table_like().is_none() {
                continue;
            }
            total += 1;
            if Self::config_bool(document, &["mcp", name, "enabled"]).unwrap_or(true) {
                enabled += 1;
            }
        }
        (total > 0).then(|| {
            self.state.t_fmt(
                "config.mcp_summary",
                &[
                    ("total", &total.to_string()),
                    ("enabled", &enabled.to_string()),
                ],
            )
        })
    }

    pub(super) fn toggle_redact_switch(&self) -> anyhow::Result<bool> {
        let config_path = self
            .config_path
            .as_deref()
            .ok_or_else(|| anyhow::anyhow!("configuration path is unavailable"))?;
        crate::configuration::toggle_redact_switch(config_path)
    }

    pub(super) fn set_config_draft(
        &mut self,
        baseline: Option<crate::configuration::ConfigDocument>,
    ) {
        self.config_draft = baseline.as_ref().map(|base| base.document.clone());
        self.config_draft_baseline = baseline;
    }

    pub(super) fn edit_config_document(
        &mut self,
        edit: impl FnOnce(&mut toml_edit::DocumentMut) -> Result<()>,
    ) -> Result<()> {
        let Some(mut document) = self.config_draft.clone() else {
            anyhow::bail!("configuration draft is unavailable");
        };
        edit(&mut document)?;
        let changes = self.config_changes(&document);
        self.config_draft = Some(document);
        if let Some(dialog) = self.state.dialog_mut() {
            dialog.config_changes = changes;
            dialog.config_dirty = !dialog.config_changes.is_empty();
            dialog.config_error = None;
        }
        Ok(())
    }

    pub(super) fn save_config_draft(&mut self) -> bool {
        let (Some(config_path), Some(baseline), Some(document)) = (
            self.config_path.as_deref(),
            self.config_draft_baseline.as_ref(),
            self.config_draft.as_ref(),
        ) else {
            self.state
                .show_toast(self.state.t("config.unavailable"), ToastKind::Error);
            return false;
        };
        match crate::configuration::save_config_document(config_path, &baseline.revision, document)
        {
            Ok(saved) => {
                if self
                    .state
                    .dialog()
                    .is_some_and(|d| d.config_panel == Some(ConfigPanel::Changes))
                {
                    self.collapse_config_field();
                }
                self.set_config_draft(Some(saved));
                if let Some(dialog) = self.state.dialog_mut() {
                    dialog.config_dirty = false;
                    dialog.config_changes.clear();
                    dialog.config_error = None;
                }
                self.state
                    .show_toast(self.state.t("config.saved_value"), ToastKind::Info);
                self.refresh_config_dialog();
                self.sync_config_dialog_description();
                true
            }
            Err(error) => {
                use crate::model::RuntimeConfigError;
                if self
                    .state
                    .dialog()
                    .is_some_and(|d| d.config_panel == Some(ConfigPanel::Changes))
                {
                    self.collapse_config_field()
                }
                if let Some(
                    RuntimeConfigError::InvalidValue { field, .. }
                    | RuntimeConfigError::InvalidBinding { field, .. }
                    | RuntimeConfigError::Missing(field),
                ) = error.downcast_ref()
                    && let Some(d) = self.state.dialog_mut()
                    && !d.config_searching
                    && d.query.is_empty()
                    && d.config_expanded.is_none()
                {
                    if let Some(index) = d
                        .config_fields
                        .iter()
                        .position(|f| f.path().is_some_and(|p| p.join(".") == *field))
                    {
                        d.selected = index;
                    } else if self.config_draft.as_ref().is_some_and(|doc| {
                        self.config_search_items(doc, field)
                            .0
                            .iter()
                            .any(|i| i.id == *field)
                    }) {
                        self.start_config_search();
                        if let Some(d) = self.state.dialog_mut() {
                            d.query = field.clone();
                        }
                        self.refresh_config_search();
                    }
                }
                self.report_config_save_failure(error);
                false
            }
        }
    }

    /// Fields whose siblings make them inapplicable stay out of the panel unless they
    /// already hold a value; keeping those visible avoids trapping invalid configuration.
    pub(super) fn config_entry_visible(document: &toml_edit::DocumentMut, path: &[String]) -> bool {
        if path.len() >= 3
            && path[0] == "providers"
            && Self::config_text(document, &["providers", &path[1], "auth", "type"]).as_deref()
                == Some("openai-oauth")
        {
            if matches!(
                path[2].as_str(),
                "auth"
                    | "base_url"
                    | "api_key"
                    | "api_key_env"
                    | "endpoints"
                    | "protocol"
                    | "headers"
                    | "query"
            ) {
                return false;
            }
            if path.get(2).is_some_and(|s| s == "models")
                && path.len() >= 5
                && matches!(path[4].as_str(), "protocol" | "transport")
            {
                return false;
            }
        }
        if path.len() == 3 && path[0] == "providers" && path[2] == "reviewer" {
            return false;
        }
        if path.len() >= 6 && path[4] == "capabilities" && path[5] == "generation" {
            return false;
        }
        Self::config_field_applicable(document, path) || Self::config_path_present(document, path)
    }

    pub(super) fn config_field_applicable(
        document: &toml_edit::DocumentMut,
        path: &[String],
    ) -> bool {
        if path.len() == 3 && path[0] == "agents" && path[2] == "backend" {
            return path[1] == "reviewer";
        }
        if path.len() == 2 && path[0] == "subagents" {
            let swarm_only = matches!(
                path[1].as_str(),
                "max_depth"
                    | "max_concurrent"
                    | "max_descendants"
                    | "max_pending_messages"
                    | "max_message_bytes"
                    | "run_timeout_secs"
            );
            if swarm_only {
                return Self::config_text(document, &["subagents", "mode"]).as_deref()
                    == Some("swarm");
            }
        }
        if path.len() == 3
            && path[0] == "global"
            && path[1] == "session_archive"
            && path[2] == "older_than_days"
        {
            return Self::config_bool(document, &["global", "session_archive", "enabled"])
                .unwrap_or(true);
        }
        if path.len() == 3 && path[0] == "global" && path[1] == "retry" {
            return Self::config_retry_field_applicable(document, None, &path[2]);
        }
        if path.len() == 4 && path[0] == "providers" && path[2] == "retry" {
            return Self::config_retry_field_applicable(document, Some(&path[1]), &path[3]);
        }
        if path.len() == 4 && path[0] == "providers" && path[2] == "auth" {
            let kind = Self::config_text(document, &["providers", &path[1], "auth", "type"]);
            return match path[3].as_str() {
                "account" => false,
                "name" => matches!(kind.as_deref(), Some("header" | "query")),
                "credential" | "credential_env" => kind.as_deref() != Some("none"),
                _ => true,
            };
        }
        if path[0] == "mcp" && (path.len() == 3 || path.len() == 4) {
            let kind = Self::config_text(document, &["mcp", &path[1], "type"]);
            let local = Self::config_table(
                document,
                &["mcp".to_string(), path[1].clone(), "local".to_string()],
            );
            let remote = Self::config_table(
                document,
                &["mcp".to_string(), path[1].clone(), "remote".to_string()],
            );
            let nested = local.is_some() || remote.is_some();
            let flat_local =
                crate::configuration::config_array_in(document, &["mcp", &path[1], "command"])
                    .is_some_and(|values| !values.is_empty())
                    || Self::config_table(
                        document,
                        &[
                            "mcp".to_string(),
                            path[1].clone(),
                            "environment".to_string(),
                        ],
                    )
                    .is_some_and(|table| table.iter().next().is_some());
            let flat_remote = Self::config_text(document, &["mcp", &path[1], "url"]).is_some()
                || Self::config_table(
                    document,
                    &["mcp".to_string(), path[1].clone(), "headers".to_string()],
                )
                .is_some_and(|table| table.iter().next().is_some())
                || Self::config_bool(document, &["mcp", &path[1], "oauth"]).unwrap_or(false);
            if path.len() == 4 {
                return match path[2].as_str() {
                    "local" => local.is_some() && remote.is_none(),
                    "remote" => remote.is_some() && local.is_none(),
                    _ => true,
                };
            }
            match path[2].as_str() {
                "type" => return !nested,
                "local" => {
                    return if nested {
                        local.is_some() && remote.is_none()
                    } else {
                        !flat_local && kind.as_deref() == Some("local")
                    };
                }
                "remote" => {
                    return if nested {
                        remote.is_some() && local.is_none()
                    } else {
                        !flat_remote && kind.as_deref() == Some("remote")
                    };
                }
                "command" | "environment" | "env" => {
                    return !nested && kind.as_deref() != Some("remote");
                }
                "url" | "headers" | "oauth" => {
                    return !nested && kind.as_deref() == Some("remote");
                }
                _ => {}
            }
        }
        if let Some((provider, model)) = Self::config_model_scope(path) {
            if path.len() == 6 && path[4] == "capabilities" {
                return Self::config_capability_applicable(document, provider, model, &path[5]);
            }
            if path.len() == 6 && path[4] == "generation" {
                return Self::config_generation_field_applicable(
                    document, provider, model, &path[5],
                );
            }
            if path.len() == 5 && path[4] == "generation" {
                return Self::config_generation_field_applicable(
                    document,
                    provider,
                    model,
                    "temperature",
                ) || [
                    "top_p",
                    "max_output_tokens",
                    "stop_sequences",
                    "reasoning_effort",
                    "reasoning_efforts",
                    "reasoning_summary",
                    "text_verbosity",
                    "parallel_tool_calls",
                    "service_tier",
                ]
                .iter()
                .any(|field| {
                    Self::config_generation_field_applicable(document, provider, model, field)
                });
            }
            if path.len() == 6 && path[4] == "transport" && path[5] == "websocket" {
                let protocol = Self::config_model_protocol(document, provider, model);
                return Self::config_protocol_allows(protocol.as_deref(), &["responses"]);
            }
            if path.len() == 5 && path[4] == "transport" {
                let protocol = Self::config_model_protocol(document, provider, model);
                return Self::config_protocol_allows(protocol.as_deref(), &["responses"]);
            }
            if path.len() == 6 && path[4] == "cache" {
                let cache_enabled = Self::config_bool(
                    document,
                    &["providers", provider, "models", model, "cache", "enabled"],
                )
                .or_else(|| {
                    Self::config_bool(document, &["providers", provider, "cache", "enabled"])
                })
                .unwrap_or(false);
                return match path[5].as_str() {
                    "namespace" => cache_enabled,
                    "retention" => {
                        let protocol = Self::config_model_protocol(document, provider, model);
                        cache_enabled
                            && Self::config_protocol_allows(protocol.as_deref(), &["responses"])
                    }
                    _ => true,
                };
            }
        }
        true
    }

    pub(super) fn config_effective_missing_value(
        document: &toml_edit::DocumentMut,
        path: &[String],
    ) -> Option<String> {
        match path {
            [providers, provider, model] if providers == "providers" && model == "model" => {
                return Self::config_provider_default_model(document, provider);
            }
            [providers, provider, models, id, protocol]
                if providers == "providers" && models == "models" && protocol == "protocol" =>
            {
                return Self::config_model_protocol(document, provider, id);
            }
            [active] if active == "active_provider" => {
                return Self::config_table_names(document, &["providers"])?
                    .into_iter()
                    .next();
            }
            _ => {}
        }
        if path.len() != 3 || path[0] != "agents" || path[1] != "reviewer" || path[2] != "backend" {
            return None;
        }
        let provider =
            Self::config_text(document, &["agents", "reviewer", "provider"]).or_else(|| {
                crate::configuration::config_array_in(
                    document,
                    &["agents", "reviewer", "allowed_models"],
                )
                .and_then(|routes| routes.first().cloned())
                .and_then(|route| {
                    route
                        .split_once('/')
                        .map(|(provider, _)| provider.to_string())
                })
            })?;
        (Self::config_text(document, &["providers", &provider, "reviewer"]).as_deref()
            == Some("jev"))
        .then(|| "jev".to_string())
    }

    pub(super) fn config_path_present(document: &toml_edit::DocumentMut, path: &[String]) -> bool {
        let refs: Vec<&str> = path.iter().map(String::as_str).collect();
        crate::configuration::config_value_in(document, &refs).is_some()
            || crate::configuration::config_array_in(document, &refs).is_some()
            || Self::config_table(document, path).is_some()
    }

    pub(super) fn config_bool(document: &toml_edit::DocumentMut, path: &[&str]) -> Option<bool> {
        crate::configuration::config_value_in(document, path).and_then(|value| {
            (value.0 == crate::configuration::ConfigEntryKind::Bool).then_some(value.1 == "true")
        })
    }

    pub(super) fn config_text(document: &toml_edit::DocumentMut, path: &[&str]) -> Option<String> {
        crate::configuration::config_value_in(document, path).map(|value| value.1)
    }

    pub(super) fn config_model_scope(path: &[String]) -> Option<(&str, &str)> {
        (path.len() >= 5 && path[0] == "providers" && path[2] == "models")
            .then(|| (path[1].as_str(), path[3].as_str()))
    }

    pub(super) fn config_model_protocol(
        document: &toml_edit::DocumentMut,
        provider: &str,
        model: &str,
    ) -> Option<String> {
        Self::config_text(
            document,
            &["providers", provider, "models", model, "protocol"],
        )
        .or_else(|| Self::config_text(document, &["providers", provider, "protocol"]))
    }

    pub(super) fn config_protocol_allows(protocol: Option<&str>, allowed: &[&str]) -> bool {
        allowed.contains(&protocol.unwrap_or("completions"))
    }

    pub(super) fn config_retry_field_applicable(
        document: &toml_edit::DocumentMut,
        provider: Option<&str>,
        field: &str,
    ) -> bool {
        let global_enabled =
            Self::config_bool(document, &["global", "retry", "enabled"]).unwrap_or(true);
        let global_backoff =
            Self::config_bool(document, &["global", "retry", "exponential_backoff"])
                .unwrap_or(true);
        let (enabled, backoff) = if let Some(provider) = provider {
            (
                Self::config_bool(document, &["providers", provider, "retry", "enabled"])
                    .unwrap_or(global_enabled),
                Self::config_bool(
                    document,
                    &["providers", provider, "retry", "exponential_backoff"],
                )
                .unwrap_or(global_backoff),
            )
        } else {
            (global_enabled, global_backoff)
        };
        match field {
            "enabled" => true,
            "backoff_multiplier" => enabled && backoff,
            _ => enabled,
        }
    }

    pub(super) fn config_capability_applicable(
        document: &toml_edit::DocumentMut,
        provider: &str,
        model: &str,
        field: &str,
    ) -> bool {
        field != "parallel_tool_calls"
            || Self::config_capability_override(document, provider, model, "tools") != Some(false)
    }

    fn config_capability_override(
        document: &toml_edit::DocumentMut,
        provider: &str,
        model: &str,
        field: &str,
    ) -> Option<bool> {
        Self::config_bool(
            document,
            &[
                "providers",
                provider,
                "models",
                model,
                "capabilities",
                field,
            ],
        )
        .or_else(|| Self::config_bool(document, &["providers", provider, "capabilities", field]))
    }

    pub(super) fn config_generation_field_applicable(
        document: &toml_edit::DocumentMut,
        provider: &str,
        model: &str,
        field: &str,
    ) -> bool {
        let caps = |name: &str| {
            Self::config_capability_override(document, provider, model, name) != Some(false)
        };
        let protocol = Self::config_model_protocol(document, provider, model);
        match field {
            "reasoning_effort" | "reasoning_efforts" => caps("reasoning"),
            "reasoning_summary" => {
                caps("reasoning")
                    && Self::config_protocol_allows(protocol.as_deref(), &["responses"])
            }
            "text_verbosity" => {
                Self::config_protocol_allows(protocol.as_deref(), &["responses", "completions"])
            }
            "parallel_tool_calls" => caps("parallel_tool_calls"),
            _ => true,
        }
    }

    pub(super) fn config_field_values(
        document: &toml_edit::DocumentMut,
        path: &[String],
    ) -> Option<Vec<String>> {
        if path.len() == 1 && path[0] == "active_provider" {
            return Self::config_table_names(document, &["providers"]);
        }
        if path.len() == 3 && path[0] == "providers" && path[2] == "model" {
            return Self::config_model_names(document, &path[1]);
        }
        if (path.len() == 3 && path[0] == "agents" && path[2] == "reasoning_effort")
            || (path.len() == 6
                && path[0] == "providers"
                && path[2] == "models"
                && path[4] == "generation"
                && path[5] == "reasoning_effort")
        {
            return Some(
                crate::configuration::REASONING_EFFORTS
                    .iter()
                    .map(|value| value.to_string())
                    .collect(),
            );
        }
        if path.len() == 3 && path[0] == "agents" && path[2] == "allowed_models" {
            return Some(
                Self::config_table_names(document, &["providers"])?
                    .into_iter()
                    .flat_map(|provider| {
                        Self::config_model_names(document, &provider)
                            .unwrap_or_default()
                            .into_iter()
                            .map(move |model| format!("{provider}/{model}"))
                    })
                    .collect(),
            );
        }
        if path.len() == 3 && path[0] == "agents" {
            match path[2].as_str() {
                "provider" => return Self::config_table_names(document, &["providers"]),
                "model" => {
                    let agent_provider = crate::configuration::config_value_in(
                        document,
                        &["agents", path[1].as_str(), "provider"],
                    )
                    .or_else(|| {
                        crate::configuration::config_value_in(document, &["active_provider"])
                    })
                    .map(|(_, value)| value)
                    .or_else(|| {
                        Self::config_table_names(document, &["providers"])?
                            .into_iter()
                            .next()
                    })?;
                    return Self::config_model_names(document, &agent_provider);
                }
                _ => {}
            }
        }
        let path_refs: Vec<&str> = path.iter().map(String::as_str).collect();
        let mut values = configuration::field_enum(&path_refs)?;
        if matches!(path_refs.as_slice(), ["providers", _, "auth", "type"]) {
            values.retain(|v| v != "openai-oauth");
        }
        Some(values)
    }

    fn config_model_names(
        document: &toml_edit::DocumentMut,
        provider: &str,
    ) -> Option<Vec<String>> {
        Self::config_table_names(document, &["providers", provider, "models"])
            .filter(|models| !models.is_empty())
            .or_else(|| {
                Self::config_text(document, &["providers", provider, "model"])
                    .map(|model| vec![model])
            })
    }

    pub(super) fn config_table_names(
        document: &toml_edit::DocumentMut,
        path: &[&str],
    ) -> Option<Vec<String>> {
        let path: Vec<String> = path.iter().map(|segment| segment.to_string()).collect();
        Some(
            Self::config_table(document, &path)?
                .iter()
                .filter(|(_, item)| item.as_table_like().is_some())
                .map(|(name, _)| name.to_string())
                .collect(),
        )
    }

    pub(super) fn expanded_field(&self) -> Option<ConfigFieldRef> {
        let dialog = self.state.dialog()?;
        dialog.config_fields.get(dialog.config_expanded?).cloned()
    }

    pub(super) fn selected_config_field(&self) -> Option<ConfigFieldRef> {
        let dialog = self.state.dialog()?;
        dialog.config_fields.get(dialog.selected).cloned()
    }

    pub(super) fn expanded_index(&self) -> Option<usize> {
        self.state
            .dialog()
            .and_then(|dialog| dialog.config_expanded)
    }

    pub(super) fn expand_config_field(&mut self, index: usize) {
        let Some(field) = self
            .state
            .dialog()
            .and_then(|dialog| dialog.config_fields.get(index).cloned())
        else {
            return;
        };
        let (ConfigFieldRef::List(path) | ConfigFieldRef::Choice(path)) = &field else {
            return;
        };
        let Some(document) = self.config_draft.as_ref() else {
            return;
        };
        let path_refs: Vec<&str> = path.iter().map(String::as_str).collect();
        let array = crate::configuration::config_array_in(document, &path_refs);
        let values = if matches!(field, ConfigFieldRef::List(_)) {
            array.unwrap_or_default()
        } else {
            Self::config_field_values(document, path).unwrap_or_default()
        };
        let current = crate::configuration::config_value_in(document, &path_refs)
            .map(|(_, value)| value)
            .or_else(|| Self::config_effective_missing_value(document, path))
            .or_else(|| configuration::declared_default(&path_refs));
        let mut items = values
            .iter()
            .map(|value| {
                let label = if Self::config_auto_capability_path(&path_refs) {
                    match value.as_str() {
                        "true" => self.state.t("config.enabled"),
                        "false" => self.state.t("config.disabled"),
                        _ => self.state.t("config.auto"),
                    }
                } else if matches!(
                    path_refs.as_slice(),
                    ["active_provider"] | ["agents", _, "provider"]
                ) {
                    provider_display_name(value).into_owned()
                } else if path_refs.last() == Some(&"reasoning_effort") {
                    self.state
                        .t_opt(&format!("config.effort_value.{value}"))
                        .unwrap_or_else(|| value.clone())
                } else {
                    value.clone()
                };
                DialogItem::new(value.clone(), label, None)
            })
            .collect::<Vec<_>>();
        if matches!(field, ConfigFieldRef::Choice(_))
            && Self::config_field_allows_custom(document, path)
        {
            items.push(DialogItem::new(
                CONFIG_CUSTOM_CHOICE.to_string(),
                self.state.t("config.custom_value"),
                None,
            ));
        }
        let selected = current
            .and_then(|current| {
                items
                    .iter()
                    .position(|item| item.id == current)
                    .or_else(|| {
                        items
                            .iter()
                            .position(|item| item.id == CONFIG_CUSTOM_CHOICE)
                    })
            })
            .unwrap_or(0);
        if let Some(dialog) = self.state.dialog_mut() {
            dialog.config_expanded = Some(index);
            dialog.config_detail_items = items;
            dialog.config_detail_selected = selected;
            dialog.config_detail_target = None;
        }
    }

    pub(super) fn collapse_config_field(&mut self) {
        if let Some(handle) = self.config_import.take() {
            handle.abort();
        }
        if let Some(dialog) = self.state.dialog_mut() {
            dialog.config_panel = None;
            dialog.config_expanded = None;
            dialog.config_detail_items.clear();
            dialog.config_detail_selected = 0;
            dialog.config_detail_target = None;
        }
    }

    /// A field whose schema is an open string still accepts hand-written values.
    pub(super) fn config_field_allows_custom(
        document: &toml_edit::DocumentMut,
        path: &[String],
    ) -> bool {
        let path_refs: Vec<&str> = path.iter().map(String::as_str).collect();
        if Self::config_max_output_path(&path_refs) {
            return true;
        }
        crate::configuration::field_enum(&path_refs).is_none()
            && Self::config_field_values(document, path).is_some()
    }

    pub(super) fn config_list_has_choices(&self, path: &[String]) -> bool {
        self.config_draft
            .as_ref()
            .is_some_and(|document| Self::config_field_values(document, path).is_some())
    }

    pub(super) fn show_config_element_choices(&mut self, path: &[String], index: usize) {
        let Some(document) = self.config_draft.as_ref() else {
            return;
        };
        let Some(values) = Self::config_field_values(document, path) else {
            return;
        };
        let items = values
            .iter()
            .map(|value| DialogItem::new(value.clone(), value.clone(), None))
            .collect::<Vec<_>>();
        if let Some(dialog) = self.state.dialog_mut() {
            dialog.config_detail_items = items;
            dialog.config_detail_selected = 0;
            dialog.config_detail_target = Some(index);
        }
    }

    pub(super) fn reopen_config_detail(&mut self, index: usize, selected: usize) {
        self.collapse_config_field();
        self.expand_config_field(index);
        if let Some(dialog) = self.state.dialog_mut() {
            let last = dialog.config_detail_items.len().saturating_sub(1);
            dialog.config_detail_selected = selected.min(last);
        }
    }

    pub(super) fn accept_config_detail(&mut self) {
        let Some(field) = self.expanded_field() else {
            return;
        };
        let Some(dialog) = self.state.dialog() else {
            return;
        };
        let selected = dialog.config_detail_selected;
        let target = dialog.config_detail_target;
        let Some(item) = dialog.config_detail_items.get(selected).cloned() else {
            return;
        };
        let value = item.id.clone();
        match field {
            ConfigFieldRef::List(path) => match target {
                Some(index) => self.commit_config_list_item(&path, index, &value),
                None if self.config_list_has_choices(&path) => {
                    self.show_config_element_choices(&path, selected)
                }
                None => self.begin_config_list_item_edit(ConfigFieldRef::ListItem(path, selected)),
            },
            ConfigFieldRef::Choice(path) => {
                if item.id == CONFIG_CUSTOM_CHOICE {
                    self.collapse_config_field();
                    self.begin_config_edit(&path);
                } else {
                    self.apply_config_choice(&path, &value);
                }
            }
            _ => {}
        }
    }

    pub(super) fn apply_config_choice(&mut self, path: &[String], value: &str) {
        let path_refs: Vec<&str> = path.iter().map(String::as_str).collect();
        let Some(scalar) = Self::config_scalar_for(&path_refs, value) else {
            self.config_invalid_number();
            return;
        };
        let result = self.edit_config_document(|document| {
            crate::configuration::set_config_scalar(document, &path_refs, scalar)
        });
        match result {
            Ok(()) => {
                self.collapse_config_field();
                self.refresh_config_dialog();
            }
            Err(error) => self.report_config_save_failure(error),
        }
    }

    fn config_auto_capability_path(path: &[&str]) -> bool {
        let Some((_, prefix)) = path.split_last() else {
            return false;
        };
        prefix.last() == Some(&"capabilities")
    }

    fn config_max_output_path(path: &[&str]) -> bool {
        let Some((last, prefix)) = path.split_last() else {
            return false;
        };
        prefix.last() == Some(&"generation") && *last == "max_output_tokens"
    }

    fn config_scalar_for(path: &[&str], value: &str) -> Option<crate::configuration::ConfigScalar> {
        if Self::config_auto_capability_path(path) {
            return Some(match value {
                "true" => crate::configuration::ConfigScalar::Bool(true),
                "false" => crate::configuration::ConfigScalar::Bool(false),
                _ => crate::configuration::ConfigScalar::String(value.to_string()),
            });
        }
        if Self::config_max_output_path(path) {
            return match value {
                "auto" | "omit" => Some(crate::configuration::ConfigScalar::String(
                    value.to_string(),
                )),
                _ => value
                    .parse::<i64>()
                    .ok()
                    .map(crate::configuration::ConfigScalar::Integer),
            };
        }
        Some(crate::configuration::ConfigScalar::String(
            value.to_string(),
        ))
    }

    fn config_invalid_number(&mut self) {
        let message = self.state.t("config.invalid_number");
        if let Some(dialog) = self.state.dialog_mut() {
            dialog.config_error = Some(message.clone());
        }
        self.state.show_toast(message, ToastKind::Error);
    }

    fn commit_config_scalar(&mut self, path: &[&str], scalar: crate::configuration::ConfigScalar) {
        let result = self.edit_config_document(|document| {
            crate::configuration::set_config_scalar(document, path, scalar)
        });
        match result {
            Ok(()) => {
                self.state.config_edit = None;
                self.refresh_config_dialog();
            }
            Err(error) => self.report_config_save_failure(error),
        }
    }

    pub(super) fn append_config_list_item(&mut self) {
        let Some(ConfigFieldRef::List(path)) = self.expanded_field() else {
            return;
        };
        let path_refs: Vec<&str> = path.iter().map(String::as_str).collect();
        let next = self
            .config_draft
            .as_ref()
            .and_then(|document| crate::configuration::config_array_in(document, &path_refs))
            .map(|values| values.len())
            .unwrap_or(0);
        if self.config_list_has_choices(&path) {
            self.show_config_element_choices(&path, next);
            return;
        }
        let field = ConfigFieldRef::ListItem(path, next);
        if let Some(dialog) = self.state.dialog_mut() {
            dialog
                .config_detail_items
                .push(DialogItem::new(String::new(), String::new(), None));
            dialog.config_detail_selected = dialog.config_detail_items.len() - 1;
        }
        self.state.config_edit = Some(crate::frontend::tui::state::ConfigEditState {
            field,
            cursor: 0,
            buffer: String::new(),
        });
    }

    pub(super) fn remove_config_list_item(&mut self) {
        let Some(ConfigFieldRef::List(path)) = self.expanded_field() else {
            return;
        };
        let Some(index) = self
            .state
            .dialog()
            .map(|dialog| dialog.config_detail_selected)
        else {
            return;
        };
        let path_refs: Vec<&str> = path.iter().map(String::as_str).collect();
        let Some(mut values) = self
            .config_draft
            .as_ref()
            .and_then(|document| crate::configuration::config_array_in(document, &path_refs))
        else {
            return;
        };
        if index >= values.len() {
            return;
        }
        values.remove(index);
        let result = self.edit_config_document(|document| {
            crate::configuration::set_config_scalar(
                document,
                &path_refs,
                crate::configuration::ConfigScalar::Array(values),
            )
        });
        match result {
            Ok(()) => {
                self.refresh_config_dialog();
                if let Some(expanded) = self.expanded_index() {
                    self.reopen_config_detail(expanded, index);
                }
            }
            Err(error) => self.report_config_save_failure(error),
        }
    }

    pub(super) fn begin_config_list_item_edit(&mut self, field: ConfigFieldRef) {
        let ConfigFieldRef::ListItem(path, index) = &field else {
            return;
        };
        let path_refs: Vec<&str> = path.iter().map(String::as_str).collect();
        let buffer = self
            .config_draft
            .as_ref()
            .and_then(|document| crate::configuration::config_array_in(document, &path_refs))
            .and_then(|values| values.get(*index).cloned())
            .unwrap_or_default();
        self.state.config_edit = Some(crate::frontend::tui::state::ConfigEditState {
            field,
            cursor: buffer.len(),
            buffer,
        });
    }

    pub(super) fn commit_config_list_item(&mut self, path: &[String], index: usize, value: &str) {
        let path_refs: Vec<&str> = path.iter().map(String::as_str).collect();
        let mut values = self
            .config_draft
            .as_ref()
            .and_then(|doc| configuration::config_array_in(doc, &path_refs))
            .unwrap_or_default();
        let selected = if index >= values.len() {
            values.push(value.to_string());
            values.len() - 1
        } else {
            values[index] = value.to_string();
            index
        };
        let result = self.edit_config_document(|document| {
            crate::configuration::set_config_scalar(
                document,
                &path_refs,
                crate::configuration::ConfigScalar::Array(values),
            )
        });
        match result {
            Ok(()) => {
                self.refresh_config_dialog();
                if let Some(expanded) = self.expanded_index() {
                    self.reopen_config_detail(expanded, selected);
                }
            }
            Err(error) => self.report_config_save_failure(error),
        }
    }

    pub(super) fn commit_config_new_entry(&mut self, table: &str, name: &str) {
        if table == "providers" && crate::model::validate_config_identifier(name).is_err() {
            let message = self.state.t("config.provider_name_hint");
            if let Some(dialog) = self.state.dialog_mut() {
                dialog.config_error = Some(message)
            }
            return;
        }
        if name.is_empty() {
            return;
        }
        let path: Vec<String> = table
            .split('/')
            .map(str::to_string)
            .chain(std::iter::once(name.to_string()))
            .collect();
        if self
            .config_draft
            .as_ref()
            .is_some_and(|document| Self::config_path_present(document, &path))
        {
            let message = self.state.t_fmt("config.entry_exists", &[("name", name)]);
            if let Some(dialog) = self.state.dialog_mut() {
                dialog.config_error = Some(message.clone());
            }
            self.state.show_toast(message, ToastKind::Error);
            return;
        }
        self.state.config_edit = None;
        if let Some(dialog) = self.state.dialog_mut() {
            dialog.config_error = None
        }
        if table == "providers" {
            self.enter_config_table(path);
            self.handle_config_editor_accept();
        } else {
            self.commit_config_new_item(&path);
        }
    }

    pub(super) fn commit_config_new_item(&mut self, path: &[String]) {
        let path_refs: Vec<&str> = path.iter().map(String::as_str).collect();
        let item = crate::configuration::default_value(&path_refs)
            .unwrap_or_else(|| toml_edit::Item::Table(toml_edit::Table::new()));
        let result =
            self.edit_config_document(|document| Self::add_config_item(document, &path_refs, item));
        match result {
            Ok(()) => self.refresh_config_dialog(),
            Err(error) => self.report_config_save_failure(error),
        }
    }

    fn add_config_item(
        document: &mut toml_edit::DocumentMut,
        path_refs: &[&str],
        item: toml_edit::Item,
    ) -> Result<()> {
        if let ["providers", provider, "models", model] = path_refs {
            let existing = Self::config_model_names(document, provider).unwrap_or_default();
            if let [only] = existing.as_slice()
                && only != model
            {
                if Self::config_text(document, &["providers", provider, "model"]).is_none() {
                    crate::configuration::set_config_scalar(
                        document,
                        &["providers", provider, "model"],
                        crate::configuration::ConfigScalar::String(only.clone()),
                    )?;
                } else if Self::config_table_names(document, &["providers", provider, "models"])
                    .is_none_or(|models| models.is_empty())
                {
                    crate::configuration::set_config_item(
                        document,
                        &["providers", provider, "models", only],
                        toml_edit::Item::Table(toml_edit::Table::new()),
                    )?;
                }
            }
        }
        configuration::set_config_item(document, path_refs, item)
    }

    pub(super) fn sync_config_dialog_description(&mut self) {
        let description = self
            .state
            .dialog()
            .filter(|dialog| dialog.kind == DialogKind::ConfigEditor)
            .and_then(|dialog| {
                let item = dialog.selected_item()?;
                let field = dialog.config_fields.get(dialog.selected);
                self.config_detail_text(field, item)
            });
        if let Some(dialog) = self.state.dialog_mut()
            && dialog.kind == DialogKind::ConfigEditor
        {
            dialog.description = description;
        }
    }

    pub(super) fn config_detail_text(
        &self,
        field: Option<&ConfigFieldRef>,
        item: &DialogItem,
    ) -> Option<String> {
        if matches!(field,Some(ConfigFieldRef::NewEntry(table)) if table=="providers") {
            return Some(self.state.t("config.add_provider_hint"));
        }
        let mut lines = Vec::new();
        if let Some(description) = &item.description {
            lines.push(description.clone());
        }
        if let Some(path) = field.and_then(ConfigFieldRef::path) {
            let refs: Vec<&str> = path.iter().map(String::as_str).collect();
            let mut meta = vec![path.join(".")];
            if let Some(default) = crate::configuration::declared_default(&refs)
                && !(path.len() == 5 && path[4] == "protocol")
            {
                meta.push(format!("{} {default}", self.state.t("config.default")));
            }
            if let Some((kind, _)) = self
                .config_draft
                .as_ref()
                .and_then(|document| crate::configuration::config_value_in(document, &refs))
            {
                meta.push(self.state.t(Self::config_kind_key(kind)).to_string());
            }
            if item.modified {
                meta.push(self.state.t("config.modified"));
            }
            lines.push(meta.join(" · "));
        }
        (!lines.is_empty()).then(|| lines.join("\n"))
    }

    pub(super) fn config_kind_key(kind: crate::configuration::ConfigEntryKind) -> &'static str {
        match kind {
            crate::configuration::ConfigEntryKind::Text
            | crate::configuration::ConfigEntryKind::ReadOnly => "config.kind_text",
            crate::configuration::ConfigEntryKind::Integer => "config.kind_integer",
            crate::configuration::ConfigEntryKind::Float => "config.kind_float",
            crate::configuration::ConfigEntryKind::Bool => "config.kind_bool",
            crate::configuration::ConfigEntryKind::Array => "config.kind_array",
        }
    }

    pub(super) fn handle_config_editor_accept(&mut self) {
        if let Some(selected) = self
            .state
            .dialog()
            .and_then(|dialog| dialog.config_close_selected)
        {
            match selected {
                0 => {
                    if self.save_config_draft() {
                        self.state.close_dialog();
                        self.set_config_draft(None);
                    } else if let Some(dialog) = self.state.dialog_mut() {
                        dialog.config_close_selected = None;
                    }
                }
                1 => {
                    self.state.close_dialog();
                    self.set_config_draft(None);
                    self.state
                        .show_toast(self.state.t("config.discarded"), ToastKind::Info);
                }
                _ => {
                    if let Some(dialog) = self.state.dialog_mut() {
                        dialog.config_close_selected = None;
                    }
                }
            }
            return;
        }
        if self.expanded_index().is_some() {
            self.accept_config_detail();
            return;
        }
        let Some(dialog) = self.state.dialog() else {
            return;
        };
        let index = dialog.selected;
        let detail = dialog.selected_item().and_then(|item| item.detail.clone());
        let Some(field) = dialog.config_fields.get(index).cloned() else {
            return;
        };
        match field {
            ConfigFieldRef::NewEntry(table) => {
                self.state.config_edit = Some(crate::frontend::tui::state::ConfigEditState {
                    field: ConfigFieldRef::NewEntry(table),
                    cursor: 0,
                    buffer: String::new(),
                });
            }
            ConfigFieldRef::Choice(_) | ConfigFieldRef::List(_) => self.expand_config_field(index),
            ConfigFieldRef::Field(path) => {
                let path_refs: Vec<&str> = path.iter().map(String::as_str).collect();
                let kind = self
                    .config_draft
                    .as_ref()
                    .and_then(|document| {
                        crate::configuration::config_value_in(document, &path_refs)
                    })
                    .map(|(kind, _)| kind);
                match kind {
                    Some(crate::configuration::ConfigEntryKind::Bool) => {
                        self.toggle_config_bool(&path, detail.as_deref() == Some("true"))
                    }
                    Some(crate::configuration::ConfigEntryKind::Text)
                    | Some(crate::configuration::ConfigEntryKind::Integer)
                    | Some(crate::configuration::ConfigEntryKind::Float) => {
                        self.begin_config_edit(&path)
                    }
                    _ => {}
                }
            }
            ConfigFieldRef::NewField(path) => self.open_unset_field(path),
            ConfigFieldRef::Table(path) => self.enter_config_table(path),
            ConfigFieldRef::ListItem(..) | ConfigFieldRef::Action(_) => {}
        }
    }

    pub(super) fn enter_config_table(&mut self, path: Vec<String>) {
        if let Some(dialog) = self.state.dialog_mut() {
            let target = ConfigTab::for_path(&path);
            let switching = target.is_some_and(|tab| tab != dialog.config_tab);
            let old_index = dialog.config_tab.index();
            dialog.config_tab_paths[old_index] = dialog.config_path.clone();
            dialog.config_tab_selected[old_index] = dialog.selected;
            if !switching {
                dialog.config_selected[old_index]
                    .push((dialog.config_path.clone(), dialog.selected));
            } else if let Some(tab) = target {
                dialog.config_selected[tab.index()].clear();
            }
            if let Some(tab) = target {
                dialog.config_tab = tab;
            }
            dialog.config_path = path;
            dialog.config_fields.clear();
            dialog.config_search_return = None;
            dialog.selected = 0;
            dialog.query.clear();
            dialog.config_searching = false;
            let index = dialog.config_tab.index();
            dialog.config_tab_paths[index] = dialog.config_path.clone();
            dialog.config_tab_selected[index] = 0;
        }
        self.refresh_config_dialog();
        self.sync_config_dialog_description();
    }

    pub(super) fn leave_config_table(&mut self) -> bool {
        let Some(dialog) = self.state.dialog_mut() else {
            return false;
        };
        if dialog.config_nav {
            return false;
        }
        let tab_root = Self::config_tab_path(dialog.config_tab);
        if dialog.config_tab != ConfigTab::Overview && dialog.config_path == tab_root {
            let old_index = dialog.config_tab.index();
            dialog.config_tab_paths[old_index] = dialog.config_path.clone();
            dialog.config_tab_selected[old_index] = dialog.selected;
            dialog.config_tab = ConfigTab::Overview;
            let index = dialog.config_tab.index();
            dialog.config_path = dialog.config_tab_paths[index].clone();
            dialog.selected = dialog.config_tab_selected[index];
            dialog.config_fields.clear();

            dialog.query.clear();
            dialog.config_searching = false;
            self.refresh_config_dialog();
            self.sync_config_dialog_description();
            return true;
        }
        if dialog.config_path.is_empty() {
            return false;
        }
        if let Some((parent, selected)) = dialog.config_selected[dialog.config_tab.index()].pop() {
            dialog.config_path = parent;
            dialog.selected = selected;
        } else {
            dialog.config_path.pop();
            if !dialog.config_path.starts_with(&tab_root) {
                dialog.config_path = tab_root;
            }
            dialog.selected = 0;
        }
        let index = dialog.config_tab.index();
        dialog.config_fields.clear();
        dialog.config_tab_paths[index] = dialog.config_path.clone();
        dialog.config_tab_selected[index] = dialog.selected;
        self.refresh_config_dialog();
        self.sync_config_dialog_description();
        true
    }

    pub(super) fn select_config_tab(&mut self, tab: ConfigTab) {
        if self
            .state
            .dialog()
            .is_some_and(|dialog| dialog.config_tab == tab)
        {
            return;
        }
        if let Some(dialog) = self.state.dialog_mut() {
            let old_index = dialog.config_tab.index();
            dialog.config_tab_paths[old_index] = dialog.config_path.clone();
            dialog.config_tab_selected[old_index] = dialog
                .config_search_return
                .take()
                .unwrap_or(dialog.selected);
            let index = tab.index();
            dialog.config_tab = tab;
            let mut path = dialog.config_tab_paths[index].clone();
            if path.is_empty() && !tab.root_path().is_empty() {
                path = Self::config_tab_path(tab);
            }
            dialog.config_path = path;
            dialog.selected = dialog.config_tab_selected[index];
            dialog.config_fields.clear();
            dialog.query.clear();
            dialog.config_searching = false;
            dialog.config_expanded = None;
            dialog.config_detail_items.clear();
            dialog.config_detail_selected = 0;
            dialog.config_detail_target = None;
            let index = dialog.config_tab.index();
            dialog.config_tab_paths[index] = dialog.config_path.clone();
            dialog.config_tab_selected[index] = dialog.selected;
        }
        self.refresh_config_dialog();
        self.sync_config_dialog_description();
    }

    pub(super) fn cycle_config_tab(&mut self, forward: bool) {
        let Some(dialog) = self.state.dialog() else {
            return;
        };
        let tab = if forward {
            dialog.config_tab.next()
        } else {
            dialog.config_tab.previous()
        };
        self.select_config_tab(tab);
    }

    pub(super) fn start_config_search(&mut self) {
        if let Some(dialog) = self.state.dialog_mut() {
            dialog.config_nav = false;
            dialog.config_search_return = Some(dialog.selected);
            dialog.config_searching = true;
        }
        self.refresh_config_dialog();
        self.sync_config_dialog_description();
    }

    pub(super) fn cancel_config_search(&mut self) -> bool {
        let Some(dialog) = self.state.dialog_mut() else {
            return false;
        };
        if !dialog.config_searching && dialog.query.is_empty() {
            return false;
        }
        dialog.config_searching = false;
        dialog.selected = dialog.config_search_return.take().unwrap_or(0);
        dialog.config_fields.clear();
        dialog.query.clear();
        self.refresh_config_dialog();
        self.sync_config_dialog_description();
        true
    }

    pub(super) fn reset_config_field(&mut self) {
        if let Some(
            ConfigFieldRef::Field(path) | ConfigFieldRef::Choice(path) | ConfigFieldRef::List(path),
        ) = self.selected_config_field()
            && self
                .state
                .dialog()
                .and_then(DialogState::config_entry)
                .is_some()
            && self.remove_config_entry(&path)
        {
            self.state
                .show_toast(self.state.t("config.reset_value"), ToastKind::Info);
        }
    }

    fn remove_config_entry(&mut self, path: &[String]) -> bool {
        let refs = path.iter().map(String::as_str).collect::<Vec<_>>();
        let baseline = self.config_baseline_document();
        let keep = (1..path.len())
            .rev()
            .find(|&len| {
                let parent = &path[..len];
                ConfigFieldRef::is_named_entry(parent)
                    || baseline.is_some_and(|doc| Self::config_table(doc, parent).is_some())
            })
            .unwrap_or(0);
        let result = self.edit_config_document(|doc| {
            if let Some(target) = ConfigFieldRef::default_target(path) {
                let key = target.iter().map(String::as_str).collect::<Vec<_>>();
                if Self::config_text(doc, &key).as_ref() == path.last() {
                    configuration::remove_config_table(doc, &key)?;
                }
            }
            if Self::config_path_present(doc, path) {
                configuration::remove_config_table(doc, &refs)?;
                for len in (1..path.len()).rev() {
                    let models = matches!(&refs[..len], ["providers", _, "models"]);
                    if (len <= keep && !models)
                        || !Self::config_table(doc, &path[..len]).is_some_and(|t| t.is_empty())
                    {
                        break;
                    }
                    configuration::remove_config_table(doc, &refs[..len])?;
                }
            }
            Ok(())
        });
        match result {
            Ok(()) => {
                self.refresh_config_dialog();
                true
            }
            Err(error) => {
                self.report_config_save_failure(error);
                false
            }
        }
    }

    pub(super) fn toggle_config_bool(&mut self, segments: &[String], current: bool) {
        let path: Vec<&str> = segments.iter().map(String::as_str).collect();
        let result = self.edit_config_document(|document| {
            crate::configuration::set_config_scalar(
                document,
                &path,
                crate::configuration::ConfigScalar::Bool(!current),
            )
        });
        match result {
            Ok(()) => {
                self.refresh_config_dialog();
            }
            Err(error) => self.report_config_save_failure(error),
        }
    }

    pub(super) fn begin_config_edit(&mut self, path: &[String]) {
        let path_refs: Vec<&str> = path.iter().map(String::as_str).collect();
        let sensitive = configuration::sensitive_field(path);
        let buffer = if sensitive {
            String::new()
        } else {
            self.config_draft
                .as_ref()
                .and_then(|document| crate::configuration::config_value_in(document, &path_refs))
                .map(|(_, text)| text)
                .unwrap_or_default()
        };
        self.state.config_edit = Some(crate::frontend::tui::state::ConfigEditState {
            field: ConfigFieldRef::Field(path.to_vec()),
            cursor: buffer.len(),
            buffer,
        });
    }

    pub(super) fn commit_config_edit(&mut self) {
        let Some(edit) = self.state.config_edit.clone() else {
            return;
        };
        let value = edit.buffer.trim().to_string();
        if value.is_empty()
            && (edit.field.sensitive()
                || matches!(
                    self.selected_config_field(),
                    Some(ConfigFieldRef::NewField(_))
                ))
        {
            self.state.config_edit = None;
            return;
        }
        match edit.field {
            ConfigFieldRef::NewEntry(table) => {
                self.commit_config_new_entry(&table, &value);
            }
            ConfigFieldRef::ListItem(path, index) => {
                self.state.config_edit = None;
                self.commit_config_list_item(&path, index, &value);
            }
            ConfigFieldRef::NewField(path) | ConfigFieldRef::Field(path) => {
                let path_refs: Vec<&str> = path.iter().map(String::as_str).collect();
                if Self::config_auto_capability_path(&path_refs)
                    || Self::config_max_output_path(&path_refs)
                {
                    let Some(scalar) = Self::config_scalar_for(&path_refs, &value) else {
                        self.config_invalid_number();
                        return;
                    };
                    self.commit_config_scalar(&path_refs, scalar);
                    return;
                }
                let kind = self
                    .config_draft
                    .as_ref()
                    .and_then(|doc| configuration::config_value_in(doc, &path_refs))
                    .map(|(kind, _)| kind)
                    .or_else(|| configuration::field_kind(&path_refs))
                    .unwrap_or(ConfigEntryKind::Text);
                let scalar = match kind {
                    crate::configuration::ConfigEntryKind::Integer => match value.parse::<i64>() {
                        Ok(number) => crate::configuration::ConfigScalar::Integer(number),
                        Err(_) => {
                            let message = self.state.t("config.invalid_number");
                            if let Some(dialog) = self.state.dialog_mut() {
                                dialog.config_error = Some(message.clone());
                            }
                            self.state.show_toast(message, ToastKind::Error);
                            return;
                        }
                    },
                    crate::configuration::ConfigEntryKind::Float => match value.parse::<f64>() {
                        Ok(number) => crate::configuration::ConfigScalar::Float(number),
                        Err(_) => {
                            let message = self.state.t("config.invalid_float");
                            if let Some(dialog) = self.state.dialog_mut() {
                                dialog.config_error = Some(message.clone());
                            }
                            self.state.show_toast(message, ToastKind::Error);
                            return;
                        }
                    },
                    _ => crate::configuration::ConfigScalar::String(value.clone()),
                };
                self.commit_config_scalar(&path_refs, scalar);
            }
            ConfigFieldRef::Choice(_)
            | ConfigFieldRef::List(_)
            | ConfigFieldRef::Table(_)
            | ConfigFieldRef::Action(_) => {}
        }
    }

    pub(super) fn report_config_save_failure(&mut self, error: anyhow::Error) {
        tracing::warn!(%error, "failed to persist configuration change");
        let error_text = if error.is::<crate::configuration::ConfigConflict>() {
            self.state.t("config.save_conflict")
        } else {
            format!("{error:#}")
        };
        if let Some(dialog) = self.state.dialog_mut() {
            dialog.config_error = Some(error_text.clone());
        }
        self.state.show_toast(
            self.state
                .t_fmt("config.save_failed", &[("error", &error_text)]),
            ToastKind::Error,
        );
    }

    pub(super) fn refresh_config_dialog(&mut self) {
        let (items, fields) = self.config_dialog_items();
        let title = self.state.t("config.title");
        if let Some(dialog) = self.state.dialog_mut() {
            let selected = dialog
                .config_fields
                .get(dialog.selected)
                .and_then(|field| fields.iter().position(|other| other == field))
                .unwrap_or_else(|| dialog.selected.min(items.len().saturating_sub(1)));
            dialog.title = title;
            dialog.items = items;
            dialog.config_fields = fields;
            dialog.selected = selected;
        }
        self.sync_config_dialog_description();
    }
    pub(super) fn show_config_dialog(&mut self) -> Result<Option<SubmittedCommand>> {
        let baseline = if let Some(path) = self.config_path.as_deref() {
            match crate::configuration::read_config_document(path) {
                Ok(document) => Some(document),
                Err(error) => {
                    let (key, reason) = match error.downcast_ref::<toml_edit::TomlError>() {
                        Some(error) => ("config.parse_failed", error.message().to_owned()),
                        None => ("config.read_failed", error.root_cause().to_string()),
                    };
                    let message = self.state.t_fmt(
                        key,
                        &[("path", &path.display().to_string()), ("error", &reason)],
                    );
                    self.state.show_toast(message, ToastKind::Error);
                    return Ok(Some(SubmittedCommand::LocalOnly));
                }
            }
        } else {
            None
        };
        self.set_config_draft(baseline);
        let (items, fields) = self.config_dialog_items();
        let mut dialog = DialogState::new(
            DialogKind::ConfigEditor,
            self.state.t("config.title"),
            None,
            items,
        );
        dialog.config_fields = fields;
        dialog.config_tab = ConfigTab::Overview;
        dialog.config_searching = false;
        dialog.selected = 0;
        self.state.open_dialog(dialog);
        self.sync_config_dialog_description();
        Ok(Some(SubmittedCommand::LocalOnly))
    }
}
