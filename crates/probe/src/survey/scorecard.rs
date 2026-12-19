//! The scorecard: what the survey saw, judged against the releases table, written for the grid's
//! owner. The wording stays neutral: what the grid answered, what a newer release brings from its
//! public notes. It never makes security claims.

use super::releases::{Identified, Platform, Table, against_release, compare, version_in};
use super::tier0::{Tier0, field};
use super::tier1::Tier1;
use super::wire::Call;
use serde_json::{Value, json};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Status {
    Supported,
    Missing,
    Broken,
    Behind,
    Info,
    NotRun,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Status::Supported => "supported",
            Status::Missing => "missing",
            Status::Broken => "broken",
            Status::Behind => "behind",
            Status::Info => "info",
            Status::NotRun => "not run",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub area: &'static str,
    pub check: String,
    pub status: Status,
    pub evidence: String,
}

/// Where the grid's server stands against the newest release the table knows.
#[derive(Debug, Clone, PartialEq)]
pub struct Verdict {
    pub server: Option<String>,
    pub identified: Option<Identified>,
    /// One sentence.
    pub summary: String,
    /// The newest release, when the grid runs an older one.
    pub latest: Option<(String, String)>,
    /// What the releases after the grid's bring, newest last: (version, date, notes).
    pub brings: Vec<(String, String, Vec<String>)>,
}

#[derive(Debug, Clone)]
pub struct Scorecard {
    pub label: String,
    pub grid_name: String,
    pub host: String,
    pub run_date: String,
    pub table_updated: String,
    pub tier1_run: bool,
    /// Why the survey of this grid stopped before its end, when it did.
    pub stopped: Option<String>,
    pub verdict: Verdict,
    /// Owner-facing next steps, derived from the observed version and checks.
    pub actions: Vec<String>,
    pub items: Vec<Item>,
    pub requests: Vec<Call>,
    pub udp_sent: Vec<&'static str>,
}

impl Scorecard {
    pub fn count(&self, status: Status) -> usize {
        self.items.iter().filter(|i| i.status == status).count()
    }
}

fn item(area: &'static str, check: &str, status: Status, evidence: impl Into<String>) -> Item {
    Item {
        area,
        check: check.to_owned(),
        status,
        evidence: evidence.into(),
    }
}

/// The verdict from the simulator's version.
#[cfg(test)]
pub fn verdict(table: &Table, server: Option<&str>) -> Verdict {
    verdict_with_platform(table, server, None)
}

/// The verdict from the simulator's version, with an optional explicit fork/platform selector.
pub fn verdict_with_platform(
    table: &Table,
    server: Option<&str>,
    platform_override: Option<&str>,
) -> Verdict {
    let mut v = Verdict {
        server: server.map(str::to_owned),
        identified: None,
        summary: String::new(),
        latest: None,
        brings: Vec::new(),
    };
    let Some(server) = server.filter(|s| !s.trim().is_empty()) else {
        v.summary = "The server's version is not known (it is given after a login).".into();
        return v;
    };
    let id = match platform_override {
        Some(name) => table
            .platforms
            .iter()
            .find(|platform| platform.id == name || platform.name.eq_ignore_ascii_case(name))
            .map(|platform| Identified {
                platform: platform.name.clone(),
                platform_id: Some(platform.id.clone()),
                version: version_in(server),
            }),
        None => table.identify(server),
    };
    if id.is_none() && platform_override.is_some() {
        v.summary = format!(
            "The requested platform \"{}\" is not in the release table (dated {}).",
            platform_override.unwrap_or_default(),
            table.updated
        );
        return v;
    }
    let Some(id) = id else {
        v.summary = format!(
            "The server calls itself \"{server}\", a platform the release table (dated {}) does not list.",
            table.updated
        );
        return v;
    };
    v.identified = Some(id.clone());
    let Some(platform) = id.platform_id.as_deref().and_then(|p| table.platform(p)) else {
        v.summary = format!(
            "{} {}: the release table has no release data for this platform.",
            id.platform, id.version
        );
        return v;
    };
    let Some(latest) = platform.latest() else {
        v.summary = format!("{} {}: no release listed.", id.platform, id.version);
        return v;
    };
    if id.version.is_empty() {
        v.summary = format!("{}: the version number could not be read.", id.platform);
        return v;
    }
    if against_release(&id.version, &latest.version).is_lt() {
        v.latest = Some((latest.version.clone(), latest.date.clone()));
        v.brings = platform
            .newer_than(&id.version)
            .iter()
            .map(|r| (r.version.clone(), r.date.clone(), r.brings.clone()))
            .collect();
        v.summary = format!(
            "{} {} is older than release {} ({}).",
            platform.name, id.version, latest.version, latest.date
        );
    } else if against_release(&id.version, &latest.version).is_gt() {
        v.summary = format!(
            "{} {} is newer than {}, the newest release in the table dated {}: a release candidate or a development build.",
            platform.name, id.version, latest.version, table.updated
        );
    } else {
        let candidate = platform
            .releases
            .iter()
            .rev()
            .find(|r| r.candidate && compare(&r.version, &id.version).is_gt());
        v.summary = format!(
            "{} {} is current: {} is the newest release in the table dated {}{}.",
            platform.name,
            id.version,
            latest.version,
            table.updated,
            candidate.map_or(String::new(), |c| format!(
                "; {} is a release candidate",
                c.version
            ))
        );
    }
    v
}

