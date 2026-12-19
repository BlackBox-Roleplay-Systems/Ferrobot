//! The bot's own objects, as a builder uses them: a box made near the bot, moved, taken into the
//! inventory, rezzed from it again and deleted; the object item worn and taken off; then a box
//! kept through a restart of the home region (the region stores its objects and loads them back).

use super::{Online, Probe, poll};
use ferro_client::Client;
use ferro_client::inventory::InvItem;
use ferro_client::objects::Root;
use glam::Vec3;
use std::collections::HashSet;
use std::time::{Duration, Instant};
use uuid::Uuid;

/// LLFolderType: the Objects folder, the Trash.
const OBJECTS: i32 = 6;
const TRASH: i32 = 14;
/// LLAssetType::AT_OBJECT.
const AT_OBJECT: i32 = 6;
/// How long the region may take to show a change of an object, or an item to appear.
const OBJECT_WAIT: Duration = Duration::from_secs(15);
/// How close a moved or reloaded object must be to where it should be.
const PLACE_TOLERANCE: f32 = 0.1;
/// How long the objects of a region just logged in to may take to come.
const RELOAD_WAIT: Duration = Duration::from_secs(30);

/// An attachment point's name (LLVOAvatar's attachment ids, avatar_lad.xml).
pub(super) fn point_name(point: u8) -> String {
    match point {
        1 => "chest".into(),
        2 => "skull".into(),
        5 => "left hand".into(),
        6 => "right hand".into(),
        p => format!("point {p}"),
    }
}

fn is_hand(point: u8) -> bool {
    matches!(point, 5 | 6)
}

/// The root object of this key, when the bot knows of it. A failed query is an error, not an
/// empty region.
pub(super) async fn root(client: &Client, id: Uuid) -> Result<Option<Root>, String> {
    let objects = client.root_objects().await.map_err(|e| e.to_string())?;
    Ok(objects.into_iter().find(|r| r.full_id == id))
}

/// A system folder of the root, by its preferred type.
pub(super) async fn system_folder(client: &Client, kind: i32) -> Option<Uuid> {
    client
        .folder_contents(client.inventory_root())
        .await
        .ok()?
        .folders
        .into_iter()
        .find(|f| f.type_default == kind)
        .map(|f| f.id)
}

/// The keys of the items in a folder. A failed fetch is an error, not an empty snapshot.
pub(super) async fn item_keys(client: &Client, folder: Uuid) -> Result<HashSet<Uuid>, String> {
    let contents = client
        .folder_contents(folder)
        .await
        .map_err(|e| e.to_string())?;
    Ok(contents.items.into_iter().map(|i| i.id).collect())
}

/// An item of this asset type in `folder` that was not among `before`, polled for `wait`.
pub(super) async fn new_item_in(
    client: &Client,
    folder: Uuid,
    before: &HashSet<Uuid>,
    asset_type: i32,
    wait: Duration,
) -> Result<Option<InvItem>, String> {
    super::poll_result(wait, Duration::from_millis(500), || async {
        let contents = client
            .folder_contents(folder)
            .await
            .map_err(|e| e.to_string())?;
        Ok(contents
            .items
            .into_iter()
            .find(|i| !before.contains(&i.id) && i.asset_type == asset_type))
    })
    .await
}

/// A new box of the bot's at `at` (ObjectAdd), once the region shows it and its properties name
/// the bot its owner.
pub(super) async fn new_box(client: &Client, at: Vec3) -> Result<Root, String> {
    let before: HashSet<Uuid> = client
        .root_objects()
        .await
        .map_err(|e| format!("the objects: {e}"))?
        .into_iter()
        .map(|r| r.full_id)
        .collect();
    client
        .add_box(at, Vec3::new(0.5, 0.5, 0.5))
        .await
        .map_err(|e| e.to_string())?;
    new_root_near(client, &before, at, Duration::from_secs(10))
        .await?
        .ok_or_else(|| "no box of the bot's came".into())
}

/// A root object of the bot's near `at`, not among `before`. Ambiguous or failed queries are
/// errors rather than permission to choose an arbitrary object.
async fn new_root_near(
    client: &Client,
    before: &HashSet<Uuid>,
    at: Vec3,
    wait: Duration,
) -> Result<Option<Root>, String> {
    let me = client.state().agent_id;
    super::poll_result(wait, Duration::from_millis(200), || async {
        let near: Vec<Root> = client
            .root_objects()
            .await
            .map_err(|e| e.to_string())?
            .into_iter()
            .filter(|r| !before.contains(&r.full_id) && r.position.distance(at) < 3.0)
            .collect();
        if near.len() > 1 {
            return Err("multiple new objects matched; refusing to choose one".into());
        }
        if near.is_empty() {
            return Ok(None);
        }
        let keys = near.iter().map(|r| r.full_id).collect();
        let _ = client.learn_objects(keys, Duration::from_secs(3)).await;
        let objects = client.root_objects().await.map_err(|e| e.to_string())?;
        Ok(objects
            .into_iter()
            .find(|r| near.iter().any(|n| n.full_id == r.full_id) && r.owner == me))
    })
    .await
}

