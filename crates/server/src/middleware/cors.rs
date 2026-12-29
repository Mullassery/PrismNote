use axum::body::Body;
use axum::extract::Request;
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

/// True when `origin` is this server, as named by the request's own `host`.
///
/// PrismNote serves its own page (and the Vite dev server passes on its own
/// Host), so no other origin has any business here: not a website open in
/// another tab, nor another program's page on a different local port.
fn origin_is_ours(origin: &str, host: &str) -> bool {
    match origin.split_once("://") {
        Some(("http" | "https", authority)) => authority.eq_ignore_ascii_case(host),
        _ => false,
    }
}

/// True when a `host[:port]` authority from a Host header names
/// this machine: `localhost`, `127.0.0.1` or `[::1]`, on any port.
fn authority_is_local(host_port: &str) -> bool {
    let host = if let Some(after_bracket) = host_port.strip_prefix('[') {
        match after_bracket.split_once(']') {
            Some((addr, _)) => addr,
            None => return false,
        }
    } else {
        host_port.split(':').next().unwrap_or("")
    };
    host.eq_ignore_ascii_case("localhost") || matches!(host, "127.0.0.1" | "::1")
}

/// A header as text; one that is not readable text matches nothing.
fn text(headers: &HeaderMap, name: HeaderName) -> Option<&str> {
    headers.get(name).map(|v| v.to_str().unwrap_or(""))
}

/// Server-side defence against requests made by other web pages.
///
/// No CORS headers are sent, so browsers never let another origin read a
/// response; this also stops such requests before the handler runs. Browsers
/// attach `Origin` to every cross-origin request that is not a plain GET, and
/// to WebSockets, which CORS does not cover. Notebook output runs in a
/// sandboxed frame, whose origin is `null`, so it is refused as well.
/// Non-browser clients (CLI, tests) send no `Origin` and are unaffected.
pub async fn origin_guard(req: Request<Body>, next: Next) -> Response {
    // DNS rebinding: a website can point its own name at 127.0.0.1, and
    // then its GET requests (which carry no Origin) reach this server as
    // same-origin, so it could read files through /api/fs/read. The browser
    // still sends the website's name as Host, so refuse any Host that is
    // not this machine, on every method.
    let host = text(req.headers(), header::HOST);
    let origin = text(req.headers(), header::ORIGIN);
    if host.is_some_and(|h| !authority_is_local(h)) {
        return (StatusCode::FORBIDDEN, "Unknown Host header").into_response();
    }
    if origin.is_some_and(|o| !origin_is_ours(o, host.unwrap_or(""))) {
        return (StatusCode::FORBIDDEN, "Cross-origin request blocked").into_response();
    }
    next.run(req).await
}

/// The app's own page: only its own script files run, so markup that slips
/// into it cannot. The chart library compiles its expressions, which needs
/// `unsafe-eval`; Google's script is for signing in.
const APP_POLICY: &str = "script-src 'self' 'unsafe-eval' https://accounts.google.com/gsi/; \
     object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'self'";
/// Notebook output: may run scripts, but never as this site.
const OUTPUT_POLICY: &str = "sandbox allow-scripts; frame-ancestors 'self'";
/// The API returns data, not pages.
const API_POLICY: &str = "default-src 'none'; sandbox; frame-ancestors 'none'";

/// Tell the browser what each response may do.
pub async fn security_headers(req: Request<Body>, next: Next) -> Response {
    let policy = match req.uri().path() {
        "/output-frame.html" => OUTPUT_POLICY,
        path if path.starts_with("/api/") => API_POLICY,
        _ => APP_POLICY,
    };
    let mut response = next.run(req).await;
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(policy),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    response
}

/// Configure secure cookie settings
pub struct CookieConfig {
    pub same_site: &'static str, // "Strict" | "Lax" | "None"
    pub http_only: bool,         // Should not be accessible via JavaScript
    pub secure: bool,            // Only send over HTTPS
    pub max_age: u32,            // Seconds
}

impl Default for CookieConfig {
    fn default() -> Self {
        CookieConfig {
            same_site: "Strict",             // Prevent CSRF
            http_only: true,                 // Prevent XSS access to auth tokens
            secure: !cfg!(debug_assertions), // HTTPS in production
            max_age: 3600 * 24 * 7,          // 7 days
        }
    }
}

impl CookieConfig {
    /// Get Set-Cookie header value with secure defaults
    pub fn to_header(&self) -> String {
        let secure_flag = if self.secure { "; Secure" } else { "" };
        format!(
            "SameSite={}; HttpOnly{}; Max-Age={}",
            self.same_site, secure_flag, self.max_age
        )
    }

