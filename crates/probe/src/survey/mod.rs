//! `ferro-probe survey`: a read-only survey of OpenSim grids, for their owners. What any visitor
//! sees (tier 0), and with an account one ordinary login and logout (tier 1), judged against a
//! dated table of releases. One scorecard per grid, Markdown and JSON, and a summary page.
//!
//! Never Second Life: every address is put through the grid guard (ferro_client::grid) before
//! any traffic, and what the grid says of itself (its grid info, the seed's host, the
//! simulator's version) stops the survey when it says Second Life.
//!
//! Tier 2, functional tests (rezzing, scripts, uploads), is not here: it needs the grid owner's
//! written permission and a region named for it. It would be a third module beside tier0 and
//! tier1, run only with an explicit option that names the permission (see TASKS.md).

mod releases;
mod scorecard;
mod tier0;
mod tier1;
mod tls;
mod viewer;
mod wire;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

pub const USAGE: &str = "\
ferro-probe survey: a read-only survey of OpenSim grids, a scorecard for their owners

  ferro-probe survey --grid URI [--user NAME (--password-file FILE | --password-env VAR)]
                     [--label NAME] [--hg GATE] [options]
  ferro-probe survey --grids FILE [options]

  OpenSim grids only: an address of Second Life (or one that may be) is refused before any
  traffic, and a grid whose info says Second Life is left at once. Nothing turns that off.

  --grid URI            the grid's login address (its get_grid_info is read from there)
  --label NAME          the grid's name in the reports (its gridname, else its host)
  --platform NAME       optional fork/platform selector for the release table
  --user NAME           an account on the grid, \"First Last\": one ordinary login, then logout
  --password-file FILE  a file holding the account's password (never printed)
  --password-env VAR    or the environment variable that holds it
  --start last|home     where the login asks to arrive (last)
  --hg GATE             a Hypergrid gatekeeper for the optional link_region/get_region check:
                        host:port[:Region] (repeatable; requires --allow-link-region)
  --allow-link-region   explicitly permit the state-changing link_region check (off by default;
                        with this option the survey is not read-only)
  --grids FILE          several grids: sections of key = value (see below)
  --out DIR             where the scorecards go (survey-YYYY-MM-DD)
  --channel NAME        the login's channel (Ferrobot Grid Survey)
  --user-agent TEXT     the HTTP User-Agent (Ferrobot-GridSurvey/<version> (read-only survey))
  --interval-ms N       at least this long between two requests to a grid (1000)
  --timeout SECS        for each request (20)
  --releases FILE       the release table to judge versions by (the built-in one)

  A grids file:
    [Some Grid]
    login = https://grid.example:8002/
    platform = tranquillity
    user = First Last
    password_file = /home/me/.secrets/somegrid
    hg = other.example:8002:Welcome
";

