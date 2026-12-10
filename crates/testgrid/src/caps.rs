//! The regions' capabilities: the seed, and `EventQueueGet`, held like the grid's long poll.
//! A session's capabilities answer in the region its agent is in, and in the one a teleport is
//! taking it to; elsewhere, and once the session ended, they are gone (404).

use crate::http::Response;
use crate::{Seen, Shared};
use ferro_llsd::{Llsd, Map, from_xml, to_xml};
use std::sync::Arc;
use tokio::time::Instant;

pub async fn handle(
    shared: &Arc<Shared>,
    n: u32,
    region: usize,
    name: &str,
    method: &str,
    query: &str,
    body: &[u8],
) -> Response {
    match shared.state().sessions.get(&n) {
        // the agent's region, the one it moves to, or one where it is a child agent
        Some(s)
            if !s.ended
                && (s.region == region
                    || s.expected == Some(region)
                    || s.children.contains(&region)) => {}
        _ => return Response::status(404),
    }
    match (name, method) {
        ("seed", "POST") => seed(shared, n, region, body),
        ("simfeatures", "GET") => llsd_reply(&shared.cfg.simulator_features),
        // AIS: `query` holds the path after the cap's, with its query
        ("ais", _) => crate::ais::handle(&mut shared.state(), shared.agent_id, method, query, body),
        ("eq", "POST") => event_queue(shared, n, region).await,
        ("displaynames", "GET") => display_names(shared, n, query),
        ("groupmemberdata", "POST") => member_data(shared, body),
        ("chatsessionrequest", "POST") => chat_session_request(shared, body),
        ("groupapi", "GET" | "POST") => group_api(shared, method, query, body),
        ("appearance", "POST") => appearance(shared, body),
        ("viewerasset", "GET") => {
            let want = query
                .split('&')
                .find_map(|kv| kv.strip_prefix("gesture_id="))
                .and_then(|v| uuid::Uuid::parse_str(v).ok());
            match want {
                Some(id) if id == crate::inventory::GESTURE_ASSET => {
                    shared.saw(Seen::ViewerAsset { asset: id });
                    Response::new(200, "application/octet-stream", crate::inventory::gesture())
                }
                _ => Response::status(404),
            }
        }
        ("estateaccess", "GET") => {
            // the bot manages the estate; one resident is banned
            let entry = |k: &str, id: uuid::Uuid| {
                let mut m = Map::new();
                m.insert(k.into(), id.into());
                Llsd::Map(m)
            };
            let mut m = Map::new();
            m.insert(
                "Managers".into(),
                Llsd::Array(vec![entry("agent_id", shared.agent_id)]),
            );
            m.insert(
                "BannedAgents".into(),
                Llsd::Array(vec![entry("id", uuid::Uuid::from_u128(0xba11_0001))]),
            );
            m.insert("AllowedAgents".into(), Llsd::Array(vec![]));
            m.insert("AllowedGroups".into(), Llsd::Array(vec![]));
            llsd_reply(&Llsd::Map(m))
        }
        ("regioninfo", "POST") | ("estatechangeinfo", "POST") => {
            let Ok(v) = from_xml(body) else {
                return Response::status(400);
            };
            shared.saw(Seen::EstatePost {
                cap: name.to_owned(),
                body: ferro_llsd::to_xml_string(&v),
            });
            llsd_reply(&Llsd::Map(Map::new()))
        }
        ("remoteparcel", "POST") => {
            let mut m = Map::new();
            m.insert("parcel_id".into(), crate::parcels::PARCEL_ID.into());
            llsd_reply(&Llsd::Map(m))
        }
        ("parcelupdate", "POST") => {
            let Ok(v) = from_xml(body) else {
                return Response::status(400);
            };
            let parcel = {
                let mut st = shared.state();
                st.parcel.apply(&v);
                st.parcel.clone()
            };
            shared.saw(Seen::ParcelUpdate {
                parcel: Box::new(parcel.clone()),
            });
            // the region answers with the parcel as it is now
            shared.queue_event(n, "ParcelProperties", parcel.properties(0, shared.agent_id));
            llsd_reply(&Llsd::Map(Map::new()))
        }
        ("preferences", "POST") => {
            let Ok(v) = from_xml(body) else {
                return Response::status(400);
            };
            shared.saw(Seen::HoverHeight {
                height: format!("{:.1}", v["hover_height"].as_f64()),
            });
            llsd_reply(&Llsd::Map(Map::new()))
        }
        ("notecardsave", "POST") => {
            let Ok(v) = from_xml(body) else {
                return Response::status(400);
            };
            let mut m = Map::new();
            m.insert("state".into(), "upload".into());
            m.insert(
                "uploader".into(),
                format!(
                    "http://{}/cap/{n}/{region}/uploader?item={}",
                    shared.http_addr,
                    v["item_id"].as_uuid()
                )
                .into(),
            );
            llsd_reply(&Llsd::Map(m))
        }
        ("scriptsave" | "scripttasksave", "POST") => {
            let Ok(v) = from_xml(body) else {
                return Response::status(400);
            };
            let task = name == "scripttasksave";
            let mut m = Map::new();
            m.insert("state".into(), "upload".into());
            m.insert(
                "uploader".into(),
                format!(
                    "http://{}/cap/{n}/{region}/scriptuploader?task={}&item={}",
                    shared.http_addr,
                    u8::from(task),
                    v["item_id"].as_uuid()
                )
                .into(),
            );
            llsd_reply(&Llsd::Map(m))
        }
        ("scriptuploader", "POST") => {
            // a script saved into an object is compiled: a source with "ERROR" in it fails, as
            // OpenSim answers (compiled false, the errors); one saved to the inventory is only
            // stored, its answer without "compiled"
            let task = query.contains("task=1");
            let item: uuid::Uuid = query
                .split('&')
                .find_map(|kv| kv.strip_prefix("item="))
                .and_then(|i| i.parse().ok())
                .unwrap_or_default();
            let source = String::from_utf8_lossy(body).into_owned();
            let failed = source.contains("ERROR");
            shared.saw(Seen::ScriptSaved { item, task, source });
            let mut m = Map::new();
            m.insert("state".into(), "complete".into());
            m.insert("new_asset".into(), uuid::Uuid::new_v4().into());
            if task {
                m.insert("compiled".into(), (!failed).into());
                let errors: Vec<Llsd> = if failed {
                    vec!["(3, 9) : ERROR : syntax error".into()]
                } else {
                    Vec::new()
                };
                m.insert("errors".into(), Llsd::Array(errors));
            }
            llsd_reply(&Llsd::Map(m))
        }
        ("uploader", "POST") => {
            let item: uuid::Uuid = query
                .strip_prefix("item=")
                .and_then(|i| i.parse().ok())
                .unwrap_or_default();
            let asset = uuid::Uuid::new_v4();
            if let Some(i) = shared
                .state()
                .inventory
                .items
                .iter_mut()
                .find(|i| i.id == item)
            {
                i.asset_id = asset;
            }
            shared.saw(Seen::NotecardSaved {
                item,
                asset: String::from_utf8_lossy(body).into_owned(),
            });
            let mut m = Map::new();
            m.insert("state".into(), "complete".into());
            m.insert("new_asset".into(), asset.into());
            llsd_reply(&Llsd::Map(m))
        }
        ("agentprofile", "GET") => agent_profile(shared, query),
        ("newfileagentinventory", "POST") => new_file(shared, n, region, body),
        ("assetuploader", "POST") => asset_uploader(shared, query, body),
        ("fetchdescendents", "POST") => {
            let Ok(v) = from_xml(body) else {
                return Response::status(400);
            };
            let folders: Vec<uuid::Uuid> = v["folders"]
                .as_array()
                .iter()
                .map(|f| f["folder_id"].as_uuid())
                .collect();
            let reply = shared
                .state()
                .inventory
                .descendents(&folders, shared.agent_id);
            llsd_reply(&reply)
        }
        ("fetchitems", "POST") => {
            let Ok(v) = from_xml(body) else {
                return Response::status(400);
            };
            let ids: Vec<uuid::Uuid> = v["items"]
                .as_array()
                .iter()
                .map(|i| i["item_id"].as_uuid())
                .collect();
            let reply = shared.state().inventory.items(&ids, shared.agent_id);
            llsd_reply(&reply)
        }
        _ => Response::status(404),
    }
}

