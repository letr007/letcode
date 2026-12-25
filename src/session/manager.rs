use super::engine::SessionEngineControl;
use super::handle::{Endpoint, SessionClosed, SessionHandle, SessionInstanceId};
use super::interaction::PendingInteractions;
use super::subscription::SessionView;
use crate::workspace::Workspace;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, Weak};

type Registry = HashMap<String, Weak<Endpoint>>;

pub(super) fn next_id() -> u128 {
    static PROCESS: LazyLock<u64> = LazyLock::new(|| getrandom::u64().expect("process identifier"));
    static NEXT: AtomicU64 = AtomicU64::new(1);
    (u128::from(*PROCESS) << 64) | u128::from(NEXT.fetch_add(1, Ordering::Relaxed))
}

#[derive(Clone)]
pub(crate) struct SessionManager {
    workspace: Arc<Workspace>,
    sessions_dir: Arc<Path>,
    sessions: Arc<Mutex<Registry>>,
    pub(super) interactions: PendingInteractions,
}

#[cfg(test)]
impl Default for SessionManager {
    fn default() -> Self {
        Self::new(Arc::new(Workspace::open(".").unwrap()), PathBuf::new())
    }
}

impl std::fmt::Debug for SessionManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionManager")
            .field("workspace", &self.workspace.root())
            .field("sessions_dir", &self.sessions_dir)
            .finish_non_exhaustive()
    }
}

impl SessionManager {
    pub(crate) fn new(workspace: Arc<Workspace>, sessions_dir: PathBuf) -> Self {
        Self {
            workspace,
            sessions_dir: sessions_dir.into(),
            sessions: Default::default(),
            interactions: Default::default(),
        }
    }

    pub(crate) fn workspace(&self) -> &Workspace {
        &self.workspace
    }

    pub(crate) fn sessions_dir(&self) -> &Path {
        &self.sessions_dir
    }

    pub(super) fn register(&self, endpoint: Endpoint) -> SessionHandle {
        let endpoint = Arc::new(endpoint);
        self.sessions
            .lock()
            .expect("session registry poisoned")
            .insert(endpoint.session_id.clone(), Arc::downgrade(&endpoint));
        SessionHandle(endpoint)
    }

    pub(crate) fn get(&self, id: &str) -> Option<SessionHandle> {
        let sessions = self.sessions.lock().expect("session registry poisoned");
        sessions.get(id)?.upgrade().map(SessionHandle)
    }

    pub(super) fn with_active<T>(
        &self,
        handle: &SessionHandle,
        f: impl FnOnce(&Endpoint) -> T,
    ) -> Result<T, SessionClosed> {
        let sessions = self.sessions.lock().expect("session registry poisoned");
        ensure_active(&sessions, handle)?;
        Ok(f(&handle.0))
    }

    pub(super) fn replace(
        &self,
        current: &SessionHandle,
        view: SessionView,
        drain: impl FnOnce(),
    ) -> Result<SessionHandle, SessionClosed> {
        let mut sessions = self.sessions.lock().expect("session registry poisoned");
        ensure_active(&sessions, current)?;
        current.0.interactions.close();
        drain();
        let id = view.projection.session_id.clone();
        current.0.publication.replace(view);
        let endpoint = Arc::new(Endpoint {
            manager: self.clone(),
            session_id: id,
            instance_id: SessionInstanceId::new(),
            publication: current.0.publication.clone(),
            interactions: current.0.interactions.reopen(),
            control: current.0.control.clone(),
            subagents: current.0.subagents.clone(),
        });
        sessions.remove(current.id());
        sessions.insert(endpoint.session_id.clone(), Arc::downgrade(&endpoint));
        Ok(SessionHandle(endpoint))
    }

    pub(crate) fn close(&self, handle: &SessionHandle) -> Result<(), SessionClosed> {
        self.stop(handle, None)
    }

    pub(super) fn stop(
        &self,
        handle: &SessionHandle,
        failure: Option<&str>,
    ) -> Result<(), SessionClosed> {
        self.unregister(handle, failure)?;
        handle
            .0
            .control
            .send(SessionEngineControl::Shutdown)
            .map_err(|_| SessionClosed)
    }

    pub(super) fn release(&self, handle: &SessionHandle) {
        let _ = self.unregister(handle, None);
    }

    fn unregister(
        &self,
        handle: &SessionHandle,
        failure: Option<&str>,
    ) -> Result<(), SessionClosed> {
        let mut sessions = self.sessions.lock().expect("session registry poisoned");
        ensure_active(&sessions, handle)?;
        sessions.remove(handle.id());
        handle.0.interactions.close();
        handle.0.publication.close(failure);
        Ok(())
    }
}

fn ensure_active(sessions: &Registry, handle: &SessionHandle) -> Result<(), SessionClosed> {
    let active = sessions.get(handle.id()).ok_or(SessionClosed)?;
    if active.as_ptr() != Arc::as_ptr(&handle.0) {
        return Err(SessionClosed);
    }
    Ok(())
}
