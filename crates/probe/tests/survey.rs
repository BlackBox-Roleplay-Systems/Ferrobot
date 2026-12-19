//! `ferro-probe survey` run as a process against the test grid: what it reports, what it refuses,
//! and that it sends nothing that changes the grid. The tests run on two threads: the probe is
//! waited for on one, the test grid answers on the other.

use ferro_testgrid::{GridConfig, Seen, TestGrid};
use serde_json::Value;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

/// A folder of its own for each run: the tests run side by side.
fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ferro-survey-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a scratch folder");
    dir
}

/// The scratch folder removed, unless FERRO_SURVEY_TEST_KEEP is set (to look at the scorecards).
fn done(dir: &PathBuf) {
    if std::env::var_os("FERRO_SURVEY_TEST_KEEP").is_none() {
        let _ = std::fs::remove_dir_all(dir);
    }
}

struct Run {
    code: Option<i32>,
    stderr: String,
    card: Value,
    markdown: String,
    summary: Value,
    elapsed: Duration,
}

/// The survey of one test grid, with its account unless `login` is false.
fn survey(grid: &TestGrid, name: &str, login: bool, extra: &[&str]) -> Run {
    let dir = scratch(name);
    let password = dir.join("password");
    std::fs::write(&password, format!("{}\n", grid.password())).expect("password file");
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_ferro-probe"));
    cmd.env_clear()
        .args(["survey", "--grid", &grid.login_uri(), "--label", "Test"])
        .args(["--out", dir.join("out").to_str().expect("a path")])
        .args(["--interval-ms", "50", "--timeout", "10"]);
    if login {
        cmd.args(["--user", &grid.username(), "--password-file"])
            .arg(&password);
    }
    cmd.args(extra);
    let t = Instant::now();
    let out = cmd.output().expect("the probe runs");
    let elapsed = t.elapsed();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    let read = |f: &str| std::fs::read_to_string(dir.join("out").join(f)).unwrap_or_default();
    let json = |f: &str| serde_json::from_str(&read(f)).unwrap_or(Value::Null);
    let run = Run {
        code: out.status.code(),
        stderr,
        card: json("test.json"),
        markdown: read("test.md"),
        summary: json("summary.json"),
        elapsed,
    };
    done(&dir);
    run
}

fn status<'a>(card: &'a Value, check: &str) -> &'a str {
    card["items"]
        .as_array()
        .and_then(|items| {
            items
                .iter()
                .find(|i| i["check"].as_str().is_some_and(|c| c.contains(check)))
        })
        .and_then(|i| i["status"].as_str())
        .unwrap_or_else(|| panic!("no {check} in {card:#}"))
}

/// A Tranquillity 1.1 test grid that offers what a current one does.
fn current() -> GridConfig {
    GridConfig {
        simulator_version: "OpenSim-NGC Tranquillity Release 1.1.3.7+0b09871c".into(),
        extra_caps: [
            "InventoryAPIv3",
            "LibraryAPIv3",
            "ExtEnvironment",
            "ModifyMaterialParams",
            "GetMesh2",
            "EventQueueGet",
            "FetchLibDescendents2",
        ]
        .iter()
        .map(|s| (*s).to_owned())
        .collect(),
        region_protocols: Some(1),
        region_info: true,
        ..GridConfig::default()
    }
}

/// What the survey may send: the UDP messages of an arrival and a logout, and these requests.
const UDP_ALLOWED: &[&str] = &[
    "UseCircuitCode",
    "CompleteAgentMovement",
    "AgentThrottle",
    "RegionHandshakeReply",
    "CompletePingCheck",
    "RequestRegionInfo",
    "LogoutRequest",
    "PacketAck",
];

