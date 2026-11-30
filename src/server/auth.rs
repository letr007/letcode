use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use axum::http::{HeaderMap, HeaderValue, header};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use qrcode::{QrCode, render::unicode};
use subtle::ConstantTimeEq;

pub(crate) const SESSION_COOKIE_NAME: &str = "letcode_session";
const PAIR_CODE_TTL: Duration = Duration::from_secs(60);
const SESSION_TTL: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const MAX_ACTIVE_SESSIONS: usize = 64;
const RATE_LIMIT_WINDOW: Duration = Duration::from_secs(60);
const RATE_LIMIT_MAX_FAILURES: usize = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AuthError {
    InvalidCredentials,
    ExpiredOrUsedCode,
    RateLimited,
}

pub(crate) struct AuthManager {
    master_token: String,
    generated: bool,
    cors_origins: Vec<String>,
    pair_codes: Mutex<HashMap<String, Instant>>,
    sessions: Mutex<HashMap<String, Instant>>,
    failures: Mutex<HashMap<IpAddr, VecDeque<Instant>>>,
}

impl AuthManager {
    pub(crate) fn new(token: Option<String>, cors_origins: Vec<String>) -> Result<Self> {
        let (master_token, generated) = match token {
            Some(token) => (token, false),
            None => (random_token(32)?, true),
        };
        Ok(Self {
            master_token,
            generated,
            cors_origins,
            pair_codes: Mutex::new(HashMap::new()),
            sessions: Mutex::new(HashMap::new()),
            failures: Mutex::new(HashMap::new()),
        })
    }

    pub(crate) fn master_token(&self) -> &str {
        &self.master_token
    }

    pub(crate) fn is_generated(&self) -> bool {
        self.generated
    }

    pub(crate) fn issue_pair_code(&self) -> Result<String> {
        self.issue_pair_code_with_ttl(PAIR_CODE_TTL)
    }

    pub(crate) fn issue_pair_code_with_ttl(&self, ttl: Duration) -> Result<String> {
        let code = random_token(24)?;
        let now = Instant::now();
        let mut codes = self.pair_codes.lock().expect("pair_codes lock poisoned");
        codes.retain(|_, expires_at| *expires_at > now);
        codes.insert(code.clone(), now + ttl);
        Ok(code)
    }

    pub(crate) fn exchange_pair_code(&self, code: &str, ip: IpAddr) -> Result<String, AuthError> {
        if self.is_rate_limited(ip) {
            return Err(AuthError::RateLimited);
        }
        let now = Instant::now();
        let valid = {
            let mut codes = self.pair_codes.lock().expect("pair_codes lock poisoned");
            codes.retain(|_, expires_at| *expires_at > now);
            let matched_key = codes
                .keys()
                .find(|candidate| constant_time_str_eq(candidate, code))
                .cloned();
            matched_key.is_some_and(|key| codes.remove(&key).is_some())
        };
        if !valid {
            self.record_failure(ip);
            return Err(AuthError::ExpiredOrUsedCode);
        }
        self.create_session()
            .map_err(|_| AuthError::InvalidCredentials)
    }

    pub(crate) fn login_with_token(&self, token: &str, ip: IpAddr) -> Result<String, AuthError> {
        if self.is_rate_limited(ip) {
            return Err(AuthError::RateLimited);
        }
        if !constant_time_str_eq(&self.master_token, token.trim()) {
            self.record_failure(ip);
            return Err(AuthError::InvalidCredentials);
        }
        self.create_session()
            .map_err(|_| AuthError::InvalidCredentials)
    }

    pub(crate) fn logout(&self, headers: &HeaderMap) {
        if let Some(session_id) = extract_session_cookie(headers) {
            let mut sessions = self.sessions.lock().expect("sessions lock poisoned");
            sessions.remove(&session_id);
        }
    }

    pub(crate) fn is_authorized(&self, headers: &HeaderMap) -> bool {
        if let Some(bearer) = extract_bearer_token(headers)
            && constant_time_str_eq(&self.master_token, bearer)
        {
            return true;
        }
        let Some(cookie_id) = extract_session_cookie(headers) else {
            return false;
        };
        let now = Instant::now();
        let mut sessions = self.sessions.lock().expect("sessions lock poisoned");
        sessions.retain(|_, expires_at| *expires_at > now);
        if let Some(expires_at) = sessions.get_mut(&cookie_id) {
            *expires_at = now + SESSION_TTL;
            return true;
        }
        false
    }

