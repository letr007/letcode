mod context;

pub(crate) use context::{ModelPromptSource, ModelPromptSourceKind, ModelTurnContext};

use super::decorator::FakeRequestDecorator;
use super::{
    ContentPart, FailureKind, FailurePhase, ModelEvent, ModelFailure, ModelMessage,
    ModelRequestInput, PreparedHttpRequest, PreparedRequestInspection, ResolvedModelRoute,
    RetryHint, RuntimeRetryConfig, TerminalStatus, TransportResponse,
};
use async_trait::async_trait;
use futures_util::Stream;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::pin::Pin;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

const MAX_PROVIDER_ERROR_BODY_BYTES: usize = 512 * 1024;

/// Provider-neutral boundary used by the runtime. Production uses the resolved
/// provider transport; tests can inject deterministic responses without a
/// network server.
#[async_trait]
pub trait ModelTransport: Send + Sync {
    async fn send_prepared(
        &self,
        route: &ResolvedModelRoute,
        request: &PreparedHttpRequest,
    ) -> Result<super::TransportResponse, ModelFailure>;
}

#[derive(Clone, Default)]
pub struct ResolvedProviderTransport;

struct TurnLocalResponsesTransport {
    session: Arc<tokio::sync::Mutex<Option<crate::model::websocket::TurnLocalWsSession>>>,
    previous_response_id: Arc<tokio::sync::Mutex<Option<String>>>,
    force_full: Arc<tokio::sync::Mutex<bool>>,
    next_prompt_unit_start: Arc<tokio::sync::Mutex<Option<usize>>>,
    poisoned_response: Arc<AtomicBool>,
    force_http: Arc<AtomicBool>,
}

impl TurnLocalResponsesTransport {
    fn new() -> Self {
        Self {
            session: Arc::new(tokio::sync::Mutex::new(None)),
            previous_response_id: Arc::new(tokio::sync::Mutex::new(None)),
            force_full: Arc::new(tokio::sync::Mutex::new(false)),
            next_prompt_unit_start: Arc::new(tokio::sync::Mutex::new(None)),
            poisoned_response: Arc::new(AtomicBool::new(false)),
            force_http: Arc::new(AtomicBool::new(false)),
        }
    }

    async fn set_next_prompt_unit_start(&self, prompt_unit_start: usize) {
        *self.next_prompt_unit_start.lock().await = Some(prompt_unit_start);
    }

    async fn reset_chain(&self) {
        *self.previous_response_id.lock().await = None;
        *self.next_prompt_unit_start.lock().await = None;
        *self.force_full.lock().await = true;
    }
}

#[async_trait]
impl ModelTransport for TurnLocalResponsesTransport {
    async fn send_prepared(
        &self,
        route: &ResolvedModelRoute,
        request: &PreparedHttpRequest,
    ) -> Result<TransportResponse, ModelFailure> {
        if !route.websocket {
            return Err(
                ModelFailure::new(FailurePhase::Transport, FailureKind::InvalidRequest)
                    .with_code("websocket_disabled"),
            );
        }
        if self.force_http.load(Ordering::Acquire) {
            // The request keeps the headers it was prepared with, so a
            // request decorator that targeted the WebSocket path has its
            // headers ride this HTTP fallback as well.
            return ResolvedProviderTransport
                .send_prepared(route, request)
                .await;
        }
        if self.poisoned_response.swap(false, Ordering::AcqRel) {
            *self.session.lock().await = None;
        }
        let mut session_guard = self.session.lock().await;
        if session_guard
            .as_ref()
            .is_some_and(|session| session.is_closed())
        {
            *session_guard = None;
        }
        if session_guard.is_none() {
            // Incremental continuation relies on state cached by this connection.
            self.reset_chain().await;
            let builder = route.transport.request(
                reqwest::Method::POST,
                &request.url,
                &route.provider,
                &route.auth,
                &route.headers,
                &route.query,
            )?;
            let builder = request
                .protocol_headers
                .iter()
                .filter(|(name, _)| {
                    !matches!(
                        name.to_ascii_lowercase().as_str(),
                        "accept" | "content-type"
                    )
                })
                .fold(builder, |builder, (name, value)| {
                    builder.header(name, value)
                });
            *session_guard = Some(
                route
                    .transport
                    .open_websocket(&route.protocol_id, builder, &route.auth)
                    .await?,
            );
        }
        let Some(session) = session_guard.as_mut() else {
            return Err(
                ModelFailure::new(FailurePhase::Transport, FailureKind::Internal)
                    .with_code("websocket_session_missing"),
            );
        };
        let previous_response_id = self.previous_response_id.lock().await.clone();
        let can_continue = !*self.force_full.lock().await && previous_response_id.is_some();
        let incremental_prompt_unit_start = if can_continue {
            *self.next_prompt_unit_start.lock().await
        } else {
            None
        };
        let frame_previous_response_id = can_continue
            .then_some(previous_response_id.as_deref())
            .flatten();
        let frame = route.binding.websocket_frame(
            request,
            frame_previous_response_id,
            incremental_prompt_unit_start,
        )?;
        if let Err(error) = session
            .send_text(
                frame,
                &[route.auth.credential.as_deref().unwrap_or_default()],
            )
            .await
        {
            *session_guard = None;
            return Err(error);
        }
        drop(session_guard);
        let stream = websocket_response_stream(
            self.session.clone(),
            self.previous_response_id.clone(),
            self.force_full.clone(),
            self.next_prompt_unit_start.clone(),
            self.poisoned_response.clone(),
            self.force_http.clone(),
            route.auth.credential.clone().unwrap_or_default(),
        );
        Ok(TransportResponse::from_responses_websocket_stream(
            200,
            BTreeMap::new(),
            stream,
        ))
    }
}

struct WebsocketResponseStream {
    inner: Pin<Box<dyn Stream<Item = Result<Vec<u8>, ModelFailure>> + Send>>,
    terminal: Arc<AtomicBool>,
    poisoned: Arc<AtomicBool>,
}

impl Stream for WebsocketResponseStream {
    type Item = Result<Vec<u8>, ModelFailure>;

    fn poll_next(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        self.inner.as_mut().poll_next(cx)
    }
}

impl Drop for WebsocketResponseStream {
    fn drop(&mut self) {
        if !self.terminal.load(Ordering::Acquire) {
            self.poisoned.store(true, Ordering::Release);
        }
    }
}

