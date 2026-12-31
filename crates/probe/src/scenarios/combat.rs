//! Second Life's Combat 2.0 (https://wiki.secondlife.com/wiki/Category:LSL_Combat2), with scripted
//! boxes the bot makes: a gun, a crate that keeps its own health, and a chair that halves damage.
//! Damage by llDamage and by a bullet, to the crate, to the bot, and to the bot through its seat;
//! the combat log; llDamage's throttle; a death; then the crate's health through a restart of the
//! region. The region must allow damage, or the first hit does nothing.

use super::objects::{item_keys, landed, new_box, new_item_in, root, system_folder};
use super::{Online, Probe, poll, wait_for};
use ferro_client::objects::Root;
use ferro_client::{Client, Event, Move};
use glam::Vec3;
use std::time::{Duration, Instant};
use tokio::sync::broadcast::Receiver;
use tokio::sync::broadcast::error::RecvError;
use uuid::Uuid;

/// LLFolderType: Objects, Scripts, Trash; LLAssetType::AT_OBJECT.
pub(super) const OBJECTS: i32 = 6;
const SCRIPTS: i32 = 10;
const TRASH: i32 = 14;
pub(super) const AT_OBJECT: i32 = 6;
/// How long a script may take to start, and to answer.
pub(super) const START_WAIT: Duration = Duration::from_secs(30);
pub(super) const ANSWER_WAIT: Duration = Duration::from_secs(10);
/// The channel the boxes take orders on.
const ORDERS: i32 = 77;

const GUN: &str = r#"
fire(vector at) { llRezObjectWithParams("PROBE-BULLET-TAG", [REZ_POS, at, FALSE, FALSE, REZ_DAMAGE, 25.0, REZ_DAMAGE_TYPE, 6]); }
default
{
    state_entry()
    {
        llListen(77, "", llGetOwner(), "");
        llListen(COMBAT_CHANNEL, "", COMBAT_LOG_ID, "");
        llSay(0, "gun-up TAG " + (string)(llGetLandOwnerAt(llGetPos()) == llGetOwner()));
    }
    listen(integer channel, string name, key id, string message)
    {
        if (channel == COMBAT_CHANNEL)
        {
            list events = llJson2List(message);
            integer i;
            for (i = 0; i < llGetListLength(events); ++i) llSay(0, "log TAG " + llList2String(events, i));
            return;
        }
        list order = llParseString2List(message, [" "], []);
        string what = llList2String(order, 0);
        if (what == "hit") llDamage(llList2Key(order, 1), llList2Float(order, 2), llList2Integer(order, 3));
        else if (what == "fire") fire((vector)llList2String(order, 1));
        else if (what == "health") llSay(0, "health TAG " + (string)llGetHealth(llList2Key(order, 1)));
        else if (what == "burst")
        {
            integer i;
            for (i = 0; i < 12; ++i) llDamage(llList2Key(order, 1), 1.0, 0);
            llSay(0, "burst TAG");
        }
    }
}
"#;

const CRATE: &str = r#"
default
{
    state_entry()
    {
        llSetLinkPrimitiveParamsFast(LINK_THIS, [PRIM_HEALTH, 100.0]);
        llListen(77, "", llGetOwner(), "crate");
        llSay(0, "crate-up TAG");
    }
    listen(integer channel, string name, key id, string message)
    {
        llSay(0, "crate-health TAG " + llList2String(llGetPrimitiveParams([PRIM_HEALTH]), 0));
    }
    final_damage(integer n)
    {
        float health = llGetHealth(llGetKey());
        integer i;
        for (i = 0; i < n; ++i) health -= llList2Float(llDetectedDamage(i), 0);
        llSetLinkPrimitiveParamsFast(LINK_THIS, [PRIM_HEALTH, health]);
        list d = llDetectedDamage(0);
        llSay(0, "crate-hit TAG " + (string)health + " " + llList2String(d, 0) + " " + llList2String(d, 1)
            + " " + (string)llDetectedLinkNumber(0) + " " + (string)n);
    }
}
"#;

