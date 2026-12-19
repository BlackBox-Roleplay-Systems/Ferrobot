//! Tier 1: one ordinary login with an account the human holds, what a viewer is told, then the
//! logout. Read-only: the login, the seed capability asked for the viewer's names, the
//! SimulatorFeatures capability read, and on UDP only the messages of a viewer's arrival and
//! logout ([`ALLOWED_UDP`]), plus RequestRegionInfo, which a viewer sends to show the region's
//! details. No AgentUpdate, no appearance, no chat, no inventory, no money: the avatar arrives
//! where the grid puts it, stands, and leaves. The connect sequence is the viewer's
//! (llstartup.cpp), as ferro-client's network task does it, trimmed to what the survey needs.

use super::wire::{Op, Wire};
use ferro_client::circuit::{Circuit, Resend};
use ferro_client::login::{self, LoginOptions, LoginRequest, StartLocation};
use ferro_llsd::{Llsd, Map};
use ferro_msg::msgs::*;
use ferro_msg::{Msg, MsgId, field_str, parse_packet};
use std::collections::{BTreeMap, BTreeSet};
use std::net::{Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};
use tokio::net::UdpSocket;

/// The only UDP messages the survey sends (PacketAck aside, which the circuit sends for what it
/// received). [`Udp::send`] refuses any other.
pub const ALLOWED_UDP: &[&str] = &[
    "UseCircuitCode",
    "CompleteAgentMovement",
    "AgentThrottle",
    "RegionHandshakeReply",
    "CompletePingCheck",
    "RequestRegionInfo",
    "LogoutRequest",
];

/// Bits per second the region may send, per channel (resend, land, wind, cloud, task, texture,
/// asset): the least a region accepts, the survey wants no scene.
const THROTTLES: [f32; 7] = [
    10_000.0, 4_000.0, 1_000.0, 1_000.0, 4_000.0, 4_000.0, 4_000.0,
];

/// RegionHandshakeReply's flags (LLViewerRegion::unpackRegionHandshake): an empty cache.
const CACHE_EMPTY: u32 = 0x2;

/// The account. The password is never printed.
pub struct Credentials {
    pub user: String,
    pub password: String,
}

impl std::fmt::Debug for Credentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Credentials")
            .field("user", &"(set)")
            .field("password", &"(set)")
            .finish()
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Tier1 {
    /// The login reply, or why there was none.
    pub login: Option<Result<LoginFacts, String>>,
    pub login_ms: u64,
    /// Capabilities the seed granted, by name, of those asked.
    pub caps_asked: usize,
    pub caps_granted: BTreeSet<String>,
    /// The seed's answer failed.
    pub caps_error: Option<String>,
    /// The schemes of the granted capabilities' addresses.
    pub cap_schemes: BTreeSet<String>,
    /// What SimulatorFeatures said, as JSON, or why it said nothing.
    pub simulator_features: Option<Result<serde_json::Value, String>>,
    pub region: RegionFacts,
    /// The logout, confirmed by LogoutReply, or why not.
    pub logout: Option<Result<u64, String>>,
    /// What stopped the survey before its end.
    pub stopped: Option<String>,
    /// The UDP messages sent, in order.
    pub udp_sent: Vec<&'static str>,
}

/// What the login reply says about the grid (never about the account or the session).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LoginFacts {
    /// The reply's fields, by name.
    pub keys: BTreeSet<String>,
    /// The grid-wide values among them (service addresses, limits).
    pub values: BTreeMap<String, String>,
    /// How many folders the inventory skeleton and the library's have.
    pub skeleton: usize,
    pub library_skeleton: usize,
    /// The seed capability's scheme.
    pub seed_scheme: String,
}

/// Only the login fields the survey uses. Keeping this separate from the client's full login
/// response avoids retaining account fields that a read-only survey does not need.
#[derive(Clone)]
struct SurveyLogin {
    agent_id: uuid::Uuid,
    session_id: uuid::Uuid,
    sim_ip: Ipv4Addr,
    sim_port: u16,
    circuit_code: u32,
    seed_capability: String,
}