/// A versioned feature (the table's key) offered or not.
fn feature(
    table: &Table,
    platform: Option<(&Platform, &str)>,
    key: &str,
    offered: bool,
    evidence: &str,
) -> Item {
    let title = table
        .features
        .iter()
        .find(|(k, _)| k == key)
        .map_or(key.to_owned(), |(_, d)| d.clone());
    if offered {
        return item("viewer features", &title, Status::Supported, evidence);
    }
    let Some((p, version)) = platform.filter(|(_, v)| !v.is_empty()) else {
        return item("viewer features", &title, Status::Missing, "not offered");
    };
    match p.has(key, version) {
        Some(false) => {
            let intro = p.introduced(key).expect("has() found the release");
            item(
                "viewer features",
                &title,
                Status::Behind,
                format!(
                    "not offered; arrives with {} {} ({})",
                    p.name, intro.version, intro.date
                ),
            )
        }
        Some(true) => match p.opt_in(key) {
            Some(setting) => item(
                "viewer features",
                &title,
                Status::Missing,
                format!("not offered; available in this version, turned on by {setting}"),
            ),
            None => item(
                "viewer features",
                &title,
                Status::Missing,
                format!("not offered, though {} {version} includes it", p.name),
            ),
        },
        None => item("viewer features", &title, Status::Missing, "not offered"),
    }
}

fn days(secs: i64) -> i64 {
    secs.div_euclid(86_400)
}

fn owner_actions(
    table: &Table,
    verdict: &Verdict,
    items: &[Item],
    t0: &Tier0,
    stopped: Option<&str>,
) -> Vec<String> {
    let mut actions = Vec::new();
    let mut push = |action: String| {
        if !actions.contains(&action) {
            actions.push(action);
        }
    };

    if let Some(id) = &verdict.identified {
        let platform = id.platform_id.as_deref().and_then(|id| table.platform(id));
        let Some(platform) = platform else {
            push("Identify the exact server fork and add its release data before recommending an upgrade.".into());
            return actions;
        };
        if platform.releases.is_empty() {
            push("Identify the exact fork and version, then compare it with the Tranquillity 1.2 release candidate and backport relevant fixes if needed.".into());
        }
        if !id.version.is_empty() {
            if let Some(latest) = platform.latest()
                && against_release(&id.version, &latest.version).is_lt()
            {
                push(format!(
                    "Update to {} ({}) or later; it includes the fixes listed in this report.",
                    latest.version, latest.date
                ));
            }
            if let Some(candidate) =
                platform.releases.iter().rev().find(|release| {
                    release.candidate && compare(&release.version, &id.version).is_gt()
                })
            {
                push(format!(
                    "Evaluate the {} release candidate ({}): {}",
                    candidate.version,
                    candidate.date,
                    candidate.brings.join("; ")
                ));
            }
        }
        if platform.id == "tranquillity" {
            push("Back up databases and configuration, then test the 1.2 upgrade on a copy of production data.".into());
            push("Review the Groups V2 migration and set the same Groups SecretKey on Robust and every region server.".into());
            push("Set ControlPlaneTrustedHosts and protect /assets and /xinventory with network access controls; the allowlist does not cover those endpoints.".into());
            push(
                "Replace placeholder passwords and keys before exposing servers to other machines."
                    .into(),
            );
        }
    } else {
        push("Identify the exact server fork and version, then add its release data before recommending an upgrade.".into());
    }

    if items.iter().any(|item| item.status == Status::Broken) {
        push("Investigate and fix the broken checks in this report; reproduce them before treating them as confirmed security issues.".into());
    }
    if items.iter().any(|item| item.status == Status::Behind) {
        push("Update or backport the fixes that introduced the missing capabilities.".into());
    }
    if t0.tls.values().any(|check| !check.accepted) {
        push("Review or replace the TLS certificate and endpoint configuration.".into());
    }
    if !t0.mixed_schemes.is_empty() {
        push(
            "Make HTTP/HTTPS endpoint configuration consistent; prefer HTTPS for public grids."
                .into(),
        );
    }
    if stopped.is_some() {
        push("Review the stopped check and grid identity before running further probes.".into());
    }
    actions
}

/// The scorecard of one grid.
#[cfg(test)]
pub fn build(
    table: &Table,
    label: &str,
    login_uri: &str,
    run_date: &str,
    now: i64,
    t0: &Tier0,
    t1: Option<&Tier1>,
    stopped: Option<String>,
) -> Scorecard {
    build_with_platform(
        table, label, login_uri, run_date, now, t0, t1, stopped, None,
    )
}

