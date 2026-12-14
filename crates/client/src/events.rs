//! What the client reports, on a broadcast channel ([`crate::Client::subscribe`]).

use glam::Vec3;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub enum Event {
    /// In world: AgentMovementComplete from the region.
    Arrived { region: String, position: Vec3 },
    /// Local chat heard, the bot's own included (ChatFromSimulator).
    Chat(ChatMessage),
    /// An instant message of any kind: `dialog` says which (ImprovedInstantMessage).
    InstantMessage(InstantMessage),
    /// A message from the grid for the user (AlertMessage, AgentAlertMessage).
    Alert(String),
    /// The region announced a restart (AlertMessage): `seconds` left; `region` when the grid
    /// names it (Second Life does, OpenSim does not).
    RegionRestart {
        seconds: i32,
        region: Option<String>,
    },
    /// The announced restart was cancelled.
    RegionRestartCancelled,
    /// The groups the bot is in changed (AgentGroupDataUpdate, AgentDropGroup).
    GroupsChanged,
    /// A line of a group's chat (ChatterBoxInvitation, then IM_SESSION_SEND).
    GroupChat {
        group: uuid::Uuid,
        from_id: uuid::Uuid,
        from_name: String,
        message: String,
    },
    /// A script dialog (llDialog, ScriptDialog).
    ScriptDialog(ScriptDialog),
    /// A script asks for permissions (ScriptQuestion, llRequestPermissions).
    ScriptQuestion(ScriptQuestion),
    /// A teleport failed; the bot stays where it is (TeleportFailed).
    TeleportFailed { reason: String },
    /// The session ended; a new login comes next, or not, as the caller decides.
    Disconnected { reason: String },
    /// An avatar's appearance came (AvatarAppearance), the bot's own included; it is in the
    /// state's `appearances`.
    Appearance { agent: Uuid, cof_version: i32 },
    /// Items came into the bot's inventory: an offer accepted, a copy made
    /// (BulkUpdateInventory, LLInventoryModel::processBulkUpdateInventory).
    InventoryAdded(Vec<AddedItem>),
    /// Every AlertMessage and AgentAlertMessage as it comes, restart notices included
    /// (LibreMetaverse's AgentManager.AlertMessage): what SecondBot's events tell. `Alert` and
    /// `RegionRestart` are the same messages, read.
    AlertMessage {
        message: String,
        /// The first AlertInfo's name (a notification such as "RegionRestartMinutes"), when the
        /// message has one; never for AgentAlertMessage.
        notification_id: Option<String>,
    },
    /// Every MoneyBalanceReply: a balance asked for, or a transaction (process_money_balance_reply,
    /// Aurora's MoneyTransaction and Balance).
    Money(MoneyBalance),
}

/// A MoneyBalanceReply: the balance, and the transaction it answers when there is one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoneyBalance {
    pub transaction_id: Uuid,
    pub success: bool,
    /// L$ after the transaction.
    pub balance: i32,
    pub description: String,
    /// TransactionInfo: its type (lltransactiontype.h; 0 is a plain balance update), who paid,
    /// who was paid, how much, and the item or message.
    pub transaction_type: i32,
    pub source_id: Uuid,
    pub source_is_group: bool,
    pub dest_id: Uuid,
    pub dest_is_group: bool,
    pub amount: i32,
    pub item_description: String,
}

/// An item that came into the inventory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddedItem {
    pub id: Uuid,
    pub name: String,
    /// LLAssetType.
    pub asset_type: i32,
}

/// Chat types (`EChatType`, llchat.h).
pub mod chat_type {
    pub const WHISPER: u8 = 0;
    pub const SAY: u8 = 1;
    pub const SHOUT: u8 = 2;
    pub const START_TYPING: u8 = 4;
    pub const STOP_TYPING: u8 = 5;
    pub const OWNER_SAY: u8 = 8;
}

#[derive(Debug, Clone)]
pub struct ScriptDialog {
    pub object_id: Uuid,
    pub object_name: String,
    pub owner_id: Uuid,
    /// The owner's name as the dialog gives it.
    pub owner_name: String,
    pub message: String,
    /// Where the answer goes.
    pub channel: i32,
    pub buttons: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct ChatMessage {
    pub from_name: String,
    pub source_id: Uuid,
    pub owner_id: Uuid,
    /// 0 system, 1 avatar, 2 object (`EChatSourceType`)
    pub source_type: u8,
    pub chat_type: u8,
    pub audible: u8,
    pub position: Vec3,
    pub message: String,
}

/// IM dialog types (`EInstantMessage`, llinstantmessage.h), those the bot meets first.
pub mod dialog {
    pub const NOTHING_SPECIAL: u8 = 0;
    pub const MESSAGEBOX: u8 = 1;
    pub const GROUP_INVITATION: u8 = 3;
    pub const INVENTORY_OFFERED: u8 = 4;
    pub const GROUP_NOTICE: u8 = 32;
    pub const GROUP_NOTICE_REQUESTED: u8 = 37;
    pub const FRIENDSHIP_OFFERED: u8 = 38;
    pub const FRIENDSHIP_ACCEPTED: u8 = 39;
    pub const INVENTORY_ACCEPTED: u8 = 5;
    pub const INVENTORY_DECLINED: u8 = 6;
    pub const TASK_INVENTORY_OFFERED: u8 = 9;
    pub const TASK_INVENTORY_ACCEPTED: u8 = 10;
    pub const TASK_INVENTORY_DECLINED: u8 = 11;
    pub const FROM_TASK: u8 = 19;
    pub const LURE_USER: u8 = 22;
    pub const LURE_DECLINED: u8 = 24;
    pub const TELEPORT_REQUEST: u8 = 26;
    pub const SESSION_GROUP_START: u8 = 15;
    pub const SESSION_SEND: u8 = 17;
    pub const SESSION_LEAVE: u8 = 18;
    pub const TYPING_START: u8 = 41;
    pub const TYPING_STOP: u8 = 42;
}

#[derive(Debug, Clone)]
pub struct InstantMessage {
    pub from_agent_id: Uuid,
    pub from_name: String,
    pub to_agent_id: Uuid,
    pub dialog: u8,
    /// The IM session, or the id of what is offered (a group, an item, a lure).
    pub id: Uuid,
    pub message: String,
    pub from_group: bool,
    pub offline: bool,
    pub timestamp: u32,
    pub region_id: Uuid,
    pub position: Vec3,
    pub binary_bucket: Vec<u8>,
}

/// A script asks the bot for permissions (ScriptQuestion).
#[derive(Debug, Clone, PartialEq)]
pub struct ScriptQuestion {
    pub task: Uuid,
    pub item: Uuid,
    pub object_name: String,
    /// The object owner's name: the message gives no key.
    pub owner_name: String,
    /// PERMISSION_* bits asked for (lscript_byteformat.h's SCRIPT_PERMISSION_*).
    pub questions: i32,
}
