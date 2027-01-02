use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::OnceLock;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use base64::Engine as _;
use futures_util::future::join_all;
use regex::Regex;
use reqwest::header::{ACCEPT, ACCEPT_LANGUAGE, LOCATION};
use serde_json::{Value, json};

use super::web_fetch::{
    parse_public_url, read_limited_body, resolve_public_addresses, validate_public_url,
};
use super::{ToolHandler, ToolParallelism, ToolRegistry};
use crate::tool::names;

const MAX_QUERY_CHARS: usize = 512;
const DEFAULT_MAX_RESULTS: usize = 10;
const MAX_RESULTS_LIMIT: usize = 30;
const MAX_REDIRECTS: usize = 3;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const TOTAL_TIMEOUT: Duration = Duration::from_secs(25);
const BROWSER_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36";
const TRACKING_PARAMS: [&str; 12] = [
    "utm_source",
    "utm_medium",
    "utm_campaign",
    "utm_term",
    "utm_content",
    "fbclid",
    "gclid",
    "msclkid",
    "spm",
    "rsv_bp",
    "oq",
    "ved",
];

pub(super) fn register(registry: &mut ToolRegistry) {
    registry.register(WebSearchTool);
}

struct WebSearchTool;

#[async_trait]
impl ToolHandler for WebSearchTool {
    fn name(&self) -> &'static str {
        names::TOOL_WEB_SEARCH
    }

    fn description(&self) -> &'static str {
        "Search the public web without an API key and return deduplicated results (title, url, snippet, sources). Engines: bing (Bing China), bing-global (Bing global results through the China entry), so360 (360 Search). Hits returned by several engines rank first. Queries accept plain keywords and engine operators such as site:, filetype:, intitle: and quoted phrases. Results are leads only: open a result with web__fetch to verify its content."
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "query": {
                    "type": "string",
                    "minLength": 1,
                    "maxLength": MAX_QUERY_CHARS,
                    "description": "Search query, including engine operators such as site:, filetype:, intitle: or quoted phrases"
                },
                "engines": {
                    "type": ["array", "null"],
                    "items": {
                        "type": "string",
                        "enum": ["bing", "bing-global", "so360"]
                    },
                    "description": "Engines to query. Null runs every engine"
                },
                "max_results": {
                    "type": ["integer", "null"],
                    "minimum": 1,
                    "maximum": MAX_RESULTS_LIMIT,
                    "description": "Maximum merged results to return. Null defaults to 10, capped at 30"
                }
            },
            "required": ["query", "engines", "max_results"],
            "additionalProperties": false
        })
    }

    fn parallelism(&self) -> ToolParallelism {
        ToolParallelism::Parallel
    }

    async fn execute(&self, args: Value) -> Result<Value> {
        let raw_query = args
            .get("query")
            .and_then(Value::as_str)
            .context("web__search requires string field 'query'")?;
        let query = raw_query.trim();
        if query.is_empty() {
            bail!("web__search query must not be empty");
        }
        if query.chars().count() > MAX_QUERY_CHARS {
            bail!("web__search query exceeds {MAX_QUERY_CHARS} characters");
        }
        let engines = parse_engines(args.get("engines"))?;
        let max_results = parse_max_results(args.get("max_results"))?;
        search(query, &engines, max_results).await
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EngineId {
    Bing,
    BingGlobal,
    So360,
}

impl EngineId {
    const ALL: [EngineId; 3] = [EngineId::Bing, EngineId::BingGlobal, EngineId::So360];

    fn parse(raw: &str) -> Result<Self> {
        match raw {
            "bing" => Ok(Self::Bing),
            "bing-global" => Ok(Self::BingGlobal),
            "so360" => Ok(Self::So360),
            other => bail!(
                "web__search does not know engine '{other}'; expected one of: bing, bing-global, so360"
            ),
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Bing => "bing",
            Self::BingGlobal => "bing-global",
            Self::So360 => "so360",
        }
    }

    fn build_url(self, query: &str) -> Result<reqwest::Url> {
        let base = match self {
            Self::Bing | Self::BingGlobal => "https://cn.bing.com/search",
            Self::So360 => "https://www.so.com/s",
        };
        let mut url = reqwest::Url::parse(base).context("web__search engine URL is invalid")?;
        let encoded = percent_encode(query);
        let query_string = match self {
            Self::Bing => format!("q={encoded}&ensearch=0"),
            Self::BingGlobal => format!("q={encoded}&ensearch=1"),
            Self::So360 => format!("q={encoded}"),
        };
        url.set_query(Some(&query_string));
        parse_public_url(url.as_str())
    }
}

fn parse_engines(value: Option<&Value>) -> Result<Vec<EngineId>> {
    match value {
        None | Some(Value::Null) => Ok(EngineId::ALL.to_vec()),
        Some(Value::Array(items)) => {
            let mut engines = Vec::new();
            for item in items {
                let raw = item
                    .as_str()
                    .context("web__search field 'engines' must contain strings")?;
                let engine = EngineId::parse(raw)?;
                if !engines.contains(&engine) {
                    engines.push(engine);
                }
            }
            if engines.is_empty() {
                bail!("web__search field 'engines' must not be empty");
            }
            Ok(engines)
        }
        Some(_) => bail!("web__search field 'engines' must be an array or null"),
    }
}

fn parse_max_results(value: Option<&Value>) -> Result<usize> {
    match value {
        None | Some(Value::Null) => Ok(DEFAULT_MAX_RESULTS),
        Some(value) => {
            let Some(limit) = value.as_u64() else {
                bail!("web__search field 'max_results' must be an integer or null");
            };
            if limit == 0 || limit as usize > MAX_RESULTS_LIMIT {
                bail!("web__search field 'max_results' must be between 1 and {MAX_RESULTS_LIMIT}");
            }
            Ok(limit as usize)
        }
    }
}

struct Hit {
    title: String,
    url: String,
    snippet: String,
}

struct MergedHit {
    title: String,
    url: String,
    snippet: String,
    sources: Vec<&'static str>,
    best_rank: usize,
    order: usize,
}

async fn search(query: &str, engines: &[EngineId], max_results: usize) -> Result<Value> {
    tokio::time::timeout(TOTAL_TIMEOUT, search_inner(query, engines, max_results))
        .await
        .with_context(|| format!("web__search exceeded the total {TOTAL_TIMEOUT:?} timeout"))?
}

async fn search_inner(query: &str, engines: &[EngineId], max_results: usize) -> Result<Value> {
    let outcomes = join_all(engines.iter().map(|engine| {
        let engine = *engine;
        async move { (engine, search_engine(query, engine).await) }
    }))
    .await;

    let mut reports = Vec::new();
    let mut failures = Vec::new();
    let mut merged: Vec<MergedHit> = Vec::new();
    let mut index_by_url: HashMap<String, usize> = HashMap::new();

    for (engine, outcome) in outcomes {
        match outcome {
            Ok(hits) => {
                reports.push(json!({
                    "engine": engine.as_str(),
                    "ok": true,
                    "results": hits.len(),
                }));
                for (rank, hit) in hits.into_iter().enumerate() {
                    let Some(key) = normalize_result_url(&hit.url) else {
                        continue;
                    };
                    if let Some(existing) = index_by_url.get(&key) {
                        let entry = &mut merged[*existing];
                        if !entry.sources.contains(&engine.as_str()) {
                            entry.sources.push(engine.as_str());
                        }
                        entry.best_rank = entry.best_rank.min(rank);
                        if entry.snippet.is_empty() && !hit.snippet.is_empty() {
                            entry.snippet = hit.snippet;
                        }
                        continue;
                    }
                    index_by_url.insert(key, merged.len());
                    merged.push(MergedHit {
                        title: hit.title,
                        url: hit.url,
                        snippet: hit.snippet,
                        sources: vec![engine.as_str()],
                        best_rank: rank,
                        order: merged.len(),
                    });
                }
            }
            Err(error) => {
                reports.push(json!({
                    "engine": engine.as_str(),
                    "ok": false,
                    "error": format!("{error:#}"),
                }));
                failures.push(format!("{}: {error:#}", engine.as_str()));
            }
        }
    }

    if merged.is_empty() {
        if failures.len() == engines.len() {
            bail!(
                "web__search failed on every engine: {}",
                failures.join("; ")
            );
        }
        bail!("web__search returned no results for the query");
    }

    merged.sort_by(|left, right| {
        right
            .sources
            .len()
            .cmp(&left.sources.len())
            .then(left.best_rank.cmp(&right.best_rank))
            .then(left.order.cmp(&right.order))
    });
    let total = merged.len();
    let results = merged
        .into_iter()
        .take(max_results)
        .map(|hit| {
            json!({
                "title": hit.title,
                "url": hit.url,
                "snippet": hit.snippet,
                "sources": hit.sources,
            })
        })
        .collect::<Vec<_>>();

    Ok(json!({
        "query": query,
        "engines": reports,
        "results": results,
        "total": total,
        "truncated": total > results.len(),
    }))
}

async fn search_engine(query: &str, engine: EngineId) -> Result<Vec<Hit>> {
    let url = engine.build_url(query)?;
    let html = fetch_engine_html(url).await?;
    let hits = match engine {
        EngineId::Bing | EngineId::BingGlobal => parse_bing_results(&html),
        EngineId::So360 => parse_so360_results(&html),
    };
    if hits.is_empty() {
        bail!(
            "{} returned no parsable results (possibly blocked or empty)",
            engine.as_str()
        );
    }
    Ok(hits)
}

async fn fetch_engine_html(mut url: reqwest::Url) -> Result<String> {
    for _ in 0..=MAX_REDIRECTS {
        let host = url
            .host_str()
            .context("web__search URL requires a host")?
            .to_string();
        let port = url
            .port_or_known_default()
            .context("web__search URL has no usable port")?;
        let parsed_ip = host.trim_matches(['[', ']']).parse::<IpAddr>().ok();

        let mut builder = reqwest::Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(REQUEST_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .user_agent(BROWSER_USER_AGENT);
        if parsed_ip.is_none() {
            let addresses = resolve_public_addresses(&host, port).await?;
            builder = builder.resolve_to_addrs(&host, &addresses);
        }
        let client = builder
            .build()
            .context("failed to build web__search HTTP client")?;

        let mut response = client
            .get(url.clone())
            .header(
                ACCEPT,
                "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
            )
            .header(ACCEPT_LANGUAGE, "zh-CN,zh;q=0.9,en;q=0.8")
            .send()
            .await
            .with_context(|| format!("failed to fetch {url}"))?;
        let status = response.status();

        if status.is_redirection() {
            let location = response
                .headers()
                .get(LOCATION)
                .context("web__search redirect response is missing Location header")?
                .to_str()
                .context("web__search redirect Location header is not valid text")?;
            let next = url
                .join(location)
                .context("web__search redirect Location is not a valid URL")?;
            url = validate_public_url(next)?;
            continue;
        }
        if !status.is_success() {
            bail!("web__search received HTTP {status} for {url}");
        }

        let (body, _truncated) = read_limited_body(&mut response).await?;
        return Ok(String::from_utf8_lossy(&body).into_owned());
    }
    bail!("web__search exceeded {MAX_REDIRECTS} redirects");
}

fn split_blocks<'a>(html: &'a str, marker: &str) -> Vec<&'a str> {
    let mut blocks = Vec::new();
    let mut cursor = html;
    while let Some(start) = cursor.find(marker) {
        cursor = &cursor[start..];
        match cursor[1..].find(marker).map(|offset| offset + 1) {
            Some(end) => {
                blocks.push(&cursor[..end]);
                cursor = &cursor[end..];
            }
            None => {
                blocks.push(cursor);
                break;
            }
        }
    }
    blocks
}

