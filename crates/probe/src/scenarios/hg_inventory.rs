//! A Hypergrid visitor's own inventory, used over UDP in a region of another grid: an object
//! from My Suitcase rezzed and worn, a notecard copied and moved between two folders of its own,
//! a notecard and a script dropped into a box of its own there; then inventory offers between the
//! visitor and a resident of that grid (`--hg-partner`), both ways, accepted and declined.
//!
//! The items are made at home in a folder of My Suitcase, the only part of the inventory the
//! other grid sees when the home grid runs HGSuitcaseInventoryService (the default). The region
//! there reaches them through its HGInventoryBroker, under the visitor's own key.

use super::objects::new_box;
use super::social::{im_from, next, tag};
use super::{Probe, poll};
use crate::options::hg_region_name;
use ferro_client::events::dialog;
use ferro_client::inventory::InvItem;
use ferro_client::{Client, Event};
use glam::Vec3;
use std::collections::HashSet;
use std::time::{Duration, Instant};
use uuid::Uuid;

/// After a Hypergrid teleport, before the first request: the regions settle the arrival.
const SETTLE: Duration = Duration::from_secs(5);
/// How long an inventory change, an object or an offer may take: abroad the inventory is
/// served by the home grid.
const WAIT: Duration = Duration::from_secs(20);
/// LLAssetType: AT_OBJECT, AT_NOTECARD.
const AT_OBJECT: i32 = 6;
const AT_NOTECARD: i32 = 7;
/// LLFolderType: FT_TRASH, FT_MY_SUITCASE.
const FT_TRASH: i32 = 14;
const FT_MY_SUITCASE: i32 = 100;

/// The items made at home for the trip.
struct Kit {
    test: Uuid,
    a: Uuid,
    b: Uuid,
    suitcase: Uuid,
    object: InvItem,
    card: InvItem,
    script: InvItem,
}

/// The item an inventory offer names in its binary bucket: the asset type, then the item's key.
fn offered(bucket: &[u8]) -> Option<Uuid> {
    Uuid::from_slice(bucket.get(1..17)?).ok()
}

/// The items of a folder; empty when it does not come.
async fn items_in(client: &Client, folder: Uuid) -> Vec<InvItem> {
    client
        .folder_contents(folder)
        .await
        .map(|c| c.items)
        .unwrap_or_default()
}

/// A new item of this type and name in `folder`, polled for `wait`.
async fn new_in(
    client: &Client,
    folder: Uuid,
    before: &HashSet<Uuid>,
    asset_type: i32,
    name: &str,
) -> Option<InvItem> {
    poll(WAIT, Duration::from_millis(500), || async {
        items_in(client, folder)
            .await
            .into_iter()
            .find(|i| !before.contains(&i.id) && i.asset_type == asset_type && i.name == name)
    })
    .await
}

/// A root object of the bot's near `at` that was not among `before`.
async fn rezzed_near(client: &Client, before: &HashSet<Uuid>, at: Vec3) -> Option<(Uuid, u32)> {
    poll(
        Duration::from_secs(15),
        Duration::from_millis(250),
        || async {
            client
                .root_objects()
                .await
                .ok()?
                .into_iter()
                .find(|r| !before.contains(&r.full_id) && r.position.distance(at) < 4.0)
                .map(|r| (r.full_id, r.local_id))
        },
    )
    .await
}

/// The root objects the bot knows of, by key.
async fn roots(client: &Client) -> HashSet<Uuid> {
    client
        .root_objects()
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|r| r.full_id)
        .collect()
}

/// Where an item is, as a short note, and whether that folder is a Trash folder.
async fn whereabouts(
    client: &Client,
    item: Uuid,
    tops: &[Uuid],
) -> (Option<InvItem>, bool, String) {
    let Ok(Some(i)) = client.inventory_item(item).await else {
        return (None, false, "not in the inventory".into());
    };
    let mut trash = false;
    let mut name = client.folder_name(i.parent);
    for top in tops {
        if let Ok(c) = client.folder_contents(*top).await
            && let Some(f) = c.folders.iter().find(|f| f.id == i.parent)
        {
            trash = f.type_default == FT_TRASH;
            name = Some(f.name.clone());
            break;
        }
    }
    let note = format!("in {}", name.unwrap_or_else(|| i.parent.to_string()));
    (Some(i), trash, note)
}

