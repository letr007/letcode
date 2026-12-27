mod driver;
mod projection;
mod session_state;
mod slash;

use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::schema::v1::{
    AgentCapabilities, CancelNotification, Implementation, InitializeRequest, InitializeResponse,
    ListSessionsRequest, LoadSessionRequest, NewSessionRequest, PromptCapabilities, PromptRequest,
    SessionCapabilities, SessionListCapabilities, SetSessionConfigOptionRequest,
    SetSessionModeRequest,
};
use agent_client_protocol::{Agent, ConnectTo, Stdio};
use anyhow::Result;
use tokio::sync::mpsc;

use crate::model::fake::FakeClient;
use crate::session::{SessionFactory, SessionManager};

use driver::{DriverRequest, SessionRequest};

pub(crate) async fn run(
    manager: SessionManager,
    factory: SessionFactory,
    fake_client: Option<FakeClient>,
) -> Result<()> {
    run_over(manager, factory, fake_client, Stdio::new()).await
}

async fn run_over<T: ConnectTo<Agent> + 'static>(
    manager: SessionManager,
    factory: SessionFactory,
    fake_client: Option<FakeClient>,
    transport: T,
) -> Result<()> {
    let (requests_tx, requests_rx) = mpsc::unbounded_channel();
    let builder = Agent
        .builder()
        .name("letcode")
        .on_receive_request(
            {
                let requests_tx = requests_tx.clone();
                async move |request: InitializeRequest, responder, _connection| {
                    let version = ProtocolVersion::V1;
                    if request.protocol_version != version {
                        tracing::debug!(
                            requested = ?request.protocol_version,
                            supported = ?version,
                            "client requested another ACP protocol version"
                        );
                    }
                    // What the client can answer is settled by its handshake,
                    // so the driver learns it before the client sends anything
                    // that would need it.
                    forward(
                        &requests_tx,
                        DriverRequest::Initialized {
                            capabilities: request.client_capabilities,
                        },
                    );
                    responder.respond(
                        InitializeResponse::new(version)
                            .agent_capabilities(
                                AgentCapabilities::new()
                                    .load_session(true)
                                    .prompt_capabilities(PromptCapabilities::new().image(true))
                                    .session_capabilities(
                                        SessionCapabilities::new()
                                            .list(SessionListCapabilities::new()),
                                    ),
                            )
                            .agent_info(Implementation::new("letcode", env!("CARGO_PKG_VERSION"))),
                    )
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            {
                let requests_tx = requests_tx.clone();
                async move |_request: NewSessionRequest, responder, _connection| {
                    forward(&requests_tx, DriverRequest::NewSession { responder });
                    Ok(())
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            {
                let requests_tx = requests_tx.clone();
                async move |request: LoadSessionRequest, responder, _connection| {
                    forward(
                        &requests_tx,
                        DriverRequest::Load {
                            session_id: request.session_id,
                            responder,
                        },
                    );
                    Ok(())
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            {
                let requests_tx = requests_tx.clone();
                async move |request: ListSessionsRequest, responder, _connection| {
                    forward(
                        &requests_tx,
                        DriverRequest::ListSessions {
                            cwd: request.cwd,
                            cursor: request.cursor,
                            responder,
                        },
                    );
                    Ok(())
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            {
                let requests_tx = requests_tx.clone();
                async move |request: PromptRequest, responder, _connection| {
                    forward(
                        &requests_tx,
                        DriverRequest::Session {
                            session_id: request.session_id,
                            request: SessionRequest::Prompt {
                                prompt: request.prompt,
                                responder,
                            },
                        },
                    );
                    Ok(())
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            {
                let requests_tx = requests_tx.clone();
                async move |request: SetSessionModeRequest, responder, _connection| {
                    forward(
                        &requests_tx,
                        DriverRequest::Session {
                            session_id: request.session_id,
                            request: SessionRequest::SetMode {
                                mode_id: request.mode_id,
                                responder,
                            },
                        },
                    );
                    Ok(())
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            {
                let requests_tx = requests_tx.clone();
                async move |request: SetSessionConfigOptionRequest, responder, _connection| {
                    forward(
                        &requests_tx,
                        DriverRequest::Session {
                            session_id: request.session_id,
                            request: SessionRequest::SetConfigOption {
                                config_id: request.config_id,
                                value: request.value,
                                responder,
                            },
                        },
                    );
                    Ok(())
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_notification(
            {
                let requests_tx = requests_tx.clone();
                async move |notification: CancelNotification, _connection| {
                    forward(
                        &requests_tx,
                        DriverRequest::Session {
                            session_id: notification.session_id,
                            request: SessionRequest::Cancel,
                        },
                    );
                    Ok(())
                }
            },
            agent_client_protocol::on_receive_notification!(),
        );

    builder
        .connect_with(transport, async move |connection| {
            driver::run(manager, factory, fake_client, connection, requests_rx).await
        })
        .await
        .map_err(|error| anyhow::anyhow!(error).context("ACP connection terminated with an error"))
}

/// Hands a request to the driver, or fails it when the driver is gone.
///
/// A request that never reaches the driver is answered instead of hanging.
fn forward(requests_tx: &mpsc::UnboundedSender<DriverRequest>, request: DriverRequest) {
    if let Err(error) = requests_tx.send(request) {
        error.0.fail("letcode session driver is not running");
    }
}

#[cfg(test)]
#[path = "../../tests/internal/server/acp/acp_integration_tests.rs"]
mod integration_tests;
