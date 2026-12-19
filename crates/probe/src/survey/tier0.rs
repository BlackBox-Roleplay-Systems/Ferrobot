//! Tier 0: what anyone sees without a login, as a viewer's grid list or another grid's
//! gatekeeper sees it. The grid info (OpenSim's GridInfoServerInConnector), the login address
//! answering at all, the Hypergrid helo (HeloServerConnector), and the certificate when the
//! address is https. The gatekeeper's state-changing link_region and its get_region companion are
//! available only after an explicit permission; the default survey does not call either.

use super::tls;
use super::wire::{Op, Wire};
use ferro_llsd::{Llsd, Map};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq)]
pub struct Tier0 {
    /// The grid info's fields, in the order the grid gave them; empty when it gave none.
    pub grid_info: Vec<(String, String)>,
    /// Where the grid info came from ("get_grid_info", "json_grid_info"), or why not.
    pub grid_info_source: Result<String, String>,
    /// json_grid_info answered too.
    pub json_grid_info: Option<bool>,
    /// The login address answered (any HTTP status), and how fast.
    pub login_reachable: Result<u64, String>,
    /// The gatekeeper's address (the grid info's, else the login address's server).
    pub gatekeeper: String,
    /// The gatekeeper's helo: the X-Handlers-Provided header.
    pub helo: Result<String, String>,
    /// Certificates of the https addresses, by host.
    pub tls: BTreeMap<String, TlsCheck>,
    /// Addresses the grid info gives over http while the login is https, and the other way round.
    pub mixed_schemes: Vec<(String, String)>,
    /// The Hypergrid links resolved.
    pub links: Vec<HgLink>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TlsCheck {
    /// The certificate passed the system's checks (chain, name, dates).
    pub accepted: bool,
    /// Why not, when it did not.
    pub error: Option<String>,
    pub certificate: Option<tls::Certificate>,
}

/// A region resolved through a gatekeeper, as a visitor's home grid does.
#[derive(Debug, Clone, PartialEq)]
pub struct HgLink {
    /// What was asked: the gatekeeper's host and the region's name ("" for its default).
    pub gatekeeper: String,
    pub region: String,
    /// link_region: the region's name as the gatekeeper gave it, or why it failed.
    pub link: Result<String, String>,
    pub link_ms: u64,
    /// get_region: the region's size and whether it gave an address, or why it failed.
    pub get: Option<Result<String, String>>,
    pub get_ms: u64,
    /// The grid's own gatekeeper asked for its default region: a refusal means it names none
    /// for Hypergrid visitors, which is the owner's choice.
    pub own_default: bool,
}

impl Default for Tier0 {
    fn default() -> Self {
        Tier0 {
            grid_info: Vec::new(),
            grid_info_source: Err("not asked".into()),
            json_grid_info: None,
            login_reachable: Err("not asked".into()),
            gatekeeper: String::new(),
            helo: Err("not asked".into()),
            tls: BTreeMap::new(),
            mixed_schemes: Vec::new(),
            links: Vec::new(),
        }
    }
}

impl Default for HgLink {
    fn default() -> Self {
        HgLink {
            gatekeeper: String::new(),
            region: String::new(),
            link: Err("not asked".into()),
            link_ms: 0,
            get: None,
            get_ms: 0,
            own_default: false,
        }
    }
}

/// The fields of `<gridinfo>`.
pub fn parse_grid_info(body: &[u8]) -> Result<Vec<(String, String)>, String> {
    let root = ferro_llsd::xml::parse(body).map_err(|e| format!("not XML ({})", e.msg))?;
    if root.name != "gridinfo" {
        return Err(format!("not a <gridinfo> document (<{}>)", root.name));
    }
    Ok(root
        .elements()
        .map(|e| (e.name.clone(), e.text().trim().to_owned()))
        .collect())
}

/// The fields of json_grid_info.
pub fn parse_json_grid_info(body: &[u8]) -> Result<Vec<(String, String)>, String> {
    let v: serde_json::Value =
        serde_json::from_slice(body).map_err(|e| format!("not JSON ({e})"))?;
    let m = v.as_object().ok_or("not a JSON object")?;
    Ok(m.iter()
        .map(|(k, v)| {
            (
                k.clone(),
                v.as_str().map_or_else(|| v.to_string(), str::to_owned),
            )
        })
        .collect())
}

/// The grid info's base: the login address's scheme, host and port.
pub fn base(login_uri: &str) -> String {
    match reqwest::Url::parse(login_uri.trim()) {
        Ok(u) => format!(
            "{}://{}/",
            u.scheme(),
            u.host_str().map_or(String::new(), |h| match u.port() {
                Some(p) => format!("{h}:{p}"),
                None => h.to_owned(),
            })
        ),
        Err(_) => login_uri.to_owned(),
    }
}

fn join(base: &str, path: &str) -> String {
    format!(
        "{}/{}",
        base.trim_end_matches('/'),
        path.trim_start_matches('/')
    )
}

pub fn field<'a>(info: &'a [(String, String)], key: &str) -> Option<&'a str> {
    info.iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v.as_str())
        .filter(|v| !v.is_empty())
}

