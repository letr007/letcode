use super::*;
use crate::session::{
    SessionEngine, SessionEngineProjection, SessionResumeSource, TranscriptRecorder,
};
use std::sync::Arc;

#[tokio::test]
async fn a_running_shell_remains_visible_through_completion_after_navigation() -> anyhow::Result<()>
{
    let dir = tempfile::tempdir()?;
    let manager = SessionManager::new(
        Arc::new(crate::workspace::Workspace::open(dir.path())?),
        dir.path().to_owned(),
    );
    let mut journal = TranscriptRecorder::create(dir.path())?;
    journal.record_session_started("test/model")?;
    let session_id = journal.session_id().to_owned();
    let (_engine, _ingress, events) = SessionEngine::new_published_in(
        manager.clone(),
        SessionEngineProjection {
            session_id: session_id.clone(),
            ..Default::default()
        },
    );
    let sequence = journal
        .record_user_shell_started("task".into(), "demo".into(), None)?
        .sequence;
    events.send(SessionTransportEvent::UserShellStarted {
        session_id: session_id.clone(),
        id: "task".into(),
        command: "demo".into(),
        sequence,
    })?;
    journal.record_context_branch_created("other", "main", 1, None)?;
    journal.record_context_checkout("other", 1)?;
    let snapshot = crate::projection::project_runtime_restore_snapshot(
        session_id.clone(),
        journal.records().to_vec(),
        crate::session::restore::default_resume_cursor(),
        &[],
    )?;
    let navigate = SessionTransportEvent::SessionResumed {
        session_id: session_id.clone(),
        source: SessionResumeSource::Current { draft: None },
        branch_id: snapshot.branch_id,
        records: snapshot.records,
        model_id: None,
        token_usage: None,
        runtime_context: crate::projection::runtime_context::RuntimeActiveContext::try_from(
            &snapshot.snapshot,
        )?,
        messages: Vec::new(),
        expert_models: IndexMap::new(),
    };
    events.send(navigate.clone())?;
    let (_, running) = manager.shells(&session_id)?;
    assert!(matches!(
        running["task"].state,
        SessionUserShellState::Running(_)
    ));

    let result = Err("command unavailable".to_owned());
    journal.record_user_shell_finished("task".into(), "demo".into(), result.clone(), None)?;
    events.send(SessionTransportEvent::UserShellFinished {
        session_id: session_id.clone(),
        id: "task".into(),
        result,
    })?;
    let (_, finished) = manager.shells(&session_id)?;
    assert_eq!(finished["task"].sequence, sequence);
    assert!(
        matches!(&finished["task"].state, SessionUserShellState::Finished(Err(error)) if error == "command unavailable")
    );

    events.send(navigate)?;
    assert!(manager.shells(&session_id)?.1.is_empty());
    Ok(())
}