pub fn build_with_platform(
    table: &Table,
    label: &str,
    login_uri: &str,
    run_date: &str,
    now: i64,
    t0: &Tier0,
    t1: Option<&Tier1>,
    stopped: Option<String>,
    platform: Option<&str>,
) -> Scorecard {
    let mut items = Vec::new();
    // tier 0
    match &t0.grid_info_source {
        Ok(src) => items.push(item(
            "public",
            "grid info",
            Status::Supported,
            format!("{src}: {} fields", t0.grid_info.len()),
        )),
        Err(e) => items.push(item("public", "grid info", Status::Broken, e.clone())),
    }
    if let Some(json) = t0.json_grid_info {
        items.push(item(
            "public",
            "json_grid_info",
            if json {
                Status::Supported
            } else {
                Status::Missing
            },
            if json { "answers" } else { "no JSON grid info" },
        ));
    }
    for (key, example) in [
        ("gridname", "the lost continent of hippo"),
        ("gridnick", "hippogrid"),
    ] {
        if field(&t0.grid_info, key).is_some_and(|v| v.eq_ignore_ascii_case(example)) {
            items.push(item(
                "public",
                &format!("grid info {key}"),
                Status::Missing,
                format!("still OpenSim's example value \"{example}\""),
            ));
        }
    }
    match &t0.login_reachable {
        Ok(ms) => items.push(item(
            "public",
            "login address reachable",
            Status::Supported,
            format!("answered in {ms} ms"),
        )),
        Err(e) => items.push(item(
            "public",
            "login address reachable",
            Status::Broken,
            e.clone(),
        )),
    }
    let advertised = field(&t0.grid_info, "gatekeeper").is_some();
    items.push(item(
        "hypergrid",
        "gatekeeper advertised",
        if advertised {
            Status::Supported
        } else {
            Status::Missing
        },
        if advertised {
            format!("grid info: {}", super::wire::host(&t0.gatekeeper))
        } else {
            "no gatekeeper in the grid info".into()
        },
    ));
    match &t0.helo {
        Ok(h) => items.push(item(
            "hypergrid",
            "helo",
            Status::Supported,
            format!("X-Handlers-Provided: {h}"),
        )),
        Err(e) => items.push(item(
            "hypergrid",
            "helo",
            if advertised {
                Status::Broken
            } else {
                Status::Missing
            },
            e.clone(),
        )),
    }
    for link in &t0.links {
        let what = format!(
            "link to {} via {}",
            if link.region.is_empty() {
                "the default region"
            } else {
                &link.region
            },
            link.gatekeeper
        );
        match (&link.link, &link.get) {
            (Ok(name), Some(Ok(region))) => items.push(item(
                "hypergrid",
                &what,
                Status::Supported,
                format!(
                    "link_region: {name} ({} ms); get_region: {region} ({} ms)",
                    link.link_ms, link.get_ms
                ),
            )),
            (Err(e), _) if link.own_default && e.starts_with("link_region refused") => {
                items.push(item(
                    "hypergrid",
                    "default region for Hypergrid visitors",
                    Status::Missing,
                    format!("{e} (no region name given)"),
                ));
            }
            (Ok(_), Some(Err(e))) | (Err(e), _) => {
                items.push(item("hypergrid", &what, Status::Broken, e.clone()));
            }
            (Ok(name), None) => items.push(item(
                "hypergrid",
                &what,
                Status::Broken,
                format!("link_region: {name}; get_region not asked"),
            )),
        }
    }
    for (host, check) in &t0.tls {
        let cert = check.certificate.as_ref();
        let left = cert.map(|c| days(c.not_after - now));
        let until = cert.map_or(String::new(), |c| {
            format!(" valid until {}", super::tls::date(c.not_after))
        });
        if !check.accepted {
            items.push(item(
                "transport",
                &format!("certificate of {host}"),
                Status::Broken,
                format!(
                    "not accepted: {}{until}",
                    check.error.as_deref().unwrap_or("unknown reason")
                ),
            ));
        } else if left.is_some_and(|d| d < 0) {
            items.push(item(
                "transport",
                &format!("certificate of {host}"),
                Status::Broken,
                format!("expired:{until}"),
            ));
        } else if let Some(d) = left.filter(|d| *d <= 30) {
            items.push(item(
                "transport",
                &format!("certificate of {host}"),
                Status::Info,
                format!("accepted;{until}, {d} days left: renewal due soon"),
            ));
        } else {
            items.push(item(
                "transport",
                &format!("certificate of {host}"),
                Status::Supported,
                format!("accepted;{until}"),
            ));
        }
    }
    let scheme = reqwest::Url::parse(login_uri)
        .map(|u| u.scheme().to_owned())
        .unwrap_or_default();
    items.push(item(
        "transport",
        "login address scheme",
        Status::Info,
        if scheme == "https" {
            "https"
        } else {
            "http (no TLS)"
        },
    ));
    if !t0.mixed_schemes.is_empty() {
        let list: Vec<String> = t0
            .mixed_schemes
            .iter()
            .map(|(k, s)| format!("{k} ({s})"))
            .collect();
        items.push(item(
            "transport",
            "addresses in the grid info",
            Status::Info,
            format!(
                "scheme differs from the login's ({scheme}): {}",
                list.join(", ")
            ),
        ));
    }

    // tier 1
    let server = t1.and_then(|t| t.region.version.clone());
    let verdict = verdict_with_platform(table, server.as_deref(), platform);
    let platform = verdict.identified.as_ref().and_then(|id| {
        Some((
            table.platform(id.platform_id.as_deref()?)?,
            id.version.as_str(),
        ))
    });
    let mut tier1_run = false;
    match t1 {
        None => items.push(item(
            "login",
            "viewer login",
            Status::NotRun,
            "no account given: only what is public was surveyed",
        )),
        Some(t) => match &t.login {
            None => {}
            Some(Err(e)) => items.push(item(
                "login",
                "viewer login",
                Status::NotRun,
                format!("refused: {e}"),
            )),
            Some(Ok(l)) => {
                tier1_run = true;
                items.push(item(
                    "login",
                    "viewer login",
                    Status::Supported,
                    format!("{} ms, {} fields in the reply", t.login_ms, l.keys.len()),
                ));
                for (key, what) in [
                    ("inventory-skeleton", "inventory skeleton"),
                    ("inventory-lib-root", "library"),
                    ("buddy-list", "friends list"),
                    ("map-server-url", "map server"),
                    ("search", "search"),
                    ("destination_guide_url", "destination guide"),
                    ("currency", "currency"),
                    ("max-agent-groups", "group limit"),
                ] {
                    let present = l.keys.contains(key);
                    let value = l.values.get(key);
                    let evidence = match (present, value) {
                        (true, Some(v)) => format!("{key}: {v}"),
                        (true, None) if key == "inventory-skeleton" => {
                            format!("{} folders", l.skeleton)
                        }
                        (true, None) => format!("{key} in the reply"),
                        (false, _) => format!("no {key} in the reply"),
                    };
                    items.push(item(
                        "login",
                        what,
                        if present {
                            Status::Supported
                        } else {
                            Status::Missing
                        },
                        evidence,
                    ));
                }
                if let Some(e) = &t.caps_error {
                    items.push(item(
                        "capabilities",
                        "seed capability",
                        Status::Broken,
                        e.clone(),
                    ));
                } else {
                    items.push(item(
                        "capabilities",
                        "seed capability",
                        Status::Supported,
                        format!("{} of {} asked granted", t.caps_granted.len(), t.caps_asked),
                    ));
                    if !l.seed_scheme.is_empty()
                        && t.cap_schemes.iter().any(|s| *s != l.seed_scheme)
                    {
                        items.push(item(
                            "transport",
                            "capability addresses",
                            Status::Info,
                            format!("schemes {:?}, seed on {}", t.cap_schemes, l.seed_scheme),
                        ));
                    }
                }
                let has = |c: &str| t.caps_granted.contains(c);
                let features = t.simulator_features.as_ref().and_then(|f| f.as_ref().ok());
                let ssb_flag = t
                    .region
                    .handshake
                    .as_ref()
                    .and_then(|h| h.protocols)
                    .is_some_and(|p| p & 1 != 0);
                if t.caps_error.is_none() {
                    for (key, offered, evidence) in [
                        (
                            "ais",
                            has("InventoryAPIv3"),
                            format!(
                                "InventoryAPIv3 {}, LibraryAPIv3 {}",
                                yes(has("InventoryAPIv3")),
                                yes(has("LibraryAPIv3"))
                            ),
                        ),
                        (
                            "ssb",
                            has("UpdateAvatarAppearance") && ssb_flag,
                            format!(
                                "UpdateAvatarAppearance {}, region protocol flag {}",
                                yes(has("UpdateAvatarAppearance")),
                                yes(ssb_flag)
                            ),
                        ),
                        (
                            "pbr",
                            has("ModifyMaterialParams"),
                            format!("ModifyMaterialParams {}", yes(has("ModifyMaterialParams"))),
                        ),
                        (
                            "eep",
                            has("ExtEnvironment"),
                            format!("ExtEnvironment {}", yes(has("ExtEnvironment"))),
                        ),
                        (
                            "getmesh2",
                            has("GetMesh2"),
                            format!("GetMesh2 {}", yes(has("GetMesh2"))),
                        ),
                        (
                            "viewerasset",
                            has("ViewerAsset"),
                            format!("ViewerAsset {}", yes(has("ViewerAsset"))),
                        ),
                        (
                            "animesh",
                            features.is_some_and(|f| f.get("AnimatedObjects").is_some()),
                            "SimulatorFeatures AnimatedObjects".into(),
                        ),
                        (
                            "bom",
                            features.is_some_and(|f| f["BakesOnMeshEnabled"] == Value::Bool(true)),
                            "SimulatorFeatures BakesOnMeshEnabled".into(),
                        ),
                    ] {
                        items.push(feature(table, platform, key, offered, &evidence));
                    }
                    for (cap, what) in [
                        ("FetchInventoryDescendents2", "inventory fetch over HTTP"),
                        ("FetchLibDescendents2", "library fetch over HTTP"),
                        ("EventQueueGet", "event queue"),
                        ("GetDisplayNames", "display names"),
                        ("NewFileAgentInventory", "uploads"),
                        ("MeshUploadFlag", "mesh upload rights check"),
                        ("RenderMaterials", "materials (normal and specular maps)"),
                        ("ProvisionVoiceAccountRequest", "voice"),
                        ("GroupMemberData", "group member lists over HTTP"),
                        ("AgentPreferences", "agent preferences"),
                    ] {
                        items.push(item(
                            "capabilities",
                            what,
                            if has(cap) {
                                Status::Supported
                            } else {
                                Status::Missing
                            },
                            format!("{cap} {}", yes(has(cap))),
                        ));
                    }
                }
                match &t.simulator_features {
                    None if t.caps_error.is_none() => items.push(item(
                        "region",
                        "SimulatorFeatures",
                        Status::Missing,
                        "capability not granted",
                    )),
                    None => {}
                    Some(Err(e)) => items.push(item(
                        "region",
                        "SimulatorFeatures",
                        Status::Broken,
                        e.clone(),
                    )),
                    Some(Ok(f)) => {
                        let keys = f.as_object().map_or(0, serde_json::Map::len);
                        items.push(item(
                            "region",
                            "SimulatorFeatures",
                            Status::Supported,
                            format!("{keys} entries"),
                        ));
                        let extras = &f["OpenSimExtras"];
                        for (k, what) in [
                            ("MeshRezEnabled", "mesh"),
                            ("PhysicsMaterialsEnabled", "physics materials"),
                            ("MaxAgentAttachments", "attachment limit"),
                        ] {
                            if let Some(val) = f.get(k) {
                                items.push(item(
                                    "region",
                                    what,
                                    Status::Info,
                                    format!("{k}: {val}"),
                                ));
                            }
                        }
                        if let Some(e) = extras.get("ExportSupported") {
                            items.push(item(
                                "region",
                                "export permission",
                                Status::Info,
                                format!("OpenSimExtras ExportSupported: {e}"),
                            ));
                        }
                    }
                }
                let r = &t.region;
                match (&r.version, r.arrival_ms) {
                    (Some(v), Some(ms)) => items.push(item(
                        "region",
                        "arrival",
                        Status::Supported,
                        format!("AgentMovementComplete in {ms} ms; simulator: {v}"),
                    )),
                    (Some(v), None) => items.push(item(
                        "region",
                        "arrival",
                        Status::Supported,
                        format!("simulator: {v}"),
                    )),
                    (None, _) => items.push(item(
                        "region",
                        "arrival",
                        Status::Broken,
                        t.stopped
                            .clone()
                            .unwrap_or_else(|| "no AgentMovementComplete".into()),
                    )),
                }
                if let Some(h) = &r.handshake {
                    items.push(item(
                        "region",
                        "region handshake",
                        Status::Info,
                        format!(
                            "product \"{}\"{}, access {}, flags 0x{:08x}",
                            if h.product_name.is_empty() {
                                "(none)"
                            } else {
                                &h.product_name
                            },
                            if h.product_sku.is_empty() {
                                String::new()
                            } else {
                                format!(" ({})", h.product_sku)
                            },
                            access(h.sim_access),
                            h.region_flags
                        ),
                    ));
                }
                if let Some(ri) = &r.region_info {
                    items.push(item(
                        "region",
                        "region info",
                        Status::Info,
                        format!(
                            "max avatars {} (hard {}), hard object limit {}",
                            ri.max_agents, ri.hard_max_agents, ri.hard_max_objects
                        ),
                    ));
                }
                match &t.logout {
                    Some(Ok(ms)) => items.push(item(
                        "login",
                        "logout",
                        Status::Supported,
                        format!("LogoutReply in {ms} ms"),
                    )),
                    Some(Err(e)) => items.push(item("login", "logout", Status::Broken, e.clone())),
                    None => {}
                }
            }
        },
    }
    // the version
    let version_status = if !verdict.brings.is_empty() {
        Status::Behind
    } else if verdict.identified.is_some() {
        Status::Info
    } else {
        Status::NotRun
    };
    items.insert(
        0,
        item(
            "version",
            "server version",
            version_status,
            verdict.summary.clone(),
        ),
    );
    let grid_name = field(&t0.grid_info, "gridname").unwrap_or(label).to_owned();
    let actions = owner_actions(table, &verdict, &items, t0, stopped.as_deref());
    Scorecard {
        label: label.to_owned(),
        grid_name,
        host: super::wire::host(login_uri),
        run_date: run_date.to_owned(),
        table_updated: table.updated.clone(),
        tier1_run,
        stopped,
        verdict,
        actions,
        items,
        requests: Vec::new(),
        udp_sent: t1.map(|t| t.udp_sent.clone()).unwrap_or_default(),
    }
}

