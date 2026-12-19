//! Every HTTP request the survey makes goes through here: one of a closed list of operations
//! ([`Op`]), paced (one request per `interval`), timed and recorded by its operation and host
//! only. Capability addresses are secrets of the session: never recorded. The state-changing
//! `link_region` operation is available only through its explicit permission gate.

use std::sync::Mutex;
use std::time::{Duration, Instant};

/// What the survey may ask of a grid. The ordinary reads are joined by the explicitly gated
/// link_region operation; login and logout change only the account's presence, as a viewer's do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Op {
    /// GET get_grid_info (XML).
    GridInfo,
    /// GET json_grid_info.
    JsonGridInfo,
    /// GET the login address, to time it.
    LoginPage,
    /// GET /helo/ on the gatekeeper: the services it runs.
    Helo,
    /// GET the grid info again without certificate checks, only after a certificate-verification
    /// failure, to read the certificate.
    TlsInspect,
    /// POST login_to_simulator (XML-RPC), once a run.
    Login,
    /// POST the seed capability: the names of the capabilities wanted.
    Seed,
    /// GET the SimulatorFeatures capability.
    SimulatorFeatures,
    /// POST link_region to a gatekeeper, only with explicit permission (XML-RPC).
    LinkRegion,
    /// POST get_region to a gatekeeper (XML-RPC).
    GetRegion,
}

impl Op {
    pub fn name(self) -> &'static str {
        match self {
            Op::GridInfo => "get_grid_info",
            Op::JsonGridInfo => "json_grid_info",
            Op::LoginPage => "login address",
            Op::Helo => "helo",
            Op::TlsInspect => "certificate",
            Op::Login => "login_to_simulator",
            Op::Seed => "seed capability",
            Op::SimulatorFeatures => "SimulatorFeatures",
            Op::LinkRegion => "link_region",
            Op::GetRegion => "get_region",
        }
    }

    pub fn method(self) -> &'static str {
        match self {
            Op::Login | Op::Seed | Op::LinkRegion | Op::GetRegion => "POST",
            _ => "GET",
        }
    }
}

/// One request, as recorded: never its address's path or query.
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    pub op: Op,
    pub host: String,
    pub status: Option<u16>,
    pub ms: u64,
    pub error: Option<String>,
}

/// A reply.
#[derive(Debug, Clone)]
pub struct Reply {
    pub status: u16,
    pub headers: reqwest::header::HeaderMap,
    pub body: Vec<u8>,
    pub ms: u64,
    /// The server's certificate (DER), on https.
    pub certificate: Option<Vec<u8>>,
}

/// A request error, retaining the one distinction TLS inspection needs: whether certificate
/// verification failed. Other network failures must not cause an insecure retry.
#[derive(Debug, Clone)]
pub struct WireError {
    message: String,
    certificate: bool,
}

impl WireError {
    fn new(message: String, certificate: bool) -> Self {
        Self {
            message,
            certificate,
        }
    }

    pub fn is_certificate_verification(&self) -> bool {
        self.certificate
    }
}

impl std::fmt::Display for WireError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// The largest response body retained by the survey. Chunks are checked before they are appended,
/// so an oversized response is never buffered in full.
const MAX_BODY: usize = 1 << 20;

pub struct Wire {
    http: reqwest::Client,
    /// For [`Op::TlsInspect`] only: certificates are not checked.
    inspect: reqwest::Client,
    interval: Duration,
    last: tokio::sync::Mutex<Option<Instant>>,
    calls: Mutex<Vec<Call>>,
}

/// The host of an address, with its port: what a record keeps of it.
pub fn host(url: &str) -> String {
    reqwest::Url::parse(url)
        .ok()
        .and_then(|u| {
            u.host_str()
                .map(|h| u.port().map_or(h.to_owned(), |p| format!("{h}:{p}")))
        })
        .unwrap_or_default()
}

/// A network error's text, without the address (it may be a capability).
fn error_text(e: &reqwest::Error) -> String {
    use std::error::Error;
    let mut text = if e.is_timeout() {
        "timed out".to_owned()
    } else if e.is_connect() {
        "could not connect".to_owned()
    } else {
        "request failed".to_owned()
    };
    // the innermost cause says why (a certificate, a refused connection)
    let mut source = e.source();
    let mut last = None;
    while let Some(s) = source {
        last = Some(s.to_string());
        source = s.source();
    }
    if let Some(cause) = last {
        text.push_str(": ");
        text.push_str(&cause);
    }
    text
}

/// reqwest does not expose a certificate-verification predicate. Look only for the explicit
/// rustls/native-TLS verification markers in the error chain; a refused connection, DNS failure,
/// timeout, or malformed response is not a reason to disable certificate checks.
fn certificate_verification_text(text: &str) -> bool {
    let text = text.to_ascii_lowercase();
    text.contains("invalid peer certificate")
        || text.contains("certificate verify failed")
        || text.contains("certificate verification failed")
        || text.contains("invalidcertificate")
        || text.contains("certificateerror")
        || text.contains("certexpired")
        || text.contains("certnotvalidforname")
        || text.contains("unknownissuer")
}