const CHAIR: &str = r#"
default
{
    state_entry()
    {
        llSitTarget(<0.0, 0.0, 0.6>, ZERO_ROTATION);
        llSay(0, "chair-up TAG");
    }
    on_damage(integer n)
    {
        integer i;
        for (i = 0; i < n; ++i) llAdjustDamage(i, llList2Float(llDetectedDamage(i), 0) / 2.0);
    }
}
"#;

/// Falls on what is below it, silently and with no collision event of its own; gone after 30 s when
/// it hits nothing.
const BULLET: &str = r#"
default
{
    state_entry() { llCollisionSound("", 0.0); llSay(0, "bullet-up TAG"); }
    on_rez(integer n) { llSetStatus(STATUS_PHYSICS, TRUE); llSetTimerEvent(30.0); }
    timer() { llDie(); }
}
"#;

/// The rest of the next line that starts with `head`.
pub(super) async fn heard(
    events: &mut Receiver<Event>,
    head: &str,
    wait: Duration,
) -> Option<String> {
    heard_with(events, head, wait, |_| true).await
}

pub(super) async fn heard_with(
    events: &mut Receiver<Event>,
    head: &str,
    wait: Duration,
    take: impl Fn(&str) -> bool,
) -> Option<String> {
    tokio::time::timeout(wait, async {
        loop {
            match events.recv().await {
                Ok(Event::Chat(c)) => {
                    if let Some(rest) = c.message.strip_prefix(head)
                        && take(rest.trim())
                    {
                        return Some(rest.trim().to_owned());
                    }
                }
                Ok(_) | Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => return None,
            }
        }
    })
    .await
    .ok()
    .flatten()
}

pub(super) fn numbers(line: &str) -> Vec<f32> {
    line.split_whitespace()
        .filter_map(|n| n.parse().ok())
        .collect()
}