impl std::fmt::Debug for SurveyLogin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SurveyLogin")
            .field("agent_id", &"(set)")
            .field("session_id", &"(set)")
            .field("sim_ip", &"(set)")
            .field("sim_port", &"(set)")
            .field("circuit_code", &"(set)")
            .field("seed_capability", &"(set)")
            .finish()
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct RegionFacts {
    pub handshake: Option<Handshake>,
    /// AgentMovementComplete's ChannelVersion: the simulator's version.
    pub version: Option<String>,
    /// How long from CompleteAgentMovement to AgentMovementComplete.
    pub arrival_ms: Option<u64>,
    pub region_info: Option<RegionInfoFacts>,
    /// The region ended the session (KickUser, DisableSimulator), with why.
    pub ended: Option<String>,
    pub logged_out: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Handshake {
    pub name: String,
    pub product_name: String,
    pub product_sku: String,
    pub region_flags: u32,
    pub sim_access: u8,
    /// RegionInfo4's RegionProtocols, when sent (bit 0: server-side baking).
    pub protocols: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct RegionInfoFacts {
    pub max_agents: u32,
    pub hard_max_agents: u32,
    pub hard_max_objects: u32,
    pub product_name: String,
    pub product_sku: String,
}

/// The login reply's grid-wide values worth showing: service addresses and limits.
const LOGIN_VALUES: &[&str] = &[
    "map-server-url",
    "search",
    "destination_guide_url",
    "avatar_picker_url",
    "classified_fee",
    "currency",
    "real_currency",
    "currency_base_uri",
    "directory_fee",
    "max-agent-groups",
    "max_groups",
    "openid_url",
    "profile-server-url",
    "web_profile_url",
    "snapshot_config_url",
    "region_size_x",
    "region_size_y",
];

fn safe_login_value(value: &str) -> String {
    if !value.contains("://") {
        return value.to_owned();
    }
    reqwest::Url::parse(value)
        .map(|url| url.origin().ascii_serialization())
        .unwrap_or_else(|_| "invalid URL".into())
}

pub fn login_facts(v: &Llsd) -> LoginFacts {
    let mut facts = LoginFacts::default();
    if let Some(m) = v.as_map() {
        facts.keys = m.keys().cloned().collect();
        for key in LOGIN_VALUES {
            let value = &m.get(*key);
            match value {
                Some(Llsd::String(s) | Llsd::Uri(s)) if !s.trim().is_empty() => {
                    facts
                        .values
                        .insert((*key).into(), safe_login_value(s.trim()));
                }
                Some(Llsd::Integer(n)) => {
                    facts.values.insert((*key).into(), n.to_string());
                }
                Some(Llsd::Real(n)) => {
                    facts.values.insert((*key).into(), n.to_string());
                }
                _ => {}
            }
        }
    }
    facts.skeleton = v["inventory-skeleton"].as_array().len();
    facts.library_skeleton = v["inventory-skel-lib"].as_array().len();
    facts.seed_scheme = reqwest::Url::parse(v["seed_capability"].as_str())
        .map(|u| u.scheme().to_owned())
        .unwrap_or_default();
    facts
}

/// LLSD as JSON, for the report.
pub fn llsd_json(v: &Llsd) -> serde_json::Value {
    use serde_json::Value;
    match v {
        Llsd::Undef => Value::Null,
        Llsd::Boolean(b) => Value::Bool(*b),
        Llsd::Integer(n) => Value::from(*n),
        Llsd::Real(n) => serde_json::Number::from_f64(*n).map_or(Value::Null, Value::Number),
        Llsd::String(s) | Llsd::Uri(s) => Value::String(s.clone()),
        Llsd::Uuid(u) => Value::String(u.to_string()),
        Llsd::Date(d) => Value::String(d.to_string()),
        Llsd::Binary(b) => Value::String(format!("({} bytes)", b.len())),
        Llsd::Array(a) => Value::Array(a.iter().map(llsd_json).collect()),
        Llsd::Map(m) => Value::Object(m.iter().map(|(k, v)| (k.clone(), llsd_json(v))).collect()),
    }
}

/// The UDP side: one circuit, and only the allowed messages.
pub struct Udp {
    sock: UdpSocket,
    circuit: Circuit,
    pub sent: Vec<&'static str>,
}

impl Udp {
    pub async fn open(region: SocketAddr) -> Result<Udp, String> {
        let bind: SocketAddr = if region.is_ipv4() {
            "0.0.0.0:0".parse().expect("an address")
        } else {
            "[::]:0".parse().expect("an address")
        };
        let sock = UdpSocket::bind(bind)
            .await
            .map_err(|e| format!("UDP socket: {e}"))?;
        Ok(Udp {
            sock,
            circuit: Circuit::new(region),
            sent: Vec::new(),
        })
    }

    /// Sends a message the survey may send; any other is refused, unsent.
    pub fn send<M: Msg>(&mut self, m: &M, reliable: Option<Resend>) -> Result<u32, String> {
        if !ALLOWED_UDP.contains(&M::NAME) {
            return Err(format!("{} is not a message the survey sends", M::NAME));
        }
        self.sent.push(M::NAME);
        Ok(match reliable {
            Some(policy) => self.circuit.send_reliable_with(&self.sock, m, policy),
            None => self.circuit.send(&self.sock, m, false),
        })
    }
}

/// Where the session stands, for [`pump`].
struct Session<'a> {
    udp: Udp,
    login: &'a SurveyLogin,
    facts: RegionFacts,
    movement_sent: Option<Instant>,
}

impl Session<'_> {
    fn on_datagram(&mut self, data: &[u8], from: SocketAddr) {
        if from != self.udp.circuit.addr {
            return;
        }
        let Ok(pkt) = parse_packet(data) else {
            return;
        };
        if !self
            .udp
            .circuit
            .on_receive(pkt.flags, pkt.sequence, &pkt.acks)
        {
            return;
        }
        let handled = self.dispatch(pkt.id, &pkt);
        if handled {
            self.udp.circuit.accept(pkt.flags, pkt.sequence);
        }
    }

    /// One message from the region; false when it did not decode (left unacked, as the
    /// client does).
    fn dispatch(&mut self, id: MsgId, pkt: &ferro_msg::IncomingPacket) -> bool {
        if id == PacketAck::ID {
            let Ok(m) = pkt.decode::<PacketAck>() else {
                return false;
            };
            self.udp
                .circuit
                .ack_received(m.packets.iter().map(|p| p.id));
        } else if id == RegionHandshake::ID {
            let Ok(m) = pkt.decode::<RegionHandshake>() else {
                return false;
            };
            self.facts.handshake = Some(Handshake {
                name: field_str(&m.region_info.sim_name),
                product_name: field_str(&m.region_info3.product_name),
                product_sku: field_str(&m.region_info3.product_sku),
                region_flags: m.region_info.region_flags,
                sim_access: m.region_info.sim_access,
                protocols: m.region_info4.first().map(|r| r.region_protocols),
            });
            let mut reply = RegionHandshakeReply::default();
            reply.agent_data.agent_id = self.login.agent_id;
            reply.agent_data.session_id = self.login.session_id;
            reply.region_info.flags = CACHE_EMPTY;
            let _ = self.udp.send(&reply, Some(Resend::DEFAULT));
        } else if id == AgentMovementComplete::ID {
            let Ok(m) = pkt.decode::<AgentMovementComplete>() else {
                return false;
            };
            self.facts.version = Some(field_str(&m.sim_data.channel_version).trim().to_owned());
            if let Some(t) = self.movement_sent {
                self.facts.arrival_ms = Some(t.elapsed().as_millis() as u64);
            }
        } else if id == StartPingCheck::ID {
            let Ok(m) = pkt.decode::<StartPingCheck>() else {
                return false;
            };
            let mut r = CompletePingCheck::default();
            r.ping_id.ping_id = m.ping_id.ping_id;
            let _ = self.udp.send(&r, None);
        } else if id == RegionInfo::ID {
            let Ok(m) = pkt.decode::<RegionInfo>() else {
                return false;
            };
            self.facts.region_info = Some(RegionInfoFacts {
                max_agents: m
                    .region_info2
                    .max_agents32
                    .max(u32::from(m.region_info.max_agents)),
                hard_max_agents: m.region_info2.hard_max_agents,
                hard_max_objects: m.region_info2.hard_max_objects,
                product_name: field_str(&m.region_info2.product_name),
                product_sku: field_str(&m.region_info2.product_sku),
            });
        } else if id == LogoutReply::ID {
            if pkt.decode::<LogoutReply>().is_ok() {
                self.facts.logged_out = true;
            }
        } else if id == KickUser::ID {
            let reason = pkt
                .decode::<KickUser>()
                .map(|m| field_str(&m.user_info.reason))
                .unwrap_or_default();
            self.facts.ended = Some(format!("the region ended the session: {reason}"));
        } else if id == DisableSimulator::ID {
            self.facts.ended = Some("the region closed the circuit (DisableSimulator)".into());
        }
        true
    }

    /// Reads the region until `done` holds, the region ends the session, or `max` passes.
    async fn until(&mut self, max: Duration, done: impl Fn(&Session) -> bool) -> bool {
        let deadline = tokio::time::Instant::now() + max;
        let mut tick = tokio::time::interval(Duration::from_millis(100));
        let mut buf = vec![0u8; 8192];
        loop {
            if done(self) {
                return true;
            }
            if self.facts.ended.is_some() {
                return false;
            }
            tokio::select! {
                _ = tokio::time::sleep_until(deadline) => return done(self),
                r = self.udp.sock.recv_from(&mut buf) => {
                    if let Ok((n, from)) = r {
                        let data = buf[..n].to_vec();
                        self.on_datagram(&data, from);
                    }
                }
                _ = tick.tick() => {
                    self.udp.circuit.tick(&self.udp.sock);
                }
            }
        }
    }

    /// Runs an HTTP request while the circuit is kept answered.
    async fn during<F: std::future::Future>(&mut self, fut: F) -> F::Output {
        tokio::pin!(fut);
        let mut tick = tokio::time::interval(Duration::from_millis(100));
        let mut buf = vec![0u8; 8192];
        loop {
            tokio::select! {
                out = &mut fut => return out,
                r = self.udp.sock.recv_from(&mut buf) => {
                    if let Ok((n, from)) = r {
                        let data = buf[..n].to_vec();
                        self.on_datagram(&data, from);
                    }
                }
                _ = tick.tick() => {
                    self.udp.circuit.tick(&self.udp.sock);
                }
            }
        }
    }
}

