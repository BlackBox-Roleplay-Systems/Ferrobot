//! The session's side of the inventory: the legacy fetches (FetchInventoryDescendents2,
//! FetchInventory2 capabilities) and the UDP changes LLInventoryModel sends (MoveInventoryItem,
//! MoveInventoryFolder, CreateInventoryFolder), and giving (an IM_INVENTORY_OFFERED).

use super::Session;
use crate::events::AddedItem;
use crate::inventory::{self, FolderContents, InvItem};
use ferro_msg::msgs::*;
use ferro_msg::str_field;
use tokio::sync::oneshot;
use uuid::Uuid;

#[derive(Debug)]
pub(crate) enum InventoryRequest {
    Fetch {
        folders: Vec<Uuid>,
        reply: oneshot::Sender<Result<Vec<FolderContents>, String>>,
    },
    FetchItems {
        items: Vec<Uuid>,
        reply: oneshot::Sender<Result<Vec<InvItem>, String>>,
    },
    /// give_inventory: the bucket holds each entry's asset type and key, the first the one named.
    Give {
        to: Uuid,
        name: String,
        entries: Vec<(u8, Uuid)>,
        reply: oneshot::Sender<()>,
    },
    CreateFolder {
        id: Uuid,
        parent: Uuid,
        name: String,
        reply: oneshot::Sender<()>,
    },
    /// MoveInventoryItem: to a folder, renamed or not.
    MoveItem {
        item: Uuid,
        folder: Uuid,
        name: Option<String>,
        reply: oneshot::Sender<()>,
    },
    MoveFolder {
        folder: Uuid,
        parent: Uuid,
        reply: oneshot::Sender<()>,
    },
    /// CopyInventoryItem: a copy of an item of the bot's into a folder, under a new name or its
    /// own (LLInventoryModel's copy_inventory_item).
    CopyItem {
        item: Uuid,
        folder: Uuid,
        name: Option<String>,
        reply: oneshot::Sender<()>,
    },
    /// UpdateInventoryItem: an item's name and description, as given, the rest as it is.
    UpdateItem {
        item: Box<InvItem>,
        reply: oneshot::Sender<()>,
    },
    /// UpdateInventoryFolder: a folder's name (with its parent and type, kept as they are).
    UpdateFolder {
        folder: Uuid,
        parent: Uuid,
        type_default: i8,
        name: String,
        reply: oneshot::Sender<()>,
    },
    /// CreateInventoryItem, answered by UpdateCreateInventoryItem with the new item's key. With a
    /// `transaction`, the item is made from the asset uploaded under it (UploadUdp); a wearable's
    /// type goes in `wearable_type`, which the region keeps in the item's flags.
    CreateItem {
        folder: Uuid,
        name: String,
        description: String,
        asset_type: i8,
        inv_type: i8,
        transaction: Uuid,
        wearable_type: u8,
        reply: oneshot::Sender<Uuid>,
    },
    /// AssetUploadRequest with the asset inline, as the viewer uploads a small asset such as a
    /// wearable (LLAssetStorage over UDP), answered by AssetUploadComplete: the transaction it
    /// went under, for CreateItem.
    UploadUdp {
        asset_type: i8,
        data: Vec<u8>,
        reply: oneshot::Sender<Result<Uuid, String>>,
    },
    /// A link to an item, in a folder (LinkInventoryItem).
    Link {
        folder: Uuid,
        target: Box<InvItem>,
        reply: oneshot::Sender<()>,
    },
    /// Items removed for good (RemoveInventoryItem): links, not what they point to.
    Remove {
        items: Vec<Uuid>,
        reply: oneshot::Sender<()>,
    },
    /// A protected asset of the bot's (a notecard, a script), over UDP (TransferRequest).
    ReadAsset {
        item: InvItem,
        reply: oneshot::Sender<Result<Vec<u8>, String>>,
    },
    /// A new asset and its item (NewFileAgentInventory, then its uploader).
    UploadAsset {
        upload: Box<crate::upload::AssetUpload>,
        reply: oneshot::Sender<Result<crate::upload::Uploaded, String>>,
    },
    /// A notecard's text saved (UpdateNotecardAgentInventory, then its uploader).
    UploadNotecard {
        item: Uuid,
        data: Vec<u8>,
        reply: oneshot::Sender<Result<Uuid, String>>,
    },
    /// A script's source saved: to the inventory (UpdateScriptAgent), or into an object
    /// (UpdateScriptTask, `task`); `body` is the capability's request.
    SaveScript {
        task: bool,
        body: Box<ferro_llsd::Llsd>,
        source: Vec<u8>,
        reply: oneshot::Sender<Result<crate::scripts::ScriptSaved, String>>,
    },
}

