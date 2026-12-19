//! AIS v3, the HTTP inventory API (`InventoryAPIv3`, `LibraryAPIv3`): the requests shaped as the
//! Second Life viewer shapes them, and its reading of the replies into a local inventory model with
//! folder versions, so that a test sees what a viewer would show.
//!
//! The requests follow `indra/newview/llaisapi.cpp` (`AISAPI::*`: routes, `tid`, depth, the
//! `Destination` header of a library COPY) and the bodies their callers build:
//! `LLInventoryItem::asLLSD` / `LLInventoryCategory::asLLSD` and `asAISCreateCatLLSD`
//! (`indra/llinventory/llinventory.cpp`), `link_inventory_array` and `update_inventory_item`
//! (`llviewerinventory.cpp`), `LLAppearanceMgr::updateCOF` (`llappearancemgr.cpp`).
//!
//! [`Model::apply`] is `AISUpdate` (`llaisapi.cpp`): `parseMeta`, `parseContent`, the `_embedded`
//! walk with its depth, the descendent-count rule, and `doUpdate`'s version accounting
//! (`LLInventoryModel::accountForUpdate`). The objects are read as `LLInventoryItem::fromLLSD` and
//! `LLInventoryCategory::fromLLSD` read them: each parse clears the thumbnail and the favorite (and
//! an item's permission ids) before reading the keys present.

use ferro_llsd::{Llsd, Map};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use uuid::Uuid;

pub const CAP_INVENTORY: &str = "InventoryAPIv3";
pub const CAP_LIBRARY: &str = "LibraryAPIv3";
pub const CAP_THUMBNAIL: &str = "InventoryThumbnailUpload";
/// `MAX_FOLDER_DEPTH_REQUEST` (llaisapi.cpp).
pub const MAX_FOLDER_DEPTH_REQUEST: i32 = 50;
/// `LLViewerInventoryCategory::VERSION_UNKNOWN`, and `DESCENDENT_COUNT_UNKNOWN`.
pub const VERSION_UNKNOWN: i32 = -1;
pub const DESCENDENT_COUNT_UNKNOWN: i32 = -1;
/// `BatchSizeAIS3`'s default (llinventorymodelbackgroundfetch.cpp).
pub const BATCH_SIZE_AIS3: usize = 20;

/// LLAssetType values the AIS code needs.
pub mod asset {
    pub const TEXTURE: i32 = 0;
    pub const CLOTHING: i32 = 5;
    pub const OBJECT: i32 = 6;
    pub const NOTECARD: i32 = 7;
    pub const CATEGORY: i32 = 8;
    pub const BODYPART: i32 = 13;
    pub const GESTURE: i32 = 21;
    pub const LINK: i32 = 24;
    pub const LINK_FOLDER: i32 = 25;
}

/// LLFolderType values the AIS code needs.
pub mod folder {
    pub const NONE: i32 = -1;
    pub const NOTECARD: i32 = 7;
    pub const ROOT: i32 = 8;
    pub const TRASH: i32 = 14;
    pub const LOST_AND_FOUND: i32 = 16;
    pub const CURRENT_OUTFIT: i32 = 46;
    pub const OUTFIT: i32 = 47;
    pub const MY_OUTFITS: i32 = 48;
    /// OpenSim's Hypergrid suitcase ("My Suitcase"), not a viewer type.
    pub const SUITCASE: i32 = 100;
}

/// LLInventoryType values.
pub mod inv {
    pub const CATEGORY: i32 = 8;
    pub const WEARABLE: i32 = 18;
}

/// Permission bits (llpermissionsflags.h).
pub mod perm {
    pub const TRANSFER: u32 = 1 << 13;
    pub const MODIFY: u32 = 1 << 14;
    pub const COPY: u32 = 1 << 15;
    pub const MOVE: u32 = 1 << 19;
    /// `PERM_ITEM_UNRESTRICTED`
    pub const ITEM_UNRESTRICTED: u32 = MODIFY | COPY | TRANSFER;
}

/// `LLAssetType::lookup`'s short names (llassettype.cpp).
const ASSET_NAMES: &[(i32, &str)] = &[
    (0, "texture"),
    (1, "sound"),
    (2, "callcard"),
    (3, "landmark"),
    (4, "script"),
    (5, "clothing"),
    (6, "object"),
    (7, "notecard"),
    (8, "category"),
    (10, "lsltext"),
    (11, "lslbyte"),
    (12, "txtr_tga"),
    (13, "bodypart"),
    (17, "snd_wav"),
    (18, "img_tga"),
    (19, "jpeg"),
    (20, "animatn"),
    (21, "gesture"),
    (22, "simstate"),
    (24, "link"),
    (25, "link_f"),
    (40, "widget"),
    (45, "person"),
    (49, "mesh"),
    (56, "settings"),
    (57, "material"),
    (58, "gltf"),
    (59, "glbin"),
];

/// `LLInventoryType::lookup`'s names (llinventorytype.cpp).
const INV_NAMES: &[(i32, &str)] = &[
    (0, "texture"),
    (1, "sound"),
    (2, "callcard"),
    (3, "landmark"),
    (6, "object"),
    (7, "notecard"),
    (8, "category"),
    (9, "root"),
    (10, "script"),
    (15, "snapshot"),
    (17, "attach"),
    (18, "wearable"),
    (19, "animation"),
    (20, "gesture"),
    (22, "mesh"),
    (23, "widget"),
    (24, "person"),
    (25, "settings"),
    (26, "material"),
    (27, "gltf"),
    (28, "glbin"),
];

/// `LLSaleInfo`'s names, by sale type (FS_NOT, FS_ORIGINAL, FS_COPY, FS_CONTENTS).
const SALE_NAMES: [&str; 4] = ["not", "orig", "copy", "cntn"];

pub fn asset_type_name(t: i32) -> Option<&'static str> {
    ASSET_NAMES.iter().find(|(n, _)| *n == t).map(|(_, s)| *s)
}

fn asset_type_of(name: &str) -> i32 {
    ASSET_NAMES
        .iter()
        .find(|(_, s)| *s == name)
        .map_or(-1, |(n, _)| *n)
}

fn inv_type_name(t: i32) -> Option<&'static str> {
    INV_NAMES.iter().find(|(n, _)| *n == t).map(|(_, s)| *s)
}

fn inv_type_of(name: &str) -> i32 {
    INV_NAMES
        .iter()
        .find(|(_, s)| *s == name)
        .map_or(-1, |(n, _)| *n)
}

/// `LLFolderType::lookupIsProtectedType`: an allow-list of the unprotected types, anything else
/// (and anything the viewer's table lacks) protected (llfoldertype.cpp).
pub fn is_protected_folder_type(t: i32) -> bool {
    !(t == folder::NONE
        || (26..=45).contains(&t)
        || t == folder::OUTFIT
        || t == 53
        || t == 54
        || t == 55)
}

// ---------------------------------------------------------------------------------------------
// Objects
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Perms {
    pub creator: Uuid,
    pub owner: Uuid,
    pub last_owner: Uuid,
    pub group: Uuid,
    pub is_owner_group: bool,
    pub base: u32,
    pub owner_mask: u32,
    pub group_mask: u32,
    pub everyone: u32,
    pub next: u32,
}

const PERM_ALL: u32 = 0x7fff_ffff;