fn certificate_verification_error(e: &reqwest::Error) -> bool {
    use std::error::Error;
    let mut source = e.source();
    while let Some(err) = source {
        if certificate_verification_text(&err.to_string()) {
            return true;
        }
        let debug = format!("{err:?}");
        if debug.contains("InvalidCertificate(") || debug.contains("CertificateError(") {
            return true;
        }
        source = err.source();
    }
    false
}

async fn read_body(resp: &mut reqwest::Response) -> Result<Vec<u8>, WireError> {
    if resp
        .content_length()
        .is_some_and(|length| length > MAX_BODY as u64)
    {
        return Err(WireError::new(
            format!("response body exceeds the {MAX_BODY} byte limit"),
            false,
        ));
    }
    let mut body = Vec::new();
    loop {
        let chunk = resp
            .chunk()
            .await
            .map_err(|e| WireError::new(error_text(&e), false))?;
        let Some(chunk) = chunk else {
            return Ok(body);
        };
        if body.len().saturating_add(chunk.len()) > MAX_BODY {
            return Err(WireError::new(
                format!("response body exceeds the {MAX_BODY} byte limit"),
                false,
            ));
        }
        body.extend_from_slice(&chunk);
    }
}

impl Wire {
    pub fn new(user_agent: &str, interval: Duration, timeout: Duration) -> Result<Wire, String> {
        let build = |inspect: bool| {
            reqwest::Client::builder()
                .user_agent(user_agent)
                // Redirects are not followed implicitly: the login exchange handles its allowed
                // redirects through `send`, so each one is paced and recorded. Other operations
                // report a redirect instead of silently changing their request path or host.
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(timeout)
                .timeout(timeout)
                .tls_info(true)
                .tls_danger_accept_invalid_certs(inspect)
                .build()
                .map_err(|e| format!("HTTP client: {e}"))
        };
        Ok(Wire {
            http: build(false)?,
            inspect: build(true)?,
            interval,
            last: tokio::sync::Mutex::new(None),
            calls: Mutex::new(Vec::new()),
        })
    }

    /// Waits until `interval` has passed since the last request: the survey's rate limit.
    pub async fn pace(&self) {
        let mut last = self.last.lock().await;
        if let Some(t) = *last {
            let since = t.elapsed();
            if since < self.interval {
                tokio::time::sleep(self.interval - since).await;
            }
        }
        *last = Some(Instant::now());
    }

    pub fn record(&self, call: Call) {
        self.calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(call);
    }