fn yes(b: bool) -> &'static str {
    if b { "granted" } else { "not granted" }
}

/// SimAccess (llregionflags.h): PG 13, Mature 21, Adult 42.
fn access(a: u8) -> String {
    match a {
        13 => "General".into(),
        21 => "Moderate".into(),
        42 => "Adult".into(),
        n => format!("{n}"),
    }
}

fn md_cell(s: &str) -> String {
    s.replace('|', "\\|").replace('\n', " ")
}

pub fn markdown(s: &Scorecard) -> String {
    let mut o = String::new();
    o.push_str(&format!("# Grid survey: {}\n\n", md_cell(&s.grid_name)));
    o.push_str(&format!(
        "- Grid: {} (login host `{}`)\n- Run: {} by Ferrobot's read-only grid survey ({})\n- Release data dated {}\n",
        md_cell(&s.label),
        s.host,
        s.run_date,
        if s.tier1_run {
            "public checks and one ordinary login"
        } else {
            "public checks only"
        },
        s.table_updated
    ));
    if let Some(v) = &s.verdict.server {
        o.push_str(&format!("- Server: `{}`\n", md_cell(v)));
    }
    o.push_str(&format!("\n**{}**\n\n", s.verdict.summary));
    o.push_str(&format!(
        "Supported {} · missing {} · broken {} · behind {} · info {}\n\n",
        s.count(Status::Supported),
        s.count(Status::Missing),
        s.count(Status::Broken),
        s.count(Status::Behind),
        s.count(Status::Info)
    ));
    if !s.actions.is_empty() {
        o.push_str("\n## Owner actions\n\nThese are recommended next steps based on the observed evidence.\n\n");
        for (index, action) in s.actions.iter().enumerate() {
            o.push_str(&format!("{}. {}\n", index + 1, md_cell(action)));
        }
        o.push('\n');
    }
    if let Some(why) = &s.stopped {
        o.push_str(&format!("The survey stopped early: {}\n\n", md_cell(why)));
    }
    o.push_str("| Area | Check | Status | Evidence |\n|---|---|---|---|\n");
    for i in &s.items {
        o.push_str(&format!(
            "| {} | {} | {} | {} |\n",
            i.area,
            md_cell(&i.check),
            i.status.label(),
            md_cell(&i.evidence)
        ));
    }
    if let Some((latest, date)) = &s.verdict.latest {
        o.push_str(&format!(
            "\n## Updating to {latest} ({date}) brings\n\nFrom the public release notes:\n\n"
        ));
        for (version, date, notes) in &s.verdict.brings {
            o.push_str(&format!("- **{version}** ({date})\n"));
            for n in notes {
                o.push_str(&format!("  - {n}\n"));
            }
        }
    }
    o.push_str(
        "\n## What the survey asked\n\n| Request | Host | Status | ms |\n|---|---|---|---|\n",
    );
    for c in &s.requests {
        o.push_str(&format!(
            "| {} | `{}` | {} | {} |\n",
            c.op.name(),
            c.host,
            c.status.map_or_else(
                || md_cell(c.error.as_deref().unwrap_or("-")),
                |s| s.to_string()
            ),
            c.ms
        ));
    }
    if !s.udp_sent.is_empty() {
        o.push_str(&format!(
            "\nUDP messages sent: {}.\n",
            s.udp_sent.join(", ")
        ));
    }
    o.push_str(
        "\n## About this survey\n\nThe survey reads what any visitor's viewer is shown: the public grid info, the \
         Hypergrid gatekeeper's answers and, with an account, one ordinary login and logout. The default \
         survey changes nothing on the grid: no objects, inventory, chat or money; link_region is used only \
         when explicitly requested. \"Missing\" means the grid did not offer it when \
         asked; that may be a deliberate choice. \"Behind\" compares the server's version with the release \
         data's date shown above.\n",
    );
    o
}

