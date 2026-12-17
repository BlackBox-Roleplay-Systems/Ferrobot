//! The session's side of parcels: the bot's own parcel (ParcelProperties with sequence 0, which
//! the region sends on arrival and when the bot walks into another one, and which the bot asks
//! for with ParcelPropertiesRequest when it has none), its dwell (ParcelDwellRequest), its
//! global key (the RemoteParcelRequest capability) and its changes (the ParcelPropertiesUpdate
//! capability). As LLViewerParcelMgr does, and Aurora's session_land.rs.

use super::Session;
use crate::caps;
use crate::parcels::{self, AccessEntry, ParcelInfo};
use ferro_llsd::Llsd;
use ferro_msg::msgs::*;
use std::time::{Duration, Instant};
use tokio::sync::oneshot;
use uuid::Uuid;

/// An access list's replies stop coming: the list is complete.
const ACCESS_LIST_QUIET: Duration = Duration::from_secs(2);

/// What the bot asks of the region about a parcel, without an answer to wait for.
#[derive(Debug, Clone, PartialEq)]
pub enum ParcelAction {
    /// EjectUser: off the parcel (and banned, `ban`).
    Eject {
        target: Uuid,
        ban: bool,
    },
    /// FreezeUser.
    Freeze {
        target: Uuid,
        freeze: bool,
    },
    /// ParcelAccessListUpdate: the whole list (AL_ACCESS or AL_BAN) as it should be.
    AccessList {
        local_id: i32,
        flags: u32,
        entries: Vec<AccessEntry>,
    },
    /// ParcelReturnObjects: the objects of these owners (RT_LIST).
    ReturnObjects {
        local_id: i32,
        owners: Vec<Uuid>,
    },
    DeedToGroup {
        local_id: i32,
        group: Uuid,
    },
    /// ParcelRelease: abandon it.
    Release {
        local_id: i32,
    },
    Buy {
        local_id: i32,
        price: i32,
        area: i32,
    },
    /// ParcelReclaim: an estate manager takes it back.
    Reclaim {
        local_id: i32,
    },
    /// ParcelDivide: the land selected (region metres, on the 4 m grid) becomes a parcel of its
    /// own (LLViewerParcelMgr::subdivideParcel, the land tools' Subdivide).
    Divide {
        west: f32,
        south: f32,
        east: f32,
        north: f32,
    },
    /// ParcelJoin: the parcels the selection touches become one (LLViewerParcelMgr::joinParcel).
    Join {
        west: f32,
        south: f32,
        east: f32,
        north: f32,
    },
    /// ModifyLand: the land tools. A brush at a point (west = east, south = north), or a whole
    /// selection; `local_id` -1 as the viewer sends it, else the parcel the change is kept to.
    ModifyLand {
        action: u8,
        brush_size: f32,
        seconds: f32,
        height: f32,
        local_id: i32,
        west: f32,
        south: f32,
        east: f32,
        north: f32,
    },
}

/// One row of ParcelObjectOwnersReply.
#[derive(Debug, Clone, PartialEq)]
pub struct ObjectOwner {
    pub id: Uuid,
    pub is_group: bool,
    pub count: i32,
}

/// The sequence id of the agent's own parcel (LLViewerParcelMgr::processParcelProperties).
const AGENT_PARCEL: i32 = 0;
/// PARCEL_GRID_STEP_METERS: a parcel is made of 4 m cells.
const CELL: f32 = 4.0;

#[derive(Debug)]
pub(crate) enum ParcelRequest {
    /// The parcel the bot stands on, asked again.
    Properties { reply: oneshot::Sender<ParcelInfo> },
    /// The parcel of a 4 m cell of the region (x, y in cells), by its own sequence id.
    Cell {
        x: usize,
        y: usize,
        reply: oneshot::Sender<ParcelInfo>,
    },
    /// DirLandQuery: land for sale.
    LandSearch {
        flags: u32,
        kind: u32,
        price: i32,
        area: i32,
        start: i32,
        reply: oneshot::Sender<Vec<parcels::LandForSale>>,
    },
    /// A parcel's dwell (traffic).
    Dwell {
        local_id: i32,
        reply: oneshot::Sender<f32>,
    },
    /// The global key of the parcel the bot stands on.
    GlobalId {
        reply: oneshot::Sender<Result<Uuid, String>>,
    },
    /// The parcel changed as given (its local id says which).
    Update {
        parcel: Box<ParcelInfo>,
        reply: oneshot::Sender<Result<(), String>>,
    },
    /// An access list (AL_ACCESS or AL_BAN).
    AccessList {
        local_id: i32,
        flags: u32,
        reply: oneshot::Sender<Vec<AccessEntry>>,
    },
    /// Who owns objects on the parcel.
    ObjectOwners {
        local_id: i32,
        reply: oneshot::Sender<Vec<ObjectOwner>>,
    },
    Act {
        action: ParcelAction,
        reply: oneshot::Sender<()>,
    },
}

