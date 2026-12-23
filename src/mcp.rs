use std::{ffi::OsString, path::PathBuf, sync::Arc};

use rmcp::{
    Json, RoleServer, ServerHandler, ServiceExt,
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{CallToolResult, ProgressNotificationParam, ServerCapabilities, ServerConfig},
    service::RequestContext,
    tool, tool_handler, tool_router,
    transport::{async_rw::AsyncRwTransport, stdio},
};
use rufa::preview::ResolveMarketQuotes;
use rufa::preview::{
    AddFitPage, ApplicationProfileOptions, AttachProfile, AttachResult,
    AttributeOverrideComparison, BackupSavedFits, BrowseAddFits, BrowseCatalog,
    BrowseCombatProfiles, BrowseSavedFits, BrowseShipGroups, CaptureFit, CaptureResult,
    CatalogItemDetails, CatalogPage, CatalogView, CombatProfilePage, DamageStatsOptions, DeriveFit,
    DeriveResult, DroneGraphPreferences, Environment, EsiPreferences, EstimateFitPrice,
    EvaluateFits, EvaluateFleet, EvaluateLocalFits, EvaluateRemoteRepairGraph,
    EvaluateRemoteRepairTimeGraph, EvaluationResult, ExportFit, ExportResult, ExportSavedHtml,
    FitFilesImport, FleetEvaluation, GameDataLanguage, ImportFitFiles, ImportSkillText,
    ImportedSkillText, InspectCatalogItem, InspectPyfaPreferences, Issue, LocalEvaluationResult,
    NetworkAccessPreferences, PlanSavedFitPurchase, PreferenceGroups, Preview, PriceEstimate,
    ProfileAccess, ProxySettings, PyfaPreferences, RecentSavedFitList, RecentSavedFits,
    ReleaseResult, ReleaseWorkspace, RemoteRepairGraphEvaluation, RemoteRepairTimeEvaluation,
    SavedCommandSources, SavedFitPage, SavedFitPurchase, SavedFitRestrictionInspection,
    SavedFitSearch, SavedFitsBackup, SavedHtmlReport, SearchHandle, SearchRequest, SearchSavedFits,
    SearchStatus, ShipGroupPage,
};
use rufa::preview::{
    AttributeOverrideResult, ClearPriceCache, CombatProfileEditResult, CopySavedFit,
    DeleteSavedFit, EditAttributeOverrides, EditCombatProfiles, EditSavedCharacterRoster,
    EditSavedCharacterSkills, EditSavedImplantSet, EditedCharacterRoster, EditedCharacterSkills,
    EditedSavedImplantSet, ImportCombatProfiles, ImportSavedImplantSets, ImportedCombatProfiles,
    ImportedSavedImplantSets, NewFitDefaults, PriceCacheClear, RecoverDeletedFit,
    RecoverSaveReceipt, SaveFitRequest, SaveResult,
};
use rufa::preview::{
    BrowseBuiltinImplantSets, BrowseMarketGroups, BrowseMarketItems, BrowseSavedCharacters,
    BrowseSavedImplantSets, BuiltinImplantSets, CharacterSecurityStatus, ExportCombatProfiles,
    ExportSavedImplantSets, ExportedCombatProfiles, ExportedSavedImplantSets, InspectPyfaCharacter,
    InspectSavedImplantSet, MarketGroupPage, MarketItemPage, PyfaCharacter, SavedCharacterPage,
    SavedImplantSetDetail, SavedImplantSetPage,
};
use rufa::preview::{
    CaptureLiveFit, InspectLiveHistory, InspectLiveTabs, LiveDesktop, LiveHistory, LiveLogging,
    LiveTabs, ManageLiveLogging, SelectLiveFit, SelectedLiveFit, StepLiveHistory,
    SteppedLiveHistory,
    live_client::{LiveClient, StartupLanguage},
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Serialize, JsonSchema)]
struct AttachProfileResponse {
    profile: u64,
    saved_data_schema: u32,
    source_state: &'static str,
    pyfa_target: rufa::Build,
    profile_version_status: &'static str,
    access: ProfileAccessResponse,
}

#[derive(Serialize, JsonSchema)]
struct ProfileAccessResponse {
    #[serde(flatten)]
    access: ProfileAccess,
    /// Effective source capture for the qualified Crystal Kestrel on a managed desktop.
    #[serde(skip_serializing_if = "Option::is_none")]
    live_crystal_implant_capture: Option<bool>,
    /// Effective capture for the qualified Projected pane on a managed desktop.
    #[serde(skip_serializing_if = "Option::is_none")]
    live_projected_targeting_capture: Option<bool>,
    /// Select a local Kestrel with Inferno in its first launcher, explicit Uniform or both.
    #[serde(skip_serializing_if = "Option::is_none")]
    live_kestrel_copy_selection: Option<bool>,
    /// Select and capture the fitted Kestrel with loose Scourge and Inferno stacks.
    #[serde(skip_serializing_if = "Option::is_none")]
    live_kestrel_missile_cargo: Option<bool>,
    /// Present a verified Kestrel copy with loose missiles through recover_save_receipt.
    #[serde(skip_serializing_if = "Option::is_none")]
    live_kestrel_cargo_presentation: Option<bool>,
    /// Present a Kestrel restored from a deletion receipt with its original missile stacks.
    #[serde(skip_serializing_if = "Option::is_none")]
    live_restored_kestrel_presentation: Option<bool>,
    /// Present a restored rocket Caracal, including one with new-fit defaults.
    #[serde(skip_serializing_if = "Option::is_none")]
    live_restored_caracal_presentation: Option<bool>,
    /// Present a restored archived All 5 Vexor.
    #[serde(skip_serializing_if = "Option::is_none")]
    live_restored_vexor_presentation: Option<bool>,
    /// Capture, copy and present rocket Caracals with Pyfa's new-fit settings.
    #[serde(skip_serializing_if = "Option::is_none")]
    live_caracal_defaults: Option<bool>,
    /// Read the service selection and the active fit's own damage pattern in one tab observation.
    #[serde(skip_serializing_if = "Option::is_none")]
    live_damage_patterns: Option<bool>,
    /// Read the ordered command list for the active fit.
    #[serde(skip_serializing_if = "Option::is_none")]
    live_history_commands: Option<bool>,
    /// Read the running desktop's logging configuration.
    #[serde(skip_serializing_if = "Option::is_none")]
    live_logging: Option<bool>,
    /// UI and game-data selectors observed when this managed Pyfa started.
    #[serde(skip_serializing_if = "Option::is_none")]
    startup_language: Option<StartupLanguage>,
}

impl From<AttachResult> for AttachProfileResponse {
    fn from(result: AttachResult) -> Self {
        Self {
            profile: result.profile,
            saved_data_schema: result.saved_data_schema,
            source_state: result.source_state,
            pyfa_target: result.pyfa_target,
            profile_version_status: result.profile_version_status,
            access: ProfileAccessResponse {
                access: result.access,
                live_crystal_implant_capture: None,
                live_projected_targeting_capture: None,
                live_kestrel_copy_selection: None,
                live_kestrel_missile_cargo: None,
                live_kestrel_cargo_presentation: None,
                live_restored_kestrel_presentation: None,
                live_restored_caracal_presentation: None,
                live_restored_vexor_presentation: None,
                live_caracal_defaults: None,
                live_history_commands: None,
                live_damage_patterns: None,
                live_logging: None,
                startup_language: None,
            },
        }
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ExportFitRequest {
    #[serde(flatten)]
    fit: ExportFit,
    /// For a saved Kestrel with global_incoming_damage=true, supply the current weights in
    /// EM, thermal, kinetic, explosive order. Stats and EFS retain the captured target.
    #[serde(default)]
    incoming_damage_weights: Option<[f64; 4]>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct InspectLiveTabsRequest {
    #[serde(flatten)]
    tabs: InspectLiveTabs,
    /// Include Pyfa's damage pattern selection and the active fit's effective pattern.
    #[serde(default)]
    include_damage_patterns: bool,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct InspectLiveHistoryRequest {
    profile: u64,
    profile_generation: String,
    #[serde(default)]
    include_commands: bool,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct CaptureLiveFitRequest {
    profile: u64,
    profile_generation: String,
    workspace: Option<u64>,
    /// Capture the qualified capacitor Kestrel with its visible incoming targeting projection.
    #[serde(default)]
    projected_targeting: bool,
}

mod dynamic_items;
mod esi;
mod market;
mod public_http;
mod tool_catalog;

// Eight 4096-byte EFT inputs can expand sixfold under JSON escaping.
const MAX_INPUT_LINE_BYTES: usize = 256 * 1024;

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct InspectPyfaPreferencesRequest {
    profile: u64,
    /// Include the General page's saved fitting controls and Additions tab label choice.
    #[serde(default)]
    include_general_controls: bool,
    /// Include saved reopening preference and remembered fit IDs.
    #[serde(default)]
    include_reopen_fits: bool,
    /// Include the saved Network page choices and effective EVE and pricing permissions.
    #[serde(default)]
    include_network_access: bool,
    /// Include the saved Pyfa proxy mode and redacted field presence.
    #[serde(default)]
    include_proxy_settings: bool,
    /// Include Pyfa's saved ESI page and Export fit to EVE choices offline.
    #[serde(default)]
    include_esi_settings: bool,
    /// Include the saved Damage Stats choices for projected items and target resistances.
    #[serde(default)]
    include_damage_stats_options: bool,
    /// Include the Damage Stats drone mode, lock range and drone control range choices.
    #[serde(default)]
    include_drone_graph_options: bool,
    /// Include the separate projection and resistance choices for Application Profile.
    #[serde(default)]
    include_application_profile_options: bool,
    /// Include the guarded defaults of a new Caracal in a registered offline profile.
    #[serde(default)]
    include_new_fit_defaults: bool,
}

#[derive(Serialize, JsonSchema)]
struct PyfaPreferencesResponse {
    #[serde(flatten)]
    preferences: PyfaPreferences,
    #[serde(skip_serializing_if = "Option::is_none")]
    network_access: Option<NetworkAccessPreferences>,
    #[serde(skip_serializing_if = "Option::is_none")]
    proxy_settings: Option<ProxySettings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    esi_settings: Option<EsiPreferences>,
    #[serde(skip_serializing_if = "Option::is_none")]
    damage_stats_options: Option<DamageStatsOptions>,
    #[serde(skip_serializing_if = "Option::is_none")]
    drone_graph_options: Option<DroneGraphPreferences>,
    #[serde(skip_serializing_if = "Option::is_none")]
    application_profile_options: Option<ApplicationProfileOptions>,
    #[serde(skip_serializing_if = "Option::is_none")]
    new_fit_defaults: Option<NewFitDefaults>,
}

#[derive(Clone)]
struct Server {
    preview: Arc<Preview>,
    tool_router: tool_catalog::Published,
    live: Option<LiveDesktop>,
    esi: Option<Result<Arc<esi::Esi>, Issue>>,
    market: Arc<market::MarketClient>,
    dynamic_items: Arc<dynamic_items::DynamicItems>,
}

impl Server {
    fn esi(&self) -> Result<&esi::Esi, Json<Issue>> {
        match &self.esi {
            Some(Ok(esi)) => Ok(esi),
            Some(Err(issue)) => Err(Json(issue.clone())),
            None => Err(Json(Issue::new(
                "esi_unconfigured",
                "connection",
                "An operator must configure Rufa’s EVE registration at startup.",
                false,
            ))),
        }
    }
}

// Schemars omits the root type for union schemas. Every variant here is an object.
#[cfg_attr(rufa_bundled_tools, allow(dead_code))]
fn object_schema<T: JsonSchema + 'static>() -> Arc<rmcp::model::JsonObject> {
    let mut schema = (*rmcp::handler::server::common::schema_for_type::<T>()).clone();
    schema.insert("type".into(), "object".into());
    Arc::new(schema)
}

// Use the serialization contract for outputs, including fields that always
// serialize even when their value is null.
#[cfg_attr(rufa_bundled_tools, allow(dead_code))]
fn object_output<T: JsonSchema + 'static>() -> Arc<rmcp::model::JsonObject> {
    let mut schema = rmcp::handler::server::tool::schema_for_output::<T>();
    Arc::make_mut(&mut schema).insert("type".into(), "object".into());
    schema
}

// Keep rmcp's JSON text fallback unless a structured client opts out for
// this one comparison. Do not format a second copy just to discard it.
// Whole-call errors always retain their text for generic MCP error handlers.
fn comparison_reply(
    context: &RequestContext<RoleServer>,
    result: Result<impl Serialize, Issue>,
) -> Result<CallToolResult, rmcp::ErrorData> {
    let encode_error = |error: serde_json::Error| {
        rmcp::ErrorData::internal_error(format!("Failed to serialize comparison: {error}"), None)
    };
    let value = match result {
        Ok(data) => serde_json::to_value(data).map_err(encode_error)?,
        Err(issue) => {
            return Ok(CallToolResult::structured_error(
                serde_json::to_value(issue).map_err(encode_error)?,
            ));
        }
    };
    if context
        .meta
        .get("rufa/structuredOnly")
        .and_then(serde_json::Value::as_bool)
        == Some(true)
    {
        let mut reply = CallToolResult::success(Vec::new());
        reply.structured_content = Some(value);
        Ok(reply)
    } else {
        Ok(CallToolResult::structured(value))
    }
}

#[derive(Deserialize)]
struct CharacterInspectionRequest {
    #[serde(flatten)]
    character: InspectPyfaCharacter,
    #[serde(default)]
    include_security_status: bool,
    #[serde(default)]
    include_selection_revision: bool,
    #[serde(default)]
    include_esi_links: bool,
}

#[derive(Serialize, JsonSchema)]
struct CharacterInspectionResponse {
    #[serde(flatten)]
    character: PyfaCharacter,
    #[serde(skip_serializing_if = "Option::is_none")]
    security_status: Option<CharacterSecurityStatus>,
}

#[cfg_attr(rufa_bundled_tools, allow(dead_code))]
fn character_inspection_schema() -> Arc<rmcp::model::JsonObject> {
    let mut schema = object_schema::<InspectPyfaCharacter>();
    let selectors = Arc::make_mut(&mut schema)
        .get_mut("anyOf")
        .and_then(serde_json::Value::as_array_mut)
        .expect("character inspection selectors");
    // Each selector rejects additional properties, so include its supported options here.
    for selector in selectors {
        selector["properties"]["include_security_status"] = serde_json::json!({
            "type": "boolean",
            "default": false,
            "description": "Include the saved security status and effective Character Editor value.",
        });
        if selector["properties"].get("character_id").is_some() {
            selector["properties"]["include_esi_links"] = serde_json::json!({
                "type": "boolean",
                "default": false,
                "description": "Include up to 64 stored EVE links for this pilot across Pyfa installations. These do not indicate active sign-in.",
            });
            selector["properties"]["include_selection_revision"] = serde_json::json!({
                "type": "boolean",
                "default": false,
                "description": "Return selection_revision for selecting this saved ID with select_saved_fit_pilot.",
            });
        }
    }
    schema
}

#[derive(JsonSchema)]
#[schemars(untagged)]
enum SavedFitsRequest {
    View(SavedFitsView),
    Paged(BrowseSavedFits),
}

impl<'de> Deserialize<'de> for SavedFitsRequest {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        if value.get("mode").is_some() {
            serde_json::from_value(value).map(Self::View)
        } else {
            serde_json::from_value(value).map(Self::Paged)
        }
        .map_err(serde::de::Error::custom)
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
enum SavedFitsView {
    AddFits(BrowseAddFits),
    CommandSources {
        profile: u64,
        fit_id: i64,
        #[serde(default)]
        include_layouts: bool,
    },
    Recent {
        profile: u64,
    },
    TitlePattern {
        profile: u64,
        /// Saved title substring with Pyfa's * wildcard. At most 256 UTF-8 bytes.
        text: String,
        /// Effective Eos language for hull names and their order. Defaults to English.
        game_data_language: Option<GameDataLanguage>,
    },
}

fn profile_reader_stopped(_: tokio::task::JoinError) -> Json<Issue> {
    Json(Issue::new(
        "read_failed",
        "profile",
        "The profile reader stopped.",
        true,
    ))
}

#[derive(Serialize, JsonSchema)]
#[serde(untagged)]
enum SavedFitsResponse {
    Paged(SavedFitPage),
    AddFits(AddFitPage),
    CommandSources(SavedCommandSources),
    Recent(RecentSavedFitList),
    TitlePattern(SavedFitSearch),
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct CaptureFitRequest {
    profile: u64,
    fit_id: u64,
    /// Inspect stored restriction settings and ordinary local Kestrel slots, without creating a revision.
    #[serde(default)]
    inspect_restrictions: bool,
    /// Compare saved Attribute Editor values switched off and on, without changing Pyfa or creating a revision.
    #[serde(default)]
    compare_attribute_overrides: bool,
    /// Capture the fit's selected damage pattern and target library IDs and values.
    /// Required for the qualified saved Kestrel Heat, Caracal, Pacifier and Vexor workflows.
    #[serde(default)]
    combat_profiles: bool,
    /// Capture both implant lists on the supported saved Crystal Kestrel.
    #[serde(default)]
    crystal_implants: bool,
    /// Capture the saved propulsion Kestrel with its selected named pilot and implants.
    #[serde(default)]
    propulsion: bool,
    workspace: Option<u64>,
}

#[derive(Serialize, JsonSchema)]
#[serde(untagged)]
enum CaptureFitResponse {
    Capture(Box<CaptureResult>),
    Restrictions(SavedFitRestrictionInspection),
    AttributeOverrides(Box<AttributeOverrideComparison>),
}

#[derive(Deserialize, JsonSchema)]
#[serde(tag = "operation", rename_all = "snake_case")]
#[schemars(extend("type" = "object"))]
enum SearchAction {
    Start(SearchRequest),
    Get(SearchHandle),
    Cancel(SearchHandle),
    Release(SearchHandle),
}

#[derive(JsonSchema)]
#[schemars(untagged)]
enum EvaluateRequest {
    Fleet(EvaluateFleet),
    RemoteRepairGraph(EvaluateRemoteRepairGraph),
    RemoteRepairTimeGraph(EvaluateRemoteRepairTimeGraph),
    Fitting(EvaluateFits),
}

impl<'de> Deserialize<'de> for EvaluateRequest {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        if value.get("fleet").is_some() {
            serde_json::from_value(value).map(Self::Fleet)
        } else if value.get("remote_repair_time_graph").is_some() {
            serde_json::from_value(value).map(Self::RemoteRepairTimeGraph)
        } else if value.get("remote_repair_graph").is_some() {
            serde_json::from_value(value).map(Self::RemoteRepairGraph)
        } else {
            serde_json::from_value(value).map(Self::Fitting)
        }
        .map_err(serde::de::Error::custom)
    }
}

#[derive(Serialize, JsonSchema)]
#[serde(untagged)]
enum EvaluateResponse {
    Fleet(FleetEvaluation),
    RemoteRepairGraph(RemoteRepairGraphEvaluation),
    RemoteRepairTimeGraph(RemoteRepairTimeEvaluation),
    Fitting(EvaluationResult),
}

#[tool_router(router = remembered_esi_router)]
impl Server {
    #[tool(
        description = "Resume this slot's remembered EVE account without a browser. A ready startup check supplies the fresh read-only connection without another refresh. Wait while checking. If temporarily unavailable, retry later. If sign-in is required, ask the player to connect again."
    )]
    async fn resume_esi_connection(&self) -> Result<Json<esi::AttemptStatus>, Json<Issue>> {
        self.esi()?.resume().await.map(Json).map_err(Json)
    }

    #[tool(
        description = "With the player's approval, forget this OS user's selected EVE account, stop its startup check and disconnect its active handle. The player can revoke application consent separately through EVE Online."
    )]
    async fn forget_esi_connection(&self) -> Result<Json<esi::ForgetResult>, Json<Issue>> {
        self.esi()?.forget().await.map(Json).map_err(Json)
    }
}

impl Server {
    fn tool_router(esi: Option<&Result<Arc<esi::Esi>, Issue>>, remember: bool) -> ToolRouter<Self> {
        use tool_catalog::Routes;

        let mut router = Routes::shared_tool_router() + Routes::market_router();
        router.merge(Routes::profile_write_router());
        router.merge(Routes::desktop_router());
        if let Some(provider) = esi {
            router.merge(Routes::esi_router());
            router.merge(Routes::esi_refresh_router());
            if remember {
                router.merge(Routes::remembered_esi_router());
            }
            if !matches!(provider, Ok(client) if client.allow_fitting_writes) {
                router.remove_route("manage_esi_fittings");
            }
        }
        #[cfg(not(rufa_bundled_tools))]
        tool_catalog::publish(&mut router);
        router
    }
}

#[tool_router(router = esi_router)]
impl Server {
    #[tool(
        description = "Start a five-minute EVE sign-in attempt. Present sign_in_url to the player. They open the local Rufa page in a browser on the machine running Rufa, choose access and sign in on EVE Online. Never ask for credentials or callback data. Use get_esi_connection with attempt to check the outcome. The default request reads skills and saved fittings. If remember_grant is true, tell the player that continuing saves read-only access for this OS user. If the operator enables fitting changes, the player can choose that additional access on the local page."
    )]
    fn begin_esi_connection(&self) -> Result<Json<esi::BeginResult>, Json<Issue>> {
        self.esi()?.begin().map(Json).map_err(Json)
    }

    #[tool(
        input_schema = object_schema::<esi::ConnectionQuery>(),
        output_schema = object_output::<esi::ConnectionResult>(),
        description = r#"Use attempt from begin_esi_connection to check sign-in. Wait while the player signs in. Start again if the attempt expires. A connected result includes the character, granted scopes and connection handle. Use {"operation":"list"} to see this session's active connections in character ID then handle order. Each handle has its own row, even for the same character. Listing reads local state only. Optional startup_check describes the selected remembered account separately. Use an existing active handle first. Otherwise wait while checking, call resume_esi_connection when ready or unchecked, retry later if temporarily_unavailable, or ask the player to sign in if sign_in_required. Pass an active handle to read_esi_character or release_esi_connection. A read can require fresh consent."#
    )]
    fn get_esi_connection(
        &self,
        Parameters(request): Parameters<esi::ConnectionQuery>,
    ) -> Result<Json<esi::ConnectionResult>, Json<Issue>> {
        self.esi()?.query(request).map(Json).map_err(Json)
    }

    #[tool(
        description = "Cancel an unfinished EVE sign-in by its attempt handle. For a connected character, use release_esi_connection with the connection handle."
    )]
    fn cancel_esi_connection(
        &self,
        Parameters(request): Parameters<esi::AttemptRequest>,
    ) -> Result<Json<esi::AttemptStatus>, Json<Issue>> {
        self.esi()?
            .status(&request.attempt, true)
            .map(Json)
            .map_err(Json)
    }

    #[tool(
        description = "Supply the connection handle and choose resource skills, fittings, or security_status for the connected EVE character. Skills include trained and active levels. Use trained levels for fit skill requirements. Choose security_status for the unrounded EVE security status in data.security_status under the existing connection. For a supported fitting, serialize one entry from data as a JSON string for derive_fit with operation import and format esi. Check revision.notes for the fitting description when nonempty. Keep the original item flags and quantities. Named Cargo, Vexor DroneBay and Thanatos FighterBay rows can produce esi_named_cargo_preserved, esi_named_drone_bay_preserved and esi_named_fighter_bay_preserved warnings. A Thanatos can have a Drone Damage Amplifier II and carry any of the three Firbolg types in FighterBay and Cargo. Compare the imported revision with evaluate_local_fits at All 5. If Rufa reports esi_reauth_required, start a new EVE sign-in."
    )]
    async fn read_esi_character(
        &self,
        Parameters(request): Parameters<esi::ReadRequest>,
    ) -> Result<Json<esi::ReadResult>, Json<Issue>> {
        self.esi()?.read(request).await.map(Json).map_err(Json)
    }

    #[tool(
        input_schema = object_schema::<esi::FittingAction>(),
        output_schema = object_output::<esi::FittingOutcome>(),
        description = r#"Manage EVE fittings with a connection that has esi-fittings.write_fittings.v1. Match the character ID and handle from get_esi_connection. Every request includes "connection" and "character_id". For creation add {"action":"preview_post","workspace":1,"revision":1,"loaded_charges":true} for an ESI-exportable revision. Review the body with named EVE locations. For deletion add {"action":"preview_delete","fitting_id":17} or {"action":"preview_delete_all"} (up to 256 fittings). Review every selected ID, name, description and item with the player. Only after approval, send the matching action post, delete (repeat fitting_id) or delete_all with the preview's confirmation on the same connection within five minutes. Use cancel_preview with that confirmation to discard it. Deletion rechecks the selection against EVE and stops on the first failure. Inspect delete_stopped for deleted, refused, unconfirmed and unattempted IDs and the cause. EVE can cache lists and changes are not atomic. To recover a result, repeat only the original confirmation. Check uncertain outcomes in EVE before any new request. No Pyfa credentials or profile writes."#
    )]
    async fn manage_esi_fittings(
        &self,
        Parameters(request): Parameters<esi::FittingAction>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<esi::FittingOutcome>, Json<Issue>> {
        self.esi()?
            .manage_fittings(&self.preview, request, &context.ct)
            .await
            .map(Json)
            .map_err(Json)
    }

    #[tool(
        description = "Release a connection handle and its tokens from this Rufa process. The player can revoke application consent through EVE Online."
    )]
    async fn release_esi_connection(
        &self,
        Parameters(request): Parameters<esi::ConnectionRequest>,
    ) -> Result<Json<esi::ReleaseResult>, Json<Issue>> {
        self.esi()?
            .release(&request.connection)
            .await
            .map(Json)
            .map_err(Json)
    }
}