/// Where the account's password is.
#[derive(Debug, Clone, PartialEq)]
pub enum Secret {
    File(PathBuf),
    Env(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Grid {
    pub label: Option<String>,
    pub login_uri: String,
    /// Optional explicit fork/platform selector for the release table.
    pub platform: Option<String>,
    pub user: Option<String>,
    pub password: Option<Secret>,
    pub start: String,
    pub hg: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Options {
    pub grids: Vec<Grid>,
    pub out: Option<PathBuf>,
    pub channel: String,
    pub user_agent: String,
    pub interval: Duration,
    pub timeout: Duration,
    pub releases: Option<PathBuf>,
    /// Explicit permission for the state-changing link_region operation. Always false by default.
    pub allow_link_region: bool,
}

fn new_grid(login_uri: String) -> Grid {
    Grid {
        label: None,
        login_uri,
        platform: None,
        user: None,
        password: None,
        start: "last".into(),
        hg: Vec::new(),
    }
}

/// A grids file: `[Label]` sections of `key = value`; `#` and `;` start comments.
pub fn parse_grids_file(text: &str) -> Result<Vec<Grid>, String> {
    let mut grids: Vec<Grid> = Vec::new();
    for (n, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if let Some(label) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            let mut g = new_grid(String::new());
            g.label = Some(label.trim().to_owned());
            grids.push(g);
            continue;
        }
        let (k, v) = line
            .split_once('=')
            .ok_or(format!("line {}: key = value expected", n + 1))?;
        let g = grids
            .last_mut()
            .ok_or(format!("line {}: before any [grid] section", n + 1))?;
        let v = v.trim().to_owned();
        match k.trim() {
            "login" => g.login_uri = v,
            "platform" => g.platform = Some(v),
            "user" => g.user = Some(v),
            "password_file" => g.password = Some(Secret::File(v.into())),
            "password_env" => g.password = Some(Secret::Env(v)),
            "start" => g.start = v,
            "hg" => g.hg.push(v),
            other => return Err(format!("line {}: unknown key {other}", n + 1)),
        }
    }
    for g in &grids {
        check_grid(g)?;
    }
    Ok(grids)
}

fn check_grid(g: &Grid) -> Result<(), String> {
    let name = g.label.as_deref().unwrap_or(&g.login_uri);
    if g.login_uri.is_empty() {
        return Err(format!("{name}: no login address"));
    }
    if g.user.is_some() != g.password.is_some() {
        return Err(format!(
            "{name}: an account needs both a user and a password source"
        ));
    }
    if !matches!(g.start.as_str(), "last" | "home") {
        return Err(format!("{name}: start is last or home"));
    }
    for hg in &g.hg {
        if tier0::parse_hg_target(hg).is_none() {
            return Err(format!("{name}: hg {hg:?}: use host:port[:Region]"));
        }
    }
    Ok(())
}

impl Options {
    pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Options, String> {
        let mut o = Options {
            grids: Vec::new(),
            out: None,
            channel: "Ferrobot Grid Survey".into(),
            user_agent: format!(
                "Ferrobot-GridSurvey/{} (read-only survey)",
                env!("CARGO_PKG_VERSION")
            ),
            interval: Duration::from_millis(1000),
            timeout: Duration::from_secs(20),
            releases: None,
            allow_link_region: false,
        };
        let mut one: Option<Grid> = None;
        let mut file: Option<PathBuf> = None;
        let mut args = args.into_iter();
        while let Some(a) = args.next() {
            let mut value = || args.next().ok_or(format!("{a}: a value is missing"));
            let grid = |one: &mut Option<Grid>| -> Result<(), String> {
                if one.is_none() {
                    return Err(format!("{a} goes with --grid"));
                }
                Ok(())
            };
            match a.as_str() {
                "--grid" => one = Some(new_grid(value()?)),
                "--label" => {
                    let v = value()?;
                    grid(&mut one)?;
                    if let Some(g) = one.as_mut() {
                        g.label = Some(v);
                    }
                }
                "--platform" => {
                    let v = value()?;
                    grid(&mut one)?;
                    if let Some(g) = one.as_mut() {
                        g.platform = Some(v);
                    }
                }
                "--user" => {
                    let v = value()?;
                    grid(&mut one)?;
                    if let Some(g) = one.as_mut() {
                        g.user = Some(v);
                    }
                }
                "--password-file" => {
                    let v = value()?;
                    grid(&mut one)?;
                    if let Some(g) = one.as_mut() {
                        g.password = Some(Secret::File(v.into()));
                    }
                }
                "--password-env" => {
                    let v = value()?;
                    grid(&mut one)?;
                    if let Some(g) = one.as_mut() {
                        g.password = Some(Secret::Env(v));
                    }
                }
                "--start" => {
                    let v = value()?;
                    grid(&mut one)?;
                    if let Some(g) = one.as_mut() {
                        g.start = v;
                    }
                }
                "--hg" => {
                    let v = value()?;
                    grid(&mut one)?;
                    if let Some(g) = one.as_mut() {
                        g.hg.push(v);
                    }
                }
                "--allow-link-region" => o.allow_link_region = true,
                "--grids" => file = Some(value()?.into()),
                "--out" => o.out = Some(value()?.into()),
                "--channel" => o.channel = value()?,
                "--user-agent" => o.user_agent = value()?,
                "--interval-ms" => {
                    o.interval = Duration::from_millis(
                        value()?.parse().map_err(|_| "--interval-ms: a number")?,
                    );
                }
                "--timeout" => {
                    o.timeout = Duration::from_secs(
                        value()?
                            .parse()
                            .map_err(|_| "--timeout: a number of seconds")?,
                    );
                }
                "--releases" => o.releases = Some(value()?.into()),
                "-h" | "--help" => return Err(String::new()),
                other => return Err(format!("unknown option {other}")),
            }
        }
        match (one, file) {
            (Some(_), Some(_)) => return Err("--grid or --grids, not both".into()),
            (Some(g), None) => {
                check_grid(&g)?;
                o.grids.push(g);
            }
            (None, Some(path)) => {
                let text = std::fs::read_to_string(&path)
                    .map_err(|e| format!("--grids {}: {e}", path.display()))?;
                o.grids = parse_grids_file(&text)?;
                if o.grids.is_empty() {
                    return Err("--grids: no grid in the file".into());
                }
            }
            (None, None) => return Err("--grid or --grids is needed".into()),
        }
        if o.channel.trim().is_empty() || o.user_agent.trim().is_empty() {
            return Err("--channel and --user-agent cannot be empty".into());
        }
        Ok(o)
    }

    /// The grid guard, before any traffic: every login address and every gatekeeper named.
    pub fn second_life_refusal(&self) -> Option<String> {
        let gates: Vec<String> = self
            .grids
            .iter()
            .flat_map(|g| g.hg.iter())
            .filter_map(|t| tier0::parse_hg_target(t).map(|(gate, _)| gate))
            .collect();
        ferro_client::grid::refusal(
            self.grids
                .iter()
                .map(|g| g.login_uri.as_str())
                .chain(gates.iter().map(String::as_str)),
        )
    }
}

/// What the grid info says of the grid that the guard must hear: its name, nick, platform and
/// login address. `Some(why)` when it says, or may say, Second Life.
pub fn grid_info_refusal(info: &[(String, String)]) -> Option<String> {
    use ferro_client::GridKind;
    for key in ["gridname", "gridnick", "platform"] {
        for (_, v) in info
            .iter()
            .filter(|(name, _)| name.eq_ignore_ascii_case(key))
        {
            if v.trim().is_empty() {
                continue;
            }
            let kind = GridKind::from_text(v);
            if kind.guarded() {
                let why = if kind == GridKind::SecondLife {
                    "says Second Life".to_owned()
                } else {
                    "is ambiguous or may be Second Life".to_owned()
                };
                return Some(format!("refused: the grid info's {key} {why}"));
            }
        }
    }
    for key in ["login", "gatekeeper", "home"] {
        for (_, v) in info
            .iter()
            .filter(|(name, _)| name.eq_ignore_ascii_case(key))
        {
            if v.trim().is_empty() {
                continue;
            }
            let kind = GridKind::from_login_uri(v);
            if kind.guarded() {
                let why = if kind == GridKind::SecondLife {
                    "is a Second Life address".to_owned()
                } else {
                    "is an ambiguous or Second Life address".to_owned()
                };
                return Some(format!("refused: the grid info's {key} {why}"));
            }
        }
    }
    None
}

fn password(secret: &Secret) -> Result<String, String> {
    match secret {
        Secret::File(path) => std::fs::read_to_string(path)
            .map(|p| p.trim_end_matches(['\r', '\n']).to_owned())
            .map_err(|e| format!("password file {}: {e}", path.display())),
        Secret::Env(var) => std::env::var(var).map_err(|_| format!("${var} is not set")),
    }
}

fn slug(label: &str) -> String {
    let s: String = label
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let s = s.trim_matches('-').to_owned();
    if s.is_empty() { "grid".into() } else { s }
}

/// One grid, tier 0 then tier 1, into its scorecard.
pub async fn survey_grid(
    opts: &Options,
    table: &releases::Table,
    grid: &Grid,
    run_date: &str,
) -> scorecard::Scorecard {
    let fallback_label = grid
        .label
        .clone()
        .unwrap_or_else(|| wire::host(&grid.login_uri));
    let wire = match wire::Wire::new(&opts.user_agent, opts.interval, opts.timeout) {
        Ok(w) => w,
        Err(e) => {
            let t0 = tier0::Tier0 {
                grid_info_source: Err(e.clone()),
                login_reachable: Err(e.clone()),
                helo: Err(e.clone()),
                ..tier0::Tier0::default()
            };
            return scorecard::build_with_platform(
                table,
                &fallback_label,
                &grid.login_uri,
                run_date,
                tls::now(),
                &t0,
                None,
                Some(e),
                grid.platform.as_deref(),
            );
        }
    };
    let (mut t0, tier0_stopped) = tier0::run(&wire, &grid.login_uri).await;
    let label = grid.label.clone().unwrap_or_else(|| {
        tier0::field(&t0.grid_info, "gridname").map_or(fallback_label.clone(), str::to_owned)
    });
    if let Some(why) = tier0_stopped.or_else(|| grid_info_refusal(&t0.grid_info)) {
        let mut card = scorecard::build_with_platform(
            table,
            &label,
            &grid.login_uri,
            run_date,
            tls::now(),
            &t0,
            None,
            Some(why),
            grid.platform.as_deref(),
        );
        card.requests = wire.calls();
        return card;
    }
    // The state-changing link_region check is opt-in. In the default survey these are not asked.
    if let Some(mut own) = tier0::hg_link(&wire, &t0.gatekeeper, "", opts.allow_link_region).await {
        own.own_default = true;
        t0.links.push(own);
    }
    for (gate, region) in grid.hg.iter().filter_map(|t| tier0::parse_hg_target(t)) {
        if let Some(link) = tier0::hg_link(&wire, &gate, &region, opts.allow_link_region).await {
            t0.links.push(link);
        }
    }
    let mut stopped = None;
    let t1 = match (&grid.user, &grid.password) {
        (Some(user), Some(secret)) => match password(secret) {
            Ok(pw) => {
                let account = tier1::Credentials {
                    user: user.clone(),
                    password: pw,
                };
                let start = if grid.start == "home" {
                    ferro_client::StartLocation::Home
                } else {
                    ferro_client::StartLocation::Last
                };
                let t = tier1::run(
                    &wire,
                    &tier1::Settings {
                        login_uri: &grid.login_uri,
                        channel: &opts.channel,
                        start,
                    },
                    &account,
                )
                .await;
                stopped = t.stopped.clone();
                Some(t)
            }
            Err(e) => {
                stopped = Some(e);
                None
            }
        },
        _ => None,
    };
    // the region the login arrived in, through the grid's own gatekeeper, as a visitor would ask
    // for it by name
    if let Some(name) = t1
        .as_ref()
        .and_then(|t| t.region.handshake.as_ref())
        .map(|h| h.name.clone())
        .filter(|n| !n.is_empty())
        && stopped.is_none()
        && let Some(link) =
            tier0::hg_link(&wire, &t0.gatekeeper, &name, opts.allow_link_region).await
    {
        t0.links.push(link);
    }
    let mut card = scorecard::build_with_platform(
        table,
        &label,
        &grid.login_uri,
        run_date,
        tls::now(),
        &t0,
        t1.as_ref(),
        stopped,
        grid.platform.as_deref(),
    );
    card.requests = wire.calls();
    card
}

fn write(path: &Path, text: &str) -> Result<(), String> {
    std::fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))
}