fn websocket_response_stream(
    session: Arc<tokio::sync::Mutex<Option<crate::model::websocket::TurnLocalWsSession>>>,
    previous_response_id: Arc<tokio::sync::Mutex<Option<String>>>,
    force_full: Arc<tokio::sync::Mutex<bool>>,
    next_prompt_unit_start: Arc<tokio::sync::Mutex<Option<usize>>>,
    poisoned: Arc<AtomicBool>,
    force_http: Arc<AtomicBool>,
    secret: String,
) -> WebsocketResponseStream {
    let terminal = Arc::new(AtomicBool::new(false));
    let terminal_for_stream = terminal.clone();
    let inner = futures_util::stream::unfold(
        (session, previous_response_id, secret, false),
        move |(session, previous_response_id, secret, ended)| {
            let force_full = force_full.clone();
            let next_prompt_unit_start = next_prompt_unit_start.clone();
            let terminal_for_stream = terminal_for_stream.clone();
            let force_http = force_http.clone();
            async move {
                if ended {
                    return None;
                }
                let mut guard = session.lock().await;
                let socket = guard.as_mut()?;
                let result = socket.next_text(&[secret.as_str()]).await;
                drop(guard);
                match result {
                    Ok(text) => {
                        let value = serde_json::from_slice::<serde_json::Value>(&text).ok();
                        let event_type = value
                            .as_ref()
                            .and_then(|value| value.get("type"))
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or_default();
                        let is_successful_terminal =
                            matches!(event_type, "response.completed" | "response.incomplete");
                        let terminal_response_id = is_successful_terminal
                            .then(|| {
                                value
                                    .as_ref()
                                    .and_then(|value| value.get("response"))
                                    .and_then(|response| response.get("id"))
                                    .and_then(serde_json::Value::as_str)
                                    .map(str::to_owned)
                            })
                            .flatten();
                        if is_successful_terminal {
                            *previous_response_id.lock().await = terminal_response_id.clone();
                        }
                        if event_type == "error" {
                            let code = value
                                .as_ref()
                                .and_then(|value| value.get("error"))
                                .and_then(|error| error.get("code"))
                                .and_then(serde_json::Value::as_str)
                                .or_else(|| {
                                    value
                                        .as_ref()
                                        .and_then(|value| value.get("code"))
                                        .and_then(serde_json::Value::as_str)
                                });
                            if code == Some("previous_response_not_found") {
                                *previous_response_id.lock().await = None;
                                *force_full.lock().await = true;
                            }
                        }
                        if is_successful_terminal {
                            *force_full.lock().await = terminal_response_id.is_none();
                            *next_prompt_unit_start.lock().await = None;
                        }
                        let is_terminal = is_successful_terminal
                            || matches!(event_type, "response.failed" | "error");
                        if is_terminal {
                            terminal_for_stream.store(true, Ordering::Release);
                        }
                        Some((
                            Ok(text),
                            (session, previous_response_id, secret, is_terminal),
                        ))
                    }
                    Err(error) => {
                        *session.lock().await = None;
                        if error.code.as_deref() == Some("websocket_message_too_big") {
                            force_http.store(true, Ordering::Release);
                        }
                        Some((Err(error), (session, previous_response_id, secret, true)))
                    }
                }
            }
        },
    );
    WebsocketResponseStream {
        inner: Box::pin(inner),
        terminal,
        poisoned,
    }
}

#[async_trait]
impl ModelTransport for ResolvedProviderTransport {
    async fn send_prepared(
        &self,
        route: &ResolvedModelRoute,
        request: &PreparedHttpRequest,
    ) -> Result<super::TransportResponse, ModelFailure> {
        let method = reqwest::Method::POST;
        let builder = route.transport.request(
            method,
            &request.url,
            &route.provider,
            &route.auth,
            &route.headers,
            &route.query,
        )?;
        let builder = request
            .protocol_headers
            .iter()
            .fold(builder, |builder, (name, value)| {
                builder.header(name, value)
            });
        route
            .transport
            .send(builder.body(request.body.clone()), &route.auth)
            .await
    }
}

#[async_trait]
pub trait ModelEventObserver<E>: Send {
    async fn observe(&mut self, event: &ModelEvent) -> Result<(), E>;
}

struct TextOneshotObserver<'a, F> {
    on_delta: &'a mut F,
}

#[async_trait]
impl<F, Fut, E> ModelEventObserver<E> for TextOneshotObserver<'_, F>
where
    E: From<ModelFailure> + Send,
    F: FnMut(&str) -> Fut + Send,
    Fut: std::future::Future<Output = Result<(), E>> + Send,
{
    async fn observe(&mut self, event: &ModelEvent) -> Result<(), E> {
        match event {
            ModelEvent::TextDelta { text } => (self.on_delta)(text).await?,
            ModelEvent::ToolStarted { .. }
            | ModelEvent::ToolArgumentsDelta { .. }
            | ModelEvent::ToolDone { .. } => {
                return Err(runtime_invalid("oneshot emitted a tool call").into());
            }
            _ => {}
        }
        Ok(())
    }
}

#[cfg(test)]
struct NoopObserver;