#[tool_router(router = esi_refresh_router)]
impl Server {
    #[tool(
        input_schema = object_schema::<esi::RefreshRequest>(),
        description = r#"Get Skills for one linked pilot in a managed offline Pyfa profile. Match character_id and eve_character_id from inspect_pyfa_character with include_esi_links=true to the Tranquility connection from get_esi_connection. Use {"operation":"preview","profile":1,"character_id":3,"eve_character_id":123,"connection":"HANDLE"} with your handle. The pilot needs a zero default and known skills. This replaces training with trained levels, clears omitted skills and updates security. Check changes and refresh.security_issue with the player. An empty list clears all skills. To save the latest preview on this connection within five minutes, repeat with operation commit, profile_generation from the attachment, a new operation_id and character_revision as expected_character_revision. Retry that commit to recover a lost receipt. No Pyfa sign-in or EVE writes."#
    )]
    async fn refresh_saved_character(
        &self,
        Parameters(request): Parameters<esi::RefreshRequest>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<rufa::preview::RefreshedCharacter>, Json<Issue>> {
        self.esi()?
            .refresh_character(&self.preview, request, &context.ct)
            .await
            .map(Json)
            .map_err(Json)
    }
}

#[tool_router(router = market_router)]
impl Server {
    #[tool(
        description = "Resolve prices for 1 to 32 distinct catalog type IDs using an attached Pyfa profile. This explicit request may send the missing or expired marketable type IDs to the selected Pyfa provider and same-server fallbacks. It uses the saved hub, honors disabled market access and requires a direct HTTPS connection. Providers are Fuzzwork, CEve Market Serenity and Tranquility, and EveTycoon. Select purpose ordinary for 24-hour success freshness and a 30-second fetch deadline. This is the default. Select purpose replacement for the two-hour freshness and 10-second deadline used by Pyfa MultiBuy. Fresh and positive retained prices can contribute to quotes. Missing, zero and unrepresentable prices produce null quotes. Reported attempts explain provider, scope and errors for partial results. Use quotes for supported items in estimate_fit_price or plan_saved_fit_purchase. For fixed bay prices with provider access disabled, use items[].stored records with status fetch_success. For Hobgoblin I or Warrior II on a drone-only Dominix, or Firbolg I on a fighter-only Thanatos, match each derive_fit revision group by type_id and multiply items[].stored.unit_isk by the group's quantity. A successful stored zero is known and an absent record is missing in this offline workflow. Use the resolver outcome for other statuses. Sum known costs for stowed and active groups for the Drones subtotal. Include it in Total when Pyfa's Drones switch is on. The result leaves the profile and cache unchanged."
    )]
    async fn resolve_market_quotes(
        &self,
        Parameters(request): Parameters<ResolveMarketQuotes>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<market::MarketQuotes>, Json<Issue>> {
        self.market
            .resolve(self.preview.clone(), request, &context.ct)
            .await
            .map(Json)
            .map_err(Json)
    }
}

#[tool_router(router = profile_write_router)]
impl Server {
    #[tool(
        description = r#"Preview or commit Pyfa clipboard lines for an attached saved combat library. Try {"operation":"preview","profile":1,"kind":"damage_patterns","text":"DamageProfile = Example,10,20,30,40"}. For kind targets, supply TargetProfile or TargetResists lines. Review line outcomes and reusable fitting values, then send operation commit with the same profile, kind and text plus profile_generation, a unique operation_id and the preview's library_revision as expected_library_revision. Commit requires an operator-managed offline profile. A partial result identifies the persisted lines and any malformed, invalid or unprocessed lines. Retry the same request and operation ID to recover the receipt."#
    )]
    async fn import_combat_profiles(
        &self,
        Parameters(request): Parameters<ImportCombatProfiles>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<ImportedCombatProfiles>, Json<Issue>> {
        self.preview
            .import_combat_profiles(request, &context.ct)
            .await
            .map(Json)
            .map_err(Json)
    }

    #[tool(
        description = r#"Edit saved Attribute Editor entries. First inspect browse_market_items with attribute_overrides: {profile}. Preview {"operation":"preview","profile":1,"edit":{"action":"change","type_id":499,"attribute_id":50,"value":16}}. Setting the base value removes that override. Use remove_item with type_id to remove an item's grid entries or clear with no ID for all items, including unresolved IDs. Both leave known attributes absent from an item's grid. Check removed, unresolved_removed and rows_after before confirming. Commit the same edit on a managed offline attachment with profile_generation, override_revision as expected_override_revision and a unique operation_id. Retry unchanged to recover the receipt and current_rows. Capture still refuses any remaining overrides. Does not change the desktop switch. Export committed grid rows with {"operation":"export","profile":1}. Check skipped_hidden and skipped_unresolved. Copy text as UTF-8 bytes without newline conversion. To merge Pyfa CSV use {"operation":"preview","profile":1,"edit":{"action":"import","text":"499,50,21\r\n"}}. Use up to 192 KiB of printable ASCII, tabs and line endings within the 256 KiB stdio request limit, 4096 nonempty numeric records, 131072 characters per field and 4096 total saved rows. No header. CSV stores explicit base values. The last value for each key wins. Only unambiguous grid entries are accepted. If a record fails no rows are written. Review inserted, updated, import.records and import.distinct_rows. Confirm with the original text."#
    )]
    async fn edit_attribute_overrides(
        &self,
        Parameters(request): Parameters<EditAttributeOverrides>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<AttributeOverrideResult>, Json<Issue>> {
        self.preview
            .edit_attribute_overrides(request, &context.ct)
            .await
            .map(Json)
            .map_err(Json)
    }

    #[tool(
        description = r#"Inspect or edit a saved combat profile or clear a saved library. Try {"operation":"preview","profile":1,"kind":"targets","edit":{"action":"create","name":"Test Target"}}. To inspect, send operation inspect with profile, kind and a saved id from browse_combat_profiles. Copy, rename, update and delete take a saved ID in edit. Update replaces numerical values. Reuse a target's stored_geometry with resistances to preserve exact stored fields. Commit the same previewed edit on an operator-managed offline profile with profile_generation, a unique operation_id and the preview's library_revision as expected_library_revision. Retry the same commit to recover its receipt. Target copy gives the destination unlimited HP. Delete requires that saved fits no longer select the row. For Pyfa's Database action, preview {"operation":"preview","profile":1,"kind":"damage_patterns","edit":{"action":"clear"}} or use kind targets. Clear removes ALL saved rows of that kind, including saved Uniform and unnamed rows. Built-ins remain available. Check clear.remove before committing. A saved fit selection blocks the entire clear. On retry clear.current_rows includes any newer entries, which survive the retry."#
    )]
    async fn edit_combat_profiles(
        &self,
        Parameters(request): Parameters<EditCombatProfiles>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<CombatProfileEditResult>, Json<Issue>> {
        self.preview
            .edit_combat_profiles(request, &context.ct)
            .await
            .map(Json)
            .map_err(Json)
    }

    #[tool(
        description = r#"Preview or save skill edits to a local Omega or Alpha character. Select a saved ID with browse_saved_characters and inspect skills with inspect_pyfa_character. Try {"operation":"preview","profile":1,"character_id":3,"changes":[{"type_id":3319,"level":4}]}. Supply 1 through 64 choices in editor order. Use 0 through 5 or null for Not learned. To keep only some choices, preview again with those changes. Check the resulting rows. Strict Skill Levels can add prerequisites or clear dependent skills. To discard all choices, skip commit. A row with resaved=true returns to its original level after an earlier choice and receives a modification stamp. For Alpha, numeric choices and prerequisites compare effective levels. Changes show stored training. Selecting an effective III preserves a stored V, while selecting IV stores IV even if the cap stays III. To compare previews on an ordinary saved Kestrel, capture_fit by fit ID and use its pilot_id. Export EFT with export_fit, import it with derive_fit and check the rack and cargo. Pass that local revision with each preview pilot to evaluate_local_fits. To save, send operation commit with the same ordered changes, profile_generation from the managed offline attachment, a unique operation_id and character_revision as expected_character_revision. Reuse the same commit to recover a lost receipt. A committed reply identifies the attested backup. Presets, unknown clones and account-linked or owned characters are outside this workflow."#
    )]
    async fn edit_saved_character_skills(
        &self,
        Parameters(request): Parameters<EditSavedCharacterSkills>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<EditedCharacterSkills>, Json<Issue>> {
        self.preview
            .edit_saved_character_skills(request, &context.ct)
            .await
            .map(Json)
            .map_err(Json)
    }

    #[tool(
        description = r#"Create, branch, rename, switch clone, set security status, edit implants, change a saved EVE link or delete a pilot in a managed offline Pyfa profile. Try {"operation":"preview","profile":1,"edit":{"kind":"create","name":"First Pilot"}}. To import a pilot, send one EVEMon character sheet as XML text. Try {"operation":"preview","profile":1,"edit":{"kind":"import_evemon","xml":"<SerializableCCPCharacter><name>Kestrel &amp; Co</name><securityStatus>4.25</securityStatus><skills><skill typeID=\"3319\" level=\"2\"/><skill typeID=\"3321\" level=\"3\"/><skill typeID=\"3436\" level=\"5\"/><skill typeID=\"3416\" level=\"0\"/></skills></SerializableCCPCharacter>"}}. Accepts SerializableCCPCharacter and SerializableUriCharacter up to 192 KiB and 1024 skill elements within the 256 KiB request limit. A training plan is not a character sheet. Check evemon_import.security_status, accepted_skills, learned_zero_type_ids and skipped rows by zero-based index. Every skill needs integer typeID and level attributes. Highest valid level wins. Import creates a new local Omega ID even for identical names. Verify by returned ID before select_saved_fit_pilot. For copy, use {"kind":"copy","source":{"character_id":3}} after browse_saved_characters, or source {"preset":"all_0"} or {"preset":"all_5"}. An omitted name uses the service suffix ' copy' for a clean copy or the Save As suffix ' * Copy' for pending training. For an Omega training branch, give up to 64 ordered changes with type_id and level (0–5 or null) that leave pending edits. Pyfa can save under the source's committed name when its pending display shows ' *' and no other pilot displays the requested name. For a clean copy, omit changes. A copy creates a local Omega pilot with independent skill rows, no implants, and zero security status. Use the returned pilot with evaluate_local_fits for supported skill overrides. For a supported saved Kestrel, call capture_fit, export its revision with export_fit format eft, import the text with derive_fit operation import, then pass the imported workspace and revision with the returned pilot to evaluate_local_fits. For a saved All 5 copy with no unresolved skill IDs, compare full skill text with the all_5 preset and pass the preset's pilot if they match. For rename use {"kind":"rename","character_id":3,"name":"New Name"}. To switch clones, try {"operation":"preview","profile":1,"edit":{"kind":"set_clone","character_id":3,"clone":"alpha"}}. Review clone_change for the raw before and proposed clone IDs. The result gives the proposed effective pilot for the same saved ID. For a propulsion comparison, use derive_fit operation register with fit {"ship_type_id":602,"modules":[{"type_id":439},{"type_id":11577,"state":"online"}]}. Call evaluate_local_fits with metrics propulsion, that workspace and revision, and the current and proposed pilots in separate candidates. To reverse, preview clone omega and commit using the fresh roster_revision and a new operation ID. A matching raw clone ID returns unchanged. To set a local Alpha or Omega pilot’s security status, preview {"operation":"preview","profile":1,"edit":{"kind":"set_security_status","character_id":3,"value":4.25}}. Use -10 through 5. Compare security_change.before and after by stored_value. Only editor_display rounds. An exact match returns unchanged. inheriting_fit_ids lists up to 64 saved assignments without overrides. If more_inheriting_fit_ids is true, further fits inherit the change too. All inheriting IDs are checked at commit. Retry returns the original IDs and verifies the character only. Turn off Use global character to reproduce these assignments in Pyfa. Fit rows are unchanged. Verify with inspect_pyfa_character and include_security_status=true. To add an implant, preview {"operation":"preview","profile":1,"edit":{"kind":"add_implant","character_id":3,"type_id":13237}}. Supports Rogue Navigation NN-603 (13237) and High-grade Crystal Alpha (20121) on custom local pilots. An add saves an enabled row and replaces an occupied supported slot, including the same type. To remove, use {"kind":"remove_implant","character_id":3,"implant_id":6} with the saved ID from inspect_pyfa_character using include_implants=true. Read implant_change for the slot and before and after rows. In preview the proposed physical ID is null. Commit and identical retry report the saved ID. Recapture the qualified Kestrel with propulsion=true and evaluate with pilots ["captured"] and metrics.kind propulsion. For a named local pilot, use {"kind":"link_esi","character_id":3,"eve_character_id":123} with a Tranquility ID the player has already added in Pyfa on this installation. To switch, also supply replace_eve_character_id with the old EVE ID. To unlink use {"kind":"unlink_esi","character_id":3,"eve_character_id":123}. Verify esi_link_change.before and after, then inspect_pyfa_character with include_esi_links=true. The edit changes only the association for the selected account's installation. Rufa cannot check which installation is active. Confirm in Pyfa. No sign-in, skill fetch, security change or Rufa grant is implied. To retire a local pilot, preview {"operation":"preview","profile":1,"edit":{"kind":"delete","character_id":3}}. Review the ID, name, training and deletion details. deletion.fit_ids lists up to 64 dependent saved fit IDs in ascending order. Use select_saved_fit_pilot for supported reassignments and preview again until fit_ids is empty. A local pilot's independent implants are removed with it. Built-in presets, owned and account-linked pilots are protected from deletion. To commit, send the same edit with operation commit, profile_generation from attach_profile, roster_revision as expected_roster_revision, and a unique operation_id. Retry the identical commit for its protected backup receipt. On commit and retry, saved_character_state reports verified, changed or missing for other edits, or deleted when the removed ID and its references remain absent. A deletion retry returns changed when the ID has been reused. Use the returned character_id with inspect_pyfa_character after a verified write."#
    )]
    async fn edit_saved_character_roster(
        &self,
        Parameters(request): Parameters<EditSavedCharacterRoster>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<EditedCharacterRoster>, Json<Issue>> {
        self.preview
            .edit_saved_character_roster(request, &context.ct)
            .await
            .map(Json)
            .map_err(Json)
    }

    #[tool(
        description = r#"Preview or commit English Pyfa Implant Set Editor clipboard text for High-grade Crystal Alpha through Omega and Low-grade Crystal Omega. Use {"operation":"preview","profile":1,"text":"[Crystal]\nHigh-grade Crystal Omega"} to see the planned set destinations, one-based line outcomes and library_revision. Comments starting with # and blank lines are skipped. The first implant in a block for each slot wins. A saved occupant keeps its type and active state. New implants enter active. Repeated headers for an existing name merge into its latest saved ID, while repeated headers for a new name create separate sets. Use up to 64 KiB, 128 lines and 32 headers with names of up to 4096 UTF-8 bytes. To commit use a registered offline attachment, setting operation to commit. Supply the same text and profile, profile_generation from attach_profile, expected_library_revision from preview and a new operation_id. The preview revision binds the exact text and matching saved rows. Libraries can contain up to 4096 saved sets and 1024 matching joined rows. Changed sets and a protected pre-write backup are returned in a committed or partial result. A partial result commits valid sets and lists skipped unrecognized, non-implant or pre-header lines. Unchanged and no_sets results make no write. After an uncertain commit retry the same inputs and operation_id to recover its original result. Inspect the returned set IDs with inspect_saved_implant_set and apply a saved High-grade Crystal set with derive_fit."#
    )]
    async fn import_saved_implant_sets(
        &self,
        Parameters(request): Parameters<ImportSavedImplantSets>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<ImportedSavedImplantSets>, Json<Issue>> {
        self.preview
            .import_saved_implant_sets(request, &context.ct)
            .await
            .map(Json)
            .map_err(Json)
    }

    #[tool(
        description = r#"Edit a saved Pyfa implant set by ID. Select set_id through browse_saved_implant_sets. Preview with {"operation":"preview","profile":1,"edit":{"kind":"add_implant","set_id":1,"type_id":20121}}. Add uses a catalog implant type_id, replaces any resident in that slot and adds a fresh enabled row. The displaced ID appears only in before. The new row in after receives its physical ID at commit. Use the physical implant_id from inspect_saved_implant_set for remove_implant or set_active. For example, {"kind":"set_active","set_id":1,"implant_id":3,"active":false} disables that row in place. An unchanged result needs no commit and creates no backup or receipt. Compare the stored states in fit.implants with evaluate_local_fits. Applying the set to an empty fit enables each added implant. Use delete with set_id to delete a whole set and its physical rows. The after snapshot then shows the selected identity with deleted true and no implants. Copy and rename take set_id and a name trimmed to an unused name with exact case matching. Copy keeps enabled and disabled states on independent rows. Commit on a registered offline profile with the same edit and profile, profile_generation from attach_profile, expected_library_revision from preview and a new operation_id. A successful commit returns before and after snapshots and a protected backup receipt. Retry identical inputs with the same operation_id to recover the original result as historical. Use inspect_saved_implant_set for current state."#
    )]
    async fn edit_saved_implant_set(
        &self,
        Parameters(request): Parameters<EditSavedImplantSet>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<EditedSavedImplantSet>, Json<Issue>> {
        self.preview
            .edit_saved_implant_set(request, &context.ct)
            .await
            .map(Json)
            .map_err(Json)
    }

    #[tool(
        description = "Duplicate the independent saved Kestrel in the registered offline Pyfa profile. Use profile_generation from the attach_profile access result and the expected source and pilot revisions from capture_fit. Supply fit_id and a unique operation_id. Pyfa's name is the source name plus ' copy'. Copy accepts source names up to 128 UTF-8 bytes and produces names up to 133 bytes. Shorten longer names with rename_saved_fit before copying them again. Duplicate names are allowed. The copy receives independent fit, module and cargo rows, the original notes and shared local pilot. It preserves up to 128 loose Scourge or Inferno Light Missile stacks in order, including repeats and zeros. For a populated copy, recover_save_receipt with apply_to_desktop=true and live_kestrel_cargo_presentation refreshes the browser. Use select_live_fit to open it. It uses Pyfa's Uniform default. This scope requires the qualified 13-row Kestrel including empty slots and a local pilot with default level 3 and Missile Launcher Operation 4. Fits with account associations, additional equipment or command and projection relationships are outside this scope. Retry identical inputs with the same operation_id or call recover_save_receipt after a lost reply. The receipt verifies committed state."
    )]
    async fn copy_saved_fit(
        &self,
        Parameters(request): Parameters<CopySavedFit>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<SaveResult>, Json<Issue>> {
        self.preview
            .copy_saved_fit(request, &context.ct)
            .await
            .map(Json)
            .map_err(Json)
    }

    #[tool(
        description = "Permanently remove one independent Kestrel, rocket Caracal or archived Vexor from the registered offline Pyfa profile. Select the saved fit_id explicitly, get profile_generation from the attach_profile access result, and pass the expected saved and pilot revisions from capture_fit. Use a unique operation_id. Use the 13-row Kestrel including empty slots and a local pilot with default level 3 and Missile Launcher Operation 4. The hold can contain up to 128 Scourge and Inferno Light Missile stacks. Deletion removes all of its rows, including repeated types and zero quantities. For Caracal and Vexor use capture_fit with combat_profiles=true and built-in All 5. Keep all 17 Caracal rows, empty or with Rocket Launcher I and optional Mjolnir Rockets, including up to 128 cargo stacks. Use high security with fit implants or the new-fit defaults, Uniform and no target. Keep the archived Vexor's 16 rows, loaded rail, cargo and five Hobgoblins in one group. Account associations, projection and command relationships, and unsupported equipment prevent deletion. Delete accepts existing names up to 133 UTF-8 bytes, including generated copy names. A verified protected preimage is written before changing fit rows. The delete receipt records the former saved fit ID and name. Retry identical inputs or call recover_save_receipt after a lost reply. To restore the original fit ID and rows from that receipt, call recover_deleted_fit with the deletion operation ID and a fresh operation ID."
    )]
    async fn delete_saved_fit(
        &self,
        Parameters(request): Parameters<DeleteSavedFit>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<SaveResult>, Json<Issue>> {
        self.preview
            .delete_saved_fit(request, &context.ct)
            .await
            .map(Json)
            .map_err(Json)
    }

    #[tool(
        description = "Rename the independent saved Kestrel in the registered offline Pyfa profile. Use profile_generation from the attach_profile access result. From capture_fit set expected_source_revision to revision.source.capture.saved_fit_revision and expected_pilot_revision to revision.source.capture.pilot_revision. Supply fit_id, operation_id and a nonempty new name without NUL. The existing name can contain up to 133 UTF-8 bytes. The new name can contain up to 128 UTF-8 bytes. Duplicate names are accepted. The qualified four-launcher Kestrel requires a local pilot at default level 3 with Missile Launcher Operation 4 and no account association. Ordinary capture may include up to 128 loose Scourge or Inferno Light Missile stacks. Rename preserves their order, quantities and row IDs. Custom triggers on fits or miscdata prevent writes. A changed name returns the pre-write backup and durable receipt. Retry identical inputs with the same operation_id or call recover_save_receipt after restart. A matching current name returns unchanged without a backup or receipt."
    )]
    async fn rename_saved_fit(
        &self,
        Parameters(request): Parameters<rufa::preview::RenameSavedFit>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<rufa::preview::RenameSavedFitResult>, Json<Issue>> {
        self.preview
            .rename_saved_fit(request, &context.ct)
            .await
            .map(Json)
            .map_err(Json)
    }

    #[tool(
        description = "Edit notes for the independent saved Kestrel in the registered offline Pyfa profile. Send profile, fit_id, profile_generation from the attach_profile access result, expected_source_revision and expected_pilot_revision from capture_fit, a new operation_id and explicit notes. Send up to 64 KiB of UTF-8 text, an empty string for empty notes, or null for a SQL NULL note. The edit updates Pyfa's modified time and returns the protected preimage and durable receipt. A matching note returns unchanged without a backup or receipt. Retry identical inputs with the same operation_id or use recover_save_receipt after losing a reply. Read current notes with capture_fit. Close the managed desktop before the edit. Ordinary capture may include up to 128 loose Scourge or Inferno Light Missile stacks. The edit preserves each row."
    )]
    async fn edit_saved_fit_notes(
        &self,
        Parameters(request): Parameters<rufa::preview::EditSavedFitNotes>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<rufa::preview::EditSavedFitNotesResult>, Json<Issue>> {
        self.preview
            .edit_saved_fit_notes(request, &context.ct)
            .await
            .map(Json)
            .map_err(Json)
    }

    #[tool(
        description = r#"Set a saved Kestrel's incoming damage pattern, target or both in a registered offline Pyfa profile. Use the capacitor example Kestrel with four active Scourge launchers, an active afterburner and shield booster, and a saved custom local character whose effective skills are all level 5. Capture with combat_profiles=true and send its saved_fit_revision and pilot_revision as expected_source_revision and expected_pilot_revision. Send the attached profile, fit_id, profile_generation and a new operation_id. Browse combat profiles by ID and compare their values with evaluate_fits using pilots ["captured"], metrics.kind=profiles and metrics.profiles. For a persisted choice use {"source":"persisted","id":7,"expected_values":{"incoming_damage_weights":[0,0,100,0]}} with expected_values copied from the compared entry's values. Use {"source":"built_in","id":-1} for Uniform, another built-in ID to select that row, or target {"source":"clear"} for No Profile. Omit a side to keep its selection. Close the managed desktop and turn off Use global damage pattern and Factor Reload in Pyfa. A changed selection returns a protected backup and receipt. Retry identical inputs with the same operation_id or use recover_save_receipt after a lost reply. An unchanged selection needs no write or receipt. Recapture with combat_profiles=true to verify both saved IDs and their values."#
    )]
    async fn select_saved_fit_combat_profiles(
        &self,
        Parameters(request): Parameters<rufa::preview::SelectSavedFitCombatProfiles>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<rufa::preview::SelectSavedFitCombatProfilesResult>, Json<Issue>> {
        self.preview
            .select_saved_fit_combat_profiles(request, &context.ct)
            .await
            .map(Json)
            .map_err(Json)
    }

    #[tool(
        description = r#"Assign one saved pilot by ID to the independent capacitor example Kestrel with four loaded Scourge launchers and all 13 ordered fitting slots in a registered offline Pyfa profile. Close Pyfa and turn off Use global character, Use global damage pattern and Factor Reload. The fit uses nullsec, character implants, Uniform incoming damage and no target. Both pilots must be local custom Omega characters with no account association or implants, default skill level zero, and nonzero levels limited to Missile Launcher Operation, Light Missiles and Drones. Use profile_generation from the attach_profile access result. Call capture_fit for the fit, using revision.source.capture.saved_fit_revision as expected_source_revision and pilot_revision as expected_pilot_revision. Choose the destination ID with browse_saved_characters, then call inspect_pyfa_character, for example {"profile":1,"character_id":6,"include_selection_revision":true}. Send that ID and selection_revision as character_id and expected_selection_revision, alongside profile, fit_id and a unique operation_id. A changed assignment returns a protected backup and durable receipt identifying the selected pilot. An already selected ID returns unchanged. Retry identical inputs or call recover_save_receipt after a lost reply. Check saved_revision_status, recapture the fit to verify pilot_id, then evaluate that revision with pilots ["captured"] for its fitted damage."#
    )]
    async fn select_saved_fit_pilot(
        &self,
        Parameters(request): Parameters<rufa::preview::SelectSavedFitPilot>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<rufa::preview::SelectSavedFitPilotResult>, Json<Issue>> {
        self.preview
            .select_saved_fit_pilot(request, &context.ct)
            .await
            .map(Json)
            .map_err(Json)
    }

    #[tool(
        description = "To save a new Caracal to a registered offline profile, use an untouched bare revision from derive_fit create or a rocket Caracal imported from EFT, DNA, a fitting link or offline ESI. You can save an edit or fork of an import. Check its title, notes, high slots, cargo and import issues first. Only Rocket Launcher I with optional Mjolnir Rocket and Mjolnir Rocket cargo are supported. Call inspect_pyfa_preferences with include_new_fit_defaults=true. Use mode create_new and pass new_fit_defaults.pilot_id, set expected_pilot_revision to new_fit_defaults.pilot_revision, and set expected_settings_revision to new_fit_defaults.settings_revision, alongside profile, profile_generation, workspace, revision and operation_id. The saved title and any ESI description come from the selected revision. New fits use All 5, null security and empty character implants. The receipt records new_fit and its protected preimage without copied_from. Use browse_saved_fits for its ID and capture_fit with combat_profiles=true to inspect it. Open the saved fit in Pyfa's Ship Browser. A requested offline open remains pending because Rufa cannot confirm manual opening. For a named Kestrel copy, capture all 13 saved positions and change high slot 0 from charge 210 to 211 or edit the cargo offline. The copy gets new creation dates and uses Uniform incoming damage. For a named Caracal copy use all 17 saved positions, a rocket-only loadout, All 5, Uniform and no target. Keep high security with fit implants or Pyfa's new-fit defaults with null security and empty character implants. To edit loose Scourge or Inferno Light Missiles on the four-launcher Kestrel, use a registered offline profile, mode create, all 13 saved positions and the custom default level 3 pilot with Missile Launcher Operation IV. Use add_cargo or set_cargo_quantity on 210 or 211. They affect the first matching stack. Setting zero removes it. Keep the charges or also switch launcher 0 from 210 to 211. Save supports 256 cargo changes since capture across forks. Replay the same edits in order for an identical retry. Recapture its saved_fit_id. To open a copy with loose missiles, request open_after_save=true, finish desktop edits, then recover its receipt on managed Pyfa with live_kestrel_cargo_presentation. For Caracal, use capture_fit with combat_profiles=true. Keep installed Rocket Launcher I and optional Mjolnir Rocket cargo. A candidate can change launchers between active, online and offline, load or unload Mjolnir Rocket and move launchers within the high rack. On a managed desktop check live_caracal_copy and, for new-fit defaults, live_caracal_defaults. For automatic opening use local settings and non-null Notes with LF line breaks. For the archived Vexor, use a registered offline profile, capture_fit with combat_profiles=true and derive_fit to change drone deployment between zero and five. Create keeps the 16 physical rows, loaded railgun, carried rounds and built-in All 5 pilot. To present the verified Vexor copy, start the matching managed desktop and recover the same operation ID with apply_to_desktop=true. For the qualified Crystal Kestrel, use a registered offline profile and capture_fit with crystal_implants=true from its committed character-source state. Create a named copy of that revision or of the fit-local graph produced by adding High-grade Crystal Omega (20161). The receipt records copied_from and crystal_implant_source. Use capture_fit with crystal_implants=true to reopen the saved ID, and use evaluate_fits with the captured pilot and metrics.kind shield_repair. Open the saved Crystal copy manually from the Ship Browser in Pyfa. For an eligible live-derived Kestrel candidate set mode to replace and supply the expected_effective_revision from the live capture plus the source and pilot revisions from its save_base. Replacement keeps the active fit name and ID and supports 210 or 211 in the first launcher. For captured candidates use the attached profile, registered profile_generation, workspace, revision, source_fit_id and the source and pilot revisions from the capture. The server operator selects the offline profile or managed Pyfa desktop at startup. Retry identical inputs with the same operation_id. Changing open_after_save or any command input with that operation ID returns a conflict. A committed receipt identifies the saved fit and verified pre-write backup. Caracal, Vexor and Crystal copies also report copied_from. Check desktop_visibility and open_action separately. With an offline save, a requested open stays pending. Recover uncertain outcomes with recover_save_receipt. Use the same operation ID to present a supported copy after releasing the workspace. The candidate stays in its workspace if the save fails."
    )]
    async fn save_fit(
        &self,
        Parameters(request): Parameters<SaveFitRequest>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<SaveResult<rufa::preview::ScopedSaveReceipt>>, Json<Issue>> {
        if let Some(desktop) = &self.live {
            return match request {
                SaveFitRequest::Captured(request) => desktop
                    .save(&self.preview, request, &context.ct)
                    .await
                    .map(|result| result.map_receipt(Into::into)),
                SaveFitRequest::New(_) => Err(Issue::new(
                    "unsupported_save",
                    "mode",
                    "New Caracal creation requires a registered offline profile.",
                    false,
                )),
            }
            .map(Json)
            .map_err(Json);
        }
        match request {
            SaveFitRequest::Captured(request) => {
                self.preview.save_fit_scoped(request, &context.ct).await
            }
            SaveFitRequest::New(request) => self
                .preview
                .save_new_fit(request, &context.ct)
                .await
                .map(|result| result.map_receipt(Into::into)),
        }
        .map(Json)
        .map_err(Json)
    }

    #[tool(
        description = "Verify a durable receipt after restart or an uncertain save. Supply the attached profile, registered profile_generation and operation_id. Recovery needs no workspace and never repeats the write. If a Kestrel copy reports saved_revision_changed after an upgrade, Pyfa may have added pilot skills. Use capture_fit with saved_fit_id to check the current fit and pilot before another save. For metadata edits inspect capture_fit. For a new Caracal or Crystal copy open saved_fit_id manually in Pyfa's Ship Browser. Inspect a Crystal copy with crystal_implants=true. To present a supported fit attach to the same managed desktop profile and set apply_to_desktop=true. Pyfa selects the verified fit when the receipt has open_after_save=true. Otherwise only the Ship Browser refreshes. Finish pending edits, keep local pilot and damage choices, and use non-null Notes with LF line breaks for opening. Check attach_profile access flags for restored fits (live_restored_caracal_presentation, live_restored_vexor_presentation or live_restored_kestrel_presentation for loose missiles). For copies check live_vexor_copy_presentation, live_caracal_copy plus live_caracal_defaults for new-fit settings, or live_kestrel_cargo_presentation for loose missiles. Check the active ID with inspect_live_tabs, then compare capture_live_fit with capture_fit."
    )]
    async fn recover_save_receipt(
        &self,
        Parameters(request): Parameters<RecoverSaveReceipt>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<SaveResult<rufa::preview::ScopedSaveReceipt>>, Json<Issue>> {
        if let Some(desktop) = &self.live {
            return desktop
                .recover(&self.preview, request, &context.ct)
                .await
                .map(Json)
                .map_err(Json);
        }
        self.preview
            .recover_save_receipt_scoped(request, &context.ct)
            .await
            .map(Json)
            .map_err(Json)
    }

    #[tool(
        description = "Recover a qualified deleted fit from an attested receipt in the registered offline profile. A rocket Caracal, Kestrel with loose missiles or archived Vexor needs the deletion receipt for that exact fit. A copy or restore receipt cannot authorize recovery. Restore preserves cargo IDs, order, duplicates and zero quantities. A Kestrel with an empty hold also accepts a qualified create or replacement receipt. Use recover_save_receipt to verify Crystal copy receipts. Supply the attached profile, matching profile_generation, original_operation_id, a fresh operation_id and explicit open_after_save. Rejects existing IDs, changed pilot or settings, unattested backups and conflicts. Retry identical inputs with the same operation_id. Recovery preserves unrelated fits and returns its durable receipt. With open_after_save=true the receipt records a pending open. Reattach to the same profile in managed Pyfa, then call recover_save_receipt with the restore operation ID and apply_to_desktop=true. Check access.live_restored_caracal_presentation for a Caracal, access.live_restored_vexor_presentation for a Vexor and access.live_restored_kestrel_presentation for a Kestrel with loose missiles. Follow manual guidance for unsafe Notes. With open_after_save=false presentation refreshes only the Ship Browser."
    )]
    async fn recover_deleted_fit(
        &self,
        Parameters(request): Parameters<RecoverDeletedFit>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<SaveResult>, Json<Issue>> {
        if self.live.is_some() {
            return Err(Json(Issue::new(
                "profile_busy",
                "profile",
                "Selective recovery requires the managed desktop to be closed and the offline profile registered.",
                true,
            )));
        }
        self.preview
            .recover_deleted_fit(request, &context.ct)
            .await
            .map(Json)
            .map_err(Json)
    }

    #[tool(
        description = r#"Clear every cached market price in one Pyfa profile, including items outside the selected fit. Preview with {"operation":"preview","profile":1}. Check rows_before. Stop here to cancel. To confirm deletion in a managed offline profile, use operation commit with profile, profile_generation from attach_profile, cache_revision as expected_cache_revision and a unique operation_id. Empty caches return unchanged without a backup. Retry an identical commit to recover the protected backup receipt. current_rows includes prices added since that commit, which survive retry. Verify a saved fit with estimate_fit_price using quote_source pyfa_cache. No provider is contacted."#
    )]
    async fn clear_price_cache(
        &self,
        Parameters(request): Parameters<ClearPriceCache>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<PriceCacheClear>, Json<Issue>> {
        self.preview
            .clear_price_cache(request, &context.ct)
            .await
            .map(Json)
            .map_err(Json)
    }
}

