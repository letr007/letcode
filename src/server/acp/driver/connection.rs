use super::*;
use crate::model::fake::FakeClient;
use crate::server::acp::session_state::{ModelSummary, SessionSettings};
use crate::session::{SessionEngine, SessionFactory, SessionScope, StartedSession};
use indexmap::IndexMap;
use std::collections::VecDeque;
use std::path::Path;
use tokio::task::JoinSet;

struct Binding {
    driver: Driver,
    engine: SessionEngine,
    ingress: SessionEngineIngress,
    events: mpsc::UnboundedReceiver<SessionTransportEvent>,
}

impl Binding {
    fn new(mut started: StartedSession, forms: bool) -> Self {
        let settings = SessionSettings::new(
            started
                .models
                .iter()
                .map(ModelSummary::from_catalog_entry)
                .collect(),
            started.reasoning_effort,
        );
        let projection = started.projection;
        let state = SessionState::new(
            &projection.permission_mode_label,
            &projection.model_id,
            &settings,
        );
        let driver = Driver::new(projection.session_id, state, forms);
        Self {
            driver,
            ingress: started.engine.take_ingress(),
            events: started.engine.take_event_egress().into_receiver(),
            engine: started.engine,
        }
    }

    fn stop(mut self, cleanup: &mut JoinSet<()>) {
        let _ = self.ingress.shutdown();
        self.driver.closed();
        cleanup.spawn(join_engine(self.engine));
    }
}

async fn join_engine(engine: SessionEngine) {
    if let Err(error) = engine.join().await {
        tracing::warn!(%error, "ACP session engine shutdown failed");
    }
}

enum Reply {
    New(Responder<NewSessionResponse>),
    Load(Responder<LoadSessionResponse>),
    Slash { source: String, instance: String },
}

struct Opened {
    id: String,
    started: Option<StartedSession>,
    messages: Vec<ConversationMessage>,
}

impl Opened {
    fn discard(self, cleanup: &mut JoinSet<()>) {
        if let Some(mut session) = self.started {
            let _ = session.engine.take_ingress().shutdown();
            cleanup.spawn(join_engine(session.engine));
        }
    }
}

struct Connection {
    manager: SessionManager,
    factory: SessionFactory,
    fake_client: Option<FakeClient>,
    forms: bool,
    sessions: IndexMap<String, Binding>,
    launches: VecDeque<(SessionLaunch, Reply)>,
    opening: JoinSet<(Reply, Result<Opened, Error>)>,
    cleanup: JoinSet<()>,
}

pub(in crate::server::acp) async fn run(
    manager: SessionManager,
    factory: SessionFactory,
    fake_client: Option<FakeClient>,
    client: ConnectionTo<Client>,
    mut requests: mpsc::UnboundedReceiver<DriverRequest>,
) -> Result<(), Error> {
    let mut connection = Connection {
        manager,
        factory,
        fake_client,
        forms: false,
        sessions: IndexMap::new(),
        launches: VecDeque::new(),
        opening: JoinSet::new(),
        cleanup: JoinSet::new(),
    };
    let result = connection.drive(&client, &mut requests).await;
    connection.shutdown().await;
    result
}

impl Connection {
    async fn drive(
        &mut self,
        client: &ConnectionTo<Client>,
        requests: &mut mpsc::UnboundedReceiver<DriverRequest>,
    ) -> Result<(), Error> {
        let mut cursor = 0;
        loop {
            if self.opening.is_empty()
                && let Some((mut launch, reply)) = self.launches.pop_front()
            {
                let manager = self.manager.clone();
                let factory = self.factory.clone();
                if let SessionLaunch::Create(settings) = &mut launch {
                    settings.fake_client = self.fake_client.map(Some);
                }
                self.opening.spawn_blocking(move || {
                    let result = open(&manager, &factory, launch, matches!(reply, Reply::Load(_)));
                    (reply, result)
                });
            }
            tokio::select! {
                () = client.incoming_closed() => return Ok(()),
                request = requests.recv() => match request {
                    Some(request) => self.request(request),
                    None => return Ok(()),
                },
                Some(job) = self.opening.join_next() => {
                    let (reply, result) = job.map_err(internal)?;
                    self.opened(client, reply, result)?;
                }
                Some(job) = self.cleanup.join_next() => {
                    if let Err(error) = job {
                        tracing::warn!(%error, "ACP background task failed");
                    }
                }
                (index, event) = next_event(&mut self.sessions, &mut cursor) => {
                    if let Some(event) = event {
                        let binding = &mut self.sessions[index];
                        binding.driver.handle_event(client, &self.manager, event)?;
                    } else if let Some((_, binding)) = self.sessions.swap_remove_index(index) {
                        binding.stop(&mut self.cleanup);
                    }
                }
            }
        }
    }

