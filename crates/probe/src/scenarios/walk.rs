//! How an avatar jumps and walks up low steps: a level floor in the air with rows of low blocks
//! on it, the bot holding the keys, and a script in the region that reads the bot's place all
//! the time. A jump is as high standing, walking and running (4.5 m, measured by hand on Second
//! Life); a low step neither stops the avatar nor throws it into the air.

use super::objects::{item_keys, landed, new_box, new_box_sized, root, system_folder};
use super::{Online, Probe, poll};
use ferro_client::objects::Root;
use ferro_client::{Client, Event, Move, walking::WalkKey};
use glam::Vec3;
use std::time::{Duration, Instant};
use tokio::sync::broadcast::Receiver;
use tokio::sync::broadcast::error::RecvError;
use uuid::Uuid;

/// LLFolderType: Scripts, Trash; LLAssetType::AT_OBJECT.
const SCRIPTS: i32 = 10;
const TRASH: i32 = 14;
const AT_OBJECT: i32 = 6;
/// The channel the tracker takes orders on, and a shout's chat type (100 m).
const ORDERS: i32 = 78;
const SHOUT: u8 = 2;

/// The middle of the floor's top, and its size.
const FLOOR: Vec3 = Vec3::new(128.0, 128.0, 60.0);
const FLOOR_SIZE: Vec3 = Vec3::new(64.0, 24.0, 1.0);
/// The blocks' heights, from west to east, `DEPTH` metres deep. One every `PITCH` metres, so that a
/// running avatar is on the floor again before the next one; nearer for a slow one.
const HEIGHTS: [f32; 8] = [0.01, 0.02, 0.05, 0.1, 0.2, 0.3, 0.4, 0.5];
const PITCH: f32 = 6.5;
const SLOW_PITCH: f32 = 3.2;
const DEPTH: f32 = 2.0;
/// Where the first block starts, and where the bot sets off.
const FIRST: f32 = FLOOR.x - 24.0;
const START: f32 = FLOOR.x - 28.0;
/// The rows of solid and of hollow blocks, and the empty way between them.
const SOLID: f32 = FLOOR.y - 8.0;
const HOLLOW: f32 = FLOOR.y + 8.0;

const JUMP_HEIGHT: f32 = 4.5;
const JUMP_SLACK: f32 = 0.15;
/// How far above a block the avatar may come.
const BUMP: f32 = 0.15;

/// A block's part of the row starts this far before it, and lasts to the next one's.
const BEFORE: f32 = 0.5;
/// What the tracker says for a block the bot never came to.
const UNSEEN: f32 = -1.0;

const TRACKER: &str = r#"
vector at() { return llList2Vector(llGetObjectDetails(llGetOwner(), [OBJECT_POS]), 0); }
track_jump(float secs)
{
    vector p = at();
    float z = p.z;
    float top = p.z;
    float x; float t; float way; float air;
    integer up; integer n;
    llShout(0, "ready TAG");
    llResetTime();
    while (llGetTime() < secs)
    {
        p = at();
        ++n;
        if (p.z > top) top = p.z;
        if (p.z > z + 0.5)
        {
            if (!up) { up = TRUE; x = p.x; t = llGetTime(); }
            way = p.x - x;
            air = llGetTime() - t;
        }
        llSleep(0.02);
    }
    float speed;
    if (air > 0.0) speed = way / air;
    llShout(0, "jumped TAG " + (string)(top - z) + " " + (string)(p.z - z) + " " + (string)air
        + " " + (string)speed + " " + (string)n);
}
track_steps(float first, float pitch, integer blocks, float secs)
{
    vector p = at();
    float z = p.z;
    list tops;
    integer i;
    for (i = 0; i < blocks; ++i) tops += [-1.0];
    integer done; integer n;
    llShout(0, "ready TAG");
    llResetTime();
    while (!done && llGetTime() < secs)
    {
        p = at();
        ++n;
        if (p.x >= first)
        {
            i = (integer)((p.x - first) / pitch);
            if (i >= blocks) done = TRUE;
            else if (p.z - z > llList2Float(tops, i)) tops = llListReplaceList(tops, [p.z - z], i, i);
        }
        llSleep(0.02);
    }
    llShout(0, "walked TAG " + (string)llGetTime() + " " + (string)p.x + " " + (string)n + " "
        + llDumpList2String(tops, " "));
}
default
{
    state_entry() { llListen(78, "", llGetOwner(), ""); llShout(0, "tracker-up TAG"); }
    listen(integer channel, string name, key id, string message)
    {
        list o = llParseString2List(message, [" "], []);
        if (llList2String(o, 0) == "jump") track_jump(llList2Float(o, 1));
        else track_steps(llList2Float(o, 1), llList2Float(o, 2), llList2Integer(o, 3), llList2Float(o, 4));
    }
}
"#;

