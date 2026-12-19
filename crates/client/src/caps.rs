//! Capabilities: the seed request and the `EventQueueGet` long poll.
//!
//! Port of parts of aurora-net/src/caps.rs (Aurora Viewer, see NOTICE.md); the retry rules are
//! `lleventpoll.cpp`'s. Capability URLs are secrets of the session: never logged.

use ferro_llsd::{Llsd, from_xml, llsd_map, to_xml};
use std::collections::HashMap;
use std::time::Duration;
use tokio::sync::mpsc;

/// The capabilities the bot asks the seed for.
pub const REQUESTED_CAPS: &[&str] = &[
    "EventQueueGet",
    "AgentPreferences",
    "AgentProfile",
    "DispatchRegionInfo",
    "EstateAccess",
    "EstateChangeInfo",
    "ChatSessionRequest",
    "FetchInventory2",
    "FetchInventoryDescendents2",
    "GetDisplayNames",
    "GroupAPIv1",
    "GroupMemberData",
    // AIS v3, as LLViewerRegion asks for them (AISAPI::getCapNames)
    "InventoryAPIv3",
    "InventoryThumbnailUpload",
    "LibraryAPIv3",
    "NewFileAgentInventory",
    "ParcelPropertiesUpdate",
    "ReadOfflineMsgs",
    "RemoteParcelRequest",
    // with it, Tranquillity tells a script's engine in ScriptRunningReply
    "SetScriptEngine",
    "UpdateAvatarAppearance",
    "UpdateNotecardAgentInventory",
    "UpdateScriptAgent",
    "UpdateScriptTask",
    "ViewerAsset",
];

#[derive(Debug, thiserror::Error)]
pub enum CapsError {
    #[error("network error: {0}")]
    Http(String),
    #[error("status {0}")]
    Status(u16),
    /// What came, described by [`unreadable`].
    #[error("malformed LLSD ({0})")]
    Malformed(String),
    #[error("refused: {0}")]
    Refused(String),
}

/// Which grid endpoints this client may contact. OpenSim endpoints are always allowed;
/// Second Life endpoints are allowed only for a Second Life client that is not an OpenSim probe.
#[derive(Clone, Copy)]
pub(crate) struct CapabilityPolicy {
    pub opensim_only: bool,
    pub grid: crate::grid::GridKind,
}

impl CapabilityPolicy {
    pub fn allows(self, url: &str) -> bool {
        match crate::grid::GridKind::from_url(url) {
            crate::grid::GridKind::OpenSim => true,
            crate::grid::GridKind::SecondLife => {
                self.grid == crate::grid::GridKind::SecondLife && !self.opensim_only
            }
            crate::grid::GridKind::Unknown => false,
        }
    }
}

/// Replace complete URL tokens before a response is truncated. Capability URLs are session
/// secrets, including when their scheme uses uppercase letters.
fn redact_urls(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut offset = 0;
    while let Some(relative) = lower[offset..].find("http") {
        let start = offset + relative;
        let after = &lower[start + 4..];
        if !after.starts_with("://") && !after.starts_with("s://") {
            out.push_str(&text[offset..start + 4]);
            offset = start + 4;
            continue;
        }
        out.push_str(&text[offset..start]);
        let tail = &text[start..];
        let end = tail
            .find(|c: char| c == '<' || c == '"' || c == '\'' || c.is_whitespace())
            .unwrap_or(tail.len());
        out.push_str("http…");
        offset = start + end;
    }
    out.push_str(&text[offset..]);
    out
}

/// A reply that is not LLSD, described for the log: its length, why it was refused, and its two
/// ends, with every URL cut to its scheme (capabilities are secrets of the session).
pub fn unreadable(bytes: &[u8], why: &dyn std::fmt::Display) -> String {
    const HEAD: usize = 160;
    const TAIL: usize = 80;
    let text = redact_urls(&String::from_utf8_lossy(bytes));
    let count = text.chars().count();
    let show = |part: &str| part.escape_debug().to_string();
    if count <= HEAD + TAIL {
        format!("{} bytes, {why}: \"{}\"", bytes.len(), show(&text))
    } else {
        let head: String = text.chars().take(HEAD).collect();
        let tail: String = text.chars().skip(count.saturating_sub(TAIL)).collect();
        format!(
            "{} bytes, {why}: \"{}\" … \"{}\"",
            bytes.len(),
            show(&head),
            show(&tail)
        )
    }
}

pub(crate) const MAX_RESPONSE: usize = 16 * 1024 * 1024;

