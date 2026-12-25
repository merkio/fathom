//! The web app's files and the headers every answer carries.

use axum::extract::Request;
use axum::http::header::{self, HeaderName, HeaderValue};
use axum::http::{Method, StatusCode};
use axum::middleware::Next;
use axum::response::Response;

/// The `Content-Security-Policy` of everything served: only this server's own scripts (and
/// WebAssembly), nothing inline or from elsewhere, no framing. Styles may be inline, because UI
/// libraries create `<style>` elements while running.
pub(crate) const CONTENT_SECURITY_POLICY: &str = "default-src 'self'; \
     script-src 'self' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; \
     img-src 'self' data:; font-src 'self' data:; connect-src 'self'; object-src 'none'; \
     base-uri 'none'; form-action 'self'; frame-ancestors 'none'";

/// Whether a file's name changes with its content, so that it may be cached for good: what Vite
/// puts under `assets/`.
fn is_hashed(path: &str) -> bool {
    path.starts_with("/assets/")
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
pub(crate) async fn headers(request: Request, next: Next) -> Response {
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
        (
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(CONTENT_SECURITY_POLICY),
        ),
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
    fn hashed_names_are_cached_for_good_and_pages_never() {
        let ok = StatusCode::OK;
        for path in [
            "/assets/index-BfK3a9_x.js",
            "/assets/sql_wasm_bg-1a2b3c4d.wasm",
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
