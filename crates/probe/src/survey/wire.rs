//! Every HTTP request the survey makes goes through here: one of a closed list of read-only
//! operations ([`Op`]), paced (one request per `interval`), timed and recorded by its operation
//! and host only. Capability addresses are secrets of the session: never recorded.

use std::sync::Mutex;
use std::time::{Duration, Instant};

/// What the survey may ask of a grid. Nothing else can be sent: there is no operation that
/// changes anything on the grid. The login and the logout change the account's presence, as a
/// viewer's do.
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
    /// GET the grid info again, without checking the certificate, only to read it when the
    /// checked request failed.
    TlsInspect,
    /// POST login_to_simulator (XML-RPC), once a run.
    Login,
    /// POST the seed capability: the names of the capabilities wanted.
    Seed,
    /// GET the SimulatorFeatures capability.
    SimulatorFeatures,
    /// POST link_region to a gatekeeper (XML-RPC).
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

pub struct Wire {
    pub http: reqwest::Client,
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

impl Wire {
    pub fn new(user_agent: &str, interval: Duration, timeout: Duration) -> Result<Wire, String> {
        let build = |inspect: bool| {
            reqwest::Client::builder()
                .user_agent(user_agent)
                .redirect(ferro_client::login::redirect_policy())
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

    /// A GET, for the operations that are GETs.
    pub async fn get(&self, op: Op, url: &str) -> Result<Reply, String> {
        if op.method() != "GET" || op == Op::Login {
            return Err(format!("{}: not a GET", op.name()));
        }
        let client = if op == Op::TlsInspect {
            &self.inspect
        } else {
            &self.http
        };
        self.send(op, url, client.get(url)).await
    }

    /// A POST, for the operations that are POSTs (the login has its own path, through the
    /// client's login).
    pub async fn post(
        &self,
        op: Op,
        url: &str,
        content_type: &str,
        body: Vec<u8>,
    ) -> Result<Reply, String> {
        if op.method() != "POST" || op == Op::Login {
            return Err(format!("{}: not a POST the survey sends here", op.name()));
        }
        let req = self
            .http
            .post(url)
            .header("Content-Type", content_type)
            .header("Accept", content_type)
            .body(body);
        self.send(op, url, req).await
    }

    async fn send(&self, op: Op, url: &str, req: reqwest::RequestBuilder) -> Result<Reply, String> {
        self.pace().await;
        let t = Instant::now();
        let result = async {
            let resp = req.send().await.map_err(|e| error_text(&e))?;
            let status = resp.status().as_u16();
            let headers = resp.headers().clone();
            let certificate = resp
                .extensions()
                .get::<reqwest::tls::TlsInfo>()
                .and_then(|i| i.peer_certificate())
                .map(<[u8]>::to_vec);
            // a survey reads small pages: a megabyte is plenty
            let body = resp.bytes().await.map_err(|e| error_text(&e))?;
            let body = body[..body.len().min(1 << 20)].to_vec();
            Ok::<_, String>((status, headers, body, certificate))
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
                    error: Some(e.clone()),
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
        assert!(wire.calls().is_empty());
    }
}