impl Probe {
    pub(super) async fn hg_inventory(&mut self, client: &Client) {
        let o = self.opts.clone();
        let (Some(address), Some(partner_name), Some(other_login)) = (
            o.hg_region.clone(),
            o.hg_partner.clone(),
            o.hg_login_uri.clone(),
        ) else {
            return;
        };
        let Some(there) = hg_region_name(&address).map(str::to_owned) else {
            return;
        };
        let tag = tag(self.round);
        let middle = Vec3::new(128.0, 128.0, 30.0);

        // 1. at home: a folder of My Suitcase with two subfolders, an object, a notecard and a
        //    script in the first
        let Some(kit) = self.hgi_kit(client, &tag).await else {
            return;
        };

        // 2. the partner logs in to its own grid, at the region the bot will visit
        let Some(partner) = self
            .login_at("hgi-partner-login", &other_login, &partner_name, &there)
            .await
        else {
            self.hgi_cleanup(client, &kit, &[]).await;
            return;
        };
        let p = partner.client.clone();

        // 3. the bot goes there as a visitor, beside the partner
        let mut received = Vec::new();
        if self
            .teleport_via(
                client,
                &format!("hgi-tp-to-{there}"),
                &address,
                &there,
                Vec3::new(130.0, 128.0, 30.0),
            )
            .await
        {
            tokio::time::sleep(SETTLE).await;
            self.hgi_abroad(client, &kit, &tag).await;
            self.hgi_offers(client, &p, &kit, &tag, &mut received).await;
            let back = format!("{}:{}", o.home_gate(), o.home);
            if !self
                .teleport_via(
                    client,
                    &format!("hgi-tp-home-to-{}", o.home),
                    &back,
                    &o.home,
                    middle,
                )
                .await
            {
                self.logout(partner).await;
                return;
            }
            tokio::time::sleep(SETTLE).await;
        }
        self.logout(partner).await;
        self.hgi_cleanup(client, &kit, &received).await;
    }

    /// The test folder and its items, made at home.
    async fn hgi_kit(&mut self, client: &Client, tag: &str) -> Option<Kit> {
        let t = Instant::now();
        let made = async {
            let root = client.inventory_root();
            let suitcase = client
                .folder_contents(root)
                .await
                .map_err(|e| format!("the root: {e}"))?
                .folders
                .into_iter()
                .find(|f| f.type_default == FT_MY_SUITCASE)
                .map(|f| f.id)
                .ok_or("no My Suitcase folder")?;
            let test = client
                .create_folder(suitcase, &format!("Probe HGI {tag}"))
                .await
                .map_err(|e| format!("the test folder: {e}"))?;
            let a = client
                .create_folder(test, "Probe HGI A")
                .await
                .map_err(|e| format!("folder A: {e}"))?;
            let b = client
                .create_folder(test, "Probe HGI B")
                .await
                .map_err(|e| format!("folder B: {e}"))?;
            // the object: a box made here and taken into folder A
            let at = client.state().position + Vec3::new(2.0, 0.0, 0.0);
            let the_box = new_box(client, at).await?;
            let before: HashSet<Uuid> = items_in(client, a).await.iter().map(|i| i.id).collect();
            client
                .derez(the_box.local_id, a)
                .await
                .map_err(|e| format!("take the box: {e}"))?;
            let object = poll(WAIT, Duration::from_millis(500), || async {
                items_in(client, a)
                    .await
                    .into_iter()
                    .find(|i| !before.contains(&i.id) && i.asset_type == AT_OBJECT)
            })
            .await
            .ok_or("the box taken did not come into folder A")?;
            let name = format!("Probe HGI note {tag}");
            let card = client
                .create_notecard(&name, "", &format!("A notecard of the probe, {tag}."))
                .await
                .map_err(|e| format!("the notecard: {e}"))?;
            client
                .move_item(card, a, None)
                .await
                .map_err(|e| format!("move the notecard: {e}"))?;
            let card = poll(WAIT, Duration::from_millis(500), || async {
                items_in(client, a).await.into_iter().find(|i| i.id == card)
            })
            .await
            .ok_or("the notecard did not come into folder A")?;
            let script = client
                .create_script(a, &format!("Probe HGI script {tag}"))
                .await
                .map_err(|e| format!("the script: {e}"))?;
            let script = poll(WAIT, Duration::from_millis(500), || async {
                items_in(client, a)
                    .await
                    .into_iter()
                    .find(|i| i.id == script)
            })
            .await
            .ok_or("the script did not come into folder A")?;
            Ok::<_, String>(Kit {
                test,
                a,
                b,
                suitcase,
                object,
                card,
                script,
            })
        }
        .await;
        match made {
            Ok(kit) => {
                self.emit(
                    client,
                    "hgi-home-kit",
                    true,
                    t,
                    "an object, a notecard and a script in a folder of My Suitcase".into(),
                );
                Some(kit)
            }
            Err(e) => {
                self.emit(client, "hgi-home-kit", false, t, e);
                None
            }
        }
    }