impl Default for Perms {
    fn default() -> Self {
        Self {
            creator: Uuid::nil(),
            owner: Uuid::nil(),
            last_owner: Uuid::nil(),
            group: Uuid::nil(),
            is_owner_group: false,
            base: PERM_ALL,
            owner_mask: PERM_ALL,
            group_mask: PERM_ALL,
            everyone: PERM_ALL,
            next: PERM_ALL,
        }
    }
}

impl Perms {
    /// A link has no permissions of its own; its target's permissions apply.
    pub fn none() -> Self {
        Self {
            base: 0,
            owner_mask: 0,
            group_mask: 0,
            everyone: 0,
            next: 0,
            ..Self::default()
        }
    }

    /// `ll_fill_sd_from_permissions` (llpermissions.cpp).
    pub fn to_llsd(&self) -> Llsd {
        let mut m = Map::new();
        m.insert("creator_id".into(), self.creator.into());
        m.insert("owner_id".into(), self.owner.into());
        m.insert("last_owner_id".into(), self.last_owner.into());
        m.insert("group_id".into(), self.group.into());
        m.insert("is_owner_group".into(), self.is_owner_group.into());
        m.insert("base_mask".into(), Llsd::Integer(self.base as i32));
        m.insert("owner_mask".into(), Llsd::Integer(self.owner_mask as i32));
        m.insert("group_mask".into(), Llsd::Integer(self.group_mask as i32));
        m.insert("everyone_mask".into(), Llsd::Integer(self.everyone as i32));
        m.insert("next_owner_mask".into(), Llsd::Integer(self.next as i32));
        Llsd::Map(m)
    }

    /// `LLPermissions::importLLSD`: the keys present.
    fn read(&mut self, v: &Llsd) {
        let Some(m) = v.as_map() else { return };
        for (k, v) in m {
            match k.as_str() {
                "creator_id" => self.creator = v.as_uuid(),
                "owner_id" => self.owner = v.as_uuid(),
                "last_owner_id" => self.last_owner = v.as_uuid(),
                "group_id" => self.group = v.as_uuid(),
                "is_owner_group" => self.is_owner_group = v.as_bool(),
                "base_mask" => self.base = v.as_u32(),
                "owner_mask" => self.owner_mask = v.as_u32(),
                "group_mask" => self.group_mask = v.as_u32(),
                "everyone_mask" => self.everyone = v.as_u32(),
                "next_owner_mask" => self.next = v.as_u32(),
                _ => {}
            }
        }
    }
}

/// An item or a link (a link's target is in `asset_id`, as the viewer keeps it).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Item {
    pub id: Uuid,
    pub parent: Uuid,
    pub name: String,
    pub desc: String,
    pub asset_type: i32,
    pub inv_type: i32,
    pub asset_id: Uuid,
    pub flags: u32,
    pub created_at: i64,
    pub thumbnail: Uuid,
    pub favorite: bool,
    pub perms: Perms,
    pub sale_type: u8,
    pub sale_price: i32,
}

impl Item {
    pub fn is_link(&self) -> bool {
        self.asset_type == asset::LINK || self.asset_type == asset::LINK_FOLDER
    }

    /// `LLInventoryItem::fromLLSD` on a copy of the item the viewer had (`copyViewerItem`): the
    /// thumbnail, the favorite and the permission ids are cleared first, then the keys present read.
    pub fn read(base: Option<&Item>, v: &Llsd) -> Item {
        let mut i = base.cloned().unwrap_or_default();
        i.thumbnail = Uuid::nil();
        i.favorite = false;
        i.asset_id = Uuid::nil();
        i.inv_type = -1;
        i.perms = Perms::default();
        let Some(m) = v.as_map() else { return i };
        for (k, v) in m {
            match k.as_str() {
                "item_id" => i.id = v.as_uuid(),
                "parent_id" => i.parent = v.as_uuid(),
                "name" => i.name = clean_name(v.as_str()),
                "desc" => i.desc = v.as_str().to_owned(),
                "type" => {
                    i.asset_type = match v {
                        Llsd::String(s) => asset_type_of(s),
                        other => i32::from(other.as_i32() as u8 as i8),
                    }
                }
                "inv_type" => {
                    i.inv_type = match v {
                        Llsd::String(s) => inv_type_of(s),
                        other => i32::from(other.as_i32() as u8 as i8),
                    }
                }
                "flags" => i.flags = v.as_u32(),
                "asset_id" | "linked_id" => i.asset_id = v.as_uuid(),
                "shadow_id" => i.asset_id = unshadow(v.as_uuid()),
                "created_at" => i.created_at = i64::from(v.as_i32()),
                "thumbnail" => {
                    if v.has("asset_id") {
                        i.thumbnail = v["asset_id"].as_uuid();
                    }
                }
                "thumbnail_id" => i.thumbnail = v.as_uuid(),
                "favorite" => {
                    if v.has("toggled") {
                        i.favorite = v["toggled"].as_bool();
                    }
                }
                "metadata" => {
                    if v["thumbnail"].has("asset_id") {
                        i.thumbnail = v["thumbnail"]["asset_id"].as_uuid();
                    }
                    if v["favorite"].has("toggled") {
                        i.favorite = v["favorite"]["toggled"].as_bool();
                    }
                }
                "permissions" => i.perms.read(v),
                "sale_info" => {
                    let t = &v["sale_type"];
                    i.sale_type = match t {
                        Llsd::String(s) => SALE_NAMES
                            .iter()
                            .position(|n| n == s)
                            .map_or(0, |p| p as u8),
                        other => other.as_i32().clamp(0, 3) as u8,
                    };
                    i.sale_price = v["sale_price"].as_i32();
                }
                _ => {}
            }
        }
        i
    }

    /// `LLInventoryItem::asLLSD` without the asset (`asset_id` or `shadow_id`), as both of the
    /// viewer's item update builders send it (`LLViewerInventoryItem::updateServer`,
    /// `update_inventory_item(LLViewerInventoryItem*)`), with `hash_id` when the item carries the
    /// transaction of a new asset.
    pub fn update_body(&self, transaction: Option<Uuid>) -> Llsd {
        let mut m = Map::new();
        m.insert("item_id".into(), self.id.into());
        m.insert("parent_id".into(), self.parent.into());
        m.insert("permissions".into(), self.perms.to_llsd());
        if !self.thumbnail.is_nil() {
            m.insert(
                "thumbnail".into(),
                ferro_llsd::llsd_map! { "asset_id" => self.thumbnail },
            );
        }
        if self.favorite {
            m.insert(
                "favorite".into(),
                ferro_llsd::llsd_map! { "toggled" => true },
            );
        }
        if let Some(t) = transaction.filter(|t| !t.is_nil()) {
            m.insert("hash_id".into(), t.into());
        }
        m.insert(
            "type".into(),
            asset_type_name(self.asset_type).unwrap_or("invalid").into(),
        );
        m.insert(
            "inv_type".into(),
            match inv_type_name(self.inv_type) {
                Some(s) => s.into(),
                None => Llsd::Integer(self.inv_type),
            },
        );
        // ll_sd_from_U32: four bytes, network order
        m.insert(
            "flags".into(),
            Llsd::Binary(self.flags.to_be_bytes().to_vec()),
        );
        m.insert(
            "sale_info".into(),
            ferro_llsd::llsd_map! {
                "sale_type" => SALE_NAMES[usize::from(self.sale_type.min(3))],
                "sale_price" => self.sale_price,
            },
        );
        m.insert("name".into(), self.name.clone().into());
        m.insert("desc".into(), self.desc.clone().into());
        m.insert(
            "created_at".into(),
            Llsd::Integer(i32::try_from(self.created_at).unwrap_or(0)),
        );
        Llsd::Map(m)
    }
}

