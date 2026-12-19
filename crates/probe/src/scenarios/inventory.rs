//! The bot's inventory, as a resident keeps it: the system folders are there; a folder made and
//! put under another; notecards written into it, read, renamed, moved, thrown away and brought
//! back; a texture uploaded and its asset fetched back as it was sent. After a new login, all of
//! it is where it was left. Then the test folder goes to the Trash.

use super::objects::item_keys;
use super::{Online, Probe, poll};
use ferro_client::Client;
use ferro_client::inventory::InvItem;
use std::collections::HashSet;
use std::time::{Duration, Instant};
use uuid::Uuid;

/// The system folders a viewer needs (LLFolderType), by preferred type.
const NEEDED: [(i32, &str); 5] = [
    (6, "Objects"),
    (7, "Notecards"),
    (0, "Textures"),
    (14, "Trash"),
    (46, "Current Outfit"),
];
/// The others a viewer makes when they are missing (LLInventoryModel::createCommonSystemCategories).
const OTHERS: [(i32, &str); 12] = [
    (1, "Sounds"),
    (2, "Calling Cards"),
    (3, "Landmarks"),
    (5, "Clothing"),
    (10, "Scripts"),
    (13, "Body Parts"),
    (15, "Photo Album"),
    (16, "Lost And Found"),
    (20, "Animations"),
    (21, "Gestures"),
    (23, "Favorites"),
    (48, "My Outfits"),
];
/// LLAssetType: a notecard, a texture.
const AT_NOTECARD: i32 = 7;
const AT_TEXTURE: i32 = 0;
/// How long the inventory may take to show a change.
const CHANGE_WAIT: Duration = Duration::from_secs(10);
/// A texture of the probe's (a solid colour, JPEG 2000).
const TEXTURE: &[u8] = include_bytes!("../../fixtures/textures/aux1.j2k");

/// The names of the folders of `wanted` whose type is not among `present`.
fn missing<'a>(present: &[i32], wanted: &[(i32, &'a str)]) -> Vec<&'a str> {
    wanted
        .iter()
        .filter(|(t, _)| !present.contains(t))
        .map(|(_, n)| *n)
        .collect()
}

/// How a fetched asset differs from what was sent; `None` when it is the same.
fn compare_bytes(sent: &[u8], got: &[u8]) -> Option<String> {
    if sent == got {
        return None;
    }
    let first = sent.iter().zip(got).position(|(a, b)| a != b);
    Some(match first {
        Some(at) => format!(
            "{} bytes sent, {} fetched, the first difference at byte {at}",
            sent.len(),
            got.len()
        ),
        None => format!(
            "{} bytes sent, {} fetched, the same up to the shorter",
            sent.len(),
            got.len()
        ),
    })
}

/// What the test made, to find again after the new login.
struct Made {
    holder: Uuid,
    holder_name: String,
    folder: Uuid,
    folder_name: String,
    card: Option<(Uuid, String, String)>,
    restored: Option<Uuid>,
    texture: Option<Uuid>,
}

/// The folder's items, by key; `None` when it does not come.
async fn items_of(client: &Client, folder: Uuid) -> Option<Vec<InvItem>> {
    client.folder_contents(folder).await.ok().map(|c| c.items)
}

/// The subfolders' keys.
async fn folder_keys(client: &Client, folder: Uuid) -> Option<HashSet<Uuid>> {
    client
        .folder_contents(folder)
        .await
        .ok()
        .map(|c| c.folders.into_iter().map(|f| f.id).collect())
}

/// Wait until `folder` holds the item `item` (`true`) or does not (`false`).
async fn item_there(client: &Client, folder: Uuid, item: Uuid, wanted: bool) -> bool {
    poll(CHANGE_WAIT, Duration::from_millis(300), || async {
        let here = match item_keys(client, folder).await {
            Ok(keys) => keys.contains(&item),
            Err(_) => return None,
        };
        (here == wanted).then_some(())
    })
    .await
    .is_some()
}

impl Probe {
    pub(super) async fn inventory(&mut self, on: Online) -> Option<Online> {
        let client = on.client.clone();
        self.inv_system_folders(&client).await;
        let Some(made) = self.inv_make(&client).await else {
            return Some(on);
        };
        // a new login: everything where it was left
        self.logout(on).await;
        let again = self.login("inv-relog").await?;
        let client = again.client.clone();
        tokio::time::sleep(Duration::from_secs(2)).await;
        self.inv_after_relog(&client, &made).await;
        let t = Instant::now();
        let thrown = client.trash_folder_of(made.holder).await;
        let in_trash = match (&thrown, client.trash_folder().await) {
            (Ok(()), Ok(trash)) => poll(CHANGE_WAIT, Duration::from_millis(300), || async {
                folder_keys(&client, trash)
                    .await
                    .filter(|k| k.contains(&made.holder))
            })
            .await
            .is_some(),
            _ => false,
        };
        self.emit(
            &client,
            "inv-cleanup",
            in_trash,
            t,
            match thrown {
                Err(e) => e.to_string(),
                Ok(()) if !in_trash => "the folder is not in the Trash".into(),
                Ok(()) => String::new(),
            },
        );
        Some(again)
    }

