//! Group notices across grids (Groups V2 with the Hypergrid connector on both grids). A
//! resident of the other grid (`--hg-partner`) makes a group there; the bot visits, joins it and
//! gets a notice with a notecard attached; it lists, opens and takes the notice there, then again
//! at home, where its home grid holds only a proxy of that group. The bot's own group of its
//! home grid, with a notice of its own, is listed, opened and taken in the other grid's region
//! too.

use super::social::{next, tag};
use super::{Probe, poll};
use crate::options::hg_region_name;
use ferro_client::events::dialog;
use ferro_client::groups::NewGroup;
use ferro_client::{Client, Event};
use glam::Vec3;
use std::time::{Duration, Instant};
use uuid::Uuid;

/// How long a group change, a notice or an item may take: across grids it goes through both
/// grids' services.
const WAIT: Duration = Duration::from_secs(20);
const SETTLE: Duration = Duration::from_secs(5);
/// LLFolderType::FT_MY_SUITCASE.
const FT_MY_SUITCASE: i32 = 100;

/// A group made for the run, and the notice sent to it.
struct Posted {
    group: Uuid,
    subject: String,
    attachment: String,
    /// The notice's id, from the IM that delivered it.
    notice: Option<Uuid>,
}

/// An item of this name under `top` (the folders fetched a few at a time).
async fn find_named(client: &Client, top: Uuid, name: &str) -> Option<Uuid> {
    let mut todo = vec![top];
    while !todo.is_empty() {
        let batch: Vec<Uuid> = todo.drain(..todo.len().min(8)).collect();
        let folders = client.fetch_folders(&batch).await.ok()?;
        for f in folders {
            if let Some(i) = f.items.iter().find(|i| i.name == name) {
                return Some(i.id);
            }
            todo.extend(f.folders.iter().map(|s| s.id));
        }
    }
    None
}

/// The notice IM of this group whose text begins with `subject`.
fn notice_im(e: &Event, group: Uuid, subject: &str, kind: u8) -> Option<Uuid> {
    match e {
        Event::InstantMessage(im)
            if im.dialog == kind
                && im.from_agent_id == group
                && im.message.starts_with(subject) =>
        {
            Some(im.id)
        }
        _ => None,
    }
}