/// A combat log event's field, as text.
pub(super) fn field(event: &serde_json::Value, name: &str) -> String {
    match &event[name] {
        serde_json::Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

pub(super) struct Combat {
    pub(super) tag: String,
    /// Inventory items to remove at the end.
    pub(super) made: Vec<Uuid>,
    pub(super) boxes: Vec<Root>,
}

impl Combat {
    pub(super) fn new(round: u32) -> Self {
        let tag = format!("{round}-{:04x}", (Uuid::new_v4().as_u128() & 0xffff) as u16);
        Self {
            tag,
            made: Vec::new(),
            boxes: Vec::new(),
        }
    }

    pub(super) fn line(&self, what: &str) -> String {
        format!("{what} {} ", self.tag)
    }

    pub(super) async fn order(&self, client: &Client, text: &str) {
        let _ = client.chat(text, ORDERS, 1).await;
    }

    /// A box with this script in it, once the script says `ready`; and what it said after it.
    pub(super) async fn scripted_box(
        &mut self,
        client: &Client,
        at: Vec3,
        ready: &str,
        source: &str,
    ) -> Result<(Root, String), String> {
        let the_box = new_box(client, at).await?;
        self.boxes.push(the_box.clone());
        let folder = system_folder(client, SCRIPTS)
            .await
            .unwrap_or(client.inventory_root());
        let name = format!("Probe {ready} {}", self.tag);
        let item = client
            .create_script(folder, &name)
            .await
            .map_err(|e| e.to_string())?;
        self.made.push(item);
        client
            .save_script(item, &source.replace("TAG", &self.tag))
            .await
            .map_err(|e| e.to_string())?;
        let record = client
            .inventory_item(item)
            .await
            .ok()
            .flatten()
            .ok_or("the script is not in the inventory")?;
        let mut events = client.subscribe();
        client
            .give_to_object(the_box.local_id, record, true)
            .await
            .map_err(|e| e.to_string())?;
        let said = heard(&mut events, &format!("{ready} {}", self.tag), START_WAIT)
            .await
            .ok_or(format!("no \"{ready}\": the script did not start"))?;
        Ok((the_box, said))
    }

    /// The bot's health, as a script reads it.
    pub(super) async fn health(&self, client: &Client) -> Option<f32> {
        let mut events = client.subscribe();
        let me = client.state().agent_id;
        self.order(client, &format!("health {me}")).await;
        numbers(&heard(&mut events, &self.line("health"), ANSWER_WAIT).await?)
            .first()
            .copied()
    }

    /// The next combat log event of this kind on this target.
    async fn logged(
        &self,
        events: &mut Receiver<Event>,
        kind: &str,
        target: Uuid,
    ) -> Option<serde_json::Value> {
        let is = |e: &serde_json::Value| {
            field(e, "event") == kind && field(e, "target") == target.to_string()
        };
        let line = heard_with(events, &self.line("log"), ANSWER_WAIT, |l| {
            serde_json::from_str(l).is_ok_and(|e| is(&e))
        })
        .await?;
        serde_json::from_str(&line).ok()
    }
}

/// `health` is `want`, or a little more: an avatar regains health all the time.
pub(super) fn about(health: Option<f32>, want: f32) -> bool {
    health.is_some_and(|h| h >= want - 0.5 && h <= want + 12.0)
}

pub(super) fn shown(health: Option<f32>) -> String {
    health.map_or("unknown".into(), |h| format!("{h:.1}"))
}

impl Probe {
    pub(super) async fn combat(&mut self, on: Online) -> Option<Online> {
        let client = on.client.clone();
        let home = self.opts.home.clone();
        let spot = self.spot();
        if !self.teleport(&client, "cbt-setup", &home, spot).await {
            return Some(on);
        }
        landed(&client).await;
        let mut c = Combat::new(self.round);
        let crate_health = self.combat_steps(&client, &mut c).await;

        // the crate's health is saved with it
        let mut on = on;
        if let Some(want) = crate_health
            && self.admin.is_some()
        {
            on = self.restart_home(on, "cbt-restart").await?;
            let t = Instant::now();
            let crate_box = c.boxes[1].full_id;
            let back = super::region_name(&on.client.state()) == home
                && poll(START_WAIT, Duration::from_millis(500), || {
                    root(&on.client, crate_box)
                })
                .await
                .is_some();
            // near enough to be heard and to hear
            let near = c.boxes[1].position;
            let _ = self.teleport(&on.client, "cbt-back", &home, near).await;
            let got = poll(START_WAIT, Duration::from_millis(100), || async {
                let mut events = on.client.subscribe();
                c.order(&on.client, "crate").await;
                heard(&mut events, &c.line("crate-health"), Duration::from_secs(3)).await
            })
            .await
            .and_then(|l| numbers(&l).first().copied());
            self.emit(
                &on.client,
                "cbt-health-kept",
                back && got.is_some_and(|h| (h - want).abs() < 0.01),
                t,
                format!("was {want:.1}, now {}", shown(got)),
            );
        }
        self.combat_clear(&on.client, c).await;
        Some(on)
    }

    /// The crate's health at the end, when it got that far.
    async fn combat_steps(&mut self, client: &Client, c: &mut Combat) -> Option<f32> {
        let me = client.state().agent_id;
        let here = client.state().position;

        // the bullet first: a box with its script, taken into the inventory
        let t = Instant::now();
        let bullet = match self.combat_bullet(client, c, here).await {
            Ok(b) => b,
            Err(e) => {
                self.emit(client, "cbt-bullet-made", false, t, e);
                return None;
            }
        };
        self.emit(client, "cbt-bullet-made", true, t, String::new());

        let t = Instant::now();
        let mut landowner = false;
        for (ready, source, at) in [
            ("gun-up", GUN, Vec3::new(2.0, 0.0, 0.0)),
            ("crate-up", CRATE, Vec3::new(2.0, 3.0, 0.0)),
            ("chair-up", CHAIR, Vec3::new(-2.0, 0.0, 0.0)),
        ] {
            match c.scripted_box(client, here + at, ready, source).await {
                Ok((_, said)) => landowner |= said == "1",
                Err(e) => {
                    self.emit(client, "cbt-boxes", false, t, e);
                    return None;
                }
            }
        }
        // boxes[0] is not the bullet: that one was taken
        let (gun, target, chair) = (c.boxes[0].clone(), c.boxes[1].clone(), c.boxes[2].clone());
        let given = client.give_to_object(gun.local_id, bullet, false).await;
        let health = c.health(client).await; // nothing here has dealt any damage yet
        self.emit(
            client,
            "cbt-boxes",
            given.is_ok(),
            t,
            format!(
                "the bot owns the land: {landowner}, health {}",
                shown(health)
            ),
        );

        // llDamage on an object: its script gets final_damage, the log has it
        let mut events = client.subscribe();
        let mut log = client.subscribe();
        let t = Instant::now();
        c.order(client, &format!("hit {} 30 5", target.full_id))
            .await;
        let hit = heard(&mut events, &c.line("crate-hit"), ANSWER_WAIT).await;
        let ok = hit.as_deref().map(numbers) == Some(vec![70.0, 30.0, 5.0, 1.0, 1.0])
            // an object of one prim is link 0
            || hit.as_deref().map(numbers) == Some(vec![70.0, 30.0, 5.0, 0.0, 1.0]);
        self.emit(
            client,
            "cbt-object-damage",
            ok,
            t,
            hit.clone().unwrap_or("the crate was not told".into()),
        );
        let logged = c.logged(&mut log, "DAMAGE", target.full_id).await;
        self.emit(
            client,
            "cbt-log",
            logged.as_ref().is_some_and(|e| {
                field(e, "source") == gun.full_id.to_string() && field(e, "owner") == me.to_string()
            }),
            t,
            logged.map_or("not in the combat log".into(), |e| e.to_string()),
        );
        hit.as_ref()?;

        // a bullet falls on the crate
        let t = Instant::now();
        let mut events = client.subscribe();
        let p = target.position + Vec3::new(0.0, 0.0, 3.0);
        c.order(client, &format!("fire <{},{},{}>", p.x, p.y, p.z))
            .await;
        let hit = heard(&mut events, &c.line("crate-hit"), ANSWER_WAIT).await;
        let got = hit.as_deref().map(numbers).unwrap_or_default();
        self.emit(
            client,
            "cbt-bullet",
            got.len() == 5 && got[..3] == [45.0, 25.0, 6.0],
            t,
            hit.unwrap_or("the crate was not told".into()),
        );

        // the bot itself
        let t = Instant::now();
        let before = c.health(client).await; // below 100 after a rough landing at login
        let mut log = client.subscribe();
        c.order(client, &format!("hit {me} 20 4")).await;
        let logged = c.logged(&mut log, "DAMAGE", me).await;
        let health = c.health(client).await;
        self.emit(
            client,
            "cbt-avatar",
            logged.is_some() && before.is_some_and(|b| about(health, b - 20.0)),
            t,
            format!(
                "health {} then {}, logged {}",
                shown(before),
                shown(health),
                logged.is_some()
            ),
        );

        // the bot on the chair, which halves what comes
        let t = Instant::now();
        let _ = client.move_bot(Move::SitOn(chair.full_id)).await;
        let sat = wait_for(Duration::from_secs(10), || {
            client.state().sitting_on == Some(chair.full_id)
        })
        .await;
        let before = c.health(client).await;
        let mut log = client.subscribe();
        c.order(client, &format!("hit {me} 40 4")).await;
        let logged = c.logged(&mut log, "DAMAGE", me).await;
        let health = c.health(client).await;
        self.emit(
            client,
            "cbt-seat",
            sat && before.is_some_and(|b| about(health, b - 20.0))
                && logged.as_ref().is_some_and(|e| {
                    e["initial"].as_f64() == Some(40.0)
                        && e["damage"].as_f64() == Some(20.0)
                        && field(&e["modifications"][0], "task_id") == chair.full_id.to_string()
                }),
            t,
            format!(
                "sat {sat}, health {} then {}, {}",
                shown(before),
                shown(health),
                logged.map_or("not logged".into(), |e| e.to_string())
            ),
        );
        let _ = client.move_bot(Move::Stand).await;
        wait_for(Duration::from_secs(10), || {
            client.state().sitting_on.is_none()
        })
        .await;

        // twelve at once on the crate: ten land, unless the shooter owns the land. The first hit
        // above counts too
        let t = Instant::now();
        let mut events = client.subscribe();
        c.order(client, &format!("burst {}", target.full_id)).await;
        let want = if landowner { 12 } else { 9 };
        let mut landed_hits = 0;
        let mut left = got.first().copied();
        while let Some(l) = heard(&mut events, &c.line("crate-hit"), Duration::from_secs(3)).await {
            let n = numbers(&l);
            landed_hits += n.last().copied().unwrap_or(0.0) as i32;
            left = n.first().copied();
        }
        self.emit(
            client,
            "cbt-throttle",
            landed_hits == want,
            t,
            format!("{landed_hits} of 12 landed, {want} expected"),
        );

        // a death: logged where it happened, health back at 100
        let t = Instant::now();
        let mut log = client.subscribe();
        c.order(client, &format!("hit {me} 500 4")).await;
        let logged = c.logged(&mut log, "DEATH", me).await;
        tokio::time::sleep(Duration::from_secs(5)).await;
        let (region, at) = {
            let s = client.state();
            (super::region_name(&s), s.position)
        };
        self.emit(
            client,
            "cbt-death",
            logged.is_some() && client.state().online,
            t,
            format!(
                "now in {region} at {at:.0}; {}",
                logged.map_or("not logged".into(), |e| e.to_string())
            ),
        );
        let home = self.opts.home.clone();
        self.teleport(client, "cbt-after-death", &home, here).await;
        let health = c.health(client).await;
        self.emit(
            client,
            "cbt-health-restored",
            health == Some(100.0),
            t,
            format!("health {}", shown(health)),
        );
        left
    }

    /// The bullet's inventory item.
    pub(super) async fn combat_bullet(
        &mut self,
        client: &Client,
        c: &mut Combat,
        here: Vec3,
    ) -> Result<ferro_client::inventory::InvItem, String> {
        let (the_box, _) = c
            .scripted_box(
                client,
                here + Vec3::new(0.0, -3.0, 0.0),
                "bullet-up",
                BULLET,
            )
            .await?;
        let objects = system_folder(client, OBJECTS)
            .await
            .ok_or("no Objects folder")?;
        let before = item_keys(client, objects).await;
        client
            .derez(the_box.local_id, objects)
            .await
            .map_err(|e| e.to_string())?;
        let item = new_item_in(client, objects, &before, AT_OBJECT, Duration::from_secs(15))
            .await
            .ok_or("the bullet did not come into the inventory")?;
        c.boxes.clear();
        c.made.push(item.id);
        // the gun rezzes it by name
        let name = format!("PROBE-BULLET-{}", c.tag);
        client
            .rename_item(item.id, &name)
            .await
            .map_err(|e| e.to_string())?;
        poll(ANSWER_WAIT, Duration::from_millis(250), || async {
            client
                .inventory_item(item.id)
                .await
                .ok()
                .flatten()
                .filter(|i| i.name == name)
        })
        .await
        .ok_or("the bullet kept its old name".into())
    }

    pub(super) async fn combat_clear(&mut self, client: &Client, mut c: Combat) {
        let t = Instant::now();
        let trash = system_folder(client, TRASH).await;
        let mut ok = true;
        for b in &c.boxes {
            let Some(b) = root(client, b.full_id).await else {
                continue;
            };
            let before = match trash {
                Some(f) => item_keys(client, f).await,
                None => Default::default(),
            };
            ok &= client.delete_object(b.local_id).await.is_ok()
                && poll(
                    Duration::from_secs(15),
                    Duration::from_millis(200),
                    || async { root(client, b.full_id).await.is_none().then_some(()) },
                )
                .await
                .is_some();
            if let Some(f) = trash
                && let Some(i) =
                    new_item_in(client, f, &before, AT_OBJECT, Duration::from_secs(5)).await
            {
                c.made.push(i.id);
            }
        }
        self.emit(client, "cbt-clear", ok, t, String::new());
        if !c.made.is_empty() {
            let _ = client.remove_items(c.made).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn health_may_be_a_little_more_than_the_damage_leaves() {
        assert!(about(Some(80.0), 80.0));
        assert!(about(Some(81.5), 80.0), "it regains some");
        assert!(!about(Some(100.0), 80.0), "no damage");
        assert!(!about(Some(60.0), 80.0), "twice the damage");
        assert!(!about(None, 80.0));
    }

    #[test]
    fn a_line_and_a_log_event_are_read() {
        assert_eq!(numbers("70.000000 30.0 5 x 1"), vec![70.0, 30.0, 5.0, 1.0]);
        let e = serde_json::json!({"event": "DAMAGE", "type": 5});
        assert_eq!(field(&e, "event"), "DAMAGE");
        assert_eq!(field(&e, "type"), "5");
    }
}
