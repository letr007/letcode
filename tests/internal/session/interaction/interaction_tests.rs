use super::*;
use crate::tool::QuestionSpec;
use tokio::sync::mpsc;

impl SessionManager {
    pub(crate) fn test_permission(
        &self,
        sender: oneshot::Sender<PermissionResponse>,
        can_allow_always: bool,
    ) -> InteractionId {
        let id = InteractionId::next();
        let mut event = PermissionRequestEvent::new("", "", "");
        event.can_allow_always = can_allow_always;
        self.interactions.lock().unwrap().insert(
            id,
            Pending {
                owner: Arc::default(),
                event: SessionTransportEvent::PermissionRequested { id, event },
                events: None,
                deliver: Box::new(move |reply| match reply {
                    Reply::Permission(decision) => sender.send(decision).is_ok(),
                    _ => true,
                }),
            },
        );
        id
    }

    pub(crate) fn test_question(
        &self,
        sender: oneshot::Sender<Result<QuestionResponse, String>>,
        request: &QuestionRequest,
    ) -> InteractionId {
        let id = InteractionId::next();
        self.interactions.lock().unwrap().insert(
            id,
            Pending {
                owner: Arc::default(),
                event: SessionTransportEvent::QuestionRequested {
                    id,
                    request: request.clone(),
                },
                events: None,
                deliver: Box::new(move |reply| {
                    sender
                        .send(match reply {
                            Reply::Answer(answer) => Ok(answer),
                            Reply::CancelQuestion(reason) | Reply::Cancel(reason) => Err(reason),
                            Reply::Permission(_) => unreachable!(),
                        })
                        .is_ok()
                }),
            },
        );
        id
    }
}

#[tokio::test]
async fn cancelling_a_wait_or_closing_its_instance_expires_only_its_requests() {
    let manager = SessionManager::default();
    let (tx, mut events) = mpsc::unbounded_channel();
    let first = Interactions::new(manager.clone(), tx.clone());
    let second = Interactions::new(manager.clone(), tx.clone());
    let ask = |scope: &Interactions| {
        let scope = scope.clone();
        tokio::spawn(async move {
            scope
                .permission(
                    None,
                    PermissionRequestEvent::new("call-1", "write", "edit"),
                    Some("child".into()),
                    None,
                    None,
                )
                .await
        })
    };
    let waiting = ask(&first);
    let Some(SessionTransportEvent::ChildPermissionRequested { id: cancelled, .. }) =
        events.recv().await
    else {
        panic!()
    };
    let closing = ask(&first);
    let Some(SessionTransportEvent::ChildPermissionRequested { id: closed, .. }) =
        events.recv().await
    else {
        panic!()
    };
    let remaining = ask(&second);
    let Some(SessionTransportEvent::ChildPermissionRequested { id: live, .. }) =
        events.recv().await
    else {
        panic!()
    };
    waiting.abort();
    assert!(waiting.await.unwrap_err().is_cancelled());
    assert!(
        matches!(events.recv().await, Some(SessionTransportEvent::InteractionEnded {id,outcome:InteractionOutcome::Cancelled}) if id==cancelled)
    );
    first.close();
    assert!(closing.await.unwrap().is_err());
    assert!(
        matches!(events.recv().await, Some(SessionTransportEvent::InteractionEnded {id,outcome:InteractionOutcome::Cancelled}) if id==closed)
    );
    for id in [cancelled, closed] {
        assert_eq!(
            manager.respond_permission(id, PermissionResponse::AllowOnce),
            Err(InteractionError::Closed)
        );
    }
    manager
        .respond_permission(live, PermissionResponse::AllowOnce)
        .unwrap();
    assert_eq!(
        remaining.await.unwrap().unwrap(),
        PermissionResponse::AllowOnce
    );
    assert_eq!(
        manager.respond_permission(live, PermissionResponse::Deny),
        Err(InteractionError::Closed)
    );
}

#[tokio::test]
async fn invalid_answers_leave_the_original_question_open() {
    let (tx, mut events) = mpsc::unbounded_channel();
    let manager = SessionManager::default();
    let scope = Interactions::new(manager.clone(), tx.clone());
    let request = QuestionRequest {
        questions: vec![QuestionSpec {
            question: "Which directory?".into(),
            header: "Directory".into(),
            multiple: false,
            options: Vec::new(),
        }],
    };
    let answer = tokio::spawn(async move { scope.question(None, request, None).await });
    let Some(SessionTransportEvent::QuestionRequested { id, .. }) = events.recv().await else {
        panic!()
    };
    for answers in [
        vec![],
        vec![vec![]],
        vec![vec!["  ".into()]],
        vec![vec!["src".into(), "tests".into()]],
    ] {
        assert!(matches!(
            manager.answer_question(id, QuestionResponse { answers }),
            Err(InteractionError::Invalid(_))
        ));
    }
    let selected = QuestionResponse {
        answers: vec![vec!["src".into()]],
    };
    manager.answer_question(id, selected.clone()).unwrap();
    assert_eq!(answer.await.unwrap().unwrap(), selected);
    assert!(
        matches!(events.recv().await,Some(SessionTransportEvent::InteractionEnded{id:reported,outcome:InteractionOutcome::Answered}) if id==reported)
    );
}
