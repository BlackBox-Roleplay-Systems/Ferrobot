//! Two avatars together: the bot and its partner (group-admin's second account). Local chat is
//! heard, an IM delivered, an IM sent while the partner is offline comes at its next login, a
//! friendship is offered, accepted and ended, a teleport offer brings the partner from another
//! region, and a notecard given lands readable in the partner's inventory.

use super::{Online, Probe, poll};
use ferro_client::events::{chat_type, dialog};
use ferro_client::{Client, Event};
use glam::Vec3;
use std::time::{Duration, Instant};
use tokio::sync::broadcast::Receiver;
use tokio::sync::broadcast::error::RecvError;
use uuid::Uuid;

/// How long a message, an offer or its answer may take to arrive.
const MESSAGE_WAIT: Duration = Duration::from_secs(15);
/// IM_BUSY_AUTO_RESPONSE: OpenSim answers an IM it could not deliver with it.
pub(super) const BUSY_AUTO_RESPONSE: u8 = 20;
/// LLAssetType::AT_NOTECARD.
const AT_NOTECARD: u8 = 7;

/// The next event `pick` takes, within `wait`.
pub(super) async fn next<T>(
    events: &mut Receiver<Event>,
    wait: Duration,
    pick: impl Fn(&Event) -> Option<T>,
) -> Option<T> {
    tokio::time::timeout(wait, async {
        loop {
            match events.recv().await {
                Ok(e) => {
                    if let Some(v) = pick(&e) {
                        return Some(v);
                    }
                }
                Err(RecvError::Closed) => return None,
                Err(RecvError::Lagged(_)) => {}
            }
        }
    })
    .await
    .ok()
    .flatten()
}

/// An IM of this dialog from `from`.
pub(super) fn im_from(
    e: &Event,
    from: Uuid,
    dialog: u8,
) -> Option<ferro_client::events::InstantMessage> {
    match e {
        Event::InstantMessage(im) if im.from_agent_id == from && im.dialog == dialog => {
            Some(im.clone())
        }
        _ => None,
    }
}

/// The item an inventory offer names in its binary bucket: the asset type, then the item's key
/// (LLGiveInventory::doGiveInventoryItem; OpenSim puts the receiver's copy there).
fn offered_item(bucket: &[u8]) -> Option<(u8, Uuid)> {
    let t = *bucket.first()?;
    let id = Uuid::from_slice(bucket.get(1..17)?).ok()?;
    Some((t, id))
}

/// A short tag for this run's messages.
pub(super) fn tag(round: u32) -> String {
    format!("{round}-{:04x}", (Uuid::new_v4().as_u128() & 0xffff) as u16)
}