fn parse_bing_results(html: &str) -> Vec<Hit> {
    static TITLE: OnceLock<Regex> = OnceLock::new();
    static SNIPPET: OnceLock<Regex> = OnceLock::new();
    let title_re = TITLE.get_or_init(|| {
        Regex::new(r#"(?is)<h2[^>]*>\s*<a[^>]*?href="([^"]+)"[^>]*>(.*?)</a>"#).unwrap()
    });
    let snippet_re = SNIPPET.get_or_init(|| Regex::new(r"(?is)<p[^>]*>(.*?)</p>").unwrap());

    let mut hits = Vec::new();
    for block in split_blocks(html, "<li class=\"b_algo\"") {
        let Some(captures) = title_re.captures(block) else {
            continue;
        };
        let url = unwrap_bing_link(&decode_entities(&captures[1]));
        if !is_web_url(&url) || is_engine_host(&url) {
            continue;
        }
        let title = clean_fragment(&captures[2]);
        if title.is_empty() {
            continue;
        }
        let snippet = block
            .find("</h2>")
            .and_then(|end| snippet_re.captures(&block[end + 5..]))
            .map(|captures| clean_fragment(&captures[1]))
            .unwrap_or_default();
        hits.push(Hit {
            title,
            url,
            snippet,
        });
    }
    hits
}

fn parse_so360_results(html: &str) -> Vec<Hit> {
    static MDURL: OnceLock<Regex> = OnceLock::new();
    static TITLE: OnceLock<Regex> = OnceLock::new();
    static ANCHOR: OnceLock<Regex> = OnceLock::new();
    static DESC: OnceLock<Regex> = OnceLock::new();
    static SUMMARY: OnceLock<Regex> = OnceLock::new();
    let mdurl_re = MDURL.get_or_init(|| Regex::new(r#"(?s)data-mdurl="([^"]+)""#).unwrap());
    let title_re = TITLE.get_or_init(|| Regex::new(r"(?is)<h3[^>]*>(.*?)</h3>").unwrap());
    let anchor_re = ANCHOR.get_or_init(|| Regex::new(r"(?is)<a[^>]*>(.*?)</a>").unwrap());
    let desc_re = DESC.get_or_init(|| {
        Regex::new(r#"(?is)<p[^>]*class="[^"]*res-desc[^"]*"[^>]*>(.*?)</p>"#).unwrap()
    });
    let summary_re = SUMMARY.get_or_init(|| {
        Regex::new(r#"(?is)<span[^>]*class="[^"]*res-list-summary[^"]*"[^>]*>(.*?)</span>"#)
            .unwrap()
    });

    let mut hits = Vec::new();
    for block in split_blocks(html, "<li class=\"res-list\"") {
        let Some(url) = mdurl_re.captures(block).map(|c| decode_entities(&c[1])) else {
            continue;
        };
        if !is_web_url(&url) || is_engine_host(&url) {
            continue;
        }
        let Some(title_html) = title_re.captures(block) else {
            continue;
        };
        let Some(title_capture) = anchor_re.captures(&title_html[1]) else {
            continue;
        };
        let title = clean_fragment(&title_capture[1]);
        if title.is_empty() {
            continue;
        }
        let snippet = so360_snippet(block, desc_re, summary_re);
        hits.push(Hit {
            title,
            url,
            snippet,
        });
    }
    hits
}

fn so360_snippet(block: &str, desc_re: &Regex, summary_re: &Regex) -> String {
    let candidates = [desc_re.captures(block), summary_re.captures(block)];
    let earliest = candidates
        .iter()
        .flatten()
        .min_by_key(|captures| captures.get(0).map_or(usize::MAX, |m| m.start()));
    earliest
        .map(|captures| clean_fragment(&captures[1]))
        .unwrap_or_default()
}

fn is_web_url(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://")
}

fn is_engine_host(url: &str) -> bool {
    let Ok(parsed) = reqwest::Url::parse(url) else {
        return false;
    };
    let Some(host) = parsed.host_str() else {
        return false;
    };
    let host = host.to_ascii_lowercase();
    ["bing.com", "bing.net", "so.com", "360.cn"]
        .iter()
        .any(|domain| host == *domain || host.ends_with(&format!(".{domain}")))
}

fn unwrap_bing_link(href: &str) -> String {
    let normalized = if href.starts_with('/') {
        format!("https://www.bing.com{href}")
    } else {
        href.to_string()
    };
    let Ok(url) = reqwest::Url::parse(&normalized) else {
        return href.to_string();
    };
    let is_wrapper = url
        .host_str()
        .is_some_and(|host| host.ends_with("bing.com"))
        && url.path().starts_with("/ck/a");
    if !is_wrapper {
        return href.to_string();
    }
    let Some(encoded) = url
        .query_pairs()
        .find(|(key, _)| key == "u")
        .and_then(|(_, value)| value.strip_prefix("a1").map(str::to_string))
    else {
        return href.to_string();
    };
    match base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(encoded.trim_end_matches('=')) {
        Ok(bytes) => String::from_utf8(bytes).unwrap_or_else(|_| href.to_string()),
        Err(_) => href.to_string(),
    }
}

fn clean_fragment(fragment: &str) -> String {
    static TAGS: OnceLock<Regex> = OnceLock::new();
    let tags = TAGS.get_or_init(|| Regex::new(r"(?s)<[^>]*>").unwrap());
    let stripped = tags.replace_all(fragment, " ");
    decode_entities(&stripped)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn decode_entities(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(index) = rest.find('&') {
        output.push_str(&rest[..index]);
        let after = &rest[index..];
        let entity = after
            .find(';')
            .filter(|end| *end <= 10)
            .and_then(|end| decode_entity(&after[1..end]).map(|decoded| (decoded, end)));
        match entity {
            Some((decoded, end)) => {
                output.push_str(&decoded);
                rest = &after[end + 1..];
            }
            None => {
                output.push('&');
                rest = &rest[index + 1..];
            }
        }
    }
    output.push_str(rest);
    output
}

fn decode_entity(entity: &str) -> Option<String> {
    if let Some(hex) = entity
        .strip_prefix("#x")
        .or_else(|| entity.strip_prefix("#X"))
    {
        return u32::from_str_radix(hex, 16)
            .ok()
            .and_then(char::from_u32)
            .map(String::from);
    }
    if let Some(decimal) = entity.strip_prefix('#') {
        return decimal
            .parse::<u32>()
            .ok()
            .and_then(char::from_u32)
            .map(String::from);
    }
    let character = match entity {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" | "ensp" | "emsp" => ' ',
        "middot" => '·',
        "hellip" => '…',
        "mdash" => '—',
        "ndash" => '–',
        "ldquo" => '“',
        "rdquo" => '”',
        "lsquo" => '‘',
        "rsquo" => '’',
        "laquo" => '«',
        "raquo" => '»',
        "copy" => '©',
        "reg" => '®',
        "trade" => '™',
        "bull" => '•',
        "times" => '×',
        "divide" => '÷',
        _ => return None,
    };
    Some(character.to_string())
}

fn normalize_result_url(raw: &str) -> Option<String> {
    let mut url = reqwest::Url::parse(raw).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    url.set_fragment(None);
    if let Some(stripped) = url
        .host_str()
        .and_then(|host| host.strip_prefix("www."))
        .map(str::to_string)
    {
        let _ = url.set_host(Some(&stripped));
    }
    let params = url
        .query_pairs()
        .filter(|(key, _)| !is_tracking_param(key))
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect::<Vec<_>>();
    if params.is_empty() {
        url.set_query(None);
    } else {
        url.query_pairs_mut().clear().extend_pairs(params);
    }
    let trimmed = url.path().trim_end_matches('/').to_string();
    if trimmed.is_empty() {
        url.set_path("/");
    } else if trimmed != url.path() {
        url.set_path(&trimmed);
    }
    Some(url.to_string())
}

fn is_tracking_param(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    key.starts_with("utm_") || TRACKING_PARAMS.contains(&key.as_str())
}

fn percent_encode(input: &str) -> String {
    let mut encoded = String::new();
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

#[cfg(test)]
#[path = "../../tests/internal/tool/web_search/web_search_tests.rs"]
mod tests;