/// GET <AgentProfile>/<avatar> (Second Life's profile service): the profile and its picks; 404
/// for an avatar the grid does not know.
fn agent_profile(shared: &Arc<Shared>, avatar: &str) -> Response {
    let Ok(id) = uuid::Uuid::parse_str(avatar) else {
        return Response::status(404);
    };
    let picks = if id == shared.agent_id {
        Vec::new()
    } else {
        match crate::picks(id) {
            Some(picks) => picks,
            None => return Response::status(404),
        }
    };
    shared.saw(Seen::PicksRequest {
        avatar: id,
        cap: true,
    });
    let (about, image) = shared
        .state()
        .profiles
        .get(&id)
        .cloned()
        .unwrap_or_default();
    let picks: Vec<Llsd> = picks
        .into_iter()
        .map(|(pick, name)| {
            let mut m = Map::new();
            m.insert("id".into(), pick.into());
            m.insert("name".into(), name.into());
            Llsd::Map(m)
        })
        .collect();
    let mut m = Map::new();
    m.insert("id".into(), id.into());
    m.insert("sl_about_text".into(), about.into());
    m.insert("sl_image_id".into(), image.into());
    m.insert("fl_about_text".into(), "first life".into());
    m.insert("allow_publish".into(), true.into());
    m.insert("picks".into(), Llsd::Array(picks));
    llsd_reply(&Llsd::Map(m))
}