#[tool_router(router = desktop_router)]
impl Server {
    #[tool(
        description = "Read the managed Pyfa notebook in tab order, including blank tabs, and identify the selected tab and active saved fit. Use the attached profile and profile_generation from the attach_profile access result when live_tab_inventory is true. The read works independently of fitting capture support. When live_fit_selection is true, the response includes a token for select_live_fit. When live_tab_notes is true, use include_notes:true to read the active Notes editor, its committed text and its scheduled save. When access.live_tab_notes_label is true, also set include_notes_label:true to compare notes_label.extra_text for the current draft with displayed_extra_text on the Notes tab. They can differ until Pyfa saves. character_count counts Unicode code points. A blank tab omits notes_label. With access.live_damage_patterns, set include_damage_patterns:true. Read damage_patterns.active for the selected fit or null on a blank tab. Selected Ammo can differ from damage_patterns.service, the running selection Pyfa applies when switching fits with use_global_damage_pattern enabled. A null service means no pattern is selected. For a saved Kestrel report with global_incoming_damage=true copy incoming_damage_weights from the desired pattern. The full private response fits within 16 KiB."
    )]
    async fn inspect_live_tabs(
        &self,
        Parameters(request): Parameters<InspectLiveTabsRequest>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<LiveTabs>, Json<Issue>> {
        let desktop = self.live.as_ref().ok_or_else(|| {
            Json(Issue::new(
                "desktop_unavailable",
                "profile",
                "Start MCP with the cooperating desktop registration.",
                true,
            ))
        })?;
        desktop
            .inspect_tabs_with_damage_patterns(
                &self.preview,
                request.tabs,
                request.include_damage_patterns,
                &context.ct,
            )
            .await
            .map(Json)
            .map_err(Json)
    }

    #[tool(
        description = "Select a fit in managed Pyfa when live_fit_selection is true. Supply profile, profile_generation, fit_id and selection_token from inspect_live_tabs and the saved browser. Supports a bare Herald or the filled Kestrel with active 1MN Afterburner I, Small Shield Booster I and four Light Missile Launcher I loaded with Scourge. Its Ballistic Control System I, Damage Control I, Cap Recharger I and Small Shield Extender I are online and its rigs are empty. With access.live_kestrel_copy_selection, a Kestrel without projections may also use Inferno in its first launcher, an explicit Uniform damage pattern or both. With access.live_kestrel_missile_cargo, that local Kestrel can also carry up to 128 loose Scourge or Inferno Light Missile stacks. Use receipt.saved_fit_id to open a saved copy. Both hulls use a saved default-3 pilot without implants or Alpha caps. Pyfa selects an existing tab or opens a new one. The active fit needs no dispatch. To switch, finish pending editors and disable global pilot and damage pattern overrides. Selection refuses a NULL notes rewrite. Retry the same token and fit ID after a lost reply. For a stale token or unconfirmed presentation, call inspect_live_tabs."
    )]
    async fn select_live_fit(
        &self,
        Parameters(request): Parameters<SelectLiveFit>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<SelectedLiveFit>, Json<Issue>> {
        let desktop = self.live.as_ref().ok_or_else(|| {
            Json(Issue::new(
                "desktop_unavailable",
                "profile",
                "Start MCP with the cooperating desktop registration.",
                true,
            ))
        })?;
        desktop
            .select_fit(&self.preview, request, &context.ct)
            .await
            .map(Json)
            .map_err(Json)
    }

    #[tool(
        description = "Diagnose a managed Pyfa session when attach_profile reports access.live_logging. Use its profile and profile_generation with action inspect to read the effective debug flag, Development Tools menu visibility, logging level, paths and file mode. In normal mode Error triggers file output. In debug mode the level controls the console and all levels go to the file. Use action dump_logs only when the user asks to write the local log and dump_allowed is true. It runs Pyfa's Dump All Logs and can persist sensitive diagnostics, including buffered entries. Repeating this action adds another Critical record. Check the local file before retrying an uncertain request. No log contents are returned."
    )]
    async fn manage_live_logging(
        &self,
        Parameters(request): Parameters<ManageLiveLogging>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<LiveLogging>, Json<Issue>> {
        let desktop = self.live.as_ref().ok_or_else(|| {
            Json(Issue::new(
                "desktop_unavailable",
                "profile",
                "Start MCP with the cooperating desktop registration.",
                true,
            ))
        })?;
        desktop
            .manage_logging(&self.preview, request, &context.ct)
            .await
            .map(Json)
            .map_err(Json)
    }

    #[tool(
        description = "Read Undo and Redo availability, current command index and next command names for the selected fit in managed Pyfa. Use the attached profile and profile_generation when live_fit_history is true. With access.live_history_commands, set include_commands=true for up to 100 stored commands, oldest first, including undone entries. Match current_index to the zero-based position in this snapshot. Compare command_type and replacement_operation_id when names repeat. If the list exceeds the 16 KiB desktop reply limit, omit include_commands for the summary. An eligible Rufa Kestrel replacement has an undo_target or redo_target with its original replacement_operation_id and a token for step_live_history."
    )]
    async fn inspect_live_history(
        &self,
        Parameters(request): Parameters<InspectLiveHistoryRequest>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<LiveHistory>, Json<Issue>> {
        let desktop = self.live.as_ref().ok_or_else(|| {
            Json(Issue::new(
                "desktop_unavailable",
                "profile",
                "Start MCP with the cooperating desktop registration.",
                true,
            ))
        })?;
        desktop
            .inspect_history_with_commands(
                &self.preview,
                InspectLiveHistory {
                    profile: request.profile,
                    profile_generation: request.profile_generation,
                },
                request.include_commands,
                &context.ct,
            )
            .await
            .map(Json)
            .map_err(Json)
    }

    #[tool(
        description = "Undo or redo one eligible first-launcher charge replacement on the active Kestrel when attach_profile reports access.step_replacement_history as true. Supply profile and step with profile_generation, fit_id, direction, target from the corresponding inspect_live_history target's token, expected_effective_revision from capture_live_fit, and a new operation_id. An exact retry returns the durable receipt. Recover a lost reply with recover_save_receipt. If presentation is unconfirmed, reselect and capture the current fit."
    )]
    async fn step_live_history(
        &self,
        Parameters(request): Parameters<StepLiveHistory>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<SteppedLiveHistory>, Json<Issue>> {
        let desktop = self.live.as_ref().ok_or_else(|| {
            Json(Issue::new(
                "desktop_unavailable",
                "profile",
                "Start MCP with the cooperating desktop registration.",
                true,
            ))
        })?;
        desktop
            .step_history(&self.preview, request, &context.ct)
            .await
            .map(Json)
            .map_err(Json)
    }

    #[tool(
        description = "Capture the active, visible Pyfa fit from the cooperating Pyfa desktop into an immutable workspace revision. Supply the attached profile and profile_generation from the attach_profile access result. Omit workspace to create one. Enable Pyfa's Ammo, Base Name and State columns and close open editors. Retry desktop_busy after the view refreshes. The four-launcher Kestrel supports Scourge (210) or Inferno (211) in its first launcher, nullsec defaults and the custom pilot with default level 3 and Missile Launcher Operation at 4 or 5. With access.live_kestrel_missile_cargo, the same Kestrel may carry up to 128 loose Scourge or Inferno Light Missile stacks. Read revision.cargo in physical order, including duplicate and zero stacks. For copies with cargo use capture_fit and a registered offline profile. A temporary change from 4 to 5 includes its active and saved levels in pilot_skill_edits. Compare with pilots [\"captured\"] and metrics omitted. With access.live_kestrel_heat_capture, enable the Heat column and select the Kestrel with only three Light Missile Launcher I loaded with Scourge Light Missile in high slots 0 through 2, active or overheated. Compare with pilots [\"captured\"] and metrics.kind rack_heat. Overload and Undo in Pyfa, then capture again in the same workspace. Heat revisions support read-only comparison. With access.live_crystal_implant_capture, select the Implant pane of the high-security Crystal Kestrel with four active Light Missile Launcher I loaded with Scourge Light Missiles, medium slots 0–3 holding active 439 and 399 and online 1195 and 377, online 12274 and 2046 in low slots 0–1, empty rigs and a custom saved All 5 pilot. Keep six active High-grade Crystals on the fit and the same clone implants with Omega disabled. Capture preserves both lists and the selected source. Use the stock Implant radio and Undo to change source, then capture again in the same workspace. Compare with pilots [\"captured\"] and metrics.kind shield_repair. With access.live_caracal_ammunition_capture, capture a selected Caracal with zero to five Rocket Launcher I in physical high slots, active, online or offline, with optional Mjolnir Rocket charges and cargo. Compare the Caracal with pilots [\"captured\"]. Omit metrics for fitting resources and paper damage, or use metrics.kind fitted_ammunition for magazines. With access.live_vexor_drone_capture, capture the archived Vexor with offline Damage Control I, 10MN Afterburner I and Dual 150mm Railgun I in the first positions of their racks. Load Antimatter Charge M in the rail and carry a separate stack of 200 rounds. Keep one stack of five Hobgoblin I, all stowed or deployed. Recapture in the same workspace after changing drone deployment in Pyfa. Compare with pilots [\"captured\"] and metrics omitted. The three-launcher Kestrel, Caracal and Vexor use built-in All 5, high security, fit implants, default combat profiles, Factor Reload off and global overrides off. With access.live_caracal_defaults the Caracal can also use Pyfa's new-fit defaults, null security and empty character implants. With those defaults a bare Caracal supports only fitted_ammunition. With access.live_projected_targeting_capture, set projected_targeting=true for the capacitor example Kestrel with built-in All 5, high security, fit implants and default combat settings. In Pyfa, select the Projected pane and show State, Base Name, Ammo and Projection Range. Capture zero or one uncharged Target Painter II (19806), active or disabled, with range unset or 10000 m. Change the projection or Undo in Pyfa and capture again in the same workspace. Compare with pilots [\"captured\"] and metrics.kind revision_incoming_targeting. These revisions support read-only comparison. For Vexor evaluation use fitting metrics only. Except for projected targeting, pass workspace and revision to inspect_pyfa_character.fit_requirements for training with a preset or committed pilot."
    )]
    async fn capture_live_fit(
        &self,
        Parameters(request): Parameters<CaptureLiveFitRequest>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<CaptureResult>, Json<Issue>> {
        let desktop = self.live.as_ref().ok_or_else(|| {
            Json(Issue::new(
                "desktop_unavailable",
                "profile",
                "Start MCP with the cooperating desktop registration.",
                true,
            ))
        })?;
        let capture = CaptureLiveFit {
            profile: request.profile,
            profile_generation: request.profile_generation,
            workspace: request.workspace,
        };
        let result = if request.projected_targeting {
            desktop
                .capture_projected_targeting(&self.preview, capture, &context.ct)
                .await
        } else {
            desktop
                .capture_fit(&self.preview, capture, &context.ct)
                .await
        };
        result.map(Json).map_err(Json)
    }
}

#[tool_router(router = shared_tool_router)]
impl Server {
    #[tool(
        description = "Read the saved Recently Used Market items with {\"profile\":1}. Supports settings up to 4 KiB and 64 item IDs. Entries preserve the saved order and duplicates, with catalog records or null for unresolved IDs. Set game_data_language for localized item names. Both Pyfa position arrays use zero-based positions in entries. They show the visits on a fresh Pyfa service read and the items left in its memory afterward. This call is read-only."
    )]
    fn browse_recent_market_items(
        &self,
        Parameters(request): Parameters<rufa::preview::BrowseRecentMarketItems>,
    ) -> Result<Json<rufa::preview::RecentMarketItems>, Json<Issue>> {
        self.preview
            .browse_recent_market_items(request)
            .map(Json)
            .map_err(Json)
    }

    #[tool(
        description = r#"Find types in the pinned catalog. The default raw view matches a literal substring of at least three characters, or two for ja, ko and zh. Use view=ships for Pyfa's ship and structure search, with space-separated terms and * as a wildcard. Use view=market for Pyfa's default Market item search, for example {"view":"market","text":"shield sml booster"}. Market terms match in any order. It expands whole jargon terms before the minimum search length, and * matches zero or more word characters and ? matches zero or one. Prefix re: for a bounded regex subset with literals, simple classes, plain and noncapturing groups, alternation, repetition counts without spaces and i, m, s, u flags. Unsupported syntax returns invalid_market_regex. Market uses normal publication and all meta buttons selected. For saved abbreviations pass the attached profile, for example {"view":"market","profile":1,"text":"shield sml booster"}. Check jargon.file_sha256 across pages. A null digest means no user_jargon.yaml. Use Pyfa's indented ASCII block lists up to 65536 bytes, 512 keys of up to 64 bytes and 32 replacements of up to 256 bytes per key. Unsupported definitions return unsupported_market_jargon. Omit profile for bundled jargon only. Live Market selections are unavailable.