    pub(crate) fn allowed_cors_origin<'a>(&'a self, headers: &HeaderMap) -> Option<&'a str> {
        let origin = headers.get(header::ORIGIN)?.to_str().ok()?;
        let normalized = origin.trim_end_matches('/');
        self.cors_origins
            .iter()
            .find(|allowed| allowed.as_str() == normalized)
            .map(String::as_str)
    }

    pub(crate) fn check_origin_allowed(&self, headers: &HeaderMap) -> bool {
        let Some(origin_raw) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) else {
            return true;
        };
        let origin = origin_raw.trim_end_matches('/');
        if self.cors_origins.iter().any(|allowed| allowed == origin) {
            return true;
        }
        let Some(host) = headers
            .get("x-forwarded-host")
            .or_else(|| headers.get(header::HOST))
            .and_then(|v| v.to_str().ok())
        else {
            return false;
        };
        let origin_host = origin
            .strip_prefix("https://")
            .or_else(|| origin.strip_prefix("http://"))
            .unwrap_or("");
        origin_host.eq_ignore_ascii_case(host.trim())
    }

    fn create_session(&self) -> Result<String> {
        let session_id = random_token(32)?;
        let now = Instant::now();
        let mut sessions = self.sessions.lock().expect("sessions lock poisoned");
        sessions.retain(|_, expires_at| *expires_at > now);
        while sessions.len() >= MAX_ACTIVE_SESSIONS {
            if let Some(oldest_key) = sessions
                .iter()
                .min_by_key(|(_, exp)| **exp)
                .map(|(k, _)| k.clone())
            {
                sessions.remove(&oldest_key);
            } else {
                break;
            }
        }
        sessions.insert(session_id.clone(), now + SESSION_TTL);
        Ok(session_id)
    }

    fn is_rate_limited(&self, ip: IpAddr) -> bool {
        let now = Instant::now();
        let mut failures = self.failures.lock().expect("failures lock poisoned");
        let Some(queue) = failures.get_mut(&ip) else {
            return false;
        };
        while queue
            .front()
            .is_some_and(|at| now.saturating_duration_since(*at) > RATE_LIMIT_WINDOW)
        {
            queue.pop_front();
        }
        queue.len() >= RATE_LIMIT_MAX_FAILURES
    }

    fn record_failure(&self, ip: IpAddr) {
        let now = Instant::now();
        let mut failures = self.failures.lock().expect("failures lock poisoned");
        let queue = failures.entry(ip).or_default();
        while queue
            .front()
            .is_some_and(|at| now.saturating_duration_since(*at) > RATE_LIMIT_WINDOW)
        {
            queue.pop_front();
        }
        queue.push_back(now);
    }
}

pub(crate) fn is_secure_request(headers: &HeaderMap) -> bool {
    if let Some(proto) = headers
        .get("x-forwarded-proto")
        .and_then(|value| value.to_str().ok())
        && proto.eq_ignore_ascii_case("https")
    {
        return true;
    }
    if let Some(forwarded) = headers
        .get(header::FORWARDED)
        .and_then(|value| value.to_str().ok())
        && forwarded.to_ascii_lowercase().contains("proto=https")
    {
        return true;
    }
    false
}

pub(crate) fn build_session_cookie(session_id: &str, secure: bool) -> HeaderValue {
    let mut cookie = format!(
        "{SESSION_COOKIE_NAME}={session_id}; HttpOnly; SameSite=Strict; Path=/; Max-Age={}",
        SESSION_TTL.as_secs()
    );
    if secure {
        cookie.push_str("; Secure");
    }
    HeaderValue::from_str(&cookie).expect("session cookie is valid ASCII")
}

pub(crate) fn build_clear_cookie(secure: bool) -> HeaderValue {
    let mut cookie =
        format!("{SESSION_COOKIE_NAME}=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0");
    if secure {
        cookie.push_str("; Secure");
    }
    HeaderValue::from_str(&cookie).expect("clear cookie is valid ASCII")
}

pub(crate) fn extract_bearer_token(headers: &HeaderMap) -> Option<&str> {
    let raw = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let rest = raw
        .strip_prefix("Bearer ")
        .or_else(|| raw.strip_prefix("bearer "))?;
    let trimmed = rest.trim();
    (!trimmed.is_empty()).then_some(trimmed)
}

pub(crate) fn extract_session_cookie(headers: &HeaderMap) -> Option<String> {
    for value in headers.get_all(header::COOKIE) {
        let Ok(raw) = value.to_str() else {
            continue;
        };
        for pair in raw.split(';') {
            let Some((name, val)) = pair.trim().split_once('=') else {
                continue;
            };
            if name.trim() == SESSION_COOKIE_NAME {
                let val = val.trim();
                if !val.is_empty() {
                    return Some(val.to_string());
                }
            }
        }
    }
    None
}

pub(crate) fn render_qr_terminal(url: &str) -> Result<String> {
    let code = QrCode::new(url.as_bytes()).context("failed to encode QR code")?;
    Ok(code
        .render::<unicode::Dense1x2>()
        .dark_color(unicode::Dense1x2::Light)
        .light_color(unicode::Dense1x2::Dark)
        .quiet_zone(true)
        .build())
}

pub(crate) fn random_token(byte_len: usize) -> Result<String> {
    let mut bytes = vec![0u8; byte_len];
    getrandom::fill(&mut bytes).context("failed to generate random bytes")?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

fn constant_time_str_eq(left: &str, right: &str) -> bool {
    left.as_bytes().ct_eq(right.as_bytes()).into()
}
