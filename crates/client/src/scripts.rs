//! Scripts: an LSL script's source saved to the bot's inventory or into an object (the
//! UpdateScriptAgent and UpdateScriptTask capabilities, with the region's compile result), an
//! object's contents (RequestTaskInventory, then the file by xfer), and a script's running state
//! (GetScriptRunning, SetScriptRunning, ScriptReset).
//!
//! Port of parts of aurora-net/src/scripts.rs (`upload_body`, `saved_reply`, `save`) and
//! aurora-net/src/task_inventory.rs (`parse_task_inventory`, trimmed to what a bot reads), Aurora
//! Viewer, see NOTICE.md. They follow LLScriptAssetUpload::generatePostBody, LLLiveLSLEditor and
//! LLViewerObject::loadTaskInvFile (indra/newview).

use crate::network::{InventoryRequest, ObjectRequest};
use crate::{Client, ClientError, Request};
use ferro_llsd::{Llsd, llsd_map};
use std::time::Duration;
use uuid::Uuid;

/// The longest source a save takes (Aurora's MAX_SOURCE).
pub const MAX_SOURCE: usize = 1024 * 1024;
/// LLAssetType::AT_LSL_TEXT, LLInventoryType::IT_LSL.
const AT_LSL_TEXT: i8 = 10;
const IT_LSL: i8 = 10;
/// A save's two requests and the compile, a minute at most (as Aurora).
const SAVE_TIMEOUT: Duration = Duration::from_secs(60);
/// An object's contents: the reply, then the file.
const TASK_INVENTORY_TIMEOUT: Duration = Duration::from_secs(30);

/// What the region answered a save: the asset stored, and whether it compiled.
#[derive(Debug, Clone, PartialEq)]
pub struct ScriptSaved {
    pub asset: Uuid,
    /// `None` when the answer does not say (OpenSim does not compile a script saved to the
    /// inventory; Second Life does).
    pub compiled: Option<bool>,
    pub errors: Vec<String>,
}

/// An item in an object's contents.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TaskItem {
    pub item_id: Uuid,
    pub asset_id: Uuid,
    /// LLAssetType.
    pub asset_type: i32,
    /// LLInventoryType.
    pub inv_type: i32,
    pub name: String,
    pub owner_id: Uuid,
    pub creator_id: Uuid,
    /// Its thumbnail, from the item's `metadata` line (LLSD XML on one line, as
    /// `LLInventoryItem::importLegacyStream` reads it); nil when none.
    pub thumbnail: Uuid,
}

/// A script's running state, as ScriptRunningReply tells it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ScriptRunning {
    pub object: Uuid,
    pub item: Uuid,
    pub running: bool,
    pub mono: bool,
    /// The engine running it, when the region tells (Tranquillity does to a viewer that asked
    /// the seed for SetScriptEngine).
    pub engine: Option<String>,
    pub engine_choice: Option<String>,
}

/// LLScriptAssetUpload::generatePostBody: the item, the target, and for an object its key and
/// whether the script runs once saved.
pub fn upload_body(object: Option<Uuid>, item: Uuid, mono: bool, running: bool) -> Llsd {
    let mut body = llsd_map! { "item_id" => item, "target" => if mono { "mono" } else { "lsl2" } };
    if let Some(object) = object {
        body.insert("task_id", object);
        body.insert("is_script_running", i32::from(running));
        body.insert("experience", Uuid::nil());
    }
    body
}

/// The uploader's answer: "complete" with the new asset, the compile result and its errors.
pub fn saved_reply(ack: &Llsd) -> Result<ScriptSaved, String> {
    if ack["state"].as_str() != "complete" || ack["new_asset"].as_uuid().is_nil() {
        return Err("the save was not completed".into());
    }
    let compiled = match &ack["compiled"] {
        Llsd::Undef => None,
        Llsd::Boolean(compiled) => Some(*compiled),
        _ => return Err("the save returned an invalid compile result".into()),
    };
    Ok(ScriptSaved {
        asset: ack["new_asset"].as_uuid(),
        compiled,
        errors: ack["errors"]
            .as_array()
            .iter()
            .map(Llsd::to_string_value)
            .collect(),
    })
}

