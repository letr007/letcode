use super::*;
use std::collections::BTreeSet;

fn collect_changes(
    state: &TuiState,
    before: Option<&dyn toml_edit::TableLike>,
    after: Option<&dyn toml_edit::TableLike>,
    path: &mut Vec<String>,
    changes: &mut Vec<DialogItem>,
) {
    let keys = [before, after]
        .into_iter()
        .flatten()
        .flat_map(|t| t.iter().map(|(key, _)| key))
        .collect::<BTreeSet<_>>();
    for key in keys {
        let old = before.and_then(|t| t.get(key));
        let new = after.and_then(|t| t.get(key));
        path.push(key.into());
        let tables = [old, new].map(|item| item.and_then(toml_edit::Item::as_table_like));
        if tables.iter().flatten().any(|t| !t.is_empty()) {
            collect_changes(state, tables[0], tables[1], path, changes);
        } else if old.map(|v| v.to_string()) != new.map(|v| v.to_string()) {
            let display = |item: Option<&toml_edit::Item>| match item {
                None => "—".into(),
                Some(item) => match item.as_value() {
                    Some(toml_edit::Value::Array(a)) => {
                        state.t_fmt("config.count", &[("count", &a.len().to_string())])
                    }
                    Some(value) => configuration::leaf_config_entry(path, value).display,
                    None => "{}".into(),
                },
            };
            changes.push(DialogItem::new(
                path.join("/"),
                path.join("."),
                Some(format!("{} → {}", display(old), display(new))),
            ));
        }
        path.pop();
    }
}

impl TuiRuntime {
    pub(super) fn config_changes(&self, document: &toml_edit::DocumentMut) -> Vec<DialogItem> {
        let mut changes = Vec::new();
        collect_changes(
            &self.state,
            self.config_baseline_document()
                .map(|doc| doc.as_table() as &dyn toml_edit::TableLike),
            Some(document.as_table()),
            &mut Vec::new(),
            &mut changes,
        );
        changes
    }

    pub(super) fn open_config_panel(&mut self, panel: ConfigPanel, items: Vec<DialogItem>) {
        if let Some(dialog) = self.state.dialog_mut() {
            dialog.config_panel = Some(panel);
            dialog.config_expanded = Some(dialog.selected);
            dialog.config_detail_selected = 0;
            dialog.config_detail_items = items;
        }
    }

    pub(in crate::frontend::tui::runtime) fn review_config_changes(&mut self) {
        if let Some(dialog) = self.state.dialog().filter(|d| d.config_dirty) {
            self.open_config_panel(ConfigPanel::Changes, dialog.config_changes.clone());
        }
    }

    pub(in crate::frontend::tui::runtime) fn confirm_remove_config_entry(
        &mut self,
        path: Vec<String>,
    ) {
        let items = vec![
            DialogItem::new("cancel", self.state.t("config.cancel"), None),
            DialogItem::new(
                "delete",
                self.state.t("config.remove"),
                Some(path.join(".")),
            ),
        ];
        self.open_config_panel(ConfigPanel::Remove(path), items);
    }
}