/// The whole survey, files written; returns the scorecards.
pub async fn run(opts: &Options) -> Result<(PathBuf, Vec<scorecard::Scorecard>), String> {
    let table = match &opts.releases {
        Some(path) => releases::Table::parse(
            &std::fs::read_to_string(path).map_err(|e| format!("--releases: {e}"))?,
        )?,
        None => releases::Table::built_in(),
    };
    let run_date = tls::date(tls::now());
    let out = opts
        .out
        .clone()
        .unwrap_or_else(|| PathBuf::from(format!("survey-{run_date}")));
    std::fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;
    let mut cards = Vec::new();
    let mut used = std::collections::HashSet::new();
    for grid in &opts.grids {
        eprintln!(
            "surveying {}",
            grid.label
                .as_deref()
                .unwrap_or(&wire::host(&grid.login_uri))
        );
        let card = survey_grid(opts, &table, grid, &run_date).await;
        let mut name = slug(&card.label);
        while !used.insert(name.clone()) {
            name.push('-');
        }
        write(&out.join(format!("{name}.md")), &scorecard::markdown(&card))?;
        write(
            &out.join(format!("{name}.json")),
            &serde_json::to_string_pretty(&scorecard::json(&card)).unwrap_or_default(),
        )?;
        cards.push(card);
    }
    write(
        &out.join("summary.md"),
        &scorecard::summary_markdown(&cards, &run_date, &table.updated),
    )?;
    write(
        &out.join("summary.json"),
        &serde_json::to_string_pretty(&scorecard::summary_json(&cards, &run_date, &table.updated))
            .unwrap_or_default(),
    )?;
    Ok((out, cards))
}