All views accept game_data_language for matching and returned names. It defaults to en for each request. Pyfa checks publication after the first 100 matching candidates. Raw, Ships and Market use type ID order.
For Character Editor skill search use {"view":"skills","text":"Operation Missile","limit":64}. Enter nonempty text in the selected language. Space-separated terms match in any order, * matches any sequence, % and _ are literal. Skills are sorted by name after the first 100 matches in skill group and type ID order. Narrow the query to see other matches. Pass up to 64 returned type IDs as skill_type_ids to inspect_pyfa_character for pilot levels.
Optional category_id, group_id and published filters select raw fields within the resulting set. Retry market_search_busy after the current scan completes. Pass type_id to inspect_catalog_item to resolve an item."#
    )]
    async fn browse_catalog(
        &self,
        Parameters(request): Parameters<BrowseCatalog>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<CatalogPage>, Json<Issue>> {
        let result = if request.view == CatalogView::Market {
            self.preview
                .search_market_catalog(request, context.ct)
                .await
        } else {
            self.preview.browse_catalog(request)
        };
        result.map(Json).map_err(Json)
    }

    #[tool(
        description = "Browse Pyfa's ship and structure groups. Send {} for groups in group ID order or supply group_id for visible hulls in type ID order. For Pyfa's root list, sort the returned groups by name using Unicode scalar order. Try {\"group_id\":25,\"races\":[]} for Pyfa race and name order, each hull's race (null if raceless), and available_races before hide_empty. Pass offered keys such as [\"caldari\"] to select those races and keep raceless hulls. If no requested race is offered, show all. game_data_language controls group and hull names. ui_locale controls the synthetic Limited Issue Ships group -1 label. Game data defaults to English. The UI locale defaults to en_US. For managed Pyfa use both selectors from attach_profile access.startup_language when present. For saved choices see inspect_pyfa_preferences (pyfa_item_name_locale and a supported locale.value). Include an attached profile for committed saved-fit counts and set hide_empty to true to omit empty groups and hulls. Use browse_saved_fits with profile and ship_type_id to open the saved collection for a hull."
    )]
    async fn browse_ship_groups(
        &self,
        Parameters(request): Parameters<BrowseShipGroups>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<ShipGroupPage>, Json<Issue>> {
        self.preview
            .browse_ship_groups(request, context.ct)
            .await
            .map(Json)
            .map_err(Json)
    }

    #[tool(
        description = "List Pyfa incoming damage patterns or target profiles and their fitting values. Try {\"kind\":\"damage_patterns\"} for built-ins. Supply an attached profile handle for saved custom entries. Pass a returned next_after_id to continue. Use values in evaluate_fits metrics.profiles for a qualified fit. Row issues explain unavailable data or values a comparison rejects."
    )]
    fn browse_combat_profiles(
        &self,
        Parameters(request): Parameters<BrowseCombatProfiles>,
    ) -> Result<Json<CombatProfilePage>, Json<Issue>> {
        self.preview
            .browse_combat_profiles(request)
            .map(Json)
            .map_err(Json)
    }

    #[tool(
        description = "Export a saved Pyfa combat profile library as clipboard text. Use an attached profile handle and kind damage_patterns or targets. The result contains all exportable saved entries in Pyfa order, up to 64 KiB of UTF-8 text. For IDs and reusable fitting inputs use browse_combat_profiles."
    )]
    async fn export_combat_profiles(
        &self,
        Parameters(request): Parameters<ExportCombatProfiles>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<ExportedCombatProfiles>, Json<Issue>> {
        self.preview
            .export_combat_profiles(request, context.ct)
            .await
            .map(Json)
            .map_err(Json)
    }

    #[tool(
        description = r#"List Pyfa's built-in Apply Implant Set choices without a profile. Send {} for all choices or {"name":"Crystal"} for an exact set name. Each row gives the name, grade (null for an ungraded set) and ordered implant type IDs. For the registered Crystal Kestrel, choose High-grade, Mid-grade or Low-grade, pass one add_implant edit per type ID in a single derive_fit call, and compare the parent and child with evaluate_local_fits and metrics=shield_repair."#
    )]
    fn browse_builtin_implant_sets(
        &self,
        Parameters(request): Parameters<BrowseBuiltinImplantSets>,
    ) -> Result<Json<BuiltinImplantSets>, Json<Issue>> {
        self.preview
            .browse_builtin_implant_sets(request)
            .map(Json)
            .map_err(Json)
    }

    #[tool(
        description = "List named sets from the attached Pyfa implant library in saved ID order. Continue with next_after_id. Pass a returned ID to inspect_saved_implant_set."
    )]
    fn browse_saved_implant_sets(
        &self,
        Parameters(request): Parameters<BrowseSavedImplantSets>,
    ) -> Result<Json<SavedImplantSetPage>, Json<Issue>> {
        self.preview
            .browse_saved_implant_sets(request)
            .map(Json)
            .map_err(Json)
    }

    #[tool(
        description = "Read a saved set’s committed implant links in saved implant ID order, including disabled and unresolved links. Use profile and set_id from browse_saved_implant_sets. Continue with next_after_implant_id. Pass resolved type_id and active values in fit.implants to try the stored state on a supported inline fit. To apply a saved High-grade Crystal set with Pyfa’s fit-pane defaults, use apply_saved_implant_set in a derive_fit edit."
    )]
    fn inspect_saved_implant_set(
        &self,
        Parameters(request): Parameters<InspectSavedImplantSet>,
    ) -> Result<Json<SavedImplantSetDetail>, Json<Issue>> {
        self.preview
            .inspect_saved_implant_set(request)
            .map(Json)
            .map_err(Json)
    }

    #[tool(
        description = "Export all sets from the attached Pyfa implant library as English clipboard text, up to 64 KiB. An unresolved implant link blocks export. Use browse_saved_implant_sets and inspect_saved_implant_set to read saved rows."
    )]
    async fn export_saved_implant_sets(
        &self,
        Parameters(request): Parameters<ExportSavedImplantSets>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<ExportedSavedImplantSets>, Json<Issue>> {
        self.preview
            .export_saved_implant_sets(request, context.ct)
            .await
            .map(Json)
            .map_err(Json)
    }

    #[tool(
        description = "Browse the Pyfa Market tree. Set game_data_language for localized group names. Send {} for its stock roots or supply a returned market_group_id for its available children. Groups are ordered by ID. has_types reports Pyfa's check for a group with items, and declared_has_types gives the original database flag. Use browse_market_items to list member types."
    )]
    fn browse_market_groups(
        &self,
        Parameters(request): Parameters<BrowseMarketGroups>,
    ) -> Result<Json<MarketGroupPage>, Json<Issue>> {
        self.preview
            .browse_market_groups(request)
            .map(Json)
            .map_err(Json)
    }

    #[tool(
        description = "Select exactly one of market_group_id, fit_charges or attribute_overrides. Set game_data_language for localized item names. For the Attribute Editor, pass attribute_overrides: {profile} from attach_profile. Read committed overrides alongside base values. A null base_value and modified mean the attribute is absent from that item's grid. Check attribute_overrides.unresolved for unknown IDs. This neither cleans up rows nor checks the desktop application switch. Fit capture still refuses overrides. The limit counts stored types before filtering, with at most 4096 rows per page and no split items. Follow next_after_type_id even on empty filtered pages. A visible Pyfa Market group includes eligible variations by default. Set include_variations false for direct and forced members, or debug true for Pyfa's debug publication. For the Market Charges list on an ordinary Kestrel or Caracal, pass fit_charges: {workspace, revision} from derive_fit. The qualified fitted launchers are Light Missile Launcher I (499) and Rocket Launcher I (10629). The list uses base charge groups and sizes to return distinct published compatible charges from the physical fitting slots, including unloaded and offline modules. It excludes mutated and projected fits. Check describe_environment.modules for charge_type_ids on listed Kestrel modules and use derive_fit to load a supported charge into the selected slot. Pass meta_group_ids to keep only those effective meta IDs, including 0 for no meta group and [3,4,52] for the Faction button. The filter is explicit and an empty selection yields no items. Items are ordered by type ID. Set include_shortcuts=true on a normal expanded group or fit_charges for the Alt+1 through Alt+9 type IDs in Pyfa's English Market order. The shortcuts array covers the entire filtered list, independent of pagination. For example, {\"market_group_id\":640,\"meta_group_ids\":[3,4,52],\"include_shortcuts\":true} identifies the Faction launcher shortcuts. Use inspect_pyfa_preferences.market_meta_filters for saved choices. Rufa does not read live buttons or activate an item. Pass next_after_type_id as after_type_id with the same selector and filters to continue. Set include_item_columns=true for each row's Omega indicator, EVE icon ID, base powergrid in MW and base CPU in tf. The numeric columns preserve zero and use null for absent values. Use inspect_catalog_item for item details."
    )]
    async fn browse_market_items(
        &self,
        Parameters(request): Parameters<BrowseMarketItems>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<MarketItemPage>, Json<Issue>> {
        if request.attribute_overrides.is_some() {
            let preview = Arc::clone(&self.preview);
            return tokio::task::spawn_blocking(move || {
                preview.browse_market_items_cancellable(request, context.ct)
            })
            .await
            .map_err(profile_reader_stopped)?
            .map(Json)
            .map_err(Json);
        }
        self.preview
            .browse_market_items(request)
            .map(Json)
            .map_err(Json)
    }

    #[tool(
        description = "Inspect one exact type_id or name in any supported game language. If a name is ambiguous, use type_id. Names are case-sensitive and use Pyfa’s single legacy-name conversion. The returned type_id and name identify the resolved item. Top-level fields give raw data and translations. An implant or booster with a stored slot returns slot. Sort selected or all fitted additions by slot and join their English names with line feeds for Pyfa pane text. This field describes the catalog item. Check derive_fit for supported equipment. Set include_item_columns=true for the Market row's Omega indicator, EVE icon ID, base powergrid in MW and base CPU in tf, with null for absent values. For a cargo container this also returns cargo_container_capacity_m3, the capacity of one container shown in Pyfa's fitting list. Set include_attributes=true for Item Stats raw catalog attributes in attribute_id order. Use name for the internal key and display_name for the optional English label. Values include zeros and unpublished attributes, before fitting or overrides. Read unit_name before converting (speed on a launcher uses Milliseconds). For resolved typeID, groupID or attributeID values, value_name gives the English type or group name or internal attribute name. Set compare_attributes=true for attribute_comparison across 2 to 512 variations. Rows start in Pyfa Item Compare order. Match values to columns by position. Stable-sort on raw values, with null (blank) as zero. For Inversed Modifier Percent display (1 - value) * 100. Join optional price_comparison by type_id. Set include_effects=true for the pinned Pyfa Item Stats Effects page. Rows are ordered by name and contain name, active_by_default (true for Yes, false for No, null for blank) and types in display order. An empty page returns effects: []. Try {\"type_id\":527,\"include_effects\":true,\"include_attributes\":true}. Check assistive and offensive independently. Both can be true, and projected tags alone do not decide either. For a fitted launcher or charge, use its type_id or charge_type_id from the selected rack slot. Set include_damage_weights=true to include raw damage_weights in EM, thermal, kinetic, explosive order. A missing axis is zero and the field is absent for an item with no damage attribute. For a qualified Kestrel with incoming damage from this item, pass finite nonnegative amounts to evaluate_fits metrics.profiles.incoming_damage_weights with metrics.kind profiles. This applies to that comparison. Set include_description=true for Pyfa's Description text and include_traits=true for the Traits bonuses, with original EVE markup. Select the effective game_data_language (en, fr, ja, ko, ru or zh) for these two fields and skill_info names. The default is en. For example, {\"type_id\":602,\"game_data_language\":\"ja\",\"include_description\":true,\"include_traits\":true}. Use pyfa_item_name_locale from inspect_pyfa_preferences to follow a saved profile. A requested field is omitted when the selected language has no page; other fields and English name lookup do not change. pyfa_market gives effective groups, distinct variation parent and normal and debug publication. variation_type_ids lists the English family in type ID order, including unpublished items. Supply skill_info: {} for the displayed requirements tree and direct skill dependents. Requirement parent_index values are zero-based row positions, with null for direct requirements. A non-skill has null dependents. Dependents are ordered by required level and English name. Pass next_offset as skill_info.dependent_offset for the next page and use dependent_limit from 1 to 100 (default 50). Supply replacement_rigs: [] for ordered shopping alternatives or pass fitted Synchronizer rig type IDs. For example, {\"type_id\":15681,\"replacement_rigs\":[96139]} applies the Small Caldari Navy Synchronizer. Supply compare_prices: {\"profile\":1} to read Item Compare prices for the variation family offline. Rows contain names, IDs and numeric ISK or null for a blank Pyfa cell. Choose default, price_ascending or price_descending order. Blank prices sort as infinity. The price cache receipt distinguishes stored zero from a missing row and includes validity at the requested or current time.",
        input_schema = object_schema::<InspectCatalogItem>()
    )]
    async fn inspect_catalog_item(
        &self,
        Parameters(request): Parameters<InspectCatalogItem>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<CatalogItemDetails>, Json<Issue>> {
        self.preview
            .inspect_catalog_item(request, context.ct)
            .await
            .map(Json)
            .map_err(Json)
    }

    #[tool(
        description = "Show the engine, supported inputs, metrics, resource_fields and validation status before evaluating fits. implementation.pyfa identifies the target Pyfa release, EVE client build and game database dump time in Unix seconds. Use resource_fields to identify the fitting resource values in each result."
    )]
    fn describe_environment(&self) -> Json<Environment> {
        Json(self.preview.describe())
    }

    #[tool(
        description = "Attach a Pyfa profile by absolute save_directory. Use its profile handle with browse_saved_fits or capture_fit for committed saved data, schema 51. access.mode is managed_offline for the operator's matching offline profile, managed_live for the matching desktop with negotiated capability flags, or committed_only with an issue explaining the limitation. When present, pass access.startup_language.ui_locale and game_data_language to browse_ship_groups. Use game_data_language alone for Market searches in browse_catalog. Reuse access.profile_generation for guarded saves or live requests. The actions recheck the registration and applicable guards."
    )]
    fn attach_profile(
        &self,
        Parameters(request): Parameters<AttachProfile>,
    ) -> Result<Json<AttachProfileResponse>, Json<Issue>> {
        if let Some(desktop) = &self.live {
            let mut result = AttachProfileResponse::from(
                desktop
                    .attach_profile(&self.preview, request)
                    .map_err(Json)?,
            );
            if matches!(result.access.access, ProfileAccess::ManagedLive { .. }) {
                result.access.live_crystal_implant_capture =
                    Some(desktop.live_crystal_implant_capture());
                result.access.live_kestrel_copy_selection =
                    Some(desktop.live_kestrel_copy_selection());
                result.access.live_kestrel_missile_cargo =
                    Some(desktop.live_kestrel_missile_cargo());
                result.access.live_kestrel_cargo_presentation =
                    Some(desktop.live_kestrel_cargo_presentation());
                result.access.live_restored_kestrel_presentation =
                    Some(desktop.live_restored_kestrel_presentation());
                result.access.live_restored_caracal_presentation =
                    Some(desktop.live_restored_caracal_presentation());
                result.access.live_restored_vexor_presentation =
                    Some(desktop.live_restored_vexor_presentation());
                result.access.live_caracal_defaults = Some(desktop.live_caracal_defaults());
                result.access.live_history_commands = Some(desktop.live_history_commands());
                result.access.live_damage_patterns = Some(desktop.live_damage_patterns());
                result.access.live_logging = Some(desktop.live_logging());
                result.access.startup_language = desktop.startup_language();
                result.access.live_projected_targeting_capture =
                    Some(desktop.live_projected_targeting_capture());
            }
            return Ok(Json(result));
        }
        self.preview
            .attach_profile(request)
            .map(|result| Json(result.into()))
            .map_err(Json)
    }

    #[tool(
        input_schema = object_schema::<SavedFitsRequest>(),
        output_schema = object_output::<SavedFitsResponse>(),
        description = r#"Find committed saved fits in an attached Pyfa profile. Omit mode for ID-ordered pages with filters for hull, words in the fit or hull name, or stored modules. For Pyfa Command Fits try {"profile":1,"module_filter":{"kind":"command_bursts"}}. The module filter includes projected and offline rows and reports matching invalid hull IDs. Continue with next_after_id even after an empty page. unresolved_name_matches counts potential matches in omitted oversized names. To check a saved collection, keep the fit_id and any issue from each capture_fit. Evaluate successful captures with the captured pilot and release their workspaces. A null ship_name can indicate a missing or non-hull type. Check inspect_catalog_item by type_id to distinguish unknown_type from a known type outside the capture scope.
