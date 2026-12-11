//! A Hypergrid visitor's chat, IMs and friends. The bot visits a region of the other grid, where
//! one of that grid's own residents (the partner, `--hg-partner`, logged in through
//! `--hg-login-uri`) is: local chat and IMs both ways, then the local offers friendship and the
//! visitor accepts, as is common. Back home, IMs go between the grids both ways, each login's
//! buddy list has the friend of the other grid, and the friendship is ended so that the next run
//! starts clean.
//!
//! What crosses grids here: an IM from one grid to the other (OpenSim's HGMessageTransferModule
//! and the HG IM service), the friendship stored on both grids (HGFriendsModule and the
//! HGFriendsService of the visitor's home), and the online status of a friend of the other grid.

use super::social::{BUSY_AUTO_RESPONSE, im_from, next, tag};
use super::{Online, Probe, poll};
use crate::options::hg_region_name;
use ferro_client::events::{chat_type, dialog};
use ferro_client::{Client, Event};
use glam::Vec3;
use std::time::{Duration, Instant};
use uuid::Uuid;

/// How long a message, an offer or its answer may take: across grids it goes through both
/// grids' services.
const MESSAGE_WAIT: Duration = Duration::from_secs(20);
/// How long a friend's online status may take to come after a login or a friendship.
const ONLINE_WAIT: Duration = Duration::from_secs(20);
/// After a Hypergrid teleport, before the first message: the regions settle the arrival.
const SETTLE: Duration = Duration::from_secs(5);

/// What a step's note says of an online status a side sees, or not.
fn online_note(who: &str, other: &str, sees: bool) -> String {
    format!(
        "{who} {} {other} online",
        if sees { "sees" } else { "does not see" }
    )
}

