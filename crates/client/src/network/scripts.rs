//! The session's side of scripts: saves through UpdateScriptAgent and UpdateScriptTask, an
//! object's contents (RequestTaskInventory, ReplyTaskInventory, then the file by xfer, as
//! LLViewerObject::requestInventory and processTaskInv do; Aurora's session/object_actions.rs),
//! and a script's running state (GetScriptRunning, answered by ScriptRunningReply over UDP or the
//! event queue; SetScriptRunning, ScriptReset, as LLLiveLSLEditor sends them).

use super::Session;
use crate::mutes::{LL_PATH_CACHE, Step, XferDownload, xfer_id};
use crate::scripts::{ScriptRunning, TaskItem, parse_task_inventory};
use ferro_msg::msgs::*;
use std::collections::HashMap;
use std::time::{Duration, Instant};
use tokio::sync::oneshot;
use uuid::Uuid;

type TaskReply = oneshot::Sender<Result<Vec<TaskItem>, String>>;

/// How long an object's contents may take before their waiters are let go.
const TASK_WAIT: Duration = Duration::from_secs(30);

#[derive(Default)]
pub(crate) struct ScriptWaits {
    /// Those who wait for an object's contents, by its key.
    tasks: HashMap<Uuid, (Instant, Vec<TaskReply>)>,
    /// Contents files being downloaded, with the object they are of.
    xfers: Vec<(Uuid, XferDownload)>,
    /// Those who wait for a script's running state, by object and item.
    running: Vec<((Uuid, Uuid), oneshot::Sender<ScriptRunning>)>,
}