/// Where the bot wears what came from this item, if it wears it.
async fn worn_point(client: &Client, item: Uuid) -> Option<u8> {
    client
        .worn()
        .await
        .ok()?
        .into_iter()
        .find(|w| w.item == item)
        .map(|w| w.point)
}

/// Wait until the object is gone from the region. A failed query never counts as proof of deletion.
async fn gone(client: &Client, id: Uuid, wait: Duration) -> Result<bool, String> {
    super::poll_result(wait, Duration::from_millis(200), || async {
        Ok(root(client, id).await?.is_none().then_some(()))
    })
    .await
    .map(|found| found.is_some())
}

/// Wait for several stable, non-flying samples before rezzing beside the avatar.
pub(super) async fn landed(client: &Client) -> bool {
    let mut last = client.state().position.z;
    let mut stable = 0;
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(10) {
        tokio::time::sleep(Duration::from_millis(500)).await;
        let state = client.state();
        let z = state.position.z;
        if state.flying {
            stable = 0;
        } else if (z - last).abs() < 0.05 {
            stable += 1;
            if stable >= 3 {
                return true;
            }
        } else {
            stable = 0;
        }
        last = z;
    }
    false
}

impl Probe {
    pub(super) async fn objects(&mut self, on: Online) -> Option<Online> {
        let client = on.client.clone();
        let home = self.opts.home.clone();
        let spot = self.spot();
        if !self.teleport(&client, "obj-setup", &home, spot).await {
            return Some(on);
        }
        if !landed(&client).await {
            self.emit(
                &client,
                "obj-setup",
                false,
                Instant::now(),
                "the avatar did not land".into(),
            );
            return Some(on);
        }
        let mut leftovers = Vec::new();
        self.objects_in_world(&client, &mut leftovers).await;
        if !leftovers.is_empty() {
            let _ = client.remove_items(leftovers).await;
        }
        self.objects_kept(on).await
    }