/// The seed's answer: the names granted, and the schemes of their addresses (never the
/// addresses: they are the session's secrets).
pub fn granted(reply: &Llsd) -> (BTreeSet<String>, BTreeSet<String>) {
    let mut names = BTreeSet::new();
    let mut schemes = BTreeSet::new();
    if let Some(m) = reply.as_map() {
        for (k, v) in m {
            let url = v.as_str();
            if url.is_empty() {
                continue;
            }
            names.insert(k.clone());
            if let Ok(u) = reqwest::Url::parse(url) {
                schemes.insert(u.scheme().to_owned());
            }
        }
    }
    (names, schemes)
}

fn split_username(username: &str) -> (String, String) {
    let t = username.trim();
    let mut parts = t.split([' ', '.']).filter(|s| !s.is_empty());
    let first = parts.next().unwrap_or("").to_owned();
    let last = parts.next().unwrap_or("Resident").to_owned();
    (first, last)
}

/// A stable, survey-local device identifier. No hardware identifier is read; this is only the
/// identifier field OpenSim's login service expects.
fn device_id(kind: &str, username: &str) -> String {
    // FNV-1a 128, with the same account-scoped input as the client's device identifier.
    let mut hash = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58du128;
    for b in format!("ferrobot\n{kind}\n{}", username.trim().to_ascii_lowercase()).bytes() {
        hash ^= u128::from(b);
        hash = hash.wrapping_mul(0x0000_0000_0100_0000_0000_0000_0000_0013u128);
    }
    uuid::Uuid::from_u128(hash).simple().to_string()
}

