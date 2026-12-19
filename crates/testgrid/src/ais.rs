//! A small AIS v3 (`InventoryAPIv3`) over the bot's inventory, shaped as Tranquillity's: fetches
//! of an item and of a folder's children to a depth, folder creation and links (POST), renames
//! and metadata (PATCH), removal and purge (DELETE), and `tid` receipts (a repeat answers the same
//! bytes, the same tid with another request 409). Every change bumps the version of the folders it
//! touched and lists them in `_updated_category_versions`, as the viewer needs. Granted only when
//! [`crate::GridConfig::ais`] is set.

use crate::State;
use crate::http::Response;
use crate::inventory::{Folder, Item};
use ferro_llsd::{Llsd, Map, from_xml, to_xml};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

/// What AIS keeps besides the inventory itself.
#[derive(Debug, Default)]
pub struct AisState {
    /// Folder versions; a folder not here is at 1.
    versions: HashMap<Uuid, i32>,
    /// Thumbnail and favorite, by item or folder.
    meta: HashMap<Uuid, (Uuid, bool)>,
    /// Receipts: (owner, tid) to (the complete request, the reply).
    receipts: HashMap<(Uuid, Uuid), (String, u16, Vec<u8>)>,
}

impl AisState {
    fn version(&self, id: Uuid) -> i32 {
        self.versions.get(&id).copied().unwrap_or(1)
    }

    fn bump(&mut self, id: Uuid) {
        *self.versions.entry(id).or_insert(1) += 1;
    }
}

/// Types a viewer never moves, deletes or retypes (the root, Trash, the COF...).
fn protected(kind: i32) -> bool {
    !matches!(kind, -1 | 26..=45 | 47 | 53..=55)
}

const MAX_DEPTH: i32 = 50;

fn error(status: u16, message: &str) -> Response {
    let mut m = Map::new();
    m.insert("error_code".into(), (status as i32).into());
    m.insert("message".into(), message.into());
    Response::new(status, "application/llsd+xml", to_xml(&Llsd::Map(m)))
}

fn reply(v: Llsd) -> Response {
    Response::new(200, "application/llsd+xml", to_xml(&v))
}

/// One request to the cap: `rest` is the path after the cap's own, with its query.
pub fn handle(state: &mut State, owner: Uuid, method: &str, rest: &str, body: &[u8]) -> Response {
    let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
    let mut tid = None;
    let mut depth = 0;
    let mut children = None;
    for kv in query.split('&') {
        match kv.split_once('=') {
            Some(("tid", v)) => tid = Uuid::parse_str(v.split(',').next().unwrap_or("")).ok(),
            Some(("depth", v)) => depth = v.parse().unwrap_or(0),
            Some(("children", v)) => {
                children = Some(
                    v.split(',')
                        .filter_map(|id| Uuid::parse_str(id).ok())
                        .collect::<HashSet<_>>(),
                );
            }
            _ => {}
        }
    }
    let parts: Vec<&str> = path.trim_matches('/').split('/').collect();
    let mutation = method != "GET";
    if mutation && let Some(tid) = tid {
        let key = (owner, tid);
        let request = format!("{method} {rest} {}", String::from_utf8_lossy(body));
        if let Some((seen, status, bytes)) = state.ais.receipts.get(&key) {
            if *seen != request {
                return error(409, "transaction already used");
            }
            return Response::new(*status, "application/llsd+xml", bytes.clone());
        }
        let resp = dispatch(state, owner, method, &parts, depth, body, children.as_ref());
        state
            .ais
            .receipts
            .insert(key, (request, resp.status, resp.body.clone()));
        return resp;
    }
    dispatch(state, owner, method, &parts, depth, body, children.as_ref())
}

