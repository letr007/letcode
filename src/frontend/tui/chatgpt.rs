use super::{
    TuiState,
    input::InputAction,
    state::{ChatGptLoginLink, ChatGptView},
};
use crate::model::{
    chatgpt::{self, Account, CallbackInput, Login, Profile},
    provider_models::RemoteModel,
};
use anyhow::Result;
use futures_util::FutureExt;
use std::path::{Path, PathBuf};

enum Choice {
    Login(Option<String>),
    Models(Profile),
    Logout(String),
    Confirm(String),
    Cancel,
    Model(String, String),
}
enum Ready {
    Browser(Login),
    Connected(Profile),
    Models(Profile, Vec<RemoteModel>),
    SignedOut,
}

#[derive(Default)]
pub(super) struct Flow {
    dir: PathBuf,
    bound: Option<String>,
    choices: Vec<Choice>,
    browser: tokio::task::JoinSet<std::io::Result<()>>,
    callback: Option<CallbackInput>,
    job: Option<tokio::task::JoinHandle<Result<Ready>>>,
}

impl Drop for Flow {
    fn drop(&mut self) {
        if let Some(job) = self.job.take() {
            job.abort()
        }
    }
}

impl Flow {
    pub(super) fn start(
        &mut self,
        state: &mut TuiState,
        config_path: &Path,
        bound: Option<String>,
    ) {
        self.dir = crate::configuration::config_dir_of(config_path);
        self.bound = bound;
        self.accounts(state, true);
    }

    fn show(&mut self, state: &mut TuiState, title: &str, hint: &str, rows: Vec<(String, Choice)>) {
        let (items, choices) = rows.into_iter().unzip();
        self.choices = choices;
        state.chatgpt = Some(ChatGptView {
            title: state.t(title),
            login_link: None,
            hint: state.t(hint),
            items,
            selected: 0,
            error: None,
        });
    }

    fn accounts(&mut self, state: &mut TuiState, auto: bool) {
        let profiles = match chatgpt::profiles(&self.dir) {
            Ok(profiles) => profiles,
            Err(_) => {
                self.show(state, "chatgpt.manage", "chatgpt.storage", vec![]);
                return;
            }
        };
        let mut rows = vec![];
        for profile in profiles
            .into_iter()
            .filter(|p| self.bound.as_ref().is_none_or(|id| *id == p.id))
        {
            let name = &profile.label;
            if profile.signed_in && self.bound.is_none() {
                rows.push((
                    format!("{name}  ·  {}", state.t("chatgpt.models")),
                    Choice::Models(profile.clone()),
                ));
            }
            rows.push((
                format!("{name}  ·  {}", state.t("chatgpt.again")),
                Choice::Login(Some(profile.id.clone())),
            ));
            if profile.signed_in {
                rows.push((
                    format!("{name}  ·  {}", state.t("chatgpt.logout")),
                    Choice::Logout(profile.id),
                ));
            }
        }
        if self.bound.is_none() {
            if auto && rows.is_empty() {
                self.login(state, None);
                return;
            }
            rows.push((state.t("chatgpt.login"), Choice::Login(None)));
        }
        let hint = if rows.is_empty() {
            "chatgpt.unknown_account"
        } else {
            "chatgpt.plan"
        };
        self.show(state, "chatgpt.manage", hint, rows);
    }

    fn login(&mut self, state: &mut TuiState, id: Option<String>) {
        self.show(state, "chatgpt.login", "chatgpt.waiting", vec![]);
        let dir = self.dir.clone();
        self.job = Some(tokio::spawn(async move {
            Login::start(&dir, id).await.map(Ready::Browser)
        }));
    }

    fn models(&mut self, state: &mut TuiState, profile: Profile) {
        self.show(state, "chatgpt.connected", "chatgpt.loading", vec![]);
        let account = Account::new(&self.dir, &profile.id);
        self.job = Some(tokio::spawn(async move {
            let models = account.models().await?;
            Ok(Ready::Models(profile, models))
        }));
    }