    async fn inv_system_folders(&mut self, client: &Client) {
        let t = Instant::now();
        let root = client.inventory_root();
        let (ok, note) = match client.folder_contents(root).await {
            Err(e) => (false, format!("the root: {e}")),
            Ok(c) => {
                let types: Vec<i32> = c.folders.iter().map(|f| f.type_default).collect();
                let needed = missing(&types, &NEEDED);
                let others = missing(&types, &OTHERS);
                let mut note = Vec::new();
                if !needed.is_empty() {
                    note.push(format!("missing: {}", needed.join(", ")));
                }
                if !others.is_empty() {
                    note.push(format!("also missing: {}", others.join(", ")));
                }
                (needed.is_empty(), note.join("; "))
            }
        };
        self.emit(client, "inv-system-folders", ok, t, note);
    }

    /// The folders and items, made and changed. `None` when the test folders could not be made.
    async fn inv_make(&mut self, client: &Client) -> Option<Made> {
        let root = client.inventory_root();
        let tag = format!(
            "{} {:04x}",
            self.round,
            (Uuid::new_v4().as_u128() & 0xffff) as u16
        );

        // two folders: the test folder, put under the holder
        let t = Instant::now();
        let holder_name = format!("Probe inv holder {tag}");
        let folder_name = format!("Probe inv {tag}");
        let made = async {
            let holder = client.create_folder(root, &holder_name).await?;
            let folder = client.create_folder(root, &folder_name).await?;
            Ok::<_, ferro_client::ClientError>((holder, folder))
        }
        .await;
        let (holder, folder) = match made {
            Ok(ids) => ids,
            Err(e) => {
                self.emit(client, "inv-folder-create", false, t, e.to_string());
                return None;
            }
        };
        let both = poll(CHANGE_WAIT, Duration::from_millis(300), || async {
            folder_keys(client, root)
                .await
                .filter(|k| k.contains(&holder) && k.contains(&folder))
        })
        .await
        .is_some();
        self.emit(
            client,
            "inv-folder-create",
            both,
            t,
            if both {
                String::new()
            } else {
                "the new folders are not in the root".into()
            },
        );
        if !both {
            return None;
        }
        // renamed where it is
        let t = Instant::now();
        let renamed = format!("Probe inv renamed {tag}");
        let record = client
            .folder_contents(root)
            .await
            .ok()
            .and_then(|c| c.folders.into_iter().find(|f| f.id == folder));
        let (ok, note) = match record {
            None => (false, "the folder is not in the root".to_owned()),
            Some(f) => match client.rename_folder(&f, &renamed).await {
                Err(e) => (false, e.to_string()),
                Ok(()) => {
                    let named = poll(CHANGE_WAIT, Duration::from_millis(300), || async {
                        client
                            .folder_contents(root)
                            .await
                            .ok()?
                            .folders
                            .into_iter()
                            .find(|f| f.id == folder && f.name == renamed)
                    })
                    .await;
                    match named {
                        Some(f) if f.type_default == -1 => (true, String::new()),
                        Some(f) => (false, format!("renamed, its type now {}", f.type_default)),
                        None => (false, "the name did not change".into()),
                    }
                }
            },
        };
        self.emit(client, "inv-folder-rename", ok, t, note);
        let folder_name = if ok { renamed } else { folder_name };

        let t = Instant::now();
        let (ok, note) = match client.move_folder(folder, holder).await {
            Err(e) => (false, e.to_string()),
            Ok(()) => {
                let moved = poll(CHANGE_WAIT, Duration::from_millis(300), || async {
                    let under = folder_keys(client, holder).await?.contains(&folder);
                    let left = !folder_keys(client, root).await?.contains(&folder);
                    (under && left).then_some(())
                })
                .await
                .is_some();
                (
                    moved,
                    if moved {
                        String::new()
                    } else {
                        "not under the holder, or still in the root".into()
                    },
                )
            }
        };
        self.emit(client, "inv-folder-move", ok, t, note);
        let mut made = Made {
            holder,
            holder_name,
            folder,
            folder_name,
            card: None,
            restored: None,
            texture: None,
        };

        // a notecard, written, moved into the test folder and read
        let t = Instant::now();
        let card_name = format!("Probe card {tag}");
        let card_text = format!("Written by ferro-probe, round {tag}.\nA second line.");
        let card = match client.create_notecard(&card_name, "", &card_text).await {
            Ok(id) => id,
            Err(e) => {
                self.emit(client, "inv-notecard-create", false, t, e.to_string());
                return Some(made);
            }
        };
        let from = client
            .inventory_item(card)
            .await
            .ok()
            .flatten()
            .map(|i| i.parent);
        self.emit(
            client,
            "inv-notecard-create",
            from.is_some(),
            t,
            match from {
                Some(f) => format!(
                    "in {}",
                    client.folder_name(f).unwrap_or_else(|| f.to_string())
                ),
                None => "the item is not in the inventory".into(),
            },
        );
        let Some(from) = from else {
            return Some(made);
        };
        let t = Instant::now();
        let (ok, note) = match client.move_item(card, folder, None).await {
            Err(e) => (false, e.to_string()),
            Ok(()) => {
                let there = item_there(client, folder, card, true).await;
                let left = item_there(client, from, card, false).await;
                (
                    there && left,
                    match (there, left) {
                        (true, true) => String::new(),
                        (false, _) => "not in the test folder".into(),
                        (true, false) => "in the test folder, and still where it was".into(),
                    },
                )
            }
        };
        self.emit(client, "inv-item-move", ok, t, note);
        let t = Instant::now();
        let item = client.inventory_item(card).await.ok().flatten();
        let read = match &item {
            Some(i) => client.read_notecard(i, "").await.map_err(|e| e.to_string()),
            None => Err("the item is gone".into()),
        };
        let ok = read.as_deref().is_ok_and(|s| s == card_text);
        self.emit(
            client,
            "inv-notecard-read",
            ok,
            t,
            match &read {
                Ok(_) if ok => String::new(),
                Ok(s) => format!("other text: {s:?}"),
                Err(e) => e.clone(),
            },
        );

        // renamed where it is
        let t = Instant::now();
        let new_name = format!("Probe card renamed {tag}");
        let (ok, note) = match client.rename_item(card, &new_name).await {
            Err(e) => (false, e.to_string()),
            Ok(()) => {
                let named = poll(CHANGE_WAIT, Duration::from_millis(300), || async {
                    client
                        .inventory_item(card)
                        .await
                        .ok()
                        .flatten()
                        .filter(|i| i.name == new_name)
                })
                .await;
                match named {
                    Some(i) if i.parent == folder => (true, String::new()),
                    Some(_) => (false, "renamed, but moved out of its folder".into()),
                    None => (false, "the name did not change".into()),
                }
            }
        };
        self.emit(client, "inv-item-rename", ok, t, note);
        made.card = Some((card, new_name, card_text));

        // a second notecard thrown away, found in the Trash, and brought back
        let t = Instant::now();
        let spare = match client
            .create_notecard(&format!("Probe card spare {tag}"), "", "Thrown away.")
            .await
        {
            Ok(id) => id,
            Err(e) => {
                self.emit(client, "inv-item-trash", false, t, e.to_string());
                return Some(made);
            }
        };
        let _ = client.move_item(spare, folder, None).await;
        item_there(client, folder, spare, true).await;
        let t = Instant::now();
        let trash = client.trash_folder().await;
        let thrown = client.trash_item(spare).await;
        let (ok, note) = match (&trash, &thrown) {
            (Err(e), _) | (_, Err(e)) => (false, e.to_string()),
            (Ok(trash), Ok(())) => {
                let in_trash = item_there(client, *trash, spare, true).await;
                let left = item_there(client, folder, spare, false).await;
                (
                    in_trash && left,
                    match (in_trash, left) {
                        (true, true) => String::new(),
                        (false, _) => "not in the Trash".into(),
                        (true, false) => "in the Trash, and still in its folder".into(),
                    },
                )
            }
        };
        self.emit(client, "inv-item-trash", ok, t, note);
        if let Ok(trash) = trash {
            let t = Instant::now();
            let (ok, note) = match client.move_item(spare, folder, None).await {
                Err(e) => (false, e.to_string()),
                Ok(()) => {
                    let back = item_there(client, folder, spare, true).await;
                    let left = item_there(client, trash, spare, false).await;
                    (
                        back && left,
                        match (back, left) {
                            (true, true) => String::new(),
                            (false, _) => "not back in its folder".into(),
                            (true, false) => "back, and still in the Trash".into(),
                        },
                    )
                }
            };
            self.emit(client, "inv-item-restore", ok, t, note);
            if ok {
                made.restored = Some(spare);
            }
        }

        // a texture uploaded into the test folder, its asset fetched back
        let t = Instant::now();
        let name = format!("Probe texture {tag}");
        match client.upload_texture(folder, &name, TEXTURE.to_vec()).await {
            Err(e) => {
                self.emit(client, "inv-texture-upload", false, t, e.to_string());
            }
            Ok(up) => {
                let there = item_there(client, folder, up.item, true).await;
                self.emit(
                    client,
                    "inv-texture-upload",
                    there,
                    t,
                    if there {
                        format!("asset {}, cost {}", up.asset, up.cost)
                    } else {
                        "no item in the test folder".into()
                    },
                );
                let t = Instant::now();
                let (ok, note) = match client.viewer_asset("texture_id", up.asset).await {
                    Err(e) => (false, e.to_string()),
                    Ok(got) => match compare_bytes(TEXTURE, &got) {
                        None => (true, format!("{} bytes, the same", got.len())),
                        Some(d) => (false, d),
                    },
                };
                self.emit(client, "inv-texture-fetch", ok, t, note);
                if there {
                    made.texture = Some(up.item);
                }
            }
        }
        Some(made)
    }

