//! Combat 2.0 while the bot wears a script that takes its time in on_damage, and halves the damage
//! (https://wiki.secondlife.com/wiki/On_damage). Bullets fall on the bot, and a drifting box
//! measures how long the region's physics ever stands still; llDamage and llSetHealth must be
//! halved, and the script that calls them must go on only when that has landed; then deadly
//! bullets, after which the bot's health must be what the combat log adds up to.

use super::combat::{
    ANSWER_WAIT, AT_OBJECT, Combat, OBJECTS, START_WAIT, about, field, heard, heard_with, numbers,
    shown,
};
use super::objects::{item_keys, landed, new_item_in, system_folder};
use super::{Online, Probe};
use ferro_client::Client;
use glam::Vec3;
use std::time::{Duration, Instant};
use uuid::Uuid;

/// How long the worn script works in on_damage; a region must not stand still for it.
const HOLD: f32 = 0.15;
/// The longest a physical box may stay where it is more than when nothing happens, s.
const STALL: f32 = 0.04;
/// The combat log says what happened within half a second.
const LOG_DELAY: Duration = Duration::from_millis(1500);

const RAIN_GUN: &str = r#"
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
        key who = llList2Key(order, 1);
        if (what == "health") llSay(0, "health TAG " + (string)llGetHealth(who));
        else if (what == "hit")
        {
            llDamage(who, llList2Float(order, 2), 0);
            llSay(0, "after TAG " + (string)llGetHealth(who));
        }
        else if (what == "set")
        {
            llSetHealth(who, llList2Float(order, 2));
            llSay(0, "after TAG " + (string)llGetHealth(who));
        }
        else if (what == "rain")
        {
            vector at = (vector)llList2String(order, 1);
            integer i;
            for (i = 0; i < 5; ++i)
                llRezObjectWithParams("PROBE-BULLET-TAG", [REZ_POS, at + <0.0, 0.0, 1.0> * i, FALSE, FALSE,
                    REZ_DAMAGE, llList2Float(order, 2), REZ_DAMAGE_TYPE, 6]);
        }
    }
}
"#;

const ARMOUR: &str = r#"
default
{
    state_entry() { llListen(77, "", llGetOwner(), "busy"); llSay(0, "armour-up TAG"); }
    listen(integer channel, string name, key id, string message)
    {
        integer i;
        for (i = 0; i < 5; ++i) { float t = llGetTime(); while (llGetTime() - t < HOLD) ; llSleep(0.05); }
    }
    attach(key id) { if (id) llSay(0, "armour-worn TAG"); }
    on_damage(integer n)
    {
        float t = llGetTime();
        while (llGetTime() - t < HOLD) ;
        integer i;
        for (i = 0; i < n; ++i) llAdjustDamage(i, llList2Float(llDetectedDamage(i), 0) / 2.0);
    }
    final_damage(integer n)
    {
        integer i;
        for (i = 0; i < n; ++i) llSay(0, "landed TAG " + (string)llList2Float(llDetectedDamage(i), 0) + " " + (string)n);
    }
}
"#;

/// Drifts, and measures how long it ever stays in one place: physics stands still that long.
const GLIDER: &str = r#"
default
{
    state_entry()
    {
        llSetStatus(STATUS_PHANTOM | STATUS_PHYSICS, TRUE);
        llSetBuoyancy(1.0);
        llListen(77, "", llGetOwner(), "watch");
        llSay(0, "glider-up TAG");
    }
    listen(integer channel, string name, key id, string message)
    {
        vector last = llGetPos();
        float begin = llGetTime();
        float moved = begin;
        float now = begin;
        float longest = 0.0;
        integer steps = 0;
        float way = 0.5;
        float turn = begin;
        while (now - begin < 4.0)
        {
            if (now >= turn) { llSetVelocity(<way, 0.0, 0.0>, FALSE); way = -way; turn = now + 0.7; }
            vector p = llGetPos();
            now = llGetTime();
            if (p != last)
            {
                if (steps > 0 && now - moved > longest) longest = now - moved;
                last = p;
                moved = now;
                ++steps;
            }
            llSleep(0.005);
        }
        llSay(0, "stood TAG " + (string)longest + " " + (string)steps);
    }
}
"#;

/// The glider's two reports, how long it stood still at most and how often it moved: it moved all
/// the time (about 40 times in its 4 s), and the hits did not hold it up.
fn goes_on(quiet: &[f32], hit: &[f32]) -> bool {
    matches!((quiet, hit), ([q, moves, ..], [h, moves_hit, ..])
        if *moves > 10.0 && *moves_hit > 10.0 && h - q < STALL)
}

