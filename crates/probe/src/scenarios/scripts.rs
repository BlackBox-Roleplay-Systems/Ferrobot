//! Scripts, as a builder uses them: a script made in the inventory and its source saved, put into
//! a box, read back from the box's contents; it runs (its state_entry speaks), answers a touch with
//! a dialog whose button the bot presses, stops, starts and resets; its source saved again inside
//! the box compiles, a deliberate error is reported by the compiler. The box then goes. The region
//! tells which engine runs the script when it can (Tranquillity: YEngine or Phlox).

use super::objects::{item_keys, landed, new_box, new_item_in, root};
use super::{Probe, poll};
use ferro_client::scripts::TaskItem;
use ferro_client::{Client, Event};
use glam::Vec3;
use std::time::{Duration, Instant};
use tokio::sync::broadcast::Receiver;
use tokio::sync::broadcast::error::RecvError;
use uuid::Uuid;

/// LLFolderType::FT_LSL_TEXT, LLAssetType::AT_LSL_TEXT, AT_OBJECT.
const SCRIPTS: i32 = 10;
const AT_LSL_TEXT: i32 = 10;
const AT_OBJECT: i32 = 6;
/// LLFolderType::FT_TRASH.
const TRASH: i32 = 14;
/// How long a script may take to start and speak, or to answer.
const SCRIPT_WAIT: Duration = Duration::from_secs(20);
/// How long a stopped script is given to answer a touch it must not hear.
const SILENCE: Duration = Duration::from_secs(4);
/// The dialog's buttons; the bot presses the second.
const BUTTONS: [&str; 2] = ["Alpha", "Beta"];

/// The script: it says when it starts, answers a touch, shows a dialog and says the button
/// pressed. Every line carries `tag`, so that only this run's are taken.
fn source(tag: &str, ready: &str) -> String {
    format!(
        r#"integer ch;
default
{{
    state_entry()
    {{
        llSay(0, "{ready} {tag}");
    }}
    touch_start(integer n)
    {{
        key who = llDetectedKey(0);
        llSay(0, "probe-touched {tag}");
        ch = -100000 - (integer)llFrand(100000.0);
        llListen(ch, "", who, "");
        llDialog(who, "Pick one {tag}", ["{a}", "{b}"], ch);
    }}
    listen(integer c, string name, key id, string msg)
    {{
        llSay(0, "probe-chose {tag} " + msg);
    }}
}}
"#,
        a = BUTTONS[0],
        b = BUTTONS[1],
    )
}

/// A script that does not compile: a statement without its semicolon.
const BROKEN: &str = "// __COMPILE_ERROR__\ndefault\n{\n    state_entry()\n    {\n        llSay(0, \"no semicolon\")\n    }\n}\n";

/// The next line said by `object` that `pick` takes, within `wait`.
async fn said_by<T>(
    events: &mut Receiver<Event>,
    object: Uuid,
    wait: Duration,
    pick: impl Fn(&str) -> Option<T>,
) -> Option<T> {
    next(events, wait, |e| match e {
        Event::Chat(c) if c.source_id == object => pick(&c.message),
        _ => None,
    })
    .await
}

async fn next<T>(
    events: &mut Receiver<Event>,
    wait: Duration,
    pick: impl Fn(&Event) -> Option<T>,
) -> Option<T> {
    tokio::time::timeout(wait, async {
        loop {
            match events.recv().await {
                Ok(e) => {
                    if let Some(v) = pick(&e) {
                        return Some(v);
                    }
                }
                Err(RecvError::Closed) => return None,
                Err(RecvError::Lagged(_)) => {}
            }
        }
    })
    .await
    .ok()
    .flatten()
}

/// Forget what came before an action: only what it causes counts.
fn drain(events: &mut Receiver<Event>) {
    while !matches!(
        events.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty
            | tokio::sync::broadcast::error::TryRecvError::Closed)
    ) {}
}

/// The script of this name in the object's contents, polled for `wait`.
async fn script_in(
    client: &Client,
    local_id: u32,
    object: Uuid,
    name: &str,
    wait: Duration,
) -> (Option<TaskItem>, String) {
    let last = std::sync::Mutex::new(String::new());
    let found = poll(wait, Duration::from_millis(500), || async {
        match client.task_inventory(local_id, object).await {
            Ok(items) => {
                let names: Vec<&str> = items.iter().map(|i| i.name.as_str()).collect();
                *last.lock().unwrap_or_else(|e| e.into_inner()) =
                    format!("contents: {}", names.join(", "));
                items
                    .iter()
                    .find(|i| i.name == name && i.asset_type == AT_LSL_TEXT)
                    .cloned()
            }
            Err(e) => {
                *last.lock().unwrap_or_else(|e| e.into_inner()) = e.to_string();
                None
            }
        }
    })
    .await;
    let note = last.into_inner().unwrap_or_else(|e| e.into_inner());
    (found, note)
}

