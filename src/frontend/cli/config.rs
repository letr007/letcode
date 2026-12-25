use crate::configuration;
use crate::model;
use anyhow::{Context, Result};

pub(crate) fn run_generate_schema(check: bool) -> Result<()> {
    configuration::generate_schema(std::path::Path::new(configuration::SCHEMA_FILE), check)
}

pub(crate) async fn run_update_models() -> Result<()> {
    use std::io::{IsTerminal, Write};

    let config_path = configuration::default_config_path()?;
    let directory = config_path
        .parent()
        .context("config directory missing")?
        .to_owned();
    let is_tty = std::io::stderr().is_terminal();
    let result = model::catalog::Catalog::update(&directory, |progress| {
        if !is_tty {
            return;
        }
        const BAR_WIDTH: usize = 20;
        let filled = progress
            .completed
            .saturating_mul(BAR_WIDTH)
            .checked_div(progress.total)
            .unwrap_or(0)
            .min(BAR_WIDTH);
        let bar = format!("{}{}", "█".repeat(filled), "░".repeat(BAR_WIDTH - filled));
        let mut stderr = std::io::stderr().lock();
        let _ = write!(
            stderr,
            "\r\x1b[2KUpdating model metadata [{bar}] {}/{} {}",
            progress.completed, progress.total, progress.item
        );
        let _ = stderr.flush();
    })
    .await;
    if is_tty {
        let mut stderr = std::io::stderr().lock();
        let _ = write!(stderr, "\r\x1b[2K");
        let _ = stderr.flush();
    }
    let count = result?;
    println!("Official model metadata updated ({count} models). Reload configuration to apply.");
    Ok(())
}

pub(crate) fn run_config_validate(path: Option<String>) -> Result<()> {
    let path = match path {
        Some(path) => std::path::PathBuf::from(path),
        None => configuration::default_config_path()?,
    };
    let report = configuration::validate_config_file(&path);
    if report.valid {
        println!("valid: {}", report.path);
        if let Some(provider) = &report.active_provider {
            println!("active_provider: {provider}");
        }
        if let Some(route) = &report.active_route {
            println!("active_route: {route}");
        }
        if let Some(mode) = &report.permission_mode {
            println!("permission_mode: {mode}");
        }
        if !report.providers.is_empty() {
            println!("providers: {}", report.providers.join(", "));
        }
        if !report.mcp_servers.is_empty() {
            println!("mcp: {}", report.mcp_servers.join(", "));
        }
        Ok(())
    } else {
        eprintln!("invalid: {}", report.path);
        if let Some(error) = &report.error {
            eprintln!("{error}");
        }
        std::process::exit(1);
    }
}