#[derive(Debug)]
struct AccessWait {
    local_id: i32,
    flags: u32,
    entries: Vec<AccessEntry>,
    last: Option<Instant>,
    asked: Instant,
    reply: oneshot::Sender<Vec<AccessEntry>>,
}

#[derive(Debug, Default)]
pub(super) struct ParcelWaits {
    properties: Vec<oneshot::Sender<ParcelInfo>>,
    /// Parcels asked by cell, by sequence id.
    cells: Vec<(i32, oneshot::Sender<ParcelInfo>)>,
    next_sequence: i32,
    /// Land searches, by query id.
    land: Vec<(Uuid, oneshot::Sender<Vec<parcels::LandForSale>>)>,
    dwell: Vec<(i32, oneshot::Sender<f32>)>,
    access: Vec<AccessWait>,
    owners: Vec<(i32, oneshot::Sender<Vec<ObjectOwner>>)>,
}

impl ParcelWaits {
    pub fn retain_open(&mut self) {
        self.properties.retain(|r| !r.is_closed());
        self.cells.retain(|(_, r)| !r.is_closed());
        self.land.retain(|(_, r)| !r.is_closed());
        self.dwell.retain(|(_, r)| !r.is_closed());
        self.owners.retain(|(_, r)| !r.is_closed());
        // an access list is complete once its replies stop; an empty one may not come at all
        let (done, waiting): (Vec<_>, Vec<_>) =
            std::mem::take(&mut self.access).into_iter().partition(|w| {
                w.reply.is_closed()
                    || w.last
                        .map_or(w.asked.elapsed() >= ACCESS_LIST_QUIET * 2, |t| {
                            t.elapsed() >= ACCESS_LIST_QUIET
                        })
            });
        self.access = waiting;
        for w in done {
            let _ = w.reply.send(w.entries);
        }
    }
}