impl Probe {
    pub(super) async fn scripts(&mut self, client: &Client) {
        let home = self.opts.home.clone();
        let spot = self.spot();
        if !self.teleport(client, "scr-setup", &home, spot).await {
            return;
        }
        landed(client).await;
        let tag = format!(
            "{}-{:04x}",
            self.round,
            (Uuid::new_v4().as_u128() & 0xffff) as u16
        );
        let t = Instant::now();
        let at = client.state().position + Vec3::new(2.0, 0.0, 0.0);
        let the_box = match new_box(client, at).await {
            Ok(b) => b,
            Err(e) => {
                self.emit(client, "scr-box", false, t, e);
                return;
            }
        };
        self.emit(client, "scr-box", true, t, String::new());
        let mut made = Vec::new();
        self.scripts_in_box(client, the_box.local_id, the_box.full_id, &tag, &mut made)
            .await;

        // the box goes, and the script item with it; the box's copy in the Trash too
        let t = Instant::now();
        let trash = super::objects::system_folder(client, TRASH).await;
        let in_trash = match trash {
            Some(f) => match item_keys(client, f).await {
                Ok(keys) => keys,
                Err(e) => {
                    self.emit(client, "scr-delete", false, t, e);
                    return;
                }
            },
            None => Default::default(),
        };
        let ok = client.delete_object(the_box.local_id).await.is_ok()
            && matches!(
                super::poll_result(
                    Duration::from_secs(15),
                    Duration::from_millis(200),
                    || async { Ok(root(client, the_box.full_id).await?.is_none().then_some(())) },
                )
                .await,
                Ok(Some(()))
            );
        self.emit(client, "scr-delete", ok, t, String::new());
        if let Some(f) = trash {
            match new_item_in(client, f, &in_trash, AT_OBJECT, Duration::from_secs(5)).await {
                Ok(Some(c)) => made.push(c.id),
                Ok(None) => {}
                Err(e) => {
                    self.emit(client, "scr-delete", false, t, e);
                    return;
                }
            }
        }
        if !made.is_empty() {
            let _ = client.remove_items(made).await;
        }
    }

