//! What a viewer asks for, so that the survey asks the grid the same: the login options of
//! `newview/lllogininstance.cpp` (LLLoginInstance::constructAuthParams) and the capability names
//! of `newview/llviewerregion.cpp` (LLViewerRegionImpl::buildCapabilityNames, with
//! AISAPI::getCapNames' two), from the Second Life viewer's sources at c74c2c9 (2026-11-05).

/// The login options the survey needs (god-connect left out: it is for Lindens). Inventory-meat
/// options are deliberately omitted: the survey reads skeletons and capabilities, not items.
pub const LOGIN_OPTIONS: &[&str] = &[
    "inventory-root",
    "inventory-skeleton",
    "inventory-skel-targets",
    "inventory-lib-root",
    "inventory-lib-owner",
    "inventory-skel-lib",
    "initial-outfit",
    "gestures",
    "display_names",
    "event_categories",
    "event_notifications",
    "classified_categories",
    "adult_compliant",
    "buddy-list",
    "newuser-config",
    "ui-config",
    "advanced-mode",
    "max-agent-groups",
    "map-server-url",
    "voice-config",
    "tutorial_setting",
    "login-flags",
    "global-textures",
];

/// The capabilities the viewer asks the seed for.
pub const CAPABILITIES: &[&str] = &[
    "AbuseCategories",
    "AcceptFriendship",
    "AcceptGroupInvite",
    "AgentPreferences",
    "AgentProfile",
    "AgentState",
    "AttachmentResources",
    "AvatarPickerSearch",
    "AvatarRenderInfo",
    "CharacterProperties",
    "ChatSessionRequest",
    "PersistentChatConversationsRequest",
    "PersistentChatHistoryRequest",
    "CopyInventoryFromNotecard",
    "CreateInventoryCategory",
    "DeclineFriendship",
    "DeclineGroupInvite",
    "DispatchRegionInfo",
    "DirectDelivery",
    "EnvironmentSettings",
    "EstateAccess",
    "EstateChangeInfo",
    "EventQueueGet",
    "ExtEnvironment",
    "FetchLib2",
    "FetchLibDescendents2",
    "FetchInventory2",
    "FetchInventoryDescendents2",
    "IncrementCOFVersion",
    "InventoryAPIv3",
    "LibraryAPIv3",
    "CreateTaskInventoryItem",
    "RequestTaskInventory",
    "InterestList",
    "InventoryThumbnailUpload",
    "GetDisplayNames",
    "GetExperiences",
    "AgentExperiences",
    "FindExperienceByName",
    "GetExperienceInfo",
    "GetAdminExperiences",
    "GetCreatorExperiences",
    "ExperiencePreferences",
    "GroupExperiences",
    "UpdateExperience",
    "IsExperienceAdmin",
    "IsExperienceContributor",
    "RegionExperiences",
    "ExperienceQuery",
    "GetMetadata",
    "GetObjectCost",
    "GetObjectPhysicsData",
    "GroupAPIv1",
    "GroupMemberData",
    "GroupProposalBallot",
    "HomeLocation",
    "LandResources",
    "LSLSyntax",
    "MapLayer",
    "MapLayerGod",
    "MeshUploadFlag",
    "ModifyMaterialParams",
    "ModifyRegion",
    "NavMeshGenerationStatus",
    "NewFileAgentInventory",
    "ObjectAnimation",
    "ObjectMedia",
    "ObjectMediaNavigate",
    "ObjectNavMeshProperties",
    "ParcelPropertiesUpdate",
    "ParcelVoiceInfoRequest",
    "ProductInfoRequest",
    "ProvisionVoiceAccountRequest",
    "VoiceSignalingRequest",
    "ReadOfflineMsgs",
    "RegionObjects",
    "RegionSchedule",
    "RemoteParcelRequest",
    "RenderMaterials",
    "RequestTextureDownload",
    "ResourceCostSelected",
    "RetrieveNavMeshSrc",
    "ScriptDefinitions",
    "SearchStatRequest",
    "SearchStatTracking",
    "SendPostcard",
    "SendUserReport",
    "SendUserReportWithScreenshot",
    "ServerReleaseNotes",
    "SetDisplayName",
    "SimConsoleAsync",
    "SimulatorFeatures",
    "SpatialVoiceModerationRequest",
    "StartGroupProposal",
    "TerrainNavMeshProperties",
    "TextureStats",
    "UntrustedSimulatorMessage",
    "UpdateAgentInformation",
    "UpdateAgentLanguage",
    "UpdateAvatarAppearance",
    "UpdateGestureAgentInventory",
    "UpdateGestureTaskInventory",
    "UpdateNotecardAgentInventory",
    "UpdateNotecardTaskInventory",
    "UpdateScriptAgent",
    "UpdateScriptTask",
    "UpdateSettingsAgentInventory",
    "UpdateSettingsTaskInventory",
    "UploadAgentProfileImage",
    "UpdateMaterialAgentInventory",
    "UpdateMaterialTaskInventory",
    "UploadBakedTexture",
    "UserInfo",
    "ViewerAsset",
    "ViewerBenefits",
    "ViewerMetrics",
    "ViewerStartAuction",
    "ViewerStats",
];

/// What viewers for OpenSim (Firestorm's OpenSim build and others) ask for besides.
pub const OPENSIM_EXTRAS: &[&str] = &["GetMesh", "GetMesh2", "GetTexture"];

/// Every name the survey asks the seed for.
pub fn capabilities() -> Vec<&'static str> {
    CAPABILITIES.iter().chain(OPENSIM_EXTRAS).copied().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_name_twice() {
        let mut all = capabilities();
        let n = all.len();
        all.sort_unstable();
        all.dedup();
        assert_eq!(all.len(), n);
        let mut opts = LOGIN_OPTIONS.to_vec();
        opts.sort_unstable();
        opts.dedup();
        assert_eq!(opts.len(), LOGIN_OPTIONS.len());
        assert!(!LOGIN_OPTIONS.contains(&"inventory-meat"));
        assert!(!LOGIN_OPTIONS.contains(&"inventory-meat-lib"));
    }
}