fn platform_version() -> String {
    let release = std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
    release
        .trim()
        .split(|c: char| !c.is_ascii_digit())
        .filter(|s| !s.is_empty())
        .take(3)
        .collect::<Vec<_>>()
        .join(".")
}

/// Build the login parameters without exposing them in logs. The password is hashed by the client
/// helper; the survey never prints this map.
fn login_params(req: &LoginRequest, with: &LoginOptions) -> Llsd {
    let (first, last) = split_username(&req.username);
    let mut p = Map::new();
    p.insert("first".into(), first.into());
    p.insert("last".into(), last.into());
    p.insert(
        "passwd".into(),
        login::hash_password(&req.password, login::is_linden_login(&req.login_uri)).into(),
    );
    p.insert("start".into(), req.start.to_login_string().into());
    p.insert("channel".into(), with.channel.clone().into());
    p.insert("version".into(), with.version.clone().into());
    p.insert("platform".into(), "lnx".into());
    let platform_version = platform_version();
    if !platform_version.is_empty() {
        p.insert("platform_version".into(), platform_version.into());
    }
    p.insert("platform_string".into(), "Linux".into());
    p.insert("address_size".into(), 64.into());
    p.insert("mac".into(), device_id("mac", &req.username).into());
    p.insert("id0".into(), device_id("id0", &req.username).into());
    p.insert("host_id".into(), "".into());
    p.insert("agree_to_tos".into(), false.into());
    p.insert("read_critical".into(), false.into());
    p.insert("last_exec_event".into(), 0.into());
    p.insert("last_exec_duration".into(), (-1).into());
    p.insert(
        "last_exec_session_id".into(),
        uuid::Uuid::nil().to_string().into(),
    );
    p.insert("extended_errors".into(), true.into());
    p.insert("token".into(), "".into());
    p.insert("mfa_hash".into(), "".into());
    p.insert(
        "options".into(),
        Llsd::Array(
            with.options
                .iter()
                .map(|s| Llsd::from(s.as_str()))
                .collect(),
        ),
    );
    Llsd::Map(p)
}

fn parse_survey_login(v: &Llsd) -> Result<SurveyLogin, String> {
    let agent_id = v["agent_id"].as_uuid();
    if agent_id.is_nil() {
        return Err("malformed login response: agent_id".into());
    }
    let session_id = v["session_id"].as_uuid();
    if session_id.is_nil() {
        return Err("malformed login response: session_id".into());
    }
    let sim_ip = v["sim_ip"]
        .as_str()
        .parse::<Ipv4Addr>()
        .map_err(|_| "malformed login response: sim_ip".to_owned())?;
    let sim_port = u16::try_from(v["sim_port"].as_i32())
        .map_err(|_| "malformed login response: sim_port".to_owned())?;
    if sim_port == 0 {
        return Err("malformed login response: sim_port".into());
    }
    let seed_capability = v["seed_capability"].as_str().to_owned();
    if ferro_client::GridKind::from_url(&seed_capability).guarded() {
        return Err(
            "refused: the seed capability is not a confirmed OpenSim address (Second Life guard)"
                .into(),
        );
    }
    Ok(SurveyLogin {
        agent_id,
        session_id,
        sim_ip,
        sim_port,
        circuit_code: v["circuit_code"].as_u32(),
        seed_capability,
    })
}

