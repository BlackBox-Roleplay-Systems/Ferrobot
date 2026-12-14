//! Port of aurora-net/src/groups.rs (Aurora Viewer, see NOTICE.md), without what a bot does not
//! use yet (notices, bans, role and group edits).
//!
//! The data of one group as LLGroupMgr keeps it (indra/newview/llgroupmgr.cpp,
//! roles_constants.h, llpanelgroupnotices.cpp, originally LGPL 2.1): its
//! members (GroupMembersReply, or the GroupMemberData capability), roles
//! (GroupRoleDataReply), role / member pairs (GroupRoleMembersReply), the
//! titles we can wear (GroupTitlesReply) and its notice list
//! (GroupNoticesListReply). The requests carry a random request id that the
//! replies repeat: a reply to an older request is dropped by the viewer.

use ferro_llsd::{Llsd, llsd_map};
use ferro_msg::field_str;
use ferro_msg::msgs;
use uuid::Uuid;

/// Group abilities (roles_constants.h GP_*), the bits of a role's or a
/// member's powers.
pub mod powers {
    pub const MEMBER_INVITE: u64 = 1 << 1;
    pub const MEMBER_EJECT: u64 = 1 << 2;
    pub const MEMBER_OPTIONS: u64 = 1 << 3;
    pub const ROLE_CREATE: u64 = 1 << 4;
    pub const ROLE_DELETE: u64 = 1 << 5;
    pub const ROLE_PROPERTIES: u64 = 1 << 6;
    pub const ROLE_ASSIGN_MEMBER_LIMITED: u64 = 1 << 7;
    pub const ROLE_ASSIGN_MEMBER: u64 = 1 << 8;
    pub const ROLE_REMOVE_MEMBER: u64 = 1 << 9;
    pub const ROLE_CHANGE_ACTIONS: u64 = 1 << 10;
    pub const GROUP_CHANGE_IDENTITY: u64 = 1 << 11;
    pub const SESSION_JOIN: u64 = 1 << 16;
    pub const SESSION_VOICE: u64 = 1 << 27;
    pub const ACCOUNTING_ACCOUNTABLE: u64 = 1 << 40;
    pub const NOTICES_SEND: u64 = 1 << 42;
    pub const NOTICES_RECEIVE: u64 = 1 << 43;
    pub const MEMBER_VISIBLE_IN_DIR: u64 = 1 << 47;
    pub const GROUP_BAN_ACCESS: u64 = 1 << 51;
}

/// Where a member was last seen (the OnlineStatus string: "Online", or
/// the date of their last login as MM/DD/YYYY).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LastSeen {
    Online,
    /// (year, month, day).
    Date(u16, u8, u8),
    /// Hidden, or a text we do not read: shown as it came.
    Other(String),
}

impl LastSeen {
    /// The OnlineStatus text (LLGroupMgr::processGroupMembersReply then
    /// formatDateString reads "Online" or a MM/DD/YYYY date).
    pub fn parse(text: &str) -> LastSeen {
        let text = text.trim();
        if text == "Online" {
            return LastSeen::Online;
        }
        let parts: Vec<&str> = text.split('/').collect();
        if let [m, d, y] = parts[..]
            && let (Ok(m), Ok(d), Ok(y)) = (m.parse::<u8>(), d.parse::<u8>(), y.parse::<u16>())
            && (1..=12).contains(&m)
            && (1..=31).contains(&d)
        {
            return LastSeen::Date(y, m, d);
        }
        LastSeen::Other(text.to_owned())
    }

    /// Most recent first: online, then by date, the unreadable texts last
    /// (the order of the "status" column, sorted on the reformatted dates).
    pub fn rank(&self) -> (u8, u16, u8, u8) {
        match self {
            LastSeen::Online => (2, 0, 0, 0),
            LastSeen::Date(y, m, d) => (1, *y, *m, *d),
            LastSeen::Other(_) => (0, 0, 0, 0),
        }
    }
}

/// One member (LLGroupMemberData).
#[derive(Debug, Clone, PartialEq)]
pub struct GroupMember {
    pub id: Uuid,
    /// Land donated to the group, in m².
    pub contribution: i32,
    pub powers: u64,
    pub title: String,
    pub last_seen: LastSeen,
    pub is_owner: bool,
}

/// One role (LLGroupRoleData). The "everyone" role has the nil id.
#[derive(Debug, Clone, PartialEq)]
pub struct GroupRole {
    pub id: Uuid,
    pub name: String,
    pub title: String,
    pub description: String,
    pub powers: u64,
    pub members: u32,
}

/// A title we can wear in the group, the one of one of our roles
/// (LLGroupTitle).
#[derive(Debug, Clone, PartialEq)]
pub struct GroupTitle {
    pub title: String,
    pub role: Uuid,
    pub selected: bool,
}