impl Probe {
    pub(super) async fn hg_social(&mut self, on: Online) -> Option<Online> {
        let o = self.opts.clone();
        let (Some(address), Some(partner_name), Some(other_login)) = (
            o.hg_region.clone(),
            o.hg_partner.clone(),
            o.hg_login_uri.clone(),
        ) else {
            return Some(on);
        };
        let Some(there) = hg_region_name(&address).map(str::to_owned) else {
            return Some(on);
        };
        let home = o.home.clone();
        let tag = tag(self.round);
        let bot = on.client.clone();
        let me = bot.state().agent_id;

        // 1. the partner logs in to its own grid, at the region the bot will visit
        let Some(partner) = self
            .login_at("hgs-partner-login", &other_login, &partner_name, &there)
            .await
        else {
            return Some(on);
        };
        let p = partner.client.clone();
        let them = p.state().agent_id;
        self.hgs_leftover(&bot, &p, "hgs-leftover-friendship").await;

        // 2. the bot goes there as a visitor, beside the partner (within chat range)
        if !self
            .teleport_via(
                &bot,
                &format!("hgs-tp-to-{there}"),
                &address,
                &there,
                Vec3::new(130.0, 128.0, 30.0),
            )
            .await
        {
            self.logout(partner).await;
            return Some(on);
        }
        tokio::time::sleep(SETTLE).await;

        // 3. chat and IMs in the region of the other grid, both ways
        self.hgs_chat(&bot, &p, "hgs-chat-visitor-to-local", &tag)
            .await;
        self.hgs_chat(&p, &bot, "hgs-chat-local-to-visitor", &tag)
            .await;
        self.hgs_im(&bot, &p, "hgs-im-visitor-to-local", &tag).await;
        self.hgs_im(&p, &bot, "hgs-im-local-to-visitor", &tag).await;

        // 4. the local offers friendship, the visitor accepts
        let friends = self.hgs_befriend(&p, &bot, &there).await;

        // 5. home, then IMs between the grids
        let back = format!("{}:{home}", o.home_gate());
        // the home grid holds a friendship made away as an offer to confirm (HGFriendsService
        // stores it one way only); its region offers it again as the visitor arrives home
        let mut b_events = bot.subscribe();
        let at_home = self
            .teleport_via(
                &bot,
                &format!("hgs-tp-home-to-{home}"),
                &back,
                &home,
                Vec3::new(128.0, 128.0, 30.0),
            )
            .await;
        let mut confirmed = false;
        if at_home {
            if friends {
                confirmed = self
                    .hgs_confirm(&bot, them, &mut b_events, "hgs-friend-confirm-at-home")
                    .await;
            }
            tokio::time::sleep(SETTLE).await;
            self.hgs_im(&bot, &p, "hgs-im-home-to-foreign", &tag).await;
            self.hgs_im(&p, &bot, "hgs-im-foreign-to-home", &tag).await;
        }
        drop(b_events);
        if !friends {
            self.logout(partner).await;
            return Some(on);
        }
        if !at_home {
            // stranded on the other grid: end the friendship from there and stop
            self.hgs_unfriend(&bot, &p, "hgs-friend-end").await;
            self.logout(partner).await;
            return Some(on);
        }

        // 6. both log in again: the friend of the other grid is in each buddy list
        self.logout(on).await;
        let Some(on) = self.login("hgs-relog-home").await else {
            self.hgs_end_alone(&p, me, "the bot is not logged in to be told")
                .await;
            self.logout(partner).await;
            return None;
        };
        let bot = on.client.clone();
        if !confirmed {
            // not offered on the way home: perhaps at the login
            let mut b_events = bot.subscribe();
            self.hgs_confirm(&bot, them, &mut b_events, "hgs-friend-confirm-at-login")
                .await;
        }
        self.hgs_listed(&bot, them, true, "hgs-friend-listed-at-home-login");
        self.hgs_sees_online(
            &bot,
            them,
            "hgs-friend-online-at-home-login",
            "the bot",
            "the partner",
        )
        .await;
        // whether the bot sees the partner online is read before the logout: the logout waits a
        // relog's pause, by which time the OfflineNotification may have come
        let was_online = bot.state().friends_online.contains(&them);
        let t = Instant::now();
        self.logout(partner).await;
        self.hgs_sees_offline(&bot, them, was_online, t).await;
        let partner = self
            .login_at("hgs-partner-relog", &other_login, &partner_name, &there)
            .await;
        if let Some(partner) = &partner {
            let p = partner.client.clone();
            self.hgs_listed(&p, me, true, "hgs-friend-listed-at-foreign-login");
            self.hgs_sees_online(
                &p,
                me,
                "hgs-friend-online-at-foreign-login",
                "the partner",
                "the bot",
            )
            .await;
            // the bot is told the partner is back
            self.hgs_sees_online(
                &bot,
                them,
                "hgs-friend-back-online-seen-at-home",
                "the bot",
                "the partner",
            )
            .await;
        }

        // 7. the bot ends the friendship from home; both log in again without it
        let ended = match &partner {
            Some(partner) => {
                self.hgs_unfriend(&bot, &partner.client, "hgs-friend-end")
                    .await
            }
            None => {
                self.hgs_end_alone(&bot, them, "the partner is not logged in to be told")
                    .await
            }
        };
        if let Some(partner) = partner {
            self.logout(partner).await;
        }
        self.logout(on).await;
        let on = self.login("hgs-relog-home-2").await?;
        let bot = on.client.clone();
        if ended {
            self.hgs_listed(&bot, them, false, "hgs-friend-gone-at-home-login");
        }
        if let Some(partner) = self
            .login_at("hgs-partner-relog-2", &other_login, &partner_name, &there)
            .await
        {
            let p = partner.client.clone();
            if ended {
                self.hgs_listed(&p, me, false, "hgs-friend-gone-at-foreign-login");
            }
            // what the end left on either side goes, so that the next run starts clean
            self.hgs_leftover(&bot, &p, "hgs-cleanup-friendship").await;
            self.logout(partner).await;
        }
        Some(on)
    }

