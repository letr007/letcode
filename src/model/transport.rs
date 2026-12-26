use super::route_config::{is_reserved_header, is_safe_query_key};
use super::{
    AuthScheme, FailureKind, FailurePhase, ModelFailure, ProtocolId, RetryHint, RuntimeAuthConfig,
    RuntimeTransportConfig, retry_hint_from_headers, websocket,
};
use std::collections::BTreeMap;
use std::fmt;
use std::pin::Pin;
use std::time::Duration;

pub struct TransportResponse {
    pub status: u16,
    pub headers: BTreeMap<String, String>,
    responses_websocket_events: bool,
    body: Pin<Box<dyn futures_util::Stream<Item = Result<Vec<u8>, ModelFailure>> + Send>>,
}

impl fmt::Debug for TransportResponse {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TransportResponse")
            .field("status", &self.status)
            .field("headers", &self.headers)
            .field(
                "responses_websocket_events",
                &self.responses_websocket_events,
            )
            .finish_non_exhaustive()
    }
}

impl TransportResponse {
    pub fn retry_hint(&self) -> RetryHint {
        let mut headers = reqwest::header::HeaderMap::new();
        for (name, value) in &self.headers {
            if let (Ok(name), Ok(value)) = (
                reqwest::header::HeaderName::from_bytes(name.as_bytes()),
                reqwest::header::HeaderValue::from_str(value),
            ) {
                headers.insert(name, value);
            }
        }
        retry_hint_from_headers(&headers)
    }

    pub async fn next_chunk(&mut self) -> Option<Result<Vec<u8>, ModelFailure>> {
        use futures_util::StreamExt;
        self.body.next().await
    }

    pub(crate) fn uses_responses_websocket_events(&self) -> bool {
        self.responses_websocket_events
    }

    pub(crate) fn from_responses_websocket_stream<S>(
        status: u16,
        headers: BTreeMap<String, String>,
        stream: S,
    ) -> Self
    where
        S: futures_util::Stream<Item = Result<Vec<u8>, ModelFailure>> + Send + 'static,
    {
        Self {
            status,
            headers,
            responses_websocket_events: true,
            body: Box::pin(stream),
        }
    }

    #[cfg(test)]
    pub(super) fn from_chunks(
        status: u16,
        headers: BTreeMap<String, String>,
        chunks: Vec<Vec<u8>>,
    ) -> Self {
        Self::from_results(status, headers, chunks.into_iter().map(Ok).collect())
    }

    #[cfg(test)]
    pub(super) fn from_results(
        status: u16,
        headers: BTreeMap<String, String>,
        chunks: Vec<Result<Vec<u8>, ModelFailure>>,
    ) -> Self {
        let body = futures_util::stream::iter(chunks);
        Self {
            status,
            headers,
            responses_websocket_events: false,
            body: Box::pin(body),
        }
    }
}

pub fn user_agent() -> String {
    format!(
        "letcode ({} {}; {})",
        std::env::consts::OS,
        std::env::consts::ARCH,
        env!("CARGO_PKG_VERSION")
    )
}

#[derive(Debug, Clone)]
pub struct ProviderTransport {
    client: reqwest::Client,
    ws_client: reqwest::Client,
    connect_timeout: Duration,
    no_proxy_loopback: bool,
}

impl ProviderTransport {
    #[cfg(test)]
    pub fn new(config: &RuntimeTransportConfig) -> Result<Self, ModelFailure> {
        Self::new_for_endpoint(config, None)
    }

    pub(super) fn new_for_endpoint(
        config: &RuntimeTransportConfig,
        endpoint: Option<&str>,
    ) -> Result<Self, ModelFailure> {
        if config.connect_timeout_secs == 0 {
            return Err(
                ModelFailure::new(FailurePhase::Bind, FailureKind::InvalidRequest)
                    .with_code("invalid_connect_timeout"),
            );
        }
        let no_proxy = config.no_proxy_loopback
            && endpoint.is_some_and(|value| {
                reqwest::Url::parse(value).is_ok_and(|url| {
                    url.host_str().is_some_and(|host| {
                        host.eq_ignore_ascii_case("localhost")
                            || host == "127.0.0.1"
                            || host == "::1"
                    })
                })
            });
        let build_client = |http1_only: bool| {
            let mut builder = reqwest::Client::builder()
                .user_agent(user_agent())
                .connect_timeout(Duration::from_secs(config.connect_timeout_secs))
                // Without this, a stream that stops sending bytes after its
                // headers never ends the turn.
                .read_timeout(Duration::from_secs(300));
            if no_proxy {
                builder = builder.no_proxy();
            }
            if http1_only {
                builder = builder.http1_only();
            }
            builder.build().map_err(|_| {
                ModelFailure::new(FailurePhase::Bind, FailureKind::Internal)
                    .with_code("transport_build_failed")
            })
        };
        let client = build_client(false)?;
        // RFC 6455 Upgrade + reqwest::Response::upgrade requires HTTP/1.1; feature unification enables HTTP/2 on reqwest.
        let ws_client = build_client(true)?;
        Ok(Self {
            client,
            ws_client,
            connect_timeout: Duration::from_secs(config.connect_timeout_secs),
            no_proxy_loopback: config.no_proxy_loopback,
        })
    }

