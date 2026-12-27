use std::env;

use crate::model::fake;
use crate::server::web::ServerCliOptions;
use anyhow::{Result, anyhow, bail};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum EntryMode {
    Acp,
    Server(ServerCliOptions),
    Cli { prompt: Option<String>, json: bool },
    Tui,
    Resume { session_id: String },
    ValidateConfig { path: Option<String> },
    GenerateSchema { check: bool },
    UpdateModels,
    Version,
    Help,
    Update { check_only: bool },
}

impl EntryMode {
    fn supports_startup_fake(&self) -> bool {
        matches!(self, Self::Tui | Self::Cli { .. } | Self::Acp)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CliOptions {
    pub entry_mode: EntryMode,
    pub fake_client: Option<fake::FakeClient>,
}

fn parse_fake_flag_value<I, S>(args: &mut I) -> Result<Option<fake::FakeClient>>
where
    I: Iterator<Item = S>,
    S: AsRef<str>,
{
    let Some(value) = args.next() else {
        bail!("--fake requires a mode ({})", fake::FakeClient::MODE_VALUES);
    };
    let value = value.as_ref();
    if value.is_empty() || value.starts_with('-') {
        bail!("--fake requires a mode ({})", fake::FakeClient::MODE_VALUES);
    }
    fake::FakeClient::parse_setting(value).ok_or_else(|| {
        anyhow!(
            "unknown --fake mode: {value} (expected {})",
            fake::FakeClient::MODE_VALUES
        )
    })
}

impl CliOptions {
    pub(crate) fn parse() -> Result<Self> {
        Self::parse_from(env::args().skip(1))
    }

    fn parse_from<I, S>(args: I) -> Result<Self>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut entry_mode = EntryMode::Tui;
        let mut json = false;
        let mut prompt: Option<String> = None;
        let mut fake_client: Option<Option<fake::FakeClient>> = None;
        let mut args = args.into_iter();

        while let Some(arg) = args.next() {
            match arg.as_ref() {
                "--cli" | "cli" | "repl" => {
                    entry_mode = EntryMode::Cli { prompt: None, json };
                }
                "--tui" | "tui" => {
                    if prompt.is_none() {
                        entry_mode = EntryMode::Tui;
                    }
                }
                "resume" => {
                    let Some(session_id) = args.next() else {
                        bail!("resume requires a session id");
                    };
                    let session_id = session_id.as_ref().to_string();
                    if session_id.is_empty() || session_id.starts_with('-') {
                        bail!("resume requires a session id");
                    }
                    if args.next().is_some() {
                        bail!("resume accepts exactly one session id");
                    }
                    entry_mode = EntryMode::Resume { session_id };
                    break;
                }
                "config" => {
                    let Some(subcommand) = args.next() else {
                        bail!("config requires a subcommand (validate)");
                    };
                    entry_mode = match subcommand.as_ref() {
                        "validate" => {
                            let path = args.next().map(|value| value.as_ref().to_string());
                            if args.next().is_some() {
                                bail!("config validate accepts at most one path argument");
                            }
                            EntryMode::ValidateConfig { path }
                        }
                        "schema" => {
                            let check = match args.next() {
                                None => false,
                                Some(value) if value.as_ref() == "check" => true,
                                Some(value) => {
                                    bail!("unknown config schema argument: {}", value.as_ref())
                                }
                            };
                            if args.next().is_some() {
                                bail!("config schema accepts at most one argument (check)");
                            }
                            EntryMode::GenerateSchema { check }
                        }
                        "update-models" => {
                            if args.next().is_some() {
                                bail!("config update-models accepts no arguments");
                            }
                            EntryMode::UpdateModels
                        }
                        other => bail!("unknown config subcommand: {other}"),
                    };
                    break;
                }
                "acp" => {
                    while let Some(flag) = args.next() {
                        match flag.as_ref() {
                            "--fake" => {
                                fake_client = Some(parse_fake_flag_value(&mut args)?);
                            }
                            other => bail!("unknown acp argument: {other}"),
                        }
                    }
                    entry_mode = EntryMode::Acp;
                    break;
                }
                subcommand @ ("serve" | "web") => {
                    let web_enabled = subcommand == "web";
                    let mut bind = None;
                    let mut token = None;
                    let mut public_url = None;
                    let mut open_browser = false;
                    while let Some(flag) = args.next() {
                        match flag.as_ref() {
                            "--bind" => {
                                let Some(val) = args.next() else {
                                    bail!("--bind requires a host:port value");
                                };
                                bind = Some(val.as_ref().to_string());
                            }
                            "--token" => {
                                let Some(val) = args.next() else {
                                    bail!("--token requires a value");
                                };
                                token = Some(val.as_ref().to_string());
                            }
                            "--public-url" => {
                                let Some(val) = args.next() else {
                                    bail!("--public-url requires a URL value");
                                };
                                public_url = Some(val.as_ref().to_string());
                            }
                            "--open" if web_enabled => {
                                open_browser = true;
                            }
                            other => bail!("unknown {subcommand} argument: {other}"),
                        }
                    }
                    entry_mode = EntryMode::Server(ServerCliOptions {
                        bind,
                        token,
                        public_url,
                        open_browser,
                        web_enabled,
                    });
                    break;
                }
                "--version" | "-V" | "version" => {
                    if args.next().is_some() {
                        bail!("version accepts no arguments");
                    }
                    entry_mode = EntryMode::Version;
                    break;
                }
                "--help" | "-h" | "help" => {
                    if args.next().is_some() {
                        bail!("help accepts no arguments");
                    }
                    entry_mode = EntryMode::Help;
                    break;
                }
                "update" => {
                    let check_only = match args.next() {
                        None => false,
                        Some(value) if value.as_ref() == "check" => true,
                        Some(value) => bail!("unknown update subcommand: {}", value.as_ref()),
                    };
                    if args.next().is_some() {
                        bail!("update accepts at most one subcommand (check)");
                    }
                    entry_mode = EntryMode::Update { check_only };
                    break;
                }
                "--json" => {
                    json = true;
                }
                "--prompt" | "-p" => {
                    let Some(value) = args.next() else {
                        bail!("{} requires a prompt value", arg.as_ref());
                    };
                    let value = value.as_ref();
                    if value.is_empty() || value.starts_with('-') {
                        bail!("{} requires a prompt value", arg.as_ref());
                    }
                    prompt = Some(value.to_string());
                }
                "--fake" => {
                    fake_client = Some(parse_fake_flag_value(&mut args)?);
                }
                value if value.starts_with('-') => bail!("unknown flag: {value}"),
                value => bail!("unknown argument: {value}"),
            }
        }

        if prompt.is_some() {
            match entry_mode {
                EntryMode::Tui | EntryMode::Cli { .. } => {
                    entry_mode = EntryMode::Cli {
                        prompt: prompt.clone(),
                        json,
                    };
                }
                _ => bail!("--prompt/-p cannot be combined with this subcommand"),
            }
        } else if matches!(entry_mode, EntryMode::Cli { .. }) {
            entry_mode = EntryMode::Cli { prompt: None, json };
        }

        if json
            && !matches!(
                entry_mode,
                EntryMode::Cli {
                    prompt: Some(_),
                    ..
                }
            )
        {
            bail!("--json requires --prompt/-p in one-shot mode");
        }

        if fake_client.is_some() && !entry_mode.supports_startup_fake() {
            bail!("--fake is only supported for new TUI, CLI, prompt, and ACP sessions");
        }

        Ok(Self {
            entry_mode,
            fake_client: fake_client.flatten(),
        })
    }
}

pub(crate) const USAGE: &str = "\
letcode - a terminal coding agent

Usage:
  letcode                              Start the interactive TUI (default)
  letcode --cli | repl                 Start the line-based REPL
  letcode -p <PROMPT> [--json]         Run one prompt and exit
  letcode resume <SESSION_ID>          Resume a session in the TUI
  letcode acp                          Start the ACP server on stdio
  letcode web [--open]                 Serve the embedded Web/PWA UI
  letcode serve                        Serve the HTTP/SSE API
  letcode config validate [PATH]       Validate the configuration file
  letcode config schema [check]        Emit or verify the JSON schema
  letcode config update-models         Update official model metadata
  letcode update [check]               Check for updates, or install one

Flags:
  -p, --prompt <PROMPT>   Prompt for one-shot mode
      --json              Print the JSON result object (requires -p)
      --fake <MODE>       Initial request disguise (auto|codex|anthropic|antigravity|off)
  -V, --version           Print the version
  -h, --help              Print this help
";

#[cfg(test)]
#[path = "../../../tests/internal/frontend/cli/options/options_tests.rs"]
mod tests;
