//! AIS v3 driven as the Second Life viewer drives it, through Tranquillity's operator checklist
//! for turning it on (`Docs/feature/ais-v3/A5-LIVE-CHECKLIST.md`, checks 1 to 20), its known
//! limits (item creation 501, library writes 405) and its `tid` retries.
//!
//! The bot keeps a viewer's local model of the inventory ([`ferro_client::ais::Model`]): every
//! AIS reply is applied as `AISUpdate` applies it, and after each change the folders it touched
//! are read back from the server. A folder whose version the viewer would hold but whose contents
//! differ, or whose version the viewer would never learn, is what a viewer would show stale.
//! Steps are named `ais-NN-…` after the checklist's numbers; a check a bot cannot run is told
//! `skipped: why`. Mutations stay in a disposable folder tree made for the run, except the
//! outfit (the Current Outfit Folder), the Trash (emptied) and favorites on a system folder
//! (set, then cleared). With no `InventoryAPIv3` in the seed, the scenario only says so.

use super::objects::new_box;
use super::{Online, Probe, poll};
use crate::options::hg_region_name;
use ferro_client::ais::{self, Api, Category, Item, Model, asset, folder, perm};
use ferro_client::{AisReply, Client, ThumbnailTarget, wearable};
use ferro_llsd::{Llsd, llsd_map};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::time::{Duration, Instant};
use uuid::Uuid;

/// A texture of the probe's, assigned as an "existing texture" thumbnail.
const TEXTURE: &[u8] = include_bytes!("../../fixtures/textures/aux1.j2k");
/// A 128 px JPEG 2000 codestream, uploaded as a thumbnail (64 to 256 px are accepted).
const THUMBNAIL: &[u8] = include_bytes!("../../fixtures/textures/aux3.j2k");
/// The name the orphan fixture's items carry (made by the rig, straight in its inventory store).
pub const ORPHAN_FIXTURE: &str = "Probe orphan fixture";
/// How long the region's appearance save waits (`[Appearance] DelayBeforeAppearanceSave`, 5 s
/// by default): the take-off is followed by at least this before the relog, as the checklist asks.
const TAKE_OFF_SETTLE: Duration = Duration::from_secs(12);
/// Folders of the deep-folder check.
const DEEP_LEVELS: usize = 6;
/// The skirt's red (a visual param of the skirt wearable): the "colour" check 12 changes.
const SKIRT_RED: u32 = 921;

/// The run's state: the session's client and the viewer's model of its inventory.
struct Run {
    client: Client,
    model: Model,
    root: Uuid,
    library: Uuid,
    cof: Uuid,
    trash: Uuid,
    lost: Uuid,
    notecards: Uuid,
    /// The disposable tree.
    test: Uuid,
    tag: String,
    made: Made,
}