    #[cfg(test)]
    pub fn client(&self) -> reqwest::Client {
        self.client.clone()
    }

    pub(crate) async fn open_websocket(
        &self,
        protocol: &ProtocolId,
        request: reqwest::RequestBuilder,
        auth: &RuntimeAuthConfig,
    ) -> Result<websocket::TurnLocalWsSession, ModelFailure> {
        if protocol.as_str() != "responses" {
            return Err(
                ModelFailure::new(FailurePhase::Transport, FailureKind::InvalidRequest)
                    .with_code("websocket_unsupported_protocol"),
            );
        }
        let request = request.build().map_err(|error| {
            ModelFailure::new(FailurePhase::Transport, FailureKind::InvalidRequest)
                .with_code("request_build_failed")
                .with_detail_redacted(
                    error.to_string(),
                    &[auth.credential.as_deref().unwrap_or_default()],
                )
        })?;
        let mut owned_secrets = vec![auth.credential.clone().unwrap_or_default()];
        owned_secrets.extend(
            request
                .url()
                .query_pairs()
                .map(|(_, value)| value.into_owned())
                .filter(|value| !value.is_empty()),
        );
        owned_secrets.extend(
            request
                .headers()
                .values()
                .filter_map(|value| value.to_str().ok())
                .filter(|value| value.len() > 1)
                .map(str::to_owned),
        );
        let secrets = owned_secrets.iter().map(String::as_str).collect::<Vec<_>>();
        websocket::TurnLocalWsSession::connect(
            self.ws_client.clone(),
            request,
            self.connect_timeout,
            &secrets,
        )
        .await
    }

    pub async fn send(
        &self,
        request: reqwest::RequestBuilder,
        auth: &RuntimeAuthConfig,
    ) -> Result<TransportResponse, ModelFailure> {
        let request = request.build().map_err(|error| {
            ModelFailure::new(FailurePhase::Transport, FailureKind::InvalidRequest)
                .with_code("request_build_failed")
                .with_detail_redacted(
                    error.to_string(),
                    &[auth.credential.as_deref().unwrap_or_default()],
                )
        })?;
        let mut owned_secrets = vec![auth.credential.clone().unwrap_or_default()];
        owned_secrets.extend(
            request
                .url()
                .query_pairs()
                .map(|(_, value)| value.into_owned())
                .filter(|value| !value.is_empty()),
        );
        owned_secrets.extend(
            request
                .headers()
                .values()
                .filter_map(|value| value.to_str().ok())
                .filter(|value| value.len() > 1)
                .map(str::to_owned),
        );
        let secrets = owned_secrets.iter().map(String::as_str).collect::<Vec<_>>();
        self.send_request(request, &secrets).await
    }