impl Session<'_> {
    pub(super) fn on_parcel_request(&mut self, r: ParcelRequest) {
        let (agent, session) = (self.login.agent_id, self.login.session_id);
        match r {
            ParcelRequest::Properties { reply } => {
                // the 4 m cell the bot stands in, as a point selection does
                let p = self.position;
                let (west, south) = ((p.x / CELL).floor() * CELL, (p.y / CELL).floor() * CELL);
                let mut m = ParcelPropertiesRequest::default();
                m.agent_data.agent_id = agent;
                m.agent_data.session_id = session;
                m.parcel_data.sequence_id = AGENT_PARCEL;
                m.parcel_data.west = west;
                m.parcel_data.south = south;
                m.parcel_data.east = west + CELL;
                m.parcel_data.north = south + CELL;
                m.parcel_data.snap_selection = false;
                self.send(&m, true);
                self.parcel_waits.properties.push(reply);
            }
            ParcelRequest::Cell { x, y, reply } => {
                // sequence ids of their own, above the agent's parcel's 0 (RequestAllSimParcels)
                self.parcel_waits.next_sequence =
                    self.parcel_waits.next_sequence.max(0) % 1_000_000 + 1;
                let sequence = self.parcel_waits.next_sequence;
                let mut m = ParcelPropertiesRequest::default();
                m.agent_data.agent_id = agent;
                m.agent_data.session_id = session;
                m.parcel_data.sequence_id = sequence;
                m.parcel_data.west = x as f32 * CELL;
                m.parcel_data.south = y as f32 * CELL;
                m.parcel_data.east = (x + 1) as f32 * CELL;
                m.parcel_data.north = (y + 1) as f32 * CELL;
                m.parcel_data.snap_selection = false;
                self.send(&m, true);
                self.parcel_waits.cells.push((sequence, reply));
            }
            ParcelRequest::LandSearch {
                flags,
                kind,
                price,
                area,
                start,
                reply,
            } => {
                let query = Uuid::new_v4();
                let mut m = DirLandQuery::default();
                m.agent_data.agent_id = agent;
                m.agent_data.session_id = session;
                m.query_data.query_id = query;
                m.query_data.query_flags = flags;
                m.query_data.search_type = kind;
                m.query_data.price = price;
                m.query_data.area = area;
                m.query_data.query_start = start;
                self.send(&m, true);
                self.parcel_waits.land.push((query, reply));
            }
            ParcelRequest::Dwell { local_id, reply } => {
                let mut m = ParcelDwellRequest::default();
                m.agent_data.agent_id = agent;
                m.agent_data.session_id = session;
                m.data.local_id = local_id;
                self.send(&m, true);
                self.parcel_waits.dwell.push((local_id, reply));
            }
            ParcelRequest::GlobalId { reply } => {
                // LLRemoteParcelInfoProcessor::regionParcelInfoCoro: the point, the region's id
                // and its handle (8 bytes, big-endian)
                let Some(url) = self.caps.get("RemoteParcelRequest").cloned() else {
                    let _ = reply.send(Err("no RemoteParcelRequest capability".into()));
                    return;
                };
                let (region_id, handle) = {
                    let st = self.shared.state();
                    let r = st.region.as_ref();
                    (r.map(|r| r.id), r.map_or(0, |r| r.handle))
                };
                let p = self.position;
                let mut body = ferro_llsd::Map::new();
                body.insert(
                    "location".into(),
                    Llsd::Array(vec![
                        Llsd::Real(f64::from(p.x)),
                        Llsd::Real(f64::from(p.y)),
                        Llsd::Real(f64::from(p.z)),
                    ]),
                );
                if let Some(id) = region_id.filter(|id| !id.is_nil()) {
                    body.insert("region_id".into(), id.into());
                }
                body.insert(
                    "region_handle".into(),
                    Llsd::Binary(handle.to_be_bytes().to_vec()),
                );
                let http = self.http.clone();
                tokio::spawn(async move {
                    let answer = match caps::post_llsd(&http, &url, &Llsd::Map(body)).await {
                        Ok(v) => Some(v["parcel_id"].as_uuid())
                            .filter(|id| !id.is_nil())
                            .ok_or_else(|| "no parcel there".to_owned()),
                        Err(e) => Err(format!("RemoteParcelRequest: {e}")),
                    };
                    let _ = reply.send(answer);
                });
            }
            ParcelRequest::AccessList {
                local_id,
                flags,
                reply,
            } => {
                let mut m = ParcelAccessListRequest::default();
                m.agent_data.agent_id = agent;
                m.agent_data.session_id = session;
                m.data.sequence_id = 0;
                m.data.flags = flags;
                m.data.local_id = local_id;
                self.send(&m, true);
                self.parcel_waits.access.push(AccessWait {
                    local_id,
                    flags,
                    entries: Vec::new(),
                    last: None,
                    asked: Instant::now(),
                    reply,
                });
            }
            ParcelRequest::ObjectOwners { local_id, reply } => {
                let mut m = ParcelObjectOwnersRequest::default();
                m.agent_data.agent_id = agent;
                m.agent_data.session_id = session;
                m.parcel_data.local_id = local_id;
                self.send(&m, true);
                self.parcel_waits.owners.push((local_id, reply));
            }
            ParcelRequest::Act { action, reply } => {
                self.parcel_act(action);
                let _ = reply.send(());
            }
            ParcelRequest::Update { parcel, reply } => {
                let Some(url) = self.caps.get("ParcelPropertiesUpdate").cloned() else {
                    let _ = reply.send(Err("no ParcelPropertiesUpdate capability".into()));
                    return;
                };
                let body = parcels::update_body(&parcel);
                let http = self.http.clone();
                tokio::spawn(async move {
                    let answer = caps::post_llsd(&http, &url, &body)
                        .await
                        .map(|_| ())
                        .map_err(|e| format!("ParcelPropertiesUpdate: {e}"));
                    let _ = reply.send(answer);
                });
            }
        }
    }

    /// ParcelProperties on the event queue: the bot's own parcel when its sequence is 0.
    pub(super) fn on_parcel_properties(&mut self, body: &Llsd) {
        let p = parcels::parse_parcel_properties(body);
        if p.sequence_id != AGENT_PARCEL {
            let found = self
                .parcel_waits
                .cells
                .iter()
                .position(|(s, _)| *s == p.sequence_id);
            if let Some(i) = found {
                let (_, w) = self.parcel_waits.cells.remove(i);
                let _ = w.send(p);
            }
            return;
        }
        for w in self.parcel_waits.properties.drain(..) {
            let _ = w.send(p.clone());
        }
        self.shared.state_mut().parcel = Some(p);
    }

    pub(super) fn on_dwell_reply(&mut self, m: &ParcelDwellReply) {
        let local_id = m.data.local_id;
        let (now, later): (Vec<_>, Vec<_>) = std::mem::take(&mut self.parcel_waits.dwell)
            .into_iter()
            .partition(|(id, _)| *id == local_id);
        self.parcel_waits.dwell = later;
        for (_, w) in now {
            let _ = w.send(m.data.dwell);
        }
    }

    /// ParcelAccessListReply: a part of a list asked for.
    pub(super) fn on_access_list_reply(&mut self, m: &ParcelAccessListReply) {
        let Some(w) = self
            .parcel_waits
            .access
            .iter_mut()
            .find(|w| w.local_id == m.data.local_id && w.flags & m.data.flags != 0)
        else {
            return;
        };
        w.entries.extend(
            m.list
                .iter()
                .filter(|e| !e.id.is_nil())
                .map(|e| AccessEntry {
                    id: e.id,
                    time: e.time,
                    flags: e.flags,
                }),
        );
        w.last = Some(Instant::now());
        // a part not full is the last one
        if m.list.len() < parcels::PARCEL_MAX_ENTRIES_PER_PACKET {
            let i = self
                .parcel_waits
                .access
                .iter()
                .position(|w| w.local_id == m.data.local_id && w.flags & m.data.flags != 0);
            if let Some(i) = i {
                let w = self.parcel_waits.access.remove(i);
                let _ = w.reply.send(w.entries);
            }
        }
    }

    /// ParcelObjectOwnersReply (UDP, or the event queue on Second Life).
    pub(super) fn on_object_owners(&mut self, owners: Vec<ObjectOwner>) {
        // the reply does not say which parcel: the oldest question
        if !self.parcel_waits.owners.is_empty() {
            let (_, w) = self.parcel_waits.owners.remove(0);
            let _ = w.send(owners);
        }
    }

    fn parcel_act(&mut self, action: ParcelAction) {
        let (agent, session) = (self.login.agent_id, self.login.session_id);
        match action {
            ParcelAction::Eject { target, ban } => {
                // LLPanelLandAccess / LLFloaterEject: flags 1 also bans
                let mut m = EjectUser::default();
                m.agent_data.agent_id = agent;
                m.agent_data.session_id = session;
                m.data.target_id = target;
                m.data.flags = u32::from(ban);
                self.send(&m, true);
            }
            ParcelAction::Freeze { target, freeze } => {
                // flags 0 freezes, 1 frees (LLAvatarActions::freeze)
                let mut m = FreezeUser::default();
                m.agent_data.agent_id = agent;
                m.agent_data.session_id = session;
                m.data.target_id = target;
                m.data.flags = u32::from(!freeze);
                self.send(&m, true);
            }
            ParcelAction::AccessList {
                local_id,
                flags,
                entries,
            } => {
                // LLViewerParcelMgr::sendParcelAccessListUpdate
                let (sections, chunks) = parcels::access_list_chunks(&entries);
                let transaction = Uuid::new_v4();
                #[cfg(feature = "faults")]
                let agent = self
                    .shared
                    .faults
                    .claimed_agent()
                    .filter(|_| self.shared.faults_on())
                    .unwrap_or(agent);
                for (i, chunk) in chunks.iter().enumerate() {
                    let mut m = ParcelAccessListUpdate::default();
                    m.agent_data.agent_id = agent;
                    m.agent_data.session_id = session;
                    m.data.flags = flags;
                    m.data.local_id = local_id;
                    m.data.transaction_id = transaction;
                    m.data.sequence_id = i as i32 + 1;
                    m.data.sections = sections;
                    m.list = chunk
                        .iter()
                        .map(|e| parcel_access_list_update::List {
                            id: e.id,
                            time: e.time,
                            flags: e.flags,
                        })
                        .collect();
                    self.send(&m, true);
                }
            }
            ParcelAction::ReturnObjects { local_id, owners } => {
                // LLPanelLandObjects::callbackReturnOwnerList: a null task, then the owners
                let mut m = ParcelReturnObjects::default();
                m.agent_data.agent_id = agent;
                m.agent_data.session_id = session;
                m.parcel_data.local_id = local_id;
                m.parcel_data.return_type = parcels::RT_LIST;
                m.task_i_ds = vec![parcel_return_objects::TaskIDs {
                    task_id: Uuid::nil(),
                }];
                m.owner_i_ds = owners
                    .into_iter()
                    .map(|owner_id| parcel_return_objects::OwnerIDs { owner_id })
                    .collect();
                self.send(&m, true);
            }
            ParcelAction::DeedToGroup { local_id, group } => {
                let mut m = ParcelDeedToGroup::default();
                m.agent_data.agent_id = agent;
                m.agent_data.session_id = session;
                m.data.group_id = group;
                m.data.local_id = local_id;
                self.send(&m, true);
            }
            ParcelAction::Release { local_id } => {
                let mut m = ParcelRelease::default();
                m.agent_data.agent_id = agent;
                m.agent_data.session_id = session;
                m.data.local_id = local_id;
                self.send(&m, true);
            }
            ParcelAction::Buy {
                local_id,
                price,
                area,
            } => {
                // LLViewerParcelMgr::sendParcelBuy, for the bot itself
                let mut m = ParcelBuy::default();
                m.agent_data.agent_id = agent;
                m.agent_data.session_id = session;
                m.data.local_id = local_id;
                m.data.is_group_owned = false;
                m.data.remove_contribution = false;
                m.data.final_ = true;
                m.parcel_data.price = price;
                m.parcel_data.area = area;
                self.send(&m, true);
            }
            ParcelAction::Reclaim { local_id } => {
                let mut m = ParcelReclaim::default();
                m.agent_data.agent_id = agent;
                m.agent_data.session_id = session;
                m.data.local_id = local_id;
                self.send(&m, true);
            }
            ParcelAction::Divide {
                west,
                south,
                east,
                north,
            } => {
                let mut m = ParcelDivide::default();
                m.agent_data.agent_id = agent;
                m.agent_data.session_id = session;
                m.parcel_data.west = west;
                m.parcel_data.south = south;
                m.parcel_data.east = east;
                m.parcel_data.north = north;
                self.send(&m, true);
            }
            ParcelAction::Join {
                west,
                south,
                east,
                north,
            } => {
                let mut m = ParcelJoin::default();
                m.agent_data.agent_id = agent;
                m.agent_data.session_id = session;
                m.parcel_data.west = west;
                m.parcel_data.south = south;
                m.parcel_data.east = east;
                m.parcel_data.north = north;
                self.send(&m, true);
            }
            ParcelAction::ModifyLand {
                action,
                brush_size,
                seconds,
                height,
                local_id,
                west,
                south,
                east,
                north,
            } => {
                // LLToolBrushLand::modifyLandAtPointGlobal / modifyLandInSelectionGlobal: the old
                // brush index and the real size in ModifyBlockExtended
                let mut m = ModifyLand::default();
                m.agent_data.agent_id = agent;
                m.agent_data.session_id = session;
                m.modify_block.action = action;
                m.modify_block.brush_size = crate::land::brush_index(brush_size);
                m.modify_block.seconds = seconds;
                m.modify_block.height = height;
                m.parcel_data = vec![modify_land::ParcelData {
                    local_id,
                    west,
                    south,
                    east,
                    north,
                }];
                m.modify_block_extended = vec![modify_land::ModifyBlockExtended { brush_size }];
                self.send(&m, true);
            }
        }
    }

    /// LayerData: the ground's patches (land layers only; wind and clouds are left aside).
    pub(super) fn on_layer_data(&mut self, m: &LayerData) {
        let patches = crate::land::decode_land_layer(m.layer_id.type_, &m.layer_data.data);
        if !patches.is_empty() {
            self.shared.state_mut().terrain.add(patches);
        }
    }

    /// ParcelOverlay: a part of the region's parcel map.
    pub(super) fn on_parcel_overlay(&mut self, m: &ParcelOverlay) {
        self.shared
            .state_mut()
            .overlay
            .add(m.parcel_data.sequence_id, &m.parcel_data.data);
    }

    /// DirLandReply: the search's answer, by its query id.
    pub(super) fn on_land_reply(&mut self, m: &DirLandReply) {
        let Some(i) = self
            .parcel_waits
            .land
            .iter()
            .position(|(q, _)| *q == m.query_data.query_id)
        else {
            return;
        };
        let (_, w) = self.parcel_waits.land.remove(i);
        let found = m
            .query_replies
            .iter()
            .filter(|r| !r.parcel_id.is_nil())
            .map(|r| parcels::LandForSale {
                id: r.parcel_id,
                name: ferro_msg::field_str(&r.name),
                area: r.actual_area,
                price: r.sale_price,
                auction: r.auction,
                for_sale: r.for_sale,
            })
            .collect();
        let _ = w.send(found);
    }
}