impl Session<'_> {
    /// Fail region-scoped script work instead of letting a later region complete it.
    pub(super) fn reset_script_waits(&mut self) {
        for (_, (_, waiters)) in self.scripts.tasks.drain() {
            for waiter in waiters {
                let _ = waiter.send(Err("the region changed".into()));
            }
        }
        self.scripts.xfers.clear();
        self.scripts.running.clear();
    }

    /// LLViewerObject::requestInventory: the region answers with the file's name.
    pub(super) fn request_task_inventory(&mut self, local_id: u32, object: Uuid, reply: TaskReply) {
        let entry = self
            .scripts
            .tasks
            .entry(object)
            .or_insert_with(|| (Instant::now(), Vec::new()));
        entry.1.retain(|waiter| !waiter.is_closed());
        let ask = entry.1.is_empty();
        if ask {
            entry.0 = Instant::now();
        }
        entry.1.push(reply);
        if ask {
            let mut m = RequestTaskInventory::default();
            m.agent_data.agent_id = self.login.agent_id;
            m.agent_data.session_id = self.login.session_id;
            m.inventory_data.local_id = local_id;
            self.send(&m, true);
        }
    }

    fn answer_task(&mut self, object: Uuid, answer: Result<Vec<TaskItem>, String>) {
        if let Some((_, waiters)) = self.scripts.tasks.remove(&object) {
            for w in waiters {
                let _ = w.send(answer.clone());
            }
        }
    }

    /// LLViewerObject::processTaskInv: no file is an empty object; else the file by xfer.
    pub(super) fn on_reply_task_inventory(&mut self, m: &ReplyTaskInventory) {
        let object = m.inventory_data.task_id;
        if !self.scripts.tasks.contains_key(&object) {
            return;
        }
        if ferro_msg::field_str(&m.inventory_data.filename).is_empty() {
            self.answer_task(object, Ok(Vec::new()));
            return;
        }
        let id = xfer_id();
        let mut r = RequestXfer::default();
        r.xfer_id.id = id;
        r.xfer_id.filename = m.inventory_data.filename.clone();
        r.xfer_id.file_path = LL_PATH_CACHE;
        r.xfer_id.delete_on_completion = true;
        r.xfer_id.use_big_packets = false;
        r.xfer_id.v_file_id = Uuid::nil();
        r.xfer_id.v_file_type = -1;
        self.send(&r, true);
        self.scripts.xfers.push((object, XferDownload::new(id)));
    }

    /// A packet of a contents file; false when it is not one.
    pub(super) fn on_task_xfer_packet(&mut self, m: &SendXferPacket) -> bool {
        let Some(at) = self
            .scripts
            .xfers
            .iter()
            .position(|(_, x)| x.id == m.xfer_id.id)
        else {
            return false;
        };
        let (object, x) = &mut self.scripts.xfers[at];
        let object = *object;
        let step = x.packet(m.xfer_id.id, m.xfer_id.packet, &m.data_packet.data);
        let confirm = |s: &mut Self, packet: u32| {
            let mut c = ConfirmXferPacket::default();
            c.xfer_id.id = m.xfer_id.id;
            c.xfer_id.packet = packet;
            s.send(&c, false);
        };
        match step {
            Step::Ignore => {}
            Step::Confirm(n) => confirm(self, n),
            Step::Done(n, text) => {
                confirm(self, n);
                self.scripts.xfers.remove(at);
                self.answer_task(object, Ok(parse_task_inventory(&text)));
            }
            Step::Fail(why) => {
                self.scripts.xfers.remove(at);
                self.answer_task(object, Err(why.into()));
            }
        }
        true
    }

    /// AbortXfer of a contents file; false when it is not one.
    pub(super) fn on_task_xfer_abort(&mut self, m: &AbortXfer) -> bool {
        let Some(at) = self
            .scripts
            .xfers
            .iter()
            .position(|(_, x)| x.id == m.xfer_id.id)
        else {
            return false;
        };
        let (object, _) = self.scripts.xfers.remove(at);
        self.answer_task(
            object,
            Err(format!(
                "the region aborted the file ({})",
                m.xfer_id.result
            )),
        );
        true
    }

    /// Contents never answered: their waiters are let go.
    pub(super) fn expire_script_waits(&mut self) {
        let old: Vec<Uuid> = self
            .scripts
            .tasks
            .iter()
            .filter(|(_, (t, _))| t.elapsed() > TASK_WAIT)
            .map(|(o, _)| *o)
            .collect();
        for o in old {
            self.scripts.xfers.retain(|(x, _)| *x != o);
            self.answer_task(o, Err("the region did not send the contents".into()));
        }
        self.scripts.running.retain(|(_, r)| !r.is_closed());
    }

    pub(super) fn request_script_running(
        &mut self,
        object: Uuid,
        item: Uuid,
        reply: oneshot::Sender<ScriptRunning>,
    ) {
        self.scripts.running.push(((object, item), reply));
        let mut m = GetScriptRunning::default();
        m.script.object_id = object;
        m.script.item_id = item;
        self.send(&m, true);
    }

    /// ScriptRunningReply, over UDP or the event queue.
    pub(super) fn on_script_running(&mut self, r: ScriptRunning) {
        let key = (r.object, r.item);
        let (mine, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.scripts.running)
            .into_iter()
            .partition(|(k, _)| *k == key);
        self.scripts.running = rest;
        for (_, w) in mine {
            let _ = w.send(r.clone());
        }
    }

    /// LLLiveLSLEditor::onRunningCheckboxClicked: SetScriptRunning.
    pub(super) fn set_script_running(&mut self, object: Uuid, item: Uuid, running: bool) {
        let mut m = SetScriptRunning::default();
        m.agent_data.agent_id = self.login.agent_id;
        m.agent_data.session_id = self.login.session_id;
        m.script.object_id = object;
        m.script.item_id = item;
        m.script.running = running;
        self.send(&m, true);
    }

    /// LLLiveLSLEditor::onReset: ScriptReset.
    pub(super) fn reset_script(&mut self, object: Uuid, item: Uuid) {
        let mut m = ScriptReset::default();
        m.agent_data.agent_id = self.login.agent_id;
        m.agent_data.session_id = self.login.session_id;
        m.script.object_id = object;
        m.script.item_id = item;
        self.send(&m, true);
    }
}