    pub(super) fn poll(&mut self, state: &mut TuiState) {
        if let Some(result) = self.browser.try_join_next()
            && !matches!(result, Ok(Ok(())))
        {
            let message = state.t("chatgpt.browser_failed");
            if let Some(view) = &mut state.chatgpt {
                view.error = Some(message);
            }
        }
        let Some(result) = self.job.as_mut().and_then(|job| job.now_or_never()) else {
            return;
        };
        self.job = None;
        self.callback = None;
        self.browser = Default::default();
        match result.map_err(anyhow::Error::from).and_then(|r| r) {
            Ok(Ready::Browser(login)) => {
                self.callback = Some(login.callback());
                self.browser
                    .spawn(super::transcript_ratatui::open_hyperlink_url(
                        login.url.clone(),
                    ));
                if let Some(view) = &mut state.chatgpt {
                    view.login_link = Some(ChatGptLoginLink {
                        url: login.url.clone(),
                        ..Default::default()
                    });
                }
                self.job = Some(tokio::spawn(async move {
                    login.finish().await.map(Ready::Connected)
                }));
            }
            Ok(Ready::Connected(profile)) if self.bound.is_none() => self.models(state, profile),
            Ok(Ready::Connected(_)) => {
                self.accounts(state, false);
                let title = state.t("chatgpt.connected");
                if let Some(v) = &mut state.chatgpt {
                    v.title = title;
                }
            }
            Ok(Ready::SignedOut) => {
                self.accounts(state, false);
                let title = state.t("chatgpt.signed_out");
                if let Some(v) = &mut state.chatgpt {
                    v.title = title;
                }
            }
            Ok(Ready::Models(profile, models)) => {
                let rows = models
                    .into_iter()
                    .map(|model| {
                        let label = match model.display_name {
                            Some(name) if name != model.id => format!("{name} · {}", model.id),
                            _ => model.id.clone(),
                        };
                        (label, Choice::Model(profile.id.clone(), model.id))
                    })
                    .collect();
                self.show(state, "chatgpt.models", "chatgpt.plan", rows);
                if let Some(v) = &mut state.chatgpt {
                    v.title.push_str(&format!(" · {}", profile.label))
                }
            }
            Err(error) => {
                self.accounts(state, false);
                let message = state
                    .t_opt(&error.to_string())
                    .unwrap_or_else(|| state.t("chatgpt.failed"));
                if let Some(v) = &mut state.chatgpt {
                    v.error = Some(message)
                }
            }
        }
    }

    pub(super) fn handle(
        &mut self,
        state: &mut TuiState,
        action: InputAction,
    ) -> Option<(String, String)> {
        let translator = state.translator();
        let view = state.chatgpt.as_mut()?;
        match action {
            InputAction::DialogPaste(_) | InputAction::PasteFromClipboard => {
                let callback = self.callback.as_ref()?;
                let text = if let InputAction::DialogPaste(text) = action {
                    Ok(text)
                } else {
                    arboard::Clipboard::new()
                        .map_err(|_| "runtime.clipboard_unavailable")
                        .and_then(|mut clipboard| {
                            clipboard.get_text().map_err(|_| "runtime.paste_failed")
                        })
                };
                self.browser = Default::default();
                match text
                    .and_then(|url| callback.paste(&url).map_err(|_| "chatgpt.invalid_callback"))
                {
                    Ok(()) => {
                        self.callback = None;
                        view.login_link = None;
                        view.error = None;
                        view.hint = translator.t("chatgpt.completing");
                    }
                    Err(key) => view.error = Some(translator.t(key)),
                }
            }
            InputAction::CopyChatGptLink => {
                let link = view.login_link.as_mut()?;
                link.copy_result = Some(super::runtime::write_clipboard(link.url.clone()));
            }
            InputAction::DialogPrev => view.selected = view.selected.saturating_sub(1),
            InputAction::DialogNext => {
                view.selected = (view.selected + 1).min(view.items.len().saturating_sub(1))
            }
            InputAction::DialogCancel => {
                self.callback = None;
                self.browser = Default::default();
                if let Some(job) = self.job.take() {
                    job.abort()
                }
                state.chatgpt = None;
                self.choices.clear();
            }
            InputAction::DialogAccept if !self.choices.is_empty() => {
                let choice = self.choices.remove(view.selected);
                match choice {
                    Choice::Login(id) => self.login(state, id),
                    Choice::Models(profile) => self.models(state, profile),
                    Choice::Model(id, model) => {
                        state.chatgpt = None;
                        self.choices.clear();
                        return Some((id, model));
                    }
                    Choice::Cancel => self.accounts(state, false),
                    Choice::Logout(id) => self.show(
                        state,
                        "chatgpt.logout",
                        "chatgpt.confirm_logout",
                        vec![
                            (state.t("ui.cancel"), Choice::Cancel),
                            (state.t("chatgpt.logout"), Choice::Confirm(id)),
                        ],
                    ),
                    Choice::Confirm(id) => {
                        self.show(state, "chatgpt.logout", "chatgpt.logout", vec![]);
                        let account = Account::new(&self.dir, &id);
                        self.job = Some(tokio::spawn(async move {
                            account.logout().await.map(|_| Ready::SignedOut)
                        }));
                    }
                }
            }
            _ => {}
        }
        None
    }
}