impl Probe {
    pub(super) async fn hg_groups(&mut self, client: &Client) {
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

        // 1. at home: the bot's own group, and a notice to it with a notecard attached
        let Some(home_group) = self
            .hgg_group_with_notice(
                client,
                "hgg-home-group",
                &format!("Probe HGG home {tag}"),
                &tag,
            )
            .await
        else {
            return;
        };

        // 2. the partner logs in to its own grid and makes a group there
        let Some(partner) = self
            .login_at("hgg-partner-login", &other_login, &partner_name, &there)
            .await
        else {
            return;
        };
        let p = partner.client.clone();
        let t = Instant::now();
        let foreign = match p
            .create_group(NewGroup {
                name: format!("Probe HGG {tag}"),
                charter: "A group of the probe's.".into(),
                show_in_list: true,
                insignia: Uuid::nil(),
                membership_fee: 0,
                open_enrollment: true,
                allow_publish: false,
                mature_publish: false,
            })
            .await
        {
            Ok(c) if c.success && !c.id.is_nil() => {
                self.emit(&p, "hgg-foreign-group", true, t, String::new());
                c.id
            }
            other => {
                self.emit(&p, "hgg-foreign-group", false, t, format!("{other:?}"));
                self.logout(partner).await;
                return;
            }
        };

        // 3. the bot visits, joins the partner's group and gets its notice
        if !self
            .teleport_via(
                client,
                &format!("hgg-tp-to-{there}"),
                &address,
                &there,
                Vec3::new(130.0, 128.0, 30.0),
            )
            .await
        {
            self.logout(partner).await;
            return;
        }
        tokio::time::sleep(SETTLE).await;
        let suitcase = client
            .folder_contents(client.inventory_root())
            .await
            .ok()
            .and_then(|c| {
                c.folders
                    .into_iter()
                    .find(|f| f.type_default == FT_MY_SUITCASE)
            })
            .map(|f| f.id);
        let t = Instant::now();
        let joined = client.group_join(foreign).await;
        self.emit(
            client,
            "hgg-join-abroad",
            matches!(joined, Ok(true)),
            t,
            format!("{joined:?}"),
        );
        let mut posted = Posted {
            group: foreign,
            subject: format!("Probe HGG notice {tag}"),
            attachment: format!("Probe HGG attachment {tag}"),
            notice: None,
        };
        if matches!(joined, Ok(true)) {
            let t = Instant::now();
            let mut events = client.subscribe();
            let sent = async {
                let card = p
                    .create_notecard(&posted.attachment, "", &format!("Attached, {tag}."))
                    .await
                    .map_err(|e| format!("the notecard: {e}"))?;
                // the partner's list has its new group once the region has sent it
                poll(WAIT, Duration::from_millis(500), || async {
                    p.state()
                        .groups
                        .iter()
                        .any(|g| g.id == foreign)
                        .then_some(())
                })
                .await;
                p.group_notice(
                    foreign,
                    &posted.subject,
                    "A notice across grids.",
                    Some(card),
                )
                .await
                .map_err(|e| format!("the notice: {e}"))
            }
            .await;
            posted.notice = match &sent {
                Ok(()) => {
                    next(&mut events, WAIT, |e| {
                        notice_im(e, foreign, &posted.subject, dialog::GROUP_NOTICE)
                    })
                    .await
                }
                Err(_) => None,
            };
            self.emit(
                client,
                "hgg-notice-delivered-abroad",
                posted.notice.is_some(),
                t,
                match (&sent, posted.notice) {
                    (Err(e), _) => e.clone(),
                    (Ok(()), None) => "no notice came".into(),
                    (Ok(()), Some(_)) => String::new(),
                },
            );
            let top = suitcase.unwrap_or_else(|| client.inventory_root());
            self.hgg_notice_steps(client, "hgg-foreign-abroad", &posted, top)
                .await;
        }

        // 4. the bot's home group, its notice listed, opened and taken there
        let top = suitcase.unwrap_or_else(|| client.inventory_root());
        self.hgg_notice_steps(client, "hgg-home-group-abroad", &home_group, top)
            .await;

        // 5. home: the partner's group (a proxy here), listed, opened and taken
        let back = format!("{}:{}", o.home_gate(), o.home);
        let home_ok = self
            .teleport_via(
                client,
                &format!("hgg-tp-home-to-{}", o.home),
                &back,
                &o.home,
                middle,
            )
            .await;
        self.logout(partner).await;
        if !home_ok || !matches!(joined, Ok(true)) {
            return;
        }
        tokio::time::sleep(SETTLE).await;
        let t = Instant::now();
        let _ = client.reload_groups().await;
        let listed = poll(WAIT, Duration::from_millis(500), || async {
            client
                .state()
                .groups
                .iter()
                .any(|g| g.id == foreign)
                .then_some(())
        })
        .await
        .is_some();
        self.emit(
            client,
            "hgg-proxy-in-home-list",
            listed,
            t,
            if listed {
                String::new()
            } else {
                "the partner's group is not in the bot's group list at home".into()
            },
        );
        self.hgg_notice_steps(
            client,
            "hgg-foreign-at-home",
            &posted,
            client.inventory_root(),
        )
        .await;
        let _ = client.group_leave(foreign).await;
    }

    /// A group of the bot's made at home, and a notice to it with a notecard attached.
    async fn hgg_group_with_notice(
        &mut self,
        client: &Client,
        what: &str,
        name: &str,
        tag: &str,
    ) -> Option<Posted> {
        let t = Instant::now();
        let mut events = client.subscribe();
        let made = async {
            let c = client
                .create_group(NewGroup {
                    name: name.to_owned(),
                    charter: "A group of the probe's.".into(),
                    show_in_list: true,
                    insignia: Uuid::nil(),
                    membership_fee: 0,
                    open_enrollment: true,
                    allow_publish: false,
                    mature_publish: false,
                })
                .await
                .map_err(|e| format!("create: {e}"))?;
            if !c.success || c.id.is_nil() {
                return Err(format!("create refused: {}", c.message));
            }
            poll(WAIT, Duration::from_millis(500), || async {
                client
                    .state()
                    .groups
                    .iter()
                    .any(|g| g.id == c.id)
                    .then_some(())
            })
            .await
            .ok_or("not in the bot's group list")?;
            let attachment = format!("Probe HGG home attachment {tag}");
            let card = client
                .create_notecard(&attachment, "", &format!("Attached at home, {tag}."))
                .await
                .map_err(|e| format!("the notecard: {e}"))?;
            let subject = format!("Probe HGG home notice {tag}");
            client
                .group_notice(c.id, &subject, "A notice of the home grid.", Some(card))
                .await
                .map_err(|e| format!("the notice: {e}"))?;
            Ok((c.id, subject, attachment))
        }
        .await;
        let (group, subject, attachment) = match made {
            Ok(v) => v,
            Err(e) => {
                self.emit(client, what, false, t, e);
                return None;
            }
        };
        let notice = next(&mut events, WAIT, |e| {
            notice_im(e, group, &subject, dialog::GROUP_NOTICE)
        })
        .await;
        self.emit(
            client,
            what,
            notice.is_some(),
            t,
            if notice.is_some() {
                String::new()
            } else {
                "the notice did not come".into()
            },
        );
        Some(Posted {
            group,
            subject,
            attachment,
            notice,
        })
    }

