//! Content made on another grid (Hypergrid): the visitor takes a box it made there into its
//! inventory and writes a notecard there, then goes home and uses both. The items land in the
//! home inventory; this checks whether the assets behind them came home too.
//!
//! A grid may keep content made there (Tranquillity: `[HGInventoryAccessModule]
//! OutboundPermission = false`, its default). It must then say so while the visitor is there: an
//! alert naming the item in double quotes. Each item must work at home exactly when the visitor
//! was not told it would not.

use super::Probe;
use crate::options::hg_region_name;
use ferro_client::Client;
use ferro_client::Event;
use ferro_client::inventory::InvItem;
use glam::Vec3;
use std::collections::HashMap;
use std::time::{Duration, Instant};
use uuid::Uuid;

const SETTLE: Duration = Duration::from_secs(5);

/// The alerts received since the last call, without waiting.
fn alerts_so_far(events: &mut tokio::sync::broadcast::Receiver<Event>) -> Vec<String> {
    use tokio::sync::broadcast::error::TryRecvError;
    let mut alerts = Vec::new();
    loop {
        match events.try_recv() {
            Ok(Event::Alert(message)) => alerts.push(message),
            Ok(_) | Err(TryRecvError::Lagged(_)) => {}
            Err(TryRecvError::Empty | TryRecvError::Closed) => return alerts,
        }
    }
}

/// The alert, if any, that names `name` in double quotes.
fn told_about<'a>(alerts: &'a [String], name: &str) -> Option<&'a str> {
    let quoted = format!("\"{name}\"");
    alerts
        .iter()
        .find(|a| a.contains(&quoted))
        .map(String::as_str)
}

/// An item used at home: it must work exactly when the visitor was not told abroad that it would
/// not. Returns the step's verdict and its note.
fn judged(worked: bool, told: Option<&str>, failure: String) -> (bool, String) {
    match (worked, told) {
        (true, None) => (true, String::new()),
        (false, Some(alert)) => (true, format!("as the other grid said: {alert}")),
        (true, Some(alert)) => (false, format!("works, though the other grid said: {alert}")),
        (false, None) => (false, format!("{failure}, and nothing said so abroad")),
    }
}