/// The grid info's addresses whose scheme differs from the login's.
pub fn mixed_schemes(login_uri: &str, info: &[(String, String)]) -> Vec<(String, String)> {
    let scheme = |u: &str| {
        reqwest::Url::parse(u.trim())
            .ok()
            .map(|u| u.scheme().to_owned())
    };
    let Some(login) = scheme(login_uri) else {
        return Vec::new();
    };
    info.iter()
        .filter_map(|(k, v)| {
            let s = scheme(v)?;
            (matches!(s.as_str(), "http" | "https") && s != login)
                .then(|| (k.clone(), format!("{s}://")))
        })
        .collect()
}

/// The grid info, from `get_grid_info`, else `json_grid_info`. A refusal is returned immediately
/// after the response that supplied it: no login, gatekeeper, or TLS request may follow it.
pub async fn grid_info(wire: &Wire, login_uri: &str, out: &mut Tier0) -> Option<String> {
    let base = base(login_uri);
    match wire.get(Op::GridInfo, &join(&base, "get_grid_info")).await {
        Ok(r) => match parse_grid_info(&r.body) {
            Ok(info) => {
                if let Some(why) = super::grid_info_refusal(&info) {
                    return Some(why);
                }
                if r.status == 200 {
                    out.grid_info = info;
                    out.grid_info_source = Ok("get_grid_info".into());
                } else {
                    out.grid_info_source = Err(format!("get_grid_info: HTTP {}", r.status));
                }
            }
            Err(e) if r.status == 200 => {
                out.grid_info_source = Err(format!("get_grid_info: {e}"));
            }
            Err(_) => out.grid_info_source = Err(format!("get_grid_info: HTTP {}", r.status)),
        },
        Err(e) => out.grid_info_source = Err(format!("get_grid_info: {e}")),
    }
    match wire
        .get(Op::JsonGridInfo, &join(&base, "json_grid_info"))
        .await
    {
        Ok(r) => match parse_json_grid_info(&r.body) {
            Ok(info) => {
                // Check this response even when XML supplied the fields used by the report.
                if let Some(why) = super::grid_info_refusal(&info) {
                    return Some(why);
                }
                if r.status == 200 {
                    out.json_grid_info = Some(true);
                    if out.grid_info.is_empty() {
                        out.grid_info = info;
                        out.grid_info_source = Ok("json_grid_info".into());
                    }
                } else {
                    out.json_grid_info = Some(false);
                }
            }
            Err(_) => out.json_grid_info = Some(false),
        },
        Err(_) => out.json_grid_info = Some(false),
    }
    None
}

/// The certificate of an https address: checked, and read without verification only when the
/// checked request failed specifically because certificate verification failed.
pub async fn tls_check(wire: &Wire, url: &str) -> TlsCheck {
    let page = join(&base(url), "get_grid_info");
    match wire.get_for_tls(Op::GridInfo, &page).await {
        Ok(r) => TlsCheck {
            accepted: true,
            error: None,
            certificate: r.certificate.as_deref().and_then(tls::parse),
        },
        Err(e) if e.is_certificate_verification() => {
            let error = e.to_string();
            let certificate = match wire.get(Op::TlsInspect, &page).await {
                Ok(r) => r.certificate.as_deref().and_then(tls::parse),
                Err(_) => None,
            };
            TlsCheck {
                accepted: false,
                error: Some(error),
                certificate,
            }
        }
        Err(e) => TlsCheck {
            accepted: false,
            error: Some(e.to_string()),
            certificate: None,
        },
    }
}