    async fn send_request(
        &self,
        request: reqwest::Request,
        secrets: &[&str],
    ) -> Result<TransportResponse, ModelFailure> {
        let response = self.client.execute(request).await.map_err(|error| {
            let kind = if error.is_timeout() {
                FailureKind::Timeout
            } else {
                FailureKind::Http
            };
            let retry_hint = if crate::model::retry::is_retryable_reqwest_error(&error) {
                RetryHint::Retryable
            } else {
                RetryHint::Never
            };
            let mut failure = ModelFailure::new(FailurePhase::Transport, kind)
                .with_code("request_failed")
                .with_retry_hint(retry_hint)
                .with_detail_redacted(error.to_string(), secrets);
            if let Some(status) = error.status() {
                failure = failure.with_status(status.as_u16());
            }
            failure
        })?;
        let status = response.status().as_u16();
        let response_retry_hint = retry_hint_from_headers(response.headers());
        let headers = response
            .headers()
            .iter()
            .filter_map(|(name, value)| {
                Some((name.as_str().to_owned(), value.to_str().ok()?.to_owned()))
            })
            .collect();
        let secrets = secrets
            .iter()
            .map(|secret| (*secret).to_owned())
            .collect::<Vec<_>>();
        use futures_util::StreamExt;
        let body = response.bytes_stream().map(move |result| {
            result.map(|chunk| chunk.to_vec()).map_err(|error| {
                let secret_refs = secrets.iter().map(String::as_str).collect::<Vec<_>>();
                ModelFailure::new(FailurePhase::Transport, FailureKind::Http)
                    .with_status(status)
                    .with_code("response_chunk_failed")
                    .with_retry_hint(response_retry_hint)
                    .with_detail_redacted(error.to_string(), &secret_refs)
            })
        });
        Ok(TransportResponse {
            status,
            headers,
            responses_websocket_events: false,
            body: Box::pin(body),
        })
    }

    pub fn request(
        &self,
        method: reqwest::Method,
        url: &str,
        provider_name: &str,
        auth: &RuntimeAuthConfig,
        headers: &BTreeMap<String, String>,
        query: &BTreeMap<String, String>,
    ) -> Result<reqwest::RequestBuilder, ModelFailure> {
        let request = self.client.request(method, url);
        self.apply_request(request, provider_name, auth, headers, query)
    }

    pub(super) fn connect_timeout(&self) -> Duration {
        self.connect_timeout
    }

    pub(super) fn no_proxy_loopback(&self) -> bool {
        self.no_proxy_loopback
    }

    pub fn apply_request(
        &self,
        request: reqwest::RequestBuilder,
        _provider_name: &str,
        auth: &RuntimeAuthConfig,
        headers: &BTreeMap<String, String>,
        query: &BTreeMap<String, String>,
    ) -> Result<reqwest::RequestBuilder, ModelFailure> {
        let request = request.build().map_err(|_| {
            ModelFailure::new(FailurePhase::Prepare, FailureKind::InvalidRequest)
                .with_code("request_build_failed")
        })?;
        let method = request.method().clone();
        let mut url = request.url().clone();
        let credential = auth.credential.as_deref().unwrap_or_default();
        if matches!(auth.scheme, AuthScheme::Query) || !query.is_empty() {
            let mut pairs = url.query_pairs_mut();
            if matches!(auth.scheme, AuthScheme::Query) {
                let name = auth.name.as_deref().unwrap_or("api_key");
                if !is_safe_query_key(name) {
                    return Err(ModelFailure::new(
                        FailurePhase::Prepare,
                        FailureKind::InvalidRequest,
                    )
                    .with_code("invalid_query_key"));
                }
                pairs.append_pair(name, credential);
            }
            for (key, value) in query {
                if !is_safe_query_key(key) {
                    return Err(ModelFailure::new(
                        FailurePhase::Prepare,
                        FailureKind::InvalidRequest,
                    )
                    .with_code("invalid_query_key"));
                }
                pairs.append_pair(key, value);
            }
        }

        let mut request = self.client.request(method, url);
        match auth.scheme {
            AuthScheme::Bearer | AuthScheme::OpenaiOauth => {
                request = request.header(
                    reqwest::header::AUTHORIZATION,
                    format!("Bearer {credential}"),
                );
            }
            AuthScheme::Header => {
                request = request.header(auth.name.as_deref().unwrap_or("x-api-key"), credential);
            }
            AuthScheme::Query | AuthScheme::None => {}
        }
        for (key, value) in headers {
            if is_reserved_header(key) {
                return Err(
                    ModelFailure::new(FailurePhase::Prepare, FailureKind::InvalidRequest)
                        .with_code("reserved_header"),
                );
            }
            let name = reqwest::header::HeaderName::from_bytes(key.as_bytes()).map_err(|_| {
                ModelFailure::new(FailurePhase::Prepare, FailureKind::InvalidRequest)
                    .with_code("invalid_header_name")
            })?;
            let value = reqwest::header::HeaderValue::from_str(value).map_err(|_| {
                ModelFailure::new(FailurePhase::Prepare, FailureKind::InvalidRequest)
                    .with_code("invalid_header_value")
            })?;
            request = request.header(name, value);
        }
        Ok(request)
    }
}