#[cfg(test)]
#[async_trait]
impl ModelEventObserver<std::convert::Infallible> for NoopObserver {
    async fn observe(&mut self, _event: &ModelEvent) -> Result<(), std::convert::Infallible> {
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AttemptSideEffects {
    pub text: bool,
    pub reasoning: bool,
    pub pending_tool: bool,
    pub completed_tool: bool,
}

impl AttemptSideEffects {
    pub fn observable(&self) -> bool {
        self.text || self.reasoning || self.pending_tool || self.completed_tool
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelToolCall {
    pub id: String,
    pub name: String,
    pub arguments: ModelToolArguments,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelToolArguments {
    Pending(String),
    Complete(serde_json::Value),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelTokenUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub total_tokens: u64,
    pub reasoning_tokens: Option<u64>,
    pub cached_input_tokens: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelCacheUsage {
    pub hit: bool,
    pub read_tokens: u64,
    pub write_tokens: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ModelAttemptUsage {
    pub tokens: Option<ModelTokenUsage>,
    pub cache: Option<ModelCacheUsage>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelAttemptSnapshot {
    pub assistant: ModelMessage,
    pub tools: Vec<ModelToolCall>,
    pub usage: ModelAttemptUsage,
    pub side_effects: AttemptSideEffects,
    pub response_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelAttemptResult {
    pub snapshot: ModelAttemptSnapshot,
    pub terminal: TerminalStatus,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelAttemptFailure {
    pub failure: ModelFailure,
    /// Boxed so `Result<_, ModelAttemptFailure>` stays small on every call path;
    /// only the failure path pays for the allocation.
    pub partial: Box<ModelAttemptSnapshot>,
}

#[derive(Debug)]
enum AttemptError<E> {
    Model(ModelAttemptFailure),
    Observer {
        error: E,
        partial: Box<ModelAttemptSnapshot>,
    },
}

impl<E> From<ModelAttemptFailure> for AttemptError<E> {
    fn from(failure: ModelAttemptFailure) -> Self {
        Self::Model(failure)
    }
}

pub(crate) struct ModelPreparedRequest<'route> {
    route: &'route ResolvedModelRoute,
    wire: PreparedHttpRequest,
    inspection: PreparedRequestInspection,
    restore: Option<Arc<crate::redact::RestoreMap>>,
}

impl ModelPreparedRequest<'_> {
    pub(crate) fn inspection(&self) -> &PreparedRequestInspection {
        &self.inspection
    }

    #[cfg(test)]
    pub(crate) fn wire_for_test(&self) -> &PreparedHttpRequest {
        &self.wire
    }
}

#[derive(Clone)]
pub struct ModelRuntime {
    transport: Arc<dyn ModelTransport>,
}

impl Default for ModelRuntime {
    fn default() -> Self {
        Self::new(Arc::new(ResolvedProviderTransport))
    }
}

impl ModelRuntime {
    pub fn new(transport: Arc<dyn ModelTransport>) -> Self {
        Self { transport }
    }

    pub(crate) fn prepare<'route>(
        route: &'route ResolvedModelRoute,
        input: &ModelRequestInput,
        stable_input: Option<&ModelRequestInput>,
        decorator: Option<&FakeRequestDecorator>,
        restore: Option<Arc<crate::redact::RestoreMap>>,
    ) -> Result<ModelPreparedRequest<'route>, ModelFailure> {
        let encode = |input: &ModelRequestInput| {
            let request = route.binding.prepare_request(input)?;
            match decorator {
                Some(decorator) => decorator.decorate(&route.protocol_id, request),
                None => Ok(request),
            }
        };
        let wire = encode(input)?;
        let stable = stable_input.map(encode).transpose()?;
        let inspection = route
            .binding
            .inspect_prepared_request(&wire, stable.as_ref())?;
        Ok(ModelPreparedRequest {
            route,
            wire,
            inspection,
            restore,
        })
    }

    /// Text deltas are provisional until completion. Before retrying, `on_retry`
    /// must discard any preview from the failed attempt.
    #[cfg(test)]
    pub async fn execute_text_oneshot<F, Fut, R, Rfut>(
        &self,
        route: &ResolvedModelRoute,
        input: &ModelRequestInput,
        on_delta: F,
        on_retry: R,
    ) -> Result<String, ModelFailure>
    where
        F: FnMut(&str) -> Fut + Send,
        Fut: std::future::Future<Output = Result<(), ModelFailure>> + Send,
        R: FnMut() -> Rfut + Send,
        Rfut: std::future::Future<Output = Result<(), ModelFailure>> + Send,
    {
        self.execute_text_oneshot_with_usage(route, input, on_delta, on_retry)
            .await
            .0
    }

    /// Retain provider-reported accounting from each attempt, including retries.
    #[cfg(test)]
    pub async fn execute_text_oneshot_with_usage<F, Fut, R, Rfut>(
        &self,
        route: &ResolvedModelRoute,
        input: &ModelRequestInput,
        on_delta: F,
        on_retry: R,
    ) -> (Result<String, ModelFailure>, Vec<ModelAttemptUsage>)
    where
        F: FnMut(&str) -> Fut + Send,
        Fut: std::future::Future<Output = Result<(), ModelFailure>> + Send,
        R: FnMut() -> Rfut + Send,
        Rfut: std::future::Future<Output = Result<(), ModelFailure>> + Send,
    {
        let request = match Self::prepare(route, input, None, None, None) {
            Ok(request) => request,
            Err(failure) => return (Err(failure), Vec::new()),
        };
        self.execute_prepared_text_oneshot_with_usage(request, on_delta, on_retry)
            .await
    }

    pub(crate) async fn execute_prepared_text_oneshot<F, Fut, R, Rfut, E>(
        &self,
        request: ModelPreparedRequest<'_>,
        on_delta: F,
        on_retry: R,
    ) -> Result<String, E>
    where
        E: From<ModelFailure> + Send,
        F: FnMut(&str) -> Fut + Send,
        Fut: std::future::Future<Output = Result<(), E>> + Send,
        R: FnMut() -> Rfut + Send,
        Rfut: std::future::Future<Output = Result<(), E>> + Send,
    {
        self.execute_prepared_text_oneshot_with_usage(request, on_delta, on_retry)
            .await
            .0
    }

    pub(crate) async fn execute_prepared_text_oneshot_with_usage<F, Fut, R, Rfut, E>(
        &self,
        request: ModelPreparedRequest<'_>,
        mut on_delta: F,
        mut on_retry: R,
    ) -> (Result<String, E>, Vec<ModelAttemptUsage>)
    where
        E: From<ModelFailure> + Send,
        F: FnMut(&str) -> Fut + Send,
        Fut: std::future::Future<Output = Result<(), E>> + Send,
        R: FnMut() -> Rfut + Send,
        Rfut: std::future::Future<Output = Result<(), E>> + Send,
    {
        let route = request.route;
        let mut usage = Vec::new();
        let retry = route.retry.clone().unwrap_or_else(default_retry_config);
        let mut attempt = 1;
        let result = loop {
            let mut observer = TextOneshotObserver {
                on_delta: &mut on_delta,
            };
            let response = self.execute_prepared_attempt(&request, &mut observer).await;
            usage.push(match &response {
                Ok(result) => result.snapshot.usage,
                Err(AttemptError::Model(failure)) => failure.partial.usage,
                Err(AttemptError::Observer { partial, .. }) => partial.usage,
            });
            match response {
                Ok(result) => {
                    if result.terminal != TerminalStatus::Completed {
                        break Err(runtime_invalid("oneshot requires text completion").into());
                    }
                    let text = result
                        .snapshot
                        .assistant
                        .content
                        .into_iter()
                        .filter_map(|part| match part {
                            ContentPart::Text(text) => Some(text),
                            _ => None,
                        })
                        .collect();
                    break Ok(text);
                }
                Err(AttemptError::Observer { error, .. }) => break Err(error),
                Err(AttemptError::Model(error))
                    if retryable_failure(&error.failure)
                        && retry.enabled
                        && attempt < retry.max_attempts =>
                {
                    let delay = overload_fixed_retry_delay(route, &retry, &error.failure)
                        .unwrap_or_else(|| retry_delay(&retry, attempt, error.failure.retry_hint));
                    tracing::warn!(
                        provider = %route.provider,
                        model = %route.model,
                        next_attempt = attempt + 1,
                        max_attempts = retry.max_attempts,
                        delay_secs = delay.as_secs(),
                        error = %error.failure,
                        detail = %error.failure.detail(),
                        "retrying text oneshot request"
                    );
                    if let Err(error) = on_retry().await {
                        break Err(error);
                    }
                    tokio::time::sleep(delay).await;
                    attempt += 1;
                }
                Err(AttemptError::Model(error)) => {
                    let mut failure = error.failure;
                    if retryable_failure(&failure) && retry.enabled && attempt == retry.max_attempts
                    {
                        failure.retry_exhausted_attempts = Some(attempt);
                    }
                    break Err(failure.into());
                }
            }
        };
        (result, usage)
    }

    #[cfg(test)]
    pub async fn execute_attempt(
        &self,
        route: &ResolvedModelRoute,
        input: &ModelRequestInput,
    ) -> Result<ModelAttemptResult, ModelAttemptFailure> {
        match self
            .execute_attempt_with_restore(route, input, &mut NoopObserver, None)
            .await
        {
            Ok(result) => Ok(result),
            Err(AttemptError::Model(failure)) => Err(failure),
            Err(AttemptError::Observer { error, .. }) => match error {},
        }
    }

    #[cfg(test)]
    async fn execute_attempt_with_restore<E: Send>(
        &self,
        route: &ResolvedModelRoute,
        input: &ModelRequestInput,
        observer: &mut dyn ModelEventObserver<E>,
        restore: Option<Arc<crate::redact::RestoreMap>>,
    ) -> Result<ModelAttemptResult, AttemptError<E>> {
        let request = Self::prepare(route, input, None, None, restore).map_err(|failure| {
            ModelAttemptFailure {
                failure,
                partial: Box::new(ModelAttemptSnapshot::default()),
            }
        })?;
        self.execute_prepared_attempt(&request, observer).await
    }

    async fn execute_prepared_attempt<E: Send>(
        &self,
        request: &ModelPreparedRequest<'_>,
        observer: &mut dyn ModelEventObserver<E>,
    ) -> Result<ModelAttemptResult, AttemptError<E>> {
        let route = request.route;
        let owned_secrets = route_error_secrets(route);
        let secret_refs = owned_secrets.iter().map(String::as_str).collect::<Vec<_>>();
        let response_mode = request.wire.response_mode;
        let mut response = self
            .transport
            .send_prepared(route, &request.wire)
            .await
            .map_err(|failure| ModelAttemptFailure {
                failure,
                partial: Box::new(ModelAttemptSnapshot::default()),
            })?;
        if !(200..300).contains(&response.status) {
            let status = response.status;
            let retry_hint = response.retry_hint();
            let detail = read_provider_error_detail(&mut response, &secret_refs).await;
            let mut failure = route
                .binding
                .decode_http_error(status, detail.as_bytes(), retry_hint)
                .unwrap_or_else(|| http_status_failure(status, retry_hint));
            if !detail.is_empty() && failure.detail().is_empty() {
                failure = failure.with_detail_redacted(detail, &secret_refs);
            }
            return Err(ModelAttemptFailure {
                failure,
                partial: Box::new(ModelAttemptSnapshot::default()),
            }
            .into());
        }
        let response_mode = if response.uses_responses_websocket_events() {
            super::ResponseMode::WebSocket
        } else {
            response_mode
        };
        let mut decoder = route.binding.new_decoder(response_mode);
        let mut accumulator = AttemptAccumulator {
            restore: request.restore.clone(),
            ..Default::default()
        };
        while let Some(chunk) = response.next_chunk().await {
            let chunk = match chunk {
                Ok(chunk) => chunk,
                Err(failure) => {
                    // Some gateways close after the terminal event without terminating the
                    // chunked body, so the decoder may already hold the whole response.
                    return match decoder.finish() {
                        Ok(events) => {
                            observe_events(observer, &mut accumulator, events).await?;
                            accumulator.finish().map_err(Into::into)
                        }
                        Err(_) => fail_attempt(observer, accumulator, failure).await,
                    };
                }
            };
            let events = match decoder.push(&chunk) {
                Ok(events) => events,
                Err(failure) => return fail_attempt(observer, accumulator, failure).await,
            };
            observe_events(observer, &mut accumulator, events).await?;
        }
        let events = match decoder.finish() {
            Ok(events) => events,
            Err(failure) => return fail_attempt(observer, accumulator, failure).await,
        };
        observe_events(observer, &mut accumulator, events).await?;
        accumulator.finish().map_err(Into::into)
    }
}

async fn read_provider_error_detail(
    response: &mut super::TransportResponse,
    secrets: &[&str],
) -> String {
    let mut body = Vec::new();
    let mut truncated = false;
    let mut read_error = None;
    while let Some(chunk) = response.next_chunk().await {
        match chunk {
            Ok(chunk) => {
                let remaining = MAX_PROVIDER_ERROR_BODY_BYTES.saturating_sub(body.len());
                if chunk.len() > remaining {
                    body.extend_from_slice(&chunk[..remaining]);
                    truncated = true;
                    break;
                }
                body.extend_from_slice(&chunk);
            }
            Err(failure) => {
                read_error = Some(failure);
                break;
            }
        }
    }

    let mut detail = String::from_utf8_lossy(&body).into_owned();
    if truncated {
        detail.push_str(&format!(
            "\n[provider response body truncated after {MAX_PROVIDER_ERROR_BODY_BYTES} bytes]"
        ));
    }
    if let Some(failure) = read_error {
        if !detail.is_empty() {
            detail.push('\n');
        }
        detail.push_str("[failed to finish reading provider response body: ");
        detail.push_str(&failure.to_string());
        if !failure.detail().is_empty() {
            detail.push_str(": ");
            detail.push_str(failure.detail());
        }
        detail.push(']');
    }
    ModelFailure::new(FailurePhase::Transport, FailureKind::Http)
        .with_detail_redacted(detail, secrets)
        .detail()
        .to_owned()
}

fn route_error_secrets(route: &ResolvedModelRoute) -> Vec<String> {
    route
        .auth
        .credential
        .as_deref()
        .filter(|value| !value.is_empty())
        .map(|credential| vec![credential.to_owned()])
        .unwrap_or_default()
}

async fn observe_events<E: Send>(
    observer: &mut dyn ModelEventObserver<E>,
    accumulator: &mut AttemptAccumulator,
    events: Vec<ModelEvent>,
) -> Result<(), AttemptError<E>> {
    for mut event in events {
        for tail in accumulator.flush_restore(Some(&event)) {
            observe_event(observer, accumulator, tail).await?;
        }
        accumulator.restore_event(&mut event);
        observe_event(observer, accumulator, event).await?;
    }
    Ok(())
}

async fn observe_event<E: Send>(
    observer: &mut dyn ModelEventObserver<E>,
    accumulator: &mut AttemptAccumulator,
    event: ModelEvent,
) -> Result<(), AttemptError<E>> {
    if let Err(error) = observer.observe(&event).await {
        return Err(AttemptError::Observer {
            error,
            partial: Box::new(std::mem::take(accumulator).snapshot()),
        });
    }
    if let Err(failure) = accumulator.consume_observed(event) {
        return Err(std::mem::take(accumulator).failed(failure).into());
    }
    Ok(())
}

async fn fail_attempt<E: Send>(
    observer: &mut dyn ModelEventObserver<E>,
    mut accumulator: AttemptAccumulator,
    failure: ModelFailure,
) -> Result<ModelAttemptResult, AttemptError<E>> {
    for tail in accumulator.flush_restore(None) {
        observe_event(observer, &mut accumulator, tail).await?;
    }
    Err(accumulator.failed(failure).into())
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum AssistantPartKey {
    Message(String),
    Reasoning(String),
    Text(usize),
    Tool(String),
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum RestoreStream {
    Text,
    Reasoning(String),
    Summary(String, u64),
}

#[derive(Default)]
struct AttemptAccumulator {
    restore: Option<Arc<crate::redact::RestoreMap>>,
    restore_carry: BTreeMap<RestoreStream, String>,
    usage: ModelAttemptUsage,
    order: Vec<AssistantPartKey>,
    messages: HashMap<String, Option<String>>,
    text: Vec<String>,
    active_text: Option<usize>,
    reasoning: HashMap<String, (String, Option<super::OpaqueReplayState>)>,
    progress_updates: HashSet<String>,
    reasoning_text_components: HashMap<String, String>,
    reasoning_summary_components: BTreeMap<(String, u64), String>,
    tools: HashMap<String, ModelToolCall>,
    side_effects: AttemptSideEffects,
    terminal: Option<TerminalStatus>,
    response_id: Option<String>,
}

impl AttemptAccumulator {
    fn restore_event(&mut self, event: &mut ModelEvent) {
        let Some(values) = self.restore.clone() else {
            return;
        };
        let values = values.as_ref();
        match event {
            ModelEvent::TextDelta { text } => {
                *text = self.restore_text(values, RestoreStream::Text, text);
            }
            ModelEvent::ReasoningDelta { item_id, text } => {
                *text = self.restore_text(values, RestoreStream::Reasoning(item_id.clone()), text);
            }
            ModelEvent::ReasoningSummaryDelta {
                item_id,
                summary_index,
                text,
            } => {
                *text = self.restore_text(
                    values,
                    RestoreStream::Summary(item_id.clone(), *summary_index),
                    text,
                );
            }
            ModelEvent::ReasoningDone { text, .. }
            | ModelEvent::ReasoningSummaryDone { text, .. } => {
                *text = crate::redact::restore_text(values, text);
            }
            ModelEvent::ToolDone { arguments, .. } => {
                crate::redact::restore_value(values, arguments);
            }
            _ => {}
        }
    }

    fn restore_text(
        &mut self,
        values: &crate::redact::RestoreMap,
        stream: RestoreStream,
        delta: &str,
    ) -> String {
        let mut buffer = self.restore_carry.remove(&stream).unwrap_or_default();
        buffer.push_str(delta);
        let (head, tail) = crate::redact::split_placeholder(&buffer);
        let restored = crate::redact::restore_text(values, head);
        if !tail.is_empty() {
            self.restore_carry.insert(stream, tail.to_string());
        }
        restored
    }

    fn flush_restore(&mut self, before: Option<&ModelEvent>) -> Vec<ModelEvent> {
        let mut events = Vec::new();
        self.restore_carry.retain(|stream, text| {
            let finished = match (stream, before) {
                (_, None | Some(ModelEvent::Terminal { .. } | ModelEvent::Failure(_))) => true,
                (RestoreStream::Text, Some(ModelEvent::MessageBoundary { item_id, .. })) => {
                    !self.messages.contains_key(item_id)
                }
                (RestoreStream::Reasoning(id), Some(ModelEvent::ReasoningDone { item_id, .. }))
                | (
                    RestoreStream::Summary(id, _),
                    Some(ModelEvent::ReasoningDone { item_id, .. }),
                ) => id == item_id,
                (
                    RestoreStream::Summary(id, index),
                    Some(ModelEvent::ReasoningSummaryDone {
                        item_id,
                        summary_index,
                        ..
                    }),
                ) => id == item_id && index == summary_index,
                _ => false,
            };
            if finished {
                events.push(match stream {
                    RestoreStream::Text => ModelEvent::TextDelta { text: text.clone() },
                    RestoreStream::Reasoning(item_id) => ModelEvent::ReasoningDelta {
                        item_id: item_id.clone(),
                        text: text.clone(),
                    },
                    RestoreStream::Summary(item_id, summary_index) => {
                        ModelEvent::ReasoningSummaryDelta {
                            item_id: item_id.clone(),
                            summary_index: *summary_index,
                            text: text.clone(),
                        }
                    }
                });
            }
            !finished
        });
        events
    }

    fn consume_observed(&mut self, event: ModelEvent) -> Result<(), ModelFailure> {
        if self.terminal.is_some() {
            return Err(runtime_invalid("event received after terminal"));
        }
        if matches!(
            event,
            ModelEvent::ReasoningStarted { .. }
                | ModelEvent::ReasoningDelta { .. }
                | ModelEvent::ReasoningSummaryDelta { .. }
                | ModelEvent::ReasoningSummaryDone { .. }
                | ModelEvent::ReasoningDone { .. }
                | ModelEvent::ToolStarted { .. }
                | ModelEvent::ToolArgumentsDelta { .. }
                | ModelEvent::ToolDone { .. }
        ) {
            self.active_text = None;
        }
        match event {
            ModelEvent::MessageBoundary { item_id, phase } => {
                if !self.messages.contains_key(&item_id) {
                    self.push_order(AssistantPartKey::Message(item_id.clone()));
                    self.active_text = None;
                    self.messages.insert(item_id, phase);
                } else if phase.is_some() {
                    self.messages.insert(item_id, phase);
                }
            }
            ModelEvent::TextDelta { text } => {
                let index = match self.active_text {
                    Some(index) => index,
                    None => {
                        let index = self.text.len();
                        self.text.push(String::new());
                        self.order.push(AssistantPartKey::Text(index));
                        self.active_text = Some(index);
                        index
                    }
                };
                self.text[index].push_str(&text);
                self.side_effects.text = true;
            }
            ModelEvent::ReasoningStarted { item_id } => {
                self.push_order(AssistantPartKey::Reasoning(item_id.clone()));
                self.reasoning.entry(item_id).or_default();
                self.side_effects.reasoning = true;
            }
            ModelEvent::ReasoningDelta { item_id, text } => {
                self.push_order(AssistantPartKey::Reasoning(item_id.clone()));
                self.reasoning_text_components
                    .entry(item_id.clone())
                    .or_default()
                    .push_str(&text);
                self.update_reasoning_content(&item_id);
                self.side_effects.reasoning = true;
            }
            ModelEvent::ReasoningSummaryDelta {
                item_id,
                summary_index,
                text,
            } => {
                self.push_order(AssistantPartKey::Reasoning(item_id.clone()));
                self.reasoning_summary_components
                    .entry((item_id.clone(), summary_index))
                    .or_default()
                    .push_str(&text);
                self.update_reasoning_content(&item_id);
                self.side_effects.reasoning = true;
            }
            ModelEvent::ReasoningSummaryDone {
                item_id,
                summary_index,
                text,
            } => {
                self.push_order(AssistantPartKey::Reasoning(item_id.clone()));
                self.reasoning_summary_components
                    .insert((item_id.clone(), summary_index), text);
                self.update_reasoning_content(&item_id);
                self.side_effects.reasoning = true;
            }
            ModelEvent::ReasoningDone {
                item_id,
                text,
                replay,
                progress_update,
            } => {
                self.push_order(AssistantPartKey::Reasoning(item_id.clone()));
                self.reasoning.insert(item_id.clone(), (text, replay));
                if progress_update {
                    self.progress_updates.insert(item_id);
                }
                self.side_effects.reasoning = true;
            }
            ModelEvent::ToolStarted { id, name } => {
                self.push_order(AssistantPartKey::Tool(id.clone()));
                self.tools.entry(id.clone()).or_insert(ModelToolCall {
                    id,
                    name,
                    arguments: ModelToolArguments::Pending(String::new()),
                });
                self.side_effects.pending_tool = true;
            }
            ModelEvent::ToolArgumentsDelta { id, delta } => {
                let tool = self
                    .tools
                    .get_mut(&id)
                    .ok_or_else(|| runtime_invalid("tool arguments before tool start"))?;
                if let ModelToolArguments::Pending(arguments) = &mut tool.arguments {
                    arguments.push_str(&delta);
                }
                self.side_effects.pending_tool = true;
            }
            ModelEvent::ToolDone {
                id,
                name,
                arguments,
            } => {
                let tool = self
                    .tools
                    .get_mut(&id)
                    .ok_or_else(|| runtime_invalid("tool completion before tool start"))?;
                if tool.name != name {
                    return Err(runtime_invalid("tool name changed"));
                }
                tool.arguments = ModelToolArguments::Complete(arguments);
                self.side_effects.pending_tool = true;
                self.side_effects.completed_tool = true;
            }
            ModelEvent::ResponseMetadata { response_id } => {
                if let Some(previous) = &self.response_id
                    && previous != &response_id
                {
                    return Err(runtime_invalid("response id changed"));
                }
                self.response_id = Some(response_id);
            }
            ModelEvent::Terminal { status } => self.terminal = Some(status),
            ModelEvent::Failure(failure) => return Err(failure),
            ModelEvent::Usage {
                input_tokens,
                output_tokens,
                total_tokens,
                reasoning_tokens,
                cached_input_tokens,
            } => {
                self.usage.tokens = Some(ModelTokenUsage {
                    input_tokens,
                    output_tokens,
                    total_tokens,
                    reasoning_tokens,
                    cached_input_tokens,
                });
            }
            ModelEvent::Cache {
                hit,
                read_tokens,
                write_tokens,
            } => {
                self.usage.cache = Some(ModelCacheUsage {
                    hit,
                    read_tokens,
                    write_tokens,
                });
            }
        }
        Ok(())
    }

    fn update_reasoning_content(&mut self, item_id: &str) {
        let summary = self
            .reasoning_summary_components
            .iter()
            .filter(|((component_item_id, _), _)| component_item_id == item_id)
            .map(|(_, text)| text.as_str())
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n");
        let reasoning_text = self
            .reasoning_text_components
            .get(item_id)
            .map(String::as_str)
            .filter(|text| !text.is_empty());
        let text = match (summary.is_empty(), reasoning_text) {
            (false, Some(reasoning_text)) => format!("{summary}\n\n{reasoning_text}"),
            (false, None) => summary,
            (true, Some(reasoning_text)) => reasoning_text.to_string(),
            (true, None) => String::new(),
        };
        self.reasoning.entry(item_id.to_string()).or_default().0 = text;
    }

    fn push_order(&mut self, key: AssistantPartKey) {
        if !self.order.contains(&key) {
            self.order.push(key);
        }
    }

    fn snapshot(mut self) -> ModelAttemptSnapshot {
        let mut content = Vec::new();
        let mut tools = Vec::new();
        for key in self.order {
            match key {
                AssistantPartKey::Message(item_id) => {
                    content.push(ContentPart::MessageBoundary {
                        phase: self.messages.remove(&item_id).flatten(),
                        item_id,
                    });
                }
                AssistantPartKey::Reasoning(item_id) => {
                    if let Some((text, replay)) = self.reasoning.remove(&item_id) {
                        content.push(ContentPart::Reasoning {
                            progress_update: self.progress_updates.contains(&item_id),
                            item_id,
                            text,
                            replay,
                        });
                    }
                }
                AssistantPartKey::Text(index) => {
                    let text = std::mem::take(&mut self.text[index]);
                    if !text.is_empty() {
                        content.push(ContentPart::Text(text));
                    }
                }
                AssistantPartKey::Tool(id) => {
                    if let Some(tool) = self.tools.remove(&id) {
                        if let ModelToolArguments::Complete(arguments) = &tool.arguments {
                            content.push(ContentPart::ToolCall {
                                id,
                                name: tool.name.clone(),
                                arguments: arguments.clone(),
                            });
                        }
                        tools.push(tool);
                    }
                }
            }
        }
        ModelAttemptSnapshot {
            assistant: ModelMessage {
                role: super::MessageRole::Assistant,
                content,
            },
            tools,
            usage: self.usage,
            side_effects: self.side_effects,
            response_id: self.response_id,
        }
    }

    fn failed(self, failure: ModelFailure) -> ModelAttemptFailure {
        ModelAttemptFailure {
            failure,
            partial: Box::new(self.snapshot()),
        }
    }

    fn finish(self) -> Result<ModelAttemptResult, ModelAttemptFailure> {
        let Some(terminal) = self.terminal else {
            return Err(self.failed(runtime_invalid("missing terminal event")));
        };
        let snapshot = self.snapshot();
        if terminal != TerminalStatus::Length
            && snapshot
                .tools
                .iter()
                .any(|tool| matches!(tool.arguments, ModelToolArguments::Pending(_)))
        {
            return Err(ModelAttemptFailure {
                failure: runtime_invalid("terminal contains incomplete tools"),
                partial: Box::new(snapshot),
            });
        }
        let terminal = match terminal {
            TerminalStatus::Completed if !snapshot.tools.is_empty() => TerminalStatus::ToolUse,
            TerminalStatus::ToolUse if snapshot.tools.is_empty() => {
                return Err(ModelAttemptFailure {
                    failure: runtime_invalid("tool terminal contains no tools"),
                    partial: Box::new(snapshot),
                });
            }
            TerminalStatus::ContentFilter
            | TerminalStatus::Refusal
            | TerminalStatus::Pause
            | TerminalStatus::Incomplete => {
                return Err(ModelAttemptFailure {
                    failure: ModelFailure::new(FailurePhase::Finish, FailureKind::InvalidRequest)
                        .with_code("non_success_terminal")
                        .with_detail(format!("terminal status: {terminal:?}")),
                    partial: Box::new(snapshot),
                });
            }
            TerminalStatus::Completed | TerminalStatus::ToolUse | TerminalStatus::Length => {
                terminal
            }
        };
        Ok(ModelAttemptResult { snapshot, terminal })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TurnLimits {
    pub max_iterations: usize,
    pub max_tool_calls: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnResult {
    pub final_attempt: ModelAttemptResult,
    pub iterations: usize,
    pub tool_calls: usize,
    pub recovery_attempts: usize,
}

#[async_trait]
pub(crate) trait TurnDriver: Send {
    async fn prepare_iteration<'route>(
        &mut self,
        context: &ModelTurnContext<'route>,
        iteration: usize,
    ) -> Result<ModelPreparedRequest<'route>, ModelFailure>;

    fn prompt_source(&self, segment_id: &str) -> Option<ModelPromptSource>;

    fn assistant_frontier(&self) -> Option<u64>;

    fn bypass_iteration_limit(&self) -> bool {
        false
    }

    fn bypass_tool_limit(&self) -> bool {
        false
    }

    async fn attempt_started(&mut self, _iteration: usize, _attempt: usize) -> anyhow::Result<()> {
        Ok(())
    }

    async fn commit_before_first_send(&mut self, _iteration: usize) -> anyhow::Result<()> {
        Ok(())
    }

    async fn attempt_finished(
        &mut self,
        _iteration: usize,
        _attempt: usize,
        _outcome: &AttemptOutcome,
    ) -> anyhow::Result<()> {
        Ok(())
    }

    async fn retry_scheduled(
        &mut self,
        _iteration: usize,
        _attempt: usize,
        _next_attempt: usize,
        _delay: Duration,
        _failure: &ModelFailure,
    ) -> anyhow::Result<()> {
        Ok(())
    }

    async fn retry_started(&mut self, _iteration: usize, _attempt: usize) -> anyhow::Result<()> {
        Ok(())
    }

    async fn observe_event(&mut self, event: &ModelEvent) -> anyhow::Result<()>;

    async fn reconcile_pending_tools(&mut self) -> Result<(), ModelFailure> {
        Ok(())
    }

    fn take_recovered_tool_calls(&mut self) -> usize {
        0
    }

    async fn abort_iteration(
        &mut self,
        _partial: &ModelAttemptSnapshot,
    ) -> Result<(), ModelFailure> {
        self.reconcile_pending_tools().await
    }

    async fn reject_tool_batch(
        &mut self,
        _partial: &ModelAttemptSnapshot,
        _failure: &ModelFailure,
    ) -> Result<(), ModelFailure> {
        Ok(())
    }

    async fn persist_assistant(&mut self, assistant: &ModelMessage) -> Result<bool, ModelFailure>;

    async fn persist_partial_assistant(
        &mut self,
        assistant: &ModelMessage,
    ) -> Result<(), ModelFailure> {
        self.persist_assistant(assistant).await.map(|_| ())
    }

    async fn execute_tools(&mut self, tools: &[ModelToolCall]) -> Result<(), ModelFailure>;

    fn user_turn_handoff(&self) -> bool {
        false
    }

    async fn recover_iteration(
        &mut self,
        partial: &ModelAttemptSnapshot,
        failure: &ModelFailure,
    ) -> Result<(), ModelFailure>;

    async fn after_assistant_persisted(
        &mut self,
        _result: &ModelAttemptResult,
    ) -> Result<TurnContinuationDecision, ModelFailure> {
        Ok(TurnContinuationDecision::Finalize)
    }

    async fn finalize(&mut self, result: &ModelAttemptResult) -> Result<(), ModelFailure>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnContinuationDecision {
    Continue,
    Finalize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttemptOutcome {
    ObserverFailed,
    Completed {
        terminal: TerminalStatus,
        side_effects: AttemptSideEffects,
    },
    Failed {
        failure: ModelFailure,
        side_effects: AttemptSideEffects,
    },
}

pub struct TurnOrchestrator {
    limits: TurnLimits,
}

impl TurnOrchestrator {
    pub fn new(limits: TurnLimits) -> Self {
        Self { limits }
    }

    pub async fn run(
        &self,
        context: &mut ModelTurnContext<'_>,
        driver: &mut dyn TurnDriver,
    ) -> anyhow::Result<TurnResult> {
        let retry = context
            .route
            .retry
            .clone()
            .unwrap_or_else(default_retry_config);
        let mut iteration = 0;
        let mut total_tools: usize = 0;
        let mut recovery_attempts = 0;
        loop {
            if !driver.bypass_iteration_limit() && iteration >= self.limits.max_iterations {
                return Err(
                    ModelFailure::new(FailurePhase::Finish, FailureKind::InvalidRequest)
                        .with_code("max_iterations")
                        .into(),
                );
            }
            let request = driver.prepare_iteration(context, iteration).await?;
            driver.attempt_started(iteration, 1).await?;
            driver.commit_before_first_send(iteration).await?;
            let result = context.execute(request, driver, iteration).await;
            let result = match result {
                Ok(result) => result,
                Err(AttemptError::Model(error))
                    if error.partial.side_effects.observable()
                        && retryable_failure(&error.failure)
                        && retry.enabled
                        && recovery_attempts < retry.max_recovery_attempts =>
                {
                    driver
                        .recover_iteration(&error.partial, &error.failure)
                        .await?;
                    let recovered_tools = driver.take_recovered_tool_calls();
                    let next_tool_total = total_tools.saturating_add(recovered_tools);
                    if !driver.bypass_tool_limit()
                        && self
                            .limits
                            .max_tool_calls
                            .is_some_and(|limit| next_tool_total > limit)
                    {
                        return Err(ModelFailure::new(
                            FailurePhase::Finish,
                            FailureKind::InvalidRequest,
                        )
                        .with_code("max_tool_calls")
                        .into());
                    }
                    total_tools = next_tool_total;
                    recovery_attempts += 1;
                    iteration += 1;
                    continue;
                }
                Err(AttemptError::Observer { mut error, partial }) => {
                    if let Err(cleanup) = driver.abort_iteration(&partial).await {
                        error = error.context(format!(
                            "pending tool cleanup failed: {cleanup} {}",
                            cleanup.detail()
                        ));
                    }
                    return Err(error);
                }
                Err(AttemptError::Model(error)) => {
                    let mut failure = error.failure;
                    if let Err(cleanup) = driver.abort_iteration(&error.partial).await {
                        failure = failure_with_cleanup(failure, cleanup);
                    }
                    return Err(failure.into());
                }
            };
            if result.terminal == TerminalStatus::ToolUse {
                let next_tool_total = total_tools.saturating_add(result.snapshot.tools.len());
                if !driver.bypass_tool_limit()
                    && self
                        .limits
                        .max_tool_calls
                        .is_some_and(|limit| next_tool_total > limit)
                {
                    let failure =
                        ModelFailure::new(FailurePhase::Finish, FailureKind::InvalidRequest)
                            .with_code("max_tool_calls");
                    context.reset_chain().await;
                    if let Err(cleanup) = driver.reject_tool_batch(&result.snapshot, &failure).await
                    {
                        return Err(failure_with_cleanup(failure, cleanup).into());
                    }
                    return Err(failure.into());
                }
                total_tools = next_tool_total;
            }
            match driver.persist_assistant(&result.snapshot.assistant).await {
                Ok(recorded) => context.assistant_committed(recorded, driver).await,
                Err(mut error) => {
                    context.reset_chain().await;
                    if let Err(cleanup) = driver.abort_iteration(&result.snapshot).await {
                        error = failure_with_cleanup(error, cleanup);
                    }
                    return Err(error.into());
                }
            }
            if result.terminal == TerminalStatus::ToolUse {
                if let Err(mut error) = driver.execute_tools(&result.snapshot.tools).await {
                    context.reset_chain().await;
                    if let Err(cleanup) = driver.abort_iteration(&result.snapshot).await {
                        error = failure_with_cleanup(error, cleanup);
                    }
                    return Err(error.into());
                }
                if driver.user_turn_handoff() {
                    driver.finalize(&result).await?;
                    return Ok(TurnResult {
                        final_attempt: result,
                        iterations: iteration + 1,
                        tool_calls: total_tools,
                        recovery_attempts,
                    });
                }
                iteration += 1;
                continue;
            }
            if driver.after_assistant_persisted(&result).await?
                == TurnContinuationDecision::Continue
            {
                iteration += 1;
                continue;
            }
            driver.finalize(&result).await?;
            return Ok(TurnResult {
                final_attempt: result,
                iterations: iteration + 1,
                tool_calls: total_tools,
                recovery_attempts,
            });
        }
    }
}

impl ModelTurnContext<'_> {
    async fn execute_with_retries(
        &mut self,
        request: &ModelPreparedRequest<'_>,
        driver: &mut dyn TurnDriver,
        iteration: usize,
    ) -> Result<ModelAttemptResult, AttemptError<anyhow::Error>> {
        let route = request.route;
        let retry = route.retry.clone().unwrap_or_else(default_retry_config);
        let mut attempt = 1;
        loop {
            let mut observer = DriverObserver { driver };
            let result = self
                .runtime
                .execute_prepared_attempt(request, &mut observer)
                .await;
            let outcome = match &result {
                Ok(result) => AttemptOutcome::Completed {
                    terminal: result.terminal,
                    side_effects: result.snapshot.side_effects.clone(),
                },
                Err(AttemptError::Observer { .. }) => AttemptOutcome::ObserverFailed,
                Err(AttemptError::Model(error)) => AttemptOutcome::Failed {
                    failure: error.failure.clone(),
                    side_effects: error.partial.side_effects.clone(),
                },
            };
            if let Err(failure) = driver.attempt_finished(iteration, attempt, &outcome).await {
                let (error, partial) = match result {
                    Ok(result) => (failure, Box::new(result.snapshot)),
                    Err(AttemptError::Model(model)) => (failure, model.partial),
                    Err(AttemptError::Observer { error, partial }) => (
                        error.context(format!("attempt reporting failed: {failure:#}")),
                        partial,
                    ),
                };
                return Err(AttemptError::Observer { error, partial });
            }
            match result {
                Err(error @ AttemptError::Observer { .. }) => return Err(error),
                Ok(result) => return Ok(result),
                Err(AttemptError::Model(error))
                    if !error.partial.side_effects.observable()
                        && retryable_failure(&error.failure)
                        && retry.enabled
                        && attempt < retry.max_attempts =>
                {
                    let delay = overload_fixed_retry_delay(route, &retry, &error.failure)
                        .unwrap_or_else(|| retry_delay(&retry, attempt, error.failure.retry_hint));
                    if error.failure.code.as_deref() == Some("previous_response_not_found") {
                        self.reset_chain().await;
                    }
                    let next_attempt = attempt + 1;
                    async {
                        driver
                            .retry_scheduled(
                                iteration,
                                attempt,
                                next_attempt,
                                delay,
                                &error.failure,
                            )
                            .await?;
                        tokio::time::sleep(delay).await;
                        driver.retry_started(iteration, next_attempt).await?;
                        driver.attempt_started(iteration, next_attempt).await
                    }
                    .await
                    .map_err(|cause| AttemptError::Observer {
                        error: cause,
                        partial: error.partial,
                    })?;
                    attempt = next_attempt;
                }
                Err(AttemptError::Model(mut error)) => {
                    if !error.partial.side_effects.observable()
                        && retryable_failure(&error.failure)
                        && retry.enabled
                        && attempt == retry.max_attempts
                    {
                        error.failure.retry_exhausted_attempts = Some(attempt);
                    }
                    return Err(error.into());
                }
            }
        }
    }
}

struct DriverObserver<'a> {
    driver: &'a mut dyn TurnDriver,
}

#[async_trait]
impl ModelEventObserver<anyhow::Error> for DriverObserver<'_> {
    async fn observe(&mut self, event: &ModelEvent) -> anyhow::Result<()> {
        self.driver.observe_event(event).await
    }
}

fn retryable_failure(failure: &ModelFailure) -> bool {
    failure.retry_hint != RetryHint::Never
}

fn fixed_retry_delay(config: &RuntimeRetryConfig) -> Option<Duration> {
    (config.initial_delay_secs > 0).then(|| Duration::from_secs(config.initial_delay_secs))
}

fn overload_fixed_retry_delay(
    route: &ResolvedModelRoute,
    config: &RuntimeRetryConfig,
    failure: &ModelFailure,
) -> Option<Duration> {
    let model = route
        .model_override
        .rsplit('/')
        .next()
        .unwrap_or(&route.model_override)
        .to_ascii_lowercase();
    if failure.code.as_deref() != Some("server_is_overloaded")
        || !model.starts_with("gpt-")
        || model.starts_with("gpt-image")
    {
        return None;
    }
    fixed_retry_delay(config)
}

pub(crate) fn failure_with_cleanup(failure: ModelFailure, cleanup: ModelFailure) -> ModelFailure {
    let detail = failure.detail().to_owned();
    let cleanup_detail = if cleanup.detail().is_empty() {
        cleanup.to_string()
    } else {
        cleanup.detail().to_owned()
    };
    let combined = if detail.is_empty() {
        format!("pending tool cleanup failed: {cleanup_detail}")
    } else {
        format!("{detail}; pending tool cleanup failed: {cleanup_detail}")
    };
    failure.with_detail(combined)
}

fn retry_delay(config: &RuntimeRetryConfig, attempt: usize, hint: RetryHint) -> Duration {
    if let RetryHint::RetryAfterSeconds(seconds) = hint {
        return Duration::from_secs(seconds);
    }
    let exponent = if config.exponential_backoff {
        i32::try_from(attempt.saturating_sub(1)).unwrap_or(i32::MAX)
    } else {
        0
    };
    let delay = (config.initial_delay_secs as f64)
        * if config.exponential_backoff {
            (config.backoff_multiplier as f64).powi(exponent)
        } else {
            1.0
        };
    let base = if delay.is_finite() && delay < u64::MAX as f64 {
        delay.round() as u64
    } else {
        u64::MAX
    };
    let jitter = if !config.exponential_backoff || config.jitter_secs == 0 {
        0
    } else {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| {
                u64::from(duration.subsec_nanos()) % config.jitter_secs.saturating_add(1)
            })
            .unwrap_or(0)
    };
    Duration::from_secs(base.saturating_add(jitter))
}

fn default_retry_config() -> RuntimeRetryConfig {
    RuntimeRetryConfig {
        enabled: false,
        max_attempts: 1,
        max_recovery_attempts: 0,
        initial_delay_secs: 0,
        exponential_backoff: false,
        backoff_multiplier: 1.0,
        jitter_secs: 0,
    }
}

fn http_status_failure(status: u16, retry_hint: RetryHint) -> ModelFailure {
    let kind = match status {
        401 | 403 => FailureKind::Authentication,
        429 => FailureKind::RateLimited,
        _ => FailureKind::Http,
    };
    let retryable = reqwest::StatusCode::from_u16(status)
        .ok()
        .is_some_and(crate::model::retry::is_retryable_http_status);
    ModelFailure::new(FailurePhase::Transport, kind)
        .with_status(status)
        .with_code("http_status")
        .with_retry_hint(if retryable {
            retry_hint
        } else {
            RetryHint::Never
        })
}

fn runtime_invalid(detail: &str) -> ModelFailure {
    ModelFailure::new(FailurePhase::Finish, FailureKind::MalformedResponse)
        .with_code("invalid_runtime_event_sequence")
        .with_detail(detail)
}

impl Default for ModelAttemptSnapshot {
    fn default() -> Self {
        Self {
            usage: ModelAttemptUsage::default(),
            assistant: ModelMessage {
                role: super::MessageRole::Assistant,
                content: Vec::new(),
            },
            tools: Vec::new(),
            side_effects: AttemptSideEffects::default(),
            response_id: None,
        }
    }
}

#[cfg(test)]
#[path = "../../tests/internal/model/runtime/runtime_tests.rs"]
mod tests;
