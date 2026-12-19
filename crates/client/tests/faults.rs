//! The faults a test platform puts into the client (the `faults` feature), against the test grid.
#![cfg(feature = "faults")]

use ferro_client::login::{self, LoginRequest, StartLocation};
use ferro_client::{Client, End, Event, GridKind};
use ferro_testgrid::{GridConfig, Seen, TestGrid};
use glam::Vec3;
use std::time::Duration;
use tokio::sync::{broadcast, watch};

const WAIT: Duration = Duration::from_secs(10);

async fn connect(
    neighbours: bool,
) -> (
    TestGrid,
    Client,
    watch::Sender<bool>,
    tokio::task::JoinHandle<End>,
) {
    connect_to(GridConfig::default(), neighbours).await
}

async fn connect_to(
    cfg: GridConfig,
    neighbours: bool,
) -> (
    TestGrid,
    Client,
    watch::Sender<bool>,
    tokio::task::JoinHandle<End>,
) {
    let grid = TestGrid::start(cfg).await.expect("the test grid starts");
    let http = reqwest::Client::builder()
        .redirect(login::redirect_policy())
        .build()
        .expect("http client");
    let (client, mut network) = Client::new(http.clone());
    // the test grid is on localhost: an OpenSim grid for the guard, where faults may be put in
    client.set_grid(GridKind::from_login_uri(&grid.login_uri()));
    network.set_neighbours(neighbours);
    let mut events = client.subscribe();
    let req = LoginRequest {
        login_uri: grid.login_uri(),
        username: grid.username(),
        password: grid.password().into(),
        start: StartLocation::Last,
    };
    let resp = login::login(&http, &req).await.expect("login");
    let (stop, stop_rx) = watch::channel(false);
    let session = tokio::spawn(async move { network.session(&resp, stop_rx).await });
    arrival(&mut events, WAIT).await.expect("arrival");
    (grid, client, stop, session)
}

async fn arrival(events: &mut broadcast::Receiver<Event>, wait: Duration) -> Option<String> {
    tokio::time::timeout(wait, async {
        loop {
            if let Ok(Event::Arrived { region, .. }) = events.recv().await {
                return region;
            }
        }
    })
    .await
    .ok()
}