/// A page of members: one GroupMembersReply packet, or the whole list of
/// the GroupMemberData capability.
#[derive(Debug, Clone, PartialEq)]
pub struct MembersPage {
    pub group: Uuid,
    pub request: Uuid,
    /// The total the group has (MemberCount); the list is complete once
    /// that many arrived.
    pub total: i32,
    pub members: Vec<GroupMember>,
    /// The capability answered with the whole list at once.
    pub whole: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RolesPage {
    pub group: Uuid,
    pub request: Uuid,
    pub total: i32,
    pub roles: Vec<GroupRole>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RoleMembersPage {
    pub group: Uuid,
    pub request: Uuid,
    pub total_pairs: u32,
    /// (role, member).
    pub pairs: Vec<(Uuid, Uuid)>,
}

/// The roles the server names in English, as LLGroupMgr renames them
/// (lldatagroups.cpp creates them under these names).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuiltinRole {
    Everyone,
    Officers,
    Owners,
}

impl BuiltinRole {
    pub fn of(name: &str) -> Option<BuiltinRole> {
        match name {
            "Everyone" => Some(BuiltinRole::Everyone),
            "Officers" => Some(BuiltinRole::Officers),
            "Owners" => Some(BuiltinRole::Owners),
            _ => None,
        }
    }
}

/// LLGroupMgr::processGroupMembersReply; the null ids are skipped.
pub fn members_reply(m: &msgs::GroupMembersReply) -> MembersPage {
    MembersPage {
        group: m.group_data.group_id,
        request: m.group_data.request_id,
        total: m.group_data.member_count,
        members: if m.group_data.member_count > 0 {
            m.member_data
                .iter()
                .filter(|d| !d.agent_id.is_nil())
                .map(|d| GroupMember {
                    id: d.agent_id,
                    contribution: d.contribution,
                    powers: d.agent_powers,
                    title: field_str(&d.title),
                    last_seen: LastSeen::parse(&field_str(&d.online_status)),
                    is_owner: d.is_owner,
                })
                .collect()
        } else {
            Vec::new()
        },
        whole: false,
    }
}

/// LLGroupMgr::processGroupRoleDataReply.
pub fn roles_reply(m: &msgs::GroupRoleDataReply) -> RolesPage {
    RolesPage {
        group: m.group_data.group_id,
        request: m.group_data.request_id,
        total: m.group_data.role_count,
        roles: m
            .role_data
            .iter()
            .map(|r| GroupRole {
                id: r.role_id,
                name: field_str(&r.name),
                title: field_str(&r.title),
                description: field_str(&r.description),
                powers: r.powers,
                members: r.members,
            })
            .collect(),
    }
}

/// LLGroupMgr::processGroupRoleMembersReply: the pairs with a null id are
/// counted but not kept.
pub fn role_members_reply(m: &msgs::GroupRoleMembersReply) -> RoleMembersPage {
    RoleMembersPage {
        group: m.agent_data.group_id,
        request: m.agent_data.request_id,
        total_pairs: m.agent_data.total_pairs,
        pairs: m
            .member_data
            .iter()
            .map(|d| (d.role_id, d.member_id))
            .collect(),
    }
}

/// LLGroupMgr::processGroupTitlesReply: titles left empty are not offered.
pub fn titles_reply(m: &msgs::GroupTitlesReply) -> Vec<GroupTitle> {
    m.group_data
        .iter()
        .map(|d| GroupTitle {
            title: field_str(&d.title),
            role: d.role_id,
            selected: d.selected,
        })
        .filter(|t| !t.title.is_empty())
        .collect()
}

/// The body of a GroupMemberData request (LLGroupMgr::groupMembersRequestCoro
/// with no page size and no sorting, as sendCapGroupMembersRequest is called
/// by the group panels).
pub fn member_data_body(group: Uuid) -> Llsd {
    llsd_map! { "group_id" => group }
}

/// A hexadecimal power mask of the capability ("powers", "default_powers").
fn hex_powers(v: &Llsd) -> u64 {
    u64::from_str_radix(v.as_str().trim(), 16).unwrap_or(0)
}

/// LLGroupMgr::processCapGroupMembersResponse: every member, the title an
/// index into "titles" (the first by default), the powers those of
/// "defaults" unless given, a member without "last_login" of unknown status.
pub fn member_data_response(v: &Llsd, request: Uuid) -> Option<MembersPage> {
    let group = v["group_id"].as_uuid();
    let members = v["members"].as_map()?;
    let titles = v["titles"].as_array();
    let default_title = titles
        .first()
        .map(|t| t.to_string_value())
        .unwrap_or_default();
    let default_powers = hex_powers(&v["defaults"]["default_powers"]);
    let list: Vec<GroupMember> = members
        .iter()
        .filter_map(|(id, info)| {
            let id = Uuid::parse_str(id).ok().filter(|id| !id.is_nil())?;
            Some(GroupMember {
                id,
                contribution: info["donated_square_meters"].as_i32(),
                powers: if info.has("powers") {
                    hex_powers(&info["powers"])
                } else {
                    default_powers
                },
                title: if info.has("title") {
                    usize::try_from(info["title"].as_i32())
                        .ok()
                        .and_then(|i| titles.get(i))
                        .map(|t| t.to_string_value())
                        .unwrap_or_default()
                } else {
                    default_title.clone()
                },
                last_seen: if info.has("last_login") {
                    LastSeen::parse(info["last_login"].as_str())
                } else {
                    LastSeen::Other("unknown".into())
                },
                is_owner: info.has("owner"),
            })
        })
        .collect();
    Some(MembersPage {
        group,
        request,
        total: list.len() as i32,
        members: list,
        whole: true,
    })
}

/// Roles a member can be invited into (LLPanelGroupInvite::impl::addRoleNames):
/// every role for an owner, with "assign members to any role" every role
/// but the owners', with "assign members to our roles" the roles we have;
/// "everyone" always.
pub fn invite_roles<'a>(
    roles: &'a [GroupRole],
    my_roles: &[Uuid],
    my_powers: u64,
    owner_role: Uuid,
    i_am_owner: bool,
) -> Vec<&'a GroupRole> {
    let any = my_powers & powers::ROLE_ASSIGN_MEMBER != 0;
    let limited = my_powers & powers::ROLE_ASSIGN_MEMBER_LIMITED != 0;
    roles
        .iter()
        .filter(|r| {
            i_am_owner
                || (any && r.id != owner_role)
                || (limited && my_roles.contains(&r.id))
                || r.id.is_nil()
        })
        .collect()
}