impl Session<'_> {
    /// Items came into the inventory: told to whoever listens.
    pub(super) fn on_inventory_added(&mut self, added: Option<Vec<AddedItem>>) {
        match added {
            None => log::debug!("BulkUpdateInventory for another agent, ignored"),
            Some(items) if items.is_empty() => {}
            Some(items) => {
                log::debug!("{} items came into the inventory", items.len());
                self.shared.emit(crate::Event::InventoryAdded(items));
            }
        }
    }

    pub(super) fn on_inventory_request(&mut self, r: InventoryRequest) {
        let (agent, session) = (self.login.agent_id, self.login.session_id);
        match r {
            InventoryRequest::Link {
                folder,
                target,
                reply,
            } => {
                // LLAppearanceMgr's link_inventory_item without AIS
                self.next_callback = self.next_callback.wrapping_add(1).max(1);
                let mut m = LinkInventoryItem::default();
                m.agent_data.agent_id = agent;
                m.agent_data.session_id = session;
                let b = &mut m.inventory_block;
                b.callback_id = self.next_callback;
                b.folder_id = folder;
                b.transaction_id = Uuid::new_v4();
                b.old_item_id = target.id;
                b.type_ = 24;
                b.inv_type = target.inv_type as i8;
                b.name = ferro_msg::str_field(&target.name);
                b.description = ferro_msg::str_field(&target.desc);
                self.send(&m, true);
                let _ = reply.send(());
            }
            InventoryRequest::Remove { items, reply } => {
                for chunk in items.chunks(100) {
                    let mut m = RemoveInventoryItem::default();
                    m.agent_data.agent_id = agent;
                    m.agent_data.session_id = session;
                    m.inventory_data = chunk
                        .iter()
                        .map(|id| remove_inventory_item::InventoryData { item_id: *id })
                        .collect();
                    self.send(&m, true);
                }
                let _ = reply.send(());
            }
            InventoryRequest::ReadAsset { item, reply } => {
                let m = crate::transfer::request(agent, session, Uuid::nil(), &item);
                if self.transfers.start(m.transfer_info.transfer_id, reply) {
                    self.send(&m, true);
                }
            }
            InventoryRequest::CreateItem {
                folder,
                name,
                description,
                asset_type,
                inv_type,
                transaction,
                wearable_type,
                reply,
            } => {
                self.next_callback = self.next_callback.wrapping_add(1).max(1);
                let callback = self.next_callback;
                let mut m = CreateInventoryItem::default();
                m.agent_data.agent_id = agent;
                m.agent_data.session_id = session;
                m.inventory_block.callback_id = callback;
                m.inventory_block.folder_id = folder;
                m.inventory_block.next_owner_mask = 0x7fff_ffff;
                m.inventory_block.type_ = asset_type;
                m.inventory_block.inv_type = inv_type;
                m.inventory_block.transaction_id = transaction;
                m.inventory_block.wearable_type = wearable_type;
                m.inventory_block.name = str_field(&name);
                m.inventory_block.description = str_field(&description);
                self.send(&m, true);
                self.created.insert(callback, reply);
            }
            InventoryRequest::UploadUdp {
                asset_type,
                data,
                reply,
            } => {
                let transaction = Uuid::new_v4();
                let mut m = AssetUploadRequest::default();
                m.asset_block.transaction_id = transaction;
                m.asset_block.type_ = asset_type;
                m.asset_block.asset_data = data;
                self.send(&m, true);
                self.udp_uploads.push_back((transaction, reply));
            }
            InventoryRequest::UploadAsset { upload, reply } => {
                // LibreMetaverse's RequestCreateItemFromAssetAsync needs the capability too; the
                // viewer's UDP upload (AssetUploadRequest) is left out
                let Some(cap) = self.caps.get("NewFileAgentInventory").cloned() else {
                    let _ = reply.send(Err("no NewFileAgentInventory capability".into()));
                    return;
                };
                let http = self.http.clone();
                tokio::spawn(async move {
                    let _ = reply.send(crate::upload::upload(&http, &cap, *upload).await);
                });
            }
            InventoryRequest::SaveScript {
                task,
                body,
                source,
                reply,
            } => {
                let name = if task {
                    "UpdateScriptTask"
                } else {
                    "UpdateScriptAgent"
                };
                let Some(cap) = self.caps.get(name).cloned() else {
                    let _ = reply.send(Err(format!("no {name} capability")));
                    return;
                };
                let http = self.http.clone();
                tokio::spawn(async move {
                    let _ = reply.send(crate::scripts::save(&http, &cap, *body, source).await);
                });
            }
            InventoryRequest::UploadNotecard { item, data, reply } => {
                let Some(cap) = self.caps.get("UpdateNotecardAgentInventory").cloned() else {
                    let _ = reply.send(Err("no UpdateNotecardAgentInventory capability".into()));
                    return;
                };
                let http = self.http.clone();
                tokio::spawn(async move {
                    let _ = reply.send(upload(&http, &cap, item, data).await);
                });
            }
            InventoryRequest::Fetch { folders, reply } => {
                let Some(url) = self.caps.get("FetchInventoryDescendents2").cloned() else {
                    let _ = reply.send(Err("no FetchInventoryDescendents2 capability".into()));
                    return;
                };
                let http = self.http.clone();
                tokio::spawn(async move {
                    let body = inventory::fetch_request_body(&folders, agent);
                    let answer = crate::caps::post_llsd(&http, &url, &body)
                        .await
                        .map(|v| inventory::parse_fetch_response(&v))
                        .map_err(|e| format!("FetchInventoryDescendents2: {e}"));
                    let _ = reply.send(answer);
                });
            }
            InventoryRequest::FetchItems { items, reply } => {
                let Some(url) = self.caps.get("FetchInventory2").cloned() else {
                    let _ = reply.send(Err("no FetchInventory2 capability".into()));
                    return;
                };
                let http = self.http.clone();
                tokio::spawn(async move {
                    let body = inventory::fetch_items_body(&items, agent);
                    let answer = crate::caps::post_llsd(&http, &url, &body)
                        .await
                        .map(|v| inventory::parse_items_response(&v))
                        .map_err(|e| format!("FetchInventory2: {e}"));
                    let _ = reply.send(answer);
                });
            }
            InventoryRequest::Give {
                to,
                name,
                entries,
                reply,
            } => {
                let bucket: Vec<u8> = entries
                    .iter()
                    .flat_map(|(t, id)| std::iter::once(*t).chain(id.as_bytes().iter().copied()))
                    .collect();
                // a new transaction for each offer (LLGiveInventory::doGiveInventoryItem)
                self.send_im(
                    to,
                    crate::events::dialog::INVENTORY_OFFERED,
                    Uuid::new_v4(),
                    &name,
                    bucket,
                );
                let _ = reply.send(());
            }
            InventoryRequest::CreateFolder {
                id,
                parent,
                name,
                reply,
            } => {
                let mut m = CreateInventoryFolder::default();
                m.agent_data.agent_id = agent;
                m.agent_data.session_id = session;
                m.folder_data.folder_id = id;
                m.folder_data.parent_id = parent;
                m.folder_data.type_ = -1;
                m.folder_data.name = str_field(&name);
                self.send(&m, true);
                let _ = reply.send(());
            }
            InventoryRequest::MoveItem {
                item,
                folder,
                name,
                reply,
            } => {
                let mut m = MoveInventoryItem::default();
                m.agent_data.agent_id = agent;
                m.agent_data.session_id = session;
                m.agent_data.stamp = false;
                m.inventory_data = vec![move_inventory_item::InventoryData {
                    item_id: item,
                    folder_id: folder,
                    new_name: name.map(|n| str_field(&n)).unwrap_or_default(),
                }];
                self.send(&m, true);
                let _ = reply.send(());
            }
            InventoryRequest::CopyItem {
                item,
                folder,
                name,
                reply,
            } => {
                // copy_inventory_item (indra/newview/llviewerinventory.cpp): the item's owner in
                // OldAgentID, the bot's own here
                let mut m = CopyInventoryItem::default();
                m.agent_data.agent_id = agent;
                m.agent_data.session_id = session;
                m.inventory_data = vec![copy_inventory_item::InventoryData {
                    callback_id: 0,
                    old_agent_id: agent,
                    old_item_id: item,
                    new_folder_id: folder,
                    new_name: name.map(|n| str_field(&n)).unwrap_or_default(),
                }];
                self.send(&m, true);
                let _ = reply.send(());
            }
            InventoryRequest::MoveFolder {
                folder,
                parent,
                reply,
            } => {
                let mut m = MoveInventoryFolder::default();
                m.agent_data.agent_id = agent;
                m.agent_data.session_id = session;
                m.agent_data.stamp = false;
                m.inventory_data = vec![move_inventory_folder::InventoryData {
                    folder_id: folder,
                    parent_id: parent,
                }];
                self.send(&m, true);
                let _ = reply.send(());
            }
            InventoryRequest::UpdateItem { item, reply } => {
                // LLViewerInventoryItem::updateServer on a grid without AIS, as the viewer
                // renames an item (Aurora's session/inventory_udp.rs, UdpEdit::UpdateItem).
                // OpenSim drops the NewName of a MoveInventoryItem (XInventoryService.MoveItems)
                let i = &*item;
                let mut m = UpdateInventoryItem::default();
                m.agent_data.agent_id = agent;
                m.agent_data.session_id = session;
                m.agent_data.transaction_id = Uuid::new_v4();
                m.inventory_data = vec![update_inventory_item::InventoryData {
                    item_id: i.id,
                    folder_id: i.parent,
                    callback_id: 0,
                    creator_id: i.creator,
                    owner_id: i.owner,
                    group_id: i.group_id,
                    base_mask: i.base_mask,
                    owner_mask: i.owner_mask,
                    group_mask: i.group_mask,
                    everyone_mask: i.everyone_mask,
                    next_owner_mask: i.next_owner_mask,
                    group_owned: i.group_owned,
                    transaction_id: Uuid::nil(),
                    type_: i.asset_type as i8,
                    inv_type: i.inv_type as i8,
                    flags: i.flags,
                    sale_type: i.sale_type,
                    sale_price: i.sale_price,
                    name: str_field(&i.name),
                    description: str_field(&i.desc),
                    creation_date: i.created_at as i32,
                    crc: inventory::checksum_in_folder(i, i.parent),
                }];
                self.send(&m, true);
                let _ = reply.send(());
            }
            InventoryRequest::UpdateFolder {
                folder,
                parent,
                type_default,
                name,
                reply,
            } => {
                // LLViewerInventoryCategory::updateServer on a grid without AIS (Aurora's
                // session/inventory_udp.rs, UdpEdit::UpdateFolder)
                let mut m = UpdateInventoryFolder::default();
                m.agent_data.agent_id = agent;
                m.agent_data.session_id = session;
                m.folder_data = vec![update_inventory_folder::FolderData {
                    folder_id: folder,
                    parent_id: parent,
                    type_: type_default,
                    name: str_field(&name),
                }];
                self.send(&m, true);
                let _ = reply.send(());
            }
        }
    }
}