    /// Production-safe configuration
    pub fn production() -> Self {
        CookieConfig {
            same_site: "Strict",
            http_only: true,
            secure: true,
            max_age: 3600 * 24 * 7,
        }
    }

    /// Development configuration (less restrictive)
    pub fn development() -> Self {
        CookieConfig {
            same_site: "Lax",
            http_only: true,
            secure: false,
            max_age: 3600 * 24,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_this_server_is_our_origin() {
        assert!(origin_is_ours("http://localhost:8000", "localhost:8000"));
        assert!(origin_is_ours("http://[::1]:8000", "[::1]:8000"));
        for bad in [
            "http://localhost:3000",
            "http://127.0.0.1:8000",
            "https://evil.example.com",
            "http://localhost:8000.evil.com",
            "file://localhost:8000",
            "null",
            "",
        ] {
            assert!(!origin_is_ours(bad, "localhost:8000"), "{bad}");
        }
    }

    async fn status_for(host: &str, origin: Option<&str>) -> StatusCode {
        use axum::{routing::get, Router};
        use tower::Service;

        let mut app = Router::new()
            .route("/api/fs/read", get(|| async { "secret" }))
            .layer(axum::middleware::from_fn(origin_guard));
        let mut req = Request::builder()
            .uri("/api/fs/read?path=/etc/passwd")
            .header(header::HOST, host);
        if let Some(origin) = origin {
            req = req.header(header::ORIGIN, origin);
        }
        // Router is always ready, so `call` needs no poll_ready.
        app.call(req.body(Body::empty()).unwrap())
            .await
            .unwrap()
            .status()
    }

    #[tokio::test]
    async fn other_origins_are_refused_on_every_method() {
        let ours = "localhost:8000";
        for bad in ["https://evil.example", "http://localhost:3000", "null"] {
            assert_eq!(status_for(ours, Some(bad)).await, StatusCode::FORBIDDEN);
        }
        let same = status_for(ours, Some("http://localhost:8000")).await;
        assert_eq!(same, StatusCode::OK);
    }

    #[tokio::test]
    async fn only_the_output_frame_may_run_inline_scripts() {
        use axum::Router;
        use tower::Service;

        let mut app = Router::new()
            .fallback(|| async { "" })
            .layer(axum::middleware::from_fn(security_headers));
        for (path, policy) in [
            ("/", APP_POLICY),
            ("/output-frame.html", OUTPUT_POLICY),
            ("/api/fs/read", API_POLICY),
        ] {
            let req = Request::builder().uri(path).body(Body::empty()).unwrap();
            let response = app.call(req).await.unwrap();
            assert_eq!(response.headers()[header::CONTENT_SECURITY_POLICY], policy);
        }
        assert!(!APP_POLICY.contains("unsafe-inline"));
        assert!(!OUTPUT_POLICY.contains("allow-same-origin"));
    }

    #[test]
    fn only_local_host_headers_are_local() {
        for ok in [
            "localhost:8000",
            "LOCALHOST",
            "127.0.0.1:5173",
            "[::1]:8000",
        ] {
            assert!(authority_is_local(ok), "{ok}");
        }
        for bad in [
            "evil.example.com",
            "127.0.0.1.evil.com",
            "localhost.evil.com:80",
            "[::1",
            "",
        ] {
            assert!(!authority_is_local(bad), "{bad}");
        }
    }

    #[tokio::test]
    async fn a_rebound_host_cannot_read_through_get_routes() {
        assert_eq!(
            status_for("rebind.attacker.example:8000", None).await,
            StatusCode::FORBIDDEN
        );
        assert_eq!(status_for("127.0.0.1:8000", None).await, StatusCode::OK);
        assert_eq!(status_for("localhost:5173", None).await, StatusCode::OK);
    }

    #[test]
    fn test_production_cookies() {
        let config = CookieConfig::production();
        assert!(config.secure);
        assert!(config.http_only);
        assert_eq!(config.same_site, "Strict");
    }

    #[test]
    fn test_development_cookies() {
        let config = CookieConfig::development();
        assert!(!config.secure);
        assert!(config.http_only);
        assert_eq!(config.same_site, "Lax");
    }

    #[test]
    fn test_cookie_header() {
        let config = CookieConfig::production();
        let header = config.to_header();
        assert!(header.contains("SameSite=Strict"));
        assert!(header.contains("HttpOnly"));
        assert!(header.contains("Secure"));
    }
}
