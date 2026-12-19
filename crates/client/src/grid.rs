//! What kind of grid the client is on: Second Life or OpenSim. One place decides it, so that what
//! must not run on Second Life (test faults, shortened test timeouts, the probe, the survey) is
//! switched off by one guard instead of each feature checking for itself.
//!
//! The kind is decided from the login address before the login, then only ever made stricter by
//! what the grid says afterwards (the seed capability's host, the simulator's version). Anything
//! ambiguous counts as Second Life for the guard, never as OpenSim. There is no setting to turn it
//! off.

/// Domains that belong to Linden Lab's grid: the login servers (login.agni.lindenlab.com,
/// login.aditi.lindenlab.com), the web services and the simulators' capability hosts.
pub const SECOND_LIFE_DOMAINS: &[&str] = &["lindenlab.com", "secondlife.com", "secondlife.io"];

/// The grid's kind, as far as the guard is concerned. Ordered from the least to the most
/// guarded: what is learnt later can move it up, never down.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum GridKind {
    /// Not Second Life by any sign: an OpenSim grid (or the test grid).
    OpenSim,
    /// Not known, or looking like Second Life without being one of its hosts: guarded as Second
    /// Life.
    #[default]
    Unknown,
    /// Linden Lab's grid.
    SecondLife,
}

impl GridKind {
    /// The kind a login address names. A Second Life host (or a subdomain) is Second Life; a host
    /// that only looks like one (`lindenlab.com.example`, `secondlife.com.example`, a host called
    /// agni or aditi), an address that does not parse, or one that is not http(s), is Unknown.
    pub fn from_login_uri(uri: &str) -> GridKind {
        let Ok(url) = reqwest::Url::parse(uri.trim()) else {
            return GridKind::Unknown;
        };
        if !matches!(url.scheme(), "http" | "https") {
            return GridKind::Unknown;
        }
        match url.host_str() {
            Some(host) if !host.is_empty() => GridKind::from_host(host),
            _ => GridKind::Unknown,
        }
    }

    /// The kind a host name says, the port left out.
    pub fn from_host(host: &str) -> GridKind {
        let host = host
            .trim()
            .trim_start_matches('[')
            .trim_end_matches(']')
            .trim_end_matches('.')
            .to_ascii_lowercase();
        if host.is_empty() {
            return GridKind::Unknown;
        }
        if is_second_life_host(&host) {
            return GridKind::SecondLife;
        }
        let looks_like = host.split('.').any(|label| {
            label.contains("lindenlab")
                || label.contains("secondlife")
                || label == "agni"
                || label == "aditi"
        });
        if looks_like {
            GridKind::Unknown
        } else {
            GridKind::OpenSim
        }
    }

    /// The kind a capability or simulator address says (the seed capability's host). Only an
    /// HTTP(S) URL with a host is evidence; malformed or ambiguous addresses are guarded.
    pub fn from_url(url: &str) -> GridKind {
        let Ok(u) = reqwest::Url::parse(url.trim()) else {
            return GridKind::Unknown;
        };
        if !matches!(u.scheme(), "http" | "https") {
            return GridKind::Unknown;
        }
        u.host_str()
            .filter(|host| !host.is_empty())
            .map_or(GridKind::Unknown, GridKind::from_host)
    }

    /// The kind a simulator's version or a grid's name says: Linden Lab's simulators call
    /// themselves "Second Life Server" (AgentMovementComplete's ChannelVersion), its grid "Second
    /// Life" or "Agni"/"Aditi". Known OpenSim names are positive evidence. An unrecognized
    /// vendor-specific version is not positive evidence of another kind and does not downgrade a
    /// known OpenSim grid; an empty value is ambiguous.
    pub fn from_text(text: &str) -> GridKind {
        let t = text.to_ascii_lowercase();
        let squeezed: String = t.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
        if squeezed.contains("secondlife") || squeezed.contains("lindenlab") {
            return GridKind::SecondLife;
        }
        let words: Vec<&str> = t.split(|c: char| !c.is_ascii_alphanumeric()).collect();
        if words.iter().any(|w| *w == "agni" || *w == "aditi") {
            return GridKind::Unknown;
        }
        if squeezed.contains("opensim") || squeezed.contains("tranquillity") {
            return GridKind::OpenSim;
        }
        // An unrecognized version is not positive evidence of another grid kind. Do not
        // downgrade an already known OpenSim grid because of a vendor-specific version string.
        if t.trim().is_empty() {
            GridKind::Unknown
        } else {
            GridKind::OpenSim
        }
    }

    /// What is known once `learnt` is added: the stricter of the two.
    #[must_use]
    pub fn confirmed(self, learnt: GridKind) -> GridKind {
        self.max(learnt)
    }

    /// Whether the Second Life guard applies: everything but a grid known to be OpenSim.
    pub fn guarded(self) -> bool {
        self != GridKind::OpenSim
    }

    /// For the logs and the refusals.
    pub fn describe(self) -> &'static str {
        match self {
            GridKind::OpenSim => "an OpenSim grid",
            GridKind::Unknown => "a grid that may be Second Life",
            GridKind::SecondLife => "Second Life",
        }
    }
}

impl std::fmt::Display for GridKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.describe())
    }
}

/// A host of Linden Lab's grid: one of [`SECOND_LIFE_DOMAINS`] or a subdomain of one. Lower case,
/// without the port.
pub fn is_second_life_host(host: &str) -> bool {
    let host = host.trim_end_matches('.');
    SECOND_LIFE_DOMAINS
        .iter()
        .any(|d| host == *d || host.strip_suffix(d).is_some_and(|h| h.ends_with('.')))
}