/// A viewer that missed CrossedRegion stays where it was: the region it left made it a child
/// agent, and nothing else tells the viewer. When the region sends the crossing again, as
/// Tranquillity now does for a viewer that keeps talking to it, the crossing completes.
#[tokio::test]
async fn a_lost_crossed_region_leaves_the_bot_behind_and_a_resent_one_moves_it() {
    for neighbours in [false, true] {
        let (grid, client, stop, session) = connect(neighbours).await;
        if neighbours {
            grid.enable_neighbour();
            tokio::time::timeout(WAIT, async {
                while client.state().neighbours.is_empty() {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .expect("the neighbour's circuit");
        }
        let mut events = client.subscribe();
        client.faults().drop_events("CrossedRegion", 1);
        grid.cross(Vec3::new(3.0, 128.0, 25.0));
        assert_eq!(
            arrival(&mut events, Duration::from_millis(800)).await,
            None,
            "the crossing was lost"
        );
        assert!(client.faults().pending().is_empty());
        assert_eq!(client.state().region.expect("a region").name, "Test Region");
        assert_eq!(
            grid.count(|s| matches!(s, Seen::CompleteAgentMovement { region, .. } if *region == ferro_testgrid::SECOND_REGION)),
            0
        );

        grid.cross(Vec3::new(3.0, 128.0, 25.0));
        assert_eq!(
            arrival(&mut events, WAIT).await.as_deref(),
            Some("Second Region")
        );
        stop.send(true).expect("stop");
        let end = tokio::time::timeout(WAIT, session)
            .await
            .expect("the session ends")
            .expect("the session task");
        assert!(matches!(end, End::LoggedOut), "{end:?}");
    }
}

/// A dropped reliable UDP message is not acknowledged: the region would resend it. The test
/// grid's region does not resend, so the arrival never comes, which shows the drop.
#[tokio::test]
async fn a_dropped_message_never_reaches_the_client() {
    let (grid, client, stop, session) = connect(false).await;
    let mut events = client.subscribe();
    client.faults().drop_messages("AgentMovementComplete", 1);
    let lure = grid.offer_teleport(&ferro_testgrid::Resident {
        first: "Some".into(),
        last: "One".into(),
        id: uuid::Uuid::from_u128(0x5eed_0001),
    });
    let accepted = {
        let client = client.clone();
        tokio::spawn(async move { client.accept_lure(lure).await })
    };
    assert_eq!(arrival(&mut events, Duration::from_millis(800)).await, None);
    assert!(client.faults().pending().is_empty());
    accepted.abort();
    stop.send(true).expect("stop");
    let _ = tokio::time::timeout(WAIT, session).await;
}

/// A client that lies about who it is: the access list change names another agent. The region
/// must go by the circuit (OpenSim's LLUDPServer drops a packet whose AgentData is not the
/// circuit's), which ferro-probe's land-guard checks on a real region.
#[tokio::test]
async fn an_access_list_change_cannot_claim_another_agent() {
    use ferro_client::ParcelAction;
    use ferro_client::parcels::{AL_BAN, AccessEntry};
    let (grid, client, stop, session) = connect(false).await;
    let owner = uuid::Uuid::from_u128(0x0e4e);
    let ban = |entries: Vec<AccessEntry>| {
        client.parcel_act(ParcelAction::AccessList {
            local_id: 1,
            flags: AL_BAN,
            entries,
        })
    };
    let someone = AccessEntry {
        id: uuid::Uuid::from_u128(0xbad),
        time: 0,
        flags: AL_BAN,
    };
    client.faults().claim_agent(Some(owner));
    ban(vec![someone]).await.expect("sent");
    client.faults().claim_agent(None);
    let from = |id: uuid::Uuid| {
        let what = format!("access list from {id}");
        move |s: &Seen| matches!(s, Seen::Parcel { what: w } if *w == what)
    };
    assert!(!grid.wait_for(WAIT, from(owner)).await);
    ban(vec![someone]).await.expect("sent");
    let me = client.state().agent_id;
    assert!(grid.wait_for(WAIT, from(me)).await);
    stop.send(true).expect("stop");
    let _ = tokio::time::timeout(WAIT, session).await;
}

/// On a grid that says it is Second Life (its simulator's version), the guard turns faults off:
/// the crossing asked to be lost goes through, and the drop is still pending.
#[tokio::test]
async fn no_fault_is_put_in_on_second_life() {
    let cfg = GridConfig {
        simulator_version: "Second Life Server 2026.11.20.123456".into(),
        ..GridConfig::default()
    };
    let (grid, client, stop, session) = connect_to(cfg, false).await;
    assert_eq!(client.grid(), GridKind::SecondLife);
    assert!(
        client
            .state()
            .simulator_version
            .starts_with("Second Life Server")
    );
    let mut events = client.subscribe();
    client.faults().drop_events("CrossedRegion", 1);
    grid.cross(Vec3::new(3.0, 128.0, 25.0));
    assert_eq!(
        arrival(&mut events, WAIT).await.as_deref(),
        Some("Second Region"),
        "the crossing went through"
    );
    assert_eq!(client.faults().pending(), vec![("CrossedRegion".into(), 1)]);
    // the login address said OpenSim; what the grid said later is kept
    client.set_grid(GridKind::OpenSim);
    assert_eq!(client.grid(), GridKind::SecondLife);
    stop.send(true).expect("stop");
    let _ = tokio::time::timeout(WAIT, session).await;
}

/// A client never told the grid's kind is guarded: no fault is put in.
#[tokio::test]
async fn a_client_not_told_the_grid_puts_in_no_fault() {
    let http = reqwest::Client::new();
    let (client, _network) = Client::new(http);
    assert_eq!(client.grid(), GridKind::Unknown);
    assert!(client.grid().guarded());
    client.set_grid(GridKind::OpenSim);
    assert!(!client.grid().guarded());
}