/// An avatar's health as the combat log's events for it add up.
struct Tally {
    health: f32,
    hits: u32,
    deaths: u32,
}

impl Tally {
    fn new(health: f32) -> Self {
        Self {
            health,
            hits: 0,
            deaths: 0,
        }
    }

    fn add(&mut self, event: &serde_json::Value) {
        if field(event, "event") == "DEATH" {
            self.deaths += 1;
            self.health = 100.0; // restore_health
        } else {
            self.hits += 1;
            let damage = event["damage"].as_f64().unwrap_or(0.0) as f32;
            self.health = (self.health - damage).max(0.0);
        }
    }

    /// `health` is that, or more by no more than an avatar regains in `time` (half a point a second).
    fn agrees(&self, health: f32, time: Duration) -> bool {
        health > self.health - 0.5 && health < self.health + 1.0 + time.as_secs_f32() / 2.0
    }
}

impl Probe {
    pub(super) async fn combat_worn(&mut self, on: Online) -> Option<Online> {
        let client = on.client.clone();
        let home = self.opts.home.clone();
        let spot = self.spot();
        if !self.teleport(&client, "cbw-setup", &home, spot).await {
            return Some(on);
        }
        landed(&client).await;
        let mut c = Combat::new(self.round);
        let t = Instant::now();
        match self.worn_boxes(&client, &mut c).await {
            Ok(armour) => {
                self.emit(&client, "cbw-boxes", true, t, String::new());
                self.worn_steps(&client, &c).await;
                let _ = client.detach(armour).await;
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
            Err(e) => self.emit(&client, "cbw-boxes", false, t, e),
        }
        self.combat_clear(&client, c).await;
        Some(on)
    }

    /// The gun with its bullet, the glider, and the armour, worn. The armour's item.
    async fn worn_boxes(&mut self, client: &Client, c: &mut Combat) -> Result<Uuid, String> {
        let here = client.state().position;
        let (the_box, _) = c
            .scripted_box(
                client,
                here + Vec3::new(0.0, 3.0, 0.0),
                "armour-up",
                &ARMOUR.replace("HOLD", &HOLD.to_string()),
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
        let armour = new_item_in(client, objects, &before, AT_OBJECT, Duration::from_secs(15))
            .await
            .ok_or("the armour did not come into the inventory")?
            .id;
        c.boxes.clear();
        c.made.push(armour);

        let bullet = self.combat_bullet(client, c, here).await?;
        let (gun, _) = c
            .scripted_box(client, here + Vec3::new(2.0, 0.0, 0.0), "gun-up", RAIN_GUN)
            .await?;
        client
            .give_to_object(gun.local_id, bullet, false)
            .await
            .map_err(|e| e.to_string())?;
        c.scripted_box(
            client,
            here + Vec3::new(-3.0, 0.0, 4.0),
            "glider-up",
            GLIDER,
        )
        .await?;

        let mut events = client.subscribe();
        client.attach(armour).await.map_err(|e| e.to_string())?;
        heard(&mut events, &format!("armour-worn {}", c.tag), START_WAIT)
            .await
            .ok_or("the armour was not put on, or its script does not run")?;
        Ok(armour)
    }

    /// How long the glider stood still at most, while `order` is carried out, and its steps.
    async fn stood(&self, client: &Client, c: &Combat, order: Option<String>) -> Vec<f32> {
        let mut events = client.subscribe();
        c.order(client, "watch").await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        if let Some(o) = order {
            c.order(client, &o).await;
        }
        heard(&mut events, &c.line("stood"), ANSWER_WAIT)
            .await
            .map(|l| numbers(&l))
            .unwrap_or_default()
    }

    async fn worn_steps(&mut self, client: &Client, c: &Combat) {
        let me = client.state().agent_id;
        let above = client.state().position + Vec3::new(0.0, 0.0, 4.0);
        let rain = |damage: f32| format!("rain <{},{},{}> {damage}", above.x, above.y, above.z);

        // five bullets fall on the bot, and the glider watches the physics
        let t = Instant::now();
        // the same work without damage: where one thread runs all scripts, it holds up the glider's
        let quiet = self.stood(client, c, Some("busy".into())).await;
        let before = c.health(client).await;
        let mut events = client.subscribe();
        let hit = self.stood(client, c, Some(rain(8.0))).await;
        let health = c.health(client).await;
        let mut hits = Vec::new();
        while let Some(l) = heard(&mut events, &c.line("landed"), Duration::from_secs(1)).await {
            hits.push(l);
        }
        self.emit(
            client,
            "cbw-region-goes-on",
            goes_on(&quiet, &hit),
            t,
            format!(
                "physics stood still {:.0} ms at most in {} moves, {:.0} ms when the script only works",
                hit.first().unwrap_or(&f32::NAN) * 1000.0,
                hit.get(1).unwrap_or(&0.0),
                quiet.first().unwrap_or(&f32::NAN) * 1000.0
            ),
        );
        self.emit(
            client,
            "cbw-bullets-halved",
            hits.len() == 5
                && hits.iter().all(|l| numbers(l).first() == Some(&4.0))
                && before.is_some_and(|b| about(health, b - 20.0)),
            t,
            format!("{hits:?}, health {} then {}", shown(before), shown(health)),
        );

        // a script deals damage, and sets health: halved, and it goes on when that has landed
        for (what, order) in [
            ("cbw-lldamage", format!("hit {me} 30")),
            ("cbw-llsethealth", format!("set {me} 40")),
        ] {
            let t = Instant::now();
            let before = c.health(client).await;
            let mut events = client.subscribe();
            c.order(client, &order).await;
            let after = heard(&mut events, &c.line("after"), ANSWER_WAIT)
                .await
                .and_then(|l| numbers(&l).first().copied());
            let want = before.map(|b| {
                if what == "cbw-lldamage" {
                    b - 15.0
                } else {
                    (b + 40.0) / 2.0
                }
            });
            // no more than the health it regains meanwhile
            self.emit(
                client,
                what,
                matches!((want, after), (Some(w), Some(a)) if (a - w).abs() < 1.5),
                t,
                format!(
                    "health {}, then the script reads {}, {} expected",
                    shown(before),
                    shown(after),
                    shown(want)
                ),
            );
        }

        // Five bullets of 100, the most a bullet can do, halved. The bot dies and lives again, and
        // its health is what the combat log adds up to, plus what it regains meanwhile
        tokio::time::sleep(LOG_DELAY).await; // the log of the steps before
        let t = Instant::now();
        let before = c.health(client).await.unwrap_or(f32::NAN);
        let mut log = client.subscribe();
        c.order(client, &rain(100.0)).await;
        let mut tally = Tally::new(before);
        while let Some(line) =
            heard_with(&mut log, &c.line("log"), Duration::from_secs(5), |_| true).await
        {
            if let Ok(e) = serde_json::from_str(&line)
                && field(&e, "target") == me.to_string()
            {
                tally.add(&e);
            }
        }
        let home = self.opts.home.clone();
        let back = above - Vec3::new(0.0, 0.0, 4.0);
        self.teleport(client, "cbw-after-death", &home, back).await;
        let health = c.health(client).await;
        self.emit(
            client,
            "cbw-death",
            tally.hits == 5
                && tally.deaths > 0
                && health.is_some_and(|h| tally.agrees(h, t.elapsed())),
            t,
            format!(
                "{} hits and {} deaths, health {before:.1} then {}, {:.1} by the log",
                tally.hits,
                tally.deaths,
                shown(health),
                tally.health
            ),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_region_goes_on_when_the_glider_keeps_moving() {
        assert!(goes_on(&[0.095, 43.0], &[0.097, 42.0]));
        assert!(!goes_on(&[0.095, 43.0], &[0.150, 40.0]), "held up");
        assert!(!goes_on(&[0.0, 0.0], &[0.0, 0.0]), "it never moved");
        assert!(!goes_on(&[0.095, 43.0], &[]), "no answer");
    }

    #[test]
    fn the_log_adds_up_to_the_health() {
        let hit = json!({"event": "DAMAGE", "damage": 50});
        let death = json!({"event": "DEATH"});
        let mut t = Tally::new(53.5);
        t.add(&hit);
        assert_eq!(t.health, 3.5);
        t.add(&hit);
        assert_eq!(t.health, 0.0, "never below 0");
        t.add(&death);
        t.add(&hit);
        assert_eq!((t.health, t.hits, t.deaths), (50.0, 3, 1));

        let ten = Duration::from_secs(10);
        assert!(t.agrees(50.0, ten));
        assert!(t.agrees(55.0, ten), "it regains some");
        assert!(!t.agrees(100.0, ten), "a hit was lost");
        assert!(!t.agrees(0.0, ten), "a hit counted twice");
    }
}