const HOLLOWER: &str = r#"
default
{
    state_entry()
    {
        llSetPrimitiveParams([PRIM_TYPE, PRIM_TYPE_BOX, 0, <0.0, 1.0, 0.0>, 0.1, ZERO_VECTOR, <1.0, 1.0, 0.0>, ZERO_VECTOR]);
        llShout(0, "hollow TAG " + (string)llGetKey());
    }
}
"#;

/// The rest of the next line that starts with `head`.
async fn heard(events: &mut Receiver<Event>, head: &str, wait: Duration) -> Option<String> {
    tokio::time::timeout(wait, async {
        loop {
            match events.recv().await {
                Ok(Event::Chat(c)) => {
                    if let Some(rest) = c.message.strip_prefix(head) {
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

fn numbers(line: &str) -> Vec<f32> {
    line.split_whitespace()
        .filter_map(|n| n.parse().ok())
        .collect()
}

/// The tracker's "jumped" line: how high, how far above the start at the end, the time and speed
/// in the air, and how many times it read the place.
fn judge_jump(said: &str) -> (bool, String) {
    let [top, end, air, speed, readings] = numbers(said)[..] else {
        return (false, format!("not understood: {said}"));
    };
    (
        (top - JUMP_HEIGHT).abs() <= JUMP_SLACK && end.abs() < 0.1,
        format!(
            "{top:.2} m high, {speed:.2} m/s in the air for {air:.2} s, ended {end:.2} m up ({readings} readings)"
        ),
    )
}

/// The tracker's "walked" line: the time, where the bot ended, the readings, then how high it was
/// at each block. Right when it passed them all, was on each, and never far above one.
fn judge_row(said: &str, pitch: f32) -> (bool, String) {
    let n = numbers(said);
    if n.len() != 3 + HEIGHTS.len() {
        return (false, format!("not understood: {said}"));
    }
    let passed = n[1] >= FIRST - BEFORE + pitch * HEIGHTS.len() as f32;
    let mut fine = true;
    let mut rose = Vec::new();
    for (h, top) in HEIGHTS.into_iter().zip(n[3..].iter().copied()) {
        fine &= (-0.03..=BUMP).contains(&(top - h));
        rose.push(if top <= UNSEEN {
            format!("{:.0} cm not reached", h * 100.0)
        } else {
            format!("{:.0} cm: {:.0} cm", h * 100.0, top * 100.0)
        });
    }
    let end = if passed {
        "all passed".to_owned()
    } else {
        format!("stopped at x {:.2}", n[1])
    };
    (
        passed && fine,
        format!(
            "{end}, in {:.1} s ({} readings); rose at {}",
            n[0],
            n[2],
            rose.join(", ")
        ),
    )
}

/// How the bot goes.
#[derive(Clone, Copy, PartialEq)]
enum Pace {
    Stand,
    Slow,
    Walk,
    Run,
}

impl Pace {
    fn name(self) -> &'static str {
        match self {
            Pace::Stand => "stand",
            Pace::Slow => "slow",
            Pace::Walk => "walk",
            Pace::Run => "run",
        }
    }

    async fn go(self, client: &Client) {
        let _ = client.move_bot(Move::AlwaysRun(self == Pace::Run)).await;
        let _ = client.move_bot(Move::Slow(self == Pace::Slow)).await;
        if self != Pace::Stand {
            let _ = client
                .move_bot(Move::Walk(WalkKey::Forward, Duration::from_secs(120)))
                .await;
        }
    }

    async fn stop(client: &Client) {
        let _ = client.move_bot(Move::WalkStop).await;
        let _ = client.move_bot(Move::Slow(false)).await;
        let _ = client.move_bot(Move::AlwaysRun(false)).await;
    }
}

struct Course {
    tag: String,
    boxes: Vec<Root>,
    made: Vec<Uuid>,
    pitch: f32,
}

impl Course {
    /// A script in the inventory, its source tagged.
    async fn script(&mut self, client: &Client, name: &str, source: &str) -> Result<Uuid, String> {
        let folder = system_folder(client, SCRIPTS)
            .await
            .unwrap_or(client.inventory_root());
        let item = client
            .create_script(folder, &format!("Probe {name} {}", self.tag))
            .await
            .map_err(|e| e.to_string())?;
        self.made.push(item);
        client
            .save_script(item, &source.replace("TAG", &self.tag))
            .await
            .map_err(|e| e.to_string())?;
        Ok(item)
    }

    async fn put(
        &self,
        client: &Client,
        item: Uuid,
        into: &Root,
        says: &str,
    ) -> Result<(), String> {
        let record = client
            .inventory_item(item)
            .await
            .ok()
            .flatten()
            .ok_or("the script is not in the inventory")?;
        let mut events = client.subscribe();
        client
            .give_to_object(into.local_id, record, true)
            .await
            .map_err(|e| e.to_string())?;
        heard(
            &mut events,
            &format!("{says} {}", self.tag),
            Duration::from_secs(30),
        )
        .await
        .map(|_| ())
        .ok_or(format!("no \"{says}\": the script did not start"))
    }

    /// A box with its middle exactly there.
    async fn place(&mut self, client: &Client, middle: Vec3, size: Vec3) -> Result<Root, String> {
        let made = new_box_sized(client, middle, size).await?;
        self.boxes.push(made.clone());
        client
            .move_object(made.local_id, middle)
            .await
            .map_err(|e| e.to_string())?;
        poll(
            Duration::from_secs(10),
            Duration::from_millis(100),
            || async {
                root(client, made.full_id)
                    .await
                    .filter(|r| r.position.distance(middle) < 0.002)
            },
        )
        .await
        .ok_or(format!("a box did not come to {middle}"))
    }

    async fn build(&mut self, client: &Client) -> Result<(), String> {
        self.place(client, FLOOR - Vec3::Z * FLOOR_SIZE.z / 2.0, FLOOR_SIZE)
            .await?;
        let hollower = self.script(client, "hollower", HOLLOWER).await?;
        for (y, hollow) in [(SOLID, false), (HOLLOW, true)] {
            for (i, h) in HEIGHTS.into_iter().enumerate() {
                let middle = Vec3::new(
                    FIRST + self.pitch * i as f32 + DEPTH / 2.0,
                    y,
                    FLOOR.z + h / 2.0,
                );
                let b = self.place(client, middle, Vec3::new(DEPTH, 6.0, h)).await?;
                if hollow {
                    self.put(client, hollower, &b, "hollow").await?;
                }
            }
        }
        let tracker = self.script(client, "tracker", TRACKER).await?;
        let b = new_box(client, FLOOR + Vec3::new(0.0, 11.0, 3.0)).await?;
        self.boxes.push(b.clone());
        self.put(client, tracker, &b, "tracker-up").await
    }

    /// An order to the tracker, once it is tracking: what it will say is in the receiver.
    async fn track(&self, client: &Client, order: &str) -> Result<Receiver<Event>, String> {
        let mut events = client.subscribe();
        client
            .chat(order, ORDERS, SHOUT)
            .await
            .map_err(|e| e.to_string())?;
        heard(
            &mut events,
            &format!("ready {}", self.tag),
            Duration::from_secs(10),
        )
        .await
        .ok_or("the tracker did not answer")?;
        Ok(events)
    }
}

impl Probe {
    /// Jumps, and the rows of blocks walked and run over; or only the rows, slowly.
    pub(super) async fn walk(&mut self, on: Online, slowly: bool) -> Option<Online> {
        let client = on.client.clone();
        let home = self.opts.home.clone();
        let below = Vec3::new(FLOOR.x, FLOOR.y, 30.0);
        if !self.teleport(&client, "walk-setup", &home, below).await {
            return Some(on);
        }
        landed(&client).await;
        let mut c = Course {
            tag: format!("{:04x}", (Uuid::new_v4().as_u128() & 0xffff) as u16),
            boxes: Vec::new(),
            made: Vec::new(),
            pitch: if slowly { SLOW_PITCH } else { PITCH },
        };
        let t = Instant::now();
        let built = c.build(&client).await;
        self.emit(
            &client,
            "walk-course",
            built.is_ok(),
            t,
            built.clone().err().unwrap_or_default(),
        );
        if built.is_ok() {
            let (holds, paces): (&[u64], &[Pace]) = if slowly {
                (&[], &[Pace::Slow])
            } else {
                (&[300, 1200], &[Pace::Walk, Pace::Run])
            };
            for &hold in holds {
                for pace in [Pace::Stand, Pace::Walk, Pace::Run] {
                    self.one_jump(&client, &c, pace, Duration::from_millis(hold))
                        .await;
                }
            }
            for &pace in paces {
                for (y, kind) in [(SOLID, "solid"), (HOLLOW, "hollow")] {
                    self.one_row(&client, &c, pace, y, kind).await;
                }
            }
        }
        self.walk_clear(&client, c).await;
        Some(on)
    }

    /// The course deleted, and what it left in the inventory: the scripts, the boxes in the Trash.
    async fn walk_clear(&mut self, client: &Client, mut c: Course) {
        let t = Instant::now();
        let trash = system_folder(client, TRASH).await;
        let before = match trash {
            Some(f) => item_keys(client, f).await,
            None => Default::default(),
        };
        let mut deleted = 0;
        for b in &c.boxes {
            if client.delete_object(b.local_id).await.is_ok() {
                deleted += 1;
            }
        }
        let gone = poll(
            Duration::from_secs(20),
            Duration::from_millis(500),
            || async {
                let left = client.root_objects().await.ok()?;
                let mine = |r: &Root| c.boxes.iter().any(|b| b.full_id == r.full_id);
                (!left.iter().any(mine)).then_some(())
            },
        )
        .await
        .is_some();
        if let Some(f) = trash {
            // the items come a little after the boxes are gone
            let thrown = poll(
                Duration::from_secs(10),
                Duration::from_millis(500),
                || async {
                    let new: Vec<Uuid> = client
                        .folder_contents(f)
                        .await
                        .ok()?
                        .items
                        .into_iter()
                        .filter(|i| !before.contains(&i.id) && i.asset_type == AT_OBJECT)
                        .map(|i| i.id)
                        .collect();
                    (new.len() >= deleted).then_some(new)
                },
            )
            .await;
            c.made.extend(thrown.unwrap_or_default());
        }
        if !c.made.is_empty() {
            let _ = client.remove_items(c.made).await;
        }
        self.emit(
            client,
            "walk-clear",
            gone,
            t,
            format!("{deleted} of {} boxes", c.boxes.len()),
        );
    }

    /// To the west end of a row, standing still and facing east.
    async fn go_to_start(&mut self, client: &Client, y: f32) -> bool {
        let home = self.opts.home.clone();
        let to = Vec3::new(START, y, FLOOR.z + 1.5);
        let ok = self.teleport(client, "walk-start", &home, to).await;
        landed(client).await;
        let _ = client.move_bot(Move::Face(90.0)).await;
        tokio::time::sleep(Duration::from_secs(1)).await;
        let at = client.state().position;
        ok && (at.z - FLOOR.z - 1.0).abs() < 0.6
    }

    async fn one_jump(&mut self, client: &Client, c: &Course, pace: Pace, hold: Duration) {
        let what = format!("walk-jump-{}-{}ms", pace.name(), hold.as_millis());
        let on_floor = self.go_to_start(client, FLOOR.y).await;
        let t = Instant::now();
        let answer = async {
            if !on_floor {
                return Err(format!("not on the floor: {}", client.state().position));
            }
            let mut events = c.track(client, "jump 6").await?;
            pace.go(client).await;
            tokio::time::sleep(Duration::from_millis(1000)).await;
            let _ = client.move_bot(Move::Jump(hold)).await;
            // let go of the key before the end of the floor
            tokio::time::sleep(Duration::from_millis(3300)).await;
            Pace::stop(client).await;
            heard(
                &mut events,
                &format!("jumped {}", c.tag),
                Duration::from_secs(15),
            )
            .await
            .ok_or("the tracker did not say".to_owned())
        }
        .await;
        let (ok, note) = answer.map_or_else(|e| (false, e), |l| judge_jump(&l));
        self.emit(client, &what, ok, t, note);
    }

    async fn one_row(&mut self, client: &Client, c: &Course, pace: Pace, y: f32, kind: &str) {
        let what = format!("walk-steps-{}-{kind}", pace.name());
        let on_floor = self.go_to_start(client, y).await;
        let t = Instant::now();
        let secs = if pace == Pace::Slow { 75 } else { 20 };
        let answer = async {
            if !on_floor {
                return Err(format!("not on the floor: {}", client.state().position));
            }
            let order = format!(
                "steps {} {} {} {secs}",
                FIRST - BEFORE,
                c.pitch,
                HEIGHTS.len()
            );
            let mut events = c.track(client, &order).await?;
            pace.go(client).await;
            let said = heard(
                &mut events,
                &format!("walked {}", c.tag),
                Duration::from_secs(secs + 15),
            )
            .await;
            Pace::stop(client).await;
            said.ok_or("the tracker did not say".to_owned())
        }
        .await;
        let (ok, note) = answer.map_or_else(|e| (false, e), |l| judge_row(&l, c.pitch));
        self.emit(client, &what, ok, t, note);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_jump_is_judged_by_its_height_and_its_landing() {
        let (ok, note) = judge_jump("4.507 0.002 1.79 3.04 299");
        assert!(ok, "{note}");
        assert!(!judge_jump("0.81 0.0 0.52 2.7 299").0, "too low");
        assert!(!judge_jump("5.05 0.0 1.89 0.0 299").0, "too high");
        assert!(!judge_jump("4.5 0.6 1.7 0.0 299").0, "not down again");
        assert!(!judge_jump("4.5 0.0").0);
    }

    #[test]
    fn a_row_is_right_when_every_block_is_passed_without_a_bump() {
        let end = FIRST - BEFORE + PITCH * HEIGHTS.len() as f32;
        let row = |x: f32, tops: [f32; 8]| {
            let tops: Vec<String> = tops.iter().map(f32::to_string).collect();
            judge_row(&format!("17.5 {x} 870 {}", tops.join(" ")), PITCH)
        };
        let (ok, note) = row(end + 0.1, HEIGHTS);
        assert!(ok, "{note}");
        let mut thrown = HEIGHTS;
        thrown[3] = 0.33;
        assert!(!row(end + 0.1, thrown).0, "thrown up at 10 cm");
        let mut beside = HEIGHTS;
        beside[6] = 0.0;
        assert!(!row(end + 0.1, beside).0, "never on the 40 cm block");
        let mut stuck = [UNSEEN; 8];
        stuck[0] = 0.01;
        let (ok, note) = row(FIRST - 0.26, stuck);
        assert!(!ok);
        assert!(note.contains("stopped at x"), "{note}");
        assert!(note.contains("2 cm not reached"), "{note}");
        assert!(!judge_row("17.5 160", PITCH).0);
    }
}