    /// The requests made so far.
    pub fn calls(&self) -> Vec<Call> {
        self.calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    async fn get_inner(&self, op: Op, url: &str) -> Result<Reply, WireError> {
        if op.method() != "GET" || op == Op::Login {
            return Err(WireError::new(format!("{}: not a GET", op.name()), false));
        }
        let client = if op == Op::TlsInspect {
            &self.inspect
        } else {
            &self.http
        };
        self.send(op, url, client.get(url)).await
    }

    /// A GET, for the operations that are GETs.
    pub async fn get(&self, op: Op, url: &str) -> Result<Reply, String> {
        self.get_inner(op, url).await.map_err(|e| e.to_string())
    }

    /// The detailed form used by the TLS check to distinguish certificate verification from other
    /// network errors.
    pub async fn get_for_tls(&self, op: Op, url: &str) -> Result<Reply, WireError> {
        self.get_inner(op, url).await
    }

    /// A POST, for the operations that are POSTs. Login and link_region have dedicated methods so
    /// their method names and permission gates cannot be changed by a caller.
    pub async fn post(
        &self,
        op: Op,
        url: &str,
        content_type: &str,
        body: Vec<u8>,
    ) -> Result<Reply, String> {
        if op.method() != "POST" || matches!(op, Op::Login | Op::LinkRegion) {
            return Err(format!("{}: not a POST the survey sends here", op.name()));
        }
        let req = self
            .http
            .post(url)
            .header("Content-Type", content_type)
            .header("Accept", content_type)
            .body(body);
        self.send(op, url, req).await.map_err(|e| e.to_string())
    }

    /// The survey's one login operation. The method is fixed here, never taken from a grid reply.
    pub async fn login(&self, url: &str, params: &ferro_llsd::Llsd) -> Result<Reply, String> {
        let body = ferro_client::xmlrpc::build_call("login_to_simulator", params).into_bytes();
        let req = self
            .http
            .post(url)
            .header("Content-Type", "text/xml")
            .header("Accept", "text/xml")
            .body(body);
        self.send(Op::Login, url, req)
            .await
            .map_err(|e| e.to_string())
    }

    /// link_region is deliberately separate from `post`: the default survey cannot reach it.
    pub async fn link_region(
        &self,
        url: &str,
        params: &ferro_llsd::Llsd,
        allowed: bool,
    ) -> Result<Reply, String> {
        if !allowed {
            return Err("link_region: not allowed by the survey".into());
        }
        let body = ferro_client::xmlrpc::build_call("link_region", params).into_bytes();
        let req = self
            .http
            .post(url)
            .header("Content-Type", "text/xml")
            .header("Accept", "text/xml")
            .body(body);
        self.send(Op::LinkRegion, url, req)
            .await
            .map_err(|e| e.to_string())
    }

    async fn send(
        &self,
        op: Op,
        url: &str,
        req: reqwest::RequestBuilder,
    ) -> Result<Reply, WireError> {
        self.pace().await;
        let t = Instant::now();
        let result = async {
            let mut resp = req
                .send()
                .await
                .map_err(|e| WireError::new(error_text(&e), certificate_verification_error(&e)))?;
            let status = resp.status().as_u16();
            let headers = resp.headers().clone();
            let certificate = resp
                .extensions()
                .get::<reqwest::tls::TlsInfo>()
                .and_then(|i| i.peer_certificate())
                .map(<[u8]>::to_vec);
            let body = read_body(&mut resp).await?;
            Ok::<_, WireError>((status, headers, body, certificate))
        }
        .await;
        let ms = t.elapsed().as_millis() as u64;
        match result {
            Ok((status, headers, body, certificate)) => {
                self.record(Call {
                    op,
                    host: host(url),
                    status: Some(status),
                    ms,
                    error: None,
                });
                Ok(Reply {
                    status,
                    headers,
                    body,
                    ms,
                    certificate,
                })
            }
            Err(e) => {
                self.record(Call {
                    op,
                    host: host(url),
                    status: None,
                    ms,
                    error: Some(e.message.clone()),
                });
                Err(e)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_keep_no_path() {
        assert_eq!(
            host("http://127.0.0.1:9000/CAPS/abc-secret/"),
            "127.0.0.1:9000"
        );
        assert_eq!(host("https://grid.example/x?y"), "grid.example");
        assert_eq!(host("not a url"), "");
    }

    #[tokio::test]
    async fn requests_are_paced() {
        let wire =
            Wire::new("test", Duration::from_millis(120), Duration::from_secs(1)).expect("wire");
        let t = Instant::now();
        for _ in 0..4 {
            wire.pace().await;
        }
        assert!(
            t.elapsed() >= Duration::from_millis(350),
            "{:?}",
            t.elapsed()
        );
    }

    #[tokio::test]
    async fn only_the_listed_operations_go_out() {
        let wire = Wire::new("test", Duration::ZERO, Duration::from_secs(1)).expect("wire");
        // a POST op through get, a GET op through post, the login through either: refused
        // before anything is sent
        assert!(wire.get(Op::Seed, "http://127.0.0.1:9/").await.is_err());
        assert!(wire.get(Op::Login, "http://127.0.0.1:9/").await.is_err());
        assert!(
            wire.post(Op::GridInfo, "http://127.0.0.1:9/", "text/xml", Vec::new())
                .await
                .is_err()
        );
        assert!(
            wire.post(Op::Login, "http://127.0.0.1:9/", "text/xml", Vec::new())
                .await
                .is_err()
        );
        assert!(
            wire.post(
                Op::LinkRegion,
                "http://127.0.0.1:9/",
                "text/xml",
                Vec::new()
            )
            .await
            .is_err()
        );
        assert!(
            wire.link_region("http://127.0.0.1:9/", &ferro_llsd::Llsd::Undef, false)
                .await
                .is_err()
        );
        assert!(wire.calls().is_empty());
    }

    #[test]
    fn only_certificate_verification_is_a_tls_retry() {
        assert!(certificate_verification_text(
            "invalid peer certificate: UnknownIssuer"
        ));
        assert!(certificate_verification_text("certificate verify failed"));
        assert!(certificate_verification_text("InvalidCertificate(Expired)"));
        assert!(!certificate_verification_text("connection refused"));
        assert!(!certificate_verification_text("timed out"));
        assert!(!certificate_verification_text("invalid HTTP response"));
    }

    #[tokio::test]
    async fn oversized_bodies_are_rejected_while_streaming() {
        use std::io::{Read, Write};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("listener");
        let addr = listener.local_addr().expect("address");
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("connection");
            stream
                .set_write_timeout(Some(Duration::from_secs(1)))
                .expect("write timeout");
            let mut request = Vec::new();
            let mut buf = [0u8; 1024];
            while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = stream.read(&mut buf).expect("request");
                if n == 0 {
                    break;
                }
                request.extend_from_slice(&buf[..n]);
            }
            let body = vec![b'x'; MAX_BODY + 1];
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(&body);
        });
        let wire = Wire::new("test", Duration::ZERO, Duration::from_secs(2)).expect("wire");
        let error = wire
            .get(Op::GridInfo, &format!("http://{addr}/"))
            .await
            .expect_err("oversized response");
        assert!(error.contains("limit"), "{error}");
        server.join().expect("server thread");
        assert_eq!(wire.calls().len(), 1);
    }
}
