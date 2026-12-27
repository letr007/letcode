use super::Runtime;
use crate::event_store::remove_empty_session_file;
use crate::projection::runtime_context::RuntimeActiveContext;
use crate::session::engine::{active_route_has_api_key, mcp, report_load_errors};
use crate::session::interaction::Interactions;
use crate::session::restore::{restored_redacted_messages, session_title_from_records};
use crate::session::tasks::{delivery::Deliveries, shutdown_shells};
use crate::session::{ErrorEvent, SessionTransportEvent, SessionView};
use anyhow::{Result, anyhow, bail};
use std::sync::Arc;

impl Runtime {
    async fn stop_tasks(&mut self, action: &str) -> Result<()> {
        if let Some(historian) = &self.agent.historian_runtime {
            historian.cancel();
        }
        self.subagents.close_swarm_sessions();
        shutdown_shells(&mut self.user_shells, &self.model_shells).await?;
        if !self.subagents.wait_until_idle().await {
            bail!("failed to cancel active subagents before {action}");
        }
        Ok(())
    }

    async fn bind_instance(&mut self, next: Interactions) {
        self.interactions = next;
        self.deliveries = Deliveries::default();
        self.child_view.reset();
        if let Err(error) = self.mcp.shutdown().await {
            let _ = self
                .events
                .send(SessionTransportEvent::Error(ErrorEvent::new(
                    error.to_string(),
                )));
        }
        self.mcp = mcp::McpRuntime::start(&mut self.agent, &self.config);
        self.model_shells = self.lease.0.handle().shell_tasks();
        self.model_shells.set_redactor(self.agent.redactor());
        self.agent.shell_tasks = Some(Arc::new(self.model_shells.clone()));
    }

    async fn refresh(&mut self, session_id: String) -> Result<()> {
        let resume_swarm = self.agent.subagents_policy().mode
            == crate::configuration::SubagentMode::Swarm
            && !self.subagents.is_running();
        if resume_swarm {
            self.subagents.close_swarm_sessions();
            if !self.subagents.wait_until_idle().await {
                bail!("failed to settle swarm before reloading the current session");
            }
        }
        let restored = (|| -> Result<SessionTransportEvent> {
            let (records, branch_id) = {
                let recorder = self
                    .transcript
                    .lock()
                    .map_err(|_| anyhow!("transcript recorder poisoned"))?;
                (
                    recorder.records().to_vec(),
                    recorder.current_context_branch_id().map(str::to_string),
                )
            };
            if resume_swarm {
                self.subagents
                    .resume_swarm(&self.config.sessions_dir, &records)?;

                let runner = self.runner(self.events.clone(), None);
                runner.prepare_subagent_runtime(&mut self.agent)?;
            }
            let snapshot = crate::session::restore::project_runtime_restore_snapshot_with_children(
                session_id.clone(),
                records,
                crate::projection::SessionContextCursor {
                    branch_id,
                    leaf_sequence: None,
                },
                &self.config.sessions_dir,
            )?;
            Ok(SessionTransportEvent::SessionResumed {
                source: crate::session::SessionResumeSource::Current { draft: None },
                session_id,
                branch_id: snapshot.branch_id,
                messages: restored_redacted_messages(
                    &snapshot.session_id,
                    &snapshot.snapshot.active_protocol_frames(),
                ),
                records: snapshot.records,
                model_id: Some(self.agent.route_display_name()),
                token_usage: None,
                runtime_context: RuntimeActiveContext::try_from(&snapshot.snapshot)?,
                expert_models: self
                    .config
                    .expert_default_routes
                    .iter()
                    .map(|(name, route)| (name.clone(), route.display_name()))
                    .collect(),
            })
        })();
        let event = restored.unwrap_or_else(|error| {
            if resume_swarm {
                self.subagents.close_swarm_sessions();
            }
            SessionTransportEvent::Error(ErrorEvent::new(format!(
                "failed to refresh current session: {error}"
            )))
        });
        let _ = self.events.send(event);

        Ok(())
    }