/// `MAGIC_ID` (llinventory.cpp): a shadow id is the asset XORed with it.
const MAGIC_ID: u128 = 0x3c11_5e51_04f4_523c_9fa6_98af_f103_4730;

fn unshadow(id: Uuid) -> Uuid {
    Uuid::from_u128(id.as_u128() ^ MAGIC_ID)
}

/// `LLStringUtil::replaceNonstandardASCII` and `replaceChar('|')`, as `fromLLSD` cleans names.
fn clean_name(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c == '|' || !(c == '\n' || (' '..='~').contains(&c)) {
                ' '
            } else {
                c
            }
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq)]
pub struct Category {
    pub id: Uuid,
    pub parent: Uuid,
    pub name: String,
    pub kind: i32,
    pub version: i32,
    pub descendents: i32,
    pub thumbnail: Uuid,
    pub favorite: bool,
    pub owner: Uuid,
}

impl Default for Category {
    fn default() -> Self {
        Category {
            id: Uuid::nil(),
            parent: Uuid::nil(),
            name: String::new(),
            kind: folder::NONE,
            version: VERSION_UNKNOWN,
            descendents: DESCENDENT_COUNT_UNKNOWN,
            thumbnail: Uuid::nil(),
            favorite: false,
            owner: Uuid::nil(),
        }
    }
}

impl Category {
    /// `LLInventoryCategory::fromLLSD`: the thumbnail and favorite cleared, then the keys present.
    /// It reads neither the version nor a descendent count.
    pub fn read(base: Option<&Category>, v: &Llsd) -> Category {
        let mut c = base.cloned().unwrap_or_default();
        if v.has("category_id") {
            c.id = v["category_id"].as_uuid();
        }
        if v.has("parent_id") {
            c.parent = v["parent_id"].as_uuid();
        }
        c.thumbnail = Uuid::nil();
        if v.has("thumbnail") {
            if v["thumbnail"].has("asset_id") {
                c.thumbnail = v["thumbnail"]["asset_id"].as_uuid();
            }
        } else if v.has("thumbnail_id") {
            c.thumbnail = v["thumbnail_id"].as_uuid();
        }
        c.favorite = v["favorite"].has("toggled") && v["favorite"]["toggled"].as_bool();
        if v.has("type") {
            c.kind = i32::from(v["type"].as_i32() as u8 as i8);
        }
        if v.has("type_default") {
            c.kind = i32::from(v["type_default"].as_i32() as u8 as i8);
        }
        if v.has("name") {
            c.name = clean_name(v["name"].as_str());
        }
        c
    }

    /// `LLInventoryCategory::asLLSD`, which the viewer PATCHes for a rename of a whole category
    /// and for `changeType`: the id under `item_id`, the folder type under `type`.
    pub fn as_llsd(&self) -> Llsd {
        let mut m = Map::new();
        m.insert("item_id".into(), self.id.into());
        m.insert("parent_id".into(), self.parent.into());
        m.insert("type".into(), Llsd::Integer(i32::from(self.kind as i8)));
        m.insert("name".into(), self.name.clone().into());
        if !self.thumbnail.is_nil() {
            m.insert(
                "thumbnail".into(),
                ferro_llsd::llsd_map! { "asset_id" => self.thumbnail },
            );
        }
        if self.favorite {
            m.insert(
                "favorite".into(),
                ferro_llsd::llsd_map! { "toggled" => true },
            );
        }
        Llsd::Map(m)
    }
}

// ---------------------------------------------------------------------------------------------
// Requests
// ---------------------------------------------------------------------------------------------

/// `AISAPI::COMMAND_TYPE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Command {
    CreateInventory,
    SlamFolder,
    RemoveCategory,
    RemoveItem,
    CopyLibraryCategory,
    PurgeDescendents,
    UpdateCategory,
    UpdateItem,
    FetchItem,
    FetchCategoryChildren,
    FetchCategoryCategories,
    FetchCategorySubset,
    FetchCof,
    FetchCategoryLinks,
    FetchOrphans,
}

impl Command {
    /// The fetch commands of `AISUpdate`'s constructor.
    pub fn is_fetch(self) -> bool {
        matches!(
            self,
            Command::FetchItem
                | Command::FetchCategoryChildren
                | Command::FetchCategoryCategories
                | Command::FetchCategorySubset
                | Command::FetchCof
                | Command::FetchCategoryLinks
                | Command::FetchOrphans
        )
    }
}

/// Which capability a request goes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Api {
    Inventory,
    Library,
}

impl Api {
    pub fn cap(self) -> &'static str {
        match self {
            Api::Inventory => CAP_INVENTORY,
            Api::Library => CAP_LIBRARY,
        }
    }
}

/// One AIS request, its path relative to the capability, as `llaisapi.cpp` appends it.
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub command: Command,
    pub api: Api,
    pub method: &'static str,
    pub path: String,
    pub body: Option<Llsd>,
    /// A library COPY's `Destination` header.
    pub destination: Option<Uuid>,
    /// The depth `AISUpdate` parses a fetch at (the viewer keeps it locally, `{"depth": N}`);
    /// `MAX_FOLDER_DEPTH_REQUEST` when none is given.
    pub depth: i32,
}

impl Request {
    fn new(command: Command, api: Api, method: &'static str, path: String) -> Request {
        Request {
            command,
            api,
            method,
            path,
            body: None,
            destination: None,
            depth: MAX_FOLDER_DEPTH_REQUEST,
        }
    }

    /// The same request with another `tid` (a retry keeps it).
    pub fn tid(&self) -> Option<Uuid> {
        let q = self.path.split_once("tid=")?.1;
        Uuid::parse_str(q.get(..36)?).ok()
    }
}

/// `depth` as `llaisapi.cpp` puts it on the URL: 50 when recursive, else at most 50.
fn url_depth(recursive: bool, depth: i32) -> i32 {
    if recursive {
        MAX_FOLDER_DEPTH_REQUEST
    } else {
        depth.min(MAX_FOLDER_DEPTH_REQUEST)
    }
}

/// `AISAPI::CreateInventory`: POST `/category/{parent}?tid=`, `new_inventory` a map with
/// `categories` (see [`create_category_llsd`]) or `links` (see [`link_llsd`]).
pub fn create_inventory(parent: Uuid, new_inventory: Llsd, tid: Uuid) -> Request {
    let mut r = Request::new(
        Command::CreateInventory,
        Api::Inventory,
        "POST",
        format!("/category/{parent}?tid={tid}"),
    );
    r.body = Some(new_inventory);
    r
}

/// `LLInventoryCategory::asAISCreateCatLLSD` for a new folder: a null id (the server makes it),
/// the type as an integer under `type_default`.
pub fn create_category_llsd(parent: Uuid, name: &str, kind: i32) -> Llsd {
    ferro_llsd::llsd_map! {
        "category_id" => Uuid::nil(),
        "parent_id" => parent,
        "type_default" => i32::from(kind as i8),
        "name" => name,
    }
}

/// One link of `link_inventory_array`: to an item (`AT_LINK`, the item's inventory type and
/// description) or to a folder (`AT_LINK_FOLDER`, `IT_CATEGORY`, no description).
pub fn link_llsd(linked_id: Uuid, link_type: i32, inv_type: i32, name: &str, desc: &str) -> Llsd {
    ferro_llsd::llsd_map! {
        "linked_id" => linked_id,
        "type" => i32::from(link_type as i8),
        "inv_type" => i32::from(inv_type as i8),
        "name" => name,
        "desc" => desc,
    }
}

