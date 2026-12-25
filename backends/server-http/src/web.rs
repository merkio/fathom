//! The web app's files and the headers every answer carries.

use std::path::Path;
use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::header::{self, HeaderName, HeaderValue};
use axum::http::{Method, StatusCode};
use axum::middleware::Next;
use axum::response::Response;
use domain::wire::base64;
use sha2::{Digest, Sha256};

/// The `Content-Security-Policy` of everything served: only this server's own scripts (and
/// WebAssembly), nothing from elsewhere, no framing. Inline scripts that are part of
/// `index.html` as built (a bundler's loader) are allowed by their hashes. Styles may be
/// inline, because UI libraries create `<style>` elements while running.
pub(crate) fn content_security_policy(static_dir: Option<&Path>) -> HeaderValue {
    let hashes: String = static_dir
        .and_then(|dir| std::fs::read_to_string(dir.join("index.html")).ok())
        .map(|html| {
            inline_scripts(&html)
                .iter()
                .map(|script| {
                    // Browsers hash what they parsed, where line ends are `\n`.
                    let script = script.replace("\r\n", "\n");
                    format!(" 'sha256-{}'", base64::encode(&Sha256::digest(script)))
                })
                .collect()
        })
        .unwrap_or_default();
    let policy = format!(
        "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'{hashes}; \
         style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self' data:; \
         connect-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'; \
         frame-ancestors 'none'"
    );
    HeaderValue::from_str(&policy)
        .unwrap_or_else(|_| HeaderValue::from_static("default-src 'none'"))
}

/// The contents of the `<script>` elements that have no `src`.
fn inline_scripts(html: &str) -> Vec<&str> {
    // ASCII lower-casing keeps every byte where it was.
    let lower = html.to_ascii_lowercase();
    let mut scripts = Vec::new();
    let mut at = 0;
    while let Some(start) = lower[at..].find("<script").map(|i| at + i) {
        let Some(open) = lower[start..].find('>').map(|i| start + i) else {
            break;
        };
        let Some(end) = lower[open..].find("</script").map(|i| open + i) else {
            break;
        };
        let attributes = &lower[start + "<script".len()..open];
        let external = attributes
            .split_ascii_whitespace()
            .any(|a| a.starts_with("src="));
        if !external && end > open + 1 {
            scripts.push(&html[open + 1..end]);
        }
        at = end;
    }
    scripts
}

/// Whether a file's name changes with its content, so that it may be cached for good: what Vite
/// puts under `assets/`, and names with the 16 hex digits Trunk adds.
fn is_hashed(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or_default();
    path.starts_with("/assets/")
        || name
            .split(['-', '_', '.'])
            .any(|part| part.len() == 16 && part.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn cache_control(
    path: &str,
    status: StatusCode,
    content_type: Option<&HeaderValue>,
) -> &'static str {
    let found = status.is_success() || status == StatusCode::NOT_MODIFIED;
    let html = path == "/"
        || path.ends_with(".html")
        || content_type.is_some_and(|t| t.as_bytes().starts_with(b"text/html"));
    if !found || html {
        "no-store"
    } else if is_hashed(path) {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    }
}

/// Adds the headers to every answer.
pub(crate) async fn headers(
    State(policy): State<Arc<HeaderValue>>,
    request: Request,
    next: Next,
) -> Response {
    let path = request.uri().path().to_owned();
    let read = matches!(*request.method(), Method::GET | Method::HEAD);
    let mut response = next.run(request).await;
    let status = response.status();
    if status == StatusCode::SWITCHING_PROTOCOLS {
        return response;
    }
    let cache = if read && !matches!(path.as_str(), "/ws" | "/healthz") {
        cache_control(&path, status, response.headers().get(header::CONTENT_TYPE))
    } else {
        "no-store"
    };
    let headers = response.headers_mut();
    let fixed: [(HeaderName, HeaderValue); 5] = [
        (header::CACHE_CONTROL, HeaderValue::from_static(cache)),
        (header::CONTENT_SECURITY_POLICY, (*policy).clone()),
        (
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        ),
        (header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY")),
        (
            header::REFERRER_POLICY,
            HeaderValue::from_static("no-referrer"),
        ),
    ];
    for (name, value) in fixed {
        headers.insert(name, value);
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_inline_scripts_are_hashed() {
        let html = r#"<head><SCRIPT type="module">a();
</SCRIPT><script src="/x.js"></script><script
 type="module"  src="y.js"></script><script data-x>é()</script><script></script>"#;
        assert_eq!(inline_scripts(html), ["a();\n", "é()"]);
        assert!(inline_scripts("<script>unclosed").is_empty());
    }

    #[test]
    fn hashed_names_are_cached_for_good_and_pages_never() {
        let ok = StatusCode::OK;
        for path in [
            "/assets/index-BfK3a9_x.js",
            "/fathom-web-1a2b3c4d5e6f7a8b.js",
            "/fathom-web-1a2b3c4d5e6f7a8b_bg.wasm",
        ] {
            assert!(
                cache_control(path, ok, None).contains("immutable"),
                "{path}"
            );
        }
        for path in ["/app.js", "/favicon.ico", "/my-component.js"] {
            assert_eq!(cache_control(path, ok, None), "no-cache", "{path}");
        }
        for path in ["/", "/index.html", "/assets/page.html"] {
            assert_eq!(cache_control(path, ok, None), "no-store", "{path}");
        }
        let missing = StatusCode::NOT_FOUND;
        assert_eq!(cache_control("/assets/a.js", missing, None), "no-store");
    }
}
