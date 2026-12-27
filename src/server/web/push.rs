use std::fs::{self, OpenOptions};
use std::io::Write;
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, bail};
use axum::http::Uri;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};
use tracing::warn;
use web_push_native::jwt_simple::algorithms::{ECDSAP256PublicKeyLike, ES256KeyPair};
use web_push_native::{Auth, WebPushBuilder, p256};

const PUSH_STORE_FILE: &str = "web_push.json";
const PUSH_TIMEOUT: Duration = Duration::from_secs(8);
const VAPID_SUBJECT: &str = "mailto:letcode@localhost";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct StoredPushSubscription {
    pub endpoint: String,
    pub p256dh: String,
    pub auth: String,
    pub created_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedPushStore {
    vapid_private_key_b64url: String,
    vapid_public_key_b64url: String,
    #[serde(default)]
    subscriptions: Vec<StoredPushSubscription>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct PushNotificationPayload {
    pub kind: String,
    pub title: String,
    pub body: String,
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    pub url: String,
}

pub(crate) struct PushManager {
    enabled: bool,
    idle_delay: Duration,
    store_path: Option<PathBuf>,
    relay: Option<RelayTarget>,
    client: reqwest::Client,
    state: Mutex<PushState>,
}

struct RelayTarget {
    callback_url: String,
    token: String,
    workspace_id: String,
}

struct PushState {
    key_pair: Option<Arc<ES256KeyPair>>,
    public_key_b64url: Option<String>,
    private_key_b64url: Option<String>,
    subscriptions: Vec<StoredPushSubscription>,
}

impl PushManager {
    pub(crate) fn load_or_create(
        config_dir: &std::path::Path,
        enabled: bool,
        idle_delay_secs: u64,
    ) -> Result<Self> {
        let store_path = config_dir.join(PUSH_STORE_FILE);
        let client = reqwest::Client::builder()
            .timeout(PUSH_TIMEOUT)
            .build()
            .context("failed to build Web Push HTTP client")?;
        if !enabled {
            return Ok(Self {
                enabled: false,
                idle_delay: Duration::from_secs(idle_delay_secs),
                store_path: Some(store_path),
                relay: None,
                client,
                state: Mutex::new(PushState {
                    key_pair: None,
                    public_key_b64url: None,
                    private_key_b64url: None,
                    subscriptions: Vec::new(),
                }),
            });
        }

        let persisted = if store_path.exists() {
            let raw = fs::read_to_string(&store_path)
                .with_context(|| format!("failed to read {}", store_path.display()))?;
            serde_json::from_str::<PersistedPushStore>(&raw)
                .with_context(|| format!("failed to parse {}", store_path.display()))?
        } else {
            let generated = generate_persisted_store();
            write_store_atomic(&store_path, &generated)?;
            generated
        };

        let key_bytes = URL_SAFE_NO_PAD
            .decode(&persisted.vapid_private_key_b64url)
            .context("failed to decode persisted VAPID private key")?;
        let key_pair = ES256KeyPair::from_bytes(&key_bytes)
            .map_err(|error| anyhow!("invalid persisted VAPID private key: {error}"))?;
        let public_key_b64url =
            URL_SAFE_NO_PAD.encode(key_pair.public_key().public_key().to_bytes_uncompressed());

        Ok(Self {
            enabled: true,
            idle_delay: Duration::from_secs(idle_delay_secs),
            store_path: Some(store_path),
            relay: None,
            client,
            state: Mutex::new(PushState {
                key_pair: Some(Arc::new(key_pair)),
                public_key_b64url: Some(public_key_b64url),
                private_key_b64url: Some(persisted.vapid_private_key_b64url),
                subscriptions: persisted.subscriptions,
            }),
        })
    }

    pub(crate) fn relay(
        callback_url: String,
        token: String,
        workspace_id: String,
        idle_delay_secs: u64,
    ) -> Result<Self> {
        let parsed = reqwest::Url::parse(&callback_url)
            .with_context(|| format!("invalid push relay callback URL: {callback_url}"))?;
        if !matches!(parsed.scheme(), "http" | "https") {
            bail!("push relay callback URL must use http:// or https://");
        }
        if token.trim().is_empty() {
            bail!("push relay token must not be empty");
        }
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(PUSH_TIMEOUT)
            .build()
            .context("failed to build Web Push HTTP client")?;
        Ok(Self {
            enabled: true,
            idle_delay: Duration::from_secs(idle_delay_secs),
            store_path: None,
            relay: Some(RelayTarget {
                callback_url,
                token,
                workspace_id,
            }),
            client,
            state: Mutex::new(PushState {
                key_pair: None,
                public_key_b64url: None,
                private_key_b64url: None,
                subscriptions: Vec::new(),
            }),
        })
    }

    pub(crate) fn enabled(&self) -> bool {
        self.enabled
    }

    pub(crate) fn public_key(&self) -> Option<String> {
        self.state
            .lock()
            .expect("push state lock poisoned")
            .public_key_b64url
            .clone()
    }

    pub(crate) fn idle_delay(&self) -> Duration {
        self.idle_delay
    }

    pub(crate) fn subscribe(&self, endpoint: String, p256dh: String, auth: String) -> Result<()> {
        if !self.enabled {
            bail!("web push is disabled");
        }
        validate_subscription_fields(&endpoint, &p256dh, &auth)?;
        let snapshot = {
            let mut state = self.state.lock().expect("push state lock poisoned");
            state.subscriptions.retain(|sub| sub.endpoint != endpoint);
            state.subscriptions.push(StoredPushSubscription {
                endpoint,
                p256dh,
                auth,
                created_at_ms: now_unix_ms(),
            });
            PersistedPushStore {
                vapid_private_key_b64url: state.private_key_b64url.clone().unwrap_or_default(),
                vapid_public_key_b64url: state.public_key_b64url.clone().unwrap_or_default(),
                subscriptions: state.subscriptions.clone(),
            }
        };
        let Some(store_path) = self.store_path.as_ref() else {
            bail!("web push subscriptions are managed by the supervisor");
        };
        write_store_atomic(store_path, &snapshot)
    }

    pub(crate) fn unsubscribe(&self, endpoint: &str) -> Result<bool> {
        let Some(store_path) = self.store_path.as_ref() else {
            return Ok(false);
        };
        let (removed, snapshot) = {
            let mut state = self.state.lock().expect("push state lock poisoned");
            let before = state.subscriptions.len();
            state.subscriptions.retain(|sub| sub.endpoint != endpoint);
            let removed = state.subscriptions.len() != before;
            let snapshot = removed.then(|| PersistedPushStore {
                vapid_private_key_b64url: state.private_key_b64url.clone().unwrap_or_default(),
                vapid_public_key_b64url: state.public_key_b64url.clone().unwrap_or_default(),
                subscriptions: state.subscriptions.clone(),
            });
            (removed, snapshot)
        };
        if let Some(snapshot) = snapshot {
            write_store_atomic(store_path, &snapshot)?;
        }
        Ok(removed)
    }

    pub(crate) async fn send_notification(&self, payload: PushNotificationPayload) {
        if !self.enabled {
            return;
        }
        if let Some(relay) = self.relay.as_ref() {
            self.send_relay(relay, &payload).await;
            return;
        }
        let (key_pair, subscriptions) = {
            let state = self.state.lock().expect("push state lock poisoned");
            let Some(key_pair) = state.key_pair.clone() else {
                return;
            };
            if state.subscriptions.is_empty() {
                return;
            }
            (key_pair, state.subscriptions.clone())
        };

        let Ok(body_json) = serde_json::to_vec(&payload) else {
            return;
        };

        let mut expired_endpoints = Vec::new();
        for sub in subscriptions {
            match send_single(&self.client, &key_pair, &sub, &body_json).await {
                Ok(DeliveryOutcome::Delivered) => {}
                Ok(DeliveryOutcome::Expired) => expired_endpoints.push(sub.endpoint),
                Err(error) => {
                    warn!(endpoint = %sub.endpoint, %error, "web push delivery failed");
                }
            }
        }

        if !expired_endpoints.is_empty() {
            for endpoint in expired_endpoints {
                if let Err(error) = self.unsubscribe(&endpoint) {
                    warn!(endpoint = %endpoint, %error, "failed to prune expired web push subscription");
                }
            }
        }
    }

    async fn send_relay(&self, relay: &RelayTarget, payload: &PushNotificationPayload) {
        let mut payload = payload.clone();
        let session_id = payload.session_id.clone();
        payload.url = append_query_param(&payload.url, "workspace_id", &relay.workspace_id);
        payload.url = append_query_param(&payload.url, "session_id", &session_id);
        let body = match serde_json::to_vec(&payload) {
            Ok(body) => body,
            Err(error) => {
                warn!(%error, "failed to encode push relay payload");
                return;
            }
        };
        let response = self
            .client
            .post(&relay.callback_url)
            .bearer_auth(&relay.token)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(body)
            .send()
            .await;
        match response {
            Ok(response) if response.status().is_success() => {}
            Ok(response) => {
                warn!(status = %response.status(), "push relay delivery failed");
            }
            Err(error) => {
                warn!(%error, "push relay delivery failed");
            }
        }
    }
}

fn append_query_param(url: &str, key: &str, value: &str) -> String {
    let separator = if url.contains('?') { '&' } else { '?' };
    format!("{url}{separator}{key}={}", encode_query_value(value))
}

fn encode_query_value(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(byte as char)
            }
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    encoded
}

enum DeliveryOutcome {
    Delivered,
    Expired,
}

async fn send_single(
    client: &reqwest::Client,
    key_pair: &ES256KeyPair,
    sub: &StoredPushSubscription,
    payload: &[u8],
) -> Result<DeliveryOutcome> {
    let (uri, ua_public, ua_auth) =
        parse_subscription_crypto(&sub.endpoint, &sub.p256dh, &sub.auth)?;
    let http_request = WebPushBuilder::new(uri, ua_public, ua_auth)
        .with_vapid(key_pair, VAPID_SUBJECT)
        .build(payload)
        .map_err(|error| anyhow!("failed to build encrypted web push request: {error}"))?;

    let (parts, body) = http_request.into_parts();
    let method = reqwest::Method::from_bytes(parts.method.as_str().as_bytes())
        .context("invalid push request method")?;
    let mut request = client.request(method, parts.uri.to_string()).body(body);
    for (name, value) in &parts.headers {
        request = request.header(name.as_str(), value.as_bytes());
    }
    request = request.header("TTL", "300");

    let response = request.send().await.context("push HTTP request failed")?;
    let status = response.status();
    if status.is_success() {
        return Ok(DeliveryOutcome::Delivered);
    }
    if status.as_u16() == 404 || status.as_u16() == 410 {
        return Ok(DeliveryOutcome::Expired);
    }
    let body_text = response.text().await.unwrap_or_default();
    bail!("push service returned {status}: {body_text}");
}

fn validate_subscription_fields(endpoint: &str, p256dh: &str, auth: &str) -> Result<()> {
    parse_subscription_crypto(endpoint, p256dh, auth).map(|_| ())
}

fn parse_subscription_crypto(
    endpoint: &str,
    p256dh: &str,
    auth: &str,
) -> Result<(Uri, p256::PublicKey, Auth)> {
    let trimmed = endpoint.trim();
    if !trimmed.starts_with("https://") && !trimmed.starts_with("http://") {
        bail!("subscription endpoint must use http:// or https://");
    }
    let uri = trimmed
        .parse::<Uri>()
        .context("invalid subscription endpoint URI")?;
    let p256dh_bytes = URL_SAFE_NO_PAD
        .decode(p256dh.trim().trim_end_matches('='))
        .context("invalid base64url p256dh key")?;
    let ua_public = p256::PublicKey::from_sec1_bytes(&p256dh_bytes)
        .context("invalid P-256 subscription public key")?;
    let auth_bytes = URL_SAFE_NO_PAD
        .decode(auth.trim().trim_end_matches('='))
        .context("invalid base64url auth secret")?;
    if auth_bytes.len() != 16 {
        bail!("subscription auth secret must be 16 bytes");
    }
    let ua_auth = *Auth::from_slice(&auth_bytes);
    Ok((uri, ua_public, ua_auth))
}

fn generate_persisted_store() -> PersistedPushStore {
    let key_pair = ES256KeyPair::generate();
    let private_b64 = URL_SAFE_NO_PAD.encode(key_pair.to_bytes());
    let public_b64 =
        URL_SAFE_NO_PAD.encode(key_pair.public_key().public_key().to_bytes_uncompressed());
    PersistedPushStore {
        vapid_private_key_b64url: private_b64,
        vapid_public_key_b64url: public_b64,
        subscriptions: Vec::new(),
    }
}

fn write_store_atomic(path: &std::path::Path, store: &PersistedPushStore) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create directory {}", parent.display()))?;
    }
    let tmp_path = path.with_extension("json.tmp");
    let encoded = serde_json::to_vec_pretty(store).context("failed to serialize push store")?;
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    options.mode(0o600);
    let mut file = options
        .open(&tmp_path)
        .with_context(|| format!("failed to create {}", tmp_path.display()))?;
    file.write_all(&encoded)
        .with_context(|| format!("failed to write {}", tmp_path.display()))?;
    file.sync_all()
        .with_context(|| format!("failed to sync {}", tmp_path.display()))?;
    fs::rename(&tmp_path, path).with_context(|| format!("failed to replace {}", path.display()))?;
    Ok(())
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