/// Every item in the bot's inventory, by id (the folders fetched a few at a time).
async fn all_items(client: &Client) -> HashMap<Uuid, InvItem> {
    let mut items = HashMap::new();
    let mut todo = vec![client.inventory_root()];
    while !todo.is_empty() {
        let batch: Vec<Uuid> = todo.drain(..todo.len().min(8)).collect();
        let Ok(folders) = client.fetch_folders(&batch).await else {
            break;
        };
        for f in folders {
            todo.extend(f.folders.iter().map(|s| s.id));
            for i in f.items {
                items.insert(i.id, i);
            }
        }
    }
    items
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
        let middle = Vec3::new(128.0, 128.0, 30.0);
        let me = client.state().agent_id;
        let before = all_items(client).await;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or_default();
        let note_name = format!("hg-note-{stamp}");
        let note_text = format!("written on {there} at {stamp}");
        let mut events = client.subscribe();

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

        // a box made there, taken into the inventory
        let t = Instant::now();
        let roots_before: std::collections::HashSet<Uuid> = client
            .root_objects()
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|r| r.full_id)
            .collect();
        let at = client.state().position + Vec3::new(3.0, 0.0, 0.0);
        let made = client.add_box(at, Vec3::new(1.0, 1.0, 0.5)).await;
        let mut the_box = None;
        while made.is_ok() && the_box.is_none() && t.elapsed() < Duration::from_secs(10) {
            tokio::time::sleep(Duration::from_millis(200)).await;
            let near: Vec<_> = client
                .root_objects()
                .await
                .unwrap_or_default()
                .into_iter()
                .filter(|r| !roots_before.contains(&r.full_id) && r.position.distance(at) < 3.0)
                .collect();
            if near.is_empty() {
                continue;
            }
            let _ = client
                .learn_objects(
                    near.iter().map(|r| r.full_id).collect(),
                    Duration::from_secs(3),
                )
                .await;
            the_box = client.root_objects().await.ok().and_then(|roots| {
                roots
                    .into_iter()
                    .find(|r| near.iter().any(|n| n.full_id == r.full_id) && r.owner == me)
            });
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
        let taken = client.derez(the_box.local_id, Uuid::nil()).await;
        let mut gone = false;
        while taken.is_ok() && t.elapsed() < Duration::from_secs(10) {
            tokio::time::sleep(Duration::from_millis(200)).await;
            gone = !client
                .root_objects()
                .await
                .unwrap_or_default()
                .iter()
                .any(|r| r.full_id == the_box.full_id);
            if gone {
                break;
            }
        }
        self.emit(
            client,
            "hgc-box-taken-abroad",
            gone,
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
        let alerts = alerts_so_far(&mut events);
        self.emit(
            client,
            "hgc-alerts-abroad",
            true,
            Instant::now(),
            if alerts.is_empty() {
                "none".into()
            } else {
                alerts.join(" | ")
            },
        );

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
            return;
        }
        tokio::time::sleep(SETTLE).await;

        // what came home: the new items, and whether their assets work here
        let t = Instant::now();
        let after = all_items(client).await;
        let new: Vec<&InvItem> = after
            .values()
            .filter(|i| !before.contains_key(&i.id))
            .collect();
        let object = new.iter().find(|i| i.asset_type == 6).copied().cloned();
        let card = new
            .iter()
            .find(|i| i.asset_type == 7 && i.name == note_name)
            .copied()
            .cloned();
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
            let roots_before: std::collections::HashSet<Uuid> = client
                .root_objects()
                .await
                .unwrap_or_default()
                .into_iter()
                .map(|r| r.full_id)
                .collect();
            let at = client.state().position + Vec3::new(3.0, 0.0, 0.0);
            let told = told_about(&alerts, &item.name);
            let asked = client.rez(item, at).await;
            let mut rezzed = None;
            while asked.is_ok() && rezzed.is_none() && t.elapsed() < Duration::from_secs(15) {
                tokio::time::sleep(Duration::from_millis(250)).await;
                rezzed = client
                    .root_objects()
                    .await
                    .unwrap_or_default()
                    .into_iter()
                    .find(|r| !roots_before.contains(&r.full_id) && r.position.distance(at) < 4.0);
            }
            let (ok, note) = judged(
                rezzed.is_some(),
                told,
                format!("nothing rezzed ({asked:?})"),
            );
            self.emit(client, "hgc-rez-at-home", ok, t, note);
            if let Some(r) = rezzed {
                let _ = client.delete_object(r.local_id).await;
            }
        }
        if let Some(item) = card {
            let t = Instant::now();
            let read = client.read_notecard(&item, "").await;
            let (ok, note) = judged(
                read.as_deref().is_ok_and(|s| s.contains(&note_text)),
                told_about(&alerts, &item.name),
                format!("{read:?}"),
            );
            self.emit(client, "hgc-notecard-read-at-home", ok, t, note);
        }
        self.after(client, "after-hgc").await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_item_works_at_home_exactly_when_nothing_said_it_would_not() {
        let alerts = vec![
            "Notecard updated".to_owned(),
            "This grid does not send content to other grids. \"Box\" is in your inventory, but \
             it will only work on this grid."
                .to_owned(),
        ];
        assert!(told_about(&alerts, "Box").is_some());
        assert!(told_about(&alerts, "Note").is_none());
        assert!(judged(true, None, String::new()).0, "sent home");
        assert!(
            judged(false, told_about(&alerts, "Box"), String::new()).0,
            "kept, and said so"
        );
        assert!(
            !judged(false, None, "lost".into()).0,
            "kept, and nothing said"
        );
        assert!(
            !judged(true, told_about(&alerts, "Box"), String::new()).0,
            "a wrong notice"
        );
    }
}