/// What an upload costs on this grid: the login's benefits, else nothing (OpenSim without money).
fn upload_cost(shared: &Arc<Shared>) -> i32 {
    shared.cfg.sound_upload_cost.unwrap_or(0)
}

/// An error as NewFileAgentInventory gives one (LLSDAssetUploadError).
fn upload_error(message: &str) -> Response {
    let mut error = Map::new();
    error.insert("message".into(), message.into());
    let mut m = Map::new();
    m.insert("state".into(), "error".into());
    m.insert("uploader".into(), "".into());
    m.insert("error".into(), Llsd::Map(error));
    llsd_reply(&Llsd::Map(m))
}

/// NewFileAgentInventory (LLResourceUploadInfo's request): sounds only here. The grid wants the
/// price it asks when it told it at login, and the L$ to pay it; it offers an uploader.
fn new_file(shared: &Arc<Shared>, n: u32, region: usize, body: &[u8]) -> Response {
    let Ok(v) = from_xml(body) else {
        return Response::status(400);
    };
    if v["asset_type"].as_str() != "sound" || v["inventory_type"].as_str() != "sound" {
        return upload_error("Only sounds upload on the test grid");
    }
    let price = upload_cost(shared);
    if shared.cfg.sound_upload_cost.is_some() && v["expected_upload_cost"].as_i32() != price {
        return upload_error("Expected upload cost does not match");
    }
    let mut st = shared.state();
    if !st
        .inventory
        .folders
        .iter()
        .any(|f| f.id == v["folder_id"].as_uuid())
    {
        return upload_error("Unknown folder");
    }
    if st.balance < price {
        return upload_error("Insufficient funds");
    }
    let id = uuid::Uuid::new_v4();
    st.asset_uploads.insert(id, v);
    drop(st);
    let mut m = Map::new();
    m.insert("state".into(), "upload".into());
    m.insert(
        "uploader".into(),
        format!(
            "http://{}/cap/{n}/{region}/assetuploader?upload={id}",
            shared.http_addr
        )
        .into(),
    );
    m.insert("upload_price".into(), price.into());
    llsd_reply(&Llsd::Map(m))
}