/// `ferro-probe survey …`. Exit codes: 0 done, 1 a grid could not be surveyed in full, 2 wrong
/// options or refused.
pub async fn main(args: impl IntoIterator<Item = String>) -> ExitCode {
    let opts = match Options::parse(args) {
        Ok(o) => o,
        Err(e) => {
            if !e.is_empty() {
                eprintln!("{e}\n");
            }
            eprint!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    if let Some(why) = opts.second_life_refusal() {
        eprintln!("{why}");
        return ExitCode::from(2);
    }
    match run(&opts).await {
        Ok((out, cards)) => {
            for c in &cards {
                println!(
                    "{}: {} (supported {}, missing {}, broken {}, behind {})",
                    c.label,
                    c.verdict.summary,
                    c.count(scorecard::Status::Supported),
                    c.count(scorecard::Status::Missing),
                    c.count(scorecard::Status::Broken),
                    c.count(scorecard::Status::Behind)
                );
            }
            println!("scorecards in {}", out.display());
            if cards.iter().any(|c| c.stopped.is_some()) {
                ExitCode::from(1)
            } else {
                ExitCode::SUCCESS
            }
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Options, String> {
        Options::parse(args.iter().map(|s| (*s).to_owned()))
    }

    #[test]
    fn one_grid_from_the_command_line() {
        let o = parse(&[
            "--grid",
            "http://127.0.0.1:9300/",
            "--user",
            "Test User",
            "--password-file",
            "/tmp/x",
            "--hg",
            "127.0.0.1:9400:Alder",
            "--interval-ms",
            "250",
        ])
        .expect("options");
        assert_eq!(o.grids.len(), 1);
        assert_eq!(o.grids[0].password, Some(Secret::File("/tmp/x".into())));
        assert_eq!(o.interval, Duration::from_millis(250));
        assert!(!o.allow_link_region);
        assert!(
            parse(&["--grid", "http://127.0.0.1:9300/", "--allow-link-region",])
                .expect("explicit permission")
                .allow_link_region
        );
        assert!(parse(&["--grid", "http://x/", "--user", "A B"]).is_err());
        assert!(parse(&["--user", "A B"]).is_err());
        assert!(parse(&[]).is_err());
        assert!(parse(&["--grid", "http://x/", "--hg", "nonsense"]).is_err());
    }

    #[test]
    fn a_grids_file() {
        let text = "\
# two grids
[Grid A]
login = http://127.0.0.1:9300/
user = Test User
password_file = /x/a
hg = 127.0.0.1:9400:Alder

[Grid B]
login = http://127.0.0.1:9400/
";
        let grids = parse_grids_file(text).expect("parses");
        assert_eq!(grids.len(), 2);
        assert_eq!(grids[0].label.as_deref(), Some("Grid A"));
        assert_eq!(grids[0].hg, ["127.0.0.1:9400:Alder"]);
        assert_eq!(grids[1].user, None);
        assert!(parse_grids_file("login = http://x/").is_err());
        assert!(parse_grids_file("[A]\nlogin = http://x/\nuser = A B\n").is_err());
        assert!(parse_grids_file("[A]\nlogin = http://x/\nfoo = 1\n").is_err());
    }

    /// Second Life is refused before any traffic: its login hosts, look-alikes, and a gatekeeper
    /// on its hosts, whether on the command line or in a grids file.
    #[test]
    fn second_life_is_refused() {
        for uri in [
            "https://login.agni.lindenlab.com/cgi-bin/login.cgi",
            "https://login.aditi.lindenlab.com/cgi-bin/login.cgi",
            "https://id.secondlife.com/",
            "https://simhost.agni.secondlife.io:12043/",
            "https://lindenlab.com.evil.example/",
            "https://secondlife.com.example/",
        ] {
            let o = parse(&["--grid", uri]).expect("options");
            let why = o.second_life_refusal().expect("refused");
            assert!(why.starts_with("refused:"), "{why}");
        }
        let o = parse(&[
            "--grid",
            "http://127.0.0.1:9300/",
            "--hg",
            "login.agni.lindenlab.com:443",
        ])
        .expect("options");
        assert!(o.second_life_refusal().is_some());
        let file = "[ok]\nlogin = http://127.0.0.1:9300/\n[sl]\nlogin = https://login.agni.lindenlab.com/cgi-bin/login.cgi\n";
        let o = Options {
            grids: parse_grids_file(file).expect("parses"),
            ..parse(&["--grid", "http://127.0.0.1:9300/"]).expect("options")
        };
        assert!(o.second_life_refusal().is_some());
        assert_eq!(
            parse(&["--grid", "http://127.0.0.1:9300/"])
                .expect("o")
                .second_life_refusal(),
            None
        );
    }

    #[test]
    fn a_grid_info_that_says_second_life() {
        let info = |k: &str, v: &str| vec![(k.to_owned(), v.to_owned())];
        assert!(grid_info_refusal(&info("gridname", "Second Life")).is_some());
        assert!(grid_info_refusal(&info("gridnick", "secondlife")).is_some());
        assert!(grid_info_refusal(&info("platform", "Second Life Server")).is_some());
        assert!(grid_info_refusal(&info("gridname", "Agni")).is_some());
        assert!(grid_info_refusal(&info("gridname", "secondlife.com.example")).is_some());
        assert!(
            grid_info_refusal(&[
                ("gridname".into(), "OpenSim".into()),
                ("gridname".into(), "Second Life".into()),
            ])
            .is_some()
        );
        assert!(
            grid_info_refusal(&info(
                "login",
                "https://login.agni.lindenlab.com/cgi-bin/login.cgi"
            ))
            .is_some()
        );
        assert!(grid_info_refusal(&info("login", "https://secondlife.com.example/")).is_some());
        assert_eq!(grid_info_refusal(&info("gridname", "HG Rig A")), None);
        assert_eq!(grid_info_refusal(&info("platform", "OpenSim")), None);
    }

    #[test]
    fn slugs() {
        assert_eq!(slug("HG Rig A"), "hg-rig-a");
        assert_eq!(slug("***"), "grid");
    }
}