/// Everything of tier 0 but the Hypergrid links, plus a grid-info refusal when one was found.
pub async fn run(wire: &Wire, login_uri: &str) -> (Tier0, Option<String>) {
    let mut out = Tier0::default();
    if let Some(why) = grid_info(wire, login_uri, &mut out).await {
        return (out, Some(why));
    }
    out.login_reachable = match wire.get(Op::LoginPage, login_uri).await {
        Ok(r) => Ok(r.ms),
        Err(e) => Err(e),
    };
    out.gatekeeper = field(&out.grid_info, "gatekeeper")
        .map(str::to_owned)
        .unwrap_or_else(|| base(login_uri));
    out.helo = match wire.get(Op::Helo, &join(&out.gatekeeper, "helo/")).await {
        Ok(r) => match r
            .headers
            .get("X-Handlers-Provided")
            .and_then(|v| v.to_str().ok())
        {
            Some(h) => Ok(h.to_owned()),
            None => Err(format!("HTTP {}, no X-Handlers-Provided", r.status)),
        },
        Err(e) => Err(e),
    };
    out.mixed_schemes = mixed_schemes(login_uri, &out.grid_info);
    let mut https: Vec<String> = [login_uri, out.gatekeeper.as_str()]
        .iter()
        .filter(|u| u.trim().to_ascii_lowercase().starts_with("https://"))
        .map(|u| base(u))
        .collect();
    https.dedup();
    for url in https {
        let check = tls_check(wire, &url).await;
        out.tls.insert(super::wire::host(&url), check);
    }
    (out, None)
}

/// `host:port:Region` (the probe's `--hg-region` form), `host:port` (the default region) or a
/// full address with `:Region` after it: the gatekeeper's address and the region's name.
pub fn parse_hg_target(target: &str) -> Option<(String, String)> {
    let t = target.trim();
    if let Some(rest) = t
        .strip_prefix("http://")
        .or_else(|| t.strip_prefix("https://"))
    {
        let scheme = &t[..t.len() - rest.len()];
        let (authority, region) = match rest.split_once('/') {
            Some((a, r)) => (a, r.trim_start_matches(':')),
            None => match rest.matches(':').count() {
                0 | 1 => (rest, ""),
                _ => rest.rsplit_once(':')?,
            },
        };
        return Some((format!("{scheme}{authority}/"), region.trim().to_owned()));
    }
    let parts: Vec<&str> = t.splitn(3, ':').collect();
    match parts.as_slice() {
        [host, port] if port.parse::<u16>().is_ok() => {
            Some((format!("http://{host}:{port}/"), String::new()))
        }
        [host, port, region] if port.parse::<u16>().is_ok() => {
            Some((format!("http://{host}:{port}/"), region.trim().to_owned()))
        }
        _ => None,
    }
}

fn struct_param(pairs: &[(&str, String)]) -> Llsd {
    let mut m = Map::new();
    for (k, v) in pairs {
        m.insert((*k).to_owned(), Llsd::String(v.clone()));
    }
    Llsd::Map(m)
}