    /// A friendship an earlier run left (it stopped half way, or its end reached one side only) is
    /// ended from whichever side lists it, so that the run starts, or the next one, clean. Told,
    /// as `what`, only when there was one.
    async fn hgs_leftover(&mut self, bot: &Client, partner: &Client, what: &str) {
        let me = bot.state().agent_id;
        let them = partner.state().agent_id;
        let (b, p) = (
            bot.state().friends.contains(&them),
            partner.state().friends.contains(&me),
        );
        if !b && !p {
            return;
        }
        let t = Instant::now();
        let (mut ok, mut note) = (true, Vec::new());
        if b {
            note.push(match bot.end_friendship(them).await {
                Ok(()) => "the bot's login listed the partner: ended".to_owned(),
                Err(e) => {
                    ok = false;
                    format!("the bot's end: {e}")
                }
            });
        }
        if p {
            note.push(match partner.end_friendship(me).await {
                Ok(()) => "the partner's login listed the bot: ended".to_owned(),
                Err(e) => {
                    ok = false;
                    format!("the partner's end: {e}")
                }
            });
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
        self.emit(bot, what, ok, t, note.join("; "));
    }

    /// `from` says something in local chat; `to` must hear it.
    async fn hgs_chat(&mut self, from: &Client, to: &Client, what: &str, tag: &str) {
        let source = from.state().agent_id;
        let mut events = to.subscribe();
        let t = Instant::now();
        let text = format!("{what} {tag}");
        let said = from.chat(&text, 0, chat_type::SAY).await;
        let heard = next(&mut events, MESSAGE_WAIT, |e| match e {
            Event::Chat(c) if c.source_id == source && c.message == text => Some(c.clone()),
            _ => None,
        })
        .await;
        let (ok, note) = match (&said, heard) {
            (Err(e), _) => (false, e.to_string()),
            (Ok(()), None) => (
                false,
                format!(
                    "not heard ({:.1} m apart)",
                    from.state().position.distance(to.state().position)
                ),
            ),
            (Ok(()), Some(c)) => (true, format!("heard from {:?}", c.from_name)),
        };
        self.emit(to, what, ok, t, note);
    }

    /// `from` sends `to` an IM; `to` must get it. When it does not, what the region answered the
    /// sender (an IM it could not deliver comes back as a busy auto-response or a message box).
    async fn hgs_im(&mut self, from: &Client, to: &Client, what: &str, tag: &str) {
        let sender = from.state().agent_id;
        let receiver = to.state().agent_id;
        let mut events = to.subscribe();
        let mut answers = from.subscribe();
        let t = Instant::now();
        let text = format!("{what} {tag}");
        let sent = from.im(receiver, &text).await;
        let got = next(&mut events, MESSAGE_WAIT, |e| {
            im_from(e, sender, dialog::NOTHING_SPECIAL).filter(|im| im.message == text)
        })
        .await;
        let (ok, note) = match (&sent, got) {
            (Err(e), _) => (false, e.to_string()),
            (Ok(()), Some(im)) => (
                true,
                format!(
                    "from {:?}{}",
                    im.from_name,
                    if im.offline { ", flagged offline" } else { "" }
                ),
            ),
            (Ok(()), None) => {
                let answer = next(&mut answers, Duration::from_millis(200), |e| match e {
                    Event::InstantMessage(im)
                        if matches!(im.dialog, BUSY_AUTO_RESPONSE | dialog::MESSAGEBOX)
                            && (im.from_agent_id == receiver || im.from_agent_id == sender) =>
                    {
                        Some(im.message.clone())
                    }
                    _ => None,
                })
                .await;
                (
                    false,
                    match answer {
                        Some(a) => format!("not delivered; the region answered the sender {a:?}"),
                        None => "not delivered, and the sender was told nothing".into(),
                    },
                )
            }
        };
        self.emit(to, what, ok, t, note);
    }

    /// `offerer` offers `accepter` friendship, which accepts. Steps: the offer arrives, the
    /// offerer is told of the acceptance, then whether each sees the other online. Answers
    /// whether the acceptance was sent (the stored friendship is judged at the next logins).
    async fn hgs_befriend(&mut self, offerer: &Client, accepter: &Client, region: &str) -> bool {
        let from = offerer.state().agent_id;
        let to = accepter.state().agent_id;
        let mut a_events = accepter.subscribe();
        let mut o_events = offerer.subscribe();
        let t = Instant::now();
        let offered = offerer.offer_friendship(to).await;
        let offer = next(&mut a_events, MESSAGE_WAIT, |e| {
            im_from(e, from, dialog::FRIENDSHIP_OFFERED)
        })
        .await;
        let (ok, note) = match (&offered, &offer) {
            (Err(e), _) => (false, e.to_string()),
            (Ok(()), None) => (false, "the visitor got no offer".into()),
            (Ok(()), Some(im)) => (true, format!("from {:?}: {:?}", im.from_name, im.message)),
        };
        self.emit(accepter, "hgs-friend-offer", ok, t, note);
        let Some(offer) = offer else {
            return false;
        };
        let t = Instant::now();
        if let Err(e) = accepter.accept_friendship(from, offer.id).await {
            self.emit(accepter, "hgs-friend-accept", false, t, e.to_string());
            return false;
        }
        let told = next(&mut o_events, MESSAGE_WAIT, |e| {
            im_from(e, to, dialog::FRIENDSHIP_ACCEPTED)
        })
        .await;
        self.emit(
            offerer,
            "hgs-friend-accept",
            told.is_some(),
            t,
            match &told {
                Some(im) => format!("the local was told, from {:?}", im.from_name),
                None => "the local was not told of the acceptance".into(),
            },
        );
        self.hgs_online(offerer, accepter, &format!("hgs-friend-online-in-{region}"))
            .await;
        true
    }

    /// The home grid offers again, as from the friend, a friendship its user made on another grid
    /// ("Please confirm this friendship you made while you were on another HG grid",
    /// HGFriendsModule.FriendshipMessage); accepting it stores the friendship both ways at home.
    /// Answers whether it was offered and accepted.
    async fn hgs_confirm(
        &mut self,
        bot: &Client,
        friend: Uuid,
        events: &mut tokio::sync::broadcast::Receiver<Event>,
        what: &str,
    ) -> bool {
        let t = Instant::now();
        let offer = next(events, MESSAGE_WAIT, |e| {
            im_from(e, friend, dialog::FRIENDSHIP_OFFERED)
        })
        .await;
        let Some(offer) = offer else {
            self.emit(
                bot,
                what,
                false,
                t,
                "the home grid offered no confirmation of the friendship".into(),
            );
            return false;
        };
        let (ok, note) = match bot.accept_friendship(friend, offer.id).await {
            Ok(()) => (true, format!("accepted {:?}", offer.message)),
            Err(e) => (false, format!("{:?}: the accept: {e}", offer.message)),
        };
        self.emit(bot, what, ok, t, note);
        ok
    }

    /// Whether each of two friends sees the other online: one step, both sides in its note.
    async fn hgs_online(&mut self, bot: &Client, partner: &Client, what: &str) {
        let me = bot.state().agent_id;
        let them = partner.state().agent_id;
        let t = Instant::now();
        let sees = |c: &Client, f: Uuid| c.state().friends_online.contains(&f);
        let both = poll(ONLINE_WAIT, Duration::from_millis(200), || async {
            (sees(bot, them) && sees(partner, me)).then_some(())
        })
        .await
        .is_some();
        let (b, p) = (sees(bot, them), sees(partner, me));
        let note = format!(
            "{}; {}",
            online_note("the bot", "the partner", b),
            online_note("the partner", "the bot", p)
        );
        self.emit(bot, what, both, t, note);
    }

    /// `client` must come to see `friend` online, within the wait.
    async fn hgs_sees_online(
        &mut self,
        client: &Client,
        friend: Uuid,
        what: &str,
        who: &str,
        other: &str,
    ) {
        let t = Instant::now();
        let sees = poll(ONLINE_WAIT, Duration::from_millis(200), || async {
            client
                .state()
                .friends_online
                .contains(&friend)
                .then_some(())
        })
        .await
        .is_some();
        self.emit(client, what, sees, t, online_note(who, other, sees));
    }

    /// The partner (on the other grid) has logged out: the bot at home must be told
    /// (OfflineNotification). `was_online` is what the bot saw before the logout began, at `t`:
    /// without it the step cannot be judged.
    async fn hgs_sees_offline(&mut self, bot: &Client, friend: Uuid, was_online: bool, t: Instant) {
        let gone = poll(ONLINE_WAIT, Duration::from_millis(200), || async {
            (!bot.state().friends_online.contains(&friend)).then_some(())
        })
        .await
        .is_some();
        let (ok, note) = match (was_online, gone) {
            (false, _) => (
                false,
                "cannot be judged: the bot did not see the partner online before".into(),
            ),
            (true, true) => (true, String::new()),
            (true, false) => (false, "the bot still shows the partner online".into()),
        };
        self.emit(bot, "hgs-friend-offline-seen-at-home", ok, t, note);
    }

    /// Whether `client`'s buddy list (its login's, and what came since) has `friend`, as `want`.
    fn hgs_listed(&mut self, client: &Client, friend: Uuid, want: bool, what: &str) {
        let listed = client.state().friends.contains(&friend);
        let note = match (want, listed) {
            (true, true) | (false, false) => String::new(),
            (true, false) => "the login's buddy list does not have the friend".into(),
            (false, true) => "the login's buddy list still has the ex-friend".into(),
        };
        self.emit(client, what, listed == want, Instant::now(), note);
    }

    /// `ender` ends the friendship while the other side is not logged in (its login failed): the
    /// end is sent, nobody can be told. Answers whether it was sent.
    async fn hgs_end_alone(&mut self, ender: &Client, friend: Uuid, why: &str) -> bool {
        let t = Instant::now();
        let r = ender.end_friendship(friend).await;
        let sent = r.is_ok();
        let note = match r {
            Ok(()) => why.to_owned(),
            Err(e) => e.to_string(),
        };
        self.emit(ender, "hgs-friend-end", sent, t, note);
        sent
    }

    /// `ender` ends the friendship; `other` must be told (TerminateFriendship) and drop it.
    /// Answers whether the end was sent.
    async fn hgs_unfriend(&mut self, ender: &Client, other: &Client, what: &str) -> bool {
        let t = Instant::now();
        let me = ender.state().agent_id;
        let them = other.state().agent_id;
        let was_listed = other.state().friends.contains(&me);
        let (sent, ok, note) = match ender.end_friendship(them).await {
            Err(e) => (false, false, e.to_string()),
            Ok(()) => {
                let told = poll(MESSAGE_WAIT, Duration::from_millis(200), || async {
                    (!other.state().friends.contains(&me)).then_some(())
                })
                .await
                .is_some();
                match (was_listed, told) {
                    (false, _) => (
                        true,
                        false,
                        "cannot be judged: the other side did not list the friendship before"
                            .into(),
                    ),
                    (true, true) => (true, true, "the other side was told".into()),
                    (true, false) => (true, false, "the other side still lists it".into()),
                }
            }
        };
        self.emit(ender, what, ok, t, note);
        sent
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn online_notes_say_who_sees_whom() {
        assert_eq!(
            online_note("the bot", "the partner", true),
            "the bot sees the partner online"
        );
        assert_eq!(
            online_note("the partner", "the bot", false),
            "the partner does not see the bot online"
        );
    }

    #[test]
    fn messages_wait_longer_than_a_settle() {
        // an IM across grids goes through two grids' services; a settle is only the arrival
        assert!(MESSAGE_WAIT > SETTLE);
        assert!(ONLINE_WAIT >= MESSAGE_WAIT);
    }
}