/// LLPreviewNotecard::saveIfNeeded (Aurora's upload_content): the capability gives an uploader,
/// the asset goes to it, the answer names the new asset.
async fn upload(
    http: &reqwest::Client,
    cap: &str,
    item: Uuid,
    data: Vec<u8>,
) -> Result<Uuid, String> {
    let offer = crate::caps::post_llsd(http, cap, &ferro_llsd::llsd_map! { "item_id" => item })
        .await
        .map_err(|e| format!("the save was refused: {e}"))?;
    if offer["state"].as_str() != "upload" {
        return Err("the region offered no upload".into());
    }
    let url = offer["uploader"].to_string_value();
    let resp = http
        .post(url)
        .header("Content-Type", "application/octet-stream")
        .timeout(std::time::Duration::from_secs(30))
        .body(data)
        .send()
        .await
        .map_err(|e| format!("the upload failed: {}", e.without_url()))?;
    if !resp.status().is_success() {
        return Err(format!("the upload failed: HTTP {}", resp.status()));
    }
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| e.without_url().to_string())?;
    let ack = ferro_llsd::from_xml(&bytes).map_err(|_| "an unreadable answer".to_owned())?;
    if ack["state"].as_str() != "complete" {
        return Err("the save was not completed".into());
    }
    Ok(ack["new_asset"].as_uuid())
}

