//! Serving the page and one scan to this computer only.

use std::convert::Infallible;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;

use http_body_util::Full;
use hyper::body::Bytes;
use hyper::header::{self, HeaderMap, HeaderValue};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;

use crate::{Error, Result, Scan};

/// Every file of the page, built into the program.
const PAGE: [(&str, &str, &[u8]); 6] = [
    (
        "/",
        "text/html; charset=utf-8",
        include_bytes!("../page/index.html"),
    ),
    (
        "/app.js",
        "text/javascript; charset=utf-8",
        include_bytes!("../page/app.js"),
    ),
    (
        "/app.css",
        "text/css; charset=utf-8",
        include_bytes!("../page/app.css"),
    ),
    (
        "/b612.woff2",
        "font/woff2",
        include_bytes!("../page/b612.woff2"),
    ),
    (
        "/b612-bold.woff2",
        "font/woff2",
        include_bytes!("../page/b612-bold.woff2"),
    ),
    (
        "/licences.txt",
        "text/plain; charset=utf-8",
        include_bytes!("../page/licences.txt"),
    ),
];

/// The page may load only its own files, and no other page may show it in a frame.
const CONTENT_POLICY: &str = "default-src 'none'; script-src 'self'; style-src 'self'; \
    font-src 'self'; img-src 'self' data:; connect-src 'self'; base-uri 'none'; \
    form-action 'none'; frame-ancestors 'none'";

/// A server for one scan, listening on 127.0.0.1.
///
/// Every account on this computer can connect to 127.0.0.1. So all paths start with a
/// random secret, and only somebody who was given the whole address can read the scan.
pub struct Server {
    listener: std::net::TcpListener,
    address: SocketAddr,
    secret: String,
    scan: Arc<Scan>,
}

impl Server {
    /// Start listening. Port 0 takes any free port.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Serve`] if the port cannot be used, and [`Error::Secret`] if there
    /// are no random numbers for the address.
    pub fn bind(scan: Scan, port: u16) -> Result<Self> {
        let mut random = [0; 16];
        getrandom::fill(&mut random).map_err(Error::Secret)?;
        let failed = |source| Error::Serve { port, source };
        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port)).map_err(failed)?;
        listener.set_nonblocking(true).map_err(failed)?;
        Ok(Self {
            address: listener.local_addr().map_err(failed)?,
            listener,
            secret: random.iter().map(|byte| format!("{byte:02x}")).collect(),
            scan: Arc::new(scan),
        })
    }

    /// The address to open in a browser. It holds the secret, so do not pass it to another
    /// program as an argument: other accounts can see those.
    pub fn url(&self) -> String {
        format!("http://{}/{}/", self.address, self.secret)
    }

    /// Answer requests until the program ends.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Serve`] if the server cannot start.
    pub fn run(self) -> Result<()> {
        let port = self.address.port();
        let failed = |source| Error::Serve { port, source };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_io()
            .enable_time()
            .build()
            .map_err(failed)?;
        runtime.block_on(async move {
            let listener = tokio::net::TcpListener::from_std(self.listener).map_err(failed)?;
            let secret: Arc<str> = self.secret.into();
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    // Too many open files, for example. Give it time to pass.
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                    continue;
                };
                let scan = Arc::clone(&self.scan);
                let secret = Arc::clone(&secret);
                tokio::spawn(async move {
                    let service = service_fn(move |request| {
                        let response = with_safe_headers(answer(&scan, &secret, port, &request));
                        async move { Ok::<_, Infallible>(response) }
                    });
                    // An error here means that the browser went away.
                    let _ = http1::Builder::new()
                        .serve_connection(TokioIo::new(stream), service)
                        .await;
                });
            }
        })
    }
}