/// One link of the slam `LLAppearanceMgr::updateCOF` builds: exactly name, desc, linked_id, type.
pub fn slam_link_llsd(linked_id: Uuid, link_type: i32, name: &str, desc: &str) -> Llsd {
    ferro_llsd::llsd_map! {
        "name" => name,
        "desc" => desc,
        "linked_id" => linked_id,
        "type" => link_type,
    }
}

/// `AISAPI::SlamFolder`: PUT `/category/{folder}/links?tid=`, an array of links.
pub fn slam_folder(folder: Uuid, links: Vec<Llsd>, tid: Uuid) -> Request {
    let mut r = Request::new(
        Command::SlamFolder,
        Api::Inventory,
        "PUT",
        format!("/category/{folder}/links?tid={tid}"),
    );
    r.body = Some(Llsd::Array(links));
    r
}

pub fn remove_category(id: Uuid) -> Request {
    Request::new(
        Command::RemoveCategory,
        Api::Inventory,
        "DELETE",
        format!("/category/{id}"),
    )
}

pub fn remove_item(id: Uuid) -> Request {
    Request::new(
        Command::RemoveItem,
        Api::Inventory,
        "DELETE",
        format!("/item/{id}"),
    )
}

/// `AISAPI::CopyLibraryCategory`: COPY `{lib}/category/{source}?tid=`, with `,depth=0` appended to
/// the tid when the subfolders stay behind, and the destination in a `Destination` header.
pub fn copy_library_category(
    source: Uuid,
    destination: Uuid,
    copy_subfolders: bool,
    tid: Uuid,
) -> Request {
    let mut path = format!("/category/{source}?tid={tid}");
    if !copy_subfolders {
        path.push_str(",depth=0");
    }
    let mut r = Request::new(Command::CopyLibraryCategory, Api::Library, "COPY", path);
    r.destination = Some(destination);
    r
}

pub fn purge_descendents(id: Uuid) -> Request {
    Request::new(
        Command::PurgeDescendents,
        Api::Inventory,
        "DELETE",
        format!("/category/{id}/children"),
    )
}

pub fn update_category(id: Uuid, updates: Llsd) -> Request {
    let mut r = Request::new(
        Command::UpdateCategory,
        Api::Inventory,
        "PATCH",
        format!("/category/{id}"),
    );
    r.body = Some(updates);
    r
}

pub fn update_item(id: Uuid, updates: Llsd) -> Request {
    let mut r = Request::new(
        Command::UpdateItem,
        Api::Inventory,
        "PATCH",
        format!("/item/{id}"),
    );
    r.body = Some(updates);
    r
}

pub fn fetch_item(id: Uuid, api: Api) -> Request {
    Request::new(Command::FetchItem, api, "GET", format!("/item/{id}"))
}

/// `AISAPI::FetchCategoryChildren`; `identifier` is a folder id or an alias (`current`, `root`).
pub fn fetch_children(identifier: &str, api: Api, recursive: bool, depth: i32) -> Request {
    let d = url_depth(recursive, depth);
    let mut r = Request::new(
        Command::FetchCategoryChildren,
        api,
        "GET",
        format!("/category/{identifier}/children?depth={d}"),
    );
    r.depth = d;
    r
}

pub fn fetch_categories(id: Uuid, api: Api, recursive: bool, depth: i32) -> Request {
    let d = url_depth(recursive, depth);
    let mut r = Request::new(
        Command::FetchCategoryCategories,
        api,
        "GET",
        format!("/category/{id}/categories?depth={d}"),
    );
    r.depth = d;
    r
}

/// `AISAPI::FetchCategorySubset`: `depth=N&children=a,b,...`.
pub fn fetch_subset(id: Uuid, children: &[Uuid], api: Api, recursive: bool, depth: i32) -> Request {
    let d = url_depth(recursive, depth);
    let list: Vec<String> = children.iter().map(Uuid::to_string).collect();
    let mut r = Request::new(
        Command::FetchCategorySubset,
        api,
        "GET",
        format!(
            "/category/{id}/children?depth={d}&children={}",
            list.join(",")
        ),
    );
    r.depth = d;
    r
}

/// `AISAPI::FetchCOF`: `current/links`, parsed at depth 0.
pub fn fetch_cof() -> Request {
    let mut r = Request::new(
        Command::FetchCof,
        Api::Inventory,
        "GET",
        "/category/current/links".into(),
    );
    r.depth = 0;
    r
}

pub fn fetch_links(id: Uuid) -> Request {
    let mut r = Request::new(
        Command::FetchCategoryLinks,
        Api::Inventory,
        "GET",
        format!("/category/{id}/links"),
    );
    r.depth = 0;
    r
}

pub fn fetch_orphans() -> Request {
    Request::new(
        Command::FetchOrphans,
        Api::Inventory,
        "GET",
        "/orphans".into(),
    )
}

// ---------------------------------------------------------------------------------------------
// The viewer's model and AISUpdate
// ---------------------------------------------------------------------------------------------

/// The local inventory a viewer keeps: what AIS replies told it.
#[derive(Debug, Clone, Default)]
pub struct Model {
    pub categories: HashMap<Uuid, Category>,
    pub items: HashMap<Uuid, Item>,
    /// What the viewer would log as a warning while applying replies.
    pub warnings: Vec<String>,
}

/// What one reply changed in the model.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Applied {
    pub categories_created: Vec<Uuid>,
    pub categories_updated: Vec<Uuid>,
    pub items_created: Vec<Uuid>,
    pub items_updated: Vec<Uuid>,
    /// Items that came without a parent: the viewer moves them to Lost And Found.
    pub items_lost: Vec<Uuid>,
    pub deleted: Vec<Uuid>,
    /// `_updated_category_versions`, as listed.
    pub versions: BTreeMap<Uuid, i32>,
    /// Folders whose contents the reply let the viewer count, and so version.
    pub versioned: Vec<Uuid>,
    /// The ids `InvokeAISCommandCoro` hands to the callback.
    pub callback_ids: Vec<Uuid>,
    /// Ids the mutation reply carried in `_embedded` that the viewer dropped because they were
    /// not in `_created_items` / `_created_categories`.
    pub ignored: Vec<Uuid>,
}

struct Update<'a> {
    model: &'a Model,
    command: Command,
    fetch: bool,
    item_ids: HashSet<Uuid>,
    category_ids: HashSet<Uuid>,
    deleted: BTreeSet<Uuid>,
    deltas: BTreeMap<Uuid, i32>,
    versions: BTreeMap<Uuid, i32>,
    known: HashMap<Uuid, i32>,
    cats_created: BTreeMap<Uuid, Category>,
    cats_updated: BTreeMap<Uuid, Category>,
    items_created: BTreeMap<Uuid, Item>,
    items_updated: BTreeMap<Uuid, Item>,
    items_lost: BTreeSet<Uuid>,
    versioned: Vec<Uuid>,
    ignored: Vec<Uuid>,
    warnings: Vec<String>,
}

fn uuid_array(v: &Llsd, key: &str) -> Vec<Uuid> {
    v[key].as_array().iter().map(Llsd::as_uuid).collect()
}