Use {"profile":1,"mode":"command_sources","fit_id":1} for a recipient's saved Command Fits and Generic Links, including disabled rows. One snapshot. Over 100 of either kind or a link type over 4096 UTF-8 bytes returns resource_limit without partial results. Keep missing_fit and unknown link types separate. Add "include_layouts":true for the fitted Kestrel and up to five linked two-burst Vultures with optional Shield Command Mindlink, at most eight links total. Use nonblank titles up to 128 UTF-8 bytes, built-in All 5, high security, fit implants, Uniform damage and no target. Pass each layout's title and fit to derive_fit operation register in one workspace. These typed revisions have no save base. For evaluate_fits map saved IDs to participants, use each returned pilot and copy active for each command_boost. Only shield_harmonizing with strength 0 to 5 maps to generic_command_boost with strength, mindlink and active on a supported Kestrel.
Use {"profile":1,"mode":"recent"} for Pyfa's first 50 Recent Fits sorted by stored modified time and legacy timestamp descending. It keeps unresolved and known non-hull types. Use {"profile":1,"mode":"title_pattern","text":"Kestrel","game_data_language":"ja"} for Pyfa title search with Japanese hull names. It takes the first 100 title matches by ID and orders them by English ship group, selected hull name and full saved title. Only * acts as a wildcard. Use game_data_language from attach_profile access.startup_language for managed Pyfa, pyfa_item_name_locale from inspect_pyfa_preferences for a saved profile, or omit for English. The result gives invalid hull IDs and normal Pyfa publication for admitted rows. Both views report modified_source. Titles and notes above 4096 UTF-8 bytes are omitted with a flag.
Use {"profile":1,"mode":"add_fits","text":"Patrol INS"} for Pyfa's Add Fit chooser. Each whitespace-separated token must match the saved title, localized hull name or Pyfa short name, ignoring case. Page by next_after_id. Each call scans up to 1000 rows in a fresh committed snapshot. The page limit includes fit IDs for unresolved types in invalid_hull_fit_ids. Known unpublished and non-ship types remain eligible. Always omit excluded fit IDs. Omit staged IDs when the query is blank. A nonblank search can show staged fits again. Add removes rows from current choices and stages distinct IDs in displayed row order. Remove restores rows even if they miss the current query. After changes, stable-sort each list by ship_name and name in Unicode order, preserving insertion order for ties. name_oversize and unresolved_name_matches flag omitted titles that can affect ordering or matching. Use capture_fit to open a supported result by fit_id."#
    )]
    async fn browse_saved_fits(
        &self,
        Parameters(request): Parameters<SavedFitsRequest>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<SavedFitsResponse>, Json<Issue>> {
        match request {
            SavedFitsRequest::View(SavedFitsView::AddFits(request)) => {
                let preview = Arc::clone(&self.preview);
                tokio::task::spawn_blocking(move || preview.browse_add_fits(request, context.ct))
                    .await
                    .map_err(profile_reader_stopped)?
                    .map(SavedFitsResponse::AddFits)
            }
            SavedFitsRequest::View(SavedFitsView::CommandSources {
                profile,
                fit_id,
                include_layouts,
            }) => {
                let preview = Arc::clone(&self.preview);
                tokio::task::spawn_blocking(move || {
                    preview.browse_command_sources(profile, fit_id, include_layouts, context.ct)
                })
                .await
                .map_err(profile_reader_stopped)?
                .map(SavedFitsResponse::CommandSources)
            }
            SavedFitsRequest::View(SavedFitsView::Recent { profile }) => self
                .preview
                .recent_saved_fits(RecentSavedFits { profile }, context.ct)
                .await
                .map(SavedFitsResponse::Recent),
            SavedFitsRequest::View(SavedFitsView::TitlePattern {
                profile,
                text,
                game_data_language,
            }) => self
                .preview
                .search_saved_fits_in_language(
                    SearchSavedFits { profile, text },
                    game_data_language.unwrap_or_default(),
                )
                .map(SavedFitsResponse::TitlePattern),
            SavedFitsRequest::Paged(request) => {
                let result = if request.module_filter.is_some() {
                    let preview = Arc::clone(&self.preview);
                    tokio::task::spawn_blocking(move || {
                        preview.browse_saved_fits(request, Some(context.ct))
                    })
                    .await
                    .map_err(profile_reader_stopped)?
                } else {
                    self.preview.browse_saved_fits(request, None)
                };
                result.map(SavedFitsResponse::Paged)
            }
        }
        .map(Json)
        .map_err(Json)
    }

    #[tool(
        description = "List committed characters in an attached Pyfa profile. Results include saved names, stable character IDs, reserved All 0/All 5 markers and stored Alpha clone IDs. Duplicate names retain separate IDs. Names above 1024 UTF-8 bytes are omitted with a flag. Results are in character ID order. Pass next_after_id as after_id until null. Each page sees its own committed snapshot. Use the returned ID with inspect_pyfa_character."
    )]
    fn browse_saved_characters(
        &self,
        Parameters(request): Parameters<BrowseSavedCharacters>,
    ) -> Result<Json<SavedCharacterPage>, Json<Issue>> {
        self.preview
            .browse_saved_characters(request)
            .map(Json)
            .map_err(Json)
    }

    #[tool(
        input_schema = character_inspection_schema(),
        description = r#"Read a committed character's effective skill levels using profile and character_id from browse_saved_characters, or choose preset all_0/all_5 without attaching a profile. Pass the returned pilot to import_skill_text as base or to a supported evaluate_local_fits candidate. Optional skill_type_ids (up to 64) show names, effective level, uncapped_level, learned state, and whether a level came from the preset, a saved row, or the character default. uncapped_level shows the nullable saved or default level before Alpha caps, or the fixed preset level. A saved null level is unlearned and counts as zero. Recognized Alpha clone caps are applied to the reusable pilot. The response reports known stale skill IDs that were omitted. Set game_data_language for skill names and exported skill text on this call. The default is en. Set include_skill_text to true for all skills or to super_condensed for trained skills above their implied prerequisites. Add fit_requirements with workspace and revision to see missing training by fitted item on ordinary workspace fits, saved or live captures and supported forks and edits. For a saved Caracal or Vexor use combat_profiles=true. Training includes stowed drones and skips cargo. Use workspace and revision from capture_fit or capture_live_fit, for example {"preset":"all_0","fit_requirements":{"workspace":1,"revision":1,"export":"plain"}}. Use plain, super_condensed or evemon for clipboard text. Use plan_text or plan_xml for Pyfa training files in fitted order. Save export.text as UTF-8 with LF, or gzip the XML bytes for EMP. Training uses the captured equipment and implant source with the requested preset or committed pilot. Temporary pilot edits are excluded. Live Fit implant plans require a launcher that captures file order. Live projected targeting, captured projected modules and mutated items return unsupported_training_fit. With Character implants, training reads up to 64 rows for the inspected saved pilot. It checks the first valid implant in each slot in saved ID order, including implants with disabled or unset active states. Profile-free presets have an empty implant list. With Fit implants, training checks the revision's fit implant list, including disabled rows in propulsion_context.fit_implants. Set include_implants=true to return the saved character's raw implant rows in ID order. Each row has implant_id, type_id and active. Nulls identify missing saved values. To try resolved implants on a supported inline fit, pass their type_id and active values in fit.implants. That field is separate from the returned pilot skills. Set include_security_status=true for security_status. stored_value preserves the full saved number or SQL null. A profile-free preset has no saved row. effective_value is the unrounded input to editor_display, the two-decimal English label. source is saved, null_default (zero for a saved null), or preset (fixed zero or five, including saved preset names). source_state identifies a preset without a profile. A malformed saved value returns invalid_security_status. Set include_esi_links=true on a saved pilot to get esi_links with the saved account ID, EVE character ID, name and server. An empty list means no stored links. These rows can include other Pyfa installations. They do not establish which account is signed in or whether it can fetch skills. Use edit_saved_character_roster to change a stored link."#
    )]
    async fn inspect_pyfa_character(
        &self,
        Parameters(request): Parameters<CharacterInspectionRequest>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<CharacterInspectionResponse>, Json<Issue>> {
        let result = if request.include_security_status
            || request.include_selection_revision
            || request.include_esi_links
        {
            let preview = Arc::clone(&self.preview);
            tokio::task::spawn_blocking(move || {
                preview.inspect_pyfa_character_for_mcp(
                    request.character,
                    request.include_security_status,
                    request.include_selection_revision,
                    request.include_esi_links,
                    &context.ct,
                )
            })
            .await
            .map_err(|_| {
                Json(Issue::new(
                    "read_failed",
                    "profile",
                    "The character reader stopped.",
                    true,
                ))
            })?
        } else {
            self.preview
                .inspect_pyfa_character(request.character)
                .map(|character| (character, None))
        };
        result
            .map(|(character, security_status)| {
                Json(CharacterInspectionResponse {
                    character,
                    security_status,
                })
            })
            .map_err(Json)
    }

    #[tool(
        description = "Inspect persisted Pyfa preferences for an attached Pyfa profile. fitting reports the global pilot and incoming damage switches, new-fit implant source, reload factor, strict skill levels and default spool scale. The capture and evaluation tools enforce their own setting scopes. Locale fields describe saved choices. For the managed desktop's startup selectors see attach_profile. price_includes reports cargo, drones and fighters together, and implants and boosters together. To apply cargo.value to a workspace estimate, pass it as include_cargo to estimate_fit_price. Saved estimates read the switches from the attached profile. context_actions gives the eight menu visibility switches. stat_view_modes gives saved pane modes, and requested_stat_views lists the classes Pyfa requests on startup. market_meta_filters gives each saved Market & Prices meta-filter selection and its English label. When entering Charges from a group and returning without clicks, marketMGSearchMode.value.selection 0 keeps meta_group_ids, 1 omits them only in Charges, and 2 omits them in both views. This assumes marketMGMarketSelectMode and marketMGEmptyMode are 0. Apply the filters explicitly to browse_market_items. Set include_general_controls to true for the General page checkboxes for racks, tooltips, new tabs, Omega icons, charge changes and mutated names. additions_tab_labels reports the saved General choice for extra information in Additions tab titles (none, active or all). rack_labels_enabled reports whether Show Rack Labels can be changed in Pyfa. Set include_reopen_fits to true for the saved checkbox and ordered remembered fit IDs (4 KiB, 64 IDs). Use inspect_live_tabs for the current notebook. Send {\"profile\":1,\"include_network_access\":true} for the saved Network access choices. network_access reports the enabled, eve_servers and pricing_updates checkboxes even when the global checkbox is off. eve_allowed and pricing_allowed require both the global and corresponding checkbox. Set include_proxy_settings=true for the saved proxy mode and field presence without addresses or credentials. Direct ignores saved authentication. Automatic depends on host detection. Manual blocks Rufa market refresh even if pricing_allowed is true. Cached quotes remain available. Set include_esi_settings=true for Pyfa’s saved ESI page and export switches. Use esi_settings.export_charges.value as loaded_charges on export_fit for ESI. Pyfa starts its sign-in server only for automatic login on Tranquility. The expiration checkbox reopens checked even if the saved setting is false. These preferences do not change Rufa connections. Send {\"profile\":1,\"include_damage_stats_options\":true} for the saved Damage Stats choices. For the registered All 5 Kestrel missile_time_graph, pass damage_stats_options.apply_projected_items.value as apply_projected. When ignore_target_resists.value is true, pass [0,0,0,0] as target_resistances. When false, pass the chosen target's resistance fractions in EM, thermal, kinetic and explosive order. Send {\"profile\":1,\"include_application_profile_options\":true} for Application Profile's independent choices. Use application_profile_options.ignore_target_resists.value to choose zero or the target's resistance fractions for application_profile. The supported Kestrel has no projected effects, so apply_projected_effects reports the saved switch only. Set include_drone_graph_options=true to read drone_graph_options. Pass mode.value, ignore_lock_range.value and ignore_drone_control_range.value together as drone_options for an Ishtar target_damage_graph. files.graphSettings identifies the saved file or its absence. Other fields cover HTML export and update notification. Values identify a persisted key or the Pyfa default. File hashes identify the snapshots. Set include_new_fit_defaults=true for the registered offline profile's new Caracal pilot and effective defaults, with pilot and settings revisions for save_fit mode create_new. The default HTML path uses the attached directory. Unsupported or corrupt settings and selected text over 4096 UTF-8 bytes return a typed issue."
    )]
    fn inspect_pyfa_preferences(
        &self,
        Parameters(request): Parameters<InspectPyfaPreferencesRequest>,
    ) -> Result<Json<PyfaPreferencesResponse>, Json<Issue>> {
        let (snapshot, application_profile_options) = self
            .preview
            .inspect_pyfa_preference_groups(
                InspectPyfaPreferences {
                    profile: request.profile,
                    include_general_controls: request.include_general_controls,
                    include_reopen_fits: request.include_reopen_fits,
                },
                PreferenceGroups {
                    network_access: request.include_network_access,
                    proxy_settings: request.include_proxy_settings,
                    esi_settings: request.include_esi_settings,
                    damage_stats: request.include_damage_stats_options,
                    drone_graph: request.include_drone_graph_options,
                    application_profile: request.include_application_profile_options,
                },
            )
            .map_err(Json)?;
        let new_fit_defaults = request
            .include_new_fit_defaults
            .then(|| self.preview.new_fit_defaults_for_mcp(&snapshot.preferences))
            .transpose()
            .map_err(Json)?;
        Ok(Json(PyfaPreferencesResponse {
            preferences: snapshot.preferences,
            network_access: snapshot.network_access,
            proxy_settings: snapshot.proxy_settings,
            esi_settings: snapshot.esi_settings,
            damage_stats_options: snapshot.damage_stats_options,
            drone_graph_options: snapshot.drone_graph_options,
            application_profile_options,
            new_fit_defaults,
        }))
    }

    #[tool(
        output_schema = object_output::<CaptureFitResponse>(),
        description = "Capture a committed saved fit and pilot from an attached profile into an immutable workspace revision. Supply profile and fit_id. Omit workspace to create one. Use pilots [\"captured\"] in evaluate_fits to use the saved pilot. For a saved Pacifier, set combat_profiles=true. Fit only one active Small Shield Booster I in medium slot 0. Use a local All 5 pilot, high security, Fit as the implant source with no fit implants, Uniform damage, no target, Strict Skill Levels on, global overrides and Factor Reload off. Read revision.pilot_security and compare shield_repair with evaluate_fits. For an ordinary Kestrel try {\"profile\":1,\"fit_id\":1}. On the four-Scourge capacitor example with default settings, check revision.source.capture.pilot_fallback after a Pyfa deletion. Its stored_character_id preserves null or a missing ID. pilot_id identifies the effective All 0. If the profile has one All 5 pilot, recapture after Pyfa startup to verify that assignment. This comparison is read-only. For a saved four-launcher Kestrel with Attribute Editor changes use {\"profile\":1,\"fit_id\":1,\"compare_attribute_overrides\":true}. Compare disabled and enabled resources, paper_dps and paper_volley_hp from the same committed snapshot. Use the saved default III pilot with Missile Launcher Operation IV or V, nullsec, character implants empty and Factor Reload off. Supported changes are CPU and power for Light Missile Launcher I, CPU for 1MN Afterburner I, power for 1MN Afterburner II and kinetic damage for Scourge Light Missile. Check fitted_count on each override. This reads no live switch, changes no setting and creates no revision. Inspect stored values with browse_market_items. Read revision.cargo in saved order, including duplicate and zero stacks of Scourge or Inferno Light Missiles (128 rows maximum). With cargo, use ordinary capture. For the qualified four-launcher Kestrel offline, rename_saved_fit, edit_saved_fit_notes and copy_saved_fit preserve the hold. Recapture after each edit. For save_fit, derive a child with loose missile edits, a change to launcher 0 from 210 to 211, or both. Set propulsion=true for the saved Kestrel with an active 1MN Afterburner I in medium slot 0 and online Improved Cloaking Device II in high slot 0. Save the selected named Alpha or Omega pilot in Pyfa, with high security, default combat profiles, Strict Skill Levels on, Factor Reload and global overrides off. The fit and character lists each admit one High-grade Crystal Alpha and one Rogue Navigation NN-603. revision.propulsion_context gives their saved row IDs, active states, the selected collection, and raw pilot details. Compare the revision with evaluate_fits and metrics.kind propulsion. The calculation covers direct unmet fitting skills. Capture rejects an unmet skill with additional unmet prerequisites. Capture again after committing a change in Pyfa. For the qualified saved Crystal Kestrel, set crystal_implants=true to capture both the fit-local and saved character implant lists and the selected source together. This also reopens the saved Crystal Kestrel copy and its qualified fit-source Omega Add result. For saved-set comparisons, commit the qualified four-launcher Kestrel with Fit implants selected and capture by fit_id. Fit-local and character implant lists may be empty. Use a custom All 5 pilot, high security, default combat profiles and Factor Reload off. Read fit-local rows in revision.implants and the selected source and character rows in revision.implant_context. With Factor Reload enabled, omit combat_profiles and use fitting metrics for a qualified Kestrel. With Factor Reload off, set combat_profiles to true to include saved incoming damage and target profiles. Use this option to read fitted ammunition on a saved Kestrel with an empty hold and one to three active Light Missile Launcher I in any high slots 0–3. Load Scourge Light Missile, Inferno Light Missile or leave them unloaded. Three Scourge launchers in slots 0–2 also support Heat and ammunition with active or overheated states. This option also reads fitting and magazines for a saved Caracal with zero to five Rocket Launcher I and only optional Mjolnir Rocket cargo, and saved Vexor fitting. For the high-security Caracal, omit metrics in evaluate_fits for fitted resources and paper damage or set metrics.kind to fitted_ammunition for magazines. These cases use Pyfa's built-in All 5, high security, fit implants, default combat profiles and global overrides off. For a saved rocket or bare Caracal with stock defaults, combat_profiles=true also admits built-in All 5 with empty character implants, effective nullsec, Uniform damage and no target. Use fitted_ammunition with the captured pilot to verify its high rack. With at least one launcher, omit metrics for fitted resources and paper damage. The Vexor supports up to one each of Damage Control I, 10MN Afterburner I and Dual 150mm Railgun I with optional Antimatter Charge M, one Hobgoblin I stack with up to five deployed, and carried Antimatter Charge M or Hobgoblin I. Capture includes physical module positions, loaded charges, fitted states and the committed drone deployment count. The revision includes committed notes up to 64 KiB. Check notes_issue if the saved text could not be included. Set inspect_restrictions=true with only profile and fit_id for a read-only view of an ordinary saved Kestrel, including when normal capture rejects its Pyfa restriction setting. The result identifies the committed fit, stored and effective ignore_restrictions flags, and local modules or explicit empty rows in saved position order. Each row gives the zero-based rack slot. This view creates no workspace or revision and does not provide a calculation. When the flag is true, restriction_issue explains the capture boundary. In Pyfa, re-enable fitting restrictions to remove illegal modules, then inspect or capture the resulting fit. Pyfa Undo can restore those rows and the flag. The separate enforce_rufa_limits option on derive_fit applies to audited Rufa limits for one request."
    )]
    async fn capture_fit(
        &self,
        Parameters(request): Parameters<CaptureFitRequest>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<CaptureFitResponse>, Json<Issue>> {
        if request.compare_attribute_overrides {
            if request.workspace.is_some()
                || request.inspect_restrictions
                || request.combat_profiles
                || request.crystal_implants
                || request.propulsion
            {
                return Err(Json(Issue::new(
                    "unsupported_capture_scope",
                    "compare_attribute_overrides",
                    "Compare with profile, fit_id and compare_attribute_overrides=true only. This action creates no revision.",
                    false,
                )));
            }
            return self
                .preview
                .compare_attribute_overrides(request.profile, request.fit_id, &context.ct)
                .await
                .map(|result| Json(CaptureFitResponse::AttributeOverrides(Box::new(result))))
                .map_err(Json);
        }
        if request.inspect_restrictions {
            if request.workspace.is_some()
                || request.combat_profiles
                || request.crystal_implants
                || request.propulsion
            {
                return Err(Json(Issue::new(
                    "unsupported_capture_scope",
                    "inspect_restrictions",
                    "Inspect with profile, fit_id and inspect_restrictions=true.",
                    false,
                )));
            }
            let preview = Arc::clone(&self.preview);
            return tokio::task::spawn_blocking(move || {
                preview.inspect_saved_fit_restrictions(request.profile, request.fit_id, &context.ct)
            })
            .await
            .map_err(|_| {
                Json(Issue::new(
                    "read_failed",
                    "profile",
                    "The fit reader stopped.",
                    true,
                ))
            })?
            .map(|result| Json(CaptureFitResponse::Restrictions(result)))
            .map_err(Json);
        }
        let captured = if request.propulsion {
            if request.crystal_implants || request.combat_profiles {
                return Err(Json(Issue::new(
                    "unsupported_capture_scope",
                    "propulsion",
                    "Capture the propulsion Kestrel with propulsion=true and the default combat profiles.",
                    false,
                )));
            }
            self.preview
                .capture_propulsion_fit(
                    request.profile,
                    request.fit_id,
                    request.workspace,
                    &context.ct,
                )
                .await
        } else {
            self.preview.capture_fit(CaptureFit {
                profile: request.profile,
                fit_id: request.fit_id,
                combat_profiles: request.combat_profiles,
                crystal_implants: request.crystal_implants,
                workspace: request.workspace,
            })
        };
        captured
            .map(|result| Json(CaptureFitResponse::Capture(Box::new(result))))
            .map_err(Json)
    }

    #[tool(
        input_schema = object_schema::<DeriveFit>(),
        description = r#"Create with {"operation":"create","title":"Example","ship_type_id":587}. Use zero-based slots. Install unloaded modules, then load a Rifter launcher with {"operation":"edit","workspace":1,"base":2,"edits":[{"edit":"set_charge","slot":"high","slot_index":2,"charge_type_id":2512}]}. Rifter has three highs and two launcher hardpoints. Kestrel supports heat edits on in-memory Light Missile Launcher I (499).
Register typed fits from describe_environment. Drone-only Dominix (645) supports 64 stacks and 256 drones of type Hobgoblin I or II (2454, 2456) or Warrior I or II (2486, 2488). Apply {"edit":"add_drone","type_id":2454,"quantity":1} for one stowed drone or omit quantity for a Market stack of five. Add fills the first stowed same-type stack that can take the entire addition within five, or appends a new stack. Use set_drone_quantity with stack_index and quantity to preserve the stowed count when resizing a partially active stack. Zero removes the stack and the same positive quantity leaves it unchanged. Use clone_drone_stack with stack_index to append a separate copy with its active count. Use {"edit":"remove_drone_stacks","stack_indices":[0,2]} to remove selected stacks, or include a positive quantity to subtract that many per stack, stowed units first. Indices are zero-based in revision.drones and each edit uses the order after preceding edits. Add, resize and clone reject increases that exceed the audited bay volume or active drone count by default. Set enforce_rufa_limits=false for one batch to accept the same changes with warnings. Compare parent and child with All 5 in evaluate_local_fits. Use split_drone_stack below the stack quantity. Use merge_drone_stacks with distinct same-type stacks and a nonempty source.
For a Dominix with Hobgoblin I at position 0, use {"edit":"set_drone_mutation","stack_index":0,"mutation":{"base_type_id":2454,"mutaplasmid_type_id":60461,"attribute_values":{"64":1.8}}}. Choose 60460, 60461, 60462, 60471 or 85675 through 85678 for a light drone mutaplasmid. Use absolute values for HP (9), velocity (37), optimal (54), damage multiplier (64), falloff (158), tracking (160), shield (263) and armor (265). Omit individual values to keep the base or current roll. Out-of-range values return mutation_clamp with attribute_id, requested and applied. Conversion and mutation:null (Revert) move the entire stack to the end with its active count. Use result_index to edit its roll in place with the same base and mutaplasmid. Type 60478 requires a mutation on register or add_drone. A pasted or added roll is a separate stowed stack. Pyfa clipboard quantities can be zero. Resize or remove empty rows before calculating. Copy one with export_fit and paste its text in edits.bay_text. For set_drone_active_quantity, increasing the deployed total above five requires enforce_rufa_limits=false. Merging mutated stacks uses the target roll for all units and warns when it replaces a different roll.
For Random stats on the converted stack use {"edit":"randomize_drone_mutation","stack_index":2}. Read changes[0].attribute_ranges and after.mutation.attribute_values for the limits and committed values. Reuse changes[0].draws in the same edit for a repeatable comparison. For Reset defaults use {"edit":"reset_drone_mutation","stack_index":2}. Both keep the stack in place and retain its mutaplasmid. To discard changes, select the parent revision.
For Dominix drone Variations use {"edit":"set_drone_variation","stack_indices":[0,1,2],"type_id":2456}. Select distinct stack indices with the clicked stack first. Only that family changes. Each replacement keeps its count and deployment and appends separately, highest original position first. Check replacements for stack_index and result_index, other_family_indices for skipped stacks and already_selected_indices for stacks already using the chosen type. An unchanged selection keeps its revision.
On the same charged capacitor Kestrel as incoming_ecm, use {"edit":"set_projected_drones","type_id":23707,"active_drones":5,"range_m":7500} to add or replace one stack of one to five active ECM drones. Omit range_m for unset. Use {"edit":"set_projected_drone_variation","type_id":23705} to switch to Vespa EC-600. The other choices are Hornet EC-300 (23707) and Wasp EC-900 (23473). A type change clears the range. Use {"edit":"remove_projected_drones"} to clear the stack.
For a projected squadron use {"edit":"add_projected_fighter","type_id":40345}. Read projected_fighters in collection order. Set {"edit":"set_projected_fighter_quantity","stack_index":0,"quantity":2} or use zero to remove it. Select one or more positions with {"edit":"toggle_projected_fighter_ability","stack_indices":[0],"effect_id":6437}. Use set_projected_fighter_active to disable or enable without losing ability selections. Set range_m with set_projected_fighter_range. Use set_projected_fighter_variation to change type. Check replacements for the new positions and set distances again. Keep up to eight squadrons, with or without a drone stack. Compare the children using revision_incoming_ecm. Clear both collections before local edits, export or saving.
To edit projected targeting modules, import describe_environment.capacitor.example_eft or register the same charged Kestrel. Apply {"edit":"add_projected_module","type_id":1969} to append an active Remote Sensor Dampener II with no script or set distance. Target Painter II is 19806. Add up to three rows, including duplicates. For set_projected_module_charge, set_projected_module_state, set_projected_module_range and remove_projected_module use module_index from revision.projected_modules. Indices start at zero in insertion order and shift after removal. Set charge_type_id to 29015 or 29013 for a dampener, or null to clear it. Set state to active or offline and range_m to 10000 or null for the stock unset distance. Add accepts the same fields in one edit. Compare with metrics.kind revision_incoming_targeting and pilots ["all_5"]. Keep an unprojected parent for ordinary fitting evaluations and exports.
For projected Variations, read variation_type_ids with inspect_catalog_item on a dampener (1969) or painter (19806). For example, after adding a dampener, use {"edit":"set_projected_module_variation","module_indices":[0],"type_id":1968}. List distinct module indices with the clicked module first. Only its family changes. To match Alt or Ctrl, set all_similar to true with one clicked index. This selects modules with the same effects in that family. Pyfa appends replacements in descending original position, keeping scripts and state and clearing range. Use replacements[].before.module_index and after.module_index to follow each move. Check other_family_indices and already_selected_indices for unchanged rows. If nothing changes, keep the same revision.
To compare a directly projected Heavy Mutadaptive Remote Armor Repairer I on the charged capacitor Kestrel, import describe_environment.capacitor.example_eft or register the same fit. Add {"edit":"add_projected_module","type_id":49770,"range_m":7500}, then use {"edit":"set_projected_module_spool_cycles","module_index":0,"cycles":2}. Select 0 through 15 cycles or null to reset. An explicit choice stays fixed when the comparison default changes. Read spool in revision.projected_modules. Use the same state, range and removal edits as for targeting modules. Keep repairers on a separate revision, up to three. Use null for an unset range_m or give a nonnegative whole number of meters. Check the cutoff at 10500 and 10501 m.
For rack Heat, import a Kestrel with three Light Missile Launcher I, each loaded with Scourge Light Missile, and no other equipment. Use set_state with slot high and state overheated for slots 0 and 1 or slots 0 and 2. Branch both edits from the active parent and compare all three revisions in evaluate_fits with All 5 and metrics.kind rack_heat.
For fitted ammunition on an imported Kestrel EFT, use set_charge with charge_type_id 210 or 211 on its launchers. Create ship_type_id 621 for a Caracal, install Rocket Launcher I (10629) in any high slots 0 through 4 and use set_charge to load Mjolnir Rocket (2512). Use unload_charge to clear a launcher. Compare parent and child revisions with evaluate_fits and metrics.kind fitted_ammunition. On a saved Kestrel, use set_charge, unload_charge, move_module or remove_module and compare the resulting rack with the original using pilots ["captured"]. On saved or live Caracal captures use pilots ["captured"] and set_charge, unload_charge, set_state, or move_module for physical high slots. The child stays in the workspace and retains its captured context.
For fitted launcher Variations on a Kestrel EFT, look up the clicked module and selected modules with inspect_catalog_item. Use the clicked module's variation_type_ids to identify members of its family. For each selected light launcher in that family, use {"edit":"set_module_variation","slot":"high","slot_index":0,"type_id":8089} with its physical position. Choose Light Missile Launcher I (499) or Arbalest Compact Light Missile Launcher (8089). The edit keeps the loaded or empty magazine and state in that position. Selecting the current type keeps the revision when all edits select current types. A batch that leaves an Arbalest fitted must end with a qualified layout. With cargo it uses three light launchers in high slots 0–2 and carries loose Scourge, Inferno or spares of those launchers. Compare parent and child with evaluate_local_fits at All 5 and evaluate_fits fitted_ammunition. For fitting metrics without a workspace, supply the equivalent inline fit to evaluate_local_fits. Typed registration and EFT interchange with a fitted Arbalest are outside this workflow.
For Kestrel rack and hold swaps, start from the imported EFT with three light launchers in high slots 0–2. Read the incoming type's quantity in revision.cargo and the outgoing type in the selected physical slot. To fit an Arbalest (8089) from a stack of two and stow the Light Missile Launcher I (499) from high slot 1, submit {"operation":"edit","workspace":1,"base":2,"edits":[{"edit":"set_cargo_quantity","type_id":8089,"quantity":1},{"edit":"add_cargo","type_id":499,"quantity":1},{"edit":"set_module_variation","slot":"high","slot_index":1,"type_id":8089}]}. Use quantity 0 when consuming the final spare. For a copy from the hold, omit the quantity edit. The two launcher types use the same Scourge and Inferno magazine size. Retain the parent and compare both revisions using All 5, evaluate_local_fits for resources and damage, and evaluate_fits with fitted_ammunition for physical magazines. Keep only loose Scourge, Inferno and spares of these two types in the exchange fit.
An ordinary in-memory Kestrel can carry 1MN Afterburner I (439) using add_cargo. Moving a fitted Light Missile Launcher I onto a singleton Afterburner stack stows the launcher and its fitted magazine. Read the magazine from the cargo-bearing EFT parent with evaluate_fits and fitted_ammunition. To reproduce the pinned ordered hold, set the Afterburner quantity to 0 and add one Afterburner to append it. Then add one launcher and any fitted charges to cargo and remove the module from its physical slot in the same edit batch. Use All 5 to compare both revisions with fitted_ammunition for physical magazines and evaluate_local_fits for resources and damage.
For the Rifter shield extenders in describe_environment.local_fitting, install in an empty medium slot or import an existing XML file. Use the listed fit shapes when constructing an extender fit or importing a Rifter with a Large Shield Extender I. To online an offline extender use {"operation":"edit","workspace":1,"base":2,"edits":[{"edit":"set_state","slot":"med","slot_index":0,"state":"online"}]}. Onlining that introduces or worsens a powergrid overage rejects the batch by default. Set enforce_rufa_limits to false for one batch to publish the same state with a warning. Offline or remove an extender to repair the overage.
For Zarmazd Spoolup Cycles, register {"operation":"register","title":"Remote Reps","fit":{"ship_type_id":49713,"modules":[{"type_id":49770}]}}. Use set_module_spool_cycles on high slot 0 with 0 through 15 cycles, or null for Reset. Compare the new revision with its parent using evaluate_local_fits and outgoing_repairs.
For Vedmak Spoolup Cycles, register {"operation":"register","title":"Vedmak spool","fit":{"ship_type_id":47270,"modules":[{"type_id":47273,"charge_type_id":47886,"slot_index":0,"state":"active"}]}}.
Set the cycles with {"operation":"edit","workspace":1,"base":1,"edits":[{"edit":"set_module_spool_cycles","slot":"high","slot_index":0,"cycles":2}]}.
Reset with {"operation":"edit","workspace":1,"base":2,"edits":[{"edit":"set_module_spool_cycles","slot":"high","slot_index":0,"cycles":null}]}. Use returned workspace and revision IDs. The edit accepts 0 through 31 whole cycles, including between Pyfa's menu steps. The revision's high slot 0 shows spool only when an override is stored. Choosing a cycle equal to the fit-wide default still stores the explicit selection. A batch that only repeats stored spool choices or resets an already unset override returns the base revision. Compare with evaluate_local_fits at All 5.
For the Thanatos fit in describe_environment.local_fitting, register {"operation":"register","title":"Firbolgs","fit":{"ship_type_id":23911,"modules":[],"fighters":[{"type_id":23059,"quantity":3,"active":false}]}}. Launch with {"operation":"edit","workspace":1,"base":1,"edits":[{"edit":"set_fighter_active","stack_index":0,"active":true}]}. Use false to stow. Disable missiles with {"operation":"edit","workspace":1,"base":2,"edits":[{"edit":"set_fighter_ability","stack_index":0,"effect_id":6431,"active":false}]}. Use effect_id 6441 and active true to enable Microwarpdrive. A stowed squadron keeps its selection and applies it on launch. Resize with {"operation":"edit","workspace":1,"base":3,"edits":[{"edit":"set_fighter_quantity","stack_index":0,"quantity":6}]}. Zero removes the squadron and shifts later indices. Requests above six use six and return a warning. Same-size assignments publish a child with the same effective state. Register an empty fighter bay by omitting fighters or sending []. Add to an empty revision with {"operation":"edit","workspace":1,"base":1,"edits":[{"edit":"add_fighter","type_id":23059}]}. Each add appends six fighters of the chosen Firbolg type with both attacks enabled, up to four rows. The new row stays stowed when all three light slots are occupied. Launching a fourth squadron requires enforce_rufa_limits=false and returns a warning. Compare revisions in evaluate_local_fits with All 5.
For Firbolg Variations, choose a type from inspect_catalog_item.variation_type_ids. On the typed Thanatos with missiles disabled above, try {"operation":"edit","workspace":1,"base":3,"edits":[{"edit":"set_fighter_variation","stack_indices":[0],"type_id":40558}]}. Use Firbolg I (23059), Firbolg II (40558) or Federation Navy Firbolg (83583). List distinct positions in revision.fighters. With one clicked index, set all_similar to true to include every Firbolg as with Alt or Ctrl. Changed squadrons move to the end, highest original position first. Quantity, deployment and ability selections stay with the squadron. Follow replacements from stack_index to result_index. Already matching rows stay in place relative to other unchanged rows and appear in already_selected_indices. An unchanged selection keeps the revision.
For Helios deployment, see describe_environment.local_fitting. Apply {"edit":"set_drone_active_quantity","stack_index":0,"active_quantity":1}. Set zero to stow. An ordered edit batch either publishes one child or fails. enforce_rufa_limits defaults to true and rejects increases above available bandwidth using All 5. Set it to false on one batch to publish a warned child. Pyfa restrictions still apply. Compare with evaluate_local_fits.
For Helios travel, register the typed fit with explicit module states and use {"edit":"set_state","slot":"high","slot_index":1,"state":"active"} to activate a fitted nullifier in high slot 1. Use offline, online or active for each installed travel module. Compare the child and parent with All 5 in evaluate_local_fits.
For a Kestrel mutator comparison, create the hull or register the qualified scrambler rack. Install Warp Scrambler II (448) in a medium slot, then use {"edit":"set_module_mutation","slot":"med","slot_index":0,"mutation":{"base_type_id":448,"mutaplasmid_type_id":47730,"attribute_values":{"54":10600}}}. An empty attribute_values map resets the Abyssal roll. Use mutation=null to revert the slot to Warp Scrambler II. Out-of-range rolls clip to the nearest endpoint. Read warnings on edited or registered revisions for the requested and applied meters under mutation_clamp. Compare parent and child in evaluate_local_fits with All 5 and metrics=warp_scramblers.
To paste Pyfa Copy Module to Clipboard text onto a created or registered Kestrel, use {"operation":"edit","workspace":1,"base":1,"edits":{"fitted_module_text":"Warp Scrambler II\n  Unstable Warp Scrambler Mutaplasmid\n  capacitorNeed 6.0, cpu 36.0, maxRange 10600.0"}}. Start with a bare hull or one ordinary Warp Scrambler II and no other equipment. The child gains an active Abyssal Warp Scrambler in the first free physical medium slot. Omit rolls for defaults. The last successfully parsed value for each attribute takes precedence. Finite range rolls use their pasted precision and clip at 7200 and 10800 m. CPU and capacitor rolls require their base values. Check warnings for skipped pairs, extra lines and clipping. Use up to 4,096 UTF-8 bytes, 32 lines and 16 attribute pairs. Read the child revision with All 5 and metrics=warp_scramblers in evaluate_local_fits.
To import one linked mutation, use edits.dynamic_item on the same Kestrel or a registered drone-only Dominix. Use {"dynamic_item":{"source":"provided","link":"<url=showinfo:47732//12345>Abyssal Warp Scrambler</url>","type_id":47732,"item_id":12345,"response":{"source_type_id":448,"mutator_type_id":47730,"dogma_attributes":[{"attribute_id":54,"value":10600}]}}} as edits to replay an ESI response offline. To look up the first item in a link, use {"dynamic_item":{"source":"eve","link":"<url=showinfo:60478//123>Light Mutated Drone</url>"}} with the actual link. This sends only its numeric IDs in a direct public EVE Tranquility request. No EVE sign-in or Pyfa profile is used. Lookup requires direct access without a proxy. Use up to 4096 UTF-8 bytes and 32 lines for the link and 1 to 512 dogma attributes. Read dynamic_item for the selected IDs and source. Check warnings for skipped or repeated attributes and clipped rolls. A linked drone adds one stowed stack. Ordinary text paste stays offline.
For the archived Tengu subsystem fit in describe_environment.local_fitting, import its EFT text. To replace the existing defensive subsystem, use {"edit":"install_module","slot":"subsystem","slot_index":0,"type_id":45590}. Use remove_module at the fitted offensive subsystem's physical position to remove it. Both edits publish a child, leaving the original available for comparison in evaluate_local_fits.
For the charged Tengu use {"operation":"import","inputs":["[Tengu, Subsystems]\nTengu Core - Electronic Efficiency Gate\nTengu Defensive - Supplemental Screening\nTengu Offensive - Accelerated Ejection Bay\nTengu Propulsion - Fuel Catalyst\nHeavy Missile Launcher II, Scourge Heavy Missile"]}. Install Covert Reconfiguration (45589) over the fitted Defensive subsystem at position 1. Compare both revisions at All 5 to see the changed rack capacities and subsystem_attributes. The launcher and its loaded charge remain fitted.
Import describe_environment.capacitor.example_eft or register its schedule_fits Merlin with 125mm Railgun I and Iron Charge S. Add {"edit":"add_booster","type_id":9950} for Standard Blue Pill. Add replaces a different slot 1 booster with a clean active one. Read variation_type_ids with inspect_catalog_item. Use {"edit":"set_booster_variation","main_type_id":9950,"type_id":10155} to keep activation and shared side effects. Use the new fitted type ID for later edits. Select {"edit":"set_booster_side_effect","type_id":10155,"effect_id":2739,"active":true} for the Improved turret optimal range penalty. Standard (9950), Improved (10155) and Strong (10156) also offer 2737 for shield capacity, 2745 for capacitor capacity and 2749 for missile explosion velocity. Synth (28670), Nugoehuvi Synth (32248) and AIR Overclocker III (63821) clear the selections. AIR has no Variations menu. Use set_booster_active with type_id and active to toggle the fitted booster, or remove_booster with type_id to remove it.
On a registered typed Crystal Kestrel with one Small Shield Booster I, edit fit-local implants with {"operation":"edit","workspace":1,"base":1,"edits":[{"edit":"add_implant","type_id":20161}]}. Use browse_builtin_implant_sets to get ordered High-, Mid- or Low-grade Crystal type IDs for a single add_implant batch. Adding a new Crystal enables it and replaces any other implant in its slot. Adding an already fitted type preserves its active state. Use remove_implants with type_ids. Use toggle_implant_states with main_type_id and type_ids to set the clicked and selected implants to the inverse of the clicked implant's current state. The clicked implant is included even when omitted from the selection. Select up to six distinct fitted types. For Variations, read the clicked implant’s variation_type_ids with inspect_catalog_item and use {"edit":"set_implant_variation","main_type_id":20161,"type_id":33928}. Only the clicked Crystal changes grade. It keeps its active state and moves to the end of the list. Selecting the current type keeps its position. Saved captures accept only High-grade additions and supported saved sets. An unchanged implant-only batch returns the parent. Evaluate the parent or child with metrics=shield_repair to compare repair.
For supported implant or booster pane text, resolve names and category/group with inspect_catalog_item, report unresolved or other-pane lines, then apply the corresponding add_implant or add_booster edits. Keep the parent for restoration. To compose selected or all pane text, look up names and slots, sort by slot and join names with line feeds without a trailing newline, including selected disabled rows. Two distinct newly pasted items competing for one slot are outside the qualified scope.
Apply a committed High-grade Crystal set to a qualified Kestrel using {"edit":"apply_saved_implant_set","profile":1,"set_id":1}. Get the set ID from browse_saved_implant_sets. Capture a committed Kestrel by fit_id with crystal_implants=true after selecting Fit implants in Pyfa. Compare its parent and child in evaluate_fits with pilots ["captured"] and metrics.kind shield_repair. For the registered example Kestrel with one Small Shield Booster I, compare in evaluate_local_fits with All 5 and metrics=shield_repair. New implants enter active, including those disabled in the saved set. An exact fitted implant keeps its state. A different implant in the same slot is replaced. A batch containing only unchanged set applications returns the existing revision. The edit only affects the workspace.
Text imports preserve input order. EFT accepts exact names from en, fr, ja, ko, ru and zh in the same fit without a language selector. For ambiguous names, verify the type ID and use its English name. Auto detects EFT, DNA or fitting links, XML and offline ESI. The EFT line and byte limits in describe_environment.limits also apply to EFT Config text. For EFT use {"operation":"import","inputs":["[Kestrel, Test]\n\nScourge Light Missile x100\n"]}. EFT aggregates Name xN ammo and collapses gaps in mixed sections.
For a rocket Caracal try {"operation":"import","inputs":["[Caracal, Test]\nRocket Launcher I, Mjolnir Rocket\n","621:10629;1:2512;37::"]}. EFT keeps charges, gaps in a high-slot section and offline states. DNA, fitting links and offline ESI import active unloaded launchers. DNA and links carry rockets as cargo. Caracal ESI keeps its description as notes and each numeric flag 5 stack separately. Compare racks and cargo. For damage use evaluate_local_fits with {"candidates":[{"workspace":1,"revision":1,"pilot":{"default_skill_level":5,"skill_levels":{}}}]}. For magazines use evaluate_fits with pilots ["all_5"] and metrics.kind fitted_ammunition.
Kestrel EFT reports unknown or incompatible charges, full racks, wrong-size rigs and hull-restricted equipment as omissions. Use Small Core Defense Field Extender I (31788) in a Kestrel EFT and evaluate the revision with evaluate_local_fits and All 5. Compatible equipment outside scope rejects the input. For over-width racks and first-load propulsion adjustments, eft_rack_observations shows both Pyfa states. Use revision.racks to edit.
For Drake EFT use {"operation":"import","inputs":["[Drake, Test]\n\nAdaptive Invulnerability Shield Hardener II\n\nHeavy Missile Launcher II, Scourge Fury Heavy Missile\n"]}. EFT resolves names with one Pyfa alias lookup and reports hardpoint omissions. Compare with evaluate_local_fits at All 0 or All 5 and export with format eft.
For Vulture EFT use {"operation":"import","inputs":["[Vulture, Test]\n\nHeavy Missile Launcher I, Scourge Heavy Missile\n"]}. Review missing legacy equipment in issues and preserve the remaining slot positions with EFT export.
For Magnate EFT use {"operation":"import","inputs":["[Magnate, Test]\n\nWarp Core Stabilizer I\nWarp Core Stabilizer II\nNanofiber Internal Structure II\n"]}. Only the first fitted stabilizer survives, even if offline. Compare with evaluate_local_fits at All 0 or All 5.
For Tempest EFT use {"operation":"import","inputs":["[Tempest, Test]\n\nLarge Armor Repairer II\n\n1400mm Howitzer Artillery II, EMP L\n"]}. Powergrid overages remain comparable. Offline equipment on a child to repair them. Changing qualified offline equipment to online or active checks the All 5 limit.

For Reactive Armor Hardener comparisons, register the Rupture in describe_environment.local_fitting. Set its state with set_state. Select its adaptation with {"edit":"set_reactive_armor_pattern","slot":"low","slot_index":0,"pattern":"do_not_adapt"}. Use fit_pattern to clear the override, or select kinetic or uniform. Compare the parent and child with evaluate_local_fits using All 5 and per-candidate incoming_damage_weights.
For Vexor EFT use {"operation":"import","inputs":["[Vexor, Test]\n\nDamage Control I /offline\n\n10MN Afterburner I /offline\n\nDual 150mm Railgun I, Antimatter Charge M /offline\n\nHobgoblin I x3\nHobgoblin I x2\n\nAntimatter Charge M x200\n"]}. The bay stack merges and starts stowed. Use set_drone_active_quantity to deploy up to five or stow at zero. Set the railgun state to active to use its loaded charge. Compare with evaluate_local_fits at All 0 or All 5 and export with format eft.
For a committed capture of that archived Vexor with the built-in All 5 pilot, use {"edit":"set_drone_active_quantity","stack_index":0,"active_quantity":5} to deploy its five drones or zero to stow them. The workspace child keeps the captured pilot and settings for evaluate_fits with pilots ["captured"]. Use save_fit create to write a changed deployment as a named copy in the registered offline profile.
Register an All 5 Bifrost (37480) with one Micro Jump Field Generator (37479) in medium slot zero, or an Orca (28606) with one Large Industrial Core I (58945) in high slot zero. Register the bare hull and use install_module to install its qualified module. When a typed fit omits state, both modules default to active. An install starts the generator online and the core active. Apply {"edit":"set_state","slot":"med","slot_index":0,"state":"active"} for the generator. For the core use slot high. Registering either module on a Kestrel preserves its supplied state for comparison. Both fitting-limit modes refuse installation on that hull. Use evaluate_local_fits with metrics=activation and per-candidate system_security. A highsec activation restriction appears in the comparison and preserves the fitted state.
To compare the qualified Golem's Bastion states, register separate typed fits with Bastion Module I online and active, then use evaluate_local_fits. See describe_environment.local_fitting for the loadout.
Register {"operation":"register","title":"Astrahus targeting","fit":{"ship_type_id":35832,"modules":[{"type_id":37234}]}}. Apply {"edit":"set_system_security","system_security":"hisec"} to make a child with a different security setting. Use hisec, lowsec, nullsec or wspace, or use null to restore unset. Selecting nullsec on an unset revision keeps the existing revision because nullsec is already effective. Compare the parent and child with evaluate_local_fits and metrics=targeting.
For the Pacifier, register {"operation":"register","title":"Pilot security","fit":{"ship_type_id":44993,"modules":[{"type_id":399}]}}. Use {"edit":"set_pilot_security","value":2} or set value to null for character inheritance. Values range from -10 to 5. Check revision.pilot_security.override and compare child with parent using evaluate_local_fits and shield_repair. On a saved Pacifier, use the same edit, then compare with evaluate_fits, captured and shield_repair. The edit is workspace-only.
For ordinary in-memory Kestrel cargo, import the EFT or create hull 602, install the launchers and set their charges. Resolve the selected item with inspect_catalog_item. Use {"edit":"add_cargo","type_id":210,"quantity":1} for the Market's one-unit add. Its bulk action uses 1000 for ordinary light missiles and 8 for Core Scanner Probe I (30013). The Market offers Fill for those missiles and the probe. The Cargo list also offers Fill for a carried Light Missile Launcher I (499). Read metrics.resources.cargo_m3 as [used, capacity] from evaluate_local_fits on the parent and use an equivalent inline fit with exactly one carried unit to find its volume. Add floor((capacity - used) / unit volume) if positive. Cargo edits preserve the physical rack and its loaded charges. Keep the parent for restoration.
For Cargo Variations in a workspace, inspect the clicked and selected carried types with inspect_catalog_item. Use variation_type_ids to identify stacks in the same family. For each highlighted Cargo row in that family whose type differs from the chosen variation, use set_cargo_quantity with quantity 0, then add_cargo with the new type and the old quantity. Apply the pairs in displayed Cargo row order, which sorts the qualified rows in each family by item name. For Scourge Light Missile (210) x3 to Caldari Navy Scourge Light Missile (27361), use edits [{"edit":"set_cargo_quantity","type_id":210,"quantity":0},{"edit":"add_cargo","type_id":27361,"quantity":3}]. An existing target gains the transferred quantity and keeps its place among the survivors. A new target appends. Report selected stacks in other families as unchanged. The Kestrel's additional carried types are Caldari Navy and Guristas Scourge Light Missile (27361, 27353) and Arbalest Compact Light Missile Launcher (8089). The Caracal can also carry Caldari Navy Mjolnir Rocket (27321). Retain the parent to compare the original cargo, damage and magazines. Other catalog choices may return unsupported_cargo.
For cargo text on an existing fit use {"operation":"edit","workspace":1,"base":1,"edits":{"cargo_text":"Scourge Light Missile x2\nInferno Light Missile x0"}}. Repeated types merge in first-occurrence order. The response lists omitted unrecognized rows. Known items outside the fit's qualified cargo scope reject the edit.
For bay text, register a bare or drone-only Dominix (645) or qualified Thanatos (23911), then edit with {"workspace":1,"base":1,"operation":"edit","edits":{"bay_text":"Hobgoblin I x2\nWarrior II x1"}}. Each recognized line appends a separate stowed row, including repeats. A Dominix supports Hobgoblin or Warrior (I or II) in up to 64 stacks with up to 256 drones total. A Thanatos supports four Firbolg I, Firbolg II or Federation Navy Firbolg squadrons. Zero-quantity drone rows are retained. Firbolg quantities above six become six, and a zero-quantity Firbolg row rejects the paste. The response lists omitted unrecognized rows. Supply at most 64 lines and 4,096 UTF-8 bytes. A Dominix paste that introduces or increases a bay volume overage rejects by default. Set enforce_rufa_limits to false on that batch to retain the paste with a volume warning.
For EFT Config use {"operation":"import","format":"eft_cfg","inputs":["[Patrol]\nLight Missile Launcher I,Scourge Light Missile\nCargohold=Inferno Light Missile,0\n"]}. It keeps ordered Cargohold stacks. To preserve an observed active Helios with its bandwidth diagnostic, use {"operation":"import","format":"eft_cfg","ship_type_id":11172,"inputs":["[Observed]\nWarp Core Stabilizer I\nDrones_Active=Hobgoblin I,1\n"]}. Import reports overage or unavailable calculation in fitting_diagnostics beside the revision. Deactivate on a child to repair it. Use import_fit_files to retain XML and Config notes and Config sections.
For DNA use {"operation":"import","format":"dna","inputs":["602:499;4:210;100::"]}. Known charges become cargo. Overfull racks and duplicate non-launchers fail.
Alternate DNA uses the same equipment rules. For example, DNA:602:499*4:210 imports four launchers and one round of ammunition. The first content line supplies the DNA payload.
For XML use {"operation":"import","format":"xml","inputs":["<?xml version=\"1.0\"?><fittings><fitting name=\"Example\"><description/><shipType value=\"Kestrel\"/></fitting></fittings>"]}.
For ESI use {"operation":"import","format":"esi","inputs":["{\"name\":\"Example\",\"ship_type_id\":602,\"description\":\"Spare launchers\",\"items\":[{\"flag\":\"HiSlot0\",\"quantity\":1,\"type_id\":499},{\"flag\":\"Cargo\",\"quantity\":7,\"type_id\":499}]}"]}. Use one fit per input. Text XML requires an empty description. ESI keeps nonempty descriptions in revision.notes through edits and forks. Serialize one supported fitting from read_esi_character data as an input string. ESI sorts flags stably and compacts fitted modules into their actual racks. Each fitted row places one module. Named fitted flags are HiSlot0–7, MedSlot0–7 and LoSlot0–7. Cargo and numeric flag 5 keep ordinary Kestrel equipment and supported ammunition. Named Cargo issues esi_named_cargo_preserved because the pinned Pyfa release can omit the ammunition or fit spare equipment from these rows.
For Vexor ESI use {"operation":"import","format":"esi","inputs":["{\"name\":\"Example\",\"ship_type_id\":626,\"description\":\"\",\"items\":[{\"flag\":\"HiSlot0\",\"quantity\":1,\"type_id\":567},{\"flag\":\"DroneBay\",\"quantity\":5,\"type_id\":2454},{\"flag\":\"Cargo\",\"quantity\":200,\"type_id\":230}]}"]}. Vexor admits fitted Damage Control I, 10MN Afterburner I and Dual 150mm Railgun I, with Antimatter Charge M or spare Hobgoblin I in Cargo. The imported railgun is unloaded. DroneBay and numeric flag 87 retain stowed Hobgoblin I. Named DroneBay issues esi_named_drone_bay_preserved because the pinned Pyfa release drops those drones. Cargo and bay stacks keep order, duplicates and zero quantities within unsigned 32-bit amounts. Compare the fitted Vexor with one positive bay stack through evaluate_local_fits at All 0 or All 5. Use set_drone_active_quantity to deploy up to five. Vexor fighter flags reject the input.
For Thanatos ESI use {"operation":"import","format":"esi","inputs":["{\"name\":\"Example\",\"description\":\"Deck A\",\"ship_type_id\":23911,\"items\":[{\"flag\":\"FighterBay\",\"quantity\":3,\"type_id\":40558},{\"flag\":\"Cargo\",\"quantity\":2,\"type_id\":83583},{\"flag\":\"LoSlot5\",\"quantity\":1,\"type_id\":4405}]}"]}. FighterBay (158) and Cargo (5) keep Firbolg I (23059), Firbolg II (40558) and Federation Navy Firbolg (83583) in separate, ordered stacks. The description appears in notes when nonempty. One Drone Damage Amplifier II (4405) in LoSlot0–5 (11–16) fits online in the first low slot. Each squadron starts active with both attacks. Rufa preserves supplied counts. Named holds dropped by the pinned Pyfa release report esi_named_fighter_bay_preserved or esi_named_cargo_preserved. Numeric 158 reports esi_fighter_quantity_preserved when Pyfa would replace a count with six. Use one flag format throughout. Compare up to four squadrons of one to six fighters with evaluate_local_fits using the returned workspace and revision and pilot {"default_skill_level":5,"skill_levels":{}}. Use edits=[{"edit":"set_fighter_active","stack_index":0,"active":false}] to stow on a child. See describe_environment.limits for XML and ESI sizes.
For a typed bare Confessor (34317), use edits=[{"edit":"set_tactical_mode","mode_type_id":34321}]. Choose Defense (34319), Sharpshooter (34321) or Propulsion (34323). Omitting mode_type_id when registering uses Defense. Reuse the parent revision to restore its stance."#
    )]
    async fn derive_fit(
        &self,
        Parameters(request): Parameters<DeriveFit>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<DeriveResult>, Json<Issue>> {
        let result = self
            .preview
            .derive_with_lookup(request, &context.ct, |key| self.dynamic_items.lookup(key))
            .await;
        result.map(Json).map_err(Json)
    }

    #[tool(
        description = "Import up to 32 in-memory revisions from 1 to 8 absolute local paths in order. On Linux and macOS use single-link fitting files. Pyfa database and journal filenames are reserved. For Pyfa's multi-fit XML view, sort imported rows by English ship name (inspect_catalog_item with revision.ship_type_id), then revision.title. Keep each row's input and issues. Use workspace and revision.id to select a fit, never the display position. Files can use up to 64 KiB of UTF-8 with optional BOM or BOM-marked UTF-16. XML declaration takes priority over filename. Bracketed headings indicate EFT Config, with the hull from the filename before its first dot regardless of extension. Kestrel and Helios Config preserve sections and notes using Pyfa's first-occurrence slicing for repeated headings. Helios Config retains active drones and reports fitting_diagnostics. Also supports Kestrel and rocket Caracal DNA and fitting links. ESI JSON keeps nonempty descriptions in revision.notes, including Kestrel and Vexor. Caracal keeps Mjolnir Rocket cargo. Thanatos keeps the fitted amplifier. Vexor DroneBay and Thanatos FighterBay preserve the supplied quantities. ESI uses the same limits, flags and correction warnings as derive_fit. XML supports ordinary Kestrel (602), Rifter (587) and Caracal (621) fits with notes and up to 128 ordered published cargo stacks. Drones and fighters go to the bay regardless of flag. Rifter and Caracal admit Hobgoblin I stacks. Full racks, unavailable hardpoints, duplicate Damage Control I and unresolved or unpublished XML hardware produce omissions. XML uses Pyfa's note tag replacement. XML and Config resolve pinned aliases. Known out-of-scope hardware rejects its fit. Unreadable, unrecognized or malformed XML or JSON files abort before publication. Progress reports parsed files. Cancellation before publication leaves the workspace untouched."
    )]
    async fn import_fit_files(
        &self,
        Parameters(request): Parameters<ImportFitFiles>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<FitFilesImport>, Json<Issue>> {
        let progress_token = context.meta.get_progress_token();
        self.preview
            .import_fit_files(request, &context.ct, |completed, total| {
                let progress_token = progress_token.clone();
                let peer = context.peer.clone();
                async move {
                    if let Some(token) = progress_token {
                        let _ = peer
                            .notify_progress(
                                ProgressNotificationParam::new(token, completed as f64)
                                    .with_total(total as f64)
                                    .with_message("Fitting files parsed"),
                            )
                            .await;
                    }
                }
            })
            .await
            .map(Json)
            .map_err(Json)
    }

    #[tool(
        description = "Back up a committed attached Pyfa profile's fit collection as a new EVE XML file. Supply profile and an absolute local path. Append .xml when the filename has no dot. Supports up to 32 Kestrels, Rifters and Caracals. The fitted module scope includes Light Missile Launcher I, Rocket Launcher I, Small Shield Booster I, 1MN Afterburner I, Small Shield Extender I, Cap Recharger I, Damage Control I and Ballistic Control System I. Hobgoblin I stacks and published cargo follow the XML file import rules. Any out-of-scope fit prevents publication. Pyfa XML preserves titles and notes within its 400-character limit. The file omits module states and slot gaps, active drone counts, fitting overrides, projected equipment, profile settings, pilots and fit relationships. Restoring uses default fitting restrictions and can omit exported modules, such as a third launcher on a Rifter. Fitted charges and carried items become exact consolidated cargo rows. Inspect import_fit_files warnings for omissions and the returned drone stacks for bay assignments. Per-type totals above the u32 import limit prevent backup publication. Returns fit IDs in file order, path, byte count and SHA-256. Cancellation before publication leaves no new file. An existing destination produces an error. Use import_fit_files to inspect this backup or Pyfa File Open to save a restored collection."
    )]
    async fn backup_saved_fits(
        &self,
        Parameters(request): Parameters<BackupSavedFits>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<SavedFitsBackup>, Json<Issue>> {
        self.preview
            .backup_saved_fits(request, &context.ct)
            .await
            .map(Json)
            .map_err(Json)
    }

    #[tool(
        description = "Export one effective workspace revision. Set game_data_language (en, fr, ja, ko, ru or zh) on each EFT, MultiBuy, Stats, EFS or html_safe export. Omit it for English. XML keeps canonical English names and ID-based formats keep their IDs. To copy a mutated drone from a registered Dominix, use {\"workspace\":1,\"revision\":2,\"format\":{\"mutated_drone\":{\"stack_index\":2}}}. The text represents one drone. Set include_quantity inside mutated_drone to true for the entire stack. Paste the text in Pyfa or use edits.bay_text in derive_fit. For the Pyfa clipboard text of a fitted Abyssal Warp Scrambler on a created or registered Kestrel, use {\"workspace\":1,\"revision\":2,\"format\":{\"mutated_module\":{\"slot\":\"med\",\"slot_index\":3}}}. Select the zero-based physical slot from revision.racks. Paste the returned text into an active Pyfa fit with an available medium slot. For EFT use {\"workspace\":1,\"revision\":2,\"format\":\"eft\",\"include_cargo\":false}. For MultiBuy use {\"workspace\":1,\"revision\":2,\"format\":\"multi_buy\",\"loaded_charges\":true,\"include_cargo\":true}. For ESI use {\"workspace\":1,\"revision\":2,\"format\":\"esi\"}. ESI returns offline JSON. Omit loaded_charges for Copy Fit or pass true to append fitted magazines as separate cargo rows grouped by charge type in first-use order. To follow Pyfa’s Export fit to EVE choice, use esi_settings.export_charges.value from inspect_pyfa_preferences with include_esi_settings=true. No account request is sent. EFT preserves empty slots and offline states. For XML Save As use {\"workspace\":1,\"revision\":2,\"format\":\"xml\",\"path\":\"C:/fits/fit.xml\"}. XML covers ordinary Caracal, Rifter and Kestrel XML-file revisions and saved Kestrel and rocket Caracal captures. XML keeps notes, compacts racks in stored order and combines magazines with loose cargo. For saved Kestrel EFT, MultiBuy or ESI, first call capture_fit. Export its revision or an edited or forked child. Kestrel ESI includes captured or ESI-imported notes and workspace cargo. For a saved Caracal with only Rocket Launcher I and optional Mjolnir Rocket, call capture_fit with {\"profile\":1,\"fit_id\":3,\"combat_profiles\":true}, then export the revision as eft, multi_buy, xml, dna, chat_link or esi. These formats also accept rocket Caracals imported from EFT, DNA, a fitting link or ESI. For the active Caracal call capture_live_fit, then use eft, multi_buy, dna or chat_link. Live captures omit Notes. Use capture_fit for XML or ESI. Edits and forks keep the same formats. ESI and XML carry the description. ESI keeps loose stacks separate. A reloaded launcher adds a new magazine when loaded_charges is true. EFT preserves rack positions and offline state. MultiBuy groups included magazines and carried rockets. In EFT and MultiBuy both options default to true and notes are omitted. Use the same capture for EFT and MultiBuy on a saved All 5 Vexor with Damage Control I, 10MN Afterburner I, Dual 150mm Railgun I and optional Hobgoblin I. EFT lists the bay separately from carried Hobgoblin I and Antimatter Charge M stacks. MultiBuy includes the full bay quantity regardless of deployment. The committed archived Vexor capture, supported deployment edit and forks also export as ESI. It preserves stored global module order with compact per-rack flags, separate ordered cargo stacks under flag 5 and the full drone bay under flag 87 regardless of deployment. ESI omits module states and truncates titles over 50 Unicode characters to the first 47 plus an ellipsis, and notes over 400 to the first 397 plus an ellipsis. Reimport the Vexor JSON with its description, unloaded modules and stowed drones. Vexor ESI imports and live captures cannot be exported as ESI. Use a committed capture or its workspace child for both ships. MultiBuy combines item quantities without market prices. The dna and chat_link formats also accept saved Kestrels and their children. They consolidate loaded charges with workspace ammunition and omit module positions, states and notes. Use html_safe for an escaped EFT report (NUL in text returns invalid_html_text). The interchange scope is otherwise ordinary Kestrel equipment. Source guards apply to edits and forks. Check import outcomes for omissions. For Stats text or EFS 0.06 fitting JSON supply pilot all_0 or all_5, e.g. {\"workspace\":1,\"revision\":2,\"format\":\"stats\",\"pilot\":\"all_5\"}. A rocket Caracal can report up to five active, online or offline Rocket Launcher I with Mjolnir Rocket or no charge and optional Mjolnir Rocket cargo. Use a created, imported, saved or live revision. For either Caracal capture, use pilot captured to keep its All 5 character. EFS keeps physical slot gaps and lists one item ID per cargo stack. Reports also cover a bare Kestrel, one active Light Missile Launcher I in high slot 0, or the capacitor example in describe_environment. Use Scourge Light Missile or all unloaded launchers. The typed example also supports an active 5MN Microwarpdrive I in medium slot 0. For the saved fit’s damage pattern and target resistances, first call capture_fit with {\"profile\":1,\"fit_id\":3,\"combat_profiles\":true}. Export its returned workspace and revision. Kestrel reports accept pilot captured for default level 3 and Missile Launcher Operation 4 or 5. EFS uses the saved character name, targeting skills and drone control skills. Other skills loaded by the Kestrel report evaluator must be level 3. Reports use reload off. Ordinary captures use uniform damage and an ideal target. If the capture has global_incoming_damage=true, supply incoming_damage_weights from Pyfa's current global pattern in EM, thermal, kinetic, explosive order, e.g. [1,0,0,0] for EM. The saved fit's weights can be stale. With managed Pyfa use inspect_live_tabs with include_damage_patterns:true and read damage_patterns.service for the next switch or damage_patterns.active for the current fit. Stats and EFS keep the captured target. Omit this option for all other exports. For a saved collection use backup_saved_fits or export_saved_html."
    )]
    async fn export_fit(
        &self,
        Parameters(request): Parameters<ExportFitRequest>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<ExportResult>, Json<Issue>> {
        self.preview
            .export_fit_with_global_pattern(
                request.fit,
                request.incoming_damage_weights,
                &context.ct,
            )
            .await
            .map(Json)
            .map_err(Json)
    }

    #[tool(
        description = "Export a committed saved-fit collection from one attached Pyfa profile. Set game_data_language for ship names and embedded EFT. Omit it for English. Send {\"profile\":1,\"mode\":\"full\"} to receive UTF-8 HTML text and a byte count and SHA-256. Full groups Frigate fits by ship name, then saved ID. It preserves each supported fit's EFT equipment and quantities and escapes the titles and EFT. The document uses self-contained formatting with no remote assets. Minimal lists each saved title and its copyable Ship DNA. Both modes report the IDs in the committed snapshot. Supports up to 32 saved ordinary Kestrels and empty-rack Rifters with optional Hobgoblin I stacks. Unsupported fitted equipment and mutations, projected module rows, fitted implants or boosters, and local fighters are rejected before publication. As in Pyfa EFT, projected drones and fighters are omitted. Pass an absolute local path to publish a new file atomically and return its path instead of text. Filenames without a dot receive .html. Existing files are protected and cancellation is checked before publication. The document has a 64 KiB limit. Mode and destination are explicit."
    )]
    async fn export_saved_html(
        &self,
        Parameters(request): Parameters<ExportSavedHtml>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<SavedHtmlReport>, Json<Issue>> {
        self.preview
            .export_saved_html(request, &context.ct)
            .await
            .map(Json)
            .map_err(Json)
    }

    #[tool(
        input_schema = object_schema::<EstimateFitPrice>(),
        output_schema = object_output::<PriceEstimate>(),
        description = "Estimate an ordinary Kestrel with your own ISK quotes or a committed fit's Pyfa price cache. For an in-memory revision supply workspace, revision and quotes. Use an ordinary capture_fit revision without special options, or EFT, DNA, EFT Config, XML or offline ESI JSON, including file imports, edits and forks. Use a materialized purchase workspace and revision with caller quotes to reprice its original or optimized fit. Cargo is included by default. For a committed saved fit use {\"profile\":1,\"fit_id\":3,\"quotes\":[{\"type_id\":602,\"unit_isk\":1000000}]}, with IDs from attach_profile and browse_saved_fits. For the persisted Pyfa cache use {\"profile\":1,\"fit_id\":3,\"quote_source\":\"pyfa_cache\"}. Cache estimates report each stored timestamp, price, status and validity at the current or requested as_of_unix_seconds. Set validity_override_seconds to change the 86,400-second freshness period for successful fetches, including zero for expiry at the stored timestamp. Failure and timeout use their retry windows. Positive retained prices contribute to known subtotals. Missing rows and cached zero are unavailable. The configured provider order and solar system describe Pyfa's refresh preferences. Pyfa does not store which provider supplied a price. Cache access is offline and read-only. A saved estimate applies Pyfa's persisted price switches or overrides in include_cargo, include_drones_and_fighters and include_implants_and_boosters. It returns the committed source, pricing snapshot hash and effective switches. Saved estimates cover ordinary Kestrel equipment, fitted or carried faction Ballistic Control Systems, fitted Small Synchronizers and supported ammunition cargo. For nonempty drones/fighters or applied implants/boosters, exclude the group or receive unsupported_price_component. Excluded unpriced groups are named in the result. An omitted or null caller quote is unavailable. Zero is a known caller quote. Results include known subtotals, selected total, completeness, missing IDs and combined lines. Offline modules count. Ammunition counts when present in cargo. A zero-quantity stack needs no quote. Duplicate quotes, invalid prices, overflow and unsupported types or equipment produce a typed issue."
    )]
    fn estimate_fit_price(
        &self,
        Parameters(request): Parameters<EstimateFitPrice>,
    ) -> Result<Json<PriceEstimate>, Json<Issue>> {
        self.preview
            .estimate_fit_price(request)
            .map(Json)
            .map_err(Json)
    }

    #[tool(
        input_schema = object_schema::<PlanSavedFitPurchase>(),
        description = "Build a read-only optimized MultiBuy plan for a committed Kestrel by profile and fit_id. Set game_data_language to localize both orders. Omit it for English. Supply caller quotes or select quote_source pyfa_cache for the relevant stored rows. Cached quotes are read offline. Read the replacement workflow's two-hour success freshness at the current or requested as_of_unix_seconds. The plan uses positive stored values even after expiry. Try {\"profile\":1,\"fit_id\":3,\"quotes\":[{\"type_id\":15681,\"unit_isk\":100},{\"type_id\":15683,\"unit_isk\":25}]}. Supports ordinary fittings and the faction Ballistic Control System family. One fitted Small Synchronizer type preserves its faction set. With a rig, fitted_synchronizer_module_count counts fitted members, including offline ones and excluding cargo. The original and proposed orders include canonical MultiBuy text and type quantities. Decisions expose eligible and tied alternatives. The pinned Pyfa tie order selects the first cheapest alternative, and a tie with the original keeps it. Zero, null and omitted quotes are unavailable for replacement. Set loaded_charges or include_cargo to false to omit that group. Both default to true. Ships with local drones or fighters and unsupported fitted or carried items are outside scope. Set materialize_revision to true with loaded charges and cargo included to create an immutable original and optimized pair from the same saved snapshot. Empty replacement maps return unchanged. The child preserves the stock command’s physical cargo behavior, which can differ from the grouped proposed order. Reprice the returned revisions with estimate_fit_price or export them as MultiBuy."
    )]
    fn plan_saved_fit_purchase(
        &self,
        Parameters(request): Parameters<PlanSavedFitPurchase>,
    ) -> Result<Json<SavedFitPurchase>, Json<Issue>> {
        self.preview
            .plan_saved_fit_purchase(request)
            .map(Json)
            .map_err(Json)
    }

    #[tool(
        description = r#"Search a qualified Kestrel's first launcher with {"operation":"start","workspace":1,"base":2,"pilot":"all_5","objective":"total_dps","budget":2}. Snapshot the source and pilot. Try charge 210 then 211, favoring 210 on ties. Poll with {"operation":"get","job":"HANDLE"}. Use cancel to stop after the current candidate, then get until completed or cancelled. Coverage is partial unless both charges succeeded. Use release on a finished job to free its slot. One runs, three can queue, eight are retained. Handles expire at server exit."#
    )]
    fn search_fits(
        &self,
        Parameters(action): Parameters<SearchAction>,
    ) -> Result<Json<SearchStatus>, Json<Issue>> {
        match action {
            SearchAction::Start(request) => self.preview.start_search(request),
            SearchAction::Get(handle) => self.preview.get_search(handle),
            SearchAction::Cancel(handle) => self.preview.cancel_search(handle),
            SearchAction::Release(handle) => self.preview.release_search(handle),
        }
        .map(Json)
        .map_err(Json)
    }

    #[tool(
        input_schema = object_schema::<EvaluateRequest>(),
        output_schema = object_output::<EvaluateResponse>(),
        description = r#"Compare workspace revisions with {"workspace":1,"revisions":[1,2],"pilots":["all_0","all_5"]}. Use captured for a saved pilot. Omit metrics for fitting. The result summarizes settings shared by successful fitting comparisons. If those comparisons disagree, security and implant_source report per_revision only for the fields that differ, and factor_reload is null when some use reload and others do not. Read variants[].settings for each successful variant in a mixed fitting batch. A saved Kestrel with Factor Reload enabled requires fitting metrics and the captured pilot. For a qualified saved Crystal Kestrel captured with crystal_implants=true, use {"workspace":1,"revisions":[1,2],"pilots":["captured"],"metrics":{"kind":"shield_repair"}} to compare the selected implant source in each revision. An add_implant edit changes the child to fit-local implants, even if the type was already fitted. Reuse the parent to restore the captured character source. For the managed Crystal Kestrel, use the same comparison after capture_live_fit with access.live_crystal_implant_capture. Change source or undo in the Pyfa Implant pane and recapture to compare the revisions. For a saved Pacifier captured with combat_profiles=true, use the same shield_repair request. Compare pilot_security.character, override, effective and checked with metrics.effective_shield_repair_hp_per_s. Recapture to pick up a saved pilot change. Review each variant's outcome and issue.