    /// The visitor's own items, used over UDP in the other grid's region.
    async fn hgi_abroad(&mut self, client: &Client, kit: &Kit, tag: &str) {
        // the folders, as the legacy fetch capabilities serve them there
        let t = Instant::now();
        let seen = items_in(client, kit.a).await;
        let one = client.inventory_item(kit.card.id).await;
        let all = [kit.object.id, kit.card.id, kit.script.id]
            .iter()
            .all(|id| seen.iter().any(|i| i.id == *id));
        self.emit(
            client,
            "hgi-fetch",
            all && matches!(one, Ok(Some(_))),
            t,
            format!(
                "folder A: {} items, the three made at home {}; FetchInventory2 of the notecard {}",
                seen.len(),
                if all { "seen" } else { "not all seen" },
                match &one {
                    Ok(Some(_)) => "found".to_owned(),
                    Ok(None) => "none".to_owned(),
                    Err(e) => e.to_string(),
                }
            ),
        );

        // RezObject: the object of folder A rezzed beside the visitor
        let t = Instant::now();
        let before = roots(client).await;
        let at = client.state().position + Vec3::new(3.0, 0.0, 0.0);
        let asked = client.rez(kit.object.clone(), at).await;
        let rezzed = match &asked {
            Ok(_) => rezzed_near(client, &before, at).await,
            Err(_) => None,
        };
        self.emit(
            client,
            "hgi-rez",
            rezzed.is_some(),
            t,
            match &rezzed {
                Some((id, _)) => format!("rezzed {id}"),
                None => format!("nothing rezzed ({asked:?})"),
            },
        );
        if let Some((_, local)) = rezzed {
            let _ = client.delete_object(local).await;
        }

        // RezSingleAttachmentFromInv: the same object worn, then taken off (no Current Outfit
        // Folder link: the other grid serves none of the visitor's, see ais-hg-fetch-cof)
        let t = Instant::now();
        let worn_at = |client: &Client, item: Uuid| {
            let client = client.clone();
            async move {
                client
                    .worn()
                    .await
                    .ok()?
                    .into_iter()
                    .find(|w| w.item == item)
                    .map(|w| w.point)
            }
        };
        let asked = client.attach_unlinked(&kit.object).await;
        let point = match &asked {
            Ok(()) => {
                poll(WAIT, Duration::from_millis(250), || {
                    worn_at(client, kit.object.id)
                })
                .await
            }
            Err(_) => None,
        };
        self.emit(
            client,
            "hgi-attach",
            point.is_some(),
            t,
            match point {
                Some(p) => format!("worn on point {p}"),
                None => format!("not worn ({asked:?})"),
            },
        );
        if point.is_some() {
            let t = Instant::now();
            let asked = client.detach_unlinked(kit.object.id).await;
            let off = poll(WAIT, Duration::from_millis(250), || async {
                worn_at(client, kit.object.id).await.is_none().then_some(())
            })
            .await
            .is_some();
            self.emit(
                client,
                "hgi-detach",
                asked.is_ok() && off,
                t,
                if off {
                    String::new()
                } else {
                    format!("still worn ({asked:?})")
                },
            );
        }

        // CopyInventoryItem: the notecard copied into folder B
        let t = Instant::now();
        let copy_name = format!("Probe HGI copy {tag}");
        let in_b: HashSet<Uuid> = items_in(client, kit.b).await.iter().map(|i| i.id).collect();
        let asked = client.copy_item(kit.card.id, kit.b, Some(&copy_name)).await;
        let copy = match &asked {
            Ok(()) => new_in(client, kit.b, &in_b, AT_NOTECARD, &copy_name).await,
            Err(_) => None,
        };
        self.emit(
            client,
            "hgi-copy",
            copy.is_some(),
            t,
            match &copy {
                Some(c) => format!("the copy {} in folder B", c.id),
                None => format!("no copy in folder B ({asked:?})"),
            },
        );

        // MoveInventoryItem: an item of folder B (the copy, else the notecard of folder A)
        // moved to the test folder
        let t = Instant::now();
        let (moved, from) = match &copy {
            Some(c) => (c.id, kit.b),
            None => (kit.card.id, kit.a),
        };
        let asked = client.move_item(moved, kit.test, None).await;
        let arrived = poll(WAIT, Duration::from_millis(500), || async {
            items_in(client, kit.test)
                .await
                .iter()
                .any(|i| i.id == moved)
                .then_some(())
        })
        .await
        .is_some();
        let left = !items_in(client, from).await.iter().any(|i| i.id == moved);
        self.emit(
            client,
            "hgi-move",
            asked.is_ok() && arrived && left,
            t,
            format!(
                "{} {}: in the test folder {arrived}, gone from where it was {left}",
                if copy.is_some() {
                    "the copy"
                } else {
                    "the notecard"
                },
                moved
            ),
        );

        // UpdateTaskInventory and RezScript: a notecard and a script dropped into a box of the
        // visitor's made there
        let t = Instant::now();
        let at = client.state().position + Vec3::new(-2.0, 0.0, 0.0);
        let the_box = match new_box(client, at).await {
            Ok(b) => b,
            Err(e) => {
                self.emit(
                    client,
                    "hgi-drop-notecard",
                    false,
                    t,
                    format!("the box: {e}"),
                );
                return;
            }
        };
        for (what, item) in [
            ("hgi-drop-notecard", &kit.card),
            ("hgi-drop-script", &kit.script),
        ] {
            let t = Instant::now();
            let asked = client
                .give_to_object(the_box.local_id, item.clone(), false)
                .await;
            let inside = match &asked {
                Ok(()) => {
                    poll(WAIT, Duration::from_millis(500), || async {
                        client
                            .task_inventory(the_box.local_id, the_box.full_id)
                            .await
                            .ok()?
                            .into_iter()
                            .find(|i| i.name == item.name)
                    })
                    .await
                }
                Err(_) => None,
            };
            self.emit(
                client,
                what,
                inside.is_some(),
                t,
                match &inside {
                    Some(i) => format!("in the box, owner {}", i.owner_id),
                    None => format!("not in the box ({asked:?})"),
                },
            );
        }
        let _ = client.delete_object(the_box.local_id).await;
    }