impl Update<'_> {
    fn parse_meta(&mut self, u: &Llsd) {
        for id in uuid_array(u, "_categories_removed") {
            match self.model.categories.get(&id) {
                Some(c) => {
                    *self.deltas.entry(c.parent).or_default() -= 1;
                    self.deleted.insert(id);
                }
                None => self
                    .warnings
                    .push(format!("removed category not found {id}")),
            }
        }
        let mut items: BTreeSet<Uuid> = uuid_array(u, "_category_items_removed")
            .into_iter()
            .collect();
        items.extend(uuid_array(u, "_removed_items"));
        items.extend(uuid_array(u, "_broken_links_removed"));
        for id in items {
            match self.model.items.get(&id) {
                Some(i) => {
                    *self.deltas.entry(i.parent).or_default() -= 1;
                    self.deleted.insert(id);
                }
                None => self.warnings.push(format!("removed item not found {id}")),
            }
        }
        self.item_ids.extend(uuid_array(u, "_created_items"));
        self.category_ids
            .extend(uuid_array(u, "_created_categories"));
        if let Some(m) = u["_updated_category_versions"].as_map() {
            for (k, v) in m {
                if let Ok(id) = Uuid::parse_str(k) {
                    self.versions.insert(id, v.as_i32());
                }
            }
        }
    }

    fn parse_content(&mut self, u: &Llsd, depth: i32) {
        if u.has("linked_id") && u.has("parent_id") {
            self.parse_link(u, depth);
        } else if u.has("item_id") && u.has("parent_id") {
            self.parse_item(u);
        }
        if self.command == Command::FetchCategorySubset {
            // the requested folder is a partial listing: only its contents count
            if u.has("_embedded") {
                self.parse_embedded(&u["_embedded"], depth - 1);
            }
        } else if u.has("category_id") && u.has("parent_id") {
            self.parse_category(u, depth);
        } else if u.has("_embedded") {
            self.parse_embedded(&u["_embedded"], depth);
        }
    }

    fn current_item(&self, id: Uuid) -> Option<&Item> {
        self.items_created
            .get(&id)
            .or_else(|| self.items_updated.get(&id))
            .or_else(|| self.model.items.get(&id))
    }

    fn parse_item(&mut self, v: &Llsd) {
        let id = v["item_id"].as_uuid();
        let curr = self.model.items.contains_key(&id);
        let item = Item::read(self.current_item(id), v);
        if self.fetch {
            if item.parent.is_nil() {
                self.items_lost.insert(id);
            }
            self.items_created.insert(id, item);
        } else if curr {
            self.deltas.entry(item.parent).or_default();
            self.items_updated.insert(id, item);
        } else {
            *self.deltas.entry(item.parent).or_default() += 1;
            self.items_created.insert(id, item);
        }
    }

    fn parse_link(&mut self, v: &Llsd, depth: i32) {
        let id = v["item_id"].as_uuid();
        let curr = self.model.items.contains_key(&id);
        let mut link = Item::read(self.current_item(id), v);
        if self.fetch || !curr {
            // the viewer overwrites a link's permissions and sale info with defaults
            link.perms = Perms::none();
            link.sale_type = 0;
            link.sale_price = 0;
        }
        if self.fetch {
            if link.parent.is_nil() {
                self.items_lost.insert(id);
            }
            self.items_created.insert(id, link);
        } else if curr {
            self.deltas.entry(link.parent).or_default();
            self.items_updated.insert(id, link);
        } else {
            *self.deltas.entry(link.parent).or_default() += 1;
            self.items_created.insert(id, link);
        }
        if v.has("_embedded") {
            self.parse_embedded(&v["_embedded"], depth);
        }
    }

    fn parse_category(&mut self, v: &Llsd, depth: i32) {
        let id = v["category_id"].as_uuid();
        let version = if v.has("version") {
            v["version"].as_i32()
        } else {
            VERSION_UNKNOWN
        };
        let curr = self.model.categories.get(&id);
        if let Some(c) = curr
            && c.version > VERSION_UNKNOWN
            && c.descendents != DESCENDENT_COUNT_UNKNOWN
            && version > VERSION_UNKNOWN
            && version < c.version
        {
            self.warnings.push(format!(
                "Got stale folder {id}, known: {}, received: {version}",
                c.version
            ));
            return;
        }
        let base = self
            .cats_created
            .get(&id)
            .or_else(|| self.cats_updated.get(&id))
            .or(curr);
        let mut cat = Category::read(base, v);
        if curr.is_none() && base.is_none() {
            cat.owner = v["agent_id"].as_uuid();
        }
        if v.has("_embedded") {
            self.parse_descendent_count(id, cat.kind, &v["_embedded"]);
        }
        if self.fetch {
            if let Some(n) = self.known.get(&id) {
                cat.descendents = *n;
                if version > VERSION_UNKNOWN && depth >= 0 {
                    if let Some(c) = curr
                        && c.version > version
                    {
                        self.warnings.push(format!(
                            "Version was {}, but fetch returned version {version} for category {id}",
                            c.version
                        ));
                    }
                    cat.version = version;
                    self.versioned.push(id);
                }
            }
            self.cats_created.insert(id, cat);
        } else if curr.is_some() {
            self.deltas.entry(cat.parent).or_default();
            self.deltas.entry(id).or_default();
            self.cats_updated.insert(id, cat);
        } else {
            if let Some(n) = self.known.get(&id) {
                cat.descendents = *n;
                if v.has("version") {
                    cat.version = version;
                    self.versioned.push(id);
                }
            }
            *self.deltas.entry(cat.parent).or_default() += 1;
            self.cats_created.insert(id, cat);
        }
        if v.has("_embedded") {
            self.parse_embedded(&v["_embedded"], depth - 1);
        }
    }

    /// The count is known only with all three collections, or links alone in a fetched Current
    /// Outfit or outfit folder.
    fn parse_descendent_count(&mut self, id: Uuid, kind: i32, e: &Llsd) {
        if e.has("categories") && e.has("links") && e.has("items") {
            let n = e["categories"].len() + e["links"].len() + e["items"].len();
            self.known.insert(id, n as i32);
        } else if self.fetch
            && e.has("links")
            && (kind == folder::CURRENT_OUTFIT || kind == folder::OUTFIT)
        {
            self.known.insert(id, e["links"].len() as i32);
        }
    }

    fn parse_embedded(&mut self, e: &Llsd, depth: i32) {
        if let Some(links) = e["links"].as_map() {
            for (k, link) in links {
                let id = Uuid::parse_str(k).unwrap_or_default();
                if !self.fetch && !self.item_ids.contains(&id) {
                    self.ignored.push(id);
                } else {
                    self.parse_link(link, depth);
                }
            }
        }
        if let Some(items) = e["items"].as_map() {
            for (k, item) in items {
                let id = Uuid::parse_str(k).unwrap_or_default();
                if !self.fetch && !self.item_ids.contains(&id) {
                    self.ignored.push(id);
                } else {
                    self.parse_item(item);
                }
            }
        }
        let item = &e["item"];
        if item.has("item_id") {
            if self.fetch || self.item_ids.contains(&item["item_id"].as_uuid()) {
                self.parse_item(item);
            } else {
                self.ignored.push(item["item_id"].as_uuid());
            }
        }
        if let Some(cats) = e["categories"].as_map() {
            for (k, cat) in cats {
                let id = Uuid::parse_str(k).unwrap_or_default();
                if !self.fetch && !self.category_ids.contains(&id) {
                    self.ignored.push(id);
                } else {
                    self.parse_category(cat, depth);
                }
            }
        }
        let cat = &e["category"];
        if cat.has("category_id") {
            if self.fetch || self.category_ids.contains(&cat["category_id"].as_uuid()) {
                self.parse_category(cat, depth);
            } else {
                self.ignored.push(cat["category_id"].as_uuid());
            }
        }
    }
}