/// A save: the capability offers an uploader, the source goes to it as it is.
pub(crate) async fn save(
    http: &reqwest::Client,
    cap: &str,
    body: Llsd,
    source: Vec<u8>,
) -> Result<ScriptSaved, String> {
    if source.len() > MAX_SOURCE {
        return Err("the source is too large".into());
    }
    tokio::time::timeout(SAVE_TIMEOUT, async {
        let offer = crate::caps::post_llsd(http, cap, &body)
            .await
            .map_err(|e| format!("the save was refused: {e}"))?;
        if offer["state"].as_str() != "upload" || offer["uploader"].as_str().is_empty() {
            return Err("the region offered no upload".to_owned());
        }
        let resp = http
            .post(offer["uploader"].as_str())
            .header("Content-Type", "application/octet-stream")
            .body(source)
            .send()
            .await
            .map_err(|e| format!("the upload failed: {}", e.without_url()))?;
        if !resp.status().is_success() {
            return Err(format!("the upload failed: HTTP {}", resp.status()));
        }
        let bytes = crate::caps::read_limited(resp, MAX_SOURCE)
            .await
            .map_err(|e| e.to_string())?;
        let ack = ferro_llsd::from_xml(&bytes).map_err(|_| "an unreadable answer".to_owned())?;
        saved_reply(&ack)
    })
    .await
    .map_err(|_| "the save timed out".to_owned())?
}

/// ScriptRunningReply as the event queue carries it (`Script`, an array of one map).
pub(crate) fn running_from_llsd(body: &Llsd) -> Option<ScriptRunning> {
    let s = body["Script"].at(0);
    let object = s["ObjectID"].as_uuid();
    if object.is_nil() {
        return None;
    }
    let text = |k: &str| match &s[k] {
        Llsd::Undef => None,
        v => Some(v.to_string_value()),
    };
    Some(ScriptRunning {
        object,
        item: s["ItemID"].as_uuid(),
        running: s["Running"].as_bool(),
        mono: s["Mono"].as_bool(),
        engine: text("Engine"),
        engine_choice: text("EngineChoice"),
    })
}

/// "keyword value": the first two words of a line.
fn keyword_value(line: &str) -> (&str, &str) {
    let mut it = line.split_whitespace();
    (it.next().unwrap_or(""), it.next().unwrap_or(""))
}

/// "name\tValue with spaces|": the text between the keyword and the '|'.
fn bar_value(line: &str) -> String {
    let t = line.trim_start();
    let rest = t.split_once(char::is_whitespace).map_or("", |(_, r)| r);
    let rest = rest.trim_start_matches(['\t', ' ']);
    rest.split('|').next().unwrap_or("").to_owned()
}

/// MAGIC_ID: the asset of a no-copy item comes XORed with it ("shadow_id").
const MAGIC_ID: Uuid = Uuid::from_u128(0x3c115e51_04f4_523c_9fa6_98aff1034730);

fn xor_magic(id: Uuid) -> Uuid {
    let mut b = *id.as_bytes();
    for (x, m) in b.iter_mut().zip(MAGIC_ID.as_bytes()) {
        *x ^= m;
    }
    Uuid::from_bytes(b)
}

/// An object's contents file (LLViewerObject::loadTaskInvFile): its items; the folder ("Contents")
/// and any block it cannot read are left out.
pub fn parse_task_inventory(text: &str) -> Vec<TaskItem> {
    let mut lines = text.lines();
    let mut out = Vec::new();
    while let Some(line) = lines.next() {
        if keyword_value(line).0 != "inv_item" {
            continue;
        }
        let mut i = TaskItem::default();
        let mut depth = 0;
        for line in lines.by_ref() {
            let (k, v) = keyword_value(line);
            match k {
                "{" => depth += 1,
                "}" => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                "item_id" => i.item_id = v.parse().unwrap_or_default(),
                "asset_id" => i.asset_id = v.parse().unwrap_or_default(),
                "shadow_id" => i.asset_id = xor_magic(v.parse().unwrap_or_default()),
                "type" => i.asset_type = crate::inventory::asset_type_from_name(v),
                "inv_type" => i.inv_type = crate::inventory::inv_type_from_name(v),
                "name" => i.name = bar_value(line),
                "owner_id" => i.owner_id = v.parse().unwrap_or_default(),
                "creator_id" => i.creator_id = v.parse().unwrap_or_default(),
                "metadata" => {
                    let text = line.trim_start().trim_start_matches("metadata").trim();
                    if let Ok(m) = ferro_llsd::from_xml(text.as_bytes()) {
                        i.thumbnail = m["thumbnail"]["asset_id"].as_uuid();
                    }
                }
                _ => {}
            }
        }
        if !i.item_id.is_nil() {
            out.push(i);
        }
        if out.len() > 10_000 {
            break;
        }
    }
    out
}