    /// Made, moved, taken, rezzed again, deleted, worn and taken off. The items it leaves (the
    /// object taken, a copy in the Trash) go into `leftovers`.
    async fn objects_in_world(&mut self, client: &Client, leftovers: &mut Vec<Uuid>) {
        // made
        let t = Instant::now();
        let at = client.state().position + Vec3::new(2.0, 0.0, 0.0);
        let the_box = match new_box(client, at).await {
            Ok(b) => b,
            Err(e) => {
                self.emit(client, "obj-rez", false, t, e);
                return;
            }
        };
        self.emit(
            client,
            "obj-rez",
            true,
            t,
            format!("at {:.2}", the_box.position),
        );

        // moved
        let t = Instant::now();
        let to = the_box.position + Vec3::new(0.0, 2.0, 0.5);
        let (ok, note) = match client.move_object(the_box.local_id, to).await {
            Err(e) => (false, e.to_string()),
            Ok(()) => {
                let there = super::poll_result(OBJECT_WAIT, Duration::from_millis(200), || async {
                    Ok(root(client, the_box.full_id)
                        .await?
                        .filter(|r| r.position.distance(to) < PLACE_TOLERANCE))
                })
                .await;
                match there {
                    Ok(Some(r)) => (true, format!("at {:.2}", r.position)),
                    Ok(None) => (
                        false,
                        format!(
                            "asked for {to:.2}, the region shows {}",
                            match root(client, the_box.full_id).await {
                                Ok(Some(r)) => format!("{:.2}", r.position),
                                Ok(None) => "no box".into(),
                                Err(e) => e,
                            }
                        ),
                    ),
                    Err(e) => (false, e),
                }
            }
        };
        self.emit(client, "obj-move", ok, t, note);

        // taken into the Objects folder, as the viewer's Take does
        let t = Instant::now();
        let Some(objects) = system_folder(client, OBJECTS).await else {
            self.emit(client, "obj-take", false, t, "no Objects folder".into());
            return;
        };
        let in_objects = match item_keys(client, objects).await {
            Ok(keys) => keys,
            Err(e) => {
                self.emit(client, "obj-take", false, t, e);
                return;
            }
        };
        let everything: HashSet<Uuid> = match super::hg_content::all_items(client).await {
            Ok(items) => items.into_keys().collect(),
            Err(e) => {
                self.emit(client, "obj-take", false, t, e);
                return;
            }
        };
        if let Err(e) = client.derez(the_box.local_id, objects).await {
            self.emit(client, "obj-take", false, t, e.to_string());
            return;
        }
        let taken = matches!(gone(client, the_box.full_id, OBJECT_WAIT).await, Ok(true));
        let item = match new_item_in(client, objects, &in_objects, AT_OBJECT, OBJECT_WAIT).await {
            Ok(item) => item,
            Err(e) => {
                self.emit(client, "obj-take", false, t, e);
                return;
            }
        };
        let (item, note) = match item {
            Some(i) => {
                let note = format!("item {} \"{}\" in Objects", i.id, i.name);
                (Some(i), note)
            }
            None => {
                // not where it was asked to go: anywhere else?
                let elsewhere = match super::hg_content::all_items(client).await {
                    Ok(items) => items
                        .into_values()
                        .find(|i| !everything.contains(&i.id) && i.asset_type == AT_OBJECT),
                    Err(e) => {
                        self.emit(client, "obj-take", false, t, e);
                        return;
                    }
                };
                match elsewhere {
                    Some(i) => {
                        let folder = client
                            .folder_name(i.parent)
                            .unwrap_or_else(|| i.parent.to_string());
                        let note = format!("the item went to {folder}, not Objects");
                        (Some(i), note)
                    }
                    None => (None, "no object item came".into()),
                }
            }
        };
        let note = if taken {
            note
        } else {
            format!("the box is still in the region; {note}")
        };
        self.emit(client, "obj-take", taken && item.is_some(), t, note);
        let Some(item) = item else {
            return;
        };
        leftovers.push(item.id);

        // rezzed again from the inventory
        let t = Instant::now();
        let before: HashSet<Uuid> = match client.root_objects().await {
            Ok(objects) => objects.into_iter().map(|r| r.full_id).collect(),
            Err(e) => {
                self.emit(client, "obj-rez-item", false, t, e.to_string());
                return;
            }
        };
        let at = client.state().position + Vec3::new(2.0, 1.0, 0.0);
        let asked = client.rez(item.clone(), at).await;
        let rezzed = match &asked {
            Ok(_) => match new_root_near(client, &before, at, OBJECT_WAIT).await {
                Ok(rezzed) => rezzed,
                Err(e) => {
                    self.emit(client, "obj-rez-item", false, t, e);
                    return;
                }
            },
            Err(_) => None,
        };
        // a copiable object leaves its item where it was
        let kept = client
            .inventory_item(item.id)
            .await
            .ok()
            .flatten()
            .is_some();
        let note = match (&asked, &rezzed) {
            (Err(e), _) => e.to_string(),
            (Ok(_), None) => "nothing rezzed".into(),
            (Ok(_), Some(r)) => format!(
                "at {:.2}; the item {}",
                r.position,
                if kept {
                    "stays in the inventory"
                } else {
                    "left the inventory"
                }
            ),
        };
        self.emit(client, "obj-rez-item", rezzed.is_some(), t, note);

        // deleted, to the Trash
        if let Some(r) = rezzed {
            let t = Instant::now();
            let trash = system_folder(client, TRASH).await;
            let in_trash = match trash {
                Some(f) => match item_keys(client, f).await {
                    Ok(keys) => keys,
                    Err(e) => {
                        self.emit(client, "obj-delete", false, t, e);
                        return;
                    }
                },
                None => HashSet::new(),
            };
            let (ok, note) = match client.delete_object(r.local_id).await {
                Err(e) => (false, e.to_string()),
                Ok(()) => {
                    let went = matches!(gone(client, r.full_id, OBJECT_WAIT).await, Ok(true));
                    let copy = match trash {
                        Some(f) => {
                            match new_item_in(
                                client,
                                f,
                                &in_trash,
                                AT_OBJECT,
                                Duration::from_secs(5),
                            )
                            .await
                            {
                                Ok(copy) => copy,
                                Err(e) => {
                                    self.emit(client, "obj-delete", false, t, e);
                                    return;
                                }
                            }
                        }
                        None => None,
                    };
                    let trash_note = match (&trash, &copy) {
                        (None, _) => "no Trash folder".to_owned(),
                        (Some(_), Some(c)) => format!("an item \"{}\" in the Trash", c.name),
                        (Some(_), None) => "no item in the Trash".to_owned(),
                    };
                    if let Some(c) = copy {
                        leftovers.push(c.id);
                    }
                    if went {
                        (true, trash_note)
                    } else {
                        (false, format!("the box is still there; {trash_note}"))
                    }
                }
            };
            self.emit(client, "obj-delete", ok, t, note);
        }

        // worn and taken off
        if !kept {
            self.emit(
                client,
                "obj-attach",
                false,
                Instant::now(),
                "the object item left the inventory when rezzed: nothing to wear".into(),
            );
            return;
        }
        let t = Instant::now();
        let (ok, note, worn) = match client.attach(item.id).await {
            Err(e) => (false, e.to_string(), false),
            Ok(()) => match poll(OBJECT_WAIT, Duration::from_millis(250), || {
                worn_point(client, item.id)
            })
            .await
            {
                Some(p) if is_hand(p) => (true, format!("worn on the {}", point_name(p)), true),
                Some(p) => (
                    true,
                    format!(
                        "worn on the {}: the box had no point of its own, the region chose",
                        point_name(p)
                    ),
                    true,
                ),
                None => (false, "not worn".into(), false),
            },
        };
        self.emit(client, "obj-attach", ok, t, note);
        if !worn {
            return;
        }
        let t = Instant::now();
        let (ok, note) = match client.detach(item.id).await {
            Err(e) => (false, e.to_string()),
            Ok(()) => {
                let off = poll(OBJECT_WAIT, Duration::from_millis(250), || async {
                    worn_point(client, item.id).await.is_none().then_some(())
                })
                .await
                .is_some();
                let back = client.inventory_item(item.id).await.ok().flatten();
                match (off, back) {
                    (false, _) => (false, "still worn".into()),
                    (true, None) => (false, "taken off, but the item is gone".into()),
                    (true, Some(i)) => (
                        true,
                        format!(
                            "the item is in {}",
                            client
                                .folder_name(i.parent)
                                .unwrap_or_else(|| i.parent.to_string())
                        ),
                    ),
                }
            }
        };
        self.emit(client, "obj-detach", ok, t, note);
    }