    fn request(&mut self, request: DriverRequest) {
        match request {
            DriverRequest::Initialized { capabilities } => {
                self.forms = elicitation_form_supported(&capabilities);
                for binding in self.sessions.values_mut() {
                    binding.driver.elicitation_forms = self.forms;
                }
            }
            DriverRequest::NewSession { responder } => {
                self.launches.push_back((
                    SessionLaunch::Create(Default::default()),
                    Reply::New(responder),
                ));
            }
            DriverRequest::Load {
                session_id,
                responder,
            } => {
                self.launches.push_back((
                    SessionLaunch::Resume(session_id_text(&session_id).to_owned()),
                    Reply::Load(responder),
                ));
            }
            DriverRequest::ListSessions {
                cwd,
                cursor,
                responder,
            } => {
                let manager = self.manager.clone();
                self.cleanup.spawn_blocking(move || {
                    match list_sessions(&manager, cwd.as_deref(), cursor.as_deref()) {
                        Ok(page) => {
                            let _ = responder.respond(page);
                        }
                        Err(error) => {
                            let _ = responder.respond_with_error(error);
                        }
                    }
                });
            }
            DriverRequest::Session {
                session_id,
                request,
            } => {
                let id = session_id_text(&session_id);
                let Some(binding) = self.sessions.get_mut(id) else {
                    request.fail(unknown_session(id));
                    return;
                };
                if let Some(launch) = binding.driver.handle_request(&binding.ingress, request) {
                    self.launches.push_back((
                        launch,
                        Reply::Slash {
                            source: id.to_owned(),
                            instance: binding.ingress.instance_id().to_string(),
                        },
                    ));
                }
            }
        }
    }

    fn opened(
        &mut self,
        client: &ConnectionTo<Client>,
        reply: Reply,
        result: Result<Opened, Error>,
    ) -> Result<(), Error> {
        if let Reply::Slash { source, instance } = &reply
            && self
                .sessions
                .get(source)
                .is_none_or(|s| s.ingress.instance_id().to_string() != *instance)
        {
            if let Ok(opened) = result {
                opened.discard(&mut self.cleanup);
            }
            return Ok(());
        }
        let opened = match result {
            Ok(opened) => opened,
            Err(error) => return self.reject(reply, error),
        };
        let Opened {
            id,
            started,
            messages,
        } = opened;
        if let Some(started) = started
            && let Some(previous) = self
                .sessions
                .insert(id.clone(), Binding::new(started, self.forms))
        {
            previous.stop(&mut self.cleanup);
        }
        let Some(binding) = self.sessions.get(&id) else {
            return self.reject(reply, unknown_session(&id));
        };
        let driver = &binding.driver;
        match reply {
            Reply::New(responder) => {
                let _ = responder.respond(driver.new_session_response());
                driver.announce_available_commands(client)?;
            }
            Reply::Load(responder) => {
                driver.report_mode_change(client, &id)?;
                replay_history(client, &id, &messages)?;
                let _ = responder.respond(driver.load_response());
                driver.announce_available_commands(client)?;
            }
            Reply::Slash { source, .. } => {
                driver.report_mode_change(client, &id)?;
                driver.announce_available_commands(client)?;
                self.sessions[&source]
                    .driver
                    .settle_command(&[CommandOutcome::Session], None);
            }
        }
        Ok(())
    }

    fn reject(&mut self, reply: Reply, error: Error) -> Result<(), Error> {
        match reply {
            Reply::New(responder) => {
                let _ = responder.respond_with_error(error);
            }
            Reply::Load(responder) => {
                let _ = responder.respond_with_error(error);
            }
            Reply::Slash { source, .. } => {
                self.sessions[&source]
                    .driver
                    .settle_command(&[CommandOutcome::Session], Some(error));
            }
        }
        Ok(())
    }

    async fn shutdown(mut self) {
        for binding in self.sessions.into_values() {
            binding.stop(&mut self.cleanup);
        }
        while let Some(result) = self.opening.join_next().await {
            if let Ok((_, Ok(opened))) = result {
                opened.discard(&mut self.cleanup);
            }
        }
        while let Some(result) = self.cleanup.join_next().await {
            if let Err(error) = result {
                tracing::warn!(%error, "ACP background task failed");
            }
        }
    }
}

async fn next_event(
    sessions: &mut IndexMap<String, Binding>,
    cursor: &mut usize,
) -> (usize, Option<SessionTransportEvent>) {
    std::future::poll_fn(|cx| {
        for _ in 0..sessions.len() {
            let index = *cursor % sessions.len();
            *cursor = index + 1;
            let binding = &mut sessions[index];
            if let Poll::Ready(event) = binding.driver.poll_event(cx, &mut binding.events) {
                return Poll::Ready((index, event));
            }
        }
        Poll::Pending
    })
    .await
}