    pub(super) async fn resume(&mut self, prefix: &str) -> Result<()> {
        let peer = self
            .peer
            .as_ref()
            .ok_or_else(|| anyhow!("cannot resume a session in a side conversation"))?;
        let session_id = crate::session::resolve_session_prefix(&self.config.sessions_dir, prefix)?;
        if self.agent.session_id() == Some(&session_id) {
            return self.refresh(session_id).await;
        }
        let (memory_snapshot, memory_errors) = self
            .agent
            .guidance()
            .map(|guidance| guidance.memory_snapshot())
            .unwrap_or_default();

        let mut prepared =
            crate::session::prepare_resume_package(&self.config.sessions_dir, session_id)
                .map_err(|error| anyhow!("failed to prepare resume: {error}"))?;
        let prepared_swarm = prepared
            .swarm
            .take()
            .map(|swarm| self.subagents.prepare_swarm(swarm))
            .transpose()
            .map_err(|error| anyhow!("failed to prepare resumed swarm: {error}"))?;
        let runtime_context = RuntimeActiveContext::try_from(&prepared.snapshot.snapshot)
            .map_err(|error| anyhow!("failed to validate restored session context: {error}"))?;
        let prepared_install = crate::session::restore::prepare_routed_resume_install(
            &self.agent,
            &self.transcript,
            prepared,
            Some(&self.config.new_session_default_route),
            memory_snapshot,
        )
        .map_err(|error| anyhow!("failed to prepare resumed session: {error}"))?;
        let resumed_event_session_id = prepared_install.session().session_id.clone();
        let resumed_event_branch_id = prepared_install.session().snapshot.branch_id.clone();
        let resumed_event_messages = restored_redacted_messages(
            &resumed_event_session_id,
            &prepared_install
                .session()
                .snapshot
                .snapshot
                .active_protocol_frames(),
        );
        let resumed_event_records = prepared_install.session().snapshot.records.clone();
        let resumed_title = session_title_from_records(&resumed_event_records);

        let peer_session = peer
            .prepare_session(
                resumed_event_session_id.clone(),
                resumed_title.clone(),
                true,
            )
            .map_err(|error| anyhow!("failed to prepare peer registration: {error}"))?;
        self.stop_tasks("resuming session").await?;
        let restored_fake_client =
            crate::projection::restore_latest_fake_client(&resumed_event_records);
        let (next, (notices, token_usage)) = match self.lease.replace(
            &self.transcript,
            || {
                peer_session.publish()?;
                let (notices, token_usage) = prepared_install.commit(
                    &mut self.agent,
                    &self.transcript,
                    self.config.new_session_permission_mode,
                );
                self.agent.set_fake_client(restored_fake_client);
                let mut view = SessionView::installed(
                    &self.agent,
                    resumed_event_session_id.clone(),
                    resumed_title,
                    runtime_context.clone(),
                    self.config.model_label(&self.agent),
                    active_route_has_api_key(
                        &self.agent,
                        &self
                            .route_keys
                            .lock()
                            .unwrap_or_else(|error| error.into_inner()),
                    ),
                );
                view.token_usage = Some(token_usage.clone());
                view.restore_history(
                    self.transcript
                        .lock()
                        .expect("transcript recorder poisoned")
                        .records(),
                );
                Ok((view, (notices, token_usage)))
            },
            || self.commands.retire_session(),
        ) {
            Ok(next) => next,

            Err(error) if error.is::<crate::session::handle::SessionClosed>() => return Err(error),
            Err(error) => bail!("failed to publish peer registration: {error}"),
        };
        self.bind_instance(next).await;
        if let Some(swarm) = prepared_swarm {
            let runner = self.runner(self.events.clone(), None);
            runner.install_swarm(&mut self.agent, swarm);
        }
        crate::session::engine::report_notices(&self.events, notices);
        let _ = self
            .events
            .send(SessionTransportEvent::FastModeTierChanged {
                tier: self.agent.fast_mode().and_then(|mode| mode.tier()),
            });
        let _ = self.events.send(SessionTransportEvent::FakeClientChanged {
            client: restored_fake_client,
        });
        self.reviewer.clear_sticky();
        let _ = self
            .events
            .send(SessionTransportEvent::PermissionModeChanged {
                mode: self.agent.permission_mode().to_string(),
            });
        let _ = self.events.send(SessionTransportEvent::SessionResumed {
            source: crate::session::SessionResumeSource::Loaded,
            session_id: resumed_event_session_id,
            branch_id: resumed_event_branch_id,
            messages: resumed_event_messages,
            records: resumed_event_records,
            model_id: Some(self.agent.route_display_name()),
            token_usage: Some(token_usage),
            runtime_context,
            expert_models: self
                .config
                .expert_default_routes
                .iter()
                .map(|(name, route)| (name.clone(), route.display_name()))
                .collect(),
        });
        report_load_errors(&self.events, memory_errors);
        if let Some(effort) = self.agent.reasoning_effort() {
            let _ = self
                .events
                .send(SessionTransportEvent::ReasoningEffortChanged { effort });
        }

        Ok(())
    }