impl Model {
    pub fn new() -> Model {
        Model::default()
    }

    /// Apply a reply as `AISUpdate` does (`doUpdate`), the reply to a request of `command` parsed
    /// at `depth` (the request's [`Request::depth`]). The body is parsed whatever the status, as
    /// the viewer does: an error body must not carry objects it does not mean.
    pub fn apply(&mut self, command: Command, depth: i32, body: &Llsd) -> Applied {
        if !body.is_map() {
            return Applied::default();
        }
        let fetch = command.is_fetch();
        let mut u = Update {
            model: self,
            command,
            fetch,
            item_ids: HashSet::new(),
            category_ids: HashSet::new(),
            deleted: BTreeSet::new(),
            deltas: BTreeMap::new(),
            versions: BTreeMap::new(),
            known: HashMap::new(),
            cats_created: BTreeMap::new(),
            cats_updated: BTreeMap::new(),
            items_created: BTreeMap::new(),
            items_updated: BTreeMap::new(),
            items_lost: BTreeSet::new(),
            versioned: Vec::new(),
            ignored: Vec::new(),
            warnings: Vec::new(),
        };
        u.parse_meta(body);
        u.parse_content(
            body,
            if fetch {
                depth
            } else {
                MAX_FOLDER_DEPTH_REQUEST
            },
        );
        let Update {
            item_ids,
            category_ids,
            deleted,
            deltas,
            versions,
            cats_created,
            cats_updated,
            items_created,
            items_updated,
            items_lost,
            versioned,
            ignored,
            warnings,
            ..
        } = u;
        self.warnings.extend(warnings);

        // descendent accounting (LLInventoryModel::accountForUpdate), only for folders the reply
        // lists in _updated_category_versions, never for a folder it just created
        for (id, delta) in &deltas {
            if cats_created.contains_key(id) || !versions.contains_key(id) {
                continue;
            }
            let actual = self.children_count(*id);
            if let Some(c) = self.categories.get_mut(id) {
                if c.version == VERSION_UNKNOWN {
                    self.warnings
                        .push(format!("Accounting failed for {id}: version unknown"));
                } else if c.descendents == actual as i32 {
                    c.descendents = actual as i32 + delta;
                    c.version += 1;
                } else {
                    self.warnings.push(format!(
                        "Accounting failed for {id}: descendents server {} actual {actual}",
                        c.descendents
                    ));
                }
            }
        }
        let mut applied = Applied {
            categories_created: cats_created.keys().copied().collect(),
            categories_updated: cats_updated.keys().copied().collect(),
            items_created: items_created.keys().copied().collect(),
            items_updated: items_updated.keys().copied().collect(),
            items_lost: items_lost.iter().copied().collect(),
            deleted: deleted.iter().copied().collect(),
            versions: versions.clone(),
            versioned,
            ignored,
            callback_ids: Vec::new(),
        };
        for (id, c) in cats_created {
            self.categories.insert(id, c);
        }
        for (id, mut c) in cats_updated {
            match self.categories.get(&id) {
                Some(curr) => {
                    c.version = curr.version;
                    c.descendents = curr.descendents;
                    self.categories.insert(id, c);
                }
                None => self
                    .warnings
                    .push(format!("Failed to update unknown category {id}")),
            }
        }
        for (id, i) in items_created {
            self.items.insert(id, i);
        }
        for (id, i) in items_updated {
            self.items.insert(id, i);
        }
        for id in &deleted {
            self.delete(*id);
        }
        for (id, v) in versions {
            match self.categories.get_mut(&id) {
                Some(c) if c.version != v => {
                    if v != VERSION_UNKNOWN {
                        self.warnings.push(format!(
                            "Possible version mismatch for category {id}, viewer version {} AIS version {v}",
                            c.version
                        ));
                        c.version = v;
                    } else {
                        self.warnings
                            .push(format!("AIS version unknown for {id}: refetch"));
                        c.version = VERSION_UNKNOWN;
                    }
                }
                Some(_) => {}
                None => self
                    .warnings
                    .push(format!("_updated_category_versions lists unknown {id}")),
            }
        }
        // InvokeAISCommandCoro's callback ids
        applied.callback_ids = match command {
            Command::CreateInventory => category_ids.iter().chain(&item_ids).copied().collect(),
            Command::FetchItem => {
                let id = if body.has("linked_id") {
                    body["linked_id"].as_uuid()
                } else {
                    body["item_id"].as_uuid()
                };
                vec![id]
            }
            Command::FetchCategoryChildren
            | Command::FetchCategoryCategories
            | Command::FetchCategorySubset
            | Command::FetchCof
            | Command::FetchCategoryLinks
            | Command::CopyLibraryCategory => vec![body["category_id"].as_uuid()],
            _ => Vec::new(),
        };
        applied
    }

    /// `onObjectDeletedFromServer`: a folder goes with all it holds.
    fn delete(&mut self, id: Uuid) {
        if self.categories.remove(&id).is_some() {
            let subs: Vec<Uuid> = self
                .categories
                .values()
                .filter(|c| c.parent == id)
                .map(|c| c.id)
                .collect();
            for s in subs {
                self.delete(s);
            }
            self.items.retain(|_, i| i.parent != id);
        } else {
            self.items.remove(&id);
        }
    }

    /// The direct children the model holds (`getViewerDescendentCount`).
    pub fn children_count(&self, id: Uuid) -> usize {
        self.categories.values().filter(|c| c.parent == id).count()
            + self.items.values().filter(|i| i.parent == id).count()
    }

    pub fn subfolders(&self, id: Uuid) -> Vec<&Category> {
        let mut v: Vec<&Category> = self
            .categories
            .values()
            .filter(|c| c.parent == id)
            .collect();
        v.sort_by_key(|c| c.id);
        v
    }

    pub fn items_in(&self, id: Uuid) -> Vec<&Item> {
        let mut v: Vec<&Item> = self.items.values().filter(|i| i.parent == id).collect();
        v.sort_by_key(|i| i.id);
        v
    }

    /// A folder's contents as `(id, name)` pairs, folders then items, sorted: what to compare
    /// with the server's.
    pub fn listing(&self, id: Uuid) -> Vec<(Uuid, String)> {
        let mut v: Vec<(Uuid, String)> = self
            .subfolders(id)
            .into_iter()
            .map(|c| (c.id, c.name.clone()))
            .chain(
                self.items_in(id)
                    .into_iter()
                    .map(|i| (i.id, i.name.clone())),
            )
            .collect();
        v.sort();
        v
    }

    /// The folder of a type directly under `root`.
    pub fn folder_of_type(&self, root: Uuid, kind: i32) -> Option<Uuid> {
        self.categories
            .values()
            .filter(|c| c.parent == root && c.kind == kind)
            .map(|c| c.id)
            .min()
    }