fn allowed_http(method: &str, path: &str) -> bool {
    match (method, path) {
        ("GET", "/get_grid_info" | "/json_grid_info" | "/login.cgi" | "/helo/") => true,
        ("POST", "/" | "/login.cgi") => true,
        ("POST", p) => p.starts_with("/cap/") && p.ends_with("/seed"),
        ("GET", p) => p.starts_with("/cap/") && p.ends_with("/simfeatures"),
        _ => false,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_full_survey_reads_and_changes_nothing() {
    let grid = TestGrid::start(current()).await.expect("the test grid");
    let run = survey(&grid, "full", true, &[]);
    assert_eq!(run.code, Some(0), "{}\n{:#}", run.stderr, run.card);
    let card = &run.card;
    assert_eq!(card["login_run"], true);
    assert_eq!(card["platform"], "OpenSim-NGC Tranquillity");
    assert_eq!(card["version"], "1.1.3.7");
    assert!(
        card["verdict"]
            .as_str()
            .is_some_and(|v| v.contains("is current")),
        "{card:#}"
    );
    assert_eq!(status(card, "server version"), "info");
    assert_eq!(status(card, "grid info"), "supported");
    assert_eq!(status(card, "helo"), "supported");
    assert_eq!(status(card, "AIS v3"), "supported");
    assert_eq!(status(card, "Server-side appearance"), "supported");
    assert_eq!(status(card, "PBR"), "supported");
    assert_eq!(status(card, "Animated objects"), "supported");
    assert_eq!(status(card, "Bakes on Mesh"), "supported");
    assert_eq!(status(card, "SimulatorFeatures"), "supported");
    assert_eq!(status(card, "arrival"), "supported");
    assert_eq!(status(card, "region info"), "info");
    assert_eq!(status(card, "logout"), "supported");
    assert!(
        run.markdown.contains("# Grid survey: Ferrobot Test Grid"),
        "{}",
        run.markdown
    );
    assert_eq!(run.summary["grids"].as_array().map(Vec::len), Some(1));

    // one login, and nothing sent that changes the grid
    assert_eq!(grid.count(|s| matches!(s, Seen::Login { .. })), 1);
    assert!(
        grid.seen()
            .iter()
            .any(|s| matches!(s, Seen::Login { channel, .. } if channel == "Ferrobot Grid Survey"))
    );
    for m in grid.udp_messages() {
        assert!(UDP_ALLOWED.contains(&m.as_str()), "the survey sent {m}");
    }
    for (method, path) in grid.http_requests() {
        assert!(
            allowed_http(&method, &path),
            "the survey sent {method} {path}"
        );
    }
    // The default survey never calls the state-changing link_region operation.
    assert!(grid.gatekeeper_calls().is_empty());
    assert!(
        !run.card["requests"]
            .as_array()
            .is_some_and(|requests| requests.iter().any(|r| r["request"] == "link_region"))
    );
    // the report holds no secret of the session
    let text = format!("{card}{}", run.markdown);
    assert!(
        !text.contains("/cap/"),
        "a capability address in the report"
    );
    assert!(
        !text.contains(grid.password()),
        "the password in the report"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn link_region_requires_explicit_permission() {
    let grid = TestGrid::start(current()).await.expect("the test grid");
    let read = survey(&grid, "read-only-link", false, &[]);
    assert_eq!(read.code, Some(0), "{}", read.stderr);
    assert!(grid.gatekeeper_calls().is_empty());

    let linked = survey(&grid, "permitted-link", false, &["--allow-link-region"]);
    assert_eq!(linked.code, Some(0), "{}", linked.stderr);
    assert_eq!(grid.gatekeeper_calls(), ["link_region", "get_region"]);
    assert_eq!(
        status(&linked.card, "link to the default region"),
        "supported"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn older_versions_are_behind() {
    for (n, (version, latest, feature, verdict_status)) in [
        ("OpenSim 0.9.2.2 Release", "0.9.3.0", "PBR", "behind"),
        (
            "OpenSim-NGC Tranquillity Release 1.0.49.3+abc",
            "1.1.3",
            "AIS v3",
            "behind",
        ),
        (
            "OpenSim-NGC Tranquillity 0.9.3.9441",
            "1.1.3",
            "AIS v3",
            "behind",
        ),
        (
            "OpenSim-NGC Tranquillity Release 1.1.2.1+abc",
            "1.1.3",
            "AIS v3",
            "missing",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let grid = TestGrid::start(GridConfig {
            simulator_version: version.into(),
            ..GridConfig::default()
        })
        .await
        .expect("the test grid");
        let run = survey(&grid, &format!("old-{n}"), true, &[]);
        assert_eq!(run.code, Some(0), "{version}: {}", run.stderr);
        assert_eq!(status(&run.card, "server version"), "behind", "{version}");
        assert_eq!(run.card["latest"]["version"], latest, "{version}");
        assert_eq!(status(&run.card, feature), verdict_status, "{version}");
        assert!(
            run.markdown.contains(&format!("## Updating to {latest}")),
            "{}",
            run.markdown
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_an_account_only_the_public_side_is_read() {
    let grid = TestGrid::start(GridConfig::default()).await.expect("grid");
    let run = survey(&grid, "public", false, &[]);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    assert_eq!(run.card["login_run"], false);
    assert_eq!(status(&run.card, "viewer login"), "not run");
    assert_eq!(grid.count(|s| matches!(s, Seen::Login { .. })), 0);
    assert!(grid.udp_messages().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_grid_that_says_it_is_second_life_is_left_at_once() {
    let grid = TestGrid::start(GridConfig {
        grid_info: vec![("gridname".into(), "Second Life".into())],
        ..GridConfig::default()
    })
    .await
    .expect("grid");
    let run = survey(&grid, "sl-info", true, &[]);
    assert_eq!(run.code, Some(1), "{}", run.stderr);
    assert!(
        run.card["stopped"]
            .as_str()
            .is_some_and(|s| s.contains("Second Life")),
        "{:#}",
        run.card
    );
    assert_eq!(grid.count(|s| matches!(s, Seen::Login { .. })), 0);
    assert!(grid.gatekeeper_calls().is_empty());
    assert_eq!(
        grid.http_requests(),
        vec![("GET".to_owned(), "/get_grid_info".to_owned())],
        "no other grid-info, login, gatekeeper, or TLS request may follow a refusal"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ambiguous_grid_info_is_refused_before_derived_requests() {
    let grid = TestGrid::start(GridConfig {
        grid_info: vec![("gridname".into(), "Agni".into())],
        ..GridConfig::default()
    })
    .await
    .expect("grid");
    let run = survey(&grid, "ambiguous-info", true, &[]);
    assert_eq!(run.code, Some(1), "{}", run.stderr);
    assert!(
        run.card["stopped"]
            .as_str()
            .is_some_and(|s| s.contains("Second Life")),
        "{:#}",
        run.card
    );
    assert_eq!(grid.count(|s| matches!(s, Seen::Login { .. })), 0);
    assert!(grid.gatekeeper_calls().is_empty());
    assert_eq!(grid.http_requests().len(), 1);
    assert_eq!(grid.http_requests()[0].1, "/get_grid_info");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_simulator_that_says_it_is_second_life_is_left() {
    let grid = TestGrid::start(GridConfig {
        simulator_version: "Second Life Server 2026.11.20.123456".into(),
        region_info: true,
        ..GridConfig::default()
    })
    .await
    .expect("grid");
    let run = survey(&grid, "sl-sim", true, &[]);
    assert_eq!(run.code, Some(1), "{}", run.stderr);
    assert!(
        run.card["stopped"]
            .as_str()
            .is_some_and(|s| s.contains("Second Life")),
        "{:#}",
        run.card
    );
    // it logged out, and asked nothing more of the region
    assert!(grid.udp_messages().iter().any(|m| m == "LogoutRequest"));
    assert!(!grid.udp_messages().iter().any(|m| m == "RequestRegionInfo"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wrong_password_stops_at_the_refusal() {
    let grid = TestGrid::start(GridConfig::default()).await.expect("grid");
    let dir = scratch("wrong");
    let password = dir.join("password");
    std::fs::write(&password, "not the password").expect("file");
    let out = Command::new(env!("CARGO_BIN_EXE_ferro-probe"))
        .env_clear()
        .args(["survey", "--grid", &grid.login_uri(), "--label", "Test"])
        .args(["--user", &grid.username(), "--password-file"])
        .arg(&password)
        .args([
            "--out",
            dir.join("out").to_str().expect("path"),
            "--interval-ms",
            "0",
        ])
        .output()
        .expect("runs");
    assert_eq!(out.status.code(), Some(1));
    let card: Value = serde_json::from_str(
        &std::fs::read_to_string(dir.join("out/test.json")).expect("the scorecard"),
    )
    .expect("JSON");
    assert_eq!(status(&card, "viewer login"), "not run");
    assert!(grid.udp_messages().is_empty());
    assert_eq!(grid.count(|s| matches!(s, Seen::LoginRefused { .. })), 1);
    done(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_password_can_come_from_the_environment() {
    let grid = TestGrid::start(GridConfig::default()).await.expect("grid");
    let dir = scratch("env");
    let out = Command::new(env!("CARGO_BIN_EXE_ferro-probe"))
        .env_clear()
        .env("SURVEY_TEST_PASSWORD", grid.password())
        .args(["survey", "--grid", &grid.login_uri(), "--label", "Test"])
        .args([
            "--user",
            &grid.username(),
            "--password-env",
            "SURVEY_TEST_PASSWORD",
        ])
        .args([
            "--out",
            dir.join("out").to_str().expect("path"),
            "--interval-ms",
            "0",
        ])
        .output()
        .expect("runs");
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(grid.count(|s| matches!(s, Seen::Login { .. })), 1);
    done(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn requests_are_paced() {
    let grid = TestGrid::start(GridConfig::default()).await.expect("grid");
    let run = survey(&grid, "paced", false, &["--interval-ms", "300"]);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    let n = run.card["requests"].as_array().map_or(0, Vec::len) as u32;
    assert!(n >= 4, "{n} requests");
    assert!(
        run.elapsed >= Duration::from_millis(300) * (n - 1),
        "{n} requests in {:?}",
        run.elapsed
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hypergrid_link_to_another_grid() {
    let a = TestGrid::start(GridConfig::default())
        .await
        .expect("grid a");
    let b = TestGrid::start(GridConfig {
        region_name: "Other Region".into(),
        ..GridConfig::default()
    })
    .await
    .expect("grid b");
    let gate = b.base_uri();
    let gate = gate
        .trim_start_matches("http://")
        .trim_end_matches('/')
        .to_owned();
    let run = survey(
        &a,
        "hg",
        false,
        &[
            "--allow-link-region",
            "--hg",
            &format!("{gate}:Other Region"),
        ],
    );
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    assert_eq!(status(&run.card, "link to Other Region"), "supported");
    assert_eq!(b.gatekeeper_calls(), ["link_region", "get_region"]);
    let run = survey(
        &a,
        "hg-missing",
        false,
        &["--allow-link-region", "--hg", &format!("{gate}:Nowhere")],
    );
    assert_eq!(status(&run.card, "link to Nowhere"), "broken");
}