    /// The notice listed (GroupNoticesListRequest), opened (GroupNoticeRequest) and its
    /// attachment taken (IM_GROUP_NOTICE_INVENTORY_ACCEPTED) into `folder`'s tree.
    async fn hgg_notice_steps(
        &mut self,
        client: &Client,
        prefix: &str,
        posted: &Posted,
        folder: Uuid,
    ) {
        // listed
        let t = Instant::now();
        let list = client.group_notices(posted.group).await;
        let entry = list
            .as_ref()
            .ok()
            .and_then(|l| l.iter().find(|n| n.subject == posted.subject).cloned());
        self.emit(
            client,
            &format!("{prefix}-list"),
            entry.is_some(),
            t,
            match &list {
                Ok(l) => format!(
                    "{} notices, this one {}",
                    l.len(),
                    if entry.is_some() {
                        "listed"
                    } else {
                        "not listed"
                    }
                ),
                Err(e) => e.to_string(),
            },
        );
        let Some(notice) = entry.as_ref().map(|n| n.id).or(posted.notice) else {
            return;
        };

        // opened
        let t = Instant::now();
        let mut events = client.subscribe();
        let asked = client.open_group_notice(notice).await;
        let opened = match &asked {
            Ok(()) => {
                next(&mut events, WAIT, |e| {
                    notice_im(
                        e,
                        posted.group,
                        &posted.subject,
                        dialog::GROUP_NOTICE_REQUESTED,
                    )
                })
                .await
            }
            Err(_) => None,
        };
        self.emit(
            client,
            &format!("{prefix}-open"),
            opened.is_some(),
            t,
            match (&asked, opened) {
                (Err(e), _) => e.to_string(),
                (Ok(()), None) => "the notice was not sent".into(),
                (Ok(()), Some(_)) => String::new(),
            },
        );

        // its attachment taken: the region tells of the new item (UpdateCreateInventoryItem),
        // which must then be in the inventory; a copy from an earlier step of the same name is
        // not counted
        let t = Instant::now();
        let before = find_named(client, folder, &posted.attachment).await;
        let mut events = client.subscribe();
        let mut alerts = client.subscribe();
        let asked = client
            .accept_group_notice(posted.group, notice, folder)
            .await;
        let told = match &asked {
            Ok(()) => {
                next(&mut events, WAIT, |e| match e {
                    Event::InventoryAdded(items) => items
                        .iter()
                        .find(|i| i.name == posted.attachment && Some(i.id) != before)
                        .map(|i| i.id),
                    _ => None,
                })
                .await
            }
            Err(_) => None,
        };
        let got = match told {
            Some(id) => client.inventory_item(id).await.ok().flatten().map(|i| i.id),
            None => None,
        };
        let mut said = Vec::new();
        while let Ok(e) = alerts.try_recv() {
            if let Event::Alert(a) = e {
                said.push(a);
            }
        }
        self.emit(
            client,
            &format!("{prefix}-accept"),
            got.is_some(),
            t,
            match (&asked, told, got) {
                (Err(e), _, _) => e.to_string(),
                (Ok(()), None, _) => format!("no new item; alerts {said:?}"),
                (Ok(()), Some(id), None) => {
                    format!("told of item {id}, which is not in the inventory; alerts {said:?}")
                }
                (Ok(()), Some(_), Some(_)) => format!("alerts {said:?}"),
            },
        );
        if let Some(i) = got {
            let _ = client.remove_items(vec![i]).await;
        }
    }
}