fn answer<B>(scan: &Scan, secret: &str, port: u16, request: &Request<B>) -> Response<Full<Bytes>> {
    let path = after_secret(request.uri().path(), secret);
    let Some(path) = path.filter(|_| is_local(request.headers(), port)) else {
        return text(
            StatusCode::FORBIDDEN,
            "open the whole address that phineas printed",
        );
    };
    if request.method() != Method::GET {
        return text(StatusCode::METHOD_NOT_ALLOWED, "only GET is supported");
    }
    if path.is_empty() {
        // The page finds its files next to its own address, which must end in a slash.
        let mut response = text(StatusCode::PERMANENT_REDIRECT, "");
        if let Ok(whole) = HeaderValue::from_str(&format!("/{secret}/")) {
            response.headers_mut().insert(header::LOCATION, whole);
        }
        return response;
    }
    if let Some((_, kind, bytes)) = PAGE.iter().find(|(name, ..)| *name == path) {
        return ok(kind, Bytes::from_static(bytes));
    }
    if path == "/data/scan.json" {
        return match scan.description() {
            Ok(json) => ok("application/json", json.into()),
            Err(e) => text(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
        };
    }
    match values(scan, path) {
        Some(Ok(bytes)) => ok("application/octet-stream", bytes.into()),
        Some(Err(e)) => text(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
        None => text(StatusCode::NOT_FOUND, "not found"),
    }
}

/// `/data/values/<frame>/<measure>/<prompt>`
fn values(scan: &Scan, path: &str) -> Option<Result<Vec<u8>>> {
    let mut parts = path.strip_prefix("/data/values/")?.split('/');
    let (frame, measure, prompt) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    scan.values(frame.parse().ok()?, measure, prompt.parse().ok()?)
}

/// What follows `/<secret>` in a path, or `None` if the secret is wrong.
fn after_secret<'a>(path: &'a str, secret: &str) -> Option<&'a str> {
    let given = path.strip_prefix('/')?;
    let end = given.find('/').unwrap_or(given.len());
    let (given, rest) = given.split_at(end);
    // Look at every byte, so that the time taken does not tell how many were right.
    let difference = given
        .bytes()
        .zip(secret.bytes())
        .fold(0, |sum, (a, b)| sum | (a ^ b));
    (given.len() == secret.len() && difference == 0).then_some(rest)
}

/// Another website can point its own name at 127.0.0.1 to read what is served here.
/// Its requests then carry that name, so only the real one is answered.
fn is_local(headers: &HeaderMap, port: u16) -> bool {
    let host = headers.get(header::HOST).and_then(|h| h.to_str().ok());
    host.is_some_and(|host| {
        let (name, given) = match host.split_once(':') {
            Some((name, given)) => (name, given.parse().ok()),
            // Browsers leave out port 80.
            None => (host, Some(80)),
        };
        (name == "127.0.0.1" || name == "localhost") && given == Some(port)
    })
}

fn ok(kind: &'static str, body: Bytes) -> Response<Full<Bytes>> {
    let mut response = Response::new(Full::new(body));
    let kind = HeaderValue::from_static(kind);
    response.headers_mut().insert(header::CONTENT_TYPE, kind);
    response
}

fn text(status: StatusCode, message: &str) -> Response<Full<Bytes>> {
    let mut response = ok("text/plain; charset=utf-8", message.to_owned().into());
    *response.status_mut() = status;
    response
}

fn with_safe_headers(mut response: Response<Full<Bytes>>) -> Response<Full<Bytes>> {
    for (name, value) in [
        (header::CONTENT_SECURITY_POLICY, CONTENT_POLICY),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::REFERRER_POLICY, "no-referrer"),
        // The next scan may be served from the same address.
        (header::CACHE_CONTROL, "no-store"),
        // Keeps other websites from loading the values into their own pages.
        (
            header::HeaderName::from_static("cross-origin-resource-policy"),
            "same-origin",
        ),
    ] {
        response
            .headers_mut()
            .insert(name, HeaderValue::from_static(value));
    }
    response
}