/// What BulkUpdateInventory brings into the bot's inventory: its items, the nil ones (a folder
/// alone) left out. `None` when the update is for another agent, as
/// LLInventoryModel::processBulkUpdateInventory refuses it.
pub(super) fn bulk_update(m: &BulkUpdateInventory, agent: Uuid) -> Option<Vec<AddedItem>> {
    if m.agent_data.agent_id != agent {
        return None;
    }
    Some(
        m.item_data
            .iter()
            .filter(|it| !it.item_id.is_nil())
            .map(|it| AddedItem {
                id: it.item_id,
                name: ferro_msg::field_str(&it.name),
                asset_type: i32::from(it.type_),
            })
            .collect(),
    )
}

/// The same, sent on the event queue as LLSD (Aurora's inventory_updates::parse_template).
pub(super) fn bulk_update_llsd(body: &ferro_llsd::Llsd, agent: Uuid) -> Option<Vec<AddedItem>> {
    if body["AgentData"].at(0)["AgentID"].as_uuid() != agent {
        return None;
    }
    Some(
        body["ItemData"]
            .as_array()
            .iter()
            .filter(|it| !it["ItemID"].as_uuid().is_nil())
            .map(|it| {
                // a name is binary in the template's LLSD, a string on some grids
                let name = match it["Name"].as_str() {
                    "" => ferro_msg::field_str(it["Name"].as_binary()),
                    s => s.to_owned(),
                };
                AddedItem {
                    id: it["ItemID"].as_uuid(),
                    name,
                    asset_type: it["Type"].as_i32(),
                }
            })
            .collect(),
    )
}
