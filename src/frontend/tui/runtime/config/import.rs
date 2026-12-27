use super::*;
use crate::model::provider_models::{RemoteModel, list_provider_models};
use futures_util::FutureExt;

impl TuiRuntime {
    pub(super) fn start_model_import(&mut self) {
        let (Some(path), Some(mut document), Some(dialog)) = (
            self.config_path.clone(),
            self.config_draft.clone(),
            self.state.dialog(),
        ) else {
            return;
        };
        let provider = dialog.config_path[1].clone();
        self.open_config_panel(ConfigPanel::Import(provider.clone()), Vec::new());
        self.config_import = Some(tokio::spawn(async move {
            if Self::config_provider_default_model(&document, &provider).is_none() {
                configuration::set_config_scalar(
                    &mut document,
                    &["providers", &provider, "model"],
                    configuration::ConfigScalar::String("letcode-draft-model".into()),
                )?;
            }
            let config =
                configuration::AppConfig::load_from_str_at_path(&path, &document.to_string())?;
            let resolved = &config.runtime_catalog.providers[&provider];
            list_provider_models(resolved).await
        }));
    }

    pub(in crate::frontend::tui::runtime) fn poll_config_import(&mut self) {
        let Some(result) = self
            .config_import
            .as_mut()
            .and_then(|handle| handle.now_or_never())
        else {
            return;
        };
        self.config_import = None;
        if !self
            .state
            .dialog()
            .is_some_and(|d| matches!(d.config_panel, Some(ConfigPanel::Import(_))))
        {
            return;
        }
        match result.map_err(anyhow::Error::from).and_then(|r| r) {
            Ok(models) => self.show_import_models(models),
            Err(error) => {
                self.collapse_config_field();
                let message = self
                    .state
                    .t_fmt("config.import_error", &[("error", &format!("{error:#}"))]);
                if let Some(d) = self.state.dialog_mut() {
                    d.config_error = Some(message)
                }
            }
        }
    }

    fn show_import_models(&mut self, models: Vec<RemoteModel>) {
        let Some(dialog) = self.state.dialog_mut() else {
            return;
        };
        let Some(ConfigPanel::Import(provider)) = &dialog.config_panel else {
            return;
        };
        let Some(doc) = self.config_draft.as_ref() else {
            return;
        };
        let mut existing = Self::config_model_names(doc, provider)
            .unwrap_or_default()
            .into_iter()
            .collect::<std::collections::HashSet<_>>();
        let overrides = existing
            .iter()
            .filter_map(|id| {
                Self::config_text(
                    doc,
                    &["providers", provider, "models", id, "model_override"],
                )
            })
            .collect::<Vec<_>>();
        existing.extend(overrides);
        let mut reserved = existing.clone();
        reserved.extend(models.iter().map(|m| m.id.clone()));
        dialog.config_error = None;
        dialog.config_detail_items = models
            .into_iter()
            .filter(|model| !existing.contains(&model.id))
            .map(|model| {
                let key = model.config_key(&mut reserved);
                DialogItem::new(key, model.id, model.display_name)
            })
            .collect();
        if dialog.config_detail_items.is_empty() {
            self.collapse_config_field();
            self.state
                .show_toast(self.state.t("config.import_empty"), ToastKind::Info);
        }
    }

    pub(in crate::frontend::tui::runtime) fn toggle_import_model(&mut self) {
        if let Some(d) = self.state.dialog_mut()
            && let Some(item) = d.config_detail_items.get_mut(d.config_detail_selected)
        {
            item.checked = !item.checked;
        }
    }

    pub(super) fn apply_model_import(&mut self, provider: &str) {
        let Some(dialog) = self.state.dialog() else {
            return;
        };
        let mut chosen = dialog
            .config_detail_items
            .iter()
            .filter(|i| i.checked)
            .cloned()
            .collect::<Vec<_>>();
        if chosen.is_empty() {
            let Some(current) = dialog
                .config_detail_items
                .get(dialog.config_detail_selected)
            else {
                return;
            };
            chosen.push(current.clone());
        }
        let result = self.edit_config_document(|document| {
            for model in chosen {
                let mut table = toml_edit::Table::new();
                if model.label != model.id {
                    table["model_override"] = toml_edit::value(model.label);
                }
                if let Some(display) = model.detail {
                    table["display"] = toml_edit::value(display);
                }
                Self::add_config_item(
                    document,
                    &["providers", provider, "models", &model.id],
                    toml_edit::Item::Table(table),
                )?;
            }
            Ok(())
        });
        self.collapse_config_field();
        match result {
            Ok(()) => self.refresh_config_dialog(),
            Err(error) => self.report_config_save_failure(error),
        }
    }
}