/// The uploader NewFileAgentInventory offered: the asset is stored, the item made in the folder
/// asked, the price paid.
fn asset_uploader(shared: &Arc<Shared>, query: &str, body: &[u8]) -> Response {
    let id: uuid::Uuid = query
        .strip_prefix("upload=")
        .and_then(|i| i.parse().ok())
        .unwrap_or_default();
    let price = upload_cost(shared);
    let (request, item, asset) = {
        let mut st = shared.state();
        let Some(request) = st.asset_uploads.remove(&id) else {
            return Response::status(404);
        };
        let (item, asset) = (uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
        st.balance -= price;
        st.inventory.items.push(crate::inventory::Item {
            id: item,
            parent: request["folder_id"].as_uuid(),
            name: request["name"].to_string_value(),
            asset_type: 1,
            inv_type: 1,
            asset_id: asset,
            flags: 0,
            created_at: 0,
        });
        (request, item, asset)
    };
    shared.saw(Seen::AssetUploaded {
        asset_type: request["asset_type"].to_string_value(),
        inventory_type: request["inventory_type"].to_string_value(),
        folder: request["folder_id"].as_uuid(),
        name: request["name"].to_string_value(),
        expected_cost: request["expected_upload_cost"].as_i32(),
        next_owner_mask: request["next_owner_mask"].as_i32(),
        len: body.len(),
        checksum: crate::checksum(body),
    });
    let mut m = Map::new();
    m.insert("state".into(), "complete".into());
    m.insert("new_asset".into(), asset.into());
    m.insert("new_inventory_item".into(), item.into());
    m.insert("upload_price".into(), price.into());
    llsd_reply(&Llsd::Map(m))
}

/// The seed answers with the capabilities it has among those asked for.
fn seed(shared: &Arc<Shared>, n: u32, region: usize, body: &[u8]) -> Response {
    let Ok(asked) = from_xml(body) else {
        return Response::status(400);
    };
    let caps: Vec<String> = asked
        .as_array()
        .iter()
        .map(|c| c.as_str().to_owned())
        .collect();
    shared.saw(Seen::SeedRequest {
        session: n,
        region,
        caps: caps.clone(),
    });
    let mut m = Map::new();
    if shared.cfg.display_names_cap && caps.iter().any(|c| c == "GetDisplayNames") {
        // granted without a trailing slash, as the grid does
        m.insert(
            "GetDisplayNames".into(),
            format!("http://{}/cap/{n}/{region}/displaynames", shared.http_addr).into(),
        );
    }
    for (cap, path) in [
        ("FetchInventoryDescendents2", "fetchdescendents"),
        ("FetchInventory2", "fetchitems"),
        ("UpdateNotecardAgentInventory", "notecardsave"),
        ("UpdateScriptAgent", "scriptsave"),
        ("UpdateScriptTask", "scripttasksave"),
        ("AgentPreferences", "preferences"),
        ("RemoteParcelRequest", "remoteparcel"),
        ("EstateAccess", "estateaccess"),
        ("ViewerAsset", "viewerasset"),
        ("DispatchRegionInfo", "regioninfo"),
        ("EstateChangeInfo", "estatechangeinfo"),
        ("ParcelPropertiesUpdate", "parcelupdate"),
        ("NewFileAgentInventory", "newfileagentinventory"),
    ] {
        if caps.iter().any(|c| c == cap) {
            m.insert(
                cap.into(),
                format!("http://{}/cap/{n}/{region}/{path}", shared.http_addr).into(),
            );
        }
    }
    if shared.cfg.agent_profile_cap && caps.iter().any(|c| c == "AgentProfile") {
        m.insert(
            "AgentProfile".into(),
            format!("http://{}/cap/{n}/{region}/agentprofile", shared.http_addr).into(),
        );
    }
    if caps.iter().any(|c| c == "SimulatorFeatures") {
        m.insert(
            "SimulatorFeatures".into(),
            format!("http://{}/cap/{n}/{region}/simfeatures", shared.http_addr).into(),
        );
    }
    if shared.cfg.ais && caps.iter().any(|c| c == "InventoryAPIv3") {
        m.insert(
            "InventoryAPIv3".into(),
            format!("http://{}/cap/{n}/{region}/ais", shared.http_addr).into(),
        );
    }
    for cap in &shared.cfg.extra_caps {
        if caps.iter().any(|c| c == cap) && !m.contains_key(cap) {
            m.insert(
                cap.clone(),
                format!(
                    "http://{}/cap/{n}/{region}/x-{}",
                    shared.http_addr,
                    cap.to_ascii_lowercase()
                )
                .into(),
            );
        }
    }
    if caps.iter().any(|c| c == "UpdateAvatarAppearance") {
        m.insert(
            "UpdateAvatarAppearance".into(),
            format!("http://{}/cap/{n}/{region}/appearance", shared.http_addr).into(),
        );
    }
    if caps.iter().any(|c| c == "GroupAPIv1") {
        m.insert(
            "GroupAPIv1".into(),
            format!("http://{}/cap/{n}/{region}/groupapi", shared.http_addr).into(),
        );
    }
    if caps.iter().any(|c| c == "ChatSessionRequest") {
        m.insert(
            "ChatSessionRequest".into(),
            format!(
                "http://{}/cap/{n}/{region}/chatsessionrequest",
                shared.http_addr
            )
            .into(),
        );
    }
    if shared.cfg.member_data_cap && caps.iter().any(|c| c == "GroupMemberData") {
        m.insert(
            "GroupMemberData".into(),
            format!(
                "http://{}/cap/{n}/{region}/groupmemberdata",
                shared.http_addr
            )
            .into(),
        );
    }
    if caps.iter().any(|c| c == "EventQueueGet") {
        m.insert(
            "EventQueueGet".into(),
            format!("http://{}/cap/{n}/{region}/eq", shared.http_addr).into(),
        );
    }
    llsd_reply(&Llsd::Map(m))
}

/// A poll is answered at once when events wait, else held until one comes or `eq_hold` passes,
/// then 502 as the grid's queue answers an idle poll. Events go out on the queue of the region
/// the agent is in; a region where it is a child agent holds its polls, with nothing to say. A
/// closed queue, an ended session, a region the agent left: 404. A failing queue: 503 at once.
async fn event_queue(shared: &Arc<Shared>, n: u32, region: usize) -> Response {
    shared.saw(Seen::EventQueuePoll { session: n, region });
    let deadline = Instant::now() + shared.cfg.eq_hold;
    loop {
        let wake = shared.eq_wake.notified();
        tokio::pin!(wake);
        wake.as_mut().enable();
        {
            let mut st = shared.state();
            let Some(s) = st.sessions.get_mut(&n) else {
                return Response::status(404);
            };
            let here = s.region == region;
            let child = s.children.contains(&region);
            if s.ended || (here && s.close_queue) || (!here && !child && s.expected != Some(region))
            {
                return Response::status(404);
            }
            if here && s.fail_queue {
                return Response::status(503);
            }
            if here && !s.events.is_empty() {
                s.eq_id += 1;
                let events: Vec<Llsd> = s
                    .events
                    .drain(..)
                    .map(|(message, body)| {
                        let mut e = Map::new();
                        e.insert("message".into(), message.into());
                        e.insert("body".into(), body);
                        Llsd::Map(e)
                    })
                    .collect();
                let mut m = Map::new();
                m.insert("events".into(), Llsd::Array(events));
                m.insert("id".into(), s.eq_id.into());
                return llsd_reply(&Llsd::Map(m));
            }
        }
        if tokio::time::timeout_at(deadline, wake).await.is_err() {
            return Response::status(502);
        }
    }
}

/// The People API: `?ids=<id>&ids=<id>…`; `agents` for the avatars the grid knows, `bad_ids`
/// for the others (LLAvatarNameCache reads both).
fn display_names(shared: &Arc<Shared>, n: u32, query: &str) -> Response {
    let ids: Vec<uuid::Uuid> = query
        .split('&')
        .filter_map(|p| p.strip_prefix("ids="))
        .filter_map(|id| id.parse().ok())
        .collect();
    shared.saw(Seen::DisplayNamesRequest {
        session: n,
        ids: ids.clone(),
    });
    let cfg = &shared.cfg;
    let mut agents = Vec::new();
    let mut bad = Vec::new();
    for id in ids {
        let Some(r) = cfg.residents.iter().find(|r| r.id == id) else {
            bad.push(Llsd::from(id));
            continue;
        };
        let username = if r.last == "Resident" {
            r.first.to_lowercase()
        } else {
            format!("{}.{}", r.first, r.last).to_lowercase()
        };
        let chosen = cfg
            .display_names
            .iter()
            .find(|(who, _)| *who == id)
            .map(|(_, name)| name.clone());
        let mut a = Map::new();
        a.insert("id".into(), id.into());
        a.insert("username".into(), username.into());
        a.insert(
            "display_name".into(),
            chosen
                .clone()
                .unwrap_or_else(|| format!("{} {}", r.first, r.last))
                .into(),
        );
        a.insert("legacy_first_name".into(), r.first.clone().into());
        a.insert("legacy_last_name".into(), r.last.clone().into());
        a.insert("is_display_name_default".into(), chosen.is_none().into());
        agents.push(Llsd::Map(a));
    }
    let mut m = Map::new();
    m.insert("agents".into(), Llsd::Array(agents));
    m.insert("bad_ids".into(), Llsd::Array(bad));
    llsd_reply(&Llsd::Map(m))
}

/// GroupMemberData: `{group_id}` in, the whole member list out; a group the bot is not in: 403.
fn member_data(shared: &Arc<Shared>, body: &[u8]) -> Response {
    let Ok(asked) = from_xml(body) else {
        return Response::status(400);
    };
    let group = asked["group_id"].as_uuid();
    shared.saw(Seen::GroupMembersRequest { group, cap: true });
    let found = shared
        .state()
        .groups
        .iter()
        .find(|g| g.id == group && g.bot_member)
        .cloned();
    match found {
        Some(g) => llsd_reply(&crate::groups::member_data(&g, shared.agent_id)),
        None => Response::status(403),
    }
}

/// GroupAPIv1, the group bans: `?group_id=`; GET the list, POST `{ban_action, ban_ids}`. A group
/// the bot is not in, or where it has no ban power: 403.
fn group_api(shared: &Arc<Shared>, method: &str, query: &str, body: &[u8]) -> Response {
    let group = query
        .split('&')
        .find_map(|p| p.strip_prefix("group_id="))
        .and_then(|g| g.parse::<uuid::Uuid>().ok())
        .unwrap_or_default();
    let mut st = shared.state();
    let allowed = st
        .groups
        .iter()
        .any(|g| g.id == group && g.bot_member && g.powers & crate::groups::GROUP_BAN_ACCESS != 0);
    if !allowed {
        return Response::status(403);
    }
    if method == "POST" {
        let Ok(v) = from_xml(body) else {
            return Response::status(400);
        };
        let ids: Vec<uuid::Uuid> = v["ban_ids"].as_array().iter().map(Llsd::as_uuid).collect();
        let ban = v["ban_action"].as_i32() == 1;
        let list = st.bans.entry(group).or_default();
        for id in &ids {
            list.retain(|b| b != id);
            if ban {
                list.push(*id);
            }
        }
        let reply = st.ban_reply;
        drop(st);
        shared.saw(Seen::GroupBanChange { group, ids, ban });
        return match reply {
            crate::BanReply::Llsd => llsd_reply(&Llsd::Map(Map::new())),
            crate::BanReply::Empty => Response::new(200, "text/html", Vec::new()),
            crate::BanReply::ErrorAfterApplying => Response::status(502),
        };
    }
    let mut list = Map::new();
    for id in st.bans.get(&group).into_iter().flatten() {
        list.insert(id.to_string(), Llsd::Map(Map::new()));
    }
    let mut v = Map::new();
    v.insert("group_id".into(), group.into());
    v.insert("ban_list".into(), Llsd::Map(list));
    llsd_reply(&Llsd::Map(v))
}

/// The outfit's version, as the grid keeps it.
const COF_VERSION: i32 = 7;

/// UpdateAvatarAppearance: the outfit baked when the version is right, else the one expected, as
/// the grid answers (LLAppearanceMgr reads `success`, `error`, `expected`).
fn appearance(shared: &Arc<Shared>, body: &[u8]) -> Response {
    let Ok(v) = from_xml(body) else {
        return Response::status(400);
    };
    let version = v["cof_version"].as_i32();
    shared.saw(Seen::AppearanceRequest {
        cof_version: version,
    });
    let mut m = Map::new();
    if version == COF_VERSION {
        m.insert("success".into(), true.into());
    } else {
        m.insert("success".into(), false.into());
        m.insert("error".into(), "Cof Version Mismatch".into());
        m.insert("expected".into(), COF_VERSION.into());
    }
    llsd_reply(&Llsd::Map(m))
}

/// ChatSessionRequest: "accept invitation" joins the bot to a group chat.
fn chat_session_request(shared: &Arc<Shared>, body: &[u8]) -> Response {
    let Ok(v) = from_xml(body) else {
        return Response::status(400);
    };
    let group = v["session-id"].as_uuid();
    if v["method"].as_str() == "accept invitation" {
        shared.saw(Seen::GroupChatAccept { group });
        shared.state().group_chats.insert(group);
    }
    llsd_reply(&Llsd::Map(Map::new()))
}

fn llsd_reply(v: &Llsd) -> Response {
    Response::new(200, "application/llsd+xml", to_xml(v))
}