For the capacitor example Kestrel with four loaded launchers, default skill level 3 and Missile Launcher Operation IV, use {"workspace":1,"revisions":[1],"pilots":["captured"]}. A nonempty hold adds resources.cargo_m3 as [used,capacity]. Check fitting_issues for cargo_m3 on overload.
For a saved skill edit, recapture the qualified capacitor Kestrel with four Scourge Light Missile launchers into the original workspace and compare both revisions with pilots ["captured"]. This includes a default-zero pilot with nonzero levels in Missile Launcher Operation, Light Missiles or Drones, using nullsec, the character implant source with no implants, uniform damage and Factor Reload off. This fitting comparison accepts either Strict Skill Levels setting. Each revision retains the pilot and settings recorded at capture.
Use {"workspace":1,"revisions":[1,2],"pilots":["all_5"],"metrics":{"kind":"booster_effects"}} to compare a revision from describe_environment.capacitor with and without a Blue Pill Booster, AIR Overclocker Booster III or selected side effects. The example Kestrel returns shield capacity in HP, effective active and passive shield rates in EHP/s, capacitor capacity in GJ and its stability or depletion, and missile explosion velocity in m/s. The Merlin schedule fit with one active 125mm Railgun I and Iron Charge S returns turret_optimal_m under All 0 or All 5. View the fitted booster and its selected effect IDs on the revision.
Set metrics to {"kind":"fitted_booster_effects"} to include fitted_boosters alongside the same calculated values for those Kestrel and Merlin fits. Each row gives its type ID, active state, one-based slot, duration_ms after Biology, and all side effects in Pyfa order. Display the selected effects with their signed penalty_percent and English display_name. A disabled booster retains those selections and their pilot-modified values. An empty fit gives an empty list. Look up type names and stored slots with inspect_catalog_item. For Crystal Kestrel implants, use capture_fit with crystal_implants=true and read implant_context.source to choose implants or implant_context.character_implants. Character-source implants have the character owner indicator and online state icon in Pyfa, including disabled implants. For prices on exact additions, pass their distinct IDs to resolve_market_quotes with an attached profile. Read its stored timestamp, status and unit_isk to distinguish a cached zero from an absent price.
Compare Heat for a Kestrel with only Light Missile Launcher I (499) loaded with Scourge Light Missile (210) in high slots 0 through 2. Each launcher can be active or overheated. For an imported EFT use {"workspace":1,"revisions":[1,2,3],"pilots":["all_5"],"metrics":{"kind":"rack_heat"}}. For a committed fit, call capture_fit with combat_profiles=true and use pilots ["captured"] with the returned revision. For the selected managed Pyfa fit, show the Heat column and call capture_live_fit if attach_profile reports access.live_kestrel_heat_capture. Use pilots ["captured"] for each live revision. Captured Heat uses the built-in All 5 pilot, high security, fit implant source, default combat profiles, Factor Reload off and global overrides off. The modules array follows physical slot order and gives each fitted cycle in milliseconds. The heat field is null for active launchers. For overheated launchers it gives damage probabilities as fractions after 10 and 60 seconds from a cold start, estimated burnout cycles and elapsed seconds.
Read fitted ammunition with {"workspace":1,"revisions":[1,2],"pilots":["all_5"],"metrics":{"kind":"fitted_ammunition"}}. Import a Kestrel EFT with only three active Light Missile Launcher I (499) in high slots 0 through 2, or use the cargo-free capacitor example from describe_environment. Kestrel launchers take Scourge Light Missile (210) or Inferno Light Missile (211). For fitted Item Stats, set metrics.include_modifiers=true on an All 5 Kestrel EFT with only one to three active 499 launchers in slots 0–2 and no cargo. Read modified_attributes on each launcher and loaded magazine. Resolve raw attribute IDs and skill_type_id via inspect_catalog_item. On the three-launcher fit, use derive_fit with add_cargo to carry loose Scourge, Inferno, spare Light Missile Launcher I or the qualified Kestrel Cargo Variations. Keep the original revision when changing a fitted charge to compare the physical slots before and after. Read loose stack quantities from the revision's cargo. For a Caracal, create a fit or import rocket Caracal EFT, DNA, a fitting link or offline ESI with derive_fit. Fit zero to five Rocket Launcher I (10629) in any physical high slots, active, online or offline. Use set_charge for Mjolnir Rocket (2512) or leave the magazine empty. Carry Mjolnir Rocket or Caldari Navy Mjolnir Rocket (27321). The high_slots array has four positions for Kestrel and five for Caracal, starting at physical slot 0. A null slot is empty. A fitted launcher with magazine null is unloaded. A loaded magazine reports its charge type ID, charge count and shot count when fully loaded. Look up a returned type ID with inspect_catalog_item for its name.
For Kestrel rack and hold swaps, compare the EFT parent and child with fitted_ammunition. This includes a carried Arbalest (8089) fitted in its place. After removing or stowing a launcher, read the remaining magazines in physical high slots 0 through 2. Use one to three Light Missile Launcher I with an empty hold or only ordinary Scourge, Inferno, spare Light Missile Launcher I or 1MN Afterburner I in cargo. On these launcher-only EFT racks, use set_state on each occupied target with active, online, offline or overheated. For example, an ordinary State click on an active selected launcher sets the selected launchers online. A click outside the selection applies only to the clicked launcher. Skip empty slots. Compare hold volume, CPU, powergrid and paper damage with evaluate_local_fits.
For a saved Kestrel, use capture_fit with combat_profiles=true and compare its returned revision with {"workspace":1,"revisions":[1],"pilots":["captured"],"metrics":{"kind":"fitted_ammunition"}}. Use the built-in All 5 pilot, high security, fit implants, default combat profiles, Factor Reload off and global overrides off. Keep the hold empty and fit one to three active Light Missile Launcher I in any high slots 0 through 3 with Scourge, Inferno or no charge. Overheating requires three Scourge launchers in slots 0 through 2. Compare the capture and its workspace edits together using their revision IDs. The edited rack must still meet these limits. Capture again after a Pyfa save.
For Kestrel fitted launcher Variations, compare the imported parent and its variation child with {"workspace":1,"revisions":[1,2],"pilots":["all_5"],"metrics":{"kind":"fitted_ammunition"}}. The cargo-free layouts use three light launchers in high slots 0 through 2, or one active unloaded Rocket Launcher I (10629) in high slot 0 and three light launchers in high slots 1 through 3. Either layout allows active, overheated or offline light launchers with Scourge, Inferno or no charge. Use evaluate_local_fits for CPU, powergrid, paper DPS and volley on these layouts.
For a saved Caracal with Rocket Launcher I and ordinary Mjolnir Rocket cargo, call capture_fit with combat_profiles=true. A managed desktop with access.live_caracal_ammunition_capture supports capture_live_fit for the same Caracal. Use pilots ["captured"] and omit metrics to compare fitting resources and paper damage, or set metrics.kind to fitted_ammunition to compare magazines. Both captures support high security with fit implants. For new-fit defaults with nullsec and empty character implants use a saved capture or a desktop with access.live_caracal_defaults. With those defaults, omit metrics only if at least one launcher is fitted. Use built-in All 5, default combat profiles, Factor Reload off and global overrides off. Read the effective settings in the revision's source.capture.settings. Recapture after a stock save, or derive charge, state or within-rack move children in the workspace from either capture.