    /// Inventory offers between the visitor and the partner, both ways, accepted and declined.
    async fn hgi_offers(
        &mut self,
        bot: &Client,
        partner: &Client,
        kit: &Kit,
        tag: &str,
        received: &mut Vec<Uuid>,
    ) {
        let bot_tops = [kit.suitcase, bot.inventory_root()];
        let partner_tops = [partner.inventory_root()];
        // the partner gives the visitor a notecard of its own grid
        for accept in [true, false] {
            let word = if accept { "accept" } else { "decline" };
            let t = Instant::now();
            let name = format!("Probe HGI gift {word} {tag}");
            let card = match partner
                .create_notecard(&name, "", &format!("A gift to a visitor, {tag}."))
                .await
            {
                Ok(c) => c,
                Err(e) => {
                    self.emit(
                        partner,
                        &format!("hgi-offer-to-visitor-{word}"),
                        false,
                        t,
                        format!("the notecard: {e}"),
                    );
                    continue;
                }
            };
            let (ok, note, copy) = self.hgi_offer(partner, bot, card, accept, &bot_tops).await;
            if let Some(c) = copy {
                received.push(c);
            }
            self.emit(bot, &format!("hgi-offer-to-visitor-{word}"), ok, t, note);
            let _ = partner.remove_items(vec![card]).await;
        }
        // the visitor gives the partner its notecard from My Suitcase
        for accept in [true, false] {
            let word = if accept { "accept" } else { "decline" };
            let t = Instant::now();
            let (ok, note, copy) = self
                .hgi_offer(bot, partner, kit.card.id, accept, &partner_tops)
                .await;
            self.emit(
                partner,
                &format!("hgi-offer-from-visitor-{word}"),
                ok,
                t,
                note,
            );
            if accept && let Some(c) = copy {
                // whether the visitor's notecard reads on the other grid
                let t = Instant::now();
                let read = match partner.inventory_item(c).await {
                    Ok(Some(i)) => partner
                        .read_notecard(&i, "")
                        .await
                        .map_err(|e| e.to_string()),
                    Ok(None) => Err("not found".into()),
                    Err(e) => Err(e.to_string()),
                };
                let ok = read.as_deref().is_ok_and(|s| s.contains(tag));
                self.emit(
                    partner,
                    "hgi-offer-from-visitor-read",
                    ok,
                    t,
                    match read {
                        Ok(_) if ok => String::new(),
                        Ok(s) => format!("other text: {s:?}"),
                        Err(e) => e,
                    },
                );
            }
            if let Some(c) = copy {
                let _ = partner.remove_items(vec![c]).await;
            }
        }
    }