/// link_region then get_region on a gatekeeper, only after explicit permission. Without that
/// permission no request is made; get_region still has its useful reporting in the opt-in flow.
pub async fn hg_link(wire: &Wire, gatekeeper: &str, region: &str, allowed: bool) -> Option<HgLink> {
    if !allowed {
        return None;
    }
    let mut out = HgLink {
        gatekeeper: super::wire::host(gatekeeper),
        region: region.to_owned(),
        ..HgLink::default()
    };
    let call = |method: &str, p: Llsd| ferro_client::xmlrpc::build_call(method, &p).into_bytes();
    let reply = wire
        .link_region(
            gatekeeper,
            &struct_param(&[("region_name", region.to_owned())]),
            allowed,
        )
        .await;
    let v = match reply {
        Ok(r) if r.status == 200 => {
            out.link_ms = r.ms;
            match ferro_client::xmlrpc::parse_response(&r.body) {
                Ok(v) => v,
                Err(e) => {
                    out.link = Err(format!("link_region: {e}"));
                    return Some(out);
                }
            }
        }
        Ok(r) => {
            out.link = Err(format!("link_region: HTTP {}", r.status));
            return Some(out);
        }
        Err(e) => {
            out.link = Err(format!("link_region: {e}"));
            return Some(out);
        }
    };
    if !v["result"].to_string_value().eq_ignore_ascii_case("true") {
        let message = v["message"].to_string_value();
        out.link = Err(format!(
            "link_region refused{}",
            if message.is_empty() {
                String::new()
            } else {
                format!(": {message}")
            }
        ));
        return Some(out);
    }
    let uuid = v["uuid"].to_string_value();
    let name = v["external_name"].to_string_value();
    out.link = Ok(if name.is_empty() {
        "(unnamed)".into()
    } else {
        name
    });
    let reply = wire
        .post(
            Op::GetRegion,
            gatekeeper,
            "text/xml",
            call("get_region", struct_param(&[("region_uuid", uuid)])),
        )
        .await;
    out.get = Some(match reply {
        Ok(r) if r.status == 200 => {
            out.get_ms = r.ms;
            match ferro_client::xmlrpc::parse_response(&r.body) {
                Ok(v) if v["result"].to_string_value().eq_ignore_ascii_case("true") => {
                    let has_address = !v["hostname"].to_string_value().is_empty()
                        && !v["internal_port"].to_string_value().is_empty();
                    let size = format!(
                        "{}x{}",
                        v["size_x"].to_string_value(),
                        v["size_y"].to_string_value()
                    );
                    if has_address {
                        Ok(format!("{} ({size} m)", v["region_name"].to_string_value()))
                    } else {
                        Err("get_region gave no address for the region".into())
                    }
                }
                Ok(v) => Err(format!(
                    "get_region refused: {}",
                    v["message"].to_string_value()
                )),
                Err(e) => Err(format!("get_region: {e}")),
            }
        }
        Ok(r) => Err(format!("get_region: HTTP {}", r.status)),
        Err(e) => Err(format!("get_region: {e}")),
    });
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_info_documents() {
        let xml = br#"<?xml version="1.0"?>
<gridinfo><login>http://grid.example:8002/</login><gridname>Some &amp; Grid</gridname>
<gridnick>some</gridnick><platform>OpenSim</platform><gatekeeper>http://grid.example:8002</gatekeeper></gridinfo>"#;
        let info = parse_grid_info(xml).expect("parses");
        assert_eq!(field(&info, "gridname"), Some("Some & Grid"));
        assert_eq!(field(&info, "GridNick"), Some("some"));
        assert_eq!(field(&info, "economy"), None);
        assert!(parse_grid_info(b"<html>nope</html>").is_err());
        assert!(parse_grid_info(b"not xml at all <").is_err());
        let json = br#"{"gridname":"Some Grid","login":"https://grid.example/","n":3}"#;
        let info = parse_json_grid_info(json).expect("parses");
        assert_eq!(field(&info, "login"), Some("https://grid.example/"));
        assert_eq!(field(&info, "n"), Some("3"));
    }

    #[test]
    fn schemes() {
        let info = vec![
            ("login".to_owned(), "https://grid.example/".to_owned()),
            ("economy".to_owned(), "http://grid.example:8008/".to_owned()),
            ("gridname".to_owned(), "x".to_owned()),
        ];
        assert_eq!(
            mixed_schemes("https://grid.example/", &info),
            vec![("economy".to_owned(), "http://".to_owned())]
        );
        assert_eq!(
            base("https://grid.example:8002/login?x"),
            "https://grid.example:8002/"
        );
    }

    #[tokio::test]
    async fn a_network_failure_is_not_retried_with_invalid_certificates() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("listener");
        let addr = listener.local_addr().expect("address");
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().expect("connection");
            drop(stream);
        });
        let wire = Wire::new(
            "test",
            std::time::Duration::ZERO,
            std::time::Duration::from_secs(1),
        )
        .expect("wire");
        let check = tls_check(&wire, &format!("https://{addr}/")).await;
        assert!(!check.accepted);
        assert_eq!(
            wire.calls().len(),
            1,
            "an arbitrary network error must not cause a TlsInspect retry: {:?}",
            wire.calls()
        );
        server.join().expect("server");
    }

    #[test]
    fn hypergrid_targets() {
        assert_eq!(
            parse_hg_target("172.17.0.1:9400:Alder"),
            Some(("http://172.17.0.1:9400/".into(), "Alder".into()))
        );
        assert_eq!(
            parse_hg_target("grid.example:8002"),
            Some(("http://grid.example:8002/".into(), String::new()))
        );
        assert_eq!(
            parse_hg_target("https://grid.example:8002:Some Region"),
            Some(("https://grid.example:8002/".into(), "Some Region".into()))
        );
        assert_eq!(
            parse_hg_target("https://grid.example/Some Region"),
            Some(("https://grid.example/".into(), "Some Region".into()))
        );
        assert_eq!(parse_hg_target("just a name"), None);
    }
}
