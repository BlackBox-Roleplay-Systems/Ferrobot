//! Content made on another grid (Hypergrid): the visitor takes a box it made there into its
//! inventory and writes a notecard there, then goes home and uses both. The items land in the
//! home inventory; this checks whether the assets behind them came home too.

use super::Probe;
use crate::options::hg_region_name;
use ferro_client::Client;
use ferro_client::inventory::InvItem;
use glam::Vec3;
use std::collections::HashMap;
use std::time::{Duration, Instant};
use uuid::Uuid;

const SETTLE: Duration = Duration::from_secs(5);

/// Every item in the bot's inventory, by id. Fetch errors and folder cycles are errors, not a
/// partial snapshot that could make unrelated items look new.
pub(super) async fn all_items(client: &Client) -> Result<HashMap<Uuid, InvItem>, String> {
    let mut items = HashMap::new();
    let mut seen = std::collections::HashSet::new();
    let root = client.inventory_root();
    seen.insert(root);
    let mut todo = vec![root];
    while !todo.is_empty() {
        let batch: Vec<Uuid> = todo.drain(..todo.len().min(8)).collect();
        let folders = client
            .fetch_folders(&batch)
            .await
            .map_err(|e| e.to_string())?;
        for f in folders {
            if !seen.insert(f.folder_id) {
                continue;
            }
            todo.extend(f.folders.iter().map(|s| s.id));
            for i in f.items {
                items.insert(i.id, i);
            }
        }
    }
    Ok(items)
}