For a committed Vexor, use capture_fit with {"profile":1,"fit_id":3,"combat_profiles":true}. Save a change in Pyfa and capture again with the first capture's workspace. Compare both revisions with {"workspace":1,"revisions":[1,2],"pilots":["captured"]}. The default fitting metrics report resources, fitted modules, missing skills, paper DPS and volley. Each result uses its revision's committed equipment, drone deployment and pilot. Use capture_fit's Vexor equipment and settings scope.

For a committed propulsion Kestrel, use capture_fit with propulsion=true. Compare the returned revision with pilots ["captured"] and metrics {"kind":"propulsion"}. Compare max_speed_m_per_s, the active afterburner cycle_ms and missing_skills using the selected named Alpha or Omega pilot and the implant source stored in the capture. Capture later committed changes into the same workspace to compare the two immutable revisions.

For the archived Vexor selected in managed Pyfa, use capture_live_fit when attach_profile reports access.live_vexor_drone_capture. Compare effective drone deployment states from the same workspace with the same evaluate_fits request and the captured pilot. Each captured Vexor calculation uses the high-security, fit-implant settings in that revision's source.capture.settings.
For incoming Hornet EC-300 drones, import describe_environment.capacitor.example_eft or register the same charged Kestrel. Use {"workspace":1,"revisions":[1],"pilots":["all_5"],"metrics":{"kind":"incoming_ecm","active_drones":5,"range_m":5000}}. Compare sensor strength and jam chance in percent for zero to five active incoming drones at a shared range in meters.
Use {"kind":"revision_incoming_ecm"} with all_5 for imported or registered capacitor Kestrels and their children. Each active drone and each squadron projecting ECM makes one jam attempt. Compare jam_chance_pct with active_drones, range_m and each projected_fighters row. active_effect_ids lists selections. projected_effect_ids lists effects applied to the recipient. Unset range uses full strength. The plain parent reports zero drones and zero meters. Stored ECM sources cannot be combined with temporary projections or other metrics.
For direct projected armor repair on an EFT-imported or registered capacitor Kestrel, use {"kind":"revision_incoming_repair","spool_scale":0.5} with pilots ["all_5"]. Supply 0, 0.5 or 1 (default) for rows with no explicit Spoolup Cycles. Compare effective_cycles in projected_modules order and remote_incoming_per_s.armor in HP/s. Direct projection uses no source hull or pilot bonuses. For a fitted Zarmazd, use an armor_repair fleet link instead.
For revision-owned targeting modules, use {"kind":"revision_incoming_targeting"}. Use pilots ["all_5"] for an EFT-imported or registered capacitor Kestrel or ["captured"] for a live revision from capture_live_fit with projected_targeting=true. The result gives the targeting readings and ordered rows with type, charge, state and range, including an empty array for a qualified fit without projections. To compare temporary targeting effects on an unprojected charged capacitor Kestrel, use {"kind":"incoming_targeting","projected_modules":[{"type_id":1969,"charge_type_id":29015,"range_m":10000}]}. Use charge 29015 for lock range, 29013 for scan resolution, or type 19806 without a charge for signature radius. You can substitute a variation of either module. Supply each script and one painter at most once, in order, with state active or omitted and range_m 10000. An explicit list applies only to revisions without owned projected modules.