    pub(super) async fn new_session(&mut self, delete_current: bool) -> Result<()> {
        let peer = self
            .peer
            .as_ref()
            .ok_or_else(|| anyhow!("cannot replace a session in a side conversation"))?;
        let delete_id = delete_current.then(|| self.lease.0.handle().id().to_owned());
        let prepared_new_route = if let Some(current_route) = self.agent.primary_route().cloned() {
            match self.agent.prepare_primary_route(current_route.clone()) {
                Ok(route) => Ok((current_route, route)),
                Err(current_error) => match self
                    .agent
                    .prepare_primary_route(self.config.new_session_default_route.clone())
                {
                    Ok(route) => Ok((self.config.new_session_default_route.clone(), route)),
                    Err(default_error) => Err(anyhow!(
                        "failed to prepare the current model ({current_error}); fallback default model also failed ({default_error})"
                    )),
                },
            }
        } else {
            self.agent
                .prepare_primary_route(self.config.new_session_default_route.clone())
                .map(|route| (self.config.new_session_default_route.clone(), route))
        };

        let (new_session_route, prepared_route) = prepared_new_route
            .map_err(|error| anyhow!("failed to prepare a model for a new session: {error}"))?;
        let (memory_snapshot, memory_errors) = self
            .agent
            .guidance()
            .map(|guidance| guidance.memory_snapshot())
            .unwrap_or_default();
        let new_session_fake_client = self.agent.fake_client();
        let inherited_reasoning_effort = prepared_route.reasoning_effort_for(&self.agent);
        let inherited_fast_mode = self
            .agent
            .fast_mode()
            .filter(|_| self.agent.primary_route() == Some(&new_session_route))
            .and_then(|mode| mode.tier_override());
        let prepared = crate::session::lifecycle::prepare_new_session_with_settings(
            &self.config.sessions_dir,
            new_session_route.display_name(),
            Some(self.workspace.root()),
            &self.config.new_session_subagents_policy,
            |recorder| {
                recorder.record_fake_client_changed(None, new_session_fake_client)?;
                if let Some(tier) = inherited_fast_mode {
                    recorder.record_fast_mode_changed(new_session_route.display_name(), tier)?;
                }
                if let Some(effort) = inherited_reasoning_effort.clone() {
                    recorder.record_reasoning_effort_changed(
                        new_session_route.display_name(),
                        effort,
                    )?;
                }
                Ok(())
            },
        )
        .map_err(|error| anyhow!("failed to create session transcript: {error}"))?;
        let prepared_install = crate::session::lifecycle::prepare_new_session_install_with_route(
            &self.agent,
            &self.transcript,
            prepared,
            Some(prepared_route),
            memory_snapshot,
        )
        .map_err(|error| anyhow!("failed to prepare new session: {error}"))?;
        let new_session_id = prepared_install.session().session_id.clone();
        let new_path = prepared_install.new_path().to_owned();
        let peer_session = match peer.prepare_session(new_session_id.clone(), None, false) {
            Ok(peer) => peer,
            Err(error) => {
                drop(prepared_install);
                let _ = remove_empty_session_file(&new_path);

                bail!("failed to prepare peer registration: {error}");
            }
        };
        let runtime_context = prepared_install.session().runtime_context.clone();
        let started_event = SessionTransportEvent::SessionStarted {
            session_id: new_session_id.clone(),
            records: prepared_install.session().snapshot.records.clone(),
            runtime_context: prepared_install.session().runtime_context.clone(),
            expert_models: self
                .config
                .expert_default_routes
                .iter()
                .map(|(name, route)| (name.clone(), route.display_name()))
                .collect(),
        };

        if let Err(error) = self.stop_tasks("starting new session").await {
            drop(prepared_install);
            let _ = remove_empty_session_file(&new_path);
            return Err(error);
        }
        let (next, ()) = match self.lease.replace(
            &self.transcript,
            || {
                peer_session.publish()?;
                prepared_install.commit(&mut self.agent, &self.transcript, delete_id.is_none());
                self.agent.set_fake_client(new_session_fake_client);
                if let Some(mode) = self.agent.fast_mode() {
                    mode.restore(inherited_fast_mode);
                }
                let mut view = SessionView::installed(
                    &self.agent,
                    new_session_id,
                    None,
                    runtime_context,
                    self.config.model_label(&self.agent),
                    active_route_has_api_key(
                        &self.agent,
                        &self
                            .route_keys
                            .lock()
                            .unwrap_or_else(|error| error.into_inner()),
                    ),
                );
                view.restore_history(
                    self.transcript
                        .lock()
                        .expect("transcript recorder poisoned")
                        .records(),
                );
                Ok((view, ()))
            },
            || self.commands.retire_session(),
        ) {
            Ok(next) => next,

            Err(error) => {
                let _ = remove_empty_session_file(&new_path);
                if error.is::<crate::session::handle::SessionClosed>() {
                    return Err(error);
                }
                bail!("failed to publish peer registration: {error}");
            }
        };
        self.bind_instance(next).await;
        let _ = self.events.send(SessionTransportEvent::FakeClientChanged {
            client: new_session_fake_client,
        });
        let new_session_model_id = self.agent.route_display_name();
        self.reviewer.clear_sticky();
        let _ = self.events.send(started_event);
        report_load_errors(&self.events, memory_errors);
        let _ = self.events.send(SessionTransportEvent::ModelChanged {
            fast_mode_tier: self.agent.fast_mode().and_then(|mode| mode.tier()),
            model_id: new_session_model_id,
            reasoning_effort: self.agent.reasoning_effort(),
        });
        if let Some(effort) = inherited_reasoning_effort {
            let _ = self
                .events
                .send(SessionTransportEvent::ReasoningEffortChanged { effort });
        }
        if let Some(session_id) = delete_id {
            let manager = self.lease.0.manager().clone();
            let old_id = session_id.clone();
            let result = tokio::task::spawn_blocking(move || manager.delete_history(&old_id))
                .await
                .map_err(anyhow::Error::from)
                .and_then(|result| result)
                .map(|_| ())
                .map_err(|error| format!("{error:#}"));
            let _ = self
                .events
                .send(SessionTransportEvent::SessionDeletionFinished { session_id, result });
        }

        Ok(())
    }
}