/// What was made and changed, to check again after a relog and a restart.
#[derive(Default)]
struct Made {
    /// Check 4: the item and its new name.
    renamed_item: Option<(Uuid, String)>,
    /// Check 5 and 8: folders and their names.
    renamed_folders: Vec<(&'static str, Uuid, String)>,
    /// Check 6: an item moved to the Trash, an item deleted for good.
    trashed: Option<Uuid>,
    removed: Option<Uuid>,
    /// Check 7: what the purge removed.
    purged: Vec<Uuid>,
    /// Check 9: the copy and its expected tree (paths).
    library_copy: Option<(Uuid, BTreeSet<String>)>,
    /// Checks 10 to 12.
    garment: Option<Uuid>,
    /// The COF's linked ids after the take-off.
    kept_in_cof: Option<BTreeSet<Uuid>>,
    garment_asset: Option<(Uuid, Vec<u8>)>,
    /// Check 13: (object, is folder, thumbnail, label).
    thumbs: Vec<(Uuid, bool, Uuid, &'static str)>,
    /// Check 14: object, item in it, thumbnail.
    task: Option<(Uuid, Uuid, Uuid)>,
    /// Check 15: (object, is folder, label) set favorite; and the item whose thumbnail was cleared.
    favorites: Vec<(Uuid, bool, &'static str)>,
    favorites_cleared: bool,
    cleared_thumb: Option<Uuid>,
    /// Check 16: the item, its sale type, price, next owner mask.
    sale: Option<(Uuid, u8, i32, u32)>,
    /// Check 17: the folder whose type became Outfit.
    typed: Option<Uuid>,
    /// Check 20: (link, target, target name, is folder link).
    links: Vec<(Uuid, Uuid, String, bool)>,
    /// Check 19: the fixture items recovered.
    orphans: Vec<Uuid>,
    /// The existing texture check 13 assigned.
    texture: Option<Uuid>,
    /// When the garment came off (check 11's wait).
    took_off: Option<Instant>,
}

fn reply_note(r: &AisReply) -> String {
    format!("{} {}", r.status, r.snippet(240))
}

/// A short id for the notes.
fn short(id: Uuid) -> String {
    id.to_string()[..8].to_owned()
}

/// The folders and items under `top` in a model (itself included).
fn subtree(model: &Model, top: Uuid) -> (Vec<Uuid>, Vec<Uuid>) {
    let mut folders = vec![top];
    let mut items = Vec::new();
    let mut i = 0;
    while i < folders.len() {
        let f = folders[i];
        folders.extend(model.subfolders(f).into_iter().map(|c| c.id));
        items.extend(model.items_in(f).into_iter().map(|i| i.id));
        i += 1;
    }
    (folders, items)
}

/// A tree as paths of names, folders ending in '/': what a copy must reproduce.
fn tree_paths(model: &Model, top: Uuid) -> BTreeSet<String> {
    fn walk(model: &Model, f: Uuid, prefix: &str, out: &mut BTreeSet<String>) {
        for c in model.subfolders(f) {
            let p = format!("{prefix}{}/", c.name);
            out.insert(p.clone());
            walk(model, c.id, &p, out);
        }
        for i in model.items_in(f) {
            out.insert(format!("{prefix}{}", i.name));
        }
    }
    let mut out = BTreeSet::new();
    walk(model, top, "", &mut out);
    out
}

/// What differs between two sets of paths, shortly.
fn path_diff(want: &BTreeSet<String>, got: &BTreeSet<String>) -> String {
    let missing: Vec<&String> = want.difference(got).take(4).collect();
    let extra: Vec<&String> = got.difference(want).take(4).collect();
    format!("missing {missing:?}, extra {extra:?}")
}

impl Run {
    async fn send(&mut self, req: &ais::Request) -> Result<(AisReply, ais::Applied), String> {
        self.client
            .ais_apply(&mut self.model, req)
            .await
            .map_err(|e| e.to_string())
    }

    /// A folder as the server has it now: its record and listing, read into a fresh model with a
    /// depth-0 fetch. `None` when it does not exist.
    async fn server_folder(
        &self,
        id: Uuid,
        api: Api,
    ) -> Result<Option<(Category, Vec<(Uuid, String)>, Model)>, String> {
        let mut m = Model::new();
        let req = ais::fetch_children(&id.to_string(), api, false, 0);
        let (reply, _) = self
            .client
            .ais_apply(&mut m, &req)
            .await
            .map_err(|e| e.to_string())?;
        if reply.status == 404 || reply.status == 410 {
            return Ok(None);
        }
        if !reply.ok() {
            return Err(format!("fetch of {}: {}", short(id), reply_note(&reply)));
        }
        let cat = m
            .categories
            .get(&id)
            .cloned()
            .ok_or_else(|| format!("fetch of {}: no category in the reply", short(id)))?;
        let listing = m.listing(id);
        Ok(Some((cat, listing, m)))
    }

    /// An item as the server has it (FetchItem); `None` on 404 or 410.
    async fn server_item(&self, id: Uuid, api: Api) -> Result<Option<Item>, String> {
        let reply = self
            .client
            .ais_send(&ais::fetch_item(id, api))
            .await
            .map_err(|e| e.to_string())?;
        match reply.status {
            404 | 410 => Ok(None),
            s if (200..300).contains(&s) => Ok(Some(Item::read(None, &reply.body))),
            _ => Err(format!("item {}: {}", short(id), reply_note(&reply))),
        }
    }

    /// The viewer's view of these folders against the server's: same version and same contents,
    /// or what a viewer would show stale.
    async fn verify(&self, folders: &[Uuid]) -> Vec<String> {
        let mut problems = Vec::new();
        for f in folders {
            let local = self.model.categories.get(f);
            match self.server_folder(*f, Api::Inventory).await {
                Err(e) => problems.push(e),
                Ok(None) => {
                    if local.is_some() {
                        problems.push(format!("{} is gone from the server", short(*f)));
                    }
                }
                Ok(Some((cat, listing, _))) => {
                    let Some(local) = local else {
                        problems.push(format!("the viewer does not know {}", cat.name));
                        continue;
                    };
                    if local.version != cat.version {
                        problems.push(format!(
                            "'{}': the viewer holds version {}, the server has {}",
                            cat.name, local.version, cat.version
                        ));
                    } else if self.model.listing(*f) != listing {
                        problems.push(format!(
                            "'{}': version {} but the viewer shows {} entries, the server {}",
                            cat.name,
                            cat.version,
                            self.model.listing(*f).len(),
                            listing.len()
                        ));
                    }
                    if local.name != cat.name || local.kind != cat.kind {
                        problems.push(format!(
                            "'{}': the viewer has '{}' type {}, the server type {}",
                            cat.name, local.name, local.kind, cat.kind
                        ));
                    }
                }
            }
        }
        problems
    }

    /// Read folders again into the model after something the viewer does over UDP (a move),
    /// whose versions the AIS replies do not tell.
    /// The folder's items are dropped first: a depth-0 listing is the whole of them.
    async fn refresh(&mut self, folders: &[Uuid]) {
        for f in folders {
            self.model.forget_version(*f);
            self.model.items.retain(|_, i| i.parent != *f);
            let req = ais::fetch_children(&f.to_string(), Api::Inventory, false, 0);
            let _ = self.send(&req).await;
        }
    }

    /// A folder made through AIS as the viewer makes one (`CreateInventory` with one
    /// `asAISCreateCatLLSD` category). Answers its id, the reply and what the model took.
    async fn create_folder(
        &mut self,
        parent: Uuid,
        name: &str,
        kind: i32,
    ) -> Result<(Uuid, AisReply, ais::Applied), String> {
        let body = llsd_map! {
            "categories" => Llsd::Array(vec![ais::create_category_llsd(parent, name, kind)]),
        };
        let req = ais::create_inventory(parent, body, Uuid::new_v4());
        let (reply, applied) = self.send(&req).await?;
        if !reply.ok() {
            return Err(format!("create '{name}': {}", reply_note(&reply)));
        }
        let id = reply.body["_created_categories"]
            .as_array()
            .first()
            .map(Llsd::as_uuid)
            .filter(|i| !i.is_nil())
            .ok_or_else(|| format!("create '{name}': no _created_categories"))?;
        if !self.model.categories.contains_key(&id) {
            self.refresh(&[id]).await;
        }
        Ok((id, reply, applied))
    }

    /// A notecard made as the viewer makes one (UDP), moved into `folder`; the model learns it.
    async fn notecard(&mut self, folder: Uuid, name: &str) -> Result<Uuid, String> {
        let id = self
            .client
            .create_notecard(name, "probe", "AIS probe")
            .await
            .map_err(|e| format!("notecard '{name}': {e}"))?;
        self.client
            .move_item(id, folder, None)
            .await
            .map_err(|e| format!("move '{name}': {e}"))?;
        let client = self.client.clone();
        let there = poll(
            Duration::from_secs(10),
            Duration::from_millis(300),
            || async {
                client
                    .inventory_item(id)
                    .await
                    .ok()
                    .flatten()
                    .filter(|i| i.parent == folder)
            },
        )
        .await;
        if there.is_none() {
            return Err(format!("'{name}' did not reach its folder"));
        }
        let notecards = self.notecards;
        self.refresh(&[folder, notecards]).await;
        Ok(id)
    }

    /// The model's copy of an item, read from the server when the model lacks it.
    async fn item(&mut self, id: Uuid) -> Result<Item, String> {
        if let Some(i) = self.model.items.get(&id) {
            return Ok(i.clone());
        }
        let req = ais::fetch_item(id, Api::Inventory);
        let (reply, _) = self.send(&req).await?;
        if !reply.ok() {
            return Err(format!("item {}: {}", short(id), reply_note(&reply)));
        }
        self.model
            .items
            .get(&id)
            .cloned()
            .ok_or_else(|| format!("item {}: not in the reply", short(id)))
    }

    /// PATCH an item or a folder; the reply must succeed and list the folders the viewer needs.
    async fn patch(&mut self, id: Uuid, is_folder: bool, body: Llsd) -> Result<AisReply, String> {
        let req = if is_folder {
            ais::update_category(id, body)
        } else {
            ais::update_item(id, body)
        };
        let (reply, _) = self.send(&req).await?;
        if !reply.ok() {
            return Err(reply_note(&reply));
        }
        Ok(reply)
    }

    /// The folders a PATCH must list in `_updated_category_versions` (§1d-bis), missing ones.
    fn unlisted(&self, reply: &AisReply, id: Uuid, is_folder: bool) -> Vec<String> {
        let listed = reply.body["_updated_category_versions"].as_map();
        let has = |f: Uuid| listed.is_some_and(|m| m.contains_key(&f.to_string()));
        let mut want = Vec::new();
        if is_folder {
            want.push(id);
            if let Some(c) = self.model.categories.get(&id) {
                want.push(c.parent);
            }
        } else if let Some(i) = self.model.items.get(&id) {
            want.push(i.parent);
        }
        want.into_iter()
            .filter(|f| !has(*f))
            .map(|f| format!("{} not in _updated_category_versions", short(f)))
            .collect()
    }

    /// The COF's links as the server has them (FetchCOF): link id -> linked id.
    async fn cof_links(&self) -> Result<BTreeMap<Uuid, Uuid>, String> {
        let mut m = Model::new();
        let req = ais::fetch_cof();
        let (reply, _) = self
            .client
            .ais_apply(&mut m, &req)
            .await
            .map_err(|e| e.to_string())?;
        if !reply.ok() {
            return Err(format!("FetchCOF: {}", reply_note(&reply)));
        }
        Ok(m.items_in(self.cof)
            .into_iter()
            .filter(|i| i.is_link())
            .map(|i| (i.id, i.asset_id))
            .collect())
    }
}

/// Every folder of the model still without a version, fetched alone at depth 0 until none is left
/// (or nothing more is learnt): answers the requests made and the folders still unversioned.
async fn walk_unversioned(client: &Client, model: &mut Model, library: Uuid) -> (u32, usize) {
    let mut requests = 0u32;
    let mut tried: HashSet<Uuid> = HashSet::new();
    loop {
        let todo: Vec<(Uuid, bool)> = model
            .categories
            .values()
            .filter(|c| c.version == ais::VERSION_UNKNOWN && !tried.contains(&c.id))
            .map(|c| (c.id, !library.is_nil() && top_of(model, c.id) == library))
            .collect();
        if todo.is_empty() || requests > 2000 {
            break;
        }
        for (id, in_library) in todo {
            tried.insert(id);
            let api = if in_library {
                Api::Library
            } else {
                Api::Inventory
            };
            let req = ais::fetch_children(&id.to_string(), api, false, 0);
            requests += 1;
            let _ = client.ais_apply(model, &req).await;
        }
    }
    let left = model
        .categories
        .values()
        .filter(|c| c.version == ais::VERSION_UNKNOWN)
        .count();
    (requests, left)
}

/// The top of a folder's chain of parents in a model.
fn top_of(model: &Model, id: Uuid) -> Uuid {
    let mut at = id;
    for _ in 0..64 {
        match model.categories.get(&at) {
            Some(c) if model.categories.contains_key(&c.parent) => at = c.parent,
            _ => break,
        }
    }
    at
}

/// Find the folders a run needs in a freshly fetched model.
fn system_folders(model: &Model, root: Uuid) -> Result<(Uuid, Uuid, Uuid, Uuid), String> {
    let get = |kind: i32, name: &str| {
        model
            .folder_of_type(root, kind)
            .ok_or_else(|| format!("no {name} folder"))
    };
    Ok((
        get(folder::CURRENT_OUTFIT, "Current Outfit")?,
        get(folder::TRASH, "Trash")?,
        get(folder::LOST_AND_FOUND, "Lost And Found")?,
        get(folder::NOTECARD, "Notecards")?,
    ))
}

impl Probe {
    pub(super) async fn ais(&mut self, on: Online) -> Option<Online> {
        let client = on.client.clone();
        let t = Instant::now();
        let available = client.ais_available().await.unwrap_or(false);
        if !available {
            self.emit(
                &client,
                "ais",
                true,
                t,
                "skipped: no InventoryAPIv3 in the seed (AIS off)".into(),
            );
            return Some(on);
        }
        let lib = client
            .has_capability(ais::CAP_LIBRARY)
            .await
            .unwrap_or(false);
        let thumb = client
            .has_capability(ais::CAP_THUMBNAIL)
            .await
            .unwrap_or(false);
        self.emit(
            &client,
            "ais-caps",
            lib && thumb,
            t,
            format!("InventoryAPIv3 yes, LibraryAPIv3 {lib}, InventoryThumbnailUpload {thumb}"),
        );

        // 1: the whole inventory from an empty cache
        let Some(mut run) = self.ais_fetch_all(&client, "ais-01-fetch").await else {
            return Some(on);
        };
        self.ais_legacy_match(&run).await;
        let t = Instant::now();
        run.tag = format!(
            "{} {:04x}",
            self.round,
            (Uuid::new_v4().as_u128() & 0xffff) as u16
        );
        let root = run.root;
        let name = format!("Probe AIS {}", run.tag);
        match run.create_folder(root, &name, folder::NONE).await {
            Ok((id, _, _)) => {
                run.test = id;
                self.emit(&client, "ais-test-tree", true, t, short(id));
            }
            Err(e) => {
                self.emit(&client, "ais-test-tree", false, t, e);
                return Some(on);
            }
        }

        self.ais_02_deep(&mut run).await;
        self.ais_03_worn(&mut run).await;
        self.ais_04_rename_item(&mut run).await;
        self.ais_05_rename_folder(&mut run).await;
        self.ais_06_delete(&mut run).await;
        self.ais_08_create_rename(&mut run).await;
        self.ais_09_library_copy(&mut run).await;
        self.ais_10_outfit(&mut run).await;
        self.ais_11_take_off(&mut run).await;
        self.ais_12_wearable_edit(&mut run).await;
        self.ais_13_thumbnails(&mut run).await;
        self.ais_21_existing(&mut run).await;
        self.ais_14_task_thumbnail(&mut run).await;
        self.ais_15_favorites(&mut run).await;
        self.ais_16_sale(&mut run).await;
        self.ais_17_folder_type(&mut run).await;
        self.ais_18_iar(&run.client);
        self.ais_19_orphans(&mut run).await;
        self.ais_20_links(&mut run).await;
        self.ais_limits(&mut run).await;
        self.ais_retry(&mut run).await;

        // the take-off's appearance save is deferred: wait before the relog
        if let Some(off) = run.made.took_off {
            let left = TAKE_OFF_SETTLE.saturating_sub(off.elapsed());
            tokio::time::sleep(left).await;
        }
        let made = std::mem::take(&mut run.made);
        let test = run.test;
        drop(run);

        // a new login, an empty cache
        self.logout(on).await;
        let again = self.login("ais-relog").await?;
        let client = again.client.clone();
        tokio::time::sleep(Duration::from_secs(2)).await;
        let Some(mut run) = self.ais_fetch_all(&client, "ais-01-fetch-relog").await else {
            return Some(again);
        };
        run.test = test;
        run.made = made;
        self.ais_after_relog(&mut run).await;
        self.ais_07_purge(&mut run).await;
        self.ais_15_clear(&mut run).await;
        let made = std::mem::take(&mut run.made);
        drop(run);

        // a region restart (RemoteAdmin), else another login
        let again = if restarts_after_ais(self.admin.is_some(), self.opts.bots) {
            self.restart_home(again, "ais-restart").await?
        } else {
            self.logout(again).await;
            self.login("ais-relog2").await?
        };
        let client = again.client.clone();
        tokio::time::sleep(Duration::from_secs(2)).await;
        let Some(mut run) = self
            .ais_fetch_all(&client, "ais-01-fetch-after-restart")
            .await
        else {
            return Some(again);
        };
        run.test = test;
        run.made = made;
        self.ais_after_restart(&mut run).await;
        self.ais_cleanup(&mut run).await;
        Some(again)
    }

    /// Check 1: the viewer's background fetch from an empty cache, until every folder has a
    /// version; a folder fetched over and over fails it.
    async fn ais_fetch_all(&mut self, client: &Client, what: &str) -> Option<Run> {
        let t = Instant::now();
        let st = client.state();
        let (root, library) = (st.inventory_root, st.library_root);
        drop(st);
        let mut model = Model::new();
        let report = client
            .ais_background_fetch(&mut model, root, Some(library))
            .await;
        let (own_f, own_i) = subtree(&model, root);
        let (lib_f, lib_i) = if library.is_nil() {
            (Vec::new(), Vec::new())
        } else {
            subtree(&model, library)
        };
        let name = |id: &Uuid| {
            model
                .categories
                .get(id)
                .map_or_else(|| short(*id), |c| format!("'{}'", c.name))
        };
        let mut note = format!(
            "{} requests in {} ms: {} folders, {} items; library {} folders, {} items",
            report.requests,
            report.elapsed.as_millis(),
            own_f.len(),
            own_i.len(),
            lib_f.len(),
            lib_i.len()
        );
        if library.is_nil() {
            note.push_str(" (the login gave no library root)");
        }
        if !report.failures.is_empty() {
            note.push_str(&format!(
                "; failures: {:?}",
                &report.failures[..report.failures.len().min(4)]
            ));
        }
        if !report.repeated.is_empty() {
            let names: Vec<String> = report
                .repeated
                .iter()
                .take(5)
                .map(|(id, n)| format!("{} x{n}", name(id)))
                .collect();
            note.push_str(&format!("; fetched over and over: {}", names.join(", ")));
        }
        if !report.unversioned.is_empty() {
            let names: Vec<String> = report.unversioned.iter().take(5).map(name).collect();
            note.push_str(&format!(
                "; {} folders never versioned: {}",
                report.unversioned.len(),
                names.join(", ")
            ));
        }
        if !model.warnings.is_empty() {
            note.push_str(&format!(
                "; viewer warnings {}: {:?}",
                model.warnings.len(),
                &model.warnings[..model.warnings.len().min(3)]
            ));
        }
        let ok = report.failures.is_empty()
            && report.repeated.is_empty()
            && report.unversioned.is_empty()
            && !report.truncated
            && own_f.len() > 1;
        self.emit(client, what, ok, t, note);
        if !report.unversioned.is_empty() || report.truncated {
            // what the viewer could not finish, read folder by folder at depth 0 so the checks that
            // follow still see the whole inventory (a bot's walk, not the viewer's)
            let t = Instant::now();
            let (requests, left) = walk_unversioned(client, &mut model, library).await;
            self.emit(
                client,
                &format!("{what}-walk"),
                left == 0,
                t,
                format!("not the viewer's way: {requests} depth-0 requests, {left} folders still without a version"),
            );
        }
        let (cof, trash, lost, notecards) = match system_folders(&model, root) {
            Ok(f) => f,
            Err(e) => {
                self.emit(client, &format!("{what}-system-folders"), false, t, e);
                return None;
            }
        };
        Some(Run {
            client: client.clone(),
            model,
            root,
            library,
            cof,
            trash,
            lost,
            notecards,
            test: Uuid::nil(),
            tag: String::new(),
            made: Made::default(),
        })
    }

    /// Check 1, cross-checked: the legacy FetchInventoryDescendents2 walk sees the same folders
    /// and items.
    async fn ais_legacy_match(&mut self, run: &Run) {
        let t = Instant::now();
        let client = &run.client;
        let mut folders: HashSet<Uuid> = HashSet::from([run.root]);
        let mut items: HashSet<Uuid> = HashSet::new();
        let mut todo = vec![run.root];
        let mut error = None;
        while !todo.is_empty() {
            let batch: Vec<Uuid> = todo.drain(..todo.len().min(10)).collect();
            match client.fetch_folders(&batch).await {
                Ok(found) => {
                    for f in found {
                        for sub in f.folders {
                            if folders.insert(sub.id) {
                                todo.push(sub.id);
                            }
                        }
                        items.extend(f.items.iter().map(|i| i.id));
                    }
                }
                Err(e) => {
                    error = Some(e.to_string());
                    break;
                }
            }
        }
        let (af, ai) = subtree(&run.model, run.root);
        let af: HashSet<Uuid> = af.into_iter().collect();
        let ai: HashSet<Uuid> = ai.into_iter().collect();
        let ok = error.is_none() && af == folders && ai == items;
        let note = match error {
            Some(e) => e,
            None => format!(
                "legacy {} folders {} items, AIS {} folders {} items; only legacy: {} folders {} items; only AIS: {} folders {} items",
                folders.len(),
                items.len(),
                af.len(),
                ai.len(),
                folders.difference(&af).count(),
                items.difference(&ai).count(),
                af.difference(&folders).count(),
                ai.difference(&items).count()
            ),
        };
        self.emit(client, "ais-01-legacy-match", ok, t, note);
    }

    /// Check 2: a folder several levels deep, never opened: one depth-0 fetch shows it, and one
    /// recursive fetch of the chain versions every level.
    async fn ais_02_deep(&mut self, run: &mut Run) {
        let client = run.client.clone();
        let t = Instant::now();
        let mut parent = run.test;
        let mut chain = Vec::new();
        for level in 1..=DEEP_LEVELS {
            match run
                .create_folder(parent, &format!("Probe AIS deep {level}"), folder::NONE)
                .await
            {
                Ok((id, _, _)) => {
                    chain.push(id);
                    parent = id;
                }
                Err(e) => {
                    self.emit(&client, "ais-02-deep-folder", false, t, e);
                    return;
                }
            }
        }
        let deepest = parent;
        let note_id = match run.notecard(deepest, "Probe AIS deep note").await {
            Ok(id) => id,
            Err(e) => {
                self.emit(&client, "ais-02-deep-folder", false, t, e);
                return;
            }
        };
        // a viewer that never opened it: one fetch at depth 0
        let t = Instant::now();
        let mut fresh = Model::new();
        let req = ais::fetch_children(&deepest.to_string(), Api::Inventory, false, 0);
        let (ok, note) = match client.ais_apply(&mut fresh, &req).await {
            Ok((reply, _)) if reply.ok() => {
                let versioned = fresh
                    .categories
                    .get(&deepest)
                    .is_some_and(|c| c.version != ais::VERSION_UNKNOWN);
                let has = fresh
                    .items
                    .get(&note_id)
                    .is_some_and(|i| i.name == "Probe AIS deep note");
                (
                    versioned && has,
                    format!(
                        "level {DEEP_LEVELS}, one request in {} ms: versioned {versioned}, the note shown {has}",
                        reply.elapsed.as_millis()
                    ),
                )
            }
            Ok((reply, _)) => (false, reply_note(&reply)),
            Err(e) => (false, e.to_string()),
        };
        self.emit(&client, "ais-02-deep-folder", ok, t, note);
        // the whole chain at once, recursively
        let t = Instant::now();
        let mut fresh = Model::new();
        let req = ais::fetch_children(&chain[0].to_string(), Api::Inventory, true, 0);
        let (ok, note) = match client.ais_apply(&mut fresh, &req).await {
            Ok((reply, _)) if reply.ok() => {
                // the same folder at depth 0: a server that reads the query answers differently
                let flat = ais::fetch_children(&chain[0].to_string(), Api::Inventory, false, 0);
                let same = client
                    .ais_send(&flat)
                    .await
                    .is_ok_and(|r| r.raw == reply.raw);
                let unversioned = chain
                    .iter()
                    .filter(|c| {
                        fresh
                            .categories
                            .get(c)
                            .is_none_or(|c| c.version == ais::VERSION_UNKNOWN)
                    })
                    .count();
                (
                    unversioned == 0 && fresh.items.contains_key(&note_id),
                    format!(
                        "depth=50 from level 1: {unversioned} of {DEEP_LEVELS} levels without a version; the depth=50 and depth=0 replies byte-identical: {same}"
                    ),
                )
            }
            Ok((reply, _)) => (false, reply_note(&reply)),
            Err(e) => (false, e.to_string()),
        };
        self.emit(&client, "ais-02-deep-recursive", ok, t, note);
    }

    /// Check 3: the COF's links resolve to their targets, with their real names.
    async fn ais_03_worn(&mut self, run: &mut Run) {
        let client = run.client.clone();
        let t = Instant::now();
        let (reply, _) = match run.send(&ais::fetch_cof()).await {
            Ok(r) => r,
            Err(e) => {
                self.emit(&client, "ais-03-worn-names", false, t, e);
                return;
            }
        };
        if !reply.ok() {
            self.emit(&client, "ais-03-worn-names", false, t, reply_note(&reply));
            return;
        }
        let links: Vec<Item> = run
            .model
            .items_in(run.cof)
            .into_iter()
            .filter(|i| i.is_link())
            .cloned()
            .collect();
        let mut bad = Vec::new();
        for l in &links {
            let embedded = if l.asset_type == asset::LINK_FOLDER {
                run.model
                    .categories
                    .get(&l.asset_id)
                    .map(|c| c.name.clone())
            } else {
                run.model.items.get(&l.asset_id).map(|i| i.name.clone())
            };
            match embedded {
                None => bad.push(format!("'{}': no target in the reply", l.name)),
                Some(n) if n.trim().is_empty() => bad.push(format!("'{}': blank target", l.name)),
                Some(n) => {
                    if l.asset_type == asset::LINK
                        && let Ok(Some(target)) = run.server_item(l.asset_id, Api::Inventory).await
                        && target.name != n
                    {
                        bad.push(format!("'{n}' but the item is '{}'", target.name));
                    }
                }
            }
        }
        let versioned = run
            .model
            .categories
            .get(&run.cof)
            .is_some_and(|c| c.version != ais::VERSION_UNKNOWN);
        let ok = bad.is_empty() && !links.is_empty() && versioned;
        let names: Vec<String> = links
            .iter()
            .filter_map(|l| run.model.items.get(&l.asset_id).map(|i| i.name.clone()))
            .collect();
        self.emit(
            &client,
            "ais-03-worn-names",
            ok,
            t,
            format!(
                "{} links, COF versioned {versioned}: {}{}",
                links.len(),
                names.join(", "),
                if bad.is_empty() {
                    String::new()
                } else {
                    format!("; {}", bad.join("; "))
                }
            ),
        );
    }

    /// Check 4: an item renamed as the viewer renames it (`{name}`).
    async fn ais_04_rename_item(&mut self, run: &mut Run) {
        let client = run.client.clone();
        let t = Instant::now();
        let test = run.test;
        let id = match run.notecard(test, "Probe AIS note A").await {
            Ok(id) => id,
            Err(e) => {
                self.emit(&client, "ais-04-rename-item", false, t, e);
                return;
            }
        };
        let t = Instant::now();
        let new = format!("Probe AIS renamed {}", run.tag);
        let unlisted = run
            .unlisted_after_patch(id, false, llsd_map! { "name" => new.clone() })
            .await;
        let (ok, note) = match unlisted {
            Err(e) => (false, e),
            Ok(mut problems) => {
                if run.model.items.get(&id).is_none_or(|i| i.name != new) {
                    problems.push("the viewer's copy kept the old name".into());
                }
                problems.extend(run.verify(&[test]).await);
                match client.inventory_item(id).await {
                    Ok(Some(i)) if i.name == new => {}
                    Ok(Some(i)) => problems.push(format!("FetchInventory2 says '{}'", i.name)),
                    other => problems.push(format!("FetchInventory2: {other:?}")),
                }
                (problems.is_empty(), problems.join("; "))
            }
        };
        if ok {
            run.made.renamed_item = Some((id, new));
        }
        self.emit(&client, "ais-04-rename-item", ok, t, note);
    }

    /// Check 5: a folder made earlier, renamed as the viewer renames one (`rename_category`).
    async fn ais_05_rename_folder(&mut self, run: &mut Run) {
        let client = run.client.clone();
        let t = Instant::now();
        let test = run.test;
        let id = match run
            .create_folder(test, "Probe AIS rename me", folder::NONE)
            .await
        {
            Ok((id, _, _)) => id,
            Err(e) => {
                self.emit(&client, "ais-05-rename-folder", false, t, e);
                return;
            }
        };
        let new = format!("Probe AIS folder renamed {}", run.tag);
        let (ok, note) = run.rename_folder(id, &new).await;
        if ok {
            run.made
                .renamed_folders
                .push(("ais-05-rename-folder", id, new));
        }
        self.emit(&client, "ais-05-rename-folder", ok, t, note);
    }

    /// Check 6: one item deleted as the viewer deletes (to the Trash, over UDP), one removed for
    /// good through AIS (`RemoveItem`).
    async fn ais_06_delete(&mut self, run: &mut Run) {
        let client = run.client.clone();
        let t = Instant::now();
        let (test, trash) = (run.test, run.trash);
        let (b, c) = match (
            run.notecard(test, "Probe AIS note B").await,
            run.notecard(test, "Probe AIS note C").await,
        ) {
            (Ok(b), Ok(c)) => (b, c),
            (Err(e), _) | (_, Err(e)) => {
                self.emit(&client, "ais-06-delete-to-trash", false, t, e);
                return;
            }
        };
        let moved = client.move_item(b, trash, None).await;
        let there = poll(
            Duration::from_secs(10),
            Duration::from_millis(300),
            || async {
                client
                    .inventory_item(b)
                    .await
                    .ok()
                    .flatten()
                    .filter(|i| i.parent == trash)
            },
        )
        .await
        .is_some();
        run.refresh(&[test, trash]).await;
        if there {
            run.made.trashed = Some(b);
        }
        self.emit(
            &client,
            "ais-06-delete-to-trash",
            there,
            t,
            match moved {
                Err(e) => e.to_string(),
                Ok(()) if !there => "not in the Trash".into(),
                Ok(()) => "moved to the Trash (MoveInventoryItem, as the viewer)".into(),
            },
        );
        // RemoveItem
        let t = Instant::now();
        let (ok, note) = match run.send(&ais::remove_item(c)).await {
            Err(e) => (false, e),
            Ok((reply, applied)) if reply.ok() => {
                let mut problems = Vec::new();
                if !applied.deleted.contains(&c) {
                    problems.push("not in _removed_items / _category_items_removed".to_owned());
                }
                if !applied.versions.contains_key(&test) {
                    problems.push("the parent not in _updated_category_versions".into());
                }
                problems.extend(run.verify(&[test]).await);
                match run.server_item(c, Api::Inventory).await {
                    Ok(None) => {}
                    other => problems.push(format!("FetchItem afterwards: {other:?}")),
                }
                (
                    problems.is_empty(),
                    format!("{} {}", reply.status, problems.join("; ")),
                )
            }
            Ok((reply, _)) => (false, reply_note(&reply)),
        };
        if ok {
            run.made.removed = Some(c);
        }
        self.emit(&client, "ais-06-remove-item", ok, t, note);
    }

    /// Check 7, after the first relog: a folder with a subfolder and an item, and a loose item,
    /// to the Trash (over UDP, as the viewer), then Empty Trash (`PurgeDescendents`).
    async fn ais_07_purge(&mut self, run: &mut Run) {
        let client = run.client.clone();
        let t = Instant::now();
        let (test, trash) = (run.test, run.trash);
        let made = async {
            let (p, _, _) = run
                .create_folder(test, "Probe AIS purge", folder::NONE)
                .await?;
            let (s, _, _) = run
                .create_folder(p, "Probe AIS purge sub", folder::NONE)
                .await?;
            let d = run.notecard(s, "Probe AIS purge note").await?;
            let e = run.notecard(test, "Probe AIS loose note").await?;
            Ok::<_, String>((p, s, d, e))
        }
        .await;
        let (p, s, d, e) = match made {
            Ok(v) => v,
            Err(e) => {
                self.emit(&client, "ais-07-empty-trash", false, t, e);
                return;
            }
        };
        let moved = async {
            client.move_folder(p, trash).await?;
            client.move_item(e, trash, None).await
        }
        .await;
        let in_trash = poll(
            Duration::from_secs(10),
            Duration::from_millis(300),
            || async {
                let f = run
                    .server_folder(trash, Api::Inventory)
                    .await
                    .ok()
                    .flatten()?;
                let ids: HashSet<Uuid> = f.1.iter().map(|(i, _)| *i).collect();
                (ids.contains(&p) && ids.contains(&e)).then_some(())
            },
        )
        .await
        .is_some();
        if moved.is_err() || !in_trash {
            self.emit(
                &client,
                "ais-07-empty-trash",
                false,
                t,
                format!("to the Trash: {moved:?}, there {in_trash}"),
            );
            return;
        }
        run.refresh(&[test, trash, p, s]).await;
        let t = Instant::now();
        let (ok, note) = match run.send(&ais::purge_descendents(trash)).await {
            Err(e) => (false, e),
            Ok((reply, applied)) if reply.ok() => {
                let mut problems = Vec::new();
                if !applied.versions.contains_key(&trash) {
                    problems.push("the Trash not in _updated_category_versions".to_owned());
                }
                if !run.model.listing(trash).is_empty() {
                    problems.push(format!(
                        "the viewer's Trash still shows {} entries",
                        run.model.listing(trash).len()
                    ));
                }
                problems.extend(run.verify(&[trash]).await);
                for (what, id) in [("the note in the subfolder", d), ("the loose note", e)] {
                    match run.server_item(id, Api::Inventory).await {
                        Ok(None) => {}
                        other => problems.push(format!("{what} still answers: {other:?}")),
                    }
                }
                match run.server_folder(s, Api::Inventory).await {
                    Ok(None) => {}
                    other => problems.push(format!(
                        "the subfolder still answers: {:?}",
                        other.map(|o| o.map(|f| f.0.name))
                    )),
                }
                (
                    problems.is_empty(),
                    format!("{} {}", reply.status, problems.join("; ")),
                )
            }
            Ok((reply, _)) => (false, reply_note(&reply)),
        };
        if ok {
            run.made.purged = vec![p, s, d, e];
        }
        self.emit(&client, "ais-07-empty-trash", ok, t, note);
    }

    /// Check 8: a folder made and renamed at once.
    async fn ais_08_create_rename(&mut self, run: &mut Run) {
        let client = run.client.clone();
        let t = Instant::now();
        let test = run.test;
        let (id, reply, applied) = match run
            .create_folder(test, "Probe AIS new folder", folder::NONE)
            .await
        {
            Ok(v) => v,
            Err(e) => {
                self.emit(&client, "ais-08-create-folder", false, t, e);
                return;
            }
        };
        let mut problems = Vec::new();
        if !applied.categories_created.contains(&id) {
            problems.push("the new folder not in the reply's _embedded".to_owned());
        }
        if !applied.versions.contains_key(&test) {
            problems.push("the parent not in _updated_category_versions".into());
        }
        problems.extend(run.verify(&[test, id]).await);
        self.emit(
            &client,
            "ais-08-create-folder",
            problems.is_empty(),
            t,
            format!("{} {}", reply.status, problems.join("; ")),
        );
        let t = Instant::now();
        let new = format!("Probe AIS made and renamed {}", run.tag);
        let (ok, note) = run.rename_folder(id, &new).await;
        if ok {
            run.made
                .renamed_folders
                .push(("ais-08-create-rename", id, new));
        }
        self.emit(&client, "ais-08-create-rename", ok, t, note);
    }

    /// Check 9: a library folder copied into the inventory (`CopyLibraryCategory`), its tree as
    /// in the library, and one of its wearables worn.
    async fn ais_09_library_copy(&mut self, run: &mut Run) {
        let client = run.client.clone();
        let t = Instant::now();
        if run.library.is_nil() {
            self.emit(
                &client,
                "ais-09-library-copy",
                true,
                t,
                "skipped: the login gave no library".into(),
            );
            return;
        }
        // a library folder with wearables, preferring one with subfolders
        let (lib_folders, _) = subtree(&run.model, run.library);
        let wearables = |f: Uuid| {
            let (_, items) = subtree(&run.model, f);
            items
                .iter()
                .filter(|i| {
                    run.model.items.get(i).is_some_and(|i| {
                        i.asset_type == asset::CLOTHING || i.asset_type == asset::BODYPART
                    })
                })
                .count()
        };
        let source = lib_folders
            .iter()
            .filter(|f| **f != run.library && wearables(**f) > 0)
            .max_by_key(|f| {
                (
                    !run.model.subfolders(**f).is_empty(),
                    std::cmp::Reverse(subtree(&run.model, **f).1.len()),
                )
            })
            .copied();
        let Some(source) = source else {
            self.emit(
                &client,
                "ais-09-library-copy",
                false,
                t,
                "no library folder holds a wearable".into(),
            );
            return;
        };
        let want = tree_paths(&run.model, source);
        let source_name = run.model.categories[&source].name.clone();
        let test = run.test;
        let req = ais::copy_library_category(source, test, true, Uuid::new_v4());
        let (reply, applied) = match run.send(&req).await {
            Ok(r) => r,
            Err(e) => {
                self.emit(&client, "ais-09-library-copy", false, t, e);
                return;
            }
        };
        if !reply.ok() {
            self.emit(&client, "ais-09-library-copy", false, t, reply_note(&reply));
            return;
        }
        let copy = reply.body["category_id"].as_uuid();
        let copy = if copy.is_nil() {
            applied
                .categories_created
                .first()
                .copied()
                .unwrap_or_default()
        } else {
            copy
        };
        let mut problems = Vec::new();
        if !applied.versions.contains_key(&test) {
            problems.push("the destination not in _updated_category_versions".to_owned());
        }
        // the copy as the server has it, fetched recursively
        let mut fresh = Model::new();
        let req = ais::fetch_children(&copy.to_string(), Api::Inventory, true, 0);
        let got = match client.ais_apply(&mut fresh, &req).await {
            Ok((r, _)) if r.ok() => tree_paths(&fresh, copy),
            Ok((r, _)) => {
                problems.push(format!("the copy: {}", reply_note(&r)));
                BTreeSet::new()
            }
            Err(e) => {
                problems.push(e.to_string());
                BTreeSet::new()
            }
        };
        if got != want {
            problems.push(format!("the tree differs: {}", path_diff(&want, &got)));
        }
        let copied_name = fresh.categories.get(&copy).map(|c| c.name.clone());
        if copied_name.as_deref() != Some(source_name.as_str()) {
            problems.push(format!("named {copied_name:?}, not '{source_name}'"));
        }
        problems.extend(run.verify(&[test]).await);
        let ok = problems.is_empty();
        if ok {
            run.made.library_copy = Some((copy, want.clone()));
        }
        self.emit(
            &client,
            "ais-09-library-copy",
            ok,
            t,
            format!(
                "'{source_name}', {} entries: {}",
                want.len(),
                problems.join("; ")
            ),
        );
        // wear one of the copied wearables: a COF link, as LLAppearanceMgr::addCOFItemLink
        let t = Instant::now();
        let (_, copied_items) = subtree(&fresh, copy);
        let pick = copied_items
            .iter()
            .filter_map(|i| fresh.items.get(i))
            .min_by_key(|i| (i.asset_type != asset::CLOTHING, i.name.clone()))
            .cloned();
        let Some(item) = pick else {
            self.emit(
                &client,
                "ais-09-wear-copied",
                false,
                t,
                "no wearable in the copy".into(),
            );
            return;
        };
        let link = ais::link_llsd(item.id, asset::LINK, item.inv_type, &item.name, &item.desc);
        let cof = run.cof;
        let req = ais::create_inventory(
            cof,
            llsd_map! { "links" => Llsd::Array(vec![link]) },
            Uuid::new_v4(),
        );
        let (ok, note) = match run.send(&req).await {
            Ok((reply, applied)) if reply.ok() => {
                let mut problems: Vec<String> = Vec::new();
                if applied.items_created.is_empty() {
                    problems.push("no link in _created_items/_embedded".into());
                }
                problems.extend(run.verify(&[cof]).await);
                match client.rebake().await {
                    Ok(_) => {}
                    Err(e) => problems.push(format!("the appearance update: {e}")),
                }
                (
                    problems.is_empty(),
                    format!("'{}': {}", item.name, problems.join("; ")),
                )
            }
            Ok((reply, _)) => (false, reply_note(&reply)),
            Err(e) => (false, e),
        };
        self.emit(&client, "ais-09-wear-copied", ok, t, note);
    }

    /// Check 10: a saved outfit worn as `LLAppearanceMgr::updateCOF` wears one: the COF slammed
    /// with links to its body parts and clothing, and a link to the outfit folder.
    async fn ais_10_outfit(&mut self, run: &mut Run) {
        let client = run.client.clone();
        let t = Instant::now();
        let test = run.test;
        let skirt = wearable::asset("Probe AIS skirt", wearable::SKIRT, &[(SKIRT_RED, 0.2)], &[]);
        let garment = match client
            .create_wearable(
                test,
                "Probe AIS skirt",
                wearable::ASSET_CLOTHING,
                wearable::SKIRT,
                skirt,
            )
            .await
        {
            Ok(id) => id,
            Err(e) => {
                self.emit(
                    &client,
                    "ais-10-wear-outfit",
                    false,
                    t,
                    format!("the skirt: {e}"),
                );
                return;
            }
        };
        run.refresh(&[test]).await;
        let garment_item = match run.item(garment).await {
            Ok(i) => i,
            Err(e) => {
                self.emit(&client, "ais-10-wear-outfit", false, t, e);
                return;
            }
        };
        // the body parts worn now
        let current = match run.cof_links().await {
            Ok(c) => c,
            Err(e) => {
                self.emit(&client, "ais-10-wear-outfit", false, t, e);
                return;
            }
        };
        let mut body = Vec::new();
        for target in current.values() {
            if let Ok(i) = run.item(*target).await
                && i.asset_type == asset::BODYPART
            {
                body.push(i);
            }
        }
        // the outfit folder and its links
        let outfit_name = format!("Probe AIS outfit {}", run.tag);
        let outfit = match run.create_folder(test, &outfit_name, folder::OUTFIT).await {
            Ok((id, _, _)) => id,
            Err(e) => {
                self.emit(&client, "ais-10-wear-outfit", false, t, e);
                return;
            }
        };
        let wear: Vec<&Item> = body.iter().chain([&garment_item]).collect();
        let links: Vec<Llsd> = wear
            .iter()
            .map(|i| ais::link_llsd(i.id, asset::LINK, i.inv_type, &i.name, &i.desc))
            .collect();
        let req = ais::create_inventory(
            outfit,
            llsd_map! { "links" => Llsd::Array(links) },
            Uuid::new_v4(),
        );
        match run.send(&req).await {
            Ok((reply, _)) if reply.ok() => {}
            Ok((reply, _)) => {
                self.emit(
                    &client,
                    "ais-10-wear-outfit",
                    false,
                    t,
                    format!("the outfit's links: {}", reply_note(&reply)),
                );
                return;
            }
            Err(e) => {
                self.emit(&client, "ais-10-wear-outfit", false, t, e);
                return;
            }
        }
        // the slam
        let t = Instant::now();
        let mut slam: Vec<Llsd> = wear
            .iter()
            .map(|i| ais::slam_link_llsd(i.id, asset::LINK, &i.name, &i.desc))
            .collect();
        slam.push(ais::slam_link_llsd(
            outfit,
            asset::LINK_FOLDER,
            &outfit_name,
            "",
        ));
        let cof = run.cof;
        let req = ais::slam_folder(cof, slam, Uuid::new_v4());
        let (reply, applied) = match run.send(&req).await {
            Ok(r) => r,
            Err(e) => {
                self.emit(&client, "ais-10-wear-outfit", false, t, e);
                return;
            }
        };
        let mut problems = Vec::new();
        if !reply.ok() {
            problems.push(format!("the slam: {}", reply_note(&reply)));
        }
        if !applied.versions.contains_key(&cof) {
            problems.push("the COF not in _updated_category_versions".into());
        }
        problems.extend(run.verify(&[cof]).await);
        let want: BTreeSet<Uuid> = wear.iter().map(|i| i.id).chain([outfit]).collect();
        match run.cof_links().await {
            Ok(now) => {
                let got: BTreeSet<Uuid> = now.values().copied().collect();
                if got != want {
                    problems.push(format!(
                        "the COF links {} targets, not the {} of the outfit",
                        got.len(),
                        want.len()
                    ));
                }
            }
            Err(e) => problems.push(e),
        }
        if let Err(e) = client.rebake().await {
            problems.push(format!("the appearance update: {e}"));
        }
        let ok = problems.is_empty();
        if ok {
            run.made.garment = Some(garment);
        }
        self.emit(
            &client,
            "ais-10-wear-outfit",
            ok,
            t,
            format!(
                "{} body parts and the skirt: {} {}",
                body.len(),
                reply.status,
                problems.join("; ")
            ),
        );
        // the same slam again, same tid: replayed, nothing applied twice
        let t = Instant::now();
        let before = run.server_folder(cof, Api::Inventory).await.ok().flatten();
        let (ok, note) = match client.ais_send(&req).await {
            Ok(again) => {
                let after = run.server_folder(cof, Api::Inventory).await.ok().flatten();
                let same_body = again.raw == reply.raw && again.status == reply.status;
                let same_cof = match (&before, &after) {
                    (Some(b), Some(a)) => b.0.version == a.0.version && b.1 == a.1,
                    _ => false,
                };
                (
                    same_body && same_cof,
                    format!("replayed reply identical {same_body}, the COF unchanged {same_cof}"),
                )
            }
            Err(e) => (false, e.to_string()),
        };
        self.emit(&client, "ais-retry-slam", ok, t, note);
        // a server that ran the slam again made new links the viewer never heard of
        if !ok {
            run.refresh(&[cof]).await;
        }
    }

    /// Check 11: one garment taken off (its COF link removed, `RemoveItem`); after the relog it
    /// stays off and the rest stays on.
    async fn ais_11_take_off(&mut self, run: &mut Run) {
        let client = run.client.clone();
        let t = Instant::now();
        let Some(garment) = run.made.garment else {
            self.emit(
                &client,
                "ais-11-take-off",
                false,
                t,
                "no outfit worn (check 10)".into(),
            );
            return;
        };
        let links = match run.cof_links().await {
            Ok(l) => l,
            Err(e) => {
                self.emit(&client, "ais-11-take-off", false, t, e);
                return;
            }
        };
        let Some(link) = links.iter().find(|(_, t)| **t == garment).map(|(l, _)| *l) else {
            self.emit(
                &client,
                "ais-11-take-off",
                false,
                t,
                "no COF link to the skirt".into(),
            );
            return;
        };
        let cof = run.cof;
        let (ok, note) = match run.send(&ais::remove_item(link)).await {
            Ok((reply, applied)) if reply.ok() => {
                let mut problems = Vec::new();
                if !applied.deleted.contains(&link) {
                    problems.push("the link not in the removed lists".to_owned());
                }
                problems.extend(run.verify(&[cof]).await);
                if let Err(e) = client.rebake().await {
                    problems.push(format!("the appearance update: {e}"));
                }
                (problems.is_empty(), problems.join("; "))
            }
            Ok((reply, _)) => (false, reply_note(&reply)),
            Err(e) => (false, e),
        };
        if ok {
            run.made.kept_in_cof =
                Some(links.values().copied().filter(|t| *t != garment).collect());
            run.made.took_off = Some(Instant::now());
        }
        self.emit(&client, "ais-11-take-off", ok, t, note);
    }

    /// Check 12: the wearable edited and saved as the viewer saves it: a new asset uploaded under
    /// a transaction, then the item PATCHed with `hash_id`; read again, it has the new asset.
    async fn ais_12_wearable_edit(&mut self, run: &mut Run) {
        let client = run.client.clone();
        let t = Instant::now();
        let Some(garment) = run.made.garment else {
            self.emit(
                &client,
                "ais-12-wearable-edit",
                false,
                t,
                "no skirt (check 10)".into(),
            );
            return;
        };
        let item = match run.item(garment).await {
            Ok(i) => i,
            Err(e) => {
                self.emit(&client, "ais-12-wearable-edit", false, t, e);
                return;
            }
        };
        let edited = wearable::asset("Probe AIS skirt", wearable::SKIRT, &[(SKIRT_RED, 0.9)], &[]);
        let transaction = match client
            .upload_asset_udp(wearable::ASSET_CLOTHING, edited.clone())
            .await
        {
            Ok(tr) => tr,
            Err(e) => {
                self.emit(
                    &client,
                    "ais-12-wearable-edit",
                    false,
                    t,
                    format!("upload: {e}"),
                );
                return;
            }
        };
        let parent = item.parent;
        let (ok, note) = match run
            .patch(garment, false, item.update_body(Some(transaction)))
            .await
        {
            Err(e) => (false, format!("PATCH with hash_id: {e}")),
            Ok(reply) => {
                let mut problems = run.unlisted(&reply, garment, false);
                problems.extend(run.verify(&[parent]).await);
                // reopened: the item read again
                match run.server_item(garment, Api::Inventory).await {
                    Ok(Some(now)) if now.asset_id != item.asset_id && !now.asset_id.is_nil() => {
                        match client.inventory_item(garment).await {
                            Ok(Some(inv)) => match client.item_asset_data(&inv).await {
                                Ok(data) if data == edited => {
                                    run.made.garment_asset = Some((now.asset_id, edited.clone()));
                                }
                                Ok(data) => problems.push(format!(
                                    "the asset has {} bytes, not the {} saved",
                                    data.len(),
                                    edited.len()
                                )),
                                Err(e) => problems.push(format!("the asset: {e}")),
                            },
                            other => problems.push(format!("FetchInventory2: {other:?}")),
                        }
                    }
                    Ok(Some(_)) => problems.push("the item kept its old asset".into()),
                    other => problems.push(format!("FetchItem: {other:?}")),
                }
                (
                    problems.is_empty(),
                    format!("{} {}", reply.status, problems.join("; ")),
                )
            }
        };
        self.emit(&client, "ais-12-wearable-edit", ok, t, note);
    }

    /// Check 13: thumbnails: an existing texture assigned to an item and a folder (PATCH
    /// `{thumbnail: {asset_id}}`, the id as a string as the viewer sends it), and an image
    /// uploaded for an item and a folder (InventoryThumbnailUpload; a snapshot goes the same way).
    async fn ais_13_thumbnails(&mut self, run: &mut Run) {
        let client = run.client.clone();
        let t = Instant::now();
        let test = run.test;
        let made = async {
            let h = run.notecard(test, "Probe AIS note H").await?;
            let f = run.notecard(test, "Probe AIS note F").await?;
            let (x, _, _) = run
                .create_folder(test, "Probe AIS folder X", folder::NONE)
                .await?;
            let (y, _, _) = run
                .create_folder(test, "Probe AIS folder Y", folder::NONE)
                .await?;
            // an existing texture, as the ais-meta scenario finds one: the inventory's own, then
            // the library's; uploaded only when there is none
            let existing = [run.root, run.library].into_iter().find_map(|top| {
                let (_, items) = subtree(&run.model, top);
                items
                    .iter()
                    .filter_map(|i| run.model.items.get(i))
                    .filter(|i| i.asset_type == asset::TEXTURE && !i.asset_id.is_nil())
                    .min_by_key(|i| i.name.clone())
                    .map(|i| i.asset_id)
            });
            let tex = match existing {
                Some(a) => a,
                None => {
                    client
                        .upload_texture(test, "Probe AIS texture", TEXTURE.to_vec())
                        .await
                        .map_err(|e| format!("the texture: {e}"))?
                        .asset
                }
            };
            Ok::<_, String>((h, f, x, y, tex))
        }
        .await;
        let (h, f, x, y, tex) = match made {
            Ok(v) => {
                run.made.texture = Some(v.4);
                v
            }
            Err(e) => {
                self.emit(&client, "ais-13-thumbnail-assign-item", false, t, e);
                return;
            }
        };
        run.refresh(&[test]).await;
        for (id, is_folder, what) in [
            (h, false, "ais-13-thumbnail-assign-item"),
            (x, true, "ais-13-thumbnail-assign-folder"),
        ] {
            let t = Instant::now();
            let body = llsd_map! { "thumbnail" => llsd_map! { "asset_id" => tex.to_string() } };
            let (ok, note) = run
                .metadata_patch(id, is_folder, body, Some(tex), None)
                .await;
            if ok {
                run.made.thumbs.push((id, is_folder, tex, what));
            }
            self.emit(&client, what, ok, t, note);
        }
        for (target, id, is_folder, what) in [
            (
                ThumbnailTarget::Item(f),
                f,
                false,
                "ais-13-thumbnail-upload-item",
            ),
            (
                ThumbnailTarget::Category(y),
                y,
                true,
                "ais-13-thumbnail-upload-folder",
            ),
        ] {
            let t = Instant::now();
            let (ok, note) = match client.upload_thumbnail(target, THUMBNAIL).await {
                Err(e) => (false, e.to_string()),
                Ok(up) => match up.new_asset {
                    None => (false, format!("state '{}': {}", up.state, up.note)),
                    Some(asset) => {
                        let read = run.read_metadata(id, is_folder).await;
                        match read {
                            Ok((thumb, _)) if thumb == asset => {
                                run.made.thumbs.push((id, is_folder, asset, what));
                                (
                                    true,
                                    format!("{} tries, texture {}", up.attempts, short(asset)),
                                )
                            }
                            Ok((thumb, _)) => (
                                false,
                                format!(
                                    "uploaded {} but the {} has {}",
                                    short(asset),
                                    if is_folder { "folder" } else { "item" },
                                    short(thumb)
                                ),
                            ),
                            Err(e) => (false, e),
                        }
                    }
                },
            };
            self.emit(&client, what, ok, t, note);
        }
        // a 32 px image is refused (64 to 256 px only)
        let t = Instant::now();
        let (ok, note) = match client
            .upload_thumbnail(ThumbnailTarget::Item(f), &small_j2k())
            .await
        {
            Ok(up) => (
                up.new_asset.is_none() && up.upload_status.is_some_and(|s| s >= 400),
                format!("upload status {:?} {}", up.upload_status, up.note),
            ),
            Err(e) => (false, e.to_string()),
        };
        self.emit(&client, "ais-13-thumbnail-too-small-refused", ok, t, note);
    }

    /// Beyond the checklist: an item and a folder the inventory held before the run (a database
    /// upgraded from a release without the metadata columns keeps its rows): a thumbnail set on
    /// the item and a favorite on the folder, read back, then both put back as they were.
    async fn ais_21_existing(&mut self, run: &mut Run) {
        let client = run.client.clone();
        let (test_folders, _) = subtree(&run.model, run.test);
        let (trash_folders, _) = subtree(&run.model, run.trash);
        let skip: HashSet<Uuid> = test_folders
            .into_iter()
            .chain(trash_folders)
            .chain([run.test, run.trash, run.cof, run.lost])
            .collect();
        let (_, own_items) = subtree(&run.model, run.root);
        let item = own_items
            .iter()
            .filter_map(|i| run.model.items.get(i))
            .filter(|i| !skip.contains(&i.parent) && !i.is_link() && i.name != ORPHAN_FIXTURE)
            .min_by_key(|i| (i.created_at, i.id))
            .map(|i| i.id);
        let folder = run
            .model
            .categories
            .values()
            .filter(|c| {
                c.kind == folder::NONE
                    && !skip.contains(&c.id)
                    && c.id != run.root
                    && top_of(&run.model, c.id) == run.root
            })
            .min_by_key(|c| (c.name.clone(), c.id))
            .map(|c| c.id);
        let t = Instant::now();
        match (item, run.made.texture) {
            (Some(id), Some(tex)) => {
                let before = run.read_metadata(id, false).await;
                let body = llsd_map! { "thumbnail" => llsd_map! { "asset_id" => tex.to_string() } };
                let (mut ok, mut note) = run.metadata_patch(id, false, body, Some(tex), None).await;
                // put back what it had
                let (was, back) = match before {
                    Ok((th, _)) if th.is_nil() => (th, llsd_map! { "thumbnail" => Llsd::Undef }),
                    Ok((th, _)) => (
                        th,
                        llsd_map! { "thumbnail" => llsd_map! { "asset_id" => th.to_string() } },
                    ),
                    Err(e) => {
                        ok = false;
                        note.push_str(&format!("; before: {e}"));
                        (Uuid::nil(), llsd_map! { "thumbnail" => Llsd::Undef })
                    }
                };
                let (restored, rnote) = run.metadata_patch(id, false, back, Some(was), None).await;
                if !restored {
                    ok = false;
                    note.push_str(&format!("; putting it back: {rnote}"));
                }
                let name = run
                    .model
                    .items
                    .get(&id)
                    .map(|i| i.name.clone())
                    .unwrap_or_default();
                self.emit(
                    &client,
                    "ais-21-existing-item-thumbnail",
                    ok,
                    t,
                    format!("'{name}': {note}"),
                );
            }
            (None, _) => self.emit(
                &client,
                "ais-21-existing-item-thumbnail",
                true,
                t,
                "skipped: no item older than the run".into(),
            ),
            (_, None) => self.emit(
                &client,
                "ais-21-existing-item-thumbnail",
                false,
                t,
                "no texture from check 13".into(),
            ),
        }
        let t = Instant::now();
        match folder {
            Some(id) => {
                let before = run.read_metadata(id, true).await.map(|m| m.1);
                let body = llsd_map! { "favorite" => llsd_map! { "toggled" => true } };
                let (mut ok, mut note) = run.metadata_patch(id, true, body, None, Some(true)).await;
                let was = matches!(before, Ok(true));
                let back = if was {
                    llsd_map! { "favorite" => llsd_map! { "toggled" => true } }
                } else {
                    llsd_map! { "favorite" => Llsd::Undef }
                };
                let (restored, rnote) = run.metadata_patch(id, true, back, None, Some(was)).await;
                if !restored {
                    ok = false;
                    note.push_str(&format!("; putting it back: {rnote}"));
                }
                let name = run
                    .model
                    .categories
                    .get(&id)
                    .map(|c| c.name.clone())
                    .unwrap_or_default();
                self.emit(
                    &client,
                    "ais-21-existing-folder-favorite",
                    ok,
                    t,
                    format!("'{name}': {note}"),
                );
            }
            None => self.emit(
                &client,
                "ais-21-existing-folder-favorite",
                true,
                t,
                "skipped: no plain folder older than the run".into(),
            ),
        }
    }

    /// Check 14: a thumbnail uploaded for an item in an object the bot owns; the object's
    /// inventory shows it when read again (and after the restart).
    async fn ais_14_task_thumbnail(&mut self, run: &mut Run) {
        let client = run.client.clone();
        let t = Instant::now();
        let at = self.spot();
        let test = run.test;
        let made = async {
            let note = run.notecard(test, "Probe AIS task note").await?;
            let inv = client
                .inventory_item(note)
                .await
                .map_err(|e| e.to_string())?
                .ok_or("the note is gone")?;
            let root = new_box(&client, at).await?;
            client
                .give_to_object(root.local_id, inv, false)
                .await
                .map_err(|e| format!("into the box: {e}"))?;
            let item = poll(
                Duration::from_secs(15),
                Duration::from_millis(500),
                || async {
                    client
                        .task_inventory(root.local_id, root.full_id)
                        .await
                        .ok()?
                        .into_iter()
                        .find(|i| i.name == "Probe AIS task note")
                },
            )
            .await
            .ok_or("the note never showed in the box")?;
            Ok::<_, String>((root, item.item_id))
        }
        .await;
        let (root, item) = match made {
            Ok(v) => v,
            Err(e) => {
                self.emit(&client, "ais-14-task-thumbnail", false, t, e);
                return;
            }
        };
        let t = Instant::now();
        let target = ThumbnailTarget::Task {
            task: root.full_id,
            item,
        };
        let (ok, note) = match client.upload_thumbnail(target, THUMBNAIL).await {
            Err(e) => (false, e.to_string()),
            Ok(up) => match up.new_asset {
                None => (false, format!("state '{}': {}", up.state, up.note)),
                Some(asset) => {
                    let shown = poll(
                        Duration::from_secs(10),
                        Duration::from_millis(500),
                        || async {
                            client
                                .task_inventory(root.local_id, root.full_id)
                                .await
                                .ok()?
                                .into_iter()
                                .find(|i| i.item_id == item && i.thumbnail == asset)
                        },
                    )
                    .await
                    .is_some();
                    if shown {
                        run.made.task = Some((root.full_id, item, asset));
                    }
                    (
                        shown,
                        if shown {
                            format!("texture {}", short(asset))
                        } else {
                            "the object's inventory does not show it".into()
                        },
                    )
                }
            },
        };
        self.emit(&client, "ais-14-task-thumbnail", ok, t, note);
    }

    /// Check 15: favorites set on an item, a folder and a system folder (a single-key PATCH, all
    /// the viewer sends to a protected folder), a thumbnail cleared (`{thumbnail: undef}`); and
    /// the viewer keeps an item's metadata through a rename (the reply must carry it).
    async fn ais_15_favorites(&mut self, run: &mut Run) {
        let client = run.client.clone();
        let item = run.made.thumbs.iter().find(|t| !t.1).map(|t| t.0);
        let folder_x = run.made.thumbs.iter().find(|t| t.1).map(|t| t.0);
        let notecards = run.notecards;
        let targets: Vec<(Uuid, bool, &'static str)> = [
            item.map(|i| (i, false, "ais-15-favorite-item")),
            folder_x.map(|f| (f, true, "ais-15-favorite-folder")),
            Some((notecards, true, "ais-15-favorite-system-folder")),
        ]
        .into_iter()
        .flatten()
        .collect();
        for (id, is_folder, what) in targets {
            let t = Instant::now();
            // a favorite PATCH carries no thumbnail: the one there must stay
            let kept = run.read_metadata(id, is_folder).await.ok().map(|m| m.0);
            let body = llsd_map! { "favorite" => llsd_map! { "toggled" => true } };
            let (ok, note) = run
                .metadata_patch(id, is_folder, body, kept, Some(true))
                .await;
            if ok {
                run.made.favorites.push((id, is_folder, what));
            }
            self.emit(&client, what, ok, t, note);
        }
        // the uploaded item thumbnail cleared
        let t = Instant::now();
        let mut uploaded = run
            .made
            .thumbs
            .iter()
            .find(|t| t.3 == "ais-13-thumbnail-upload-item")
            .map(|t| t.0);
        if uploaded.is_none()
            && let Some(tex) = run.made.texture
        {
            // no upload went through: a thumbnail assigned to clear instead
            let test = run.test;
            if let Ok(g) = run.notecard(test, "Probe AIS note G").await {
                let body = llsd_map! { "thumbnail" => llsd_map! { "asset_id" => tex.to_string() } };
                if run.patch(g, false, body).await.is_ok() {
                    uploaded = Some(g);
                }
            }
        }
        match uploaded {
            None => self.emit(
                &client,
                "ais-15-thumbnail-clear",
                false,
                t,
                "no item thumbnail to clear (check 13)".into(),
            ),
            Some(id) => {
                let body = llsd_map! { "thumbnail" => Llsd::Undef };
                let (ok, note) = run
                    .metadata_patch(id, false, body, Some(Uuid::nil()), None)
                    .await;
                if ok {
                    run.made.cleared_thumb = Some(id);
                    run.made.thumbs.retain(|t| t.0 != id);
                }
                self.emit(&client, "ais-15-thumbnail-clear", ok, t, note);
            }
        }
        // a rename of an item with a thumbnail and a favorite: the viewer's copy keeps both
        let t = Instant::now();
        if let Some(id) = item {
            let before = run.model.items.get(&id).cloned();
            let new = format!("Probe AIS note H renamed {}", run.tag);
            let r = run
                .patch(id, false, llsd_map! { "name" => new.clone() })
                .await;
            let after = run.model.items.get(&id).cloned();
            let (ok, note) = match (r, before, after) {
                (Ok(_), Some(b), Some(a)) => {
                    let kept = a.thumbnail == b.thumbnail && a.favorite == b.favorite;
                    (
                        kept && a.name == new,
                        format!(
                            "before: thumbnail {} favorite {}; the viewer after the reply: thumbnail {} favorite {}",
                            short(b.thumbnail),
                            b.favorite,
                            short(a.thumbnail),
                            a.favorite
                        ),
                    )
                }
                (Err(e), _, _) => (false, e),
                _ => (false, "the item is unknown to the viewer".into()),
            };
            self.emit(&client, "ais-15-rename-keeps-metadata", ok, t, note);
        }
    }

    /// Check 15, after the relog: the favorites cleared (`{favorite: undef}`).
    async fn ais_15_clear(&mut self, run: &mut Run) {
        let client = run.client.clone();
        let t = Instant::now();
        let mut problems = Vec::new();
        for (id, is_folder, _) in run.made.favorites.clone() {
            let body = llsd_map! { "favorite" => Llsd::Undef };
            let (ok, note) = run
                .metadata_patch(id, is_folder, body, None, Some(false))
                .await;
            if !ok {
                problems.push(format!("{}: {note}", short(id)));
            }
        }
        let ok = problems.is_empty() && !run.made.favorites.is_empty();
        run.made.favorites_cleared = ok;
        self.emit(
            &client,
            "ais-15-favorites-clear",
            ok,
            t,
            format!(
                "{} cleared: {}",
                run.made.favorites.len(),
                problems.join("; ")
            ),
        );
    }

    /// Check 16: sale settings and next-owner permissions changed (the item's full `asLLSD`, as
    /// the properties floater sends it), then the item renamed: both kept.
    async fn ais_16_sale(&mut self, run: &mut Run) {
        let client = run.client.clone();
        let t = Instant::now();
        let test = run.test;
        let id = match run.notecard(test, "Probe AIS for sale").await {
            Ok(id) => id,
            Err(e) => {
                self.emit(&client, "ais-16-sale-perms", false, t, e);
                return;
            }
        };
        let mut item = match run.item(id).await {
            Ok(i) => i,
            Err(e) => {
                self.emit(&client, "ais-16-sale-perms", false, t, e);
                return;
            }
        };
        item.sale_type = 2;
        item.sale_price = 42;
        item.perms.next = (perm::MOVE | perm::MODIFY | perm::TRANSFER) & item.perms.base;
        let next = item.perms.next;
        let mut problems = Vec::new();
        match run.patch(id, false, item.update_body(None)).await {
            Err(e) => problems.push(format!("PATCH: {e}")),
            Ok(reply) => problems.extend(run.unlisted(&reply, id, false)),
        }
        match run
            .patch(
                id,
                false,
                llsd_map! { "name" => "Probe AIS for sale renamed" },
            )
            .await
        {
            Err(e) => problems.push(format!("rename: {e}")),
            Ok(reply) => problems.extend(run.unlisted(&reply, id, false)),
        }
        problems.extend(run.sale_problems(id, 2, 42, next).await);
        let ok = problems.is_empty();
        if ok {
            run.made.sale = Some((id, 2, 42, next));
        }
        self.emit(
            &client,
            "ais-16-sale-perms",
            ok,
            t,
            format!("copy L$42, next owner {next:#x}: {}", problems.join("; ")),
        );
    }

    /// Check 17: an unprotected folder's type changed as `changeType` sends it (the category's
    /// `asLLSD`: `item_id`, `type`); a protected folder's type and name refused.
    async fn ais_17_folder_type(&mut self, run: &mut Run) {
        let client = run.client.clone();
        let t = Instant::now();
        let test = run.test;
        let id = match run
            .create_folder(test, "Probe AIS typed", folder::NONE)
            .await
        {
            Ok((id, _, _)) => id,
            Err(e) => {
                self.emit(&client, "ais-17-folder-type", false, t, e);
                return;
            }
        };
        let body = Category {
            id,
            parent: test,
            name: "Probe AIS typed".into(),
            kind: folder::OUTFIT,
            ..Category::default()
        }
        .as_llsd();
        let mut problems = Vec::new();
        match run.patch(id, true, body).await {
            Err(e) => problems.push(format!("PATCH: {e}")),
            Ok(reply) => problems.extend(run.unlisted(&reply, id, true)),
        }
        // the viewer sets its own copy's type (setPreferredType) whatever the reply says
        if let Some(c) = run.model.categories.get_mut(&id) {
            c.kind = folder::OUTFIT;
        }
        match run.server_folder(id, Api::Inventory).await {
            Ok(Some((c, _, _))) if c.kind == folder::OUTFIT => {}
            other => problems.push(format!(
                "the server has type {:?}",
                other.map(|o| o.map(|f| f.0.kind))
            )),
        }
        problems.extend(run.verify(&[test, id]).await);
        let ok = problems.is_empty();
        if ok {
            run.made.typed = Some(id);
        }
        self.emit(
            &client,
            "ais-17-folder-type",
            ok,
            t,
            format!("None -> Outfit: {}", problems.join("; ")),
        );
        // a protected folder: the server refuses what the viewer itself never sends
        let t = Instant::now();
        let notecards = run.notecards;
        let before = run
            .server_folder(notecards, Api::Inventory)
            .await
            .ok()
            .flatten();
        let mut problems = Vec::new();
        let mut rename_note = String::new();
        if let Some((c, _, _)) = &before {
            let retype = Category {
                kind: folder::NONE,
                ..c.clone()
            }
            .as_llsd();
            match client
                .ais_send(&ais::update_category(notecards, retype))
                .await
            {
                Ok(r) if (400..500).contains(&r.status) => {}
                Ok(r) => problems.push(format!("retype: {}", reply_note(&r))),
                Err(e) => problems.push(format!("retype: {e}")),
            }
            // a rename the viewer never sends: refused, or answered with the name kept
            let body = llsd_map! { "name" => "Probe AIS not allowed" };
            match client
                .ais_send(&ais::update_category(notecards, body))
                .await
            {
                Ok(r) if (400..500).contains(&r.status) => {}
                Ok(r) if r.ok() && r.body["name"].as_str() == c.name => {
                    rename_note = format!(
                        "the rename answered {} with the name kept, not refused",
                        r.status
                    );
                }
                Ok(r) => problems.push(format!("rename: {}", reply_note(&r))),
                Err(e) => problems.push(format!("rename: {e}")),
            }
            match run.server_folder(notecards, Api::Inventory).await {
                Ok(Some((now, _, _))) if now.kind == c.kind && now.name == c.name => {}
                other => problems.push(format!(
                    "the folder changed: {:?}",
                    other.map(|o| o.map(|f| (f.0.name, f.0.kind)))
                )),
            }
        } else {
            problems.push("the Notecards folder could not be read".into());
        }
        let ok = problems.is_empty();
        problems.push(rename_note);
        problems.retain(|p| !p.is_empty());
        self.emit(
            &client,
            "ais-17-protected-refused",
            ok,
            t,
            problems.join("; "),
        );
    }

    /// Check 18: an IAR round trip needs `save iar` / `load iar` on the region console with the
    /// avatar's password; RemoteAdmin has no IAR method.
    fn ais_18_iar(&mut self, client: &Client) {
        self.emit(
            client,
            "ais-18-iar",
            true,
            Instant::now(),
            "skipped: RemoteAdmin offers no IAR method; save/load iar take the user's password on the console".into(),
        );
    }

    /// Check 19: GET /orphans, and the viewer's recovery of an orphan-item fixture: the item,
    /// read with no parent, moved to Lost And Found (`updateParentOnServer`, over UDP), once.
    async fn ais_19_orphans(&mut self, run: &mut Run) {
        let client = run.client.clone();
        let t = Instant::now();
        let (reply, applied) = match run.send(&ais::fetch_orphans()).await {
            Ok(r) => r,
            Err(e) => {
                self.emit(&client, "ais-19-orphans", false, t, e);
                return;
            }
        };
        if !reply.ok() {
            self.emit(&client, "ais-19-orphans", false, t, reply_note(&reply));
            return;
        }
        let fixtures: Vec<Uuid> = applied
            .items_lost
            .iter()
            .copied()
            .filter(|i| {
                run.model
                    .items
                    .get(i)
                    .is_some_and(|i| i.name.starts_with(ORPHAN_FIXTURE))
            })
            .collect();
        if fixtures.is_empty() {
            self.emit(
                &client,
                "ais-19-orphans",
                true,
                t,
                format!(
                    "skipped: GET /orphans answers {} with {} orphans, none of them the fixture ('{ORPHAN_FIXTURE}')",
                    reply.status,
                    applied.items_lost.len()
                ),
            );
            return;
        }
        let lost = run.lost;
        let mut problems = Vec::new();
        for id in &fixtures {
            if let Err(e) = client.move_item(*id, lost, None).await {
                problems.push(format!("move: {e}"));
            }
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
        match client.ais_send(&ais::fetch_orphans()).await {
            Ok(r) => {
                let mut m = Model::new();
                let a = m.apply(ais::Command::FetchOrphans, 50, &r.body);
                let still: Vec<&Uuid> = fixtures
                    .iter()
                    .filter(|f| a.items_lost.contains(f))
                    .collect();
                if !still.is_empty() {
                    problems.push(format!("{} still orphans", still.len()));
                }
            }
            Err(e) => problems.push(e.to_string()),
        }
        match run.server_folder(lost, Api::Inventory).await {
            Ok(Some((_, listing, _))) => {
                for id in &fixtures {
                    let n = listing.iter().filter(|(i, _)| i == id).count();
                    let same_name = listing
                        .iter()
                        .filter(|(_, name)| name.starts_with(ORPHAN_FIXTURE))
                        .count();
                    if n != 1 || same_name != fixtures.len() {
                        problems.push(format!(
                            "Lost And Found holds it {n} times, {same_name} fixture items"
                        ));
                    }
                }
            }
            other => problems.push(format!("Lost And Found: {:?}", other.map(|o| o.is_some()))),
        }
        run.refresh(&[lost]).await;
        let ok = problems.is_empty();
        if ok {
            run.made.orphans = fixtures.clone();
        }
        self.emit(
            &client,
            "ais-19-orphans",
            ok,
            t,
            format!("{} fixture items: {}", fixtures.len(), problems.join("; ")),
        );
    }

    /// Check 20: a folder link and links to library wearables, made as `link_inventory_array`
    /// makes them; read from an empty cache, their targets resolve with real names and types.
    async fn ais_20_links(&mut self, run: &mut Run) {
        let client = run.client.clone();
        let t = Instant::now();
        let test = run.test;
        let holder = match run
            .create_folder(test, "Probe AIS links", folder::NONE)
            .await
        {
            Ok((id, _, _)) => id,
            Err(e) => {
                self.emit(&client, "ais-20-links", false, t, e);
                return;
            }
        };
        let folder_target = run
            .made
            .thumbs
            .iter()
            .find(|t| t.1)
            .map(|t| t.0)
            .or(run.made.typed)
            .unwrap_or(holder);
        let folder_name = run
            .model
            .categories
            .get(&folder_target)
            .map(|c| c.name.clone())
            .unwrap_or_default();
        let mut links = vec![ais::link_llsd(
            folder_target,
            asset::LINK_FOLDER,
            ais::inv::CATEGORY,
            &folder_name,
            "",
        )];
        let mut want: Vec<(Uuid, String, bool)> = vec![(folder_target, folder_name, true)];
        if !run.library.is_nil() {
            let (_, lib_items) = subtree(&run.model, run.library);
            let mut wearables: Vec<Item> = lib_items
                .iter()
                .filter_map(|i| run.model.items.get(i))
                .filter(|i| i.asset_type == asset::CLOTHING || i.asset_type == asset::BODYPART)
                .cloned()
                .collect();
            wearables.sort_by_key(|i| (i.asset_type != asset::CLOTHING, i.name.clone()));
            for i in wearables.into_iter().take(2) {
                links.push(ais::link_llsd(
                    i.id,
                    asset::LINK,
                    i.inv_type,
                    &i.name,
                    &i.desc,
                ));
                want.push((i.id, i.name, false));
            }
        }
        let req = ais::create_inventory(
            holder,
            llsd_map! { "links" => Llsd::Array(links) },
            Uuid::new_v4(),
        );
        let (reply, applied) = match run.send(&req).await {
            Ok(r) => r,
            Err(e) => {
                self.emit(&client, "ais-20-links", false, t, e);
                return;
            }
        };
        if !reply.ok() {
            self.emit(&client, "ais-20-links", false, t, reply_note(&reply));
            return;
        }
        let mut problems = Vec::new();
        if applied.items_created.len() != want.len() {
            problems.push(format!(
                "{} links taken from the reply, {} made",
                applied.items_created.len(),
                want.len()
            ));
        }
        problems.extend(run.verify(&[holder]).await);
        // from an empty cache, as the viewer reads links (FetchCategoryLinks: the targets embedded)
        let mut fresh = Model::new();
        let req = ais::fetch_links(holder);
        match client.ais_apply(&mut fresh, &req).await {
            Ok((r, _)) if r.ok() => {
                problems.extend(link_problems(&fresh, holder, &want));
                for l in fresh.items_in(holder) {
                    if let Some(w) = want.iter().find(|w| w.0 == l.asset_id) {
                        run.made.links.push((l.id, w.0, w.1.clone(), w.2));
                    }
                }
            }
            Ok((r, _)) => problems.push(reply_note(&r)),
            Err(e) => problems.push(e.to_string()),
        }
        // the library targets through LibraryAPIv3
        for (target, name, is_folder) in &want {
            if *is_folder {
                continue;
            }
            match run.server_item(*target, Api::Library).await {
                Ok(Some(i)) if i.name == *name => {}
                other => problems.push(format!(
                    "LibraryAPIv3 item '{name}': {:?}",
                    other.map(|o| o.map(|i| i.name))
                )),
            }
        }
        self.emit(
            &client,
            "ais-20-links",
            problems.is_empty(),
            t,
            format!(
                "a folder link and {} library links: {}",
                want.len() - 1,
                problems.join("; ")
            ),
        );
    }

    /// The known limits: item creation through AIS answers 501 and writes nothing; every
    /// library write but COPY answers 405.
    async fn ais_limits(&mut self, run: &mut Run) {
        let client = run.client.clone();
        let t = Instant::now();
        let test = run.test;
        let before = run.server_folder(test, Api::Inventory).await.ok().flatten();
        let item = llsd_map! {
            "name" => "Probe AIS not made",
            "desc" => "",
            "type" => asset::NOTECARD,
            "inv_type" => 7,
            "asset_id" => Uuid::nil(),
            "parent_id" => test,
        };
        let req = ais::create_inventory(
            test,
            llsd_map! { "items" => Llsd::Array(vec![item]) },
            Uuid::new_v4(),
        );
        let (ok, note) = match client.ais_send(&req).await {
            Ok(r) => {
                let after = run.server_folder(test, Api::Inventory).await.ok().flatten();
                let same = match (&before, &after) {
                    (Some(b), Some(a)) => b.1 == a.1,
                    _ => false,
                };
                (
                    r.status == 501 && same,
                    format!("{}; nothing written {same}", reply_note(&r)),
                )
            }
            Err(e) => (false, e.to_string()),
        };
        self.emit(&client, "ais-limit-create-item-501", ok, t, note);

        let t = Instant::now();
        if run.library.is_nil() {
            self.emit(
                &client,
                "ais-limit-library-405",
                true,
                t,
                "skipped: no library".into(),
            );
            return;
        }
        let lib_folder = run
            .model
            .subfolders(run.library)
            .first()
            .map(|c| c.id)
            .unwrap_or(run.library);
        let lib_item = subtree(&run.model, run.library).1.first().copied();
        let mut reqs = vec![
            (
                "PATCH category",
                ais::update_category(lib_folder, llsd_map! { "name" => "x" }),
            ),
            ("DELETE category", ais::remove_category(lib_folder)),
            ("DELETE children", ais::purge_descendents(lib_folder)),
            (
                "POST category",
                ais::create_inventory(
                    lib_folder,
                    llsd_map! { "categories" => Llsd::Array(vec![ais::create_category_llsd(lib_folder, "x", -1)]) },
                    Uuid::new_v4(),
                ),
            ),
        ];
        if let Some(i) = lib_item {
            reqs.push((
                "PATCH item",
                ais::update_item(i, llsd_map! { "name" => "x" }),
            ));
            reqs.push(("DELETE item", ais::remove_item(i)));
        }
        let mut problems = Vec::new();
        for (what, mut req) in reqs {
            req.api = Api::Library;
            match client.ais_send(&req).await {
                Ok(r) if r.status == 405 => {}
                Ok(r) => problems.push(format!("{what}: {}", reply_note(&r))),
                Err(e) => problems.push(format!("{what}: {e}")),
            }
        }
        let still = run.server_folder(lib_folder, Api::Library).await;
        if !matches!(still, Ok(Some(_))) {
            problems.push("the library folder is gone".into());
        }
        self.emit(
            &client,
            "ais-limit-library-405",
            problems.is_empty(),
            t,
            problems.join("; "),
        );
    }

    /// `tid` retries: the same create twice answers the same and makes one folder; the same tid
    /// with another body is refused.
    async fn ais_retry(&mut self, run: &mut Run) {
        let client = run.client.clone();
        let t = Instant::now();
        let test = run.test;
        let tid = Uuid::new_v4();
        let body = |name: &str| {
            llsd_map! { "categories" => Llsd::Array(vec![ais::create_category_llsd(test, name, -1)]) }
        };
        let req = ais::create_inventory(test, body("Probe AIS retry"), tid);
        let first = run.send(&req).await;
        let second = run.send(&req).await;
        let count = |l: &[(Uuid, String)]| l.iter().filter(|(_, n)| n == "Probe AIS retry").count();
        let listing = run.server_folder(test, Api::Inventory).await.ok().flatten();
        let (ok, note) = match (first, second, listing) {
            (Ok((a, _)), Ok((b, _)), Some((_, l, _))) => {
                let same = a.status == b.status && a.raw == b.raw;
                let n = count(&l);
                let mut problems = run.verify(&[test]).await;
                if !same {
                    problems.push("the replay differs".into());
                }
                if n != 1 {
                    problems.push(format!("{n} folders made"));
                }
                (
                    a.ok() && problems.is_empty(),
                    format!("{} then {}: {}", a.status, b.status, problems.join("; ")),
                )
            }
            (a, b, l) => (
                false,
                format!(
                    "{:?} {:?} {:?}",
                    a.map(|r| r.0.status),
                    b.map(|r| r.0.status),
                    l.is_some()
                ),
            ),
        };
        self.emit(&client, "ais-retry-create", ok, t, note);

        let t = Instant::now();
        let other = ais::create_inventory(test, body("Probe AIS retry other"), tid);
        let (ok, note) = match client.ais_send(&other).await {
            Ok(r) => {
                let l = run.server_folder(test, Api::Inventory).await.ok().flatten();
                let made =
                    l.is_some_and(|(_, l, _)| l.iter().any(|(_, n)| n == "Probe AIS retry other"));
                (
                    (400..500).contains(&r.status) && !made,
                    format!("{}; made anyway {made}", reply_note(&r)),
                )
            }
            Err(e) => (false, e.to_string()),
        };
        self.emit(&client, "ais-retry-conflict", ok, t, note);
    }

    /// After the relog, from an empty cache: what checks 4 to 6, 8 to 13 and 15 to 20 changed.
    async fn ais_after_relog(&mut self, run: &mut Run) {
        let client = run.client.clone();
        self.ais_names_kept(run, "relog").await;
        // 6
        let t = Instant::now();
        if let Some(b) = run.made.trashed {
            let ok = run
                .model
                .items
                .get(&b)
                .is_some_and(|i| i.parent == run.trash);
            self.emit(
                &client,
                "ais-06-delete-to-trash-relog",
                ok,
                t,
                String::new(),
            );
        }
        if let Some(c) = run.made.removed {
            let ok = !run.model.items.contains_key(&c)
                && matches!(run.server_item(c, Api::Inventory).await, Ok(None));
            self.emit(&client, "ais-06-remove-item-relog", ok, t, String::new());
        }
        // 9
        if let Some((copy, want)) = run.made.library_copy.clone() {
            let t = Instant::now();
            let got = tree_paths(&run.model, copy);
            self.emit(
                &client,
                "ais-09-library-copy-relog",
                got == want,
                t,
                path_diff(&want, &got),
            );
        }
        // 11
        if let Some(kept) = run.made.kept_in_cof.clone() {
            let t = Instant::now();
            let (ok, note) = match run.cof_links().await {
                Ok(now) => {
                    let got: BTreeSet<Uuid> = now.values().copied().collect();
                    let off = run.made.garment.is_some_and(|g| !got.contains(&g));
                    (
                        got == kept && off,
                        format!(
                            "the skirt off {off}; {} of {} other links kept",
                            kept.intersection(&got).count(),
                            kept.len()
                        ),
                    )
                }
                Err(e) => (false, e),
            };
            self.emit(&client, "ais-11-take-off-relog", ok, t, note);
        }
        // 12
        if let (Some(g), Some((asset_id, _))) = (run.made.garment, run.made.garment_asset.clone()) {
            let t = Instant::now();
            let ok = run
                .model
                .items
                .get(&g)
                .is_some_and(|i| i.asset_id == asset_id);
            self.emit(&client, "ais-12-wearable-edit-relog", ok, t, String::new());
        }
        self.ais_metadata_kept(run, "relog", true).await;
        // 16
        if let Some((id, st, price, next)) = run.made.sale {
            let t = Instant::now();
            let problems = run.sale_problems(id, st, price, next).await;
            self.emit(
                &client,
                "ais-16-sale-perms-relog",
                problems.is_empty(),
                t,
                problems.join("; "),
            );
        }
        // 17
        if let Some(id) = run.made.typed {
            let t = Instant::now();
            let kind = run.model.categories.get(&id).map(|c| c.kind);
            self.emit(
                &client,
                "ais-17-folder-type-relog",
                kind == Some(folder::OUTFIT),
                t,
                format!("type {kind:?}"),
            );
        }
        // 19: one copy only, in Lost And Found
        if !run.made.orphans.is_empty() {
            let t = Instant::now();
            let n = run
                .model
                .items
                .values()
                .filter(|i| i.name.starts_with(ORPHAN_FIXTURE))
                .count();
            let placed = run
                .made
                .orphans
                .iter()
                .all(|o| run.model.items.get(o).is_some_and(|i| i.parent == run.lost));
            self.emit(
                &client,
                "ais-19-orphans-relog",
                placed && n == run.made.orphans.len(),
                t,
                format!("{n} fixture items in the inventory, in Lost And Found {placed}"),
            );
        }
        // 20
        if !run.made.links.is_empty() {
            let t = Instant::now();
            let want: Vec<(Uuid, String, bool)> = run
                .made
                .links
                .iter()
                .map(|l| (l.1, l.2.clone(), l.3))
                .collect();
            let holder = run.made.links[0].0;
            let parent = run
                .model
                .items
                .get(&holder)
                .map(|i| i.parent)
                .unwrap_or_default();
            let problems = link_problems(&run.model, parent, &want);
            self.emit(
                &client,
                "ais-20-links-relog",
                problems.is_empty(),
                t,
                problems.join("; "),
            );
        }
    }

    /// After the restart (or a second relog): checks 4, 5, 7, 8, 13, 14 and 15 again.
    async fn ais_after_restart(&mut self, run: &mut Run) {
        let client = run.client.clone();
        self.ais_names_kept(run, "restart").await;
        // 7
        if !run.made.purged.is_empty() {
            let t = Instant::now();
            let left: Vec<Uuid> = run
                .made
                .purged
                .iter()
                .copied()
                .filter(|p| run.model.items.contains_key(p) || run.model.categories.contains_key(p))
                .collect();
            let trash = run.model.listing(run.trash);
            self.emit(
                &client,
                "ais-07-empty-trash-restart",
                left.is_empty() && trash.is_empty(),
                t,
                format!(
                    "{} purged objects back, the Trash holds {}",
                    left.len(),
                    trash.len()
                ),
            );
        }
        self.ais_metadata_kept(run, "restart", false).await;
        // 14
        if let Some((object, item, thumb)) = run.made.task {
            let t = Instant::now();
            let found = poll(
                Duration::from_secs(20),
                Duration::from_millis(500),
                || async {
                    let _ = client
                        .learn_objects(vec![object], Duration::from_secs(2))
                        .await;
                    client
                        .root_objects()
                        .await
                        .ok()?
                        .into_iter()
                        .find(|r| r.full_id == object)
                },
            )
            .await;
            let (ok, note) = match found {
                None => (false, "the box is not in the region".into()),
                Some(root) => match client.task_inventory(root.local_id, object).await {
                    Ok(items) => match items.iter().find(|i| i.item_id == item) {
                        Some(i) if i.thumbnail == thumb => (true, String::new()),
                        Some(i) => (false, format!("thumbnail {}", short(i.thumbnail))),
                        None => (false, "the note is gone from the box".into()),
                    },
                    Err(e) => (false, e.to_string()),
                },
            };
            self.emit(&client, "ais-14-task-thumbnail-restart", ok, t, note);
        }
    }

    /// Checks 4, 5 and 8 in a model fetched after a relog or a restart.
    async fn ais_names_kept(&mut self, run: &mut Run, when: &str) {
        let client = run.client.clone();
        if let Some((id, name)) = run.made.renamed_item.clone() {
            let t = Instant::now();
            let got = run.model.items.get(&id).map(|i| i.name.clone());
            self.emit(
                &client,
                &format!("ais-04-rename-item-{when}"),
                got.as_deref() == Some(name.as_str()),
                t,
                format!("{got:?}"),
            );
        }
        for (what, id, name) in run.made.renamed_folders.clone() {
            let t = Instant::now();
            let got = run.model.categories.get(&id).map(|c| c.name.clone());
            self.emit(
                &client,
                &format!("{what}-{when}"),
                got.as_deref() == Some(name.as_str()),
                t,
                format!("{got:?}"),
            );
        }
    }

    /// Checks 13 and 15 in a model fetched after a relog (favorites set) or a restart
    /// (favorites cleared).
    async fn ais_metadata_kept(&mut self, run: &mut Run, when: &str, favorites_set: bool) {
        let client = run.client.clone();
        let t = Instant::now();
        let mut problems = Vec::new();
        for (id, is_folder, thumb, what) in run.made.thumbs.clone() {
            let got = if is_folder {
                run.model.categories.get(&id).map(|c| c.thumbnail)
            } else {
                run.model.items.get(&id).map(|i| i.thumbnail)
            };
            if got != Some(thumb) {
                problems.push(format!("{what}: {:?}", got.map(short)));
            }
            // and through the legacy fetch, for an item
            if !is_folder {
                match client.inventory_item(id).await {
                    Ok(Some(i)) if i.thumbnail == thumb => {}
                    Ok(Some(i)) => problems.push(format!(
                        "{what}: FetchInventory2 says {}",
                        short(i.thumbnail)
                    )),
                    other => problems.push(format!("{what}: FetchInventory2 {other:?}")),
                }
            }
        }
        if let Some(id) = run.made.cleared_thumb {
            let got = run.model.items.get(&id).map(|i| i.thumbnail);
            if got != Some(Uuid::nil()) {
                problems.push(format!(
                    "the cleared thumbnail is back: {:?}",
                    got.map(short)
                ));
            }
        }
        if !run.made.thumbs.is_empty() || run.made.cleared_thumb.is_some() {
            self.emit(
                &client,
                &format!("ais-13-thumbnails-{when}"),
                problems.is_empty(),
                t,
                format!(
                    "{} thumbnails: {}",
                    run.made.thumbs.len(),
                    problems.join("; ")
                ),
            );
        }
        if run.made.favorites.is_empty() || (!favorites_set && !run.made.favorites_cleared) {
            return;
        }
        let t = Instant::now();
        let mut problems = Vec::new();
        for (id, is_folder, what) in run.made.favorites.clone() {
            let got = if is_folder {
                run.model.categories.get(&id).map(|c| c.favorite)
            } else {
                run.model.items.get(&id).map(|i| i.favorite)
            };
            if got != Some(favorites_set) {
                problems.push(format!("{what}: {got:?}"));
            }
        }
        self.emit(
            &client,
            &format!(
                "ais-15-favorites-{}-{when}",
                if favorites_set { "set" } else { "cleared" }
            ),
            problems.is_empty(),
            t,
            problems.join("; "),
        );
    }

    /// The disposable tree removed (`RemoveCategory`).
    async fn ais_cleanup(&mut self, run: &mut Run) {
        let client = run.client.clone();
        let t = Instant::now();
        let test = run.test;
        // the tree's parent: the root, or My Suitcase for ais-hg
        let parent = run
            .model
            .categories
            .get(&test)
            .map_or(run.root, |c| c.parent);
        let (ok, note) = match run.send(&ais::remove_category(test)).await {
            Ok((reply, applied)) if reply.ok() => {
                let mut problems = Vec::new();
                if !applied.deleted.contains(&test) {
                    problems.push("not in _categories_removed".to_owned());
                }
                if !applied.versions.contains_key(&parent) {
                    problems.push("the parent not in _updated_category_versions".into());
                }
                problems.extend(run.verify(&[parent]).await);
                (problems.is_empty(), problems.join("; "))
            }
            Ok((reply, _)) => (false, reply_note(&reply)),
            Err(e) => (false, e),
        };
        self.emit(&client, "ais-cleanup", ok, t, note);
    }
}

/// What is wrong with the links in `holder` of a model, against `want`: (target, its name, a
/// folder link).
fn link_problems(model: &Model, holder: Uuid, want: &[(Uuid, String, bool)]) -> Vec<String> {
    let mut problems = Vec::new();
    for (target, name, is_folder) in want {
        let Some(link) = model
            .items_in(holder)
            .into_iter()
            .find(|l| l.asset_id == *target)
        else {
            problems.push(format!("no link to '{name}'"));
            continue;
        };
        let resolved = if *is_folder {
            model.categories.get(target).map(|c| c.name.clone())
        } else {
            model.items.get(target).map(|i| i.name.clone())
        };
        let want_type = if *is_folder {
            asset::LINK_FOLDER
        } else {
            asset::LINK
        };
        if link.asset_type != want_type {
            problems.push(format!("'{name}': a link of type {}", link.asset_type));
        }
        match resolved {
            Some(n) if n == *name => {}
            Some(n) => problems.push(format!("'{name}' resolves to '{n}'")),
            None => problems.push(format!("'{name}': the target is not in the reply")),
        }
    }
    problems
}

/// A 32 px JPEG 2000 codestream: the probe's 128 px texture with its size fields rewritten, which
/// the uploader must refuse before decoding (64 to 256 px).
fn small_j2k() -> Vec<u8> {
    let mut d = THUMBNAIL.to_vec();
    // SIZ marker: FF51, length, Rsiz, then Xsiz and Ysiz (big-endian u32)
    if let Some(at) = d.windows(2).position(|w| w == [0xff, 0x51]) {
        for off in [at + 6, at + 10] {
            if off + 4 <= d.len() {
                d[off..off + 4].copy_from_slice(&32u32.to_be_bytes());
            }
        }
    }
    d
}

impl Run {
    /// A PATCH as `patch`, returning what is missing from `_updated_category_versions`.
    async fn unlisted_after_patch(
        &mut self,
        id: Uuid,
        is_folder: bool,
        body: Llsd,
    ) -> Result<Vec<String>, String> {
        let reply = self.patch(id, is_folder, body).await?;
        Ok(self.unlisted(&reply, id, is_folder))
    }

    /// Rename a folder as `rename_category` does (`{name}`), then check it everywhere.
    async fn rename_folder(&mut self, id: Uuid, new: &str) -> (bool, String) {
        let parent = self
            .model
            .categories
            .get(&id)
            .map(|c| c.parent)
            .unwrap_or_default();
        match self
            .unlisted_after_patch(id, true, llsd_map! { "name" => new })
            .await
        {
            Err(e) => (false, e),
            Ok(mut problems) => {
                if self.model.categories.get(&id).is_none_or(|c| c.name != new) {
                    problems.push("the viewer's copy kept the old name".into());
                }
                problems.extend(self.verify(&[parent, id]).await);
                (problems.is_empty(), problems.join("; "))
            }
        }
    }

    /// An object's thumbnail and favorite as the server has them (AIS).
    async fn read_metadata(&self, id: Uuid, is_folder: bool) -> Result<(Uuid, bool), String> {
        if is_folder {
            match self.server_folder(id, Api::Inventory).await? {
                Some((c, _, _)) => Ok((c.thumbnail, c.favorite)),
                None => Err("the folder is gone".into()),
            }
        } else {
            match self.server_item(id, Api::Inventory).await? {
                Some(i) => Ok((i.thumbnail, i.favorite)),
                None => Err("the item is gone".into()),
            }
        }
    }

    /// A metadata PATCH (thumbnail or favorite), then the value read back through AIS, the
    /// legacy fetch for an item, and the viewer's own copy after the reply.
    async fn metadata_patch(
        &mut self,
        id: Uuid,
        is_folder: bool,
        body: Llsd,
        thumbnail: Option<Uuid>,
        favorite: Option<bool>,
    ) -> (bool, String) {
        let reply = match self.patch(id, is_folder, body).await {
            Ok(r) => r,
            Err(e) => return (false, e),
        };
        let mut problems = self.unlisted(&reply, id, is_folder);
        let local = if is_folder {
            self.model
                .categories
                .get(&id)
                .map(|c| (c.thumbnail, c.favorite))
        } else {
            self.model.items.get(&id).map(|i| (i.thumbnail, i.favorite))
        };
        match self.read_metadata(id, is_folder).await {
            Ok((t, f)) => {
                if thumbnail.is_some_and(|w| w != t) {
                    problems.push(format!("the server's thumbnail is {}", short(t)));
                }
                if favorite.is_some_and(|w| w != f) {
                    problems.push(format!("the server's favorite is {f}"));
                }
            }
            Err(e) => problems.push(e),
        }
        match local {
            Some((t, f)) => {
                if thumbnail.is_some_and(|w| w != t) {
                    problems.push(format!("the viewer's thumbnail is {}", short(t)));
                }
                if favorite.is_some_and(|w| w != f) {
                    problems.push(format!("the viewer's favorite is {f}"));
                }
            }
            None => problems.push("the viewer does not know it".into()),
        }
        if is_folder {
            // the legacy listing of its parent (FetchInventoryDescendents2), as ais-meta reads it
            let parent = self.model.categories.get(&id).map(|c| c.parent);
            if let Some(parent) = parent {
                match self.client.fetch_folders(&[parent]).await {
                    Ok(found) => match found.iter().flat_map(|c| &c.folders).find(|f| f.id == id) {
                        Some(f) => {
                            if thumbnail.is_some_and(|w| w != f.thumbnail) {
                                problems.push(format!(
                                    "FetchInventoryDescendents2's thumbnail is {}",
                                    short(f.thumbnail)
                                ));
                            }
                            if favorite.is_some_and(|w| w != f.favorite) {
                                problems.push(format!(
                                    "FetchInventoryDescendents2's favorite is {}",
                                    f.favorite
                                ));
                            }
                        }
                        None => problems.push("FetchInventoryDescendents2: not listed".into()),
                    },
                    Err(e) => problems.push(format!("FetchInventoryDescendents2: {e}")),
                }
            }
        } else {
            match self.client.inventory_item(id).await {
                Ok(Some(i)) => {
                    if thumbnail.is_some_and(|w| w != i.thumbnail) {
                        problems.push(format!(
                            "FetchInventory2's thumbnail is {}",
                            short(i.thumbnail)
                        ));
                    }
                    if favorite.is_some_and(|w| w != i.favorite) {
                        problems.push(format!("FetchInventory2's favorite is {}", i.favorite));
                    }
                }
                other => problems.push(format!("FetchInventory2: {other:?}")),
            }
        }
        (
            problems.is_empty(),
            format!("{} {}", reply.status, problems.join("; ")),
        )
    }

    /// Sale type, price and next-owner mask as AIS and FetchInventory2 read them.
    async fn sale_problems(&self, id: Uuid, sale_type: u8, price: i32, next: u32) -> Vec<String> {
        let mask = perm::COPY | perm::MODIFY | perm::TRANSFER;
        let mut problems = Vec::new();
        match self.server_item(id, Api::Inventory).await {
            Ok(Some(i)) => {
                if i.sale_type != sale_type || i.sale_price != price {
                    problems.push(format!("AIS: sale {} L${}", i.sale_type, i.sale_price));
                }
                if i.perms.next & mask != next & mask {
                    problems.push(format!("AIS: next owner {:#x}", i.perms.next));
                }
            }
            other => problems.push(format!("AIS: {other:?}")),
        }
        match self.client.inventory_item(id).await {
            Ok(Some(i)) => {
                if i.sale_type != sale_type || i.sale_price != price {
                    problems.push(format!(
                        "FetchInventory2: sale {} L${}",
                        i.sale_type, i.sale_price
                    ));
                }
                if i.next_owner_mask & mask != next & mask {
                    problems.push(format!(
                        "FetchInventory2: next owner {:#x}",
                        i.next_owner_mask
                    ));
                }
            }
            other => problems.push(format!("FetchInventory2: {other:?}")),
        }
        problems
    }
}

/// What a Hypergrid visitor did abroad through the other grid's AIS, to read back at home.
#[derive(Default)]
struct HgDone {
    renamed_item: Option<(Uuid, String)>,
    renamed_folder: Option<(Uuid, String)>,
    made_folder: Option<Uuid>,
    thumbnail: Option<(Uuid, Uuid)>,
    favorite: Option<Uuid>,
    removed_item: Option<Uuid>,
    /// The folder a delete was asked for, and whether the region said it was done.
    removed_folder: Option<(Uuid, bool)>,
    /// The folder an Empty-Trash style purge was asked for, its subfolder, and whether it was done.
    purged: Option<(Uuid, Uuid, bool)>,
}

impl Probe {
    /// AIS for a Hypergrid visitor (`ais-hg`): a disposable tree made at home through AIS, then,
    /// on the other grid's region (`--hg-region`), the visitor fetches, renames, makes a folder,
    /// sets a thumbnail and a favorite, removes an item, deletes and purges folders through that
    /// region's AIS; home again, what the region said was done is read back from the home grid.
    /// It measures: a refusal the docs expect (Hypergrid inventory refuses folder deletion) is
    /// told in the note and passes when it is a clean 4xx that leaves the folder in place.
    pub(super) async fn ais_hg(&mut self, on: Online) -> Option<Online> {
        let client = on.client.clone();
        let o = self.opts.clone();
        let Some(address) = o.hg_region.clone() else {
            return Some(on);
        };
        let Some(there) = hg_region_name(&address).map(str::to_owned) else {
            return Some(on);
        };
        let t = Instant::now();
        if !client.ais_available().await.unwrap_or(false) {
            self.emit(
                &client,
                "ais-hg",
                true,
                t,
                "skipped: no InventoryAPIv3 at home (AIS off)".into(),
            );
            return Some(on);
        }
        let Some(mut home) = self.ais_fetch_all(&client, "ais-hg-home-fetch").await else {
            return Some(on);
        };
        home.tag = format!("{:04x}", (Uuid::new_v4().as_u128() & 0xffff) as u16);
        let tag = home.tag.clone();
        let t = Instant::now();
        // a Hypergrid traveller's things go in My Suitcase: the only folder the other grid sees
        // when the home grid runs HGSuitcaseInventoryService (the default)
        let suitcase = home
            .model
            .subfolders(home.root)
            .iter()
            .find(|c| c.kind == folder::SUITCASE)
            .map(|c| c.id);
        let made = async {
            let top = suitcase.unwrap_or(home.root);
            let (test, _, _) = home
                .create_folder(top, &format!("Probe AIS HG {tag}"), folder::NONE)
                .await?;
            let (sub, _, _) = home
                .create_folder(test, "Probe AIS HG rename me", folder::NONE)
                .await?;
            let (gone, _, _) = home
                .create_folder(test, "Probe AIS HG delete me", folder::NONE)
                .await?;
            let (purge, _, _) = home
                .create_folder(test, "Probe AIS HG purge me", folder::NONE)
                .await?;
            let (inner, _, _) = home
                .create_folder(purge, "Probe AIS HG purged", folder::NONE)
                .await?;
            let note_r = home.notecard(test, "Probe AIS HG note R").await?;
            let note_d = home.notecard(test, "Probe AIS HG note D").await?;
            let tex = [home.root, home.library].into_iter().find_map(|top| {
                let (_, items) = subtree(&home.model, top);
                items
                    .iter()
                    .filter_map(|i| home.model.items.get(i))
                    .filter(|i| i.asset_type == asset::TEXTURE && !i.asset_id.is_nil())
                    .min_by_key(|i| i.name.clone())
                    .map(|i| i.asset_id)
            });
            Ok::<_, String>((test, sub, gone, purge, inner, note_r, note_d, tex))
        }
        .await;
        let (test, sub, gone, purge, inner, note_r, note_d, tex) = match made {
            Ok(v) => v,
            Err(e) => {
                self.emit(&client, "ais-hg-home-tree", false, t, e);
                return Some(on);
            }
        };
        self.emit(
            &client,
            "ais-hg-home-tree",
            true,
            t,
            format!(
                "{} in {}",
                short(test),
                if suitcase.is_some() {
                    "My Suitcase"
                } else {
                    "the root (no suitcase yet)"
                }
            ),
        );
        let (root, library) = (home.root, home.library);
        drop(home);

        let middle = glam::Vec3::new(128.0, 128.0, 30.0);
        let mut done = HgDone::default();
        if self
            .teleport_via(
                &client,
                &format!("ais-hg-tp-to-{there}"),
                &address,
                &there,
                middle,
            )
            .await
        {
            tokio::time::sleep(Duration::from_secs(5)).await;
            self.ais_hg_abroad(
                &client,
                (root, suitcase, library, test),
                (sub, gone, purge, inner, note_r, note_d),
                tex,
                &tag,
                &mut done,
            )
            .await;
            let back = format!("{}:{}", o.home_gate(), o.home);
            if !self
                .teleport_via(
                    &client,
                    &format!("ais-hg-tp-home-to-{}", o.home),
                    &back,
                    &o.home,
                    middle,
                )
                .await
            {
                self.stranded = true;
                return Some(on);
            }
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
        let Some(mut run) = self.ais_fetch_all(&client, "ais-hg-home-fetch-after").await else {
            return Some(on);
        };
        run.test = test;
        self.ais_hg_home_after(&mut run, &done).await;
        self.ais_cleanup(&mut run).await;
        Some(on)
    }

    /// The other grid's region, as the visitor: each AIS request told with its status.
    #[allow(clippy::too_many_arguments)]
    async fn ais_hg_abroad(
        &mut self,
        client: &Client,
        (root, suitcase, library, test): (Uuid, Option<Uuid>, Uuid, Uuid),
        (sub, gone, purge, inner, note_r, note_d): (Uuid, Uuid, Uuid, Uuid, Uuid, Uuid),
        tex: Option<Uuid>,
        tag: &str,
        done: &mut HgDone,
    ) {
        let t = Instant::now();
        let ais_there = client.ais_available().await.unwrap_or(false);
        let lib = client
            .has_capability(ais::CAP_LIBRARY)
            .await
            .unwrap_or(false);
        let thumb = client
            .has_capability(ais::CAP_THUMBNAIL)
            .await
            .unwrap_or(false);
        self.emit(
            client,
            "ais-hg-caps",
            ais_there,
            t,
            format!(
                "InventoryAPIv3 {ais_there}, LibraryAPIv3 {lib}, InventoryThumbnailUpload {thumb}"
            ),
        );
        if !ais_there {
            return;
        }
        // the login's root, as the viewer asks for it: AIS and the legacy fetch should agree
        let t = Instant::now();
        let ais_root = client
            .ais_send(&ais::fetch_children(
                &root.to_string(),
                Api::Inventory,
                false,
                0,
            ))
            .await
            .map(|r| r.status);
        let legacy_root = client.fetch_folders(&[root]).await.map(|f| {
            f.iter()
                .find(|c| c.folder_id == root)
                .map(|c| c.folders.len() + c.items.len())
        });
        let ais_ok = matches!(ais_root, Ok(200));
        let legacy_ok = matches!(legacy_root, Ok(Some(_)));
        self.emit(
            client,
            "ais-hg-root-fetch",
            ais_ok == legacy_ok,
            t,
            format!("AIS {ais_root:?}; FetchInventoryDescendents2 entries {legacy_root:?}"),
        );

        // the tree the other grid serves, fetched as the viewer's background fetch would
        let t = Instant::now();
        let top = suitcase.unwrap_or(root);
        let mut model = Model::new();
        let report = client
            .ais_background_fetch(&mut model, top, Some(library))
            .await;
        let (f, i) = subtree(&model, top);
        self.emit(
            client,
            "ais-hg-fetch",
            report.failures.is_empty() && report.repeated.is_empty() && !f.is_empty(),
            t,
            format!(
                "{} from {}: {} requests, {} folders, {} items; failures {:?}; repeated {}; unversioned {}",
                if suitcase.is_some() { "My Suitcase" } else { "the root" },
                short(top),
                report.requests,
                f.len(),
                i.len(),
                &report.failures[..report.failures.len().min(3)],
                report.repeated.len(),
                report.unversioned.len()
            ),
        );
        let mut run = Run {
            client: client.clone(),
            model,
            root,
            library,
            cof: Uuid::nil(),
            trash: Uuid::nil(),
            lost: Uuid::nil(),
            notecards: Uuid::nil(),
            test,
            tag: tag.to_owned(),
            made: Made::default(),
        };
        let t = Instant::now();
        let seen: Vec<&str> = [
            (test, "the test folder"),
            (sub, "rename me"),
            (gone, "delete me"),
            (purge, "purge me"),
        ]
        .iter()
        .filter(|(id, _)| !run.model.categories.contains_key(id))
        .map(|(_, n)| *n)
        .collect();
        let items_missing = [note_r, note_d]
            .iter()
            .filter(|i| !run.model.items.contains_key(i))
            .count();
        self.emit(
            client,
            "ais-hg-tree-visible",
            seen.is_empty() && items_missing == 0,
            t,
            format!("folders not seen: {seen:?}; items not seen: {items_missing}"),
        );

        // an item renamed
        let t = Instant::now();
        let new = format!("Probe AIS HG renamed {tag}");
        let (ok, note) = match run
            .patch(note_r, false, llsd_map! { "name" => new.clone() })
            .await
        {
            Err(e) => (false, e),
            Ok(reply) => match run.server_item(note_r, Api::Inventory).await {
                Ok(Some(i)) if i.name == new => (true, format!("{}", reply.status)),
                other => (false, format!("{} then FetchItem {other:?}", reply.status)),
            },
        };
        if ok {
            done.renamed_item = Some((note_r, new));
        }
        self.emit(client, "ais-hg-rename-item", ok, t, note);

        // a folder renamed
        let t = Instant::now();
        let new = format!("Probe AIS HG folder renamed {tag}");
        let (ok, note) = run.rename_folder(sub, &new).await;
        if ok {
            done.renamed_folder = Some((sub, new));
        }
        self.emit(client, "ais-hg-rename-folder", ok, t, note);

        // a folder made
        let t = Instant::now();
        match run
            .create_folder(test, "Probe AIS HG made abroad", folder::NONE)
            .await
        {
            Ok((id, reply, _)) => {
                let problems = run.verify(&[test]).await;
                if problems.is_empty() {
                    done.made_folder = Some(id);
                }
                self.emit(
                    client,
                    "ais-hg-create-folder",
                    problems.is_empty(),
                    t,
                    format!("{} {}", reply.status, problems.join("; ")),
                );
                // the folder just made, renamed straight away (a viewer's "New Folder", then a name)
                let t = Instant::now();
                let (ok, note) = run
                    .rename_folder(id, &format!("Probe AIS HG made abroad {tag}"))
                    .await;
                self.emit(client, "ais-hg-rename-made-abroad", ok, t, note);
            }
            Err(e) => self.emit(client, "ais-hg-create-folder", false, t, e),
        }

        // a thumbnail and a favorite
        let t = Instant::now();
        match tex {
            Some(tex) => {
                let body = llsd_map! { "thumbnail" => llsd_map! { "asset_id" => tex.to_string() } };
                let (ok, note) = run
                    .metadata_patch(note_r, false, body, Some(tex), None)
                    .await;
                if ok {
                    done.thumbnail = Some((note_r, tex));
                }
                self.emit(client, "ais-hg-thumbnail-item", ok, t, note);
            }
            None => self.emit(
                client,
                "ais-hg-thumbnail-item",
                true,
                t,
                "skipped: no texture in the inventory or the library".into(),
            ),
        }
        let t = Instant::now();
        let body = llsd_map! { "favorite" => llsd_map! { "toggled" => true } };
        let (ok, note) = run.metadata_patch(sub, true, body, None, Some(true)).await;
        if ok {
            done.favorite = Some(sub);
        }
        self.emit(client, "ais-hg-favorite-folder", ok, t, note);

        // an item removed for good
        let t = Instant::now();
        let (ok, note) = match run.send(&ais::remove_item(note_d)).await {
            Err(e) => (false, e),
            Ok((reply, _)) if reply.ok() => match run.server_item(note_d, Api::Inventory).await {
                Ok(None) => (true, format!("{}", reply.status)),
                other => (
                    false,
                    format!("{} but FetchItem afterwards: {other:?}", reply.status),
                ),
            },
            Ok((reply, _)) => (false, reply_note(&reply)),
        };
        if ok {
            done.removed_item = Some(note_d);
        }
        self.emit(client, "ais-hg-remove-item", ok, t, note);

        // a folder deleted, and a folder's contents purged: the Hypergrid inventory services
        // refuse folder deletion, so a clean refusal that leaves the folder is what the docs say
        for (what, req, folder_id, kept) in [
            (
                "ais-hg-remove-folder",
                ais::remove_category(gone),
                gone,
                gone,
            ),
            (
                "ais-hg-purge-folder",
                ais::purge_descendents(purge),
                purge,
                inner,
            ),
        ] {
            let t = Instant::now();
            let (ok, note, did) = match run.send(&req).await {
                Err(e) => (false, e, false),
                Ok((reply, _)) => {
                    let still = run
                        .server_folder(kept, Api::Inventory)
                        .await
                        .map(|f| f.is_some());
                    match (reply.ok(), still) {
                        (true, Ok(false)) => (true, format!("{} done", reply.status), true),
                        (true, Ok(true)) => (
                            false,
                            format!(
                                "{} said done, but {} is still there",
                                reply.status,
                                short(kept)
                            ),
                            false,
                        ),
                        (false, Ok(true)) if (400..500).contains(&reply.status) => (
                            true,
                            format!("refused as documented: {}", reply_note(&reply)),
                            false,
                        ),
                        (_, still) => (
                            false,
                            format!("{}; still there: {still:?}", reply_note(&reply)),
                            false,
                        ),
                    }
                }
            };
            if what == "ais-hg-remove-folder" {
                done.removed_folder = Some((folder_id, did));
            } else {
                done.purged = Some((folder_id, inner, did));
            }
            self.emit(client, what, ok, t, note);
        }

        // the outfit and the library, read
        let t = Instant::now();
        let mut m = Model::new();
        match client.ais_apply(&mut m, &ais::fetch_cof()).await {
            Ok((reply, _)) => {
                let links = m.items.values().filter(|i| i.is_link()).count();
                self.emit(
                    client,
                    "ais-hg-fetch-cof",
                    reply.ok() && links > 0,
                    t,
                    format!("{} {links} links", reply.status),
                )
            }
            Err(e) => self.emit(client, "ais-hg-fetch-cof", false, t, e.to_string()),
        }
        if lib && !run.library.is_nil() {
            let t = Instant::now();
            let lib_root = run.library;
            match run.server_folder(lib_root, Api::Library).await {
                Ok(Some((_, listing, _))) => self.emit(
                    client,
                    "ais-hg-fetch-library",
                    !listing.is_empty(),
                    t,
                    format!("{} entries", listing.len()),
                ),
                other => self.emit(
                    client,
                    "ais-hg-fetch-library",
                    false,
                    t,
                    format!("{:?}", other.map(|f| f.is_some())),
                ),
            }
        }
    }

    /// Home again: what the other grid's region said it did is what the home grid has.
    async fn ais_hg_home_after(&mut self, run: &mut Run, done: &HgDone) {
        let client = run.client.clone();
        let t = Instant::now();
        let mut problems = Vec::new();
        let mut checked = 0;
        if let Some((id, name)) = &done.renamed_item {
            checked += 1;
            match run.server_item(*id, Api::Inventory).await {
                Ok(Some(i)) if &i.name == name => {}
                other => problems.push(format!(
                    "renamed item: {:?}",
                    other.map(|i| i.map(|i| i.name))
                )),
            }
        }
        if let Some((id, name)) = &done.renamed_folder {
            checked += 1;
            match run.server_folder(*id, Api::Inventory).await {
                Ok(Some((c, _, _))) if &c.name == name => {
                    if done.favorite == Some(*id) && !c.favorite {
                        problems.push("the favorite set abroad is not set at home".into());
                    }
                }
                other => problems.push(format!(
                    "renamed folder: {:?}",
                    other.map(|f| f.map(|f| f.0.name))
                )),
            }
        }
        if let Some(id) = done.made_folder {
            checked += 1;
            if !matches!(run.server_folder(id, Api::Inventory).await, Ok(Some(_))) {
                problems.push("the folder made abroad is not at home".into());
            }
        }
        if let Some((id, tex)) = done.thumbnail {
            checked += 1;
            match run.read_metadata(id, false).await {
                Ok((th, _)) if th == tex => {}
                other => problems.push(format!("thumbnail at home: {other:?}")),
            }
        }
        if let Some(id) = done.removed_item {
            checked += 1;
            if !matches!(run.server_item(id, Api::Inventory).await, Ok(None)) {
                problems.push("the item removed abroad is still at home".into());
            }
        }
        if let Some((id, did)) = done.removed_folder {
            checked += 1;
            let there = matches!(run.server_folder(id, Api::Inventory).await, Ok(Some(_)));
            if there == did {
                problems.push(format!(
                    "folder delete: the region said done {did}, at home present {there}"
                ));
            }
        }
        if let Some((_, inner, did)) = done.purged {
            checked += 1;
            let there = matches!(run.server_folder(inner, Api::Inventory).await, Ok(Some(_)));
            if there == did {
                problems.push(format!(
                    "purge: the region said done {did}, at home the subfolder present {there}"
                ));
            }
        }
        self.emit(
            &client,
            "ais-hg-home-agrees",
            problems.is_empty(),
            t,
            format!("{checked} changes read back; {}", problems.join("; ")),
        );
    }
}

/// Whether the ais scenario ends with a region restart: only with RemoteAdmin, and only for a
/// single bot. With several bots each one would restart the region the others are working in.
fn restarts_after_ais(admin: bool, bots: u32) -> bool {
    admin && bots == 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn several_bots_relog_instead_of_restarting_the_region() {
        assert!(restarts_after_ais(true, 1));
        assert!(!restarts_after_ais(true, 16));
        assert!(!restarts_after_ais(false, 1));
    }

    #[test]
    fn the_small_thumbnail_says_32_px() {
        let d = small_j2k();
        let at = d.windows(2).position(|w| w == [0xff, 0x51]).expect("SIZ");
        assert_eq!(&d[at + 6..at + 10], &32u32.to_be_bytes());
        assert_eq!(&d[at + 10..at + 14], &32u32.to_be_bytes());
        assert_eq!(d.len(), THUMBNAIL.len());
    }

    #[test]
    fn a_copy_is_compared_as_paths() {
        let mut m = Model::new();
        let id = Uuid::from_u128;
        let cat = |n: u128, p: u128, name: &str| Category {
            id: id(n),
            parent: id(p),
            name: name.into(),
            ..Category::default()
        };
        m.categories.insert(id(1), cat(1, 0, "Top"));
        m.categories.insert(id(2), cat(2, 1, "Sub"));
        m.items.insert(
            id(10),
            Item {
                id: id(10),
                parent: id(2),
                name: "Shirt".into(),
                ..Item::default()
            },
        );
        let p = tree_paths(&m, id(1));
        assert_eq!(
            p.into_iter().collect::<Vec<_>>(),
            vec!["Sub/".to_owned(), "Sub/Shirt".to_owned()]
        );
    }

    #[test]
    fn links_are_judged_by_target_name_and_type() {
        let mut m = Model::new();
        let id = Uuid::from_u128;
        m.items.insert(
            id(20),
            Item {
                id: id(20),
                parent: id(1),
                asset_type: asset::LINK,
                asset_id: id(10),
                ..Item::default()
            },
        );
        m.items.insert(
            id(10),
            Item {
                id: id(10),
                parent: id(5),
                name: "Shirt".into(),
                ..Item::default()
            },
        );
        assert!(link_problems(&m, id(1), &[(id(10), "Shirt".into(), false)]).is_empty());
        assert_eq!(
            link_problems(&m, id(1), &[(id(10), "Pants".into(), false)]).len(),
            1
        );
        assert_eq!(
            link_problems(&m, id(1), &[(id(11), "Hat".into(), false)]),
            vec!["no link to 'Hat'".to_owned()]
        );
    }
}