fn check_login_uri(uri: &str) -> Result<(), String> {
    let url = reqwest::Url::parse(uri.trim()).map_err(|_| "invalid login address".to_owned())?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err("unsupported login address scheme".into());
    }
    if ferro_client::GridKind::from_login_uri(uri).guarded() {
        return Err(
            "refused: the login address is not a confirmed OpenSim grid (Second Life guard)".into(),
        );
    }
    Ok(())
}

/// Survey logins may continue only on the same host and port, and never downgrade HTTPS.
fn may_follow_login(from: &str, to: &str) -> bool {
    let (Ok(from), Ok(to)) = (
        reqwest::Url::parse(from.trim()),
        reqwest::Url::parse(to.trim()),
    ) else {
        return false;
    };
    if !matches!(to.scheme(), "http" | "https")
        || (from.scheme() == "https" && to.scheme() != "https")
    {
        return false;
    }
    let authority = |u: &reqwest::Url| {
        Some((
            u.host_str()?.trim_end_matches('.').to_ascii_lowercase(),
            u.port(),
        ))
    };
    authority(&from) == authority(&to)
}

fn next_login_url(at: &str, next: &str) -> Result<String, String> {
    let base = reqwest::Url::parse(at).map_err(|_| "invalid login response address".to_owned())?;
    let next = base
        .join(next)
        .map_err(|_| "invalid login next_url".to_owned())?
        .to_string();
    check_login_uri(&next)?;
    if !may_follow_login(at, &next) {
        return Err("login redirect left the same OpenSim server".into());
    }
    Ok(next)
}

/// The survey's closed login exchange. Every attempt goes through `Wire`, including redirects and
/// indeterminate replies, and `next_method` can never select another XML-RPC operation.
async fn login_exchange(
    wire: &Wire,
    req: &LoginRequest,
    with: &LoginOptions,
) -> Result<(SurveyLogin, Llsd), String> {
    let params = login_params(req, with);
    let mut uri = req.login_uri.clone();
    for _attempt in 0..5 {
        check_login_uri(&uri)?;
        let reply = wire.login(&uri, &params).await?;
        if matches!(reply.status, 307 | 308) {
            let location = reply
                .headers
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or("login redirect without a location")?;
            uri = next_login_url(&uri, location)?;
            continue;
        }
        if !(200..300).contains(&reply.status) {
            return Err(format!("HTTP {}", reply.status));
        }
        let v = ferro_client::xmlrpc::parse_response(&reply.body).map_err(|e| e.to_string())?;
        match v["login"].to_string_value().as_str() {
            "true" => {
                let login = parse_survey_login(&v)?;
                return Ok((login, v));
            }
            "indeterminate" => {
                let next_method = v["next_method"].to_string_value();
                if !next_method.is_empty() && next_method != "login_to_simulator" {
                    return Err("server requested an unsupported next_method; login stopped".into());
                }
                let next = v["next_url"].as_str();
                if next.is_empty() {
                    return Err("indeterminate login without next_url".into());
                }
                uri = next_login_url(&uri, next)?;
                // The method remains login_to_simulator on every attempt.
            }
            _ => {
                let reason = v["reason"].to_string_value();
                return Err(format!("login refused ({reason})"));
            }
        }
    }
    Err("too many login redirects".into())
}

pub struct Settings<'a> {
    pub login_uri: &'a str,
    pub channel: &'a str,
    pub start: StartLocation,
}

/// The whole of tier 1. Stops at the first refusal or error, and always logs out once in.
pub async fn run(wire: &Wire, settings: &Settings<'_>, account: &Credentials) -> Tier1 {
    let mut out = Tier1::default();
    let req = LoginRequest {
        login_uri: settings.login_uri.to_owned(),
        username: account.user.clone(),
        password: account.password.clone(),
        start: settings.start.clone(),
    };
    let with = LoginOptions {
        channel: settings.channel.to_owned(),
        version: login::version(),
        options: super::viewer::LOGIN_OPTIONS
            .iter()
            .map(|s| (*s).to_owned())
            .collect(),
    };
    let t = Instant::now();
    let reply = login_exchange(wire, &req, &with).await;
    out.login_ms = t.elapsed().as_millis() as u64;
    let (resp, raw) = match reply {
        Ok(r) => r,
        Err(why) => {
            // The request itself is already recorded by Wire; never record the password or reply.
            out.login = Some(Err(why.clone()));
            out.stopped = Some(format!("login: {why}"));
            return out;
        }
    };
    out.login = Some(Ok(login_facts(&raw)));
    drop(raw);

    let region = SocketAddr::from((resp.sim_ip, resp.sim_port));
    let udp = match Udp::open(region).await {
        Ok(u) => u,
        Err(e) => {
            out.stopped = Some(e);
            return out;
        }
    };
    let mut s = Session {
        udp,
        login: &resp,
        facts: RegionFacts::default(),
        movement_sent: None,
    };
    let stopped = connect(wire, &mut s, &resp, &mut out).await;
    out.stopped = stopped;
    if s.facts.ended.is_none() && !s.udp.sent.is_empty() {
        let mut m = LogoutRequest::default();
        m.agent_data.agent_id = resp.agent_id;
        m.agent_data.session_id = resp.session_id;
        let t = Instant::now();
        let _ = s.udp.send(&m, Some(Resend::DEFAULT));
        let ok = s
            .until(Duration::from_secs(10), |s| s.facts.logged_out)
            .await;
        out.logout = Some(if ok {
            Ok(t.elapsed().as_millis() as u64)
        } else {
            Err("no LogoutReply in 10 s".into())
        });
        s.udp.circuit.flush_acks(&s.udp.sock);
    } else {
        out.logout = Some(Err("no region session was opened for logout".into()));
    }
    out.region = s.facts;
    out.udp_sent = s.udp.sent;
    out
}