fn dispatch(
    state: &mut State,
    owner: Uuid,
    method: &str,
    parts: &[&str],
    depth: i32,
    body: &[u8],
    children: Option<&HashSet<Uuid>>,
) -> Response {
    let id = |s: &str| Uuid::parse_str(s).ok();
    match (method, parts) {
        ("GET", ["item", i]) => match id(i).and_then(|i| find_item(state, i)) {
            Some(item) => reply(item_llsd(state, &item, owner)),
            None => error(404, "no such item"),
        },
        ("GET", ["category", c, "children"]) => match id(c).and_then(|c| find_folder(state, c)) {
            Some(f) => reply(category_llsd_subset(
                state,
                &f,
                owner,
                depth.clamp(0, MAX_DEPTH),
                children,
            )),
            None => error(404, "no such category"),
        },
        ("POST", ["category", c]) => match id(c).and_then(|c| find_folder(state, c)) {
            Some(f) => create(state, owner, &f, body),
            None => error(404, "no such category"),
        },
        ("PATCH", ["item", i]) => match id(i) {
            Some(i) => update_item(state, owner, i, body),
            None => error(404, "no such item"),
        },
        ("PATCH", ["category", c]) => match id(c) {
            Some(c) => update_category(state, owner, c, body),
            None => error(404, "no such category"),
        },
        ("DELETE", ["item", i]) => match id(i).and_then(|i| find_item(state, i)) {
            Some(item) => {
                state.inventory.items.retain(|x| x.id != item.id);
                state.ais.bump(item.parent);
                let mut m = Map::new();
                m.insert("_removed_items".into(), Llsd::Array(vec![item.id.into()]));
                versions(state, &mut m, &[item.parent]);
                reply(Llsd::Map(m))
            }
            None => error(404, "no such item"),
        },
        ("DELETE", ["category", c]) => match id(c).and_then(|c| find_folder(state, c)) {
            Some(f) if protected(f.kind) => error(403, "a protected folder"),
            Some(f) => {
                let (folders, items) = subtree(state, f.id);
                remove(state, &folders, &items);
                state.ais.bump(f.parent);
                let mut m = Map::new();
                m.insert("_categories_removed".into(), Llsd::Array(vec![f.id.into()]));
                versions(state, &mut m, &[f.parent]);
                reply(Llsd::Map(m))
            }
            None => error(404, "no such category"),
        },
        ("DELETE", ["category", c, "children"]) => {
            match id(c).and_then(|c| find_folder(state, c)) {
                Some(f) => {
                    let subfolders: Vec<Uuid> = state
                        .inventory
                        .folders
                        .iter()
                        .filter(|x| x.parent == f.id)
                        .map(|x| x.id)
                        .collect();
                    let direct: Vec<Uuid> = state
                        .inventory
                        .items
                        .iter()
                        .filter(|x| x.parent == f.id)
                        .map(|x| x.id)
                        .collect();
                    let mut folders = Vec::new();
                    let mut items = direct.clone();
                    for s in &subfolders {
                        let (fs, is) = subtree(state, *s);
                        folders.extend(fs);
                        items.extend(is);
                    }
                    remove(state, &folders, &items);
                    state.ais.bump(f.id);
                    let mut m = Map::new();
                    m.insert(
                        "_categories_removed".into(),
                        Llsd::Array(subfolders.into_iter().map(Llsd::from).collect()),
                    );
                    m.insert(
                        "_removed_items".into(),
                        Llsd::Array(direct.into_iter().map(Llsd::from).collect()),
                    );
                    versions(state, &mut m, &[f.id]);
                    reply(Llsd::Map(m))
                }
                None => error(404, "no such category"),
            }
        }
        (_, [_, ..]) => error(405, "not here"),
        _ => error(404, "no route"),
    }
}

fn find_item(state: &State, id: Uuid) -> Option<Item> {
    state.inventory.items.iter().find(|i| i.id == id).cloned()
}

fn find_folder(state: &State, id: Uuid) -> Option<Folder> {
    state.inventory.folders.iter().find(|f| f.id == id).cloned()
}

/// A folder and everything under it: (folders, items).
fn subtree(state: &State, top: Uuid) -> (Vec<Uuid>, Vec<Uuid>) {
    let mut folders = vec![top];
    let mut i = 0;
    while i < folders.len() {
        let f = folders[i];
        folders.extend(
            state
                .inventory
                .folders
                .iter()
                .filter(|x| x.parent == f)
                .map(|x| x.id),
        );
        i += 1;
    }
    let items = state
        .inventory
        .items
        .iter()
        .filter(|x| folders.contains(&x.parent))
        .map(|x| x.id)
        .collect();
    (folders, items)
}

fn remove(state: &mut State, folders: &[Uuid], items: &[Uuid]) {
    state.inventory.folders.retain(|f| !folders.contains(&f.id));
    state.inventory.items.retain(|i| !items.contains(&i.id));
}

fn versions(state: &State, m: &mut Map, folders: &[Uuid]) {
    let mut v = Map::new();
    for f in folders {
        v.insert(f.to_string(), state.ais.version(*f).into());
    }
    m.insert("_updated_category_versions".into(), Llsd::Map(v));
}