/// Ejections per EjectGroupMemberRequest and role changes per
/// GroupRoleChanges: Firestorm starts a new message when one is full
/// (isSendFull); these keep each one well under a packet.
const EJECTS_PER_MESSAGE: usize = 50;
const ROLE_CHANGES_PER_MESSAGE: usize = 30;

/// LLGroupMgr::sendGroupMemberEjects: the members, by messages. Our own id
/// is left out ("Can't use 'eject' to leave a group").
pub fn eject_messages(
    agent: Uuid,
    session: Uuid,
    group: Uuid,
    members: &[Uuid],
) -> Vec<msgs::EjectGroupMemberRequest> {
    let members: Vec<Uuid> = members
        .iter()
        .copied()
        .filter(|m| *m != agent && !m.is_nil())
        .collect();
    members
        .chunks(EJECTS_PER_MESSAGE)
        .map(|chunk| {
            let mut m = msgs::EjectGroupMemberRequest::default();
            m.agent_data.agent_id = agent;
            m.agent_data.session_id = session;
            m.group_data.group_id = group;
            m.eject_data = chunk
                .iter()
                .map(|id| msgs::eject_group_member_request::EjectData { ejectee_id: *id })
                .collect();
            m
        })
        .collect()
}

/// A member added to or removed from a role (LLRoleMemberChange: RMC_ADD 0,
/// RMC_REMOVE 1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RoleChange {
    pub role: Uuid,
    pub member: Uuid,
    pub add: bool,
}

/// LLGroupMgr::sendGroupRoleMemberChanges.
pub fn role_change_messages(
    agent: Uuid,
    session: Uuid,
    group: Uuid,
    changes: &[RoleChange],
) -> Vec<msgs::GroupRoleChanges> {
    changes
        .chunks(ROLE_CHANGES_PER_MESSAGE)
        .map(|chunk| {
            let mut m = msgs::GroupRoleChanges::default();
            m.agent_data.agent_id = agent;
            m.agent_data.session_id = session;
            m.agent_data.group_id = group;
            m.role_change = chunk
                .iter()
                .map(|c| msgs::group_role_changes::RoleChange {
                    role_id: c.role,
                    member_id: c.member,
                    change: if c.add { 0 } else { 1 },
                })
                .collect();
            m
        })
        .collect()
}

/// Invitations per InviteGroupRequest (MAX_GROUP_INVITES, the server's cap).
pub const MAX_GROUP_INVITES: usize = 100;

/// LLGroupMgr::sendGroupMemberInvites: the (invitee, role) pairs, a new
/// message every MAX_GROUP_INVITES of them.
pub fn invite_messages(
    agent: Uuid,
    session: Uuid,
    group: Uuid,
    invites: &[(Uuid, Uuid)],
) -> Vec<msgs::InviteGroupRequest> {
    invites
        .chunks(MAX_GROUP_INVITES)
        .map(|chunk| {
            let mut m = msgs::InviteGroupRequest::default();
            m.agent_data.agent_id = agent;
            m.agent_data.session_id = session;
            m.group_data.group_id = group;
            m.invite_data = chunk
                .iter()
                .map(|(invitee, role)| msgs::invite_group_request::InviteData {
                    invitee_id: *invitee,
                    role_id: *role,
                })
                .collect();
            m
        })
        .collect()
}