    /// `giver` offers `item` to `taker`, which accepts or declines. Judged by the offer coming,
    /// the giver being told the answer, and where the taker's copy is: outside the Trash after an
    /// accept, in the Trash (or gone) after a decline. Answers the step's verdict, its note and
    /// the taker's copy.
    async fn hgi_offer(
        &mut self,
        giver: &Client,
        taker: &Client,
        item: Uuid,
        accept: bool,
        taker_tops: &[Uuid],
    ) -> (bool, String, Option<Uuid>) {
        let from = giver.state().agent_id;
        let to = taker.state().agent_id;
        let mut t_events = taker.subscribe();
        let mut g_events = giver.subscribe();
        let mut g_alerts = giver.subscribe();
        if let Err(e) = giver.give_item(to, item).await {
            return (false, format!("give: {e}"), None);
        }
        let Some(offer) = next(&mut t_events, WAIT, |e| {
            im_from(e, from, dialog::INVENTORY_OFFERED)
        })
        .await
        else {
            // the region tells the giver why it gave nothing (Scene.GiveInventoryItem's message)
            let mut alerts = Vec::new();
            while let Ok(e) = g_alerts.try_recv() {
                if let Event::Alert(a) = e {
                    alerts.push(a);
                }
            }
            return (
                false,
                format!("no offer came; the giver's alerts: {alerts:?}"),
                None,
            );
        };
        let copy = offered(&offer.binary_bucket);
        let answered = taker
            .answer_inventory_offer(from, offer.id, accept, false)
            .await;
        let answer = if accept {
            dialog::INVENTORY_ACCEPTED
        } else {
            dialog::INVENTORY_DECLINED
        };
        let told = next(&mut g_events, WAIT, |e| im_from(e, to, answer))
            .await
            .is_some();
        // the region moves a declined copy to the Trash after it has told the giver
        tokio::time::sleep(Duration::from_secs(2)).await;
        let (found, trash, place) = match copy {
            Some(c) => whereabouts(taker, c, taker_tops).await,
            None => (None, false, "the offer names no item".into()),
        };
        let placed = if accept {
            found.is_some() && !trash
        } else {
            found.is_none() || trash
        };
        let mut note = vec![place];
        if let Err(e) = &answered {
            note.push(format!("answer: {e}"));
        }
        if !told {
            note.push("the giver was not told".into());
        }
        (
            answered.is_ok() && told && placed,
            note.join("; "),
            found.map(|i| i.id).or(copy),
        )
    }

    /// Back home: the test folder and the gifts kept go to the Trash.
    async fn hgi_cleanup(&mut self, client: &Client, kit: &Kit, received: &[Uuid]) {
        if !received.is_empty() {
            let _ = client.remove_items(received.to_vec()).await;
        }
        let _ = client.trash_folder_of(kit.test).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_offered_item_from_the_bucket() {
        let id = Uuid::from_u128(7);
        let mut bucket = vec![7u8];
        bucket.extend_from_slice(id.as_bytes());
        assert_eq!(offered(&bucket), Some(id));
        assert_eq!(offered(&[7u8, 1, 2]), None);
    }
}