fn meta(state: &State, m: &mut Map, id: Uuid) {
    let (thumb, fav) = state.ais.meta.get(&id).copied().unwrap_or_default();
    let mut t = Map::new();
    t.insert("asset_id".into(), thumb.into());
    m.insert("thumbnail".into(), Llsd::Map(t));
    let mut f = Map::new();
    f.insert("toggled".into(), fav.into());
    m.insert("favorite".into(), Llsd::Map(f));
}

fn item_llsd(state: &State, i: &Item, owner: Uuid) -> Llsd {
    let mut m = Map::new();
    m.insert("item_id".into(), i.id.into());
    m.insert("parent_id".into(), i.parent.into());
    m.insert("name".into(), i.name.clone().into());
    m.insert("desc".into(), "".into());
    m.insert("type".into(), i.asset_type.into());
    m.insert("inv_type".into(), i.inv_type.into());
    m.insert("flags".into(), (i.flags as i32).into());
    m.insert("created_at".into(), (i.created_at as i32).into());
    if i.asset_type == 24 || i.asset_type == 25 {
        m.insert("linked_id".into(), i.asset_id.into());
    } else {
        m.insert("asset_id".into(), i.asset_id.into());
        let mut p = Map::new();
        p.insert("owner_id".into(), owner.into());
        p.insert("base_mask".into(), Llsd::Integer(0x7fff_ffff));
        p.insert("owner_mask".into(), Llsd::Integer(0x7fff_ffff));
        m.insert("permissions".into(), Llsd::Map(p));
        let mut s = Map::new();
        s.insert("sale_type".into(), 0.into());
        s.insert("sale_price".into(), 0.into());
        m.insert("sale_info".into(), Llsd::Map(s));
    }
    meta(state, &mut m, i.id);
    Llsd::Map(m)
}

fn category_llsd_subset(
    state: &State,
    folder: &Folder,
    owner: Uuid,
    depth: i32,
    children: Option<&HashSet<Uuid>>,
) -> Llsd {
    let mut value = category_llsd(state, folder, owner, depth);
    if let Some(children) = children
        && let Llsd::Map(root) = &mut value
        && let Some(Llsd::Map(children_map)) = root.get_mut("children")
    {
        children_map.retain(|id, _| Uuid::parse_str(id).is_ok_and(|id| children.contains(&id)));
    }
    value
}

/// A folder; with its contents (all three collections, as the viewer needs to count them) when
/// `depth` is at least 0, its subfolders' contents down to `depth`.
fn category_llsd(state: &State, f: &Folder, owner: Uuid, depth: i32) -> Llsd {
    let mut m = Map::new();
    m.insert("category_id".into(), f.id.into());
    m.insert("parent_id".into(), f.parent.into());
    m.insert("name".into(), f.name.clone().into());
    m.insert("type_default".into(), f.kind.into());
    m.insert("agent_id".into(), owner.into());
    meta(state, &mut m, f.id);
    if depth < 0 {
        return Llsd::Map(m);
    }
    m.insert("version".into(), state.ais.version(f.id).into());
    let mut cats = Map::new();
    for c in state.inventory.folders.iter().filter(|c| c.parent == f.id) {
        cats.insert(c.id.to_string(), category_llsd(state, c, owner, depth - 1));
    }
    let mut items = Map::new();
    let mut links = Map::new();
    for i in state.inventory.items.iter().filter(|i| i.parent == f.id) {
        let v = item_llsd(state, i, owner);
        if i.asset_type == 24 || i.asset_type == 25 {
            links.insert(i.id.to_string(), v);
        } else {
            items.insert(i.id.to_string(), v);
        }
    }
    let mut e = Map::new();
    e.insert("categories".into(), Llsd::Map(cats));
    e.insert("items".into(), Llsd::Map(items));
    e.insert("links".into(), Llsd::Map(links));
    m.insert("_embedded".into(), Llsd::Map(e));
    Llsd::Map(m)
}