fn open(
    manager: &SessionManager,
    factory: &SessionFactory,
    launch: SessionLaunch,
    replay: bool,
) -> Result<Opened, Error> {
    let id = match launch {
        SessionLaunch::Create(_) => {
            let started = factory(launch).map_err(internal)?;
            return Ok(Opened {
                id: started.projection.session_id.clone(),
                started: Some(started),
                messages: Vec::new(),
            });
        }
        SessionLaunch::Resume(id) => id,
    };
    let id = resolve(manager, &id, replay)?;
    if manager.get(&id).is_some() {
        let messages = if replay {
            let records = manager.history(&id).map_err(internal)?;
            history(&id, records)?
        } else {
            Vec::new()
        };
        return Ok(Opened {
            id,
            started: None,
            messages,
        });
    }
    let mut started = factory(SessionLaunch::Resume(id.clone())).map_err(|error| {
        if matches!(
            error.downcast_ref::<crate::session::lifecycle::ResolveSessionError>(),
            Some(crate::session::lifecycle::ResolveSessionError::NotFound { .. })
        ) {
            unknown_session(&id)
        } else {
            internal(error)
        }
    })?;
    let messages = if replay && let Some(restored) = started.restored.take() {
        crate::session::restore::restored_redacted_messages(&id, &restored.protocol_frames)
    } else {
        Vec::new()
    };
    Ok(Opened {
        id,
        started: Some(started),
        messages,
    })
}

fn resolve(manager: &SessionManager, id: &str, exact: bool) -> Result<String, Error> {
    let items = manager.list(SessionScope::Workspace).map_err(internal)?;
    if items.iter().any(|item| item.summary.session_id == id) {
        return Ok(id.to_owned());
    }
    if !exact {
        let mut matches = items
            .into_iter()
            .map(|item| item.summary.session_id)
            .filter(|candidate| candidate.starts_with(id));
        if let Some(candidate) = matches.next() {
            return if matches.next().is_some() {
                Err(invalid_params(format!("ambiguous session id: {id}")))
            } else {
                Ok(candidate)
            };
        }
    }
    Err(unknown_session(id))
}

fn history(
    id: &str,
    records: Vec<crate::event_store::TranscriptRecord>,
) -> Result<Vec<ConversationMessage>, Error> {
    let restored = crate::projection::project_recorded_runtime_restore_snapshot(
        id.to_owned(),
        records,
        crate::session::restore::default_resume_cursor(),
        &[],
    )
    .map_err(internal)?;
    Ok(crate::session::restore::restored_redacted_messages(
        id,
        &restored.protocol_frames,
    ))
}

fn list_sessions(
    manager: &SessionManager,
    cwd: Option<&Path>,
    cursor: Option<&str>,
) -> Result<ListSessionsResponse, Error> {
    const PAGE_SIZE: usize = 100;
    let root = manager.workspace().root();
    if cwd.is_some_and(|dir| crate::event_store::workspace_root(dir) != root.to_string_lossy()) {
        return Ok(ListSessionsResponse::new(Vec::new()));
    }
    let items = manager.list(SessionScope::Workspace).map_err(internal)?;
    let offset = if let Some(cursor) = cursor {
        items
            .iter()
            .position(|item| item.summary.session_id == cursor)
            .map(|index| index + 1)
            .ok_or_else(|| invalid_params("unknown session list cursor"))?
    } else {
        0
    };
    let mut page = items.into_iter().skip(offset).peekable();
    let mut sessions = Vec::new();
    for item in page.by_ref().take(PAGE_SIZE) {
        let summary = item.summary;
        let id = summary.session_id;
        let mut info = SessionInfo::new(id.clone(), root.to_owned());
        if let Some(title) = summary.title {
            let title = if item.active.is_some() {
                title
            } else {
                crate::session::redact::restore_session_text(&id, &title)
            };
            info = info.title(title);
        }
        if let Some(timestamp_ms) = summary.last_timestamp_ms {
            info = info.updated_at(iso8601_utc(timestamp_ms));
        }
        sessions.push(info);
    }
    let next = page.peek().and_then(|_| {
        sessions
            .last()
            .map(|info| session_id_text(&info.session_id).to_owned())
    });
    Ok(ListSessionsResponse::new(sessions).next_cursor(next))
}

fn internal(error: impl std::fmt::Display) -> Error {
    Error::new(ErrorCode::InternalError.into(), error.to_string())
}