/// Read a response without allowing an unbounded body to exhaust memory.
pub(crate) async fn read_limited(
    mut response: reqwest::Response,
    max: usize,
) -> Result<Vec<u8>, CapsError> {
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| CapsError::Http(e.without_url().to_string()))?
    {
        if body.len().saturating_add(chunk.len()) > max {
            return Err(CapsError::Refused("the response is too large".into()));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

pub async fn post_llsd(http: &reqwest::Client, url: &str, body: &Llsd) -> Result<Llsd, CapsError> {
    let resp = http
        .post(url)
        .header("Content-Type", "application/llsd+xml")
        .header("Accept", "application/llsd+xml")
        .body(to_xml(body))
        .send()
        .await
        .map_err(|e| CapsError::Http(e.without_url().to_string()))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(CapsError::Status(status.as_u16()));
    }
    let bytes = read_limited(resp, MAX_RESPONSE).await?;
    from_xml(&bytes).map_err(|e| CapsError::Malformed(unreadable(&bytes, &e)))
}

/// A POST whose answer is kept as it came: the status and the body, unparsed, for a caller that
/// reads only the status (as the viewer does for some services) and logs what the grid said
/// when it refused. Network errors drop the URL, which is a capability.
pub async fn post_llsd_raw(
    http: &reqwest::Client,
    url: &str,
    body: &Llsd,
) -> Result<(u16, Vec<u8>), CapsError> {
    let resp = http
        .post(url)
        .header("Content-Type", "application/llsd+xml")
        .header("Accept", "application/llsd+xml")
        .body(to_xml(body))
        .send()
        .await
        .map_err(|e| CapsError::Http(e.without_url().to_string()))?;
    let status = resp.status().as_u16();
    let bytes = read_limited(resp, MAX_RESPONSE).await?;
    Ok((status, bytes))
}

/// The start of a reply body for a log line: text only, whitespace folded, at most `max`
/// characters.
pub fn body_snippet(body: &[u8], max: usize) -> String {
    let text = String::from_utf8_lossy(body);
    let folded: String = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|c| !c.is_control())
        .collect();
    let folded = redact_urls(&folded);
    if folded.chars().count() > max {
        format!("{}…", folded.chars().take(max).collect::<String>())
    } else {
        folded
    }
}

pub async fn get_llsd(http: &reqwest::Client, url: &str) -> Result<Llsd, CapsError> {
    let resp = http
        .get(url)
        .header("Accept", "application/llsd+xml")
        .send()
        .await
        .map_err(|e| CapsError::Http(e.without_url().to_string()))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(CapsError::Status(status.as_u16()));
    }
    let bytes = read_limited(resp, MAX_RESPONSE).await?;
    from_xml(&bytes).map_err(|e| CapsError::Malformed(unreadable(&bytes, &e)))
}

/// Ask the seed for the capabilities, a few times (the region may not be ready at once).
pub async fn resolve_seed(
    http: &reqwest::Client,
    seed: &str,
    policy: CapabilityPolicy,
) -> Result<HashMap<String, String>, CapsError> {
    if !policy.allows(seed) {
        return Err(CapsError::Refused(
            "the seed capability is not allowed on this grid".into(),
        ));
    }
    let req = Llsd::Array(REQUESTED_CAPS.iter().map(|s| Llsd::from(*s)).collect());
    let mut last_err = CapsError::Status(0);
    for attempt in 1..=5u32 {
        let reply = match tokio::time::timeout(Duration::from_secs(30), post_llsd(http, seed, &req))
            .await
        {
            Ok(reply) => reply,
            Err(_) => Err(CapsError::Http("no reply in 30 s".into())),
        };
        match reply {
            Ok(v) => match v.as_map() {
                Some(m) => {
                    let mut allowed = HashMap::new();
                    for (name, value) in m {
                        let url = value.to_string_value();
                        if url.is_empty() {
                            continue;
                        }
                        if !policy.allows(&url) {
                            return Err(CapsError::Refused(format!(
                                "capability {name} is not allowed on this grid"
                            )));
                        }
                        allowed.insert(name.clone(), url);
                    }
                    return Ok(allowed);
                }
                None => last_err = CapsError::Malformed("the reply is not a map".into()),
            },
            Err(e) => last_err = e,
        }
        log::warn!("seed capability: {last_err} (attempt {attempt} of 5)");
        tokio::time::sleep(Duration::from_secs(u64::from(attempt) * 2)).await;
    }
    Err(last_err)
}

/// One event from the region's event queue.
#[derive(Debug, Clone)]
pub struct EqEvent {
    pub message: String,
    pub body: Llsd,
}

#[derive(Debug)]
pub enum EqMessage {
    /// The region's capabilities, from its seed (URLs: secrets of the session, never logged).
    Caps(HashMap<String, String>),
    Event(EqEvent),
    /// The queue failed too many times in a row.
    Lost,
}