/// The refusal the tools that must never run on Second Life give, before any traffic: `None`
/// when every address is known to be an OpenSim grid's.
pub fn refusal<'a>(uris: impl IntoIterator<Item = &'a str>) -> Option<String> {
    let worst = uris
        .into_iter()
        .map(|u| (GridKind::from_login_uri(u), u))
        .max_by_key(|(k, _)| *k)?;
    match worst.0 {
        GridKind::OpenSim => None,
        kind => Some(format!(
            "refused: {} is {kind}; this tool runs only against OpenSim grids",
            host_of(worst.1)
        )),
    }
}

/// The host of an address, for messages (never the path, which may hold a capability).
fn host_of(uri: &str) -> String {
    reqwest::Url::parse(uri.trim())
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
        .unwrap_or_else(|| "the address".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use GridKind::*;

    #[test]
    fn second_life_login_hosts() {
        for uri in [
            "https://login.agni.lindenlab.com/cgi-bin/login.cgi",
            "https://login.aditi.lindenlab.com/cgi-bin/login.cgi",
            "http://login.agni.lindenlab.com/cgi-bin/login.cgi",
            "https://LOGIN.AGNI.LINDENLAB.COM:443/cgi-bin/login.cgi",
            "https://login.agni.lindenlab.com.:12043/",
            "https://lindenlab.com/",
            "https://secondlife.com/",
            "https://id.secondlife.com/login",
            "https://simhost-0123.agni.secondlife.io:12043/cap/x",
            "https://secondlife.io",
        ] {
            assert_eq!(GridKind::from_login_uri(uri), SecondLife, "{uri}");
        }
    }

    #[test]
    fn look_alikes_are_guarded_too() {
        for uri in [
            "https://lindenlab.com.evil.example/",
            "https://secondlife.com.example/",
            "https://login.agni.example/",
            "http://aditi.grid.example:8002/",
            "https://notsecondlife.example/",
            "https://mylindenlab.example/",
            "https://secondlife-io.example/",
        ] {
            let kind = GridKind::from_login_uri(uri);
            assert_eq!(kind, Unknown, "{uri}");
            assert!(kind.guarded(), "{uri}");
        }
    }

    #[test]
    fn opensim_hosts() {
        for uri in [
            "http://127.0.0.1:9000/",
            "http://localhost:9000",
            "https://grid.example:8002/",
            "http://172.17.0.1:9300",
            "http://[::1]:9000/",
            "https://linden-lab.example.org/",
        ] {
            assert_eq!(GridKind::from_login_uri(uri), OpenSim, "{uri}");
            assert!(!OpenSim.guarded());
        }
    }

    #[test]
    fn what_does_not_parse_is_guarded() {
        for uri in [
            "",
            "login.agni.lindenlab.com",
            "grid.example:8002",
            "ftp://grid.example/",
            "file:///etc/hosts",
            "http://",
        ] {
            assert_eq!(GridKind::from_login_uri(uri), Unknown, "{uri:?}");
        }
    }

    #[test]
    fn a_subdomain_needs_its_dot() {
        assert!(is_second_life_host("login.agni.lindenlab.com"));
        assert!(is_second_life_host("lindenlab.com"));
        assert!(!is_second_life_host("evillindenlab.com"));
        assert!(!is_second_life_host("lindenlab.com.evil.example"));
        assert!(!is_second_life_host("xsecondlife.io"));
    }

    #[test]
    fn what_comes_later_only_makes_it_stricter() {
        assert_eq!(OpenSim.confirmed(SecondLife), SecondLife);
        assert_eq!(OpenSim.confirmed(Unknown), Unknown);
        assert_eq!(SecondLife.confirmed(OpenSim), SecondLife);
        assert_eq!(Unknown.confirmed(OpenSim), Unknown);
        assert_eq!(OpenSim.confirmed(OpenSim), OpenSim);
        assert_eq!(GridKind::default(), Unknown);
    }

    #[test]
    fn hints_from_the_region() {
        assert_eq!(
            GridKind::from_text("Second Life Server 2026.11.15.123456"),
            SecondLife
        );
        assert_eq!(GridKind::from_text("Second Life RC BlueSteel"), SecondLife);
        assert_eq!(GridKind::from_text("SecondLife"), SecondLife);
        assert_eq!(GridKind::from_text("Agni"), Unknown);
        assert_eq!(
            GridKind::from_text("OpenSim-NGC Tranquillity Release 1.2.0"),
            OpenSim
        );
        assert_eq!(GridKind::from_text("OpenSimulator Server 0.9.3.0"), OpenSim);
        assert_eq!(GridKind::from_text(""), Unknown);
        assert_eq!(GridKind::from_text("an unknown simulator"), OpenSim);
        assert_eq!(
            GridKind::from_url("https://simhost-1.agni.secondlife.io:12043/cap/abc"),
            SecondLife
        );
        assert_eq!(
            GridKind::from_url("http://127.0.0.1:9000/CAPS/abc/"),
            OpenSim
        );
        assert_eq!(GridKind::from_url(""), Unknown);
        assert_eq!(GridKind::from_url("not an address"), Unknown);
        assert_eq!(GridKind::from_url("file:///tmp/capability"), Unknown);
    }

    #[test]
    fn the_tools_refusal() {
        assert_eq!(refusal(["http://127.0.0.1:9000/"]), None);
        let r = refusal(["http://127.0.0.1:9000/", crate::login::SL_MAIN_GRID]).expect("refused");
        assert!(r.contains("login.agni.lindenlab.com"), "{r}");
        assert!(r.contains("Second Life"), "{r}");
        assert!(refusal(["https://secondlife.com.example/"]).is_some());
        assert!(refusal(["not an address"]).is_some());
        assert_eq!(refusal(std::iter::empty::<&str>()), None);
    }
}