    async fn scripts_in_box(
        &mut self,
        client: &Client,
        local_id: u32,
        object: Uuid,
        tag: &str,
        made: &mut Vec<Uuid>,
    ) {
        // made in the inventory, its source saved there
        let t = Instant::now();
        let root_folder = client.inventory_root();
        let folder = super::objects::system_folder(client, SCRIPTS)
            .await
            .unwrap_or(root_folder);
        let name = format!("Probe script {tag}");
        let item = match client.create_script(folder, &name).await {
            Ok(i) => i,
            Err(e) => {
                self.emit(client, "scr-create", false, t, e.to_string());
                return;
            }
        };
        made.push(item);
        let record = client.inventory_item(item).await.ok().flatten();
        let ok = record.as_ref().is_some_and(|i| i.asset_type == AT_LSL_TEXT);
        self.emit(
            client,
            "scr-create",
            ok,
            t,
            match &record {
                None => "the item is not in the inventory".into(),
                Some(i) => format!(
                    "in {}, type {}",
                    client
                        .folder_name(i.parent)
                        .unwrap_or_else(|| i.parent.to_string()),
                    i.asset_type
                ),
            },
        );
        let t = Instant::now();
        let saved = client.save_script(item, &source(tag, "probe-ready")).await;
        let (ok, note) = match &saved {
            Err(e) => (false, e.to_string()),
            Ok(s) if s.compiled == Some(false) => (
                false,
                format!("stored, compile errors: {}", s.errors.join(" / ")),
            ),
            Ok(s) => (
                true,
                match s.compiled {
                    None => format!("stored as {}, not compiled", s.asset),
                    Some(true) => format!("stored as {}, compiled", s.asset),
                    Some(false) => format!("stored, compile errors: {}", s.errors.join(" / ")),
                },
            ),
        };
        self.emit(client, "scr-save-agent", ok, t, note);
        if !ok {
            return;
        }
        let Some(item) = client.inventory_item(item).await.ok().flatten() else {
            return;
        };

        // into the box, running; read back from its contents
        let mut events = client.subscribe();
        let t = Instant::now();
        if let Err(e) = client.give_to_object(local_id, item, true).await {
            self.emit(client, "scr-into-box", false, t, e.to_string());
            return;
        }
        let (script, note) = script_in(client, local_id, object, &name, SCRIPT_WAIT).await;
        self.emit(client, "scr-contents", script.is_some(), t, note);
        let Some(script) = script else {
            return;
        };
        let task_item = script.item_id;
        let ready = format!("probe-ready {tag}");
        let started = said_by(&mut events, object, SCRIPT_WAIT, |m| {
            (m == ready).then_some(())
        })
        .await
        .is_some();
        self.emit(
            client,
            "scr-runs",
            started,
            t,
            if started {
                String::new()
            } else {
                "the script said nothing: not started".into()
            },
        );

        // the engine, as the region tells it
        let t = Instant::now();
        let (ok, note) = match client.script_running(object, task_item).await {
            Err(e) => (false, format!("no ScriptRunningReply: {e}")),
            Ok(r) => (
                r.running,
                format!(
                    "running {}, mono {}, engine {}{}",
                    r.running,
                    r.mono,
                    r.engine.as_deref().unwrap_or("not told"),
                    r.engine_choice
                        .as_deref()
                        .filter(|c| !c.is_empty())
                        .map(|c| format!(" (chosen: {c})"))
                        .unwrap_or_default()
                ),
            ),
        };
        self.emit(client, "scr-engine", ok, t, note);

        // a touch, answered with a dialog; a button pressed
        let t = Instant::now();
        let touched = format!("probe-touched {tag}");
        drain(&mut events);
        let _ = client.click_object(local_id).await;
        let heard = said_by(&mut events, object, SCRIPT_WAIT, |m| {
            (m == touched).then_some(())
        })
        .await
        .is_some();
        self.emit(
            client,
            "scr-touch",
            heard,
            t,
            if heard {
                String::new()
            } else {
                "no answer to the touch".into()
            },
        );
        if heard {
            let t = Instant::now();
            let dialog = next(&mut events, SCRIPT_WAIT, |e| match e {
                Event::ScriptDialog(d) if d.object_id == object => Some(d.clone()),
                _ => None,
            })
            .await;
            let (ok, note) = match dialog {
                None => (false, "no dialog".to_owned()),
                Some(d) => match d.buttons.iter().position(|b| b == BUTTONS[1]) {
                    None => (false, format!("other buttons: {:?}", d.buttons)),
                    Some(index) => {
                        let _ = client
                            .reply_dialog(object, d.channel, index as i32, BUTTONS[1])
                            .await;
                        let chose = format!("probe-chose {tag} {}", BUTTONS[1]);
                        let answered = said_by(&mut events, object, SCRIPT_WAIT, |m| {
                            (m == chose).then_some(())
                        })
                        .await
                        .is_some();
                        if answered {
                            (true, format!("channel {}", d.channel))
                        } else {
                            (false, "the script did not hear the button".into())
                        }
                    }
                },
            };
            self.emit(client, "scr-dialog", ok, t, note);
        }

        // stopped: no answer to a touch; started again
        let t = Instant::now();
        let _ = client.set_script_running(object, task_item, false).await;
        let state = poll(
            Duration::from_secs(10),
            Duration::from_millis(500),
            || async {
                client
                    .script_running(object, task_item)
                    .await
                    .ok()
                    .filter(|r| !r.running)
            },
        )
        .await;
        drain(&mut events);
        let _ = client.click_object(local_id).await;
        let answered = said_by(&mut events, object, SILENCE, |m| {
            (m == touched).then_some(())
        })
        .await
        .is_some();
        let (ok, note) = match (state.is_some(), answered) {
            (true, false) => (true, String::new()),
            (false, a) => (
                false,
                format!("the region still shows it running (answered a touch: {a})"),
            ),
            (true, true) => (false, "stopped, but it answered a touch".into()),
        };
        self.emit(client, "scr-stop", ok, t, note);
        let t = Instant::now();
        let _ = client.set_script_running(object, task_item, true).await;
        let running = poll(
            Duration::from_secs(10),
            Duration::from_millis(500),
            || async {
                client
                    .script_running(object, task_item)
                    .await
                    .ok()
                    .filter(|r| r.running)
            },
        )
        .await
        .is_some();
        self.emit(
            client,
            "scr-start",
            running,
            t,
            if running {
                String::new()
            } else {
                "not running again".into()
            },
        );

        // reset: state_entry again
        let t = Instant::now();
        drain(&mut events);
        let _ = client.reset_script(object, task_item).await;
        let again = said_by(&mut events, object, SCRIPT_WAIT, |m| {
            (m == ready).then_some(())
        })
        .await
        .is_some();
        self.emit(
            client,
            "scr-reset",
            again,
            t,
            if again {
                String::new()
            } else {
                "no state_entry after the reset".into()
            },
        );

        // saved again inside the box: compiled, and it runs the new source
        let t = Instant::now();
        let ready2 = format!("probe-ready2 {tag}");
        drain(&mut events);
        let saved = client
            .save_task_script(object, task_item, &source(tag, "probe-ready2"), true)
            .await;
        let spoke = said_by(&mut events, object, SCRIPT_WAIT, |m| {
            (m == ready2).then_some(())
        })
        .await
        .is_some();
        let (ok, note) = match &saved {
            Err(e) => (false, e.to_string()),
            Ok(s) if s.compiled == Some(true) && spoke => (true, String::new()),
            Ok(s) => (
                false,
                format!(
                    "compiled {:?}, errors {:?}, the new source {}",
                    s.compiled,
                    s.errors,
                    if spoke { "runs" } else { "said nothing" }
                ),
            ),
        };
        self.emit(client, "scr-save-task", ok, t, note);

        // a deliberate error: the compiler must say so
        let t = Instant::now();
        let (ok, note) = match client
            .save_task_script(object, task_item, BROKEN, true)
            .await
        {
            Err(e) => (false, e.to_string()),
            Ok(s) if s.compiled == Some(false) && !s.errors.is_empty() => {
                (true, s.errors.join(" / "))
            }
            Ok(s) => (
                false,
                format!("compiled {:?}, errors {:?}", s.compiled, s.errors),
            ),
        };
        self.emit(client, "scr-compile-error", ok, t, note);
    }
}
