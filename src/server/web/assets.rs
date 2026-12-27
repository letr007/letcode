use axum::body::Body;
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};

#[cfg(letcode_embedded_web)]
include!(concat!(env!("OUT_DIR"), "/embedded_web_assets.rs"));

#[cfg(not(letcode_embedded_web))]
struct EmbeddedAsset {
    path: &'static str,
    content_type: &'static str,
    raw: Option<&'static [u8]>,
    br: Option<&'static [u8]>,
    gz: Option<&'static [u8]>,
}

#[cfg(not(letcode_embedded_web))]
const EMBEDDED_ASSETS: &[EmbeddedAsset] = &[];

pub(crate) fn has_embedded_assets() -> bool {
    !EMBEDDED_ASSETS.is_empty()
}

pub(crate) async fn serve_web_asset(uri: Uri, headers: HeaderMap) -> Response {
    if EMBEDDED_ASSETS.is_empty() {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            [(
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/plain; charset=utf-8"),
            )],
            "Embedded Web UI is not built. Run `pnpm --dir web build` and rebuild letcode.",
        )
            .into_response();
    }

    let raw_path = uri.path().trim_start_matches('/');
    let requested = if raw_path.is_empty() {
        "index.html"
    } else {
        raw_path
    };

    let asset = find_asset(requested).or_else(|| {
        if !requested.contains('.') {
            find_asset("index.html")
        } else {
            None
        }
    });

    let Some(asset) = asset else {
        return StatusCode::NOT_FOUND.into_response();
    };

    let accept_encoding = headers
        .get(header::ACCEPT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let (body_bytes, encoding) = if accept_encoding.contains("br")
        && let Some(br) = asset.br
    {
        (br, Some("br"))
    } else if accept_encoding.contains("gzip")
        && let Some(gz) = asset.gz
    {
        (gz, Some("gzip"))
    } else if let Some(raw) = asset.raw {
        (raw, None)
    } else if let Some(gz) = asset.gz {
        (gz, Some("gzip"))
    } else if let Some(br) = asset.br {
        (br, Some("br"))
    } else {
        return StatusCode::NOT_FOUND.into_response();
    };

    let cache_control = if asset.path.starts_with("assets/") {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };

    let mut response = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, asset.content_type)
        .header(header::CACHE_CONTROL, cache_control)
        .header(header::VARY, "Accept-Encoding");
    if let Some(encoding) = encoding {
        response = response.header(header::CONTENT_ENCODING, encoding);
    }
    response
        .body(Body::from(body_bytes))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

fn find_asset(path: &str) -> Option<&'static EmbeddedAsset> {
    EMBEDDED_ASSETS.iter().find(|asset| asset.path == path)
}