const ERROR_RETRY: Duration = Duration::from_secs(1);
const ERROR_RETRY_INC: Duration = Duration::from_secs(3);
/// Fast failures in a row before the queue is lost (lleventpoll.cpp's MAX_EVENT_POLL_HTTP_ERRORS,
/// Aurora's event queue): the default of [`crate::Timeouts::event_queue_errors`].
pub const MAX_ERRORS: u32 = 15;
/// The region holds a poll at least this long when it has nothing to send.
const MIN_HELD: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PollEnd {
    Reply,
    Status(u16),
    Timeout,
    Transport,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Next {
    Again,
    Wait(Duration),
    Closed,
    GiveUp,
}

/// What follows a poll: a held poll that ended without events is normal, a fast failure backs off
/// like lleventpoll.cpp (1 s + 3 s per error, giving up after `max_errors` in a row: 15 there).
fn after_poll(end: PollEnd, held: Duration, errors: &mut u32, max_errors: u32) -> Next {
    let no_event = match end {
        PollEnd::Reply => true,
        PollEnd::Status(404 | 410) => return Next::Closed,
        PollEnd::Status(499 | 500 | 502 | 503 | 504) | PollEnd::Timeout | PollEnd::Transport => {
            held >= MIN_HELD
        }
        PollEnd::Status(_) => false,
    };
    if no_event {
        *errors = 0;
        return Next::Again;
    }
    if *errors >= max_errors {
        return Next::GiveUp;
    }
    let wait = ERROR_RETRY + ERROR_RETRY_INC * *errors;
    *errors += 1;
    Next::Wait(wait)
}

/// Long-poll `EventQueueGet` until the receiver is dropped, the region closes the queue or too
/// many polls in a row fail (`max_errors`, see [`after_poll`]).
pub async fn event_queue_loop(
    http: reqwest::Client,
    url: String,
    tx: mpsc::UnboundedSender<EqMessage>,
    max_errors: u32,
) {
    let mut ack = Llsd::Undef;
    let mut errors = 0u32;
    loop {
        if tx.is_closed() {
            return;
        }
        let body = llsd_map! { "ack" => ack.clone(), "done" => false };
        let started = std::time::Instant::now();
        let fut = http
            .post(&url)
            .header("Content-Type", "application/llsd+xml")
            .header("Accept", "application/llsd+xml")
            .timeout(Duration::from_secs(75))
            .body(to_xml(&body))
            .send();
        let (end, why) = match fut.await {
            Ok(resp) => match resp.status().as_u16() {
                200 => match read_limited(resp, MAX_RESPONSE).await {
                    Ok(bytes) => {
                        match from_xml(&bytes) {
                            // a reply without an id keeps the previous ack
                            Ok(v) if !v["id"].is_undef() => {
                                ack = v["id"].clone();
                                for ev in v["events"].as_array() {
                                    let e = EqEvent {
                                        message: ev["message"].as_str().to_owned(),
                                        body: ev["body"].clone(),
                                    };
                                    if tx.send(EqMessage::Event(e)).is_err() {
                                        return;
                                    }
                                }
                            }
                            Ok(_) => log::warn!("event queue: reply without an id"),
                            Err(e) => log::warn!(
                                "event queue: malformed LLSD ({}), its events are lost",
                                unreadable(&bytes, &e)
                            ),
                        }
                        (PollEnd::Reply, String::new())
                    }
                    Err(e) => (PollEnd::Transport, e.to_string()),
                },
                status => (PollEnd::Status(status), format!("status {status}")),
            },
            Err(e) if e.is_timeout() => (PollEnd::Timeout, String::new()),
            Err(e) => (PollEnd::Transport, e.without_url().to_string()),
        };
        let held = started.elapsed();
        match after_poll(end, held, &mut errors, max_errors) {
            Next::Again => {}
            Next::Closed => {
                log::info!("event queue closed ({why})");
                return;
            }
            Next::Wait(wait) => {
                log::warn!(
                    "event queue: {why} after {:.1} s, error {errors} of {max_errors} in a row, next poll in {} s",
                    held.as_secs_f32(),
                    wait.as_secs()
                );
                tokio::time::sleep(wait).await;
            }
            Next::GiveUp => {
                log::warn!("event queue: {why}, giving up after {max_errors} errors in a row");
                let _ = tx.send(EqMessage::Lost);
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::body_snippet;

    #[test]
    fn a_body_snippet_folds_whitespace_drops_controls_and_stops_at_max() {
        let body = b"<llsd>\n  <map><key>error</key>\t<string>no power</string></map>\r\n</llsd>";
        assert_eq!(
            body_snippet(body, 200),
            "<llsd> <map><key>error</key> <string>no power</string></map> </llsd>"
        );
        assert_eq!(body_snippet(b"abcdef", 3), "abc\u{2026}");
        assert_eq!(body_snippet(b"", 10), "");
        assert_eq!(body_snippet(&[0xff, b'o', b'k'], 10), "\u{fffd}ok");
    }

    use super::*;

    #[test]
    fn capability_policy_is_fail_closed() {
        let open = CapabilityPolicy {
            opensim_only: false,
            grid: crate::grid::GridKind::OpenSim,
        };
        assert!(open.allows("http://127.0.0.1:9000/CAPS/test"));
        assert!(!open.allows("https://login.agni.lindenlab.com/cap/test"));
        assert!(!open.allows("not an address"));
        let second_life = CapabilityPolicy {
            opensim_only: false,
            grid: crate::grid::GridKind::SecondLife,
        };
        assert!(second_life.allows("https://login.agni.lindenlab.com/cap/test"));
        let probe = CapabilityPolicy {
            opensim_only: true,
            grid: crate::grid::GridKind::SecondLife,
        };
        assert!(!probe.allows("https://login.agni.lindenlab.com/cap/test"));
    }

    #[test]
    fn an_unreadable_reply_is_described_without_its_urls() {
        let body = b"<llsd><map><key>SeedCapability</key><string>http://127.0.0.1:9500/CAPS/secret0000/</string><key>id</key><int";
        let d = unreadable(body, &"xml: unexpected end");
        assert!(
            d.starts_with(&format!("{} bytes, xml: unexpected end: ", body.len())),
            "{d}"
        );
        assert!(d.contains("<string>http…</string>"), "{d}");
        assert!(!d.contains("secret"), "{d}");
        assert!(d.ends_with("<int\""), "{d}");
    }

    #[test]
    fn urls_are_redacted_before_truncation() {
        let body = format!(
            "{}HTTP://example.com/CAPS/secret{}",
            "x".repeat(170),
            "y".repeat(100)
        )
        .into_bytes();
        let d = unreadable(&body, &"xml: junk");
        assert!(!d.contains("secret"), "{d}");
        assert!(!d.contains("example.com"), "{d}");
        assert!(d.contains("http…"), "{d}");
        assert_eq!(
            body_snippet(b"HTTP://example.com/CAPS/secret", 200),
            "http…"
        );
    }

    #[test]
    fn a_long_unreadable_reply_shows_its_two_ends() {
        let mut body = b"HTTP/1.1 200 OK".to_vec();
        body.extend(std::iter::repeat_n(b'x', 1000));
        body.extend(b"</llsd>\0");
        let d = unreadable(&body, &"xml: junk after the document");
        assert!(d.contains("\"HTTP/1.1 200 OKxxx"), "{d}");
        assert!(d.contains(" … "), "{d}");
        assert!(d.ends_with("</llsd>\\0\""), "{d}");
        assert!(d.len() < 400, "{d}");
    }

    const HELD: Duration = Duration::from_secs(30);
    const FAST: Duration = Duration::from_millis(200);

    #[test]
    fn a_quiet_region_never_stops_the_event_queue() {
        let mut errors = 0;
        for _ in 0..100 {
            for end in [
                PollEnd::Transport,
                PollEnd::Status(502),
                PollEnd::Timeout,
                PollEnd::Status(499),
            ] {
                assert_eq!(after_poll(end, HELD, &mut errors, MAX_ERRORS), Next::Again);
            }
        }
        assert_eq!(errors, 0);
    }

    #[test]
    fn fast_failures_back_off_then_give_up() {
        let mut errors = 0;
        for n in 0..MAX_ERRORS {
            assert_eq!(
                after_poll(PollEnd::Status(503), FAST, &mut errors, MAX_ERRORS),
                Next::Wait(Duration::from_secs(1 + 3 * u64::from(n)))
            );
        }
        assert_eq!(
            after_poll(PollEnd::Transport, FAST, &mut errors, MAX_ERRORS),
            Next::GiveUp
        );
    }

    #[test]
    fn fewer_errors_give_up_sooner() {
        let mut errors = 0;
        assert_eq!(
            after_poll(PollEnd::Status(503), FAST, &mut errors, 1),
            Next::Wait(Duration::from_secs(1))
        );
        assert_eq!(
            after_poll(PollEnd::Status(503), FAST, &mut errors, 1),
            Next::GiveUp
        );
    }

    #[test]
    fn a_missing_queue_is_closed_at_once() {
        let mut errors = 0;
        assert_eq!(
            after_poll(PollEnd::Status(404), HELD, &mut errors, MAX_ERRORS),
            Next::Closed
        );
    }
}