fn create(state: &mut State, owner: Uuid, parent: &Folder, body: &[u8]) -> Response {
    let Ok(v) = from_xml(body) else {
        return error(400, "malformed LLSD body");
    };
    if !v["items"].as_array().is_empty() {
        return error(501, "creating items is not implemented");
    }
    let mut created_cats = Vec::new();
    let mut created_items = Vec::new();
    for c in v["categories"].as_array() {
        let f = Folder {
            id: Uuid::new_v4(),
            parent: parent.id,
            name: c["name"].as_str().to_owned(),
            kind: if c.has("type_default") {
                c["type_default"].as_i32()
            } else {
                -1
            },
        };
        created_cats.push(f.clone());
        state.inventory.folders.push(f);
    }
    for l in v["links"].as_array() {
        let i = Item {
            id: Uuid::new_v4(),
            parent: parent.id,
            name: l["name"].as_str().to_owned(),
            asset_type: l["type"].as_i32(),
            inv_type: l["inv_type"].as_i32(),
            asset_id: l["linked_id"].as_uuid(),
            ..Item::default()
        };
        created_items.push(i.clone());
        state.inventory.items.push(i);
    }
    state.ais.bump(parent.id);
    let mut cats = Map::new();
    for f in &created_cats {
        cats.insert(f.id.to_string(), category_llsd(state, f, owner, 0));
    }
    let mut links = Map::new();
    for i in &created_items {
        links.insert(i.id.to_string(), item_llsd(state, i, owner));
    }
    let mut e = Map::new();
    e.insert("categories".into(), Llsd::Map(cats));
    e.insert("links".into(), Llsd::Map(links));
    let mut m = Map::new();
    m.insert("_embedded".into(), Llsd::Map(e));
    m.insert(
        "_created_categories".into(),
        Llsd::Array(created_cats.iter().map(|f| f.id.into()).collect()),
    );
    m.insert(
        "_created_items".into(),
        Llsd::Array(created_items.iter().map(|i| i.id.into()).collect()),
    );
    let mut touched = vec![parent.id];
    touched.extend(created_cats.iter().map(|f| f.id));
    versions(state, &mut m, &touched);
    reply(Llsd::Map(m))
}

/// The viewer's thumbnail and favorite: absent keeps, undefined clears.
fn apply_meta(state: &mut State, id: Uuid, v: &Llsd) -> bool {
    let (mut thumb, mut fav) = state.ais.meta.get(&id).copied().unwrap_or_default();
    let mut changed = false;
    if v.has("thumbnail") {
        thumb = v["thumbnail"]["asset_id"].as_uuid();
        changed = true;
    }
    if v.has("favorite") {
        fav = v["favorite"]["toggled"].as_bool();
        changed = true;
    }
    if changed {
        state.ais.meta.insert(id, (thumb, fav));
    }
    changed
}

fn update_item(state: &mut State, owner: Uuid, id: Uuid, body: &[u8]) -> Response {
    let Ok(v) = from_xml(body) else {
        return error(400, "malformed LLSD body");
    };
    let Some(pos) = state.inventory.items.iter().position(|i| i.id == id) else {
        return error(404, "no such item");
    };
    if v.has("name") {
        state.inventory.items[pos].name = v["name"].as_str().to_owned();
    }
    apply_meta(state, id, &v);
    let item = state.inventory.items[pos].clone();
    state.ais.bump(item.parent);
    let Llsd::Map(mut m) = item_llsd(state, &item, owner) else {
        unreachable!()
    };
    versions(state, &mut m, &[item.parent]);
    reply(Llsd::Map(m))
}

fn update_category(state: &mut State, owner: Uuid, id: Uuid, body: &[u8]) -> Response {
    let Ok(v) = from_xml(body) else {
        return error(400, "malformed LLSD body");
    };
    let Some(pos) = state.inventory.folders.iter().position(|f| f.id == id) else {
        return error(404, "no such category");
    };
    let kind = state.inventory.folders[pos].kind;
    let new_kind = if v.has("type") {
        Some(v["type"].as_i32())
    } else {
        None
    };
    if protected(kind) && (v.has("name") || new_kind.is_some_and(|k| k != kind)) {
        return error(403, "a protected folder");
    }
    if new_kind.is_some_and(protected) {
        return error(400, "not a type a folder can take");
    }
    if v.has("name") {
        state.inventory.folders[pos].name = v["name"].as_str().to_owned();
    }
    if let Some(k) = new_kind {
        state.inventory.folders[pos].kind = k;
    }
    apply_meta(state, id, &v);
    let f = state.inventory.folders[pos].clone();
    state.ais.bump(f.id);
    state.ais.bump(f.parent);
    let Llsd::Map(mut m) = category_llsd(state, &f, owner, -1) else {
        unreachable!()
    };
    versions(state, &mut m, &[f.id, f.parent]);
    reply(Llsd::Map(m))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_viewers_unprotected_types_are_the_only_ones_a_folder_can_take() {
        for kind in [-1, 26, 45, 47, 53, 55] {
            assert!(!protected(kind), "{kind}");
        }
        for kind in [0, 7, 8, 14, 16, 46, 48] {
            assert!(protected(kind), "{kind}");
        }
    }
}