    /// Mark a folder unknown, as `LLViewerInventoryCategory::fetch` before a refetch.
    pub fn forget_version(&mut self, id: Uuid) {
        if let Some(c) = self.categories.get_mut(&id) {
            c.version = VERSION_UNKNOWN;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferro_llsd::llsd_map;

    fn id(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }

    fn cat(n: u128, parent: u128, name: &str, version: i32, embedded: Option<Llsd>) -> Llsd {
        let mut m = llsd_map! {
            "category_id" => id(n),
            "parent_id" => id(parent),
            "name" => name,
            "type_default" => -1,
            "version" => version,
        };
        if let Some(e) = embedded {
            m.insert("_embedded", e);
        }
        m
    }

    fn item(n: u128, parent: u128, name: &str) -> Llsd {
        llsd_map! {
            "item_id" => id(n),
            "parent_id" => id(parent),
            "name" => name,
            "type" => 7,
            "inv_type" => 7,
            "asset_id" => id(0xa000 + n),
            "thumbnail" => llsd_map! { "asset_id" => id(0x7000) },
            "favorite" => llsd_map! { "toggled" => true },
            "permissions" => llsd_map! { "owner_id" => id(1), "base_mask" => 0x7fff_ffff },
            "sale_info" => llsd_map! { "sale_type" => 2, "sale_price" => 10 },
        }
    }

    fn full(cats: Vec<Llsd>, items: Vec<Llsd>, links: Vec<Llsd>) -> Llsd {
        let to_map = |v: Vec<Llsd>, key: &str| {
            let mut m = Map::new();
            for x in v {
                m.insert(x[key].as_uuid().to_string(), x);
            }
            Llsd::Map(m)
        };
        llsd_map! {
            "categories" => to_map(cats, "category_id"),
            "items" => to_map(items, "item_id"),
            "links" => to_map(links, "item_id"),
        }
    }

    #[test]
    fn the_urls_are_the_viewers() {
        let t = id(0x77);
        assert_eq!(
            create_inventory(id(1), Llsd::new_map(), t).path,
            format!("/category/{}?tid={t}", id(1))
        );
        let c = copy_library_category(id(2), id(3), false, t);
        assert_eq!(c.method, "COPY");
        assert_eq!(c.api, Api::Library);
        assert_eq!(c.path, format!("/category/{}?tid={t},depth=0", id(2)));
        assert_eq!(c.destination, Some(id(3)));
        assert_eq!(c.tid(), Some(t));
        assert_eq!(
            fetch_children(&id(4).to_string(), Api::Inventory, true, 0).path,
            format!("/category/{}/children?depth=50", id(4))
        );
        let s = fetch_subset(id(4), &[id(5), id(6)], Api::Library, false, 70);
        assert_eq!(
            s.path,
            format!(
                "/category/{}/children?depth=50&children={},{}",
                id(4),
                id(5),
                id(6)
            )
        );
        assert_eq!(fetch_cof().path, "/category/current/links");
        assert_eq!(fetch_cof().depth, 0);
        assert_eq!(
            purge_descendents(id(9)).path,
            format!("/category/{}/children", id(9))
        );
        assert_eq!(slam_folder(id(9), vec![], t).method, "PUT");
    }

    #[test]
    fn a_fetch_versions_only_what_it_could_count_within_its_depth() {
        let mut m = Model::new();
        // depth 0: the folder is counted and versioned, its child is a stub
        let reply = cat(
            1,
            0,
            "Root",
            5,
            Some(full(
                vec![cat(2, 1, "Child", 3, None)],
                vec![item(10, 1, "Note")],
                vec![],
            )),
        );
        let r = fetch_children(&id(1).to_string(), Api::Inventory, false, 0);
        let a = m.apply(r.command, r.depth, &reply);
        assert_eq!(a.versioned, vec![id(1)]);
        assert_eq!(m.categories[&id(1)].version, 5);
        assert_eq!(m.categories[&id(1)].descendents, 2);
        assert_eq!(m.categories[&id(2)].version, VERSION_UNKNOWN);
        assert_eq!(m.items[&id(10)].thumbnail, id(0x7000));
        // the child expanded, but parsed below depth 0: still unknown
        let deeper = cat(
            1,
            0,
            "Root",
            5,
            Some(full(
                vec![cat(2, 1, "Child", 3, Some(full(vec![], vec![], vec![])))],
                vec![],
                vec![],
            )),
        );
        m.apply(r.command, 0, &deeper);
        assert_eq!(m.categories[&id(2)].version, VERSION_UNKNOWN);
        m.apply(r.command, 1, &deeper);
        assert_eq!(m.categories[&id(2)].version, 3);
    }

    #[test]
    fn a_folder_without_all_three_collections_is_never_versioned() {
        let mut m = Model::new();
        let partial = cat(
            1,
            0,
            "Root",
            5,
            Some(llsd_map! { "categories" => Llsd::new_map(), "items" => Llsd::new_map() }),
        );
        m.apply(Command::FetchCategoryChildren, 50, &partial);
        assert_eq!(m.categories[&id(1)].version, VERSION_UNKNOWN);
        // links alone are enough for an outfit folder
        let mut outfit = cat(
            1,
            0,
            "Outfit",
            5,
            Some(llsd_map! { "links" => Llsd::new_map() }),
        );
        outfit.insert("type_default", folder::OUTFIT);
        m.apply(Command::FetchCategoryLinks, 0, &outfit);
        assert_eq!(m.categories[&id(1)].version, 5);
    }

    #[test]
    fn a_subset_ignores_its_parent_and_versions_the_children() {
        let mut m = Model::new();
        let reply = cat(
            1,
            0,
            "Root",
            9,
            Some(llsd_map! {
                "categories" => {
                    let mut c = Map::new();
                    c.insert(id(2).to_string(), cat(2, 1, "A", 4, Some(full(vec![], vec![], vec![]))));
                    Llsd::Map(c)
                }
            }),
        );
        let r = fetch_subset(id(1), &[id(2)], Api::Inventory, true, 0);
        m.apply(r.command, r.depth, &reply);
        assert!(!m.categories.contains_key(&id(1)));
        assert_eq!(m.categories[&id(2)].version, 4);
    }

    #[test]
    fn a_stale_folder_is_refused() {
        let mut m = Model::new();
        m.apply(
            Command::FetchCategoryChildren,
            0,
            &cat(1, 0, "Root", 5, Some(full(vec![], vec![], vec![]))),
        );
        m.apply(
            Command::FetchCategoryChildren,
            0,
            &cat(1, 0, "Renamed", 4, Some(full(vec![], vec![], vec![]))),
        );
        assert_eq!(m.categories[&id(1)].name, "Root");
        assert!(m.warnings.iter().any(|w| w.contains("stale")));
    }

    fn known_folder() -> Model {
        let mut m = Model::new();
        m.apply(
            Command::FetchCategoryChildren,
            0,
            &cat(
                1,
                0,
                "Root",
                5,
                Some(full(vec![], vec![item(10, 1, "Note")], vec![])),
            ),
        );
        m
    }

    #[test]
    fn a_patch_reply_updates_the_item_and_the_listed_version() {
        let mut m = known_folder();
        let mut reply = item(10, 1, "Renamed");
        reply.insert(
            "_updated_category_versions",
            llsd_map! { id(1).to_string() => 6 },
        );
        let a = m.apply(Command::UpdateItem, 0, &reply);
        assert_eq!(a.items_updated, vec![id(10)]);
        assert_eq!(m.items[&id(10)].name, "Renamed");
        assert_eq!(m.categories[&id(1)].version, 6);
        assert!(m.warnings.is_empty(), "{:?}", m.warnings);
    }

    #[test]
    fn a_sparse_patch_reply_loses_the_thumbnail_and_favorite_as_the_viewer_does() {
        let mut m = known_folder();
        let reply = llsd_map! {
            "item_id" => id(10),
            "parent_id" => id(1),
            "name" => "Renamed",
            "_updated_category_versions" => llsd_map! { id(1).to_string() => 6 },
        };
        m.apply(Command::UpdateItem, 0, &reply);
        assert_eq!(m.items[&id(10)].thumbnail, Uuid::nil());
        assert!(!m.items[&id(10)].favorite);
        // sale info is kept from the copy
        assert_eq!(m.items[&id(10)].sale_type, 2);
    }

    #[test]
    fn a_patch_reply_without_the_parent_version_leaves_the_folder_where_it_was() {
        let mut m = known_folder();
        m.apply(Command::UpdateItem, 0, &item(10, 1, "Renamed"));
        assert_eq!(m.categories[&id(1)].version, 5);
    }

    #[test]
    fn a_delete_counts_down_and_takes_the_version() {
        let mut m = known_folder();
        let reply = llsd_map! {
            "_removed_items" => Llsd::Array(vec![id(10).into()]),
            "_updated_category_versions" => llsd_map! { id(1).to_string() => 6 },
        };
        let a = m.apply(Command::RemoveItem, 0, &reply);
        assert_eq!(a.deleted, vec![id(10)]);
        assert!(!m.items.contains_key(&id(10)));
        assert_eq!(m.categories[&id(1)].descendents, 0);
        assert_eq!(m.categories[&id(1)].version, 6);
        assert!(m.warnings.is_empty(), "{:?}", m.warnings);
    }

    #[test]
    fn a_created_folder_is_taken_only_when_listed() {
        let mut m = known_folder();
        let mut cats = Map::new();
        cats.insert(
            id(2).to_string(),
            cat(2, 1, "New", 1, Some(full(vec![], vec![], vec![]))),
        );
        cats.insert(id(3).to_string(), cat(3, 1, "Unlisted", 1, None));
        let reply = llsd_map! {
            "_created_categories" => Llsd::Array(vec![id(2).into()]),
            "_updated_category_versions" => llsd_map! { id(1).to_string() => 6 },
            "_embedded" => llsd_map! { "categories" => Llsd::Map(cats) },
        };
        let a = m.apply(Command::CreateInventory, 0, &reply);
        assert_eq!(a.categories_created, vec![id(2)]);
        assert_eq!(a.ignored, vec![id(3)]);
        assert_eq!(a.callback_ids, vec![id(2)]);
        assert_eq!(m.categories[&id(2)].version, 1);
        assert_eq!(m.categories[&id(1)].version, 6);
        assert_eq!(m.categories[&id(1)].descendents, 2);
    }

    #[test]
    fn a_deleted_folder_takes_what_it_holds() {
        let mut m = Model::new();
        m.apply(
            Command::FetchCategoryChildren,
            50,
            &cat(
                1,
                0,
                "Root",
                5,
                Some(full(
                    vec![cat(
                        2,
                        1,
                        "Sub",
                        1,
                        Some(full(vec![], vec![item(10, 2, "x")], vec![])),
                    )],
                    vec![],
                    vec![],
                )),
            ),
        );
        m.apply(
            Command::RemoveCategory,
            0,
            &llsd_map! {
                "_categories_removed" => Llsd::Array(vec![id(2).into()]),
                "_updated_category_versions" => llsd_map! { id(1).to_string() => 6 },
            },
        );
        assert!(!m.items.contains_key(&id(10)));
        assert_eq!(m.listing(id(1)), vec![]);
    }

    #[test]
    fn an_item_without_a_parent_is_lost() {
        let mut m = Model::new();
        let mut items = Map::new();
        items.insert(id(10).to_string(), item(10, 0, "Orphan"));
        let a = m.apply(
            Command::FetchOrphans,
            50,
            &llsd_map! { "_embedded" => llsd_map! { "items" => Llsd::Map(items) } },
        );
        assert_eq!(a.items_lost, vec![id(10)]);
    }

    #[test]
    fn a_links_embedded_target_is_read() {
        let mut m = Model::new();
        let mut link = llsd_map! {
            "item_id" => id(20),
            "parent_id" => id(1),
            "linked_id" => id(10),
            "name" => "Note",
            "type" => asset::LINK,
            "inv_type" => 7,
        };
        link.insert("_embedded", llsd_map! { "item" => item(10, 5, "Note") });
        let mut links = Map::new();
        links.insert(id(20).to_string(), link);
        let reply = cat(
            1,
            0,
            "COF",
            3,
            Some(llsd_map! { "links" => Llsd::Map(links) }),
        );
        let mut reply = reply;
        reply.insert("type_default", folder::CURRENT_OUTFIT);
        m.apply(Command::FetchCof, 0, &reply);
        assert_eq!(m.items[&id(20)].asset_id, id(10));
        assert_eq!(m.items[&id(10)].name, "Note");
        assert_eq!(m.categories[&id(1)].version, 3);
    }

    #[test]
    fn the_update_body_is_as_llsd_without_the_asset() {
        let mut i = Item::read(None, &item(10, 1, "Note"));
        i.flags = 0x0102_0304;
        i.sale_type = 3;
        let b = i.update_body(Some(id(0xbeef)));
        assert!(!b.has("asset_id") && !b.has("shadow_id"));
        assert_eq!(b["hash_id"].as_uuid(), id(0xbeef));
        assert_eq!(b["type"].as_str(), "notecard");
        assert_eq!(b["inv_type"].as_str(), "notecard");
        assert_eq!(b["flags"].as_binary(), &[1, 2, 3, 4]);
        assert_eq!(b["sale_info"]["sale_type"].as_str(), "cntn");
        assert_eq!(b["permissions"]["base_mask"].as_i32(), 0x7fff_ffff);
        assert_eq!(b["thumbnail"]["asset_id"].as_uuid(), id(0x7000));
        assert!(b["favorite"]["toggled"].as_bool());
        let back = Item::read(None, &b);
        assert_eq!(back.flags, 0x0102_0304);
        assert_eq!(back.sale_type, 3);
        assert_eq!(back.asset_type, 7);
    }

    #[test]
    fn the_category_bodies_are_the_viewers() {
        let c = Category {
            id: id(2),
            parent: id(1),
            name: "Outfit".into(),
            kind: folder::OUTFIT,
            ..Category::default()
        };
        let b = c.as_llsd();
        assert_eq!(b["item_id"].as_uuid(), id(2));
        assert_eq!(b["type"].as_i32(), 47);
        assert!(!b.has("category_id"));
        let n = create_category_llsd(id(1), "New", -1);
        assert_eq!(n["category_id"].as_uuid(), Uuid::nil());
        assert_eq!(n["type_default"].as_i32(), -1);
    }

    #[test]
    fn protected_types_follow_the_viewers_table() {
        assert!(!is_protected_folder_type(-1));
        assert!(!is_protected_folder_type(47));
        assert!(!is_protected_folder_type(30));
        assert!(is_protected_folder_type(7));
        assert!(is_protected_folder_type(46));
        assert!(is_protected_folder_type(100));
    }

    #[test]
    fn shadow_ids_and_names_are_read_as_the_viewer_reads_them() {
        let a = id(0x1234);
        let shadowed = Uuid::from_u128(a.as_u128() ^ MAGIC_ID);
        let i = Item::read(
            None,
            &llsd_map! { "shadow_id" => shadowed, "name" => "a|b\tc" },
        );
        assert_eq!(i.asset_id, a);
        assert_eq!(i.name, "a b c");
    }
}