/// From UseCircuitCode to the region's details; `Some(why)` when it stopped early.
async fn connect(
    wire: &Wire,
    s: &mut Session<'_>,
    resp: &SurveyLogin,
    out: &mut Tier1,
) -> Option<String> {
    // the seed's host says Second Life: stop before anything else
    if ferro_client::GridKind::from_url(&resp.seed_capability).guarded() {
        return Some("refused: the seed capability is on a Second Life host".into());
    }
    let mut ucc = UseCircuitCode::default();
    ucc.circuit_code.code = resp.circuit_code;
    ucc.circuit_code.session_id = resp.session_id;
    ucc.circuit_code.id = resp.agent_id;
    let seq = match s.udp.send(&ucc, Some(Resend::LOGIN_USE_CIRCUIT_CODE)) {
        Ok(seq) => seq,
        Err(e) => return Some(e),
    };
    if !s
        .until(Duration::from_secs(20), |s| !s.udp.circuit.is_unacked(seq))
        .await
    {
        return Some("the region never acknowledged UseCircuitCode".into());
    }
    let mut cam = CompleteAgentMovement::default();
    cam.agent_data.agent_id = resp.agent_id;
    cam.agent_data.session_id = resp.session_id;
    cam.agent_data.circuit_code = resp.circuit_code;
    if let Err(e) = s.udp.send(&cam, Some(Resend::DEFAULT)) {
        return Some(e);
    }
    s.movement_sent = Some(Instant::now());
    let mut throttle = AgentThrottle::default();
    throttle.agent_data.agent_id = resp.agent_id;
    throttle.agent_data.session_id = resp.session_id;
    throttle.agent_data.circuit_code = resp.circuit_code;
    throttle.throttle.throttles = THROTTLES.iter().flat_map(|f| f.to_le_bytes()).collect();
    if let Err(e) = s.udp.send(&throttle, Some(Resend::DEFAULT)) {
        return Some(e);
    }

    // the seed, asked for the viewer's names
    let names: Vec<Llsd> = super::viewer::capabilities()
        .into_iter()
        .map(Llsd::from)
        .collect();
    out.caps_asked = names.len();
    let body = ferro_llsd::to_xml(&Llsd::Array(names));
    let seed = s
        .during(wire.post(
            Op::Seed,
            &resp.seed_capability,
            "application/llsd+xml",
            body,
        ))
        .await;
    if let Some(why) = s.facts.ended.clone() {
        return Some(why);
    }
    let caps = match seed {
        Ok(r) if r.status == 200 => match ferro_llsd::from_xml(&r.body) {
            Ok(v) => v,
            Err(e) => {
                out.caps_error = Some(format!("the seed's answer is not LLSD: {e}"));
                return out.caps_error.clone();
            }
        },
        Ok(r) => {
            out.caps_error = Some(format!("the seed answered HTTP {}", r.status));
            return out.caps_error.clone();
        }
        Err(e) => {
            out.caps_error = Some(format!("the seed: {e}"));
            return out.caps_error.clone();
        }
    };
    let (granted, schemes) = granted(&caps);
    out.caps_granted = granted;
    out.cap_schemes = schemes;

    let url = caps["SimulatorFeatures"].as_str().to_owned();
    if !url.is_empty() {
        if ferro_client::GridKind::from_url(&url).guarded() {
            return Some("refused: SimulatorFeatures is not a confirmed OpenSim address".into());
        }
        let features = s.during(wire.get(Op::SimulatorFeatures, &url)).await;
        if let Some(why) = s.facts.ended.clone() {
            return Some(why);
        }
        let features = match features {
            Ok(r) if r.status == 200 => ferro_llsd::from_xml(&r.body)
                .map(|v| llsd_json(&v))
                .map_err(|e| format!("not LLSD: {e}")),
            Ok(r) => Err(format!("HTTP {}", r.status)),
            Err(e) => Err(e),
        };
        let error = features.as_ref().err().cloned();
        out.simulator_features = Some(features);
        if let Some(error) = error {
            return Some(error);
        }
    }
    drop(caps);

    if !s
        .until(Duration::from_secs(60), |s| s.facts.version.is_some())
        .await
    {
        return Some(
            s.facts
                .ended
                .clone()
                .unwrap_or_else(|| "no AgentMovementComplete from the region in 60 s".into()),
        );
    }
    if let Some(v) = &s.facts.version
        && ferro_client::GridKind::from_text(v).guarded()
    {
        return Some("refused: the simulator is not confirmed OpenSim (Second Life guard)".into());
    }
    let mut ask = RequestRegionInfo::default();
    ask.agent_data.agent_id = resp.agent_id;
    ask.agent_data.session_id = resp.session_id;
    if let Err(e) = s.udp.send(&ask, Some(Resend::DEFAULT)) {
        return Some(e);
    }
    // a region may keep RegionInfo for its estate managers: its silence is no error
    s.until(Duration::from_secs(5), |s| s.facts.region_info.is_some())
        .await;
    s.facts.ended.clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn only_the_allowed_messages_go_out() {
        let mut udp = Udp::open("127.0.0.1:9".parse().expect("addr"))
            .await
            .expect("socket");
        assert!(udp.send(&ChatFromViewer::default(), None).is_err());
        assert!(udp.send(&AgentUpdate::default(), None).is_err());
        assert!(
            udp.send(&ImprovedInstantMessage::default(), Some(Resend::DEFAULT))
                .is_err()
        );
        assert!(
            udp.send(&RezObject::default(), Some(Resend::DEFAULT))
                .is_err()
        );
        assert!(udp.sent.is_empty());
        assert!(udp.send(&RequestRegionInfo::default(), None).is_ok());
        assert_eq!(udp.sent, ["RequestRegionInfo"]);
    }

    #[test]
    fn login_urls_keep_only_the_origin() {
        assert_eq!(
            safe_login_value("https://user:pass@example.com/path?token=secret"),
            "https://example.com"
        );
        assert_eq!(safe_login_value("not a URL"), "not a URL");
    }

    #[test]
    fn the_login_reply_keeps_no_secret() {
        let reply = ferro_llsd::llsd_map! {
            "login" => "true",
            "agent_id" => uuid::Uuid::from_u128(7),
            "session_id" => uuid::Uuid::from_u128(8),
            "secure_session_id" => uuid::Uuid::from_u128(9),
            "first_name" => "Some",
            "last_name" => "Body",
            "seed_capability" => "https://grid.example:9000/CAPS/secret-0000/",
            "circuit_code" => 1234,
            "map-server-url" => "http://grid.example:8002/",
            "max-agent-groups" => 42,
            "inventory-skeleton" => Llsd::Array(vec![Llsd::Undef, Llsd::Undef]),
        };
        let facts = login_facts(&reply);
        assert_eq!(facts.values["map-server-url"], "http://grid.example:8002");
        assert_eq!(facts.values["max-agent-groups"], "42");
        assert_eq!(facts.skeleton, 2);
        assert_eq!(facts.seed_scheme, "https");
        let shown = format!("{facts:?}");
        for secret in [
            "secret-0000",
            "Some",
            "Body",
            "1234",
            "00000000-0000-0000-0000-000000000008",
        ] {
            assert!(!shown.contains(secret), "{secret} in {shown}");
        }
    }

    #[test]
    fn the_seed_s_answer_keeps_names_only() {
        let reply = ferro_llsd::llsd_map! {
            "EventQueueGet" => "http://127.0.0.1:9000/CAPS/EQG/secret/",
            "SimulatorFeatures" => "https://127.0.0.1:9000/CAPS/secret2/",
            "Empty" => "",
        };
        let (names, schemes) = granted(&reply);
        assert_eq!(
            names.iter().map(String::as_str).collect::<Vec<_>>(),
            ["EventQueueGet", "SimulatorFeatures"]
        );
        assert_eq!(schemes.len(), 2);
        assert!(!format!("{names:?}{schemes:?}").contains("secret"));
    }

    fn xmlrpc_response(fields: &[(&str, &str)]) -> String {
        let mut body =
            String::from("<?xml version=\"1.0\"?><methodResponse><params><param><value><struct>");
        for (name, value) in fields {
            body.push_str(&format!(
                "<member><name>{name}</name><value><string>{value}</string></value></member>"
            ));
        }
        body.push_str("</struct></value></param></params></methodResponse>");
        body
    }

    fn http_response(status: &str, headers: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\n{headers}Connection: close\r\n\r\n{body}",
            body.len()
        )
    }

    fn read_request(stream: &mut std::net::TcpStream) -> String {
        use std::io::Read;
        let mut request = Vec::new();
        let mut expected = None;
        let mut buf = [0u8; 1024];
        loop {
            let n = stream.read(&mut buf).expect("request");
            if n == 0 {
                break;
            }
            request.extend_from_slice(&buf[..n]);
            if let Some(end) = request
                .windows(4)
                .position(|w| w == b"\r\n\r\n")
                .map(|i| i + 4)
            {
                let head = String::from_utf8_lossy(&request[..end]);
                let length = head
                    .lines()
                    .find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        if name.eq_ignore_ascii_case("content-length") {
                            value.trim().parse::<usize>().ok()
                        } else {
                            None
                        }
                    })
                    .unwrap_or(0);
                expected = Some(end + length);
            }
            if expected.is_some_and(|n| request.len() >= n) {
                break;
            }
        }
        String::from_utf8_lossy(&request).into_owned()
    }

    fn scripted_server(
        responses: Vec<String>,
    ) -> (
        String,
        std::sync::Arc<std::sync::Mutex<Vec<String>>>,
        std::thread::JoinHandle<()>,
    ) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("listener");
        listener
            .set_nonblocking(true)
            .expect("nonblocking listener");
        let addr = listener.local_addr().expect("address");
        let requests = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = requests.clone();
        let server = std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(4);
            for response in responses {
                let (mut stream, _) = loop {
                    match listener.accept() {
                        Ok(connection) => break connection,
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            assert!(std::time::Instant::now() < deadline, "test server timeout");
                            std::thread::sleep(Duration::from_millis(10));
                        }
                        Err(e) => panic!("test server accept: {e}"),
                    }
                };
                stream.set_nonblocking(false).expect("blocking stream");
                let request = read_request(&mut stream);
                seen.lock().expect("requests").push(request);
                use std::io::Write;
                stream.write_all(response.as_bytes()).expect("response");
            }
        });
        (format!("http://{addr}/login.cgi"), requests, server)
    }

    fn login_request(uri: String) -> LoginRequest {
        LoginRequest {
            login_uri: uri,
            username: "Synthetic User".into(),
            password: "not-a-real-password".into(),
            start: StartLocation::Last,
        }
    }

    fn login_options() -> LoginOptions {
        LoginOptions {
            channel: "Ferrobot Grid Survey".into(),
            version: login::version(),
            options: vec!["inventory-skeleton".into()],
        }
    }

    #[tokio::test]
    async fn next_method_cannot_choose_an_operation() {
        let body = xmlrpc_response(&[
            ("login", "indeterminate"),
            ("next_url", "/next"),
            ("next_method", "delete_everything"),
        ]);
        let (uri, requests, server) = scripted_server(vec![http_response("200 OK", "", &body)]);
        let wire = Wire::new("test", Duration::ZERO, Duration::from_secs(2)).expect("wire");
        let error = login_exchange(&wire, &login_request(uri), &login_options())
            .await
            .expect_err("unsupported method");
        assert!(error.contains("next_method"), "{error}");
        assert_eq!(wire.calls().len(), 1);
        server.join().expect("server");
        let requests = requests.lock().expect("requests");
        assert_eq!(requests.len(), 1);
        assert!(requests[0].contains("login_to_simulator"));
        assert!(!requests[0].contains("delete_everything"));
    }

    #[tokio::test]
    async fn redirects_are_paced_and_recorded() {
        let redirect = http_response("307 Temporary Redirect", "Location: /next\r\n", "");
        let refusal = xmlrpc_response(&[
            ("login", "false"),
            ("reason", "key"),
            ("message", "synthetic refusal"),
        ]);
        let (uri, requests, server) =
            scripted_server(vec![redirect, http_response("200 OK", "", &refusal)]);
        let wire =
            Wire::new("test", Duration::from_millis(80), Duration::from_secs(2)).expect("wire");
        let start = Instant::now();
        let error = login_exchange(&wire, &login_request(uri), &login_options())
            .await
            .expect_err("refusal");
        assert!(error.contains("refused"), "{error}");
        assert!(start.elapsed() >= Duration::from_millis(70));
        assert_eq!(wire.calls().len(), 2);
        assert!(wire.calls().iter().all(|c| c.op == Op::Login));
        server.join().expect("server");
        let requests = requests.lock().expect("requests");
        assert_eq!(requests.len(), 2);
        assert!(requests.iter().all(|r| r.contains("login_to_simulator")));
    }

    #[test]
    fn credentials_never_print() {
        let c = Credentials {
            user: "Some Body".into(),
            password: "hunter2".into(),
        };
        let shown = format!("{c:?}");
        assert!(
            !shown.contains("hunter2") && !shown.contains("Some Body"),
            "{shown}"
        );
    }
}