    /// After a new login: the holder in the root, the test folder under it, the items in it
    /// with their names, the notecard's text.
    async fn inv_after_relog(&mut self, client: &Client, made: &Made) {
        let root = client.inventory_root();
        let t = Instant::now();
        let holder = client
            .folder_contents(root)
            .await
            .ok()
            .and_then(|c| c.folders.into_iter().find(|f| f.id == made.holder));
        let folder = client
            .folder_contents(made.holder)
            .await
            .ok()
            .and_then(|c| c.folders.into_iter().find(|f| f.id == made.folder));
        let mut wrong = Vec::new();
        match &holder {
            None => wrong.push("the holder is not in the root".to_owned()),
            Some(f) if f.name != made.holder_name => {
                wrong.push(format!("the holder is named {:?}", f.name))
            }
            Some(_) => {}
        }
        match &folder {
            None => wrong.push("the test folder is not under the holder".to_owned()),
            Some(f) if f.name != made.folder_name => {
                wrong.push(format!("the test folder is named {:?}", f.name))
            }
            Some(_) => {}
        }
        self.emit(
            client,
            "inv-relog-folders",
            wrong.is_empty(),
            t,
            wrong.join("; "),
        );

        let t = Instant::now();
        let items = items_of(client, made.folder).await.unwrap_or_default();
        let find = |id: Uuid| items.iter().find(|i| i.id == id);
        let mut wrong = Vec::new();
        if let Some((card, name, _)) = &made.card {
            match find(*card) {
                None => wrong.push("the notecard is not in the test folder".to_owned()),
                Some(i) if &i.name != name => wrong.push(format!("the notecard is {:?}", i.name)),
                Some(i) if i.asset_type != AT_NOTECARD => {
                    wrong.push(format!("the notecard's type is {}", i.asset_type))
                }
                Some(_) => {}
            }
        }
        if let Some(spare) = made.restored
            && find(spare).is_none()
        {
            wrong.push("the notecard brought back from the Trash is not there".to_owned());
        }
        if let Some(tex) = made.texture {
            match find(tex) {
                None => wrong.push("the texture is not there".to_owned()),
                Some(i) if i.asset_type != AT_TEXTURE => {
                    wrong.push(format!("the texture's type is {}", i.asset_type))
                }
                Some(_) => {}
            }
        }
        self.emit(
            client,
            "inv-relog-items",
            wrong.is_empty(),
            t,
            format!(
                "{} items{}{}",
                items.len(),
                if wrong.is_empty() { "" } else { "; " },
                wrong.join("; ")
            ),
        );

        if let Some((card, _, text)) = &made.card {
            let t = Instant::now();
            let read = match find(*card) {
                Some(i) => client.read_notecard(i, "").await.map_err(|e| e.to_string()),
                None => Err("no notecard".into()),
            };
            let ok = read.as_deref().is_ok_and(|s| s == text);
            self.emit(
                client,
                "inv-relog-notecard",
                ok,
                t,
                match &read {
                    Ok(_) if ok => String::new(),
                    Ok(s) => format!("other text: {s:?}"),
                    Err(e) => e.clone(),
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_system_folders_by_type() {
        let present = [6, 7, 0, 14];
        assert_eq!(missing(&present, &NEEDED), vec!["Current Outfit"]);
        assert!(missing(&[6, 7, 0, 14, 46], &NEEDED).is_empty());
        assert_eq!(missing(&[], &NEEDED).len(), NEEDED.len());
    }

    #[test]
    fn fetched_bytes_compared() {
        assert_eq!(compare_bytes(b"abc", b"abc"), None);
        assert_eq!(
            compare_bytes(b"abcd", b"abXd").as_deref(),
            Some("4 bytes sent, 4 fetched, the first difference at byte 2")
        );
        assert_eq!(
            compare_bytes(b"abcd", b"ab").as_deref(),
            Some("4 bytes sent, 2 fetched, the same up to the shorter")
        );
    }
}
