//! The state the client keeps, read by the bot's services: who it is, where, its groups.

use glam::Vec3;
use std::time::{Duration, Instant, SystemTime};
use uuid::Uuid;

#[derive(Debug, Clone, Default)]
pub struct State {
    /// In world: arrived in a region and not disconnected since.
    pub online: bool,
    /// What kind of grid this is, for the Second Life guard (crate::grid): set from the login
    /// address before the login, made stricter by what the grid says.
    pub grid: crate::grid::GridKind,
    /// The simulator's version, as the region said on arrival (AgentMovementComplete's
    /// ChannelVersion).
    pub simulator_version: String,
    pub agent_id: Uuid,
    /// "First Last"
    pub name: String,
    pub region: Option<Region>,
    /// The neighbour regions the bot keeps a circuit to (handle, name once its handshake came),
    /// when the network task keeps them (`Network::set_neighbours`).
    pub neighbours: Vec<(u64, String)>,
    /// In the region, as the region last said.
    pub position: Vec3,
    pub home: Option<Home>,
    pub active_group: Option<ActiveGroup>,
    pub groups: Vec<Group>,
    /// The inventory's root folder (the login's inventory-root).
    pub inventory_root: Uuid,
    /// The library's root folder and its owner (the login's inventory-lib-root and -owner).
    pub library_root: Uuid,
    pub library_owner: Uuid,
    /// Where viewers fetch avatars' server-side bakes (the login's `agent_appearance_service`).
    pub agent_appearance_service: Option<String>,
    /// What uploading a sound costs, when the login said.
    pub sound_upload_cost: Option<i32>,
    /// The bot's friends (the login's buddy list, then the friendships it accepts).
    pub friends: Vec<Uuid>,
    /// The friends online (OnlineNotification, OfflineNotification).
    pub friends_online: Vec<Uuid>,
    /// The avatars in the region, the bot left out (CoarseLocationUpdate).
    pub nearby: Vec<Uuid>,
    /// Where they stand, as coarse as the region tells it (whole metres, heights by 4 m).
    pub nearby_positions: std::collections::HashMap<Uuid, Vec3>,
    /// The avatars the region's object updates place, the bot left out (within its draw
    /// distance; seated ones on their seats).
    pub avatars: std::collections::HashMap<Uuid, Vec3>,
    /// What the region last said each avatar looks like (AvatarAppearance), the bot's own
    /// included: with server-side baking it sends the bot its own bakes.
    pub appearances: std::collections::HashMap<Uuid, crate::appearance::Appearance>,
    /// Where friends were last found on the map (FindAgent).
    pub friend_locations: std::collections::HashMap<Uuid, FriendLocation>,
    /// The mute list, once the grid has sent it.
    pub mute_list: Option<Vec<crate::mutes::Mute>>,
    /// The parcel the bot stands on (ParcelProperties).
    pub parcel: Option<crate::parcels::ParcelInfo>,
    /// Every parcel of the region, once asked for (UpdateListOfParcels).
    pub region_parcels: Option<crate::parcels::RegionParcels>,
    /// The region's ground, as far as its LayerData patches have come.
    pub terrain: crate::land::Terrain,
    /// The region's parcel overlay (ParcelOverlay), sent on arrival and after every change.
    pub overlay: crate::land::Overlay,
    /// The animations the region says the bot plays (AvatarAnimation).
    pub animations: Vec<Uuid>,
    /// Marked away (SetAway).
    pub away: bool,
    /// The object the bot sits on (AvatarSitResponse), until it stands.
    pub sitting_on: Option<Uuid>,
    pub flying: bool,
    /// The L$ balance, once the grid has said it (MoneyBalanceReply), and how many times it has.
    pub balance: Option<i32>,
    pub balance_updates: u64,
    /// The group chats the bot is in (their session id is the group's).
    pub group_chats: Vec<Uuid>,
    /// Logins that reached the region since the start.
    pub logins: u32,
    pub online_since: Option<SystemTime>,
    pub last_packet: Option<Instant>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Region {
    pub name: String,
    pub handle: u64,
    /// The region's id (RegionHandshake).
    pub id: Uuid,
    /// The bot manages this region's estate (RegionHandshake's IsEstateManager).
    pub estate_manager: bool,
    /// What the grid sells it as (RegionHandshake's ProductName): "Estate / Full Region"…
    pub product: String,
    /// The region bakes the bot's outfit itself (RegionHandshake's RegionProtocols bit 0).
    pub server_bakes: bool,
}

/// Where "home" is (the login reply's `home`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Home {
    pub region_handle: u64,
    pub position: Vec3,
    pub look_at: Vec3,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ActiveGroup {
    pub id: Uuid,
    pub name: String,
    pub title: String,
}

/// A group the bot is in (AgentGroupDataUpdate).
#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    pub id: Uuid,
    pub name: String,
    pub insignia: Uuid,
    /// GP_* bits of the bot's roles in the group.
    pub powers: u64,
    pub accept_notices: bool,
    pub contribution: i32,
}

/// What a health check reads.
#[derive(Debug, Clone, PartialEq)]
pub struct Health {
    pub online: bool,
    pub region: Option<String>,
    pub since_last_packet: Option<Duration>,
    pub logins: u32,
}

impl State {
    pub fn health(&self) -> Health {
        Health {
            online: self.online,
            region: self.region.as_ref().map(|r| r.name.clone()),
            since_last_packet: self.last_packet.map(|t| t.elapsed()),
            logins: self.logins,
        }
    }
}

/// A region handle from the region's corner on the grid, in metres.
pub fn region_handle(x: u32, y: u32) -> u64 {
    (u64::from(x) << 32) | u64::from(y)
}

/// A friend found on the map.
#[derive(Debug, Clone, PartialEq)]
pub struct FriendLocation {
    pub region_handle: u64,
    /// In the region.
    pub position: Vec3,
    pub at: std::time::SystemTime,
}