/// A notice in a group's list (GroupNoticesListReply, LLPanelGroupNotices::processNotices).
#[derive(Debug, Clone, PartialEq)]
pub struct NoticeEntry {
    pub id: Uuid,
    pub timestamp: u32,
    pub from_name: String,
    pub subject: String,
    pub has_attachment: bool,
    pub asset_type: u8,
}

/// The notices of a reply; the null entry a reply to an empty list carries is skipped.
pub fn notices_reply(m: &msgs::GroupNoticesListReply) -> Vec<NoticeEntry> {
    m.data
        .iter()
        .filter(|d| !d.notice_id.is_nil())
        .map(|d| NoticeEntry {
            id: d.notice_id,
            timestamp: d.timestamp,
            from_name: field_str(&d.from_name),
            subject: field_str(&d.subject),
            has_attachment: d.has_attachment,
            asset_type: d.asset_type,
        })
        .collect()
}

/// The instant message text and binary bucket of send_group_notice: the subject and the message
/// joined by "|", the attachment as an LLSD map of its item and owner, or the empty bucket.
pub fn notice_to_send(
    subject: &str,
    message: &str,
    item: Option<(Uuid, Uuid)>,
) -> (String, Vec<u8>) {
    let text = format!("{subject}|{message}");
    let bucket = match item {
        // send_group_notice (indra/newview/llviewermessage.cpp) uses LLSDSerialize's format
        // header, without a terminating null. The HTTP XML declaration alone is rejected as
        // inventory by the sim.
        Some((item, owner)) => {
            ferro_llsd::to_serialized_xml(&llsd_map! { "item_id" => item, "owner_id" => owner })
        }
        // EMPTY_BINARY_BUCKET
        None => vec![0],
    };
    (text, bucket)
}

/// GroupAPIv1's ban actions (LLGroupMgr::BAN_CREATE, BAN_DELETE).
pub mod ban {
    pub const CREATE: i32 = 1;
    pub const DELETE: i32 = 2;
}

/// The body of a ban POST (postGroupBanRequestCoro).
pub fn ban_body(action: i32, ids: &[Uuid]) -> Llsd {
    llsd_map! {
        "ban_action" => action,
        "ban_ids" => Llsd::Array(ids.iter().map(|id| Llsd::from(*id)).collect()),
    }
}

/// processGroupBanRequest: the group and its banned residents with the date of each ban (Unix
/// time, 0 when not given). A map without `ban_list` is a group with no bans, as the viewer reads
/// it; anything else is not an answer.
pub fn ban_list(v: &Llsd) -> Option<(Uuid, Vec<(Uuid, f64)>)> {
    v.as_map()?;
    let group = v["group_id"].as_uuid();
    let Some(list) = v["ban_list"].as_map() else {
        return Some((group, Vec::new()));
    };
    let bans = list
        .iter()
        .filter_map(|(id, entry)| Some((Uuid::parse_str(id).ok()?, entry["ban_date"].as_f64())))
        .collect();
    Some((group, bans))
}

/// A group to create, as the viewer's group panel fills UpdateGroupInfo's fields.
#[derive(Debug, Clone, PartialEq)]
pub struct NewGroup {
    pub name: String,
    pub charter: String,
    pub show_in_list: bool,
    pub insignia: Uuid,
    pub membership_fee: i32,
    pub open_enrollment: bool,
    pub allow_publish: bool,
    pub mature_publish: bool,
}

/// CreateGroupReply (LLGroupMgr::processCreateGroupReply): the new group, or the grid's reason
/// for refusing it.
#[derive(Debug, Clone, PartialEq)]
pub struct GroupCreated {
    pub id: Uuid,
    pub success: bool,
    pub message: String,
}

/// CreateGroupRequest (LLGroupMgr::sendCreateGroupRequest): the trimmed name and what
/// UpdateGroupInfo would send (Aurora's create_group_message). The grid takes the fee.
pub fn create_message(agent: Uuid, session: Uuid, g: &NewGroup) -> msgs::CreateGroupRequest {
    let mut m = msgs::CreateGroupRequest::default();
    m.agent_data.agent_id = agent;
    m.agent_data.session_id = session;
    let d = &mut m.group_data;
    d.name = ferro_msg::str_field(g.name.trim());
    d.charter = ferro_msg::str_field(&g.charter);
    d.show_in_list = g.show_in_list;
    d.insignia_id = g.insignia;
    d.membership_fee = g.membership_fee;
    d.open_enrollment = g.open_enrollment;
    d.allow_publish = g.allow_publish;
    d.mature_publish = g.mature_publish;
    m
}