pub fn json(s: &Scorecard) -> Value {
    json!({
        "grid": s.label,
        "grid_name": s.grid_name,
        "host": s.host,
        "run_date": s.run_date,
        "release_data_updated": s.table_updated,
        "login_run": s.tier1_run,
        "stopped": s.stopped,
        "server": s.verdict.server,
        "platform": s.verdict.identified.as_ref().map(|i| i.platform.clone()),
        "version": s.verdict.identified.as_ref().map(|i| i.version.clone()),
        "verdict": s.verdict.summary,
        "actions": s.actions,
        "latest": s.verdict.latest.as_ref().map(|(v, d)| json!({"version": v, "date": d})),
        "brings": s.verdict.brings.iter().map(|(v, d, n)| json!({"version": v, "date": d, "notes": n})).collect::<Vec<_>>(),
        "counts": {
            "supported": s.count(Status::Supported),
            "missing": s.count(Status::Missing),
            "broken": s.count(Status::Broken),
            "behind": s.count(Status::Behind),
            "info": s.count(Status::Info),
        },
        "items": s.items.iter().map(|i| json!({
            "area": i.area, "check": i.check, "status": i.status.label(), "evidence": i.evidence,
        })).collect::<Vec<_>>(),
        "requests": s.requests.iter().map(|c| json!({
            "request": c.op.name(), "host": c.host, "status": c.status, "ms": c.ms, "error": c.error,
        })).collect::<Vec<_>>(),
        "udp_sent": s.udp_sent,
    })
}