impl Probe {
    pub(super) async fn social(&mut self, bot: &Client) {
        let Some(partner_name) = self.partner_name() else {
            self.emit(
                bot,
                "soc-partner",
                false,
                Instant::now(),
                "--user as \"First Last\"".into(),
            );
            return;
        };
        if let Err(e) = self.ensure_account(&partner_name).await {
            self.emit(bot, "soc-partner", false, Instant::now(), e);
            return;
        }
        let (home, near) = (self.opts.home.clone(), self.opts.near.clone());
        // both near the middle of the home region (the bot's own spot there, where its partner
        // logs in): within chat range
        if !self
            .teleport(
                bot,
                "soc-setup",
                &home,
                self.at(Vec3::new(128.0, 128.0, 30.0)),
            )
            .await
        {
            return;
        }
        let Some(partner) = self
            .login_as("soc-partner-login", &partner_name, &home)
            .await
        else {
            return;
        };
        let tag = tag(self.round);
        let me = bot.state().agent_id;
        let them = partner.client.state().agent_id;

        self.soc_chat(bot, &partner.client, &tag).await;
        self.soc_im(bot, &partner.client, &tag).await;
        let friends = self.soc_friendship(bot, &partner.client).await;

        // offline: the partner logs out, the bot sends an IM, the partner logs in again
        let mut bot_events = bot.subscribe();
        self.logout(partner).await;
        if friends {
            let t = Instant::now();
            let offline = poll(MESSAGE_WAIT, Duration::from_millis(200), || async {
                (!bot.state().friends_online.contains(&them)).then_some(())
            })
            .await
            .is_some();
            self.emit(
                bot,
                "soc-friend-offline-seen",
                offline,
                t,
                if offline {
                    String::new()
                } else {
                    "the bot still shows the partner online".into()
                },
            );
        }
        let t = Instant::now();
        let text = format!("offline message {tag}");
        let sent = bot.im(them, &text).await;
        // OpenSim's InstantMessageModule answers an IM it could not deliver as if from the
        // sender itself, "System" its name; an offline message module answers as the receiver
        let answer = next(&mut bot_events, Duration::from_secs(5), |e| match e {
            Event::InstantMessage(im)
                if matches!(im.dialog, BUSY_AUTO_RESPONSE | dialog::MESSAGEBOX)
                    && (im.from_agent_id == them || im.from_agent_id == me) =>
            {
                Some(im.clone())
            }
            _ => None,
        })
        .await;
        let server_said = answer.map(|im| im.message).unwrap_or_default();
        let Some(partner) = self
            .login_as("soc-partner-relog", &partner_name, &home)
            .await
        else {
            return;
        };
        let p = partner.client.clone();
        if friends {
            let listed = p.state().friends.contains(&me);
            self.emit(
                &p,
                "soc-friend-listed-at-login",
                listed,
                Instant::now(),
                if listed {
                    String::new()
                } else {
                    "the login's buddy list does not have the bot".into()
                },
            );
        }
        let mut events = p.subscribe();
        let asked = p.retrieve_offline_ims().await;
        let got = next(&mut events, MESSAGE_WAIT, |e| {
            im_from(e, me, dialog::NOTHING_SPECIAL).filter(|im| im.message.contains(&text))
        })
        .await;
        let mut note = Vec::new();
        if let Err(e) = &sent {
            note.push(format!("the IM: {e}"));
        }
        if let Err(e) = &asked {
            note.push(format!("RetrieveInstantMessages: {e}"));
        }
        if !server_said.is_empty() {
            note.push(format!("the region answered the bot: {server_said:?}"));
        }
        if server_said.starts_with("Unable to send instant message") {
            // InstantMessageModule's answer when no offline message module took the IM
            note.push("the region keeps no offline IMs".into());
        }
        match &got {
            Some(im) => note.push(format!("delivered, offline flag {}", im.offline)),
            None => note.push("not delivered at the next login".into()),
        }
        self.emit(&p, "soc-offline-im", got.is_some(), t, note.join("; "));

        if friends {
            self.soc_unfriend(bot, &partner).await;
        }

        // the partner in the neighbour region, brought over by a teleport offer
        self.logout(partner).await;
        let Some(partner) = self.login_as("soc-partner-far", &partner_name, &near).await else {
            return;
        };
        if friends && partner.client.state().friends.contains(&me) {
            self.emit(
                &partner.client,
                "soc-friend-gone-at-login",
                false,
                Instant::now(),
                "the login's buddy list still has the bot".into(),
            );
        } else if friends {
            self.emit(
                &partner.client,
                "soc-friend-gone-at-login",
                true,
                Instant::now(),
                String::new(),
            );
        }
        self.soc_lure(bot, &partner.client).await;
        self.soc_give(bot, &partner.client, &tag).await;
        self.logout(partner).await;
    }

    async fn soc_chat(&mut self, bot: &Client, partner: &Client, tag: &str) {
        let me = bot.state().agent_id;
        let mut events = partner.subscribe();
        let t = Instant::now();
        let text = format!("hello from the probe {tag}");
        let said = bot.chat(&text, 0, chat_type::SAY).await;
        let heard = next(&mut events, MESSAGE_WAIT, |e| match e {
            Event::Chat(c) if c.source_id == me && c.message == text => Some(c.clone()),
            _ => None,
        })
        .await;
        let (ok, note) = match (&said, heard) {
            (Err(e), _) => (false, e.to_string()),
            (Ok(()), None) => (
                false,
                format!(
                    "the partner did not hear it ({:.1} m apart)",
                    bot.state().position.distance(partner.state().position)
                ),
            ),
            (Ok(()), Some(c)) => (true, format!("heard from {:?}", c.from_name)),
        };
        self.emit(partner, "soc-chat", ok, t, note);
    }

    async fn soc_im(&mut self, bot: &Client, partner: &Client, tag: &str) {
        let me = bot.state().agent_id;
        let them = partner.state().agent_id;
        let mut events = partner.subscribe();
        let t = Instant::now();
        let text = format!("an IM from the probe {tag}");
        let sent = bot.im(them, &text).await;
        let got = next(&mut events, MESSAGE_WAIT, |e| {
            im_from(e, me, dialog::NOTHING_SPECIAL).filter(|im| im.message == text)
        })
        .await;
        let (ok, note) = match (&sent, got) {
            (Err(e), _) => (false, e.to_string()),
            (Ok(()), None) => (false, "not delivered".into()),
            (Ok(()), Some(im)) => (true, format!("from {:?}", im.from_name)),
        };
        self.emit(partner, "soc-im", ok, t, note);
    }