impl Client {
    /// A new script in a folder (CreateInventoryItem, IT_LSL): the region gives it its default
    /// source. Answers the item.
    pub async fn create_script(&self, folder: Uuid, name: &str) -> Result<Uuid, ClientError> {
        let name = name.to_owned();
        self.ask(|reply| {
            Request::Inventory(InventoryRequest::CreateItem {
                folder,
                name,
                description: String::new(),
                asset_type: AT_LSL_TEXT,
                inv_type: IT_LSL,
                transaction: Uuid::nil(),
                wearable_type: 0,
                reply,
            })
        })
        .await?
        .map_err(ClientError::Refused)
    }

    async fn save_with(
        &self,
        task: bool,
        body: Llsd,
        source: &str,
    ) -> Result<ScriptSaved, ClientError> {
        let source = source.as_bytes().to_vec();
        self.ask_within(SAVE_TIMEOUT + Duration::from_secs(5), |reply| {
            Request::Inventory(InventoryRequest::SaveScript {
                task,
                body: Box::new(body),
                source,
                reply,
            })
        })
        .await?
        .map_err(ClientError::Refused)
    }

    /// Save a script's source in the bot's inventory (UpdateScriptAgent), compiled for Mono.
    pub async fn save_script(&self, item: Uuid, source: &str) -> Result<ScriptSaved, ClientError> {
        self.save_with(false, upload_body(None, item, true, false), source)
            .await
    }

    /// Save the source of a script in an object (UpdateScriptTask): the region compiles it and
    /// answers the errors; it runs once saved when `running`.
    pub async fn save_task_script(
        &self,
        object: Uuid,
        item: Uuid,
        source: &str,
        running: bool,
    ) -> Result<ScriptSaved, ClientError> {
        self.save_with(true, upload_body(Some(object), item, true, running), source)
            .await
    }

    /// An object's contents (RequestTaskInventory, the file by xfer); empty when it holds
    /// nothing.
    pub async fn task_inventory(
        &self,
        local_id: u32,
        object: Uuid,
    ) -> Result<Vec<TaskItem>, ClientError> {
        self.ask_within(TASK_INVENTORY_TIMEOUT, |reply| {
            Request::Object(ObjectRequest::TaskInventory {
                local_id,
                object,
                reply,
            })
        })
        .await?
        .map_err(ClientError::Refused)
    }

    /// Whether a script in an object runs (GetScriptRunning), and with what engine when the
    /// region tells.
    pub async fn script_running(
        &self,
        object: Uuid,
        item: Uuid,
    ) -> Result<ScriptRunning, ClientError> {
        self.ask_within(Duration::from_secs(15), |reply| {
            Request::Object(ObjectRequest::ScriptRunning {
                object,
                item,
                reply,
            })
        })
        .await
    }

    /// Start or stop a script in an object (SetScriptRunning).
    pub async fn set_script_running(
        &self,
        object: Uuid,
        item: Uuid,
        running: bool,
    ) -> Result<(), ClientError> {
        self.ask(|reply| {
            Request::Object(ObjectRequest::SetScriptRunning {
                object,
                item,
                running,
                reply,
            })
        })
        .await
    }