/// A group's profile (GroupProfileReply, as LLGroupMgr::processGroupPropertiesReply reads it): the
/// settings any avatar may see, and the asker's own title and powers in it.
#[derive(Debug, Clone, PartialEq)]
pub struct GroupProfile {
    pub id: Uuid,
    pub name: String,
    pub charter: String,
    pub show_in_list: bool,
    pub member_title: String,
    pub powers: u64,
    pub insignia: Uuid,
    pub founder: Uuid,
    pub membership_fee: i32,
    pub open_enrollment: bool,
    pub member_count: i32,
    pub role_count: i32,
    pub allow_publish: bool,
    pub mature_publish: bool,
    pub owner_role: Uuid,
}

/// GroupProfileReply, read.
pub fn profile_reply(m: &msgs::GroupProfileReply) -> GroupProfile {
    let d = &m.group_data;
    GroupProfile {
        id: d.group_id,
        name: field_str(&d.name),
        charter: field_str(&d.charter),
        show_in_list: d.show_in_list,
        member_title: field_str(&d.member_title),
        powers: d.powers_mask,
        insignia: d.insignia_id,
        founder: d.founder_id,
        membership_fee: d.membership_fee,
        open_enrollment: d.open_enrollment,
        member_count: d.group_membership_count,
        role_count: d.group_roles_count,
        allow_publish: d.allow_publish,
        mature_publish: d.mature_publish,
        owner_role: d.owner_role,
    }
}

/// The settings UpdateGroupInfo sends: all of them at once, as LLGroupMgr::sendUpdateGroupInfo
/// does, whichever of them the sender may change.
#[derive(Debug, Clone, PartialEq)]
pub struct GroupSettings {
    pub charter: String,
    pub show_in_list: bool,
    pub insignia: Uuid,
    pub membership_fee: i32,
    pub open_enrollment: bool,
    pub allow_publish: bool,
    pub mature_publish: bool,
}

impl From<&GroupProfile> for GroupSettings {
    fn from(p: &GroupProfile) -> Self {
        GroupSettings {
            charter: p.charter.clone(),
            show_in_list: p.show_in_list,
            insignia: p.insignia,
            membership_fee: p.membership_fee,
            open_enrollment: p.open_enrollment,
            allow_publish: p.allow_publish,
            mature_publish: p.mature_publish,
        }
    }
}

/// UpdateGroupInfo (LLGroupMgr::sendUpdateGroupInfo).
pub fn update_message(
    agent: Uuid,
    session: Uuid,
    group: Uuid,
    g: &GroupSettings,
) -> msgs::UpdateGroupInfo {
    let mut m = msgs::UpdateGroupInfo::default();
    m.agent_data.agent_id = agent;
    m.agent_data.session_id = session;
    let d = &mut m.group_data;
    d.group_id = group;
    d.charter = ferro_msg::str_field(&g.charter);
    d.show_in_list = g.show_in_list;
    d.insignia_id = g.insignia;
    d.membership_fee = g.membership_fee;
    d.open_enrollment = g.open_enrollment;
    d.allow_publish = g.allow_publish;
    d.mature_publish = g.mature_publish;
    m
}

/// A role as GroupRoleUpdate sends it: the whole role, as the viewer's roles panel does.
#[derive(Debug, Clone, PartialEq)]
pub struct RoleUpdate {
    pub role: Uuid,
    pub name: String,
    pub description: String,
    pub title: String,
    pub powers: u64,
}

/// LLRoleChangeType's RC_UPDATE_ALL: the role's name, description and title, and its powers.
pub const RC_UPDATE_ALL: u8 = 3;

/// GroupRoleUpdate (LLGroupMgr::sendGroupRoleChanges) for one role, every part of it.
pub fn role_update_message(
    agent: Uuid,
    session: Uuid,
    group: Uuid,
    r: &RoleUpdate,
) -> msgs::GroupRoleUpdate {
    let mut m = msgs::GroupRoleUpdate::default();
    m.agent_data.agent_id = agent;
    m.agent_data.session_id = session;
    m.agent_data.group_id = group;
    m.role_data.push(msgs::group_role_update::RoleData {
        role_id: r.role,
        name: ferro_msg::str_field(&r.name),
        description: ferro_msg::str_field(&r.description),
        title: ferro_msg::str_field(&r.title),
        powers: r.powers,
        update_type: RC_UPDATE_ALL,
    });
    m
}