    /// The bot offers friendship, the partner accepts: each sees the other online. Answers
    /// whether they are friends.
    async fn soc_friendship(&mut self, bot: &Client, partner: &Client) -> bool {
        let me = bot.state().agent_id;
        let them = partner.state().agent_id;
        if bot.state().friends.contains(&them) {
            // a run that stopped half way left them friends
            let _ = bot.end_friendship(them).await;
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
        let mut p_events = partner.subscribe();
        let mut b_events = bot.subscribe();
        let t = Instant::now();
        let offered = bot.offer_friendship(them).await;
        let offer = next(&mut p_events, MESSAGE_WAIT, |e| {
            im_from(e, me, dialog::FRIENDSHIP_OFFERED)
        })
        .await;
        let (ok, note) = match (&offered, &offer) {
            (Err(e), _) => (false, e.to_string()),
            (Ok(()), None) => (false, "the partner got no offer".into()),
            (Ok(()), Some(_)) => (true, String::new()),
        };
        self.emit(partner, "soc-friend-offer", ok, t, note);
        let Some(offer) = offer else {
            return false;
        };
        let t = Instant::now();
        if let Err(e) = partner.accept_friendship(me, offer.id).await {
            self.emit(partner, "soc-friend-accept", false, t, e.to_string());
            return false;
        }
        let told = next(&mut b_events, MESSAGE_WAIT, |e| {
            im_from(e, them, dialog::FRIENDSHIP_ACCEPTED)
        })
        .await
        .is_some();
        let bot_sees = poll(MESSAGE_WAIT, Duration::from_millis(200), || async {
            bot.state().friends_online.contains(&them).then_some(())
        })
        .await
        .is_some();
        let partner_sees = poll(
            Duration::from_secs(5),
            Duration::from_millis(200),
            || async { partner.state().friends_online.contains(&me).then_some(()) },
        )
        .await
        .is_some();
        let mut note = Vec::new();
        if !told {
            note.push("the bot was not told of the acceptance");
        }
        if !bot_sees {
            note.push("the bot does not see the partner online");
        }
        if !partner_sees {
            note.push("the partner does not see the bot online");
        }
        let ok = told && bot_sees && partner_sees;
        self.emit(partner, "soc-friend-accept", ok, t, note.join("; "));
        told || bot_sees || partner_sees
    }

    /// The bot ends the friendship: the partner is told (TerminateFriendship) and drops the bot
    /// from its list.
    async fn soc_unfriend(&mut self, bot: &Client, partner: &Online) {
        let t = Instant::now();
        let me = bot.state().agent_id;
        let p = &partner.client;
        let them = p.state().agent_id;
        let was_listed = p.state().friends.contains(&me);
        let (ok, note) = match bot.end_friendship(them).await {
            Err(e) => (false, e.to_string()),
            Ok(()) => {
                let told = poll(MESSAGE_WAIT, Duration::from_millis(200), || async {
                    (!p.state().friends.contains(&me)).then_some(())
                })
                .await
                .is_some();
                match (was_listed, told) {
                    (false, _) => (true, "the partner did not list the bot before".into()),
                    (true, true) => (true, String::new()),
                    (true, false) => (false, "the partner still lists the bot".into()),
                }
            }
        };
        self.emit(bot, "soc-friend-end", ok, t, note);
    }

    /// The bot offers the partner (in the neighbour region) a teleport; the partner accepts and
    /// arrives in the bot's region, near the bot.
    async fn soc_lure(&mut self, bot: &Client, partner: &Client) {
        let me = bot.state().agent_id;
        let them = partner.state().agent_id;
        let home = super::region_name(&bot.state());
        let mut events = partner.subscribe();
        let t = Instant::now();
        let offered = bot.offer_teleport(them, "Come over (ferro-probe)").await;
        let lure = next(&mut events, MESSAGE_WAIT, |e| {
            im_from(e, me, dialog::LURE_USER)
        })
        .await;
        let (ok, note) = match (&offered, &lure) {
            (Err(e), _) => (false, e.to_string()),
            (Ok(()), None) => (false, "the partner got no teleport offer".into()),
            (Ok(()), Some(_)) => (
                true,
                format!("the partner is in {}", super::region_name(&partner.state())),
            ),
        };
        self.emit(partner, "soc-lure-offer", ok, t, note);
        let Some(lure) = lure else {
            return;
        };
        let t = Instant::now();
        let answer = partner.accept_lure(lure.id).await;
        let there = poll(MESSAGE_WAIT, Duration::from_millis(100), || async {
            (super::region_name(&partner.state()) == home).then_some(())
        })
        .await
        .is_some();
        tokio::time::sleep(Duration::from_secs(1)).await;
        let apart = bot.state().position.distance(partner.state().position);
        let note = match (&answer, there) {
            (_, true) => format!("{apart:.1} m from the bot"),
            (Ok(r), false) => format!(
                "the teleport answered {r}, the partner is in {}",
                super::region_name(&partner.state())
            ),
            (Err(e), false) => format!(
                "{e}; the partner is in {}",
                super::region_name(&partner.state())
            ),
        };
        self.emit(partner, "soc-lure-accept", there && apart < 10.0, t, note);
    }

    /// The bot gives the partner a notecard; the partner accepts it, finds it in its inventory
    /// and reads it. Both copies then go.
    async fn soc_give(&mut self, bot: &Client, partner: &Client, tag: &str) {
        let me = bot.state().agent_id;
        let them = partner.state().agent_id;
        let t = Instant::now();
        let name = format!("Probe gift {tag}");
        let text = format!("A notecard given by the probe, {tag}.");
        let card = match bot.create_notecard(&name, "", &text).await {
            Ok(c) => c,
            Err(e) => {
                self.emit(
                    bot,
                    "soc-give-offer",
                    false,
                    t,
                    format!("the notecard: {e}"),
                );
                return;
            }
        };
        let mut p_events = partner.subscribe();
        let mut b_events = bot.subscribe();
        let given = bot.give_item(them, card).await;
        let offer = next(&mut p_events, MESSAGE_WAIT, |e| {
            im_from(e, me, dialog::INVENTORY_OFFERED)
        })
        .await;
        let (ok, note) = match (&given, &offer) {
            (Err(e), _) => (false, e.to_string()),
            (Ok(()), None) => (false, "the partner got no offer".into()),
            (Ok(()), Some(im)) => match offered_item(&im.binary_bucket) {
                Some((AT_NOTECARD, _)) => (true, format!("{:?}", im.message)),
                Some((t, _)) => (false, format!("offered an item of type {t}")),
                None => (false, "the offer names no item".into()),
            },
        };
        self.emit(partner, "soc-give-offer", ok, t, note);
        let Some(offer) = offer else {
            let _ = bot.remove_items(vec![card]).await;
            return;
        };
        let t = Instant::now();
        let accepted = partner
            .answer_inventory_offer(me, offer.id, true, false)
            .await;
        let told = next(&mut b_events, MESSAGE_WAIT, |e| {
            im_from(e, them, dialog::INVENTORY_ACCEPTED)
        })
        .await
        .is_some();
        // the receiver's copy: the one the offer names, else one of that name anywhere
        let named = offered_item(&offer.binary_bucket).map(|(_, id)| id);
        let found = match super::poll_result(MESSAGE_WAIT, Duration::from_millis(500), || async {
            if let Some(id) = named
                && let Ok(Some(i)) = partner.inventory_item(id).await
            {
                return Ok(Some(i));
            }
            let items = super::hg_content::all_items(partner).await?;
            Ok(items
                .into_values()
                .find(|i| i.name == name && i.asset_type == i32::from(AT_NOTECARD)))
        })
        .await
        {
            Ok(found) => found,
            Err(e) => {
                self.emit(partner, "soc-give-accept", false, t, e);
                return;
            }
        };
        let read = match &found {
            Some(i) => partner
                .read_notecard(i, "")
                .await
                .map_err(|e| e.to_string()),
            None => Err("not in the partner's inventory".into()),
        };
        let ok = accepted.is_ok() && read.as_deref().is_ok_and(|s| s == text);
        let mut note = Vec::new();
        if let Err(e) = &accepted {
            note.push(format!("accept: {e}"));
        }
        match (&found, &read) {
            (Some(i), Ok(s)) if *s == text => note.push(format!(
                "in {}",
                partner
                    .folder_name(i.parent)
                    .unwrap_or_else(|| i.parent.to_string())
            )),
            (_, Ok(s)) => note.push(format!("other text: {s:?}")),
            (_, Err(e)) => note.push(e.clone()),
        }
        if !told {
            note.push("the bot was not told of the acceptance".into());
        }
        self.emit(partner, "soc-give-accept", ok, t, note.join("; "));
        if let Some(i) = found {
            let _ = partner.remove_items(vec![i.id]).await;
        }
        let _ = bot.remove_items(vec![card]).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_offered_item_from_the_bucket() {
        let id = Uuid::new_v4();
        let mut bucket = vec![7u8];
        bucket.extend_from_slice(id.as_bytes());
        assert_eq!(offered_item(&bucket), Some((7, id)));
        assert_eq!(offered_item(&bucket[..10]), None);
        assert_eq!(offered_item(&[]), None);
    }
}