    /// Reset a script in an object (ScriptReset).
    pub async fn reset_script(&self, object: Uuid, item: Uuid) -> Result<(), ClientError> {
        self.ask(|reply| {
            Request::Object(ObjectRequest::ResetScript {
                object,
                item,
                reply,
            })
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_task_items_thumbnail_comes_from_its_metadata_line() {
        let text = "\tinv_object\t0\n\t{\n\tobj_id\t00000000-0000-0000-0000-000000000000\n\t}\n\
            \tinv_item\t0\n\t{\n\t\titem_id\t00000000-0000-0000-0000-000000000005\n\
            \t\ttype\tnotecard\n\t\tinv_type\tnotecard\n\
            \t\tmetadata\t<?xml version=\"1.0\" encoding=\"utf-8\"?><llsd><map><key>thumbnail</key><map><key>asset_id</key><uuid>00000000-0000-0000-0000-000000000077</uuid></map></map></llsd>\n\
            \t\tname\tNote|\n\t}\n";
        let items = parse_task_inventory(text);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].thumbnail, Uuid::from_u128(0x77));
        assert_eq!(items[0].name, "Note");
    }

    #[test]
    fn the_save_bodies_as_the_viewer_sends_them() {
        let item = Uuid::from_u128(1);
        let agent = upload_body(None, item, true, false);
        assert_eq!(agent["item_id"].as_uuid(), item);
        assert_eq!(agent["target"].as_str(), "mono");
        assert!(matches!(agent["task_id"], Llsd::Undef));
        let task = upload_body(Some(Uuid::from_u128(2)), item, false, true);
        assert_eq!(task["task_id"].as_uuid(), Uuid::from_u128(2));
        assert_eq!(task["target"].as_str(), "lsl2");
        assert_eq!(task["is_script_running"].as_i32(), 1);
    }

    #[test]
    fn a_save_answered_with_or_without_a_compile() {
        let asset = Uuid::from_u128(44);
        let failed = llsd_map! {
            "state" => "complete", "new_asset" => asset, "compiled" => false,
            "errors" => Llsd::Array(vec!["(2, 3) ERROR".into()])
        };
        assert_eq!(
            saved_reply(&failed),
            Ok(ScriptSaved {
                asset,
                compiled: Some(false),
                errors: vec!["(2, 3) ERROR".into()]
            })
        );
        let stored = llsd_map! { "state" => "complete", "new_asset" => asset };
        assert_eq!(saved_reply(&stored).map(|s| s.compiled), Ok(None));
        assert!(saved_reply(&llsd_map! { "state" => "upload" }).is_err());
    }

    #[test]
    fn an_objects_contents_file() {
        let text = "\tinv_object\t0\n\t{\n\t\tobj_id\t00000000-0000-0000-0000-000000000009\n\t\tname\tContents|\n\t}\n\
            \tinv_item\t0\n\t{\n\t\titem_id\t00000000-0000-0000-0000-000000000001\n\
            \t\tpermissions 0\n\t{\n\t\tcreator_id\t00000000-0000-0000-0000-000000000005\n\
            \t\towner_id\t00000000-0000-0000-0000-000000000006\n\t}\n\
            \t\tasset_id\t00000000-0000-0000-0000-000000000002\n\t\ttype\tlsltext\n\
            \t\tinv_type\tscript\n\t\tname\tProbe script|\n\t\tdesc\t|\n\t}\n";
        let items = parse_task_inventory(text);
        assert_eq!(items.len(), 1);
        let i = &items[0];
        assert_eq!(i.item_id, Uuid::from_u128(1));
        assert_eq!(i.asset_id, Uuid::from_u128(2));
        assert_eq!((i.asset_type, i.inv_type), (10, 10));
        assert_eq!(i.name, "Probe script");
        assert_eq!(i.owner_id, Uuid::from_u128(6));
        assert_eq!(i.creator_id, Uuid::from_u128(5));
        assert_eq!(xor_magic(xor_magic(i.asset_id)), i.asset_id);
    }

    #[test]
    fn a_running_reply_from_the_event_queue() {
        let body = llsd_map! {
            "Script" => Llsd::Array(vec![llsd_map! {
                "ObjectID" => Uuid::from_u128(1), "ItemID" => Uuid::from_u128(2),
                "Running" => true, "Mono" => true, "Engine" => "InWorldz.Phlox",
                "EngineChoice" => ""
            }])
        };
        let r = running_from_llsd(&body).expect("a reply");
        assert!(r.running && r.mono);
        assert_eq!(r.engine.as_deref(), Some("InWorldz.Phlox"));
        assert_eq!(r.item, Uuid::from_u128(2));
        let old = llsd_map! {
            "Script" => Llsd::Array(vec![llsd_map! {
                "ObjectID" => Uuid::from_u128(1), "ItemID" => Uuid::from_u128(2), "Running" => false
            }])
        };
        assert_eq!(running_from_llsd(&old).and_then(|r| r.engine), None);
        assert!(running_from_llsd(&Llsd::Undef).is_none());
    }
}