    /// A box left in the home region while it restarts: after the restart and a new login, it
    /// is where it was. Then it is deleted.
    async fn objects_kept(&mut self, on: Online) -> Option<Online> {
        let client = on.client.clone();
        let t = Instant::now();
        let at = client.state().position + Vec3::new(-2.0, 0.0, 0.0);
        let the_box = match new_box(&client, at).await {
            Ok(b) => b,
            Err(e) => {
                self.emit(&client, "obj-persist-rez", false, t, e);
                return Some(on);
            }
        };
        self.emit(
            &client,
            "obj-persist-rez",
            true,
            t,
            format!("{} at {:.2}", the_box.full_id, the_box.position),
        );
        let again = self.restart_home(on, "obj-persist-restart").await?;
        let client = again.client.clone();
        let t = Instant::now();
        let home = self.opts.home.clone();
        let found = if super::region_name(&client.state()) == home {
            match super::poll_result(RELOAD_WAIT, Duration::from_millis(500), || {
                root(&client, the_box.full_id)
            })
            .await
            {
                Ok(found) => found,
                Err(e) => {
                    self.emit(&client, "obj-persist-found", false, t, e);
                    return None;
                }
            }
        } else {
            None
        };
        let (ok, note) = match &found {
            _ if super::region_name(&client.state()) != home => (
                false,
                format!(
                    "the new login is in {}",
                    super::region_name(&client.state())
                ),
            ),
            None => (
                false,
                format!("no box {} after the restart", the_box.full_id),
            ),
            Some(r) if r.position.distance(the_box.position) < PLACE_TOLERANCE => {
                (true, format!("at {:.2}", r.position))
            }
            Some(r) => (
                false,
                format!(
                    "moved: was at {:.2}, now at {:.2}",
                    the_box.position, r.position
                ),
            ),
        };
        self.emit(&client, "obj-persist-kept", ok, t, note);
        if let Some(r) = found {
            let t = Instant::now();
            let trash = system_folder(&client, TRASH).await;
            let in_trash = match trash {
                Some(f) => match item_keys(&client, f).await {
                    Ok(keys) => keys,
                    Err(e) => {
                        self.emit(&client, "obj-persist-delete", false, t, e);
                        return None;
                    }
                },
                None => HashSet::new(),
            };
            let ok = client.delete_object(r.local_id).await.is_ok()
                && matches!(gone(&client, r.full_id, OBJECT_WAIT).await, Ok(true));
            self.emit(&client, "obj-persist-delete", ok, t, String::new());
            // the copy the delete left in the Trash goes for good
            if let Some(f) = trash {
                match new_item_in(&client, f, &in_trash, AT_OBJECT, Duration::from_secs(5)).await {
                    Ok(Some(c)) => {
                        let _ = client.remove_items(vec![c.id]).await;
                    }
                    Ok(None) => {}
                    Err(e) => {
                        self.emit(&client, "obj-persist-delete", false, t, e);
                        return None;
                    }
                }
            }
        }
        Some(again)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attachment_points_by_name() {
        assert_eq!(point_name(5), "left hand");
        assert_eq!(point_name(6), "right hand");
        assert_eq!(point_name(39), "point 39");
        assert!(is_hand(5) && is_hand(6) && !is_hand(2));
    }
}