/// One page across the grids surveyed.
pub fn summary_markdown(cards: &[Scorecard], run_date: &str, table_updated: &str) -> String {
    let mut o = format!(
        "# Grid survey summary\n\nRun {run_date} · release data dated {table_updated} · {} grid(s)\n\n\
         | Grid | Server | Verdict | Supported | Missing | Broken | Behind |\n|---|---|---|---|---|---|---|\n",
        cards.len()
    );
    for c in cards {
        let server = c.verdict.identified.as_ref().map_or_else(
            || "unknown".into(),
            |i| format!("{} {}", i.platform, i.version),
        );
        o.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} | {} |\n",
            md_cell(&c.label),
            md_cell(&server),
            md_cell(&c.verdict.summary),
            c.count(Status::Supported),
            c.count(Status::Missing),
            c.count(Status::Broken),
            c.count(Status::Behind)
        ));
    }
    o
}

pub fn summary_json(cards: &[Scorecard], run_date: &str, table_updated: &str) -> Value {
    json!({
        "run_date": run_date,
        "release_data_updated": table_updated,
        "grids": cards.iter().map(|c| json!({
            "grid": c.label,
            "host": c.host,
            "server": c.verdict.server,
            "verdict": c.verdict.summary,
            "supported": c.count(Status::Supported),
            "missing": c.count(Status::Missing),
            "broken": c.count(Status::Broken),
            "behind": c.count(Status::Behind),
        })).collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::survey::tier1::{Handshake, LoginFacts, RegionFacts};

    fn t0() -> Tier0 {
        Tier0 {
            grid_info: vec![
                ("gridname".into(), "Some Grid".into()),
                ("gatekeeper".into(), "http://grid.example:8002/".into()),
            ],
            grid_info_source: Ok("get_grid_info".into()),
            json_grid_info: Some(true),
            login_reachable: Ok(12),
            gatekeeper: "http://grid.example:8002/".into(),
            helo: Ok("opensim-robust".into()),
            ..Tier0::default()
        }
    }

    fn t1(version: &str, caps: &[&str]) -> Tier1 {
        Tier1 {
            login: Some(Ok(LoginFacts {
                keys: ["inventory-skeleton", "buddy-list"]
                    .iter()
                    .map(|s| (*s).to_owned())
                    .collect(),
                ..LoginFacts::default()
            })),
            caps_asked: 130,
            caps_granted: caps.iter().map(|s| (*s).to_owned()).collect(),
            region: RegionFacts {
                version: Some(version.into()),
                arrival_ms: Some(300),
                handshake: Some(Handshake::default()),
                ..RegionFacts::default()
            },
            logout: Some(Ok(40)),
            ..Tier1::default()
        }
    }

    fn status_of<'a>(card: &'a Scorecard, check: &str) -> &'a Item {
        card.items
            .iter()
            .find(|i| i.check.contains(check))
            .unwrap_or_else(|| panic!("no {check} in {:?}", card.items))
    }

    #[test]
    fn an_old_opensim_is_behind_and_told_what_updating_brings() {
        let table = Table::built_in();
        let card = build(
            &table,
            "some",
            "http://grid.example:8002/",
            "2026-12-10",
            0,
            &t0(),
            Some(&t1(
                "OpenSim 0.9.2.2 Release",
                &["GetMesh2", "ViewerAsset", "ExtEnvironment"],
            )),
            None,
        );
        assert_eq!(status_of(&card, "server version").status, Status::Behind);
        assert!(
            card.verdict.summary.contains("older than release 0.9.3.0"),
            "{}",
            card.verdict.summary
        );
        assert_eq!(status_of(&card, "PBR").status, Status::Behind);
        assert!(status_of(&card, "PBR").evidence.contains("0.9.3.0"));
        assert_eq!(status_of(&card, "Environment").status, Status::Supported);
        // core has no AIS in any release: missing, not behind
        assert_eq!(status_of(&card, "AIS").status, Status::Missing);
        let md = markdown(&card);
        assert!(md.contains("## Updating to 0.9.3.0"), "{md}");
        assert!(md.contains("PBR (glTF) materials"), "{md}");
    }

    #[test]
    fn tranquillity_versions() {
        let table = Table::built_in();
        let all = [
            "GetMesh2",
            "ViewerAsset",
            "ExtEnvironment",
            "ModifyMaterialParams",
        ];
        let old = build(
            &table,
            "a",
            "http://g/",
            "d",
            0,
            &t0(),
            Some(&t1("OpenSim-NGC Tranquillity Release 1.0.49.12+abc", &all)),
            None,
        );
        assert_eq!(status_of(&old, "AIS").status, Status::Behind);
        assert!(old.verdict.summary.contains("older than release 1.1.3"));
        let brought: Vec<&str> = old
            .verdict
            .brings
            .iter()
            .map(|(v, _, _)| v.as_str())
            .collect();
        assert_eq!(brought, ["1.1", "1.1.2", "1.1.3"]);
        // 1.1 without AIS turned on: missing, with the setting
        let current = build(
            &table,
            "b",
            "http://g/",
            "d",
            0,
            &t0(),
            Some(&t1("OpenSim-NGC Tranquillity Release 1.1.3.7+abc", &all)),
            None,
        );
        assert_eq!(status_of(&current, "server version").status, Status::Info);
        assert!(current.verdict.summary.contains("is current"));
        assert!(
            current
                .verdict
                .summary
                .contains("1.2 is a release candidate")
        );
        let ais = status_of(&current, "AIS");
        assert_eq!(ais.status, Status::Missing);
        assert!(ais.evidence.contains("[AIS] Enabled = true"));
        let pre = build(
            &table,
            "c",
            "http://g/",
            "d",
            0,
            &t0(),
            Some(&t1("OpenSim-NGC Tranquillity 0.9.3.9441", &all)),
            None,
        );
        assert!(pre.verdict.summary.contains("older than release 1.1.3"));
        assert_eq!(
            pre.verdict.brings.first().map(|b| b.0.as_str()),
            Some("1.0")
        );
    }

    #[test]
    fn without_a_login_the_version_is_not_known() {
        let card = build(
            &Table::built_in(),
            "x",
            "https://g/",
            "d",
            0,
            &t0(),
            None,
            None,
        );
        assert_eq!(status_of(&card, "server version").status, Status::NotRun);
        assert_eq!(status_of(&card, "viewer login").status, Status::NotRun);
    }

    #[test]
    fn broken_public_parts() {
        let mut t = t0();
        t.grid_info_source = Err("get_grid_info: HTTP 500".into());
        t.helo = Err("HTTP 404, no X-Handlers-Provided".into());
        t.links.push(crate::survey::tier0::HgLink {
            gatekeeper: "grid.example:8002".into(),
            region: String::new(),
            link: Err("link_region refused: region not found".into()),
            ..Default::default()
        });
        t.tls.insert(
            "grid.example".into(),
            crate::survey::tier0::TlsCheck {
                accepted: false,
                error: Some("invalid peer certificate: Expired".into()),
                certificate: None,
            },
        );
        let card = build(
            &Table::built_in(),
            "x",
            "https://grid.example/",
            "d",
            0,
            &t,
            None,
            None,
        );
        assert_eq!(status_of(&card, "grid info").status, Status::Broken);
        assert_eq!(status_of(&card, "helo").status, Status::Broken);
        assert_eq!(
            status_of(&card, "link to the default region").status,
            Status::Broken
        );
        assert_eq!(status_of(&card, "certificate").status, Status::Broken);
    }

    /// What goes to a grid's owner states facts and versions, never a security claim.
    #[test]
    fn the_wording_stays_neutral() {
        let table = Table::built_in();
        let card = build(
            &table,
            "x",
            "http://g/",
            "d",
            0,
            &t0(),
            Some(&t1("OpenSim 0.9.0.1 Release", &[])),
            None,
        );
        let text = format!("{}{}", markdown(&card), json(&card)).to_ascii_lowercase();
        for word in [
            "vulnerab",
            "exploit",
            "insecure",
            "cve",
            "attack",
            "unsafe",
            "security hole",
        ] {
            assert!(!text.contains(word), "\"{word}\" in the report");
        }
        let table_text = super::super::releases::BUILT_IN.to_ascii_lowercase();
        for word in ["vulnerab", "exploit", "cve-", "attack"] {
            assert!(!table_text.contains(word), "\"{word}\" in the release data");
        }
    }

    #[test]
    fn no_default_hypergrid_region_is_a_choice() {
        let mut t = t0();
        t.links.push(crate::survey::tier0::HgLink {
            gatekeeper: "grid.example:8002".into(),
            link: Err("link_region refused".into()),
            own_default: true,
            ..Default::default()
        });
        let card = build(&Table::built_in(), "x", "http://g/", "d", 0, &t, None, None);
        let i = status_of(&card, "default region for Hypergrid visitors");
        assert_eq!(i.status, Status::Missing);
        t.grid_info.push(("gridnick".into(), "hippogrid".into()));
        let card = build(&Table::built_in(), "x", "http://g/", "d", 0, &t, None, None);
        assert_eq!(
            status_of(&card, "grid info gridnick").status,
            Status::Missing
        );
    }

    #[test]
    fn a_build_newer_than_the_newest_release() {
        let v = verdict(
            &Table::built_in(),
            Some("OpenSim-NGC Tranquillity Release 1.2.281+c533fbe977 (X64/Unix/DotNet)"),
        );
        assert!(v.summary.contains("newer than 1.1.3"), "{}", v.summary);
        assert!(v.brings.is_empty());
    }

    #[test]
    fn owner_actions_include_upgrade_and_candidate() {
        let table = Table::built_in();
        let card = build(
            &table,
            "x",
            "http://g/",
            "d",
            0,
            &t0(),
            Some(&t1("OpenSim-NGC Tranquillity Release 1.0.49.12+abc", &[])),
            None,
        );
        assert!(
            card.actions
                .iter()
                .any(|action| action.contains("Update to 1.1.3")),
            "{:?}",
            card.actions
        );
        assert!(
            card.actions
                .iter()
                .any(|action| action.contains("1.2 release candidate")),
            "{:?}",
            card.actions
        );
        assert!(markdown(&card).contains("## Owner actions"));
        assert!(json(&card)["actions"].is_array());
    }

    #[test]
    fn platform_override_selects_the_fork() {
        let table = Table::built_in();
        let identified =
            verdict_with_platform(&table, Some("custom build 1.0"), Some("tranquillity"));
        assert_eq!(
            identified
                .identified
                .as_ref()
                .map(|id| id.platform_id.as_deref()),
            Some(Some("tranquillity"))
        );
        let unknown = verdict_with_platform(&table, Some("custom build"), Some("not-a-platform"));
        assert!(unknown.summary.contains("not in the release table"));

        let fork = verdict_with_platform(&table, Some("custom build"), Some("cinder-tranquillity"));
        assert_eq!(
            fork.identified.as_ref().map(|id| id.platform_id.as_deref()),
            Some(Some("cinder-tranquillity"))
        );
        let card = build_with_platform(
            &table,
            "fork",
            "http://g/",
            "d",
            0,
            &t0(),
            Some(&t1("custom build 1.0", &[])),
            None,
            Some("cinder-tranquillity"),
        );
        assert!(
            card.actions
                .iter()
                .any(|action| action
                    .contains("compare it with the Tranquillity 1.2 release candidate")),
            "{:?}",
            card.actions
        );
    }

    #[test]
    fn the_summary_page() {
        let table = Table::built_in();
        let a = build(
            &table,
            "a",
            "http://a/",
            "2026-12-10",
            0,
            &t0(),
            Some(&t1("OpenSim 0.9.2.2 Release", &[])),
            None,
        );
        let b = build(&table, "b", "http://b/", "2026-12-10", 0, &t0(), None, None);
        let md = summary_markdown(&[a.clone(), b.clone()], "2026-12-10", &table.updated);
        assert!(md.contains("Run 2026-12-10"));
        assert!(md.contains("| a | OpenSimulator 0.9.2.2 |"));
        assert!(md.contains("| b | unknown |"));
        let js = summary_json(&[a, b], "2026-12-10", &table.updated);
        assert_eq!(js["grids"].as_array().map(Vec::len), Some(2));
    }
}
