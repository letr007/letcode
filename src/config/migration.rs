use anyhow::{Context, Result, anyhow, bail};
use toml_edit::{DocumentMut, Item, Table, TableLike, value};

pub(crate) fn migrate_legacy_flavors(config_text: &str) -> Result<Option<String>> {
    let mut document = config_text
        .parse::<DocumentMut>()
        .context("failed to parse config while migrating legacy flavors")?;
    let Some(providers) = document
        .as_table_mut()
        .get_mut("providers")
        .and_then(Item::as_table_like_mut)
    else {
        return Ok(None);
    };
    let provider_names = providers
        .iter()
        .map(|(name, _)| name.to_owned())
        .collect::<Vec<_>>();
    let mut migrated = false;
    for provider_name in provider_names {
        let Some(provider) = providers
            .get_mut(&provider_name)
            .and_then(Item::as_table_like_mut)
        else {
            continue;
        };
        let provider_path = format!("providers.{provider_name}");
        let provider_flavor = take_flavor(provider, &provider_path)?;
        let provider_variant = declared_variant(provider);
        if let Some(flavor) = provider_flavor {
            migrated = true;
            if provider_variant.is_none() {
                set_variant(provider, &flavor, &provider_path)?;
            }
        }
        let model_names = provider
            .get("models")
            .and_then(Item::as_table_like)
            .map(|models| {
                models
                    .iter()
                    .map(|(name, _)| name.to_owned())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        for model_name in model_names {
            let Some(model) = provider
                .get_mut("models")
                .and_then(Item::as_table_like_mut)
                .and_then(|models| models.get_mut(&model_name))
                .and_then(Item::as_table_like_mut)
            else {
                continue;
            };
            let model_path = format!("{provider_path}.models.{model_name}");
            let Some(flavor) = take_flavor(model, &model_path)? else {
                continue;
            };
            migrated = true;
            if declared_variant(model).is_none() {
                set_variant(model, &flavor, &model_path)?;
            }
        }
    }
    Ok(migrated.then(|| document.to_string()))
}

fn take_flavor(table: &mut dyn TableLike, path: &str) -> Result<Option<String>> {
    let Some(flavor) = table.remove("flavor") else {
        return Ok(None);
    };
    let Some(flavor) = flavor.as_str() else {
        bail!("{path}.flavor must be a string");
    };
    if !matches!(flavor, "standard" | "deepseek") {
        bail!("{path}.flavor must be \"standard\" or \"deepseek\"");
    }
    Ok(Some(flavor.to_owned()))
}

fn declared_variant(table: &dyn TableLike) -> Option<String> {
    table
        .get("protocol_settings")
        .and_then(Item::as_table_like)
        .and_then(|settings| settings.get("variant"))
        .and_then(Item::as_str)
        .map(str::to_owned)
}

fn set_variant(table: &mut dyn TableLike, variant: &str, path: &str) -> Result<()> {
    if table.get("protocol_settings").is_none() {
        table.insert("protocol_settings", Item::Table(Table::new()));
    }
    let settings = table
        .get_mut("protocol_settings")
        .and_then(Item::as_table_like_mut)
        .ok_or_else(|| anyhow!("{path}.protocol_settings must be a table"))?;
    settings.insert("variant", value(variant));
    Ok(())
}