/// CreateGroupReply, read.
pub fn created_reply(m: &msgs::CreateGroupReply) -> GroupCreated {
    GroupCreated {
        id: m.reply_data.group_id,
        success: m.reply_data.success,
        message: field_str(&m.reply_data.message),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferro_msg::str_field;

    #[test]
    fn update_and_role_update_carry_every_field() {
        let (agent, session, group, role) = (
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
        );
        let m = update_message(
            agent,
            session,
            group,
            &GroupSettings {
                charter: "New charter".into(),
                show_in_list: true,
                insignia: role,
                membership_fee: 7,
                open_enrollment: true,
                allow_publish: false,
                mature_publish: true,
            },
        );
        assert_eq!(m.agent_data.agent_id, agent);
        assert_eq!(m.group_data.group_id, group);
        assert_eq!(field_str(&m.group_data.charter), "New charter");
        assert_eq!(m.group_data.membership_fee, 7);
        assert!(
            m.group_data.open_enrollment
                && m.group_data.mature_publish
                && !m.group_data.allow_publish
        );

        let r = role_update_message(
            agent,
            session,
            group,
            &RoleUpdate {
                role,
                name: "Builders".into(),
                description: "They build".into(),
                title: "Builder".into(),
                powers: 1 << 4,
            },
        );
        assert_eq!(r.agent_data.group_id, group);
        assert_eq!(r.role_data.len(), 1);
        assert_eq!(field_str(&r.role_data[0].title), "Builder");
        assert_eq!(r.role_data[0].powers, 1 << 4);
        assert_eq!(r.role_data[0].update_type, RC_UPDATE_ALL);
    }

    #[test]
    fn a_profile_is_read() {
        let mut m = msgs::GroupProfileReply::default();
        m.group_data.group_id = Uuid::from_u128(5);
        m.group_data.charter = str_field("The charter");
        m.group_data.membership_fee = 3;
        m.group_data.powers_mask = 1 << 11;
        let p = profile_reply(&m);
        assert_eq!(p.id, Uuid::from_u128(5));
        assert_eq!(p.charter, "The charter");
        assert_eq!(p.membership_fee, 3);
        assert_eq!(GroupSettings::from(&p).charter, "The charter");
    }

    #[test]
    fn a_group_created_as_the_viewer_asks() {
        let g = NewGroup {
            name: "  Bots United ".into(),
            charter: "A place".into(),
            show_in_list: true,
            insignia: Uuid::nil(),
            membership_fee: 25,
            open_enrollment: false,
            allow_publish: true,
            mature_publish: false,
        };
        let m = create_message(Uuid::from_u128(1), Uuid::from_u128(2), &g);
        assert_eq!(field_str(&m.group_data.name), "Bots United");
        assert_eq!(field_str(&m.group_data.charter), "A place");
        assert_eq!(
            (m.group_data.membership_fee, m.group_data.show_in_list),
            (25, true)
        );
        let mut r = msgs::CreateGroupReply::default();
        r.reply_data.group_id = Uuid::from_u128(9);
        r.reply_data.success = false;
        r.reply_data.message = str_field("The group name is already in use.");
        assert_eq!(
            created_reply(&r),
            GroupCreated {
                id: Uuid::from_u128(9),
                success: false,
                message: "The group name is already in use.".into()
            }
        );
    }
    use msgs::{
        group_members_reply, group_role_data_reply, group_role_members_reply, group_titles_reply,
    };

    #[test]
    fn online_status_reads_online_dates_and_the_rest() {
        assert_eq!(LastSeen::parse("Online"), LastSeen::Online);
        assert_eq!(LastSeen::parse("12/25/2008"), LastSeen::Date(2008, 12, 25));
        assert_eq!(
            LastSeen::parse("unknown"),
            LastSeen::Other("unknown".into())
        );
        assert_eq!(
            LastSeen::parse("13/01/2008"),
            LastSeen::Other("13/01/2008".into())
        );
        let mut v = [
            LastSeen::parse("01/02/2020"),
            LastSeen::Online,
            LastSeen::parse("x"),
            LastSeen::parse("12/25/2021"),
        ];
        v.sort_by_key(|s| std::cmp::Reverse(s.rank()));
        assert_eq!(v[0], LastSeen::Online);
        assert_eq!(v[1], LastSeen::Date(2021, 12, 25));
        assert_eq!(v[3], LastSeen::Other("x".into()));
    }

    #[test]
    fn members_reply_keeps_the_page_and_skips_null_members() {
        let mut m = msgs::GroupMembersReply::default();
        m.group_data.group_id = Uuid::from_u128(1);
        m.group_data.request_id = Uuid::from_u128(2);
        m.group_data.member_count = 3;
        let member = |id: u128, status: &str, owner: bool| group_members_reply::MemberData {
            agent_id: Uuid::from_u128(id),
            contribution: 512,
            online_status: str_field(status),
            agent_powers: powers::MEMBER_INVITE,
            title: str_field("Builder"),
            is_owner: owner,
        };
        m.member_data = vec![
            member(10, "Online", true),
            member(0, "Online", false),
            member(11, "09/12/2026", false),
        ];
        let page = members_reply(&m);
        assert_eq!(
            (page.group, page.request, page.total),
            (Uuid::from_u128(1), Uuid::from_u128(2), 3)
        );
        assert_eq!(page.members.len(), 2);
        assert!(page.members[0].is_owner);
        assert_eq!(page.members[0].last_seen, LastSeen::Online);
        assert_eq!(page.members[1].last_seen, LastSeen::Date(2026, 9, 12));
        assert_eq!(page.members[1].title, "Builder");
        assert_eq!(page.members[1].contribution, 512);
        assert!(!page.whole);
    }

    #[test]
    fn role_data_titles_and_pairs() {
        let mut r = msgs::GroupRoleDataReply::default();
        r.group_data.role_count = 2;
        r.role_data = vec![
            group_role_data_reply::RoleData {
                role_id: Uuid::nil(),
                name: str_field("Everyone"),
                title: str_field("Member"),
                description: str_field(""),
                powers: powers::NOTICES_RECEIVE,
                members: 3,
            },
            group_role_data_reply::RoleData {
                role_id: Uuid::from_u128(5),
                name: str_field("Owners"),
                title: str_field("Founder"),
                description: str_field("The owners"),
                powers: u64::MAX,
                members: 1,
            },
        ];
        let page = roles_reply(&r);
        assert_eq!(page.total, 2);
        assert_eq!(
            BuiltinRole::of(&page.roles[0].name),
            Some(BuiltinRole::Everyone)
        );
        assert_eq!(
            BuiltinRole::of(&page.roles[1].name),
            Some(BuiltinRole::Owners)
        );
        assert_eq!(BuiltinRole::of("Builders"), None);

        let mut p = msgs::GroupRoleMembersReply::default();
        p.agent_data.total_pairs = 1;
        p.member_data = vec![group_role_members_reply::MemberData {
            role_id: Uuid::from_u128(5),
            member_id: Uuid::from_u128(10),
        }];
        assert_eq!(
            role_members_reply(&p).pairs,
            vec![(Uuid::from_u128(5), Uuid::from_u128(10))]
        );

        let t = msgs::GroupTitlesReply {
            group_data: vec![
                group_titles_reply::GroupData {
                    title: str_field("Member"),
                    role_id: Uuid::nil(),
                    selected: false,
                },
                group_titles_reply::GroupData {
                    title: str_field(""),
                    role_id: Uuid::from_u128(6),
                    selected: false,
                },
                group_titles_reply::GroupData {
                    title: str_field("Founder"),
                    role_id: Uuid::from_u128(5),
                    selected: true,
                },
            ],
            ..Default::default()
        };
        let titles = titles_reply(&t);
        assert_eq!(titles.len(), 2, "an empty title is not offered");
        assert!(titles[1].selected && titles[1].role == Uuid::from_u128(5));
    }

    #[test]
    fn member_data_capability_fills_defaults() {
        let a = Uuid::from_u128(10);
        let b = Uuid::from_u128(11);
        let mut members = ferro_llsd::Map::new();
        members.insert(
            a.to_string(),
            llsd_map! { "last_login" => "Online", "title" => 1, "powers" => "a", "owner" => "Y", "donated_square_meters" => 4096 },
        );
        members.insert(b.to_string(), llsd_map! { "last_login" => "09/12/2026" });
        members.insert(Uuid::nil().to_string(), llsd_map! {});
        let v = llsd_map! {
            "group_id" => Uuid::from_u128(1),
            "members" => members,
            "titles" => Llsd::Array(vec!["Member".into(), "Founder".into()]),
            "defaults" => llsd_map! { "default_powers" => "80000000000" },
        };
        let page = member_data_response(&v, Uuid::from_u128(7)).unwrap();
        assert!(page.whole);
        assert_eq!(
            (page.group, page.request, page.total),
            (Uuid::from_u128(1), Uuid::from_u128(7), 2)
        );
        let first = page.members.iter().find(|m| m.id == a).unwrap();
        assert_eq!(first.title, "Founder");
        assert_eq!(first.powers, 0xa);
        assert!(first.is_owner);
        assert_eq!(first.contribution, 4096);
        let second = page.members.iter().find(|m| m.id == b).unwrap();
        assert_eq!(second.title, "Member");
        assert_eq!(second.powers, 0x800_0000_0000);
        assert!(!second.is_owner);
        assert_eq!(
            member_data_body(Uuid::from_u128(1))["group_id"].as_uuid(),
            Uuid::from_u128(1)
        );
        assert!(member_data_response(&llsd_map! {}, Uuid::nil()).is_none());
    }

    #[test]
    fn ejects_and_role_changes() {
        let me = Uuid::from_u128(1000);
        let ids: Vec<Uuid> = (1..=60u128).map(Uuid::from_u128).chain([me]).collect();
        let v = eject_messages(me, Uuid::from_u128(1001), Uuid::from_u128(9), &ids);
        assert_eq!(v.len(), 2);
        assert_eq!(
            v[0].eject_data.len() + v[1].eject_data.len(),
            60,
            "not ourselves"
        );
        assert!(
            v.iter()
                .all(|m| m.group_data.group_id == Uuid::from_u128(9))
        );

        let changes = [
            RoleChange {
                role: Uuid::from_u128(5),
                member: Uuid::from_u128(10),
                add: true,
            },
            RoleChange {
                role: Uuid::from_u128(6),
                member: Uuid::from_u128(10),
                add: false,
            },
        ];
        let m = &role_change_messages(me, Uuid::nil(), Uuid::from_u128(9), &changes)[0];
        assert_eq!(
            m.role_change.iter().map(|c| c.change).collect::<Vec<_>>(),
            [0, 1]
        );
        assert_eq!(m.agent_data.group_id, Uuid::from_u128(9));
    }

    #[test]
    fn invitations_go_by_a_hundred() {
        let pairs: Vec<(Uuid, Uuid)> = (1..=150u128)
            .map(|i| (Uuid::from_u128(i), Uuid::nil()))
            .collect();
        let v = invite_messages(
            Uuid::from_u128(1000),
            Uuid::from_u128(1001),
            Uuid::from_u128(9),
            &pairs,
        );
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].invite_data.len(), 100);
        assert_eq!(v[1].invite_data.len(), 50);
        assert_eq!(v[1].invite_data[0].invitee_id, Uuid::from_u128(101));
        assert!(v.iter().all(|m| m.group_data.group_id == Uuid::from_u128(9)
            && m.agent_data.agent_id == Uuid::from_u128(1000)));
        assert!(invite_messages(Uuid::nil(), Uuid::nil(), Uuid::nil(), &[]).is_empty());
    }

    #[test]
    fn invite_roles_follow_the_assign_powers() {
        let role = |id: u128| GroupRole {
            id: Uuid::from_u128(id),
            name: String::new(),
            title: String::new(),
            description: String::new(),
            powers: 0,
            members: 0,
        };
        let roles = [role(0), role(1), role(2), role(3)];
        let owner = Uuid::from_u128(1);
        let ids = |v: Vec<&GroupRole>| v.iter().map(|r| r.id.as_u128()).collect::<Vec<_>>();
        assert_eq!(ids(invite_roles(&roles, &[], 0, owner, false)), [0]);
        assert_eq!(
            ids(invite_roles(
                &roles,
                &[],
                powers::ROLE_ASSIGN_MEMBER,
                owner,
                false
            )),
            [0, 2, 3]
        );
        assert_eq!(
            ids(invite_roles(
                &roles,
                &[],
                powers::ROLE_ASSIGN_MEMBER,
                owner,
                true
            )),
            [0, 1, 2, 3]
        );
        let mine = [Uuid::from_u128(3)];
        assert_eq!(
            ids(invite_roles(
                &roles,
                &mine,
                powers::ROLE_ASSIGN_MEMBER_LIMITED,
                owner,
                false
            )),
            [0, 3]
        );
    }

    #[test]
    fn notice_list_skips_the_null_entry() {
        use msgs::group_notices_list_reply::Data;
        let entry = |id: u128, subject: &str| Data {
            notice_id: Uuid::from_u128(id),
            timestamp: 5,
            from_name: b"Some One\0".to_vec(),
            subject: format!("{subject}\0").into_bytes(),
            has_attachment: id == 1,
            asset_type: 7,
        };
        let mut m = msgs::GroupNoticesListReply::default();
        m.data = vec![entry(1, "Hello"), entry(0, "")];
        let list = notices_reply(&m);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].subject, "Hello");
        assert_eq!(list[0].from_name, "Some One");
        assert!(list[0].has_attachment);
    }

    #[test]
    fn notices_and_bans() {
        let (text, bucket) = notice_to_send("Hi", "Body", None);
        assert_eq!((text.as_str(), bucket.as_slice()), ("Hi|Body", &[0u8][..]));
        let (_, bucket) =
            notice_to_send("Hi", "Body", Some((Uuid::from_u128(1), Uuid::from_u128(2))));
        let xml = String::from_utf8(bucket).expect("text");
        assert!(xml.contains("item_id") && !xml.ends_with('\0'));
        let body = ban_body(ban::CREATE, &[Uuid::from_u128(10)]);
        assert_eq!(body["ban_action"].as_i32(), 1);
        assert_eq!(body["ban_ids"].as_array()[0].as_uuid(), Uuid::from_u128(10));
        let mut list = ferro_llsd::Map::new();
        list.insert(Uuid::from_u128(10).to_string(), llsd_map! {});
        let (g, bans) =
            ban_list(&llsd_map! { "group_id" => Uuid::from_u128(9), "ban_list" => list })
                .expect("list");
        assert_eq!(
            (g, bans),
            (Uuid::from_u128(9), vec![(Uuid::from_u128(10), 0.0)])
        );
    }
}
