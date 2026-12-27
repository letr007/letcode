use super::AppConfig;
use super::persistence::{config_revision, read_config_text, resolve_config_target};
use anyhow::Result;
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;
use tokio::sync::mpsc;

#[derive(Clone)]
pub(crate) struct Configuration(Arc<Source>);

#[derive(Clone)]
pub(crate) struct ConfigSnapshot {
    pub config: Arc<AppConfig>,
    source: Arc<Source>,
}

#[derive(Clone, Debug)]
pub(crate) enum ConfigUpdate {
    Snapshot(Arc<AppConfig>),
    Failed(String),
}

pub(crate) struct ConfigSubscription {
    source: Arc<Source>,
    id: u64,
}

struct Source {
    state: Mutex<State>,
    watcher: Mutex<RecommendedWatcher>,
}

struct State {
    config: Arc<AppConfig>,
    failure: Option<String>,
    subscribers: HashMap<u64, Box<dyn Fn(ConfigUpdate) + Send + Sync>>,
    next_id: u64,
}

impl Configuration {
    pub(crate) fn watch(initial: AppConfig) -> Result<Self> {
        let path = initial.config_path.clone();
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let dir = parent.canonicalize()?;
        let name = path
            .file_name()
            .ok_or_else(|| anyhow::anyhow!("config path has no file name: {}", path.display()))?;
        let alias = dir.join(name);
        let (tx, rx) = mpsc::unbounded_channel();
        let mut watcher = notify::recommended_watcher(move |event| {
            let _ = tx.send(event);
        })?;
        watcher.watch(&dir, RecursiveMode::NonRecursive)?;
        let target = resolve_config_target(&path)?;
        if let Some(target_dir) = target.parent()
            && target_dir != dir
        {
            watcher.watch(target_dir, RecursiveMode::NonRecursive)?;
        }

        // The file may have changed between startup parsing and watcher registration.
        let (revision, update) = read_update(&path, Some(&initial.revision));
        let source = Arc::new(Source {
            state: Mutex::new(State {
                config: Arc::new(initial),
                failure: None,
                subscribers: HashMap::new(),
                next_id: 0,
            }),
            watcher: Mutex::new(watcher),
        });
        if let Some(update) = update {
            source.publish(update);
        }
        tokio::spawn(listen(
            Arc::downgrade(&source),
            rx,
            path,
            alias,
            target,
            revision,
        ));
        Ok(Self(source))
    }

    pub(crate) fn snapshot(&self) -> ConfigSnapshot {
        let state = self.0.state.lock().expect("configuration state poisoned");
        ConfigSnapshot {
            config: Arc::clone(&state.config),
            source: Arc::clone(&self.0),
        }
    }
}

impl ConfigSnapshot {
    pub(crate) fn subscribe(
        &self,
        publish: impl Fn(ConfigUpdate) + Send + Sync + 'static,
    ) -> ConfigSubscription {
        let mut state = self
            .source
            .state
            .lock()
            .expect("configuration state poisoned");
        if !Arc::ptr_eq(&self.config, &state.config) {
            publish(ConfigUpdate::Snapshot(Arc::clone(&state.config)));
        }
        if let Some(error) = &state.failure {
            publish(ConfigUpdate::Failed(error.clone()));
        }
        let id = state.next_id;
        state.next_id += 1;
        state.subscribers.insert(id, Box::new(publish));
        ConfigSubscription {
            source: Arc::clone(&self.source),
            id,
        }
    }
}

impl Drop for ConfigSubscription {
    fn drop(&mut self) {
        self.source
            .state
            .lock()
            .expect("configuration state poisoned")
            .subscribers
            .remove(&self.id);
    }
}

impl Source {
    fn publish(&self, update: ConfigUpdate) {
        let mut state = self.state.lock().expect("configuration state poisoned");
        match &update {
            ConfigUpdate::Snapshot(config) => {
                state.config = Arc::clone(config);
                state.failure = None;
            }
            ConfigUpdate::Failed(error) => state.failure = Some(error.clone()),
        }
        for subscriber in state.subscribers.values() {
            subscriber(update.clone());
        }
    }

    fn retarget(&self, alias: &Path, target: &mut PathBuf) -> Result<()> {
        let next = resolve_config_target(alias)?;
        if next.parent() != target.parent() {
            let mut watcher = self.watcher.lock().expect("configuration watcher poisoned");
            if let Some(dir) = next.parent()
                && Some(dir) != alias.parent()
            {
                watcher.watch(dir, RecursiveMode::NonRecursive)?;
            }
            if let Some(dir) = target.parent()
                && Some(dir) != alias.parent()
            {
                watcher.unwatch(dir)?;
            }
        }
        *target = next;
        Ok(())
    }
}

fn read_update(path: &Path, previous: Option<&str>) -> (Option<String>, Option<ConfigUpdate>) {
    let text = match read_config_text(path) {
        Ok(text) => text,
        Err(error) => return (None, Some(ConfigUpdate::Failed(format!("{error:#}")))),
    };
    let revision = config_revision(&text);
    if Some(revision.as_str()) == previous {
        return (Some(revision), None);
    }
    let update = match AppConfig::load_from_str_at_path(path, &text) {
        Ok(config) => ConfigUpdate::Snapshot(Arc::new(config)),
        Err(error) => ConfigUpdate::Failed(format!("{error:#}")),
    };
    (Some(revision), Some(update))
}

async fn listen(
    source: Weak<Source>,
    mut notifications: mpsc::UnboundedReceiver<notify::Result<Event>>,
    path: PathBuf,
    alias: PathBuf,
    mut target: PathBuf,
    mut revision: Option<String>,
) {
    while let Some(first) = notifications.recv().await {
        let mut changed = |event: notify::Result<Event>| match event {
            Ok(event) => {
                event.need_rescan()
                    || (matches!(
                        event.kind,
                        EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_)
                    ) && event.paths.iter().any(|p| p == &alias || p == &target))
            }
            Err(error) => {
                revision = None;
                if let Some(source) = source.upgrade() {
                    source.publish(ConfigUpdate::Failed(error.to_string()));
                }
                false
            }
        };
        if !changed(first) {
            continue;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        for _ in 0..notifications.len() {
            if let Ok(event) = notifications.try_recv() {
                changed(event);
            }
        }
        {
            let Some(source) = source.upgrade() else {
                break;
            };
            if let Err(error) = source.retarget(&alias, &mut target) {
                revision = None;
                source.publish(ConfigUpdate::Failed(format!("{error:#}")));
                continue;
            }
        }
        let config_path = path.clone();
        let loaded =
            tokio::task::spawn_blocking(move || read_update(&config_path, revision.as_deref()))
                .await;
        let Some(source) = source.upgrade() else {
            break;
        };
        let (next_revision, update) = match loaded {
            Ok(result) => result,
            Err(error) => (
                None,
                Some(ConfigUpdate::Failed(format!(
                    "configuration reload task failed: {error}"
                ))),
            ),
        };
        revision = next_revision;
        if let Some(update) = update {
            source.publish(update);
        }
    }
}

#[cfg(test)]
#[path = "../../tests/internal/configuration/watcher/watcher_tests.rs"]
mod watcher_tests;