For the Bombing table, try {"workspace":1,"revisions":[1],"pilots":["all_5"],"metrics":{"kind":"bombing"}} on describe_environment.capacitor.example_eft. Each column gives the EVE item, damage type, pure EHP and six Covert Ops levels. Compare count and display_count (rounded up to tenths). The bomber name applies from level I. The incoming damage pattern changes tank.ehp only. High security also supports a bare Kestrel, one Small Shield Extender I, a registered bare Dominix (645), or the capacitor Kestrel with one projected active Target Painter II at unset range or 10 km. Use All 0 or All 5 on the ordinary capacitor Kestrel and All 5 otherwise. For wormhole space use metrics {"kind":"bombing","security":"wspace","environment":[{"type_id":30874,"state":"online"}]}. Up to two Red Giant effects multiply, including duplicates. Use online or offline on each. Compare one Class 5 Pulsar separately. These effects leave the revision unchanged.
For the Class 5 Pulsar effect, import describe_environment.capacitor.example_eft or register the same fitted Kestrel. Use {"workspace":1,"revisions":[1],"pilots":["all_5"],"metrics":{"kind":"c5_pulsar"}}. Compare shield HP, armor resonances, signature radius in m, capacitor capacity in GJ and peak recharge in GJ/s with and without the effect in wormhole space. This does not change the revision or saved fits.
Add metrics {"kind":"graph","graph":{"series":"shield_recharge_ehp_per_s","samples_pct":[0,25,50,100]}} for a charge curve. Set x_axis to amount for HP, EHP or GJ, or time for passive recharge from starting_pct with increasing samples_s. Add incoming_damage_weights to metrics to set an EHP profile. For the example All 5 Kestrel, use derive_fit to set Cap Recharger I (1195) in med slot 2 offline on a child. Request {"kind":"graph","graph":{"series":"capacitor_recharge_gj_per_s","samples_pct":[25]}} for both revisions. Subtract the offline peak from the online peak to match the module's Capacitor Usage cell in GJ/s. To simulate capacitor charge, use series capacitor_amount_gj, x_axis time and simulated true. Starting charge defaults to 100%. Time samples and plot bounds are in seconds from 0 to 3600. Supply samples_s, plot_range_s or both for simulation. Markers at or after the last event return null. The plot shows both sides of event jumps and ends at the final event.
Use metrics.kind target_damage_graph for All 5 component DPS by distance. Register Ishtar 12005 with an online Drone Damage Amplifier II (4405) in low slot 0 and five Ogre II (2446), with active_quantity from zero through five. For Ishtar only, target_damage_graph.drone_options takes mode (auto, stick_to_target or stick_to_attacker), ignore_lock_range and ignore_drone_control_range. To use the saved switches read inspect_pyfa_preferences with include_drone_graph_options. Omit drone_options for Auto with both ranges enforced. For either Ishtar target set speed_m_per_s from 0 through 10000 and angle_deg from -180 through 180. Omit attacker for 120 m/s at 25 degrees. To match Pyfa’s initial stationary Ishtar use "attacker":{"speed_percent":0,"angle_deg":90} inside target_damage_graph. Use 0 through 100 percent of fitted speed and the same angle limits. Check attacker_speed_m_per_s in each result for the selected speed. Auto follows the target through 2062.5 m/s and sticks to the attacker above that speed. Or register Stormbringer 54732 with an active Medium Vorton Projector I (54745) in high slot 0 loaded with GalvaSurge Condenser Pack M (54773). Or register Vedmak 47270 with an active Heavy Entropic Disintegrator I (47273) in high slot 0 loaded with Tetryon Exotic Plasma M (47886). Choose either target in describe_environment.graphs.target_damage_graph_coverage. The results include paper DPS, applied markers, lock and drone control ranges, and the Vorton cutoff or fitted turret optimal, falloff and tracking when applicable.
For Vedmak Damage Stats by distance with Pyfa's Time input blank, use derive_fit with set_module_spool_cycles on high slot 0. The graph uses the stored 0 through 31 cycles or full spool after Reset (cycles null). Compare the parent, two-cycle child and Reset using their returned IDs: {"workspace":1,"revisions":[1,2,3],"pilots":["all_5"],"metrics":{"kind":"target_damage_graph","target_damage_graph":{"target":{"radius_m":25,"signature_m":38,"speed_m_per_s":350,"angle_deg":90},"distances_m":[10000,18648.4375,18649.6875]}}}.
Use metrics.kind profiles for HP, EHP and damage before and after resistances. For a saved Kestrel with a qualified level 3 or All 5 pilot, capture with combat_profiles=true and use pilots ["captured"]. The All 5 case uses a saved custom local character with all effective skill levels at 5, the qualified capacitor example Kestrel with four active Scourge launchers, nullsec, character implants and Factor Reload off. The variant reports the saved pilot revision. Damage arrays are in EM, thermal, kinetic and explosive order. Set metrics.include_ship_geometry to true for fitted maximum speed, radius and signature radius on All 0 or All 5 revisions of the capacitor example, a bare Kestrel, or a Kestrel with one Light Missile Launcher I or one Small Shield Extender I. Load launchers with Scourge Light Missile or leave them empty. Omit the flag for captured revisions. Read saved target geometry from browse_combat_profiles. Use metrics {"kind":"capacitor","trace":{"starting_cap_gj":200,"through_s":60}} for ordered post-activation [seconds, GJ] points through the inclusive end. Omit trace for the summary. Register a fit from describe_environment.capacitor.schedule_fits for additional schedules. For metrics.projected_modules use types 533 then 529 with range_m 0 on the shield booster Kestrel, or type 27914 with charge_type_id 27924 and range_m 30000 on the bare Raven. Vedmak trace supports 0 through 120 seconds. Use metrics.spool with kind spool_scale and amount 0, 0.5 or 1, or kind cycles and amount 2. A stored Vedmak module cycle selection takes precedence over metrics.spool. Use evaluate_local_fits to compare paper damage at those settings.
For missile target sweeps, import describe_environment.graphs.example_eft as a noncaptured Kestrel with All 5 and no projections. Use metrics {"kind":"missile_target_graph","missile_target_graph":{"target":{"radius_m":25,"signature_m":38,"speed_m_per_s":350,"angle_deg":90},"axis":"speed_m_per_s","series":"dps","samples":[0,350,700],"plot_range":[0,1000]}}. The only other target is radius 250, signature 400, speed 60 and angle 90. Axes are speed_m_per_s, speed_percent, signature_m and signature_percent. Series are dps, volley and damage. Samples are markers and plot_range is optional. Omit distance_m to bypass distance cutoffs. Omit time_s for target-applied DPS or volley. DPS without a time excludes magazine reload time. Damage requires time_s. Signature sweeps hold speed at 100% unless target_speed_percent is set.
See describe_environment.graphs for qualified fits and settings for ECM Burst, Lock Time, Mobility, Warp Time, EWAR, missile range and time, Application Profile and Damage Stats spool time. Use the metrics.kind variants in the schema. Lock Time returns seconds. Warp markers echo requested metres. Missile time includes magazine reloads and takes samples_s, plot_range_s or both. For Application Profile, omit series or use dps for HP/s; use volley for HP per four-launcher volley. Markers and plot segments report the selected series. The T2 crossover reports winning ammunition per marker and its transition volley per launcher; the T1 slice reports its single winner in ammo. For a saved Kestrel without a web, use capture_fit with combat_profiles=true. Pass the missile_graph variant’s profiles.target and profiles.target_resistances explicitly to missile_time_graph.
For a Damage Stats time comparison, replace medium slot 2 with active Stasis Webifier II (527) on the registered All 5 Kestrel described in describe_environment.graphs.missile_time_graph_coverage. Read the attached profile with inspect_pyfa_preferences and include_damage_stats_options=true. Use damage_stats_options.apply_projected_items.value as apply_projected. Use the resistance fractions of the explicit target for target_resistances when damage_stats_options.ignore_target_resists.value is false, or [0,0,0,0] when true. For the small target with resistances and the web applied, use {"kind":"missile_time_graph","missile_time_graph":{"series":"dps","target":{"radius_m":25,"signature_m":38,"speed_m_per_s":350,"angle_deg":90},"target_resistances":[0.6,0.1,0.5,0.9],"distance_m":10000,"ignore_lock_range":true,"apply_projected":true,"samples_s":[80],"plot_range_s":[0,480]}}.
For Electronic Warfare Stats by distance, register a Kestrel with one or two Radar ECM II modules (2575) and use metrics {"kind":"ewar_graph","ewar_graph":{"series":"ecm_strength","ranges_m":[0,50000,100000],"target_resistance":0.25,"ignore_lock_range":false}} with All 0 or All 5. See describe_environment.graphs.ewar_coverage for the corresponding modules, scripts and limits for each series. The result includes ordered [distance, value] markers and the source lock range in meters. ECM uses strength, neutralizer uses GJ/s and the other series use percent.
For the All 5 Kestrel Nosferatu schedule, fit one active Small Energy Nosferatu II (13001) for its local capacitor need and transfer. For recipient drain and events, use a bare All 5 Kestrel with one projected type 13001 at range_m 5000 or 7500. Set projected state to active to apply the drain or online to disable the projection. Read the fitted amounts and drain under metrics.nosferatu.
For a fleet, supply workspace and fleet with ships, links and optional swaps. Give each ship a unique id and supply its revision and pilot. Link kinds include stasis_web, shield_repair, armor_repair, hull_repair, capacitor_transfer, energy_neutralizer, command_boost, generic_command_boost and fighter_attack. Use armor_repair for the qualified All 5 Zarmazd projection and hull_repair for the qualified All 5 Kestrel projection. For two projected Zarmazds use {"kind":"armor_repair","source":"source","recipient":"target","range_m":7500,"active":true,"amount":2}. Supply a single link with the total amount, default one. Zero removes the projection. Pyfa caps amount at 20. See projection_adjustments for removed or capped counts. Compare the target's incoming armor HP/s with the source's outgoing HP/s per ship. remote_incoming_per_s gives Pyfa's displayed repair rate before recipient capacity and repair impedance in these comparisons. Incoming capacitor transfer to the Moros applies its exact fitted capacitor impedance. See describe_environment.fleet.incoming_repair_coverage for scope. The base result comes first.
For the fitted Kestrel, use {"kind":"generic_command_boost","recipient":"combat","strength":5,"mindlink":true,"active":true} for Pyfa's Shield Harmonizing preset. Select a recipient without a source. Supply strength from 0 through 5 and active. Mindlink defaults to false. The strongest Harmonizing effect wins when it overlaps a fitted Vulture. Shield Extension remains independent. See describe_environment.fleet for example fits, qualifying links and limits.
For Firbolg I, Firbolg II or Federation Navy Firbolg Damage Stats by range, use a typed Thanatos revision with All 5 and metrics {"kind":"fighter_range_graph","fighter_range_graph":{"ranges_m":[100000,375000,375001],"target_speed_percent":85,"factor_reload":true}}. The target defaults to a bare All 5 Kestrel. Set target_revision to use a Kestrel in the same workspace with no modules or one online or offline Small Shield Extender I. Use target_pilot all_0 or all_5 with a registered target. Set factor_reload to true on the graph or fighter_attack link to include Pyfa reload when reporting steady DPS. Set plot_range_m to [0,500000] to return Pyfa plot samples. Set ignore_lock_range to true to bypass the Thanatos lock cutoff or apply_target_resists to true for effective damage against the target's shields.
For Remote Repairs by range use {"workspace":1,"remote_repair_graph":{"revision":2,"pilot":"all_5","ranges_m":[0,30000,80000],"ignore_lock_range":false}}. For Remote Repairs by time use {"workspace":1,"remote_repair_time_graph":{"revision":2,"pilot":"all_5","series":"total","distance_m":null,"ignore_lock_range":false,"samples_s":[0,8,40],"plot_range_s":[0,80]}}. Register the Basilisk example or follow the coverage for the ancillary repair fit in describe_environment.fleet."#
    )]
    async fn evaluate_fits(
        &self,
        Parameters(request): Parameters<EvaluateRequest>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, rmcp::ErrorData> {
        let result = match request {
            EvaluateRequest::Fleet(request) => self
                .preview
                .evaluate_fleet(request, &context.ct)
                .await
                .map(EvaluateResponse::Fleet),
            EvaluateRequest::RemoteRepairTimeGraph(request) => self
                .preview
                .evaluate_remote_repair_time_graph(request, &context.ct)
                .await
                .map(EvaluateResponse::RemoteRepairTimeGraph),
            EvaluateRequest::RemoteRepairGraph(request) => self
                .preview
                .evaluate_remote_repair_graph(request, &context.ct)
                .await
                .map(EvaluateResponse::RemoteRepairGraph),
            EvaluateRequest::Fitting(request) => self
                .preview
                .evaluate(request, &context.ct)
                .await
                .map(EvaluateResponse::Fitting),
        };
        comparison_reply(&context, result)
    }

    #[tool(
        output_schema = rmcp::handler::server::tool::schema_for_output::<LocalEvaluationResult>(),
        description = r#"Compare up to 128 inline fits or revision references with explicit pilots. Keep the entire JSON request below 256 KiB. Split larger inputs into independent batches. For a shortlist, add "columns":["paper_dps","powergrid_free_mw","cpu_free_tf"] and read metrics.values in that order. Keep rows with fitting issues or missing skills distinct. Null means unavailable. Omit columns for full metrics. For two Rifter revisions use {"candidates":[{"workspace":1,"revision":1,"pilot":{"default_skill_level":5,"skill_levels":{}}},{"workspace":1,"revision":2,"pilot":{"default_skill_level":5,"skill_levels":{}}}]}. Results preserve order and reference identity. Failed candidates include a field and cause, including unknown_type_id for missing Kestrel module IDs and expected_ship for non-ship hull IDs. See describe_environment.local_fitting for qualified fits and sparse-rack positions. Set metrics=tactical_mode for a bare All 5 Confessor (34317) to report the effective stance ID, fitted signature radius in m and armor resonance as damage fractions. Set metrics=propulsion for a qualified Kestrel with an active 1MN Afterburner I and online Improved Cloaking Device II. Register the typed fit once or supply it inline. Pass each complete pilot returned by inspect_pyfa_character to compare effective clone skills, native missing skills, ship max speed in m/s and afterburner cycle in ms. Set metrics=shield_repair to include effective local shield repair for qualified All 5 Kestrels with one Small Shield Booster I. Compare an implant-free fit to inline fits or registered revisions with enabled or disabled High-, Mid- or Low-grade Crystals, one per slot. For the qualified All 5 Golem, compare Bastion Module I online and active with metrics=shield_repair for reinforced EHP/s. Set factor_reload=true to include reload in missile DPS. See describe_environment.local_fitting for the full loadout. Use metrics=shield_repair for an inline All 5 Cyclone (16231) with one X-Large Ancillary Shield Booster (32780) loaded with Navy Cap Booster 400 (32006) in medium slot 0 through 4. Use active, online or offline. Omit incoming_damage_weights for uniform damage or pass finite nonnegative weights in EM, thermal, kinetic and explosive order with at least one positive value. For pure EM use [100,0,0,0]. Read shield_repair_hp_per_s and sustained_shield_repair_hp_per_s for reinforced and sustained HP/s. effective_shield_repair_hp_per_s and effective_sustained_shield_repair_hp_per_s report the corresponding EHP/s. shield_recharge_hp_per_s and shield_recharge_ehp_per_s report peak passive recharge. Set factor_reload=true to include reload in sustained repair. The default is false. Online and offline return zero active repair and include passive recharge. Use metrics=mining to compare the qualified inline or registered All 5 Procurer fits. See describe_environment.local_fitting for the two configurations and drone stack behavior. Set factor_reload=true to compare qualified Thanatos paper DPS with reload. For an All 5 Tholos (85087) with only one Small Breacher Pod Launcher (85084), use the default fitting metrics with reload off. Load SCARAB Breacher Pod S (85088) or leave the launcher unloaded. Add target_hp from 0 to 100000 to each inline or revision candidate, or omit it for the stock unbounded target. Compare paper_dps.pure and paper_volley_hp.pure. breacher.launcher_paper_dps reports the launcher's raw value. For All 5 Helios travel fits the default fitting result includes travel with maximum speed in m/s, targeting range in m, scan resolution in mm, fitted warp scramble status, bubble immunity and the release limit for the fitted Hobgoblin I when present. Use the drone bandwidth resource pair for active usage and available capacity; fitting_diagnostics gives the affected stack when it is over capacity. For a Bifrost with an active Micro Jump Field Generator use {"metrics":"activation","candidates":[{"fit":{"ship_type_id":37480,"modules":[{"type_id":37479,"state":"active"}]},"system_security":"nullsec","pilot":{"default_skill_level":5,"skill_levels":{}}}]}. For an Orca (28606) use one Large Industrial Core I (58945). Supply either module on a Kestrel (602) as a wrong-hull control. Use hisec or nullsec per candidate or omit system_security for the hisec default. The result includes each candidate's effective security and fitted state, hull fit and security activation restriction alongside cycle, fuel and ship attributes. Use metrics=targeting with an All 5 Astrahus (35832) and one online Standup M-Set Enhanced Targeting System I (37234) in rig slot zero. Compare inline or registered candidates. Omit system_security to inherit the revision setting or use unset for an inline fit. Explicit null overrides to unset, which uses nullsec. The targeting result reports selected and effective security, fitted range in meters and scan resolution in millimeters. Use evaluate_fits for captured contexts.
Compare Pacifier shield repair with {"metrics":"shield_repair","candidates":[{"fit":{"ship_type_id":44993,"modules":[{"type_id":399}]},"pilot":{"default_skill_level":5,"skill_levels":{}},"pilot_security":{"character":4.25}},{"fit":{"ship_type_id":44993,"modules":[{"type_id":399}]},"pilot":{"default_skill_level":5,"skill_levels":{}},"pilot_security":{"character":4.25,"override":0}}]}. Use one active Small Shield Booster I in medium slot 0. Omit pilot_security for the All 5 character's status of 5. For a saved pilot with All 5 skills, copy security_status.effective_value from inspect_pyfa_character into character. Omit override to use the revision's choice or inherit inline. Null forces inheritance, zero is explicit. Values range from -10 to 5. Compare pilot_security.checked, effective and metrics.effective_shield_repair_hp_per_s.

For Remote Reps, compare {"metrics":"outgoing_repairs","spool":{"kind":"spool_scale","amount":0.5},"candidates":[{"fit":{"ship_type_id":49713,"modules":[{"type_id":49770}]},"pilot":{"default_skill_level":5,"skill_levels":{}}}]}. Read remote_outgoing_per_s for capacitor in GJ/s and shield, armor and hull in HP/s. For the Zarmazd, compare armor_spool.effective_cycles and its minimum and maximum rates. See describe_environment.local_fitting for ancillary reload and other source fits.

To compare per-unit bay HP, effective HP, peak passive shield regeneration and maximum velocity, use metrics=bay_survival and an All 5 pilot. Follow this inline example or compare a registered revision.
{"metrics":"bay_survival","candidates":[{"fit":{"ship_type_id":645,"modules":[],"drones":[{"type_id":2454,"quantity":3,"active_quantity":1},{"type_id":2488,"quantity":2,"active_quantity":0}]},"pilot":{"default_skill_level":5,"skill_levels":{}},"incoming_damage_weights":[100,0,0,0]}]}
Pick rows by stack_index in metrics.bay_survival. For a Dominix, include Light Mutated Drone (60478) stacks with their mutation from revision.drones, or pass the revision directly with All 5. Use fitting for the deployed DPS and bay_survival for per-drone values at any deployment. For each Dominix drone, compare optimal_m and falloff_m with Max Range and normalized_tracking with Miscellanea, including stowed stacks. The equivalent Thanatos input uses ship_type_id 23911, an empty module list, and fighters containing Firbolg I (23059), Firbolg II (40558) or Federation Navy Firbolg (83583). Each fighter result includes selected and running ability IDs. Omit incoming_damage_weights for uniform damage, or supply positive total weights in EM, thermal, kinetic, explosive order. Omit system_security and keep factor_reload false.
For Kestrel fitted launcher Variations, omit metrics to compare fitting resources, paper DPS and volley with an explicit All 5 pilot and local defaults. Pass workspace and revision from derive_fit, or supply the equivalent inline fit with explicit zero-based slot_index on each module. For example, {"candidates":[{"fit":{"ship_type_id":602,"modules":[{"type_id":499,"slot_index":0,"charge_type_id":210},{"type_id":8089,"slot_index":1,"charge_type_id":211},{"type_id":499,"slot_index":2}]},"pilot":{"default_skill_level":5,"skill_levels":{}}}]}. Use evaluate_fits with fitted_ammunition for the physical magazines of the workspace revisions.
For Kestrel rack and hold swaps on the three-light-launcher EFT, pass both revision references with the same explicit All 5 pilot. Read metrics.resources.cargo_m3 with CPU and powergrid, metrics.modules for positions and charge IDs, and paper_dps and paper_volley_hp for the damage comparison. Read each revision's cargo for its loose quantities.
For an imported Thanatos with Firbolg squadrons and optional spares in Cargo, use the default fitting metrics with All 5. Compare its issued workspace and revision with the child from set_fighter_active. Read metrics.resources.cargo_m3 and fighter_bay_m3 for the separate holds, fighter_tubes and f_light_slots for deployment, and paper_dps and paper_volley_hp for damage. A cargo overage appears as cargo_m3 in metrics.fitting_issues.

For Vedmak Spoolup Cycles, compare {"spool":{"kind":"spool_scale","amount":0},"candidates":[{"workspace":1,"revision":1,"pilot":{"default_skill_level":5,"skill_levels":{}}},{"workspace":1,"revision":2,"pilot":{"default_skill_level":5,"skill_levels":{}}}]}. Use the registered first active Heavy Entropic Disintegrator I loaded with Tetryon Exotic Plasma M and the child from set_module_spool_cycles. Omit metrics for fitting and read metrics.paper_dps and metrics.paper_volley_hp. Omit spool for full spool or supply unforced spool_scale 0, 0.5 or 1, or cycles 2. The per-module selection takes precedence. Keep reload off.

For an inline All 5 Rupture with kinetic incoming damage, use this request.
{"candidates":[{"fit":{"ship_type_id":629,"modules":[{"type_id":4403},{"type_id":3530}]},"pilot":{"default_skill_level":5,"skill_levels":{}},"incoming_damage_weights":[0,0,100,0]}]}
Use [25,25,25,25] or omit incoming_damage_weights for uniform damage. The result includes armor resonance, effective repair in EHP/s, measured incoming weights and the selected hardener pattern. To compare an independent hardener override, use a registered revision edited with derive_fit's set_reactive_armor_pattern."#
    )]
    async fn evaluate_local_fits(
        &self,
        Parameters(request): Parameters<EvaluateLocalFits>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, rmcp::ErrorData> {
        let result = self.preview.evaluate_local(request, &context.ct).await;
        comparison_reply(&context, result)
    }

    #[tool(
        description = "Convert Pyfa character-editor skill text into a local pilot for evaluate_local_fits. Supply text and an explicit base pilot representing a custom character. Mix exact skill names from en, fr, ja, ko, ru and zh without a language selector. For ambiguous skills, confirm the type ID and use its English name. Use Arabic levels 0–5 or uppercase Roman I–V. Applies prerequisite training and strict dependent clearing in line order. An unlearned skill is represented by effective level 0. Unknown names, invalid lines and oversized inputs fail atomically; unlike Pyfa's editor no partial changes occur. No profile or clipboard is changed."
    )]
    fn import_skill_text(
        &self,
        Parameters(request): Parameters<ImportSkillText>,
    ) -> Result<Json<ImportedSkillText>, Json<Issue>> {
        self.preview
            .import_skill_text(request)
            .map(Json)
            .map_err(Json)
    }

    #[tool(
        description = "Release a finished workspace and its revision handles. Revisions stay in memory until this call or server exit."
    )]
    fn release_workspace(
        &self,
        Parameters(request): Parameters<ReleaseWorkspace>,
    ) -> Result<Json<ReleaseResult>, Json<Issue>> {
        self.preview.release(request).map(Json).map_err(Json)
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for Server {
    async fn call_tool(
        &self,
        mut request: rmcp::model::CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<rmcp::model::CallToolResponse, rmcp::ErrorData> {
        // Existing clients can finish jobs with the old names. Route through
        // the canonical input checks and never let an argument change actions.
        let legacy = match request.name.as_ref() {
            "start_search" => Some("start"),
            "get_job" => Some("get"),
            "cancel_job" => Some("cancel"),
            "release_job" => Some("release"),
            _ => None,
        };
        if let Some(action) = legacy {
            let arguments = request.arguments.get_or_insert_default();
            if arguments.contains_key("operation") {
                return Err(rmcp::ErrorData::invalid_params(
                    "Use search_fits to specify an operation.",
                    None,
                ));
            }
            arguments.insert("operation".into(), action.into());
            request.name = "search_fits".into();
        }
        let call = rmcp::handler::server::tool::ToolCallContext::new(self, request, context);
        self.tool_router.call(call).await
    }

    fn get_tool(&self, name: &str) -> Option<rmcp::model::Tool> {
        #[cfg(not(rufa_bundled_tools))]
        return self.tool_router.get(name).cloned();
        #[cfg(rufa_bundled_tools)]
        self.tool_router.get_tool(name)
    }

    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_instructions("Call describe_environment for supported coverage. Clients reading structuredContent may set the rufa/structuredOnly flag to true in tools/call _meta on evaluate_fits and evaluate_local_fits to omit duplicate success text. Use the player’s language in conversation. Import EFT and skill text as supplied, including mixed languages. Set game_data_language per lookup or export when requested (en, fr, ja, ko, ru, zh). The default is English. Use type IDs to resolve ambiguous translations. Use derive_fit to create or import fits or register a qualified typed fit. Use attach_profile and capture_fit for committed fits. When attach_profile returns managed_live access with effective_fit_capture, use capture_live_fit for the qualified selected Kestrel. Live Kestrel Heat capture requires access.live_kestrel_heat_capture. Live Crystal Kestrel capture requires access.live_crystal_implant_capture. Live projected targeting capture requires access.live_projected_targeting_capture and projected_targeting=true. Live Caracal ammunition capture requires access.live_caracal_ammunition_capture. Live Vexor drone deployment capture requires access.live_vexor_drone_capture. Use evaluate_fits for captured revisions and their Pyfa contexts. Use the fleet input to assign a fit revision and pilot to each named ship, add directed links, and evaluate revision swaps. Use evaluate_local_fits for typed local fits or eligible workspace revisions with explicit pilots. Save tools require an operator-configured managed offline profile or cooperating Pyfa desktop at startup. Release the workspace when you finish.")
    }
}

struct EsiOptions<'a> {
    registration: Option<&'a std::path::Path>,
    remember: Option<&'a str>,
    check_on_start: bool,
}

fn esi_options(
    args: &[OsString],
) -> Result<(&[OsString], EsiOptions<'_>), Box<dyn std::error::Error>> {
    let (remaining, check_on_start) = match args {
        [before @ .., flag] if flag == "--esi-check-on-start" => (before, true),
        args => (args, false),
    };
    let (remaining, esi_remember) = match remaining {
        [previous @ .., registration_flag, _, flag, slot]
            if registration_flag == "--esi-registration" && flag == "--esi-remember" =>
        {
            (
                &remaining[..previous.len() + 2],
                Some(slot.to_str().ok_or("Invalid ESI slot")?),
            )
        }
        _ if check_on_start => {
            return Err(
                "--esi-check-on-start requires --esi-registration PATH --esi-remember SLOT".into(),
            );
        }
        previous => (previous, None),
    };
    let (remaining, registration) = match remaining {
        [previous @ .., flag, path] if flag == "--esi-registration" => {
            (previous, Some(std::path::Path::new(path)))
        }
        previous => (previous, None),
    };
    Ok((
        remaining,
        EsiOptions {
            registration,
            remember: esi_remember,
            check_on_start,
        },
    ))
}

pub fn run(mut args: impl Iterator<Item = OsString>) -> Result<(), Box<dyn std::error::Error>> {
    const USAGE: &str = "Usage: rufa mcp --eve-db PATH [--offline-profile PATH --offline-backup PATH | --live-registration PATH --registration-sha256 HASH] [--esi-registration PATH]";
    let (Some(flag), Some(path)) = (args.next(), args.next()) else {
        return Err(USAGE.into());
    };
    if flag != "--eve-db" {
        return Err(USAGE.into());
    }
    let eve_db = PathBuf::from(path);
    let remaining: Vec<_> = args.collect();
    let (remaining, options) = esi_options(&remaining)?;
    let mut preview = Preview::open(&eve_db)?;
    let mut live = None;
    match remaining {
        [] => {}
        [flag, profile, backup_flag, backup]
            if flag == "--offline-profile" && backup_flag == "--offline-backup" =>
        {
            preview
                .register_offline_deployment(
                    std::path::Path::new(profile),
                    std::path::Path::new(backup),
                )
                .map_err(|issue| format!("{}: {}", issue.code, issue.detail))?;
        }
        [flag, registration, hash_flag, hash]
            if flag == "--live-registration" && hash_flag == "--registration-sha256" =>
        {
            let hash = hash.to_str().ok_or("Invalid registration hash")?;
            let client = LiveClient::launch(std::path::Path::new(registration), hash)
                .map_err(|issue| format!("{}: {}", issue.code, issue.detail))?;
            if client.game_db() != eve_db.canonicalize()? {
                return Err("The registered game database differs from MCP game data.".into());
            }
            live = Some(LiveDesktop::new(client));
        }
        _ => return Err(USAGE.into()),
    };
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async move {
        let esi = options.registration.map(|path| {
            esi::Registration::load(path)
                .and_then(|registration| esi::Esi::launch(registration, options.remember))
        });
        let tool_router = Server::tool_router(esi.as_ref(), options.remember.is_some());
        #[cfg(rufa_bundled_tools)]
        let tool_router = tool_catalog::SessionTools::new(tool_router);
        let server = Server {
            preview: Arc::new(preview),
            tool_router,
            live,
            esi,
            market: Arc::new(market::MarketClient::default()),
            dynamic_items: Arc::default(),
        };
        let (input, output) = stdio();
        serve_mcp(server, input, output, options.check_on_start).await?;
        Ok(())
    })
}

async fn serve_mcp(
    server: Server,
    input: impl tokio::io::AsyncRead + Unpin + Send + 'static,
    output: impl tokio::io::AsyncWrite + Unpin + Send + 'static,
    check_on_start: bool,
) -> Result<(), String> {
    let check = match &server.esi {
        Some(Ok(client)) if check_on_start => {
            Some(client.start_check().map_err(|issue| issue.detail)?)
        }
        _ => None,
    };
    let transport = AsyncRwTransport::<RoleServer, _, _>::new(input, output)
        .with_max_line_length(MAX_INPUT_LINE_BYTES);
    let outcome = match server.serve(transport).await {
        Ok(service) => service
            .waiting()
            .await
            .map(|_| ())
            .map_err(|e| e.to_string()),
        Err(rmcp::service::ServerInitializeError::ConnectionClosed(_)) => Ok(()),
        Err(error) => Err(error.to_string()),
    };
    // Allow a bounded startup refresh to finish saving its result even on early EOF.
    if let Some(task) = check {
        task.await.map_err(|e| e.to_string())?;
    }
    outcome
}