impl Probe {
    pub(super) async fn hg_content(&mut self, client: &Client) {
        let o = self.opts.clone();
        let Some(address) = o.hg_region.clone() else {
            return;
        };
        let Some(there) = hg_region_name(&address).map(str::to_owned) else {
            return;
        };
        let middle = self.at(Vec3::new(128.0, 128.0, 30.0));
        let me = client.state().agent_id;
        let before = match all_items(client).await {
            Ok(items) => items,
            Err(e) => {
                self.emit(client, "hgc-items-before", false, Instant::now(), e);
                return;
            }
        };
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or_default();
        let note_name = format!("hg-note-{stamp}");
        let note_text = format!("written on {there} at {stamp}");

        if !self
            .teleport_via(
                client,
                &format!("hgc-tp-to-{there}"),
                &address,
                &there,
                middle,
            )
            .await
        {
            return;
        }
        tokio::time::sleep(SETTLE).await;
        let foreign_before = match all_items(client).await {
            Ok(items) => items,
            Err(e) => {
                self.emit(client, "hgc-items-foreign", false, Instant::now(), e);
                return;
            }
        };

        // a box made there, taken into the inventory
        let t = Instant::now();
        let roots_before: std::collections::HashSet<Uuid> = match client.root_objects().await {
            Ok(roots) => roots.into_iter().map(|r| r.full_id).collect(),
            Err(e) => {
                self.emit(client, "hgc-box-made-abroad", false, t, e.to_string());
                return;
            }
        };
        let at = client.state().position + Vec3::new(3.0, 0.0, 0.0);
        let made = client.add_box(at, Vec3::new(1.0, 1.0, 0.5)).await;
        let mut the_box = None;
        while made.is_ok() && the_box.is_none() && t.elapsed() < Duration::from_secs(10) {
            tokio::time::sleep(Duration::from_millis(200)).await;
            let near: Vec<_> = match client.root_objects().await {
                Ok(roots) => roots
                    .into_iter()
                    .filter(|r| !roots_before.contains(&r.full_id) && r.position.distance(at) < 3.0)
                    .collect(),
                Err(e) => {
                    self.emit(client, "hgc-box-made-abroad", false, t, e.to_string());
                    return;
                }
            };
            if near.is_empty() {
                continue;
            }
            let _ = client
                .learn_objects(
                    near.iter().map(|r| r.full_id).collect(),
                    Duration::from_secs(3),
                )
                .await;
            the_box = match client.root_objects().await {
                Ok(roots) => roots
                    .into_iter()
                    .find(|r| near.iter().any(|n| n.full_id == r.full_id) && r.owner == me),
                Err(e) => {
                    self.emit(client, "hgc-box-made-abroad", false, t, e.to_string());
                    return;
                }
            };
        }
        let Some(the_box) = the_box else {
            self.emit(client, "hgc-box-made-abroad", false, t, format!("{made:?}"));
            return;
        };
        self.emit(
            client,
            "hgc-box-made-abroad",
            true,
            t,
            the_box.full_id.to_string(),
        );
        let t = Instant::now();
        let mut inventory_events = client.subscribe();
        let mut taken_item_id = None;
        let taken = client.derez(the_box.local_id, Uuid::nil()).await;
        let mut gone = false;
        while taken.is_ok() && t.elapsed() < Duration::from_secs(10) {
            while let Ok(event) = inventory_events.try_recv() {
                if let ferro_client::Event::InventoryAdded(items) = event
                    && let Some(item) = items
                        .into_iter()
                        .find(|item| item.asset_type == 6 && !foreign_before.contains_key(&item.id))
                {
                    taken_item_id = Some(item.id);
                }
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
            match client.root_objects().await {
                Ok(roots) => {
                    gone = !roots.iter().any(|r| r.full_id == the_box.full_id);
                }
                Err(e) => {
                    self.emit(client, "hgc-box-taken-abroad", false, t, e.to_string());
                    return;
                }
            }
            if gone {
                break;
            }
        }
        if !gone || taken_item_id.is_none() {
            self.emit(
                client,
                "hgc-box-taken-abroad",
                false,
                t,
                format!("{taken:?}; the new inventory item was not identified"),
            );
            return;
        }
        self.emit(
            client,
            "hgc-box-taken-abroad",
            true,
            t,
            format!("{taken:?}"),
        );

        // a notecard written there
        let t = Instant::now();
        let note = client.create_notecard(&note_name, "", &note_text).await;
        self.emit(
            client,
            "hgc-notecard-written-abroad",
            note.is_ok(),
            t,
            format!("{note:?}"),
        );
        tokio::time::sleep(SETTLE).await;

        let home = o.home.clone();
        let back = format!("{}:{home}", o.home_gate());
        if !self
            .teleport_via(
                client,
                &format!("hgc-tp-home-to-{home}"),
                &back,
                &home,
                middle,
            )
            .await
        {
            self.stranded = true;
            return;
        }
        tokio::time::sleep(SETTLE).await;

        // what came home: the new items, and whether their assets work here
        let t = Instant::now();
        let after = match all_items(client).await {
            Ok(items) => items,
            Err(e) => {
                self.emit(client, "hgc-items-at-home", false, t, e);
                return;
            }
        };
        let new: Vec<&InvItem> = after
            .values()
            .filter(|i| !before.contains_key(&i.id))
            .collect();
        let object = new
            .iter()
            .find(|i| i.asset_type == 6 && Some(i.id) == taken_item_id)
            .copied()
            .cloned();
        let card = new
            .iter()
            .find(|i| i.asset_type == 7 && i.name == note_name)
            .copied()
            .cloned();
        if object.is_none() {
            self.emit(
                client,
                "hgc-items-at-home",
                false,
                t,
                "the taken object item could not be identified".into(),
            );
            return;
        }
        self.emit(
            client,
            "hgc-items-at-home",
            object.is_some() && card.is_some(),
            t,
            format!(
                "object item {:?} asset {:?}; notecard item {:?} asset {:?}",
                object.as_ref().map(|i| i.id),
                object.as_ref().map(|i| i.asset_id),
                card.as_ref().map(|i| i.id),
                card.as_ref().map(|i| i.asset_id)
            ),
        );

        if let Some(item) = object {
            let t = Instant::now();
            let roots_before: std::collections::HashSet<Uuid> = match client.root_objects().await {
                Ok(roots) => roots.into_iter().map(|r| r.full_id).collect(),
                Err(e) => {
                    self.emit(client, "hgc-rez-at-home", false, t, e.to_string());
                    return;
                }
            };
            let at = client.state().position + Vec3::new(3.0, 0.0, 0.0);
            let asked = client.rez(item, at).await;
            let mut rezzed = None;
            while asked.is_ok() && rezzed.is_none() && t.elapsed() < Duration::from_secs(15) {
                tokio::time::sleep(Duration::from_millis(250)).await;
                rezzed = match client.root_objects().await {
                    Ok(roots) => roots.into_iter().find(|r| {
                        !roots_before.contains(&r.full_id) && r.position.distance(at) < 4.0
                    }),
                    Err(e) => {
                        self.emit(client, "hgc-rez-at-home", false, t, e.to_string());
                        return;
                    }
                };
            }
            self.emit(
                client,
                "hgc-rez-at-home",
                rezzed.is_some(),
                t,
                if rezzed.is_some() {
                    String::new()
                } else {
                    format!("nothing rezzed ({asked:?})")
                },
            );
            if let Some(r) = rezzed {
                let _ = client.delete_object(r.local_id).await;
            }
        }
        if let Some(item) = card {
            let t = Instant::now();
            let read = client.read_notecard(&item, "").await;
            let ok = read.as_deref().is_ok_and(|s| s.contains(&note_text));
            self.emit(
                client,
                "hgc-notecard-read-at-home",
                ok,
                t,
                if ok {
                    String::new()
                } else {
                    format!("{read:?}")
                },
            );
        }
        self.after(client, "after-hgc").await;
    }
}
