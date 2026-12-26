use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    sync::Arc,
};

use rmcp::{
    RoleServer, ServerHandler, ServiceExt,
    handler::server::{
        common::FromContextPart, router::tool::ToolRouter, tool::ToolCallContext,
        wrapper::Parameters,
    },
    model::{ProgressNotificationParam, ServerCapabilities, ServerConfig},
    service::RequestContext,
    tool, tool_handler, tool_router,
    transport::stdio,
};
use rufa::preview::ResolveMarketQuotes;
use rufa::preview::{
    AddFitPage, ApplicationProfileOptions, AttachProfile, AttachResult,
    AttributeOverrideComparison, BackupSavedFits, BrowseAddFits, BrowseCatalog,
    BrowseCombatProfiles, BrowseSavedFits, BrowseShipGroups, CaptureFit, CaptureResult,
    CatalogItemDetails, CatalogPage, CatalogView, CombatProfilePage, DamageStatsOptions, DeriveFit,
    DeriveResult, DetectedPyfaProfile, DroneGraphPreferences, Environment, EsiPreferences,
    EstimateFitPrice, EvaluateFits, EvaluateFleet, EvaluateLocalFits, EvaluateRemoteRepairGraph,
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

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct McpAttachProfile {
    /// Absolute path to a Pyfa profile directory containing saveddata.db. Omit for the registered managed profile, otherwise the auto-detected Pyfa profile.
    #[serde(default)]
    save_directory: Option<String>,
}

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
#[cfg_attr(rufa_bundled_tools, allow(dead_code))]
mod guidance;
mod market;
mod public_http;
mod skills;
mod specialists;
mod tool_catalog;
mod wire;
use specialists::*;
use wire::Json;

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

#[derive(Serialize, JsonSchema)]
#[serde(untagged)]
enum FittingResponse {
    Push(esi::PushFittingOutcome),
    Legacy(esi::FittingOutcome),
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
    fn esi(&self) -> Result<&esi::Esi, rmcp::Json<Issue>> {
        match &self.esi {
            Some(Ok(esi)) => Ok(esi),
            Some(Err(issue)) => Err(rmcp::Json(issue.clone())),
            None => Err(rmcp::Json(Issue::new(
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
    Arc::make_mut(&mut schema).insert("title".into(), "CharacterRead".into());
    let selectors = Arc::make_mut(&mut schema)
        .get_mut("anyOf")
        .and_then(serde_json::Value::as_array_mut)
        .expect("character inspection selectors");
    // Each selector rejects additional properties, so include its supported options here.
    for selector in selectors.iter_mut() {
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
    selectors.push(serde_json::json!(
        object_schema::<BrowseSavedCharacters>().as_ref()
    ));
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

fn profile_reader_stopped(_: tokio::task::JoinError) -> rmcp::Json<Issue> {
    rmcp::Json(Issue::new(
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
    Sources(rufa::preview::AnalyzeFits),
    Candidates(EvaluateLocalFits),
    Fleet(EvaluateFleet),
    RemoteRepairGraph(EvaluateRemoteRepairGraph),
    RemoteRepairTimeGraph(EvaluateRemoteRepairTimeGraph),
    Fitting(EvaluateFits),
}

impl<S> FromContextPart<ToolCallContext<'_, S>> for EvaluateRequest {
    fn from_context_part(context: &mut ToolCallContext<S>) -> Result<Self, rmcp::ErrorData> {
        // rmcp already owns the argument tree. Consume it directly instead of
        // deserializing every candidate into a second tree before dispatch.
        let arguments = context.arguments.take().unwrap_or_default();
        Self::decode(serde_json::Value::Object(arguments)).map_err(|error| {
            rmcp::ErrorData::invalid_params(
                format!("failed to deserialize parameters: {error}"),
                None,
            )
        })
    }
}

impl EvaluateRequest {
    fn decode(value: serde_json::Value) -> serde_json::Result<Self> {
        // Select and decode by the same key. Trying untagged alternatives here
        // would discard the selected request's field-level errors.
        type Decode = fn(serde_json::Value) -> serde_json::Result<EvaluateRequest>;
        let forms: [(&str, Decode); 6] = [
            ("sources", |v| serde_json::from_value(v).map(Self::Sources)),
            ("candidates", |v| {
                serde_json::from_value(v).map(Self::Candidates)
            }),
            ("revisions", |v| {
                serde_json::from_value(v).map(Self::Fitting)
            }),
            ("fleet", |v| serde_json::from_value(v).map(Self::Fleet)),
            ("remote_repair_graph", |v| {
                serde_json::from_value(v).map(Self::RemoteRepairGraph)
            }),
            ("remote_repair_time_graph", |v| {
                serde_json::from_value(v).map(Self::RemoteRepairTimeGraph)
            }),
        ];
        let mut selected = forms
            .into_iter()
            .filter(|(key, _)| value.get(*key).is_some());
        let Some((form, decode)) = selected.next() else {
            return Err(serde::de::Error::custom(
                "Supply sources and pilots for fit analysis, candidates for assigned skills, revisions for one metric, or a fleet or remote repair graph.",
            ));
        };
        if let Some((second, _)) = selected.next() {
            return Err(serde::de::Error::custom(format!(
                "Choose one evaluation form. Fields {form} and {second} conflict."
            )));
        }
        if form == "sources" && value.get("metrics").is_some()
            || form == "revisions" && value.get("views").is_some()
        {
            return Err(serde::de::Error::custom(
                "Use sources with pilots and views, or workspace and revisions with pilots and metrics. For DPS use the fitting view and read paper_dps.",
            ));
        }
        if matches!(form, "sources" | "revisions") && value.get("pilots").is_none() {
            return Err(serde::de::Error::custom(
                r#"Supply pilots, for example ["all_5"] or ["captured"] for a saved or live snapshot."#,
            ));
        }
        decode(value)
    }
}

#[derive(JsonSchema)]
#[schemars(untagged)]
enum EvaluateResponse {
    Sources(rufa::preview::Analysis),
    Candidates(LocalEvaluationResult),
    Fleet(FleetEvaluation),
    RemoteRepairGraph(RemoteRepairGraphEvaluation),
    RemoteRepairTimeGraph(RemoteRepairTimeEvaluation),
    Fitting(EvaluationResult),
}

impl rmcp::handler::server::tool::IntoCallToolResult for EvaluateResponse {
    fn into_call_tool_result(self) -> Result<rmcp::model::CallToolResponse, rmcp::ErrorData> {
        match self {
            Self::Sources(report) => Ok(wire::success(report.into_json())),
            Self::Candidates(rows) => Json(rows).into_call_tool_result(),
            Self::Fleet(fleet) => Json(fleet).into_call_tool_result(),
            Self::RemoteRepairGraph(graph) => Json(graph).into_call_tool_result(),
            Self::RemoteRepairTimeGraph(graph) => Json(graph).into_call_tool_result(),
            Self::Fitting(fit) => Json(fit).into_call_tool_result(),
        }
    }
}

#[tool_router(router = remembered_esi_router)]
impl Server {
    #[tool(
        output_schema = object_output::<esi::AttemptStatus>(),
        description = "Resume this slot's remembered EVE account without a browser. A ready startup check supplies the fresh read-only connection without another refresh. Wait while checking. If temporarily unavailable, retry later. If sign-in is required, ask the player to connect again."
    )]
    async fn resume_esi_connection(&self) -> Result<Json<esi::AttemptStatus>, rmcp::Json<Issue>> {
        self.esi()?.resume().await.map(Json).map_err(rmcp::Json)
    }

    #[tool(
        description = "With the player's approval, forget this OS user's selected EVE account, stop its startup check and disconnect its active handle. The player can revoke application consent separately through EVE Online."
    )]
    async fn forget_esi_connection(&self) -> Result<Json<esi::ForgetResult>, rmcp::Json<Issue>> {
        self.esi()?.forget().await.map(Json).map_err(rmcp::Json)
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
            if !matches!(provider, Ok(client) if client.allow_fitting_writes || client.push_enabled())
            {
                router.remove_route("manage_esi_fittings");
            }
        }
        #[cfg(not(rufa_bundled_tools))]
        {
            let push_enabled = matches!(esi, Some(Ok(client)) if client.push_enabled());
            if push_enabled {
                tool_catalog::adapt_push_router(&mut router);
            }
            tool_catalog::publish(&mut router, push_enabled);
        }
        router
    }
}

#[tool_router(router = esi_router)]
impl Server {
    #[tool(
        description = "Start a five-minute EVE sign-in attempt. Present sign_in_url to the player. They open the local Rufa page in a browser on the machine running Rufa, choose access and sign in on EVE Online. Never ask for credentials or callback data. Use get_esi_connection with attempt to check the outcome. The default request reads skills and saved fittings. If remember_grant is true, tell the player that continuing saves read-only access for this OS user. If the operator enables fitting changes, the player can choose that additional access on the local page."
    )]
    fn begin_esi_connection(&self) -> Result<Json<esi::BeginResult>, rmcp::Json<Issue>> {
        self.esi()?.begin().map(Json).map_err(rmcp::Json)
    }

    #[tool(
        input_schema = object_schema::<esi::ConnectionQuery>(),
        output_schema = object_output::<esi::ConnectionResult>(),
        description = r#"Use attempt from begin_esi_connection to check sign-in. Wait while the player signs in. Start again if the attempt expires. A connected result includes the character, granted scopes and connection handle. Use {"operation":"list"} to see this session's active connections in character ID then handle order. Each handle has its own row, even for the same character. Listing reads local state only. Optional startup_check describes the selected remembered account separately. Use an existing active handle first. Otherwise wait while checking, call resume_esi_connection when ready or unchecked, retry later if temporarily_unavailable, or ask the player to sign in if sign_in_required. Pass an active handle to read_esi_character or release_esi_connection. A read can require fresh consent."#
    )]
    fn get_esi_connection(
        &self,
        Parameters(request): Parameters<esi::ConnectionQuery>,
    ) -> Result<Json<esi::ConnectionResult>, rmcp::Json<Issue>> {
        self.esi()?.query(request).map(Json).map_err(rmcp::Json)
    }

    #[tool(
        output_schema = object_output::<esi::AttemptStatus>(),
        description = "Cancel an unfinished EVE sign-in by its attempt handle. For a connected character, use release_esi_connection with the connection handle."
    )]
    fn cancel_esi_connection(
        &self,
        Parameters(request): Parameters<esi::AttemptRequest>,
    ) -> Result<Json<esi::AttemptStatus>, rmcp::Json<Issue>> {
        self.esi()?
            .status(&request.attempt, true)
            .map(Json)
            .map_err(rmcp::Json)
    }

    #[tool(
        output_schema = object_output::<esi::ReadResult>(),
        description = "Supply the connection handle and choose resource skills, fittings, or security_status for the connected EVE character. Skills include trained and active levels. Use trained levels for fit skill requirements. Choose security_status for the unrounded EVE security status in data.security_status under the existing connection. For a supported fitting, serialize one entry from data as a JSON string for derive_fit with operation import and format esi. Check revision.notes for the fitting description when nonempty. Keep the original item flags and quantities. Named Cargo, Vexor DroneBay and Thanatos FighterBay rows can produce esi_named_cargo_preserved, esi_named_drone_bay_preserved and esi_named_fighter_bay_preserved warnings. A Thanatos can have a Drone Damage Amplifier II and carry any of the three Firbolg types in FighterBay and Cargo. Compare the imported revision with evaluate_fits using candidates at All 5. If Rufa reports esi_reauth_required, start a new EVE sign-in."
    )]
    async fn read_esi_character(
        &self,
        Parameters(request): Parameters<esi::ReadRequest>,
    ) -> Result<Json<esi::ReadResult>, rmcp::Json<Issue>> {
        self.esi()?
            .read(request)
            .await
            .map(Json)
            .map_err(rmcp::Json)
    }

    #[tool(
        input_schema = object_schema::<esi::FittingAction>(),
        output_schema = object_output::<esi::FittingOutcome>(),
        description = r#"Manage EVE fittings with a connection that has esi-fittings.write_fittings.v1. Match the character ID and handle from get_esi_connection. Every request includes "connection" and "character_id". For creation add {"action":"preview_post","workspace":1,"revision":1,"loaded_charges":true} for an ESI-exportable revision. Review the body with named EVE locations. For deletion add {"action":"preview_delete","fitting_id":17} or {"action":"preview_delete_all"} (up to 256 fittings). Review every selected ID, name, description and item with the player. Only after approval, send the matching action post, delete (repeat fitting_id) or delete_all with the preview's confirmation on the same connection within five minutes. Use cancel_preview with that confirmation to discard it. Deletion rechecks the selection against EVE and stops on the first failure. Inspect delete_stopped for deleted, refused, unconfirmed and unattempted IDs and the cause. EVE can cache lists and changes are not atomic. To recover a result, repeat only the original confirmation. Check uncertain outcomes in EVE before any new request. No Pyfa credentials or profile writes."#
    )]
    async fn manage_esi_fittings(
        &self,
        Parameters(raw): Parameters<serde_json::Map<String, serde_json::Value>>,
        context: RequestContext<RoleServer>,
    ) -> Result<Result<Json<FittingResponse>, rmcp::Json<Issue>>, rmcp::ErrorData> {
        let client = match self.esi() {
            Ok(client) => client,
            Err(issue) => return Ok(Err(issue)),
        };
        if client.push_enabled() {
            if matches!(
                raw.get("action").and_then(serde_json::Value::as_str),
                Some("post" | "preview_delete" | "preview_delete_all" | "delete" | "delete_all")
            ) {
                return Ok(Err(rmcp::Json(Issue::new(
                    "permission_denied",
                    "action",
                    "One-time fitting push mode allows preview_post with an explicit server, post_status and cancel_preview by review_id. Direct posting and deletion are disabled.",
                    false,
                ))));
            }
            let action: esi::PushFittingAction = parse_action(raw)?;
            return Ok(client
                .manage_push_fittings(&self.preview, action, &context.ct)
                .map(|outcome| Json(FittingResponse::Push(outcome)))
                .map_err(rmcp::Json));
        }
        let action: esi::FittingAction = parse_action(raw)?;
        Ok(client
            .manage_fittings(&self.preview, action, &context.ct)
            .await
            .map(|outcome| Json(FittingResponse::Legacy(outcome)))
            .map_err(rmcp::Json))
    }

    #[tool(
        description = "Release a connection handle and its tokens from this Rufa process. The player can revoke application consent through EVE Online."
    )]
    async fn release_esi_connection(
        &self,
        Parameters(request): Parameters<esi::ConnectionRequest>,
    ) -> Result<Json<esi::ReleaseResult>, rmcp::Json<Issue>> {
        self.esi()?
            .release(&request.connection)
            .await
            .map(Json)
            .map_err(rmcp::Json)
    }
}

#[tool_router(router = esi_refresh_router)]
impl Server {
    #[tool(
        input_schema = object_schema::<esi::RefreshRequest>(),
        description = r#"Get Skills for one linked pilot in a managed offline Pyfa profile. Match character_id and eve_character_id from read_pyfa_characters with include_esi_links=true to the Tranquility connection from get_esi_connection. Use {"operation":"preview","profile":1,"character_id":3,"eve_character_id":123,"connection":"HANDLE"} with your handle. The pilot needs a zero default and known skills. This replaces training with trained levels, clears omitted skills and updates security. Check changes and refresh.security_issue with the player. An empty list clears all skills. To save the latest preview on this connection within five minutes, repeat with operation commit, profile_generation from the attachment, a new operation_id and character_revision as expected_character_revision. Retry that commit to recover a lost receipt. No Pyfa sign-in or EVE writes."#
    )]
    async fn refresh_saved_character(
        &self,
        Parameters(request): Parameters<esi::RefreshRequest>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<rufa::preview::RefreshedCharacter>, rmcp::Json<Issue>> {
        self.esi()?
            .refresh_character(&self.preview, request, &context.ct)
            .await
            .map(Json)
            .map_err(rmcp::Json)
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
    ) -> Result<Json<market::MarketQuotes>, rmcp::Json<Issue>> {
        self.market
            .resolve(self.preview.clone(), request, &context.ct)
            .await
            .map(Json)
            .map_err(rmcp::Json)
    }
}

#[tool_router(router = profile_write_router)]
impl Server {
    #[tool(
        description = guidance::EDIT_ATTRIBUTE_OVERRIDES,
        input_schema = object_schema::<WriteOnly<EditAttributeOverrides>>(),
        output_schema = object_output::<rufa::preview::EditedAttributeOverrides>(),
    )]
    async fn edit_attribute_overrides(
        &self,
        Parameters(WriteOnly(request)): Parameters<WriteOnly<EditAttributeOverrides>>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<rufa::preview::EditedAttributeOverrides>, rmcp::Json<Issue>> {
        self.preview
            .edit_attribute_overrides(request, &context.ct)
            .await
            .map(|result| {
                let AttributeOverrideResult::Edited(edit) = result else {
                    unreachable!("preview or commit returns an edit")
                };
                Json(*edit)
            })
            .map_err(rmcp::Json)
    }

    #[tool(
        description = guidance::EDIT_COMBAT_PROFILES,
        input_schema = object_schema::<CombatChange>(),
        output_schema = object_output::<CombatChanged>(),
    )]
    async fn edit_combat_profiles(
        &self,
        Parameters(request): Parameters<CombatChange>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<CombatChanged>, rmcp::Json<Issue>> {
        match request {
            ProfileChange::Edit(WriteOnly(q)) => self
                .preview
                .edit_combat_profiles(q, &context.ct)
                .await
                .map(|result| {
                    let CombatProfileEditResult::Edit(edit) = result else {
                        unreachable!("preview or commit returns an edit")
                    };
                    ProfileChange::Edit(edit)
                }),
            ProfileChange::Batch(q) => self
                .preview
                .import_combat_profiles(q, &context.ct)
                .await
                .map(Box::new)
                .map(ProfileChange::Batch),
        }
        .map(Json)
        .map_err(rmcp::Json)
    }

    #[tool(
        description = guidance::EDIT_SAVED_CHARACTER,
        input_schema = object_schema::<CharacterChange>(),
        output_schema = object_output::<CharacterChanged>(),
    )]
    async fn edit_saved_character(
        &self,
        Parameters(request): Parameters<CharacterChange>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<CharacterChanged>, rmcp::Json<Issue>> {
        match request {
            ProfileChange::Edit(q) => self
                .preview
                .edit_saved_character_roster(q, &context.ct)
                .await
                .map(Box::new)
                .map(ProfileChange::Edit),
            ProfileChange::Batch(q) => self
                .preview
                .edit_saved_character_skills(q, &context.ct)
                .await
                .map(Box::new)
                .map(ProfileChange::Batch),
        }
        .map(Json)
        .map_err(rmcp::Json)
    }

    #[tool(
        description = guidance::EDIT_SAVED_IMPLANT_SETS,
        input_schema = object_schema::<ImplantChange>(),
        output_schema = object_output::<ImplantChanged>(),
    )]
    async fn edit_saved_implant_sets(
        &self,
        Parameters(request): Parameters<ImplantChange>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<ImplantChanged>, rmcp::Json<Issue>> {
        match request {
            ProfileChange::Edit(q) => self
                .preview
                .edit_saved_implant_set(q, &context.ct)
                .await
                .map(Box::new)
                .map(ProfileChange::Edit),
            ProfileChange::Batch(q) => self
                .preview
                .import_saved_implant_sets(q, &context.ct)
                .await
                .map(Box::new)
                .map(ProfileChange::Batch),
        }
        .map(Json)
        .map_err(rmcp::Json)
    }

    #[tool(
        description = "Duplicate the independent saved Kestrel in the registered offline Pyfa profile. Use profile_generation from the attach_profile access result and the expected source and pilot revisions from capture_fit. Supply fit_id and a unique operation_id. Pyfa's name is the source name plus ' copy'. Copy accepts source names up to 128 UTF-8 bytes and produces names up to 133 bytes. Shorten longer names with rename_saved_fit before copying them again. Duplicate names are allowed. The copy receives independent fit, module and cargo rows, the original notes and shared local pilot. It preserves up to 128 loose Scourge or Inferno Light Missile stacks in order, including repeats and zeros. For a populated copy, recover_save_receipt with apply_to_desktop=true and live_kestrel_cargo_presentation refreshes the browser. Use select_live_fit to open it. It uses Pyfa's Uniform default. This scope requires the qualified 13-row Kestrel including empty slots and a local pilot with default level 3 and Missile Launcher Operation 4. Fits with account associations, additional equipment or command and projection relationships are outside this scope. Retry identical inputs with the same operation_id or call recover_save_receipt after a lost reply. The receipt verifies committed state."
    )]
    async fn copy_saved_fit(
        &self,
        Parameters(request): Parameters<CopySavedFit>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<SaveResult>, rmcp::Json<Issue>> {
        self.preview
            .copy_saved_fit(request, &context.ct)
            .await
            .map(Json)
            .map_err(rmcp::Json)
    }

    #[tool(
        description = "Permanently remove one independent Kestrel, rocket Caracal or archived Vexor from the registered offline Pyfa profile. Select the saved fit_id explicitly, get profile_generation from the attach_profile access result, and pass the expected saved and pilot revisions from capture_fit. Use a unique operation_id. Use the 13-row Kestrel including empty slots and a local pilot with default level 3 and Missile Launcher Operation 4. The hold can contain up to 128 Scourge and Inferno Light Missile stacks. Deletion removes all of its rows, including repeated types and zero quantities. For Caracal and Vexor use capture_fit with combat_profiles=true and built-in All 5. Keep all 17 Caracal rows, empty or with Rocket Launcher I and optional Mjolnir Rockets, including up to 128 cargo stacks. Use high security with fit implants or the new-fit defaults, Uniform and no target. Keep the archived Vexor's 16 rows, loaded rail, cargo and five Hobgoblins in one group. Account associations, projection and command relationships, and unsupported equipment prevent deletion. Delete accepts existing names up to 133 UTF-8 bytes, including generated copy names. A verified protected preimage is written before changing fit rows. The delete receipt records the former saved fit ID and name. Retry identical inputs or call recover_save_receipt after a lost reply. To restore the original fit ID and rows from that receipt, call recover_deleted_fit with the deletion operation ID and a fresh operation ID."
    )]
    async fn delete_saved_fit(
        &self,
        Parameters(request): Parameters<DeleteSavedFit>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<SaveResult>, rmcp::Json<Issue>> {
        self.preview
            .delete_saved_fit(request, &context.ct)
            .await
            .map(Json)
            .map_err(rmcp::Json)
    }

    #[tool(
        description = "Rename the independent saved Kestrel in the registered offline Pyfa profile. Use profile_generation from the attach_profile access result. From capture_fit set expected_source_revision to revision.source.capture.saved_fit_revision and expected_pilot_revision to revision.source.capture.pilot_revision. Supply fit_id, operation_id and a nonempty new name without NUL. The existing name can contain up to 133 UTF-8 bytes. The new name can contain up to 128 UTF-8 bytes. Duplicate names are accepted. The qualified four-launcher Kestrel requires a local pilot at default level 3 with Missile Launcher Operation 4 and no account association. Ordinary capture may include up to 128 loose Scourge or Inferno Light Missile stacks. Rename preserves their order, quantities and row IDs. Custom triggers on fits or miscdata prevent writes. A changed name returns the pre-write backup and durable receipt. Retry identical inputs with the same operation_id or call recover_save_receipt after restart. A matching current name returns unchanged without a backup or receipt."
    )]
    async fn rename_saved_fit(
        &self,
        Parameters(request): Parameters<rufa::preview::RenameSavedFit>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<rufa::preview::RenameSavedFitResult>, rmcp::Json<Issue>> {
        self.preview
            .rename_saved_fit(request, &context.ct)
            .await
            .map(Json)
            .map_err(rmcp::Json)
    }

    #[tool(
        description = "Edit notes for the independent saved Kestrel in the registered offline Pyfa profile. Send profile, fit_id, profile_generation from the attach_profile access result, expected_source_revision and expected_pilot_revision from capture_fit, a new operation_id and explicit notes. Send up to 64 KiB of UTF-8 text, an empty string for empty notes, or null for a SQL NULL note. The edit updates Pyfa's modified time and returns the protected preimage and durable receipt. A matching note returns unchanged without a backup or receipt. Retry identical inputs with the same operation_id or use recover_save_receipt after losing a reply. Read current notes with capture_fit. Close the managed desktop before the edit. Ordinary capture may include up to 128 loose Scourge or Inferno Light Missile stacks. The edit preserves each row."
    )]
    async fn edit_saved_fit_notes(
        &self,
        Parameters(request): Parameters<rufa::preview::EditSavedFitNotes>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<rufa::preview::EditSavedFitNotesResult>, rmcp::Json<Issue>> {
        self.preview
            .edit_saved_fit_notes(request, &context.ct)
            .await
            .map(Json)
            .map_err(rmcp::Json)
    }

    #[tool(
        description = r#"Set a saved Kestrel's incoming damage pattern, target or both in a registered offline Pyfa profile. Use the capacitor example Kestrel with four active Scourge launchers, an active afterburner and shield booster, and a saved custom local character whose effective skills are all level 5. Capture with combat_profiles=true and send its saved_fit_revision and pilot_revision as expected_source_revision and expected_pilot_revision. Send the attached profile, fit_id, profile_generation and a new operation_id. Browse combat profiles by ID and compare their values with evaluate_fits using pilots ["captured"], metrics.kind=profiles and metrics.target or metrics.incoming_damage_weights. For a persisted choice use {"source":"persisted","id":7,"expected_values":{"incoming_damage_weights":[0,0,100,0]}} with expected_values copied from the compared entry's values. Use {"source":"built_in","id":-1} for Uniform, another built-in ID to select that row, or target {"source":"clear"} for No Profile. Omit a side to keep its selection. Close the managed desktop and turn off Use global damage pattern and Factor Reload in Pyfa. A changed selection returns a protected backup and receipt. Retry identical inputs with the same operation_id or use recover_save_receipt after a lost reply. An unchanged selection needs no write or receipt. Recapture with combat_profiles=true to verify both saved IDs and their values."#
    )]
    async fn select_saved_fit_combat_profiles(
        &self,
        Parameters(request): Parameters<rufa::preview::SelectSavedFitCombatProfiles>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<rufa::preview::SelectSavedFitCombatProfilesResult>, rmcp::Json<Issue>> {
        self.preview
            .select_saved_fit_combat_profiles(request, &context.ct)
            .await
            .map(Json)
            .map_err(rmcp::Json)
    }

    #[tool(
        description = r#"Assign one saved pilot by ID to the independent capacitor example Kestrel with four loaded Scourge launchers and all 13 ordered fitting slots in a registered offline Pyfa profile. Close Pyfa and turn off Use global character, Use global damage pattern and Factor Reload. The fit uses nullsec, character implants, Uniform incoming damage and no target. Both pilots must be local custom Omega characters with no account association or implants, default skill level zero, and nonzero levels limited to Missile Launcher Operation, Light Missiles and Drones. Use profile_generation from the attach_profile access result. Call capture_fit for the fit, using revision.source.capture.saved_fit_revision as expected_source_revision and pilot_revision as expected_pilot_revision. Choose the destination ID with read_pyfa_characters, then inspect the character by ID, for example {"profile":1,"character_id":6,"include_selection_revision":true}. Send that ID and selection_revision as character_id and expected_selection_revision, alongside profile, fit_id and a unique operation_id. A changed assignment returns a protected backup and durable receipt identifying the selected pilot. An already selected ID returns unchanged. Retry identical inputs or call recover_save_receipt after a lost reply. Check saved_revision_status, recapture the fit to verify pilot_id, then evaluate that revision with pilots ["captured"] for its fitted damage."#
    )]
    async fn select_saved_fit_pilot(
        &self,
        Parameters(request): Parameters<rufa::preview::SelectSavedFitPilot>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<rufa::preview::SelectSavedFitPilotResult>, rmcp::Json<Issue>> {
        self.preview
            .select_saved_fit_pilot(request, &context.ct)
            .await
            .map(Json)
            .map_err(rmcp::Json)
    }

    #[tool(
        description = "To save a new Caracal to a registered offline profile, use an untouched bare revision from derive_fit create or a rocket Caracal imported from EFT, DNA, a fitting link or offline ESI. You can save an edit or fork of an import. Check its title, notes, high slots, cargo and import issues first. Only Rocket Launcher I with optional Mjolnir Rocket and Mjolnir Rocket cargo are supported. Call inspect_pyfa_preferences with include_new_fit_defaults=true. Use mode create_new and pass new_fit_defaults.pilot_id, set expected_pilot_revision to new_fit_defaults.pilot_revision, and set expected_settings_revision to new_fit_defaults.settings_revision, alongside profile, profile_generation, workspace, revision and operation_id. The saved title and any ESI description come from the selected revision. New fits use All 5, null security and empty character implants. The receipt records new_fit and its protected preimage without copied_from. Use browse_saved_fits for its ID and capture_fit with combat_profiles=true to inspect it. Open the saved fit in Pyfa's Ship Browser. A requested offline open remains pending because Rufa cannot confirm manual opening. For a named Kestrel copy, capture all 13 saved positions and change high slot 0 from charge 210 to 211 or edit the cargo offline. The copy gets new creation dates and uses Uniform incoming damage. For a named Caracal copy use all 17 saved positions, a rocket-only loadout, All 5, Uniform and no target. Keep high security with fit implants or Pyfa's new-fit defaults with null security and empty character implants. To edit loose Scourge or Inferno Light Missiles on the four-launcher Kestrel, use a registered offline profile, mode create, all 13 saved positions and the custom default level 3 pilot with Missile Launcher Operation IV. Use add_cargo or set_cargo_quantity on 210 or 211. They affect the first matching stack. Setting zero removes it. Keep the charges or also switch launcher 0 from 210 to 211. Save supports 256 cargo changes since capture across forks. Replay the same edits in order for an identical retry. Recapture its saved_fit_id. To open a copy with loose missiles, request open_after_save=true, finish desktop edits, then recover its receipt on managed Pyfa with live_kestrel_cargo_presentation. For Caracal, use capture_fit with combat_profiles=true. Keep installed Rocket Launcher I and optional Mjolnir Rocket cargo. A candidate can change launchers between active, online and offline, load or unload Mjolnir Rocket and move launchers within the high rack. On a managed desktop check live_caracal_copy and, for new-fit defaults, live_caracal_defaults. For automatic opening use local settings and non-null Notes with LF line breaks. For the archived Vexor, use a registered offline profile, capture_fit with combat_profiles=true and derive_fit to change drone deployment between zero and five. Create keeps the 16 physical rows, loaded railgun, carried rounds and built-in All 5 pilot. To present the verified Vexor copy, start the matching managed desktop and recover the same operation ID with apply_to_desktop=true. For the qualified Crystal Kestrel, use a registered offline profile and capture_fit with crystal_implants=true from its committed character-source state. Create a named copy of that revision or of the fit-local graph produced by adding High-grade Crystal Omega (20161). The receipt records copied_from and crystal_implant_source. Use capture_fit with crystal_implants=true to reopen the saved ID, and use evaluate_fits with the captured pilot and metrics.kind shield_repair. Open the saved Crystal copy manually from the Ship Browser in Pyfa. For an eligible live-derived Kestrel candidate set mode to replace and supply the expected_effective_revision from the live capture plus the source and pilot revisions from its save_base. Replacement keeps the active fit name and ID and supports 210 or 211 in the first launcher. For captured candidates use the attached profile, registered profile_generation, workspace, revision, source_fit_id and the source and pilot revisions from the capture. The server operator selects the offline profile or managed Pyfa desktop at startup. Retry identical inputs with the same operation_id. Changing open_after_save or any command input with that operation ID returns a conflict. A committed receipt identifies the saved fit and verified pre-write backup. Caracal, Vexor and Crystal copies also report copied_from. Check desktop_visibility and open_action separately. With an offline save, a requested open stays pending. Recover uncertain outcomes with recover_save_receipt. Use the same operation ID to present a supported copy after releasing the workspace. The candidate stays in its workspace if the save fails."
    )]
    async fn save_fit(
        &self,
        Parameters(request): Parameters<SaveFitRequest>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<SaveResult<rufa::preview::ScopedSaveReceipt>>, rmcp::Json<Issue>> {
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
            .map_err(rmcp::Json);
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
        .map_err(rmcp::Json)
    }

    #[tool(
        description = "Verify a durable receipt after restart or an uncertain save. Supply the attached profile, registered profile_generation and operation_id. Recovery needs no workspace and never repeats the write. If a Kestrel copy reports saved_revision_changed after an upgrade, Pyfa may have added pilot skills. Use capture_fit with saved_fit_id to check the current fit and pilot before another save. For metadata edits inspect capture_fit. For a new Caracal or Crystal copy open saved_fit_id manually in Pyfa's Ship Browser. Inspect a Crystal copy with crystal_implants=true. To present a supported fit attach to the same managed desktop profile and set apply_to_desktop=true. Pyfa selects the verified fit when the receipt has open_after_save=true. Otherwise only the Ship Browser refreshes. Finish pending edits, keep local pilot and damage choices, and use non-null Notes with LF line breaks for opening. Check attach_profile access flags for restored fits (live_restored_caracal_presentation, live_restored_vexor_presentation or live_restored_kestrel_presentation for loose missiles). For copies check live_vexor_copy_presentation, live_caracal_copy plus live_caracal_defaults for new-fit settings, or live_kestrel_cargo_presentation for loose missiles. Check the active ID with inspect_live_tabs, then compare capture_live_fit with capture_fit."
    )]
    async fn recover_save_receipt(
        &self,
        Parameters(request): Parameters<RecoverSaveReceipt>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<SaveResult<rufa::preview::ScopedSaveReceipt>>, rmcp::Json<Issue>> {
        if let Some(desktop) = &self.live {
            return desktop
                .recover(&self.preview, request, &context.ct)
                .await
                .map(Json)
                .map_err(rmcp::Json);
        }
        self.preview
            .recover_save_receipt_scoped(request, &context.ct)
            .await
            .map(Json)
            .map_err(rmcp::Json)
    }

    #[tool(
        description = "Recover a qualified deleted fit from an attested receipt in the registered offline profile. A rocket Caracal, Kestrel with loose missiles or archived Vexor needs the deletion receipt for that exact fit. A copy or restore receipt cannot authorize recovery. Restore preserves cargo IDs, order, duplicates and zero quantities. A Kestrel with an empty hold also accepts a qualified create or replacement receipt. Use recover_save_receipt to verify Crystal copy receipts. Supply the attached profile, matching profile_generation, original_operation_id, a fresh operation_id and explicit open_after_save. Rejects existing IDs, changed pilot or settings, unattested backups and conflicts. Retry identical inputs with the same operation_id. Recovery preserves unrelated fits and returns its durable receipt. With open_after_save=true the receipt records a pending open. Reattach to the same profile in managed Pyfa, then call recover_save_receipt with the restore operation ID and apply_to_desktop=true. Check access.live_restored_caracal_presentation for a Caracal, access.live_restored_vexor_presentation for a Vexor and access.live_restored_kestrel_presentation for a Kestrel with loose missiles. Follow manual guidance for unsafe Notes. With open_after_save=false presentation refreshes only the Ship Browser."
    )]
    async fn recover_deleted_fit(
        &self,
        Parameters(request): Parameters<RecoverDeletedFit>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<SaveResult>, rmcp::Json<Issue>> {
        if self.live.is_some() {
            return Err(rmcp::Json(Issue::new(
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
            .map_err(rmcp::Json)
    }

    #[tool(
        description = r#"Clear every cached market price in one Pyfa profile, including items outside the selected fit. Preview with {"operation":"preview","profile":1}. Check rows_before. Stop here to cancel. To confirm deletion in a managed offline profile, use operation commit with profile, profile_generation from attach_profile, cache_revision as expected_cache_revision and a unique operation_id. Empty caches return unchanged without a backup. Retry an identical commit to recover the protected backup receipt. current_rows includes prices added since that commit, which survive retry. Verify a saved fit with estimate_fit_price using quote_source pyfa_cache. No provider is contacted."#
    )]
    async fn clear_price_cache(
        &self,
        Parameters(request): Parameters<ClearPriceCache>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<PriceCacheClear>, rmcp::Json<Issue>> {
        self.preview
            .clear_price_cache(request, &context.ct)
            .await
            .map(Json)
            .map_err(rmcp::Json)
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
    ) -> Result<Json<LiveTabs>, rmcp::Json<Issue>> {
        let desktop = self.live.as_ref().ok_or_else(|| {
            rmcp::Json(Issue::new(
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
            .map_err(rmcp::Json)
    }

    #[tool(
        description = "Select a fit in managed Pyfa when live_fit_selection is true. Supply profile, profile_generation, fit_id and selection_token from inspect_live_tabs and the saved browser. Supports a bare Herald or the filled Kestrel with active 1MN Afterburner I, Small Shield Booster I and four Light Missile Launcher I loaded with Scourge. Its Ballistic Control System I, Damage Control I, Cap Recharger I and Small Shield Extender I are online and its rigs are empty. With access.live_kestrel_copy_selection, a Kestrel without projections may also use Inferno in its first launcher, an explicit Uniform damage pattern or both. With access.live_kestrel_missile_cargo, that local Kestrel can also carry up to 128 loose Scourge or Inferno Light Missile stacks. Use receipt.saved_fit_id to open a saved copy. Both hulls use a saved default-3 pilot without implants or Alpha caps. Pyfa selects an existing tab or opens a new one. The active fit needs no dispatch. To switch, finish pending editors and disable global pilot and damage pattern overrides. Selection refuses a NULL notes rewrite. Retry the same token and fit ID after a lost reply. For a stale token or unconfirmed presentation, call inspect_live_tabs."
    )]
    async fn select_live_fit(
        &self,
        Parameters(request): Parameters<SelectLiveFit>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<SelectedLiveFit>, rmcp::Json<Issue>> {
        let desktop = self.live.as_ref().ok_or_else(|| {
            rmcp::Json(Issue::new(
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
            .map_err(rmcp::Json)
    }

    #[tool(
        description = "Diagnose a managed Pyfa session when attach_profile reports access.live_logging. Use its profile and profile_generation with action inspect to read the effective debug flag, Development Tools menu visibility, logging level, paths and file mode. In normal mode Error triggers file output. In debug mode the level controls the console and all levels go to the file. Use action dump_logs only when the user asks to write the local log and dump_allowed is true. It runs Pyfa's Dump All Logs and can persist sensitive diagnostics, including buffered entries. Repeating this action adds another Critical record. Check the local file before retrying an uncertain request. No log contents are returned."
    )]
    async fn manage_live_logging(
        &self,
        Parameters(request): Parameters<ManageLiveLogging>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<LiveLogging>, rmcp::Json<Issue>> {
        let desktop = self.live.as_ref().ok_or_else(|| {
            rmcp::Json(Issue::new(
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
            .map_err(rmcp::Json)
    }

    #[tool(
        description = "Read Undo and Redo availability, current command index and next command names for the selected fit in managed Pyfa. Use the attached profile and profile_generation when live_fit_history is true. With access.live_history_commands, set include_commands=true for up to 100 stored commands, oldest first, including undone entries. Match current_index to the zero-based position in this snapshot. Compare command_type and replacement_operation_id when names repeat. If the list exceeds the 16 KiB desktop reply limit, omit include_commands for the summary. An eligible Rufa Kestrel replacement has an undo_target or redo_target with its original replacement_operation_id and a token for step_live_history."
    )]
    async fn inspect_live_history(
        &self,
        Parameters(request): Parameters<InspectLiveHistoryRequest>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<LiveHistory>, rmcp::Json<Issue>> {
        let desktop = self.live.as_ref().ok_or_else(|| {
            rmcp::Json(Issue::new(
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
            .map_err(rmcp::Json)
    }

    #[tool(
        description = "Undo or redo one eligible first-launcher charge replacement on the active Kestrel when attach_profile reports access.step_replacement_history as true. Supply profile and step with profile_generation, fit_id, direction, target from the corresponding inspect_live_history target's token, expected_effective_revision from capture_live_fit, and a new operation_id. An exact retry returns the durable receipt. Recover a lost reply with recover_save_receipt. If presentation is unconfirmed, reselect and capture the current fit."
    )]
    async fn step_live_history(
        &self,
        Parameters(request): Parameters<StepLiveHistory>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<SteppedLiveHistory>, rmcp::Json<Issue>> {
        let desktop = self.live.as_ref().ok_or_else(|| {
            rmcp::Json(Issue::new(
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
            .map_err(rmcp::Json)
    }

    #[tool(
        description = "Capture the active, visible Pyfa fit from the cooperating Pyfa desktop into an immutable workspace revision. Supply the attached profile and profile_generation from the attach_profile access result. Omit workspace to create one. Enable Pyfa's Ammo, Base Name and State columns and close open editors. Retry desktop_busy after the view refreshes. The four-launcher Kestrel supports Scourge (210) or Inferno (211) in its first launcher, nullsec defaults and the custom pilot with default level 3 and Missile Launcher Operation at 4 or 5. With access.live_kestrel_missile_cargo, the same Kestrel may carry up to 128 loose Scourge or Inferno Light Missile stacks. Read revision.cargo in physical order, including duplicate and zero stacks. For copies with cargo use capture_fit and a registered offline profile. A temporary change from 4 to 5 includes its active and saved levels in pilot_skill_edits. Compare with pilots [\"captured\"] and metrics omitted. With access.live_kestrel_heat_capture, enable the Heat column and select the Kestrel with only three Light Missile Launcher I loaded with Scourge Light Missile in high slots 0 through 2, active or overheated. Compare with pilots [\"captured\"] and metrics.kind rack_heat. Overload and Undo in Pyfa, then capture again in the same workspace. Heat revisions support read-only comparison. With access.live_crystal_implant_capture, select the Implant pane of the high-security Crystal Kestrel with four active Light Missile Launcher I loaded with Scourge Light Missiles, medium slots 0–3 holding active 439 and 399 and online 1195 and 377, online 12274 and 2046 in low slots 0–1, empty rigs and a custom saved All 5 pilot. Keep six active High-grade Crystals on the fit and the same clone implants with Omega disabled. Capture preserves both lists and the selected source. Use the stock Implant radio and Undo to change source, then capture again in the same workspace. Compare with pilots [\"captured\"] and metrics.kind shield_repair. With access.live_caracal_ammunition_capture, capture a selected Caracal with zero to five Rocket Launcher I in physical high slots, active, online or offline, with optional Mjolnir Rocket charges and cargo. Compare the Caracal with pilots [\"captured\"]. Omit metrics for fitting resources and paper damage, or use metrics.kind fitted_ammunition for magazines. With access.live_vexor_drone_capture, capture the archived Vexor with offline Damage Control I, 10MN Afterburner I and Dual 150mm Railgun I in the first positions of their racks. Load Antimatter Charge M in the rail and carry a separate stack of 200 rounds. Keep one stack of five Hobgoblin I, all stowed or deployed. Recapture in the same workspace after changing drone deployment in Pyfa. Compare with pilots [\"captured\"] and metrics omitted. The three-launcher Kestrel, Caracal and Vexor use built-in All 5, high security, fit implants, default combat profiles, Factor Reload off and global overrides off. With access.live_caracal_defaults the Caracal can also use Pyfa's new-fit defaults, null security and empty character implants. With those defaults a bare Caracal supports only fitted_ammunition. With access.live_projected_targeting_capture, set projected_targeting=true for the capacitor example Kestrel with built-in All 5, high security, fit implants and default combat settings. In Pyfa, select the Projected pane and show State, Base Name, Ammo and Projection Range. Capture zero or one uncharged Target Painter II (19806), active or disabled, with range unset or 10000 m. Change the projection or Undo in Pyfa and capture again in the same workspace. Compare with pilots [\"captured\"] and metrics.kind revision_incoming_targeting. These revisions support read-only comparison. For Vexor evaluation use fitting metrics only. Except for projected targeting, pass workspace and revision to read_pyfa_characters.fit_requirements for training with a preset or committed pilot."
    )]
    async fn capture_live_fit(
        &self,
        Parameters(request): Parameters<CaptureLiveFitRequest>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<CaptureResult>, rmcp::Json<Issue>> {
        let desktop = self.live.as_ref().ok_or_else(|| {
            rmcp::Json(Issue::new(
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
        result.map(Json).map_err(rmcp::Json)
    }
}

#[tool_router(router = shared_tool_router)]
impl Server {
    #[tool(
        description = guidance::BROWSE_CATALOG,
        input_schema = object_schema::<CatalogRequest>(),
        output_schema = object_output::<CatalogResponse>(),
    )]
    async fn browse_catalog(
        &self,
        Parameters(request): Parameters<CatalogRequest>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<CatalogResponse>, rmcp::Json<Issue>> {
        use CatalogBrowser as View;
        use CatalogRequest as Request;
        use CatalogResponse as Response;
        let preview = &self.preview;
        match request {
            Request::Search(query) if query.view == CatalogView::Market => preview
                .search_market_catalog(query, context.ct)
                .await
                .map(Response::Search),
            Request::Search(query) => preview.browse_catalog(query).map(Response::Search),
            Request::List(items) => preview
                .inspect_catalog_items(items, &context.ct)
                .map(Response::List),
            Request::Exact(item) => preview
                .inspect_catalog_item(item, context.ct)
                .await
                .map(Box::new)
                .map(Response::Exact),
            Request::Browse(View::ShipGroups(query)) => preview
                .browse_ship_groups(query, context.ct)
                .await
                .map(Response::Ships),
            Request::Browse(View::MarketGroups(query)) => {
                preview.browse_market_groups(query).map(Response::Market)
            }
            Request::Browse(View::Items(query)) => preview
                .browse_market_items_cancellable(query.into(), context.ct)
                .map(Response::Items),
            Request::Browse(View::Recent(query)) => preview
                .browse_recent_market_items(query)
                .map(Response::Recent),
        }
        .map(Json)
        .map_err(rmcp::Json)
    }

    #[tool(
        description = guidance::READ_COMBAT_PROFILES,
        input_schema = object_schema::<CombatRead>(),
        output_schema = object_output::<CombatResponse>(),
    )]
    async fn read_combat_profiles(
        &self,
        Parameters(request): Parameters<CombatRead>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<CombatResponse>, rmcp::Json<Issue>> {
        match request {
            CombatRead::List(q) => self
                .preview
                .browse_combat_profiles(q)
                .map(CombatResponse::List),
            CombatRead::Export {
                profile,
                kind,
                view: ExportView::Export,
            } => self
                .preview
                .export_combat_profiles(ExportCombatProfiles { profile, kind }, context.ct)
                .await
                .map(CombatResponse::Export),
            CombatRead::Inspect { profile, kind, id } => self
                .preview
                .edit_combat_profiles(
                    EditCombatProfiles::Inspect { profile, kind, id },
                    &context.ct,
                )
                .await
                .map(|result| {
                    let CombatProfileEditResult::Inspect { kind, row } = result else {
                        unreachable!("inspect returns one row")
                    };
                    CombatResponse::Inspect { kind, row }
                }),
        }
        .map(Json)
        .map_err(rmcp::Json)
    }

    #[tool(
        description = guidance::READ_ATTRIBUTE_OVERRIDES,
        input_schema = object_schema::<OverrideRead>(),
        output_schema = object_output::<OverrideResponse>(),
    )]
    async fn read_attribute_overrides(
        &self,
        Parameters(request): Parameters<OverrideRead>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<OverrideResponse>, rmcp::Json<Issue>> {
        match request {
            OverrideRead::Grid { profile, page } => {
                let preview = Arc::clone(&self.preview);
                tokio::task::spawn_blocking(move || {
                    preview.browse_market_items_cancellable(page.overrides(profile), context.ct)
                })
                .await
                .map_err(profile_reader_stopped)?
                .map(OverrideResponse::Grid)
            }
            OverrideRead::Export {
                profile,
                view: ExportView::Export,
            } => self
                .preview
                .edit_attribute_overrides(EditAttributeOverrides::Export { profile }, &context.ct)
                .await
                .map(|result| {
                    let AttributeOverrideResult::Exported(export) = result else {
                        unreachable!("export returns CSV")
                    };
                    OverrideResponse::Export(export)
                }),
        }
        .map(Json)
        .map_err(rmcp::Json)
    }

    #[tool(
        description = guidance::READ_IMPLANT_SETS,
        input_schema = object_schema::<ImplantRead>(),
        output_schema = object_output::<ImplantResponse>(),
    )]
    async fn read_implant_sets(
        &self,
        Parameters(request): Parameters<ImplantRead>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<ImplantResponse>, rmcp::Json<Issue>> {
        match request {
            ImplantRead::List(q) => self
                .preview
                .browse_saved_implant_sets(q)
                .map(ImplantResponse::List),
            ImplantRead::Inspect(q) => self
                .preview
                .inspect_saved_implant_set(q)
                .map(ImplantResponse::Inspect),
            ImplantRead::View(ImplantView::Builtin(q)) => self
                .preview
                .browse_builtin_implant_sets(q)
                .map(ImplantResponse::Builtin),
            ImplantRead::View(ImplantView::Export(q)) => self
                .preview
                .export_saved_implant_sets(q, context.ct)
                .await
                .map(ImplantResponse::Export),
        }
        .map(Json)
        .map_err(rmcp::Json)
    }

    #[tool(
        description = "Show the engine, supported inputs, metrics, resource_fields, validation status and the default attachment path (detected_pyfa_profile, managed registration first) before evaluating fits. implementation.pyfa identifies the target Pyfa release, EVE client build and game database dump time in Unix seconds. Use resource_fields to identify the fitting resource values in each result."
    )]
    fn describe_environment(&self) -> Json<Environment> {
        Json(self.preview.describe())
    }

    #[tool(
        description = "Attach a Pyfa profile by absolute save_directory, or omit save_directory to attach the configured managed profile or, without registration, the auto-detected profile (typically ~/.pyfa). Use its profile handle with browse_saved_fits or capture_fit for committed saved data, schema 51. access.mode is managed_offline for the operator's matching offline profile, managed_live for the matching desktop with negotiated capability flags, or committed_only with an issue explaining the limitation. When present, pass access.startup_language.ui_locale and game_data_language to browse_catalog with view=ship_groups. Use game_data_language alone for Market searches in browse_catalog. Reuse access.profile_generation for guarded saves or live requests. The actions recheck the registration and applicable guards."
    )]
    fn attach_profile(
        &self,
        Parameters(request): Parameters<McpAttachProfile>,
    ) -> Result<Json<AttachProfileResponse>, rmcp::Json<Issue>> {
        let save_directory = match request.save_directory {
            Some(dir) => dir,
            None => self
                .preview
                .detected_pyfa_profile()
                .map(|profile| profile.save_directory)
                .ok_or_else(|| {
                    rmcp::Json(Issue::new(
                        "profile_not_detected",
                        "save_directory",
                        "No Pyfa profile was auto-detected. Supply save_directory pointing to the directory containing saveddata.db (typically ~/.pyfa).",
                        false,
                    ))
                })?,
        };
        let request = AttachProfile { save_directory };
        if let Some(desktop) = &self.live {
            let mut result = AttachProfileResponse::from(
                desktop
                    .attach_profile(&self.preview, request)
                    .map_err(rmcp::Json)?,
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
            .map_err(rmcp::Json)
    }

    #[tool(
        input_schema = object_schema::<SavedFitsRequest>(),
        output_schema = object_output::<SavedFitsResponse>(),
        description = r#"Find committed saved fits in an attached Pyfa profile. Omit mode for ID-ordered pages with filters for hull, words in the fit or hull name, or stored modules. For Pyfa Command Fits try {"profile":1,"module_filter":{"kind":"command_bursts"}}. The module filter includes projected and offline rows and reports matching invalid hull IDs. Continue with next_after_id even after an empty page. unresolved_name_matches counts potential matches in omitted oversized names. To check a saved collection, keep the fit_id and any issue from each capture_fit. Evaluate successful captures with the captured pilot and release their workspaces. A null ship_name can indicate a missing or non-hull type. Check browse_catalog by type_id to distinguish unknown_type from a known type outside the capture scope.
Use {"profile":1,"mode":"command_sources","fit_id":1} for a recipient's saved Command Fits and Generic Links, including disabled rows. One snapshot. Over 100 of either kind or a link type over 4096 UTF-8 bytes returns resource_limit without partial results. Keep missing_fit and unknown link types separate. Add "include_layouts":true for the fitted Kestrel and up to five linked two-burst Vultures with optional Shield Command Mindlink, at most eight links total. Use nonblank titles up to 128 UTF-8 bytes, built-in All 5, high security, fit implants, Uniform damage and no target. Pass each layout's title and fit to derive_fit operation register in one workspace. These typed revisions have no save base. For evaluate_fits map saved IDs to participants, use each returned pilot and copy active for each command_boost. Only shield_harmonizing with strength 0 to 5 maps to generic_command_boost with strength, mindlink and active on a supported Kestrel.
Use {"profile":1,"mode":"recent"} for Pyfa's first 50 Recent Fits sorted by stored modified time and legacy timestamp descending. It keeps unresolved and known non-hull types. Use {"profile":1,"mode":"title_pattern","text":"Kestrel","game_data_language":"ja"} for Pyfa title search with Japanese hull names. It takes the first 100 title matches by ID and orders them by English ship group, selected hull name and full saved title. Only * acts as a wildcard. Use game_data_language from attach_profile access.startup_language for managed Pyfa, pyfa_item_name_locale from inspect_pyfa_preferences for a saved profile, or omit for English. The result gives invalid hull IDs and normal Pyfa publication for admitted rows. Both views report modified_source. Titles and notes above 4096 UTF-8 bytes are omitted with a flag.
Use {"profile":1,"mode":"add_fits","text":"Patrol INS"} for Pyfa's Add Fit chooser. Each whitespace-separated token must match the saved title, localized hull name or Pyfa short name, ignoring case. Page by next_after_id. Each call scans up to 1000 rows in a fresh committed snapshot. The page limit includes fit IDs for unresolved types in invalid_hull_fit_ids. Known unpublished and non-ship types remain eligible. Always omit excluded fit IDs. Omit staged IDs when the query is blank. A nonblank search can show staged fits again. Add removes rows from current choices and stages distinct IDs in displayed row order. Remove restores rows even if they miss the current query. After changes, stable-sort each list by ship_name and name in Unicode order, preserving insertion order for ties. name_oversize and unresolved_name_matches flag omitted titles that can affect ordering or matching. Use capture_fit to open a supported result by fit_id."#
    )]
    async fn browse_saved_fits(
        &self,
        Parameters(request): Parameters<SavedFitsRequest>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<SavedFitsResponse>, rmcp::Json<Issue>> {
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
        .map_err(rmcp::Json)
    }

    #[tool(
        description = guidance::READ_PYFA_CHARACTERS,
        input_schema = character_inspection_schema(),
        output_schema = object_output::<CharacterResponse>(),
    )]
    async fn read_pyfa_characters(
        &self,
        Parameters(request): Parameters<CharacterRead>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<CharacterResponse>, rmcp::Json<Issue>> {
        let request = match request {
            CharacterRead::List(query) => {
                return self
                    .preview
                    .browse_saved_characters(query)
                    .map(CharacterResponse::List)
                    .map(Json)
                    .map_err(rmcp::Json);
            }
            CharacterRead::Inspect(request) => request,
        };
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
                rmcp::Json(Issue::new(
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
                Json(CharacterResponse::Inspect(Box::new(
                    CharacterInspectionResponse {
                        character,
                        security_status,
                    },
                )))
            })
            .map_err(rmcp::Json)
    }

    #[tool(
        description = "Inspect persisted Pyfa preferences for an attached Pyfa profile. fitting reports the global pilot and incoming damage switches, new-fit implant source, reload factor, strict skill levels and default spool scale. The capture and evaluation tools enforce their own setting scopes. Locale fields describe saved choices. For the managed desktop's startup selectors see attach_profile. price_includes reports cargo, drones and fighters together, and implants and boosters together. To apply cargo.value to a workspace estimate, pass it as include_cargo to estimate_fit_price. Saved estimates read the switches from the attached profile. context_actions gives the eight menu visibility switches. stat_view_modes gives saved pane modes, and requested_stat_views lists the classes Pyfa requests on startup. market_meta_filters gives each saved Market & Prices meta-filter selection and its English label. When entering Charges from a group and returning without clicks, marketMGSearchMode.value.selection 0 keeps meta_group_ids, 1 omits them only in Charges, and 2 omits them in both views. This assumes marketMGMarketSelectMode and marketMGEmptyMode are 0. Apply the filters explicitly to browse_catalog with view=items. Set include_general_controls to true for the General page checkboxes for racks, tooltips, new tabs, Omega icons, charge changes and mutated names. additions_tab_labels reports the saved General choice for extra information in Additions tab titles (none, active or all). rack_labels_enabled reports whether Show Rack Labels can be changed in Pyfa. Set include_reopen_fits to true for the saved checkbox and ordered remembered fit IDs (4 KiB, 64 IDs). Use inspect_live_tabs for the current notebook. Send {\"profile\":1,\"include_network_access\":true} for the saved Network access choices. network_access reports the enabled, eve_servers and pricing_updates checkboxes even when the global checkbox is off. eve_allowed and pricing_allowed require both the global and corresponding checkbox. Set include_proxy_settings=true for the saved proxy mode and field presence without addresses or credentials. Direct ignores saved authentication. Automatic depends on host detection. Manual blocks Rufa market refresh even if pricing_allowed is true. Cached quotes remain available. Set include_esi_settings=true for Pyfa’s saved ESI page and export switches. Use esi_settings.export_charges.value as loaded_charges on export_fit for ESI. Pyfa starts its sign-in server only for automatic login on Tranquility. The expiration checkbox reopens checked even if the saved setting is false. These preferences do not change Rufa connections. Send {\"profile\":1,\"include_damage_stats_options\":true} for the saved Damage Stats choices. For the registered All 5 Kestrel missile_time_graph, pass damage_stats_options.apply_projected_items.value as apply_projected. When ignore_target_resists.value is true, pass [0,0,0,0] as target_resistances. When false, pass the chosen target's resistance fractions in EM, thermal, kinetic and explosive order. Send {\"profile\":1,\"include_application_profile_options\":true} for Application Profile's independent choices. Use application_profile_options.ignore_target_resists.value to choose zero or the target's resistance fractions for application_profile. The supported Kestrel has no projected effects, so apply_projected_effects reports the saved switch only. Set include_drone_graph_options=true to read drone_graph_options. Pass mode.value, ignore_lock_range.value and ignore_drone_control_range.value together as drone_options for an Ishtar target_damage_graph. files.graphSettings identifies the saved file or its absence. Other fields cover HTML export and update notification. Values identify a persisted key or the Pyfa default. File hashes identify the snapshots. Set include_new_fit_defaults=true for the registered offline profile's new Caracal pilot and effective defaults, with pilot and settings revisions for save_fit mode create_new. The default HTML path uses the attached directory. Unsupported or corrupt settings and selected text over 4096 UTF-8 bytes return a typed issue."
    )]
    fn inspect_pyfa_preferences(
        &self,
        Parameters(request): Parameters<InspectPyfaPreferencesRequest>,
    ) -> Result<Json<PyfaPreferencesResponse>, rmcp::Json<Issue>> {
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
            .map_err(rmcp::Json)?;
        let new_fit_defaults = request
            .include_new_fit_defaults
            .then(|| self.preview.new_fit_defaults_for_mcp(&snapshot.preferences))
            .transpose()
            .map_err(rmcp::Json)?;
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
        description = "Capture a committed saved fit and pilot from an attached profile into an immutable workspace revision. Supply profile and fit_id. Omit workspace to create one. Use pilots [\"captured\"] in evaluate_fits to use the saved pilot. For a saved Pacifier, set combat_profiles=true. Fit only one active Small Shield Booster I in medium slot 0. Use a local All 5 pilot, high security, Fit as the implant source with no fit implants, Uniform damage, no target, Strict Skill Levels on, global overrides and Factor Reload off. Read revision.pilot_security and compare shield_repair with evaluate_fits. For an ordinary Kestrel try {\"profile\":1,\"fit_id\":1}. On the four-Scourge capacitor example with default settings, check revision.source.capture.pilot_fallback after a Pyfa deletion. Its stored_character_id preserves null or a missing ID. pilot_id identifies the effective All 0. If the profile has one All 5 pilot, recapture after Pyfa startup to verify that assignment. This comparison is read-only. For a saved four-launcher Kestrel with Attribute Editor changes use {\"profile\":1,\"fit_id\":1,\"compare_attribute_overrides\":true}. Compare disabled and enabled resources, paper_dps and paper_volley_hp from the same committed snapshot. Use the saved default III pilot with Missile Launcher Operation IV or V, nullsec, character implants empty and Factor Reload off. Supported changes are CPU and power for Light Missile Launcher I, CPU for 1MN Afterburner I, power for 1MN Afterburner II and kinetic damage for Scourge Light Missile. Check fitted_count on each override. This reads no live switch, changes no setting and creates no revision. Inspect stored values with read_attribute_overrides. Read revision.cargo in saved order, including duplicate and zero stacks of Scourge or Inferno Light Missiles (128 rows maximum). With cargo, use ordinary capture. For the qualified four-launcher Kestrel offline, rename_saved_fit, edit_saved_fit_notes and copy_saved_fit preserve the hold. Recapture after each edit. For save_fit, derive a child with loose missile edits, a change to launcher 0 from 210 to 211, or both. Set propulsion=true for the saved Kestrel with an active 1MN Afterburner I in medium slot 0 and online Improved Cloaking Device II in high slot 0. Save the selected named Alpha or Omega pilot in Pyfa, with high security, default combat profiles, Strict Skill Levels on, Factor Reload and global overrides off. The fit and character lists each admit one High-grade Crystal Alpha and one Rogue Navigation NN-603. revision.propulsion_context gives their saved row IDs, active states, the selected collection, and raw pilot details. Compare the revision with evaluate_fits and metrics.kind propulsion. The calculation covers direct unmet fitting skills. Capture rejects an unmet skill with additional unmet prerequisites. Capture again after committing a change in Pyfa. For the qualified saved Crystal Kestrel, set crystal_implants=true to capture both the fit-local and saved character implant lists and the selected source together. This also reopens the saved Crystal Kestrel copy and its qualified fit-source Omega Add result. For saved-set comparisons, commit the qualified four-launcher Kestrel with Fit implants selected and capture by fit_id. Fit-local and character implant lists may be empty. Use a custom All 5 pilot, high security, default combat profiles and Factor Reload off. Read fit-local rows in revision.implants and the selected source and character rows in revision.implant_context. With Factor Reload enabled, omit combat_profiles and use fitting metrics for a qualified Kestrel. With Factor Reload off, set combat_profiles to true to include saved incoming damage and target profiles. Use this option to read fitted ammunition on a saved Kestrel with an empty hold and one to three active Light Missile Launcher I in any high slots 0–3. Load Scourge Light Missile, Inferno Light Missile or leave them unloaded. Three Scourge launchers in slots 0–2 also support Heat and ammunition with active or overheated states. This option also reads fitting and magazines for a saved Caracal with zero to five Rocket Launcher I and only optional Mjolnir Rocket cargo, and saved Vexor fitting. For the high-security Caracal, omit metrics in evaluate_fits for fitted resources and paper damage or set metrics.kind to fitted_ammunition for magazines. These cases use Pyfa's built-in All 5, high security, fit implants, default combat profiles and global overrides off. For a saved rocket or bare Caracal with stock defaults, combat_profiles=true also admits built-in All 5 with empty character implants, effective nullsec, Uniform damage and no target. Use fitted_ammunition with the captured pilot to verify its high rack. With at least one launcher, omit metrics for fitted resources and paper damage. The Vexor supports up to one each of Damage Control I, 10MN Afterburner I and Dual 150mm Railgun I with optional Antimatter Charge M, one Hobgoblin I stack with up to five deployed, and carried Antimatter Charge M or Hobgoblin I. Capture includes physical module positions, loaded charges, fitted states and the committed drone deployment count. The revision includes committed notes up to 64 KiB. Check notes_issue if the saved text could not be included. Set inspect_restrictions=true with only profile and fit_id for a read-only view of an ordinary saved Kestrel, including when normal capture rejects its Pyfa restriction setting. The result identifies the committed fit, stored and effective ignore_restrictions flags, and local modules or explicit empty rows in saved position order. Each row gives the zero-based rack slot. This view creates no workspace or revision and does not provide a calculation. When the flag is true, restriction_issue explains the capture boundary. In Pyfa, re-enable fitting restrictions to remove illegal modules, then inspect or capture the resulting fit. Pyfa Undo can restore those rows and the flag. The separate enforce_rufa_limits option on derive_fit applies to audited Rufa limits for one request."
    )]
    async fn capture_fit(
        &self,
        Parameters(request): Parameters<CaptureFitRequest>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<CaptureFitResponse>, rmcp::Json<Issue>> {
        if request.compare_attribute_overrides {
            if request.workspace.is_some()
                || request.inspect_restrictions
                || request.combat_profiles
                || request.crystal_implants
                || request.propulsion
            {
                return Err(rmcp::Json(Issue::new(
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
                .map_err(rmcp::Json);
        }
        if request.inspect_restrictions {
            if request.workspace.is_some()
                || request.combat_profiles
                || request.crystal_implants
                || request.propulsion
            {
                return Err(rmcp::Json(Issue::new(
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
                rmcp::Json(Issue::new(
                    "read_failed",
                    "profile",
                    "The fit reader stopped.",
                    true,
                ))
            })?
            .map(|result| Json(CaptureFitResponse::Restrictions(result)))
            .map_err(rmcp::Json);
        }
        let captured = if request.propulsion {
            if request.crystal_implants || request.combat_profiles {
                return Err(rmcp::Json(Issue::new(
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
            .map_err(rmcp::Json)
    }

    #[tool(
        input_schema = object_schema::<DeriveFit>(),
        description = guidance::DERIVE_FIT
    )]
    async fn derive_fit(
        &self,
        Parameters(request): Parameters<DeriveFit>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<DeriveResult>, rmcp::Json<Issue>> {
        let result = self
            .preview
            .derive_with_lookup(request, &context.ct, |key| self.dynamic_items.lookup(key))
            .await;
        result.map(Json).map_err(rmcp::Json)
    }

    #[tool(
        description = "Import up to 32 in-memory revisions from 1 to 8 absolute local paths in order. On Linux and macOS use single-link fitting files. Pyfa database and journal filenames are reserved. For Pyfa's multi-fit XML view, sort imported rows by English ship name (browse_catalog with revision.ship_type_id), then revision.title. Keep each row's input and issues. Use workspace and revision.id to select a fit, never the display position. Files can use up to 64 KiB of UTF-8 with optional BOM or BOM-marked UTF-16. XML declaration takes priority over filename. Bracketed headings indicate EFT Config, with the hull from the filename before its first dot regardless of extension. Kestrel and Helios Config preserve sections and notes using Pyfa's first-occurrence slicing for repeated headings. Helios Config retains active drones and reports fitting_diagnostics. Also supports Kestrel and rocket Caracal DNA and fitting links. ESI JSON keeps nonempty descriptions in revision.notes, including Kestrel and Vexor. Caracal keeps Mjolnir Rocket cargo. Thanatos keeps the fitted amplifier. Vexor DroneBay and Thanatos FighterBay preserve the supplied quantities. ESI uses the same limits, flags and correction warnings as derive_fit. XML supports ordinary Kestrel (602), Rifter (587) and Caracal (621) fits with notes and up to 128 ordered published cargo stacks. Drones and fighters go to the bay regardless of flag. Rifter and Caracal admit Hobgoblin I stacks. Full racks, unavailable hardpoints, duplicate Damage Control I and unresolved or unpublished XML hardware produce omissions. XML uses Pyfa's note tag replacement. XML and Config resolve pinned aliases. Known out-of-scope hardware rejects its fit. Unreadable, unrecognized or malformed XML or JSON files abort before publication. Progress reports parsed files. Cancellation before publication leaves the workspace untouched."
    )]
    async fn import_fit_files(
        &self,
        Parameters(request): Parameters<ImportFitFiles>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<FitFilesImport>, rmcp::Json<Issue>> {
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
            .map_err(rmcp::Json)
    }

    #[tool(
        description = "Export one effective workspace revision. Set game_data_language (en, fr, ja, ko, ru or zh) on each EFT, MultiBuy, Stats, EFS or html_safe export. Omit it for English. XML keeps canonical English names and ID-based formats keep their IDs. To copy a mutated drone from a registered Dominix, use {\"workspace\":1,\"revision\":2,\"format\":{\"mutated_drone\":{\"stack_index\":2}}}. The text represents one drone. Set include_quantity inside mutated_drone to true for the entire stack. Paste the text in Pyfa or use edits.bay_text in derive_fit. For the Pyfa clipboard text of a fitted Abyssal Warp Scrambler on a created or registered Kestrel, use {\"workspace\":1,\"revision\":2,\"format\":{\"mutated_module\":{\"slot\":\"med\",\"slot_index\":3}}}. Select the zero-based physical slot from revision.racks. Paste the returned text into an active Pyfa fit with an available medium slot. For EFT use {\"workspace\":1,\"revision\":2,\"format\":\"eft\",\"include_cargo\":false}. For MultiBuy use {\"workspace\":1,\"revision\":2,\"format\":\"multi_buy\",\"loaded_charges\":true,\"include_cargo\":true}. For ESI use {\"workspace\":1,\"revision\":2,\"format\":\"esi\"}. ESI returns offline JSON. Omit loaded_charges for Copy Fit or pass true to append fitted magazines as separate cargo rows grouped by charge type in first-use order. To follow Pyfa’s Export fit to EVE choice, use esi_settings.export_charges.value from inspect_pyfa_preferences with include_esi_settings=true. No account request is sent. EFT preserves empty slots and offline states. For XML Save As use {\"workspace\":1,\"revision\":2,\"format\":\"xml\",\"path\":\"C:/fits/fit.xml\"}. XML covers ordinary Caracal, Rifter and Kestrel XML-file revisions and saved Kestrel and rocket Caracal captures. XML keeps notes, compacts racks in stored order and combines magazines with loose cargo. For saved Kestrel EFT, MultiBuy or ESI, first call capture_fit. Export its revision or an edited or forked child. Kestrel ESI also supports created Kestrel revisions and includes captured or ESI-imported notes and workspace cargo. For a saved Caracal with only Rocket Launcher I and optional Mjolnir Rocket, call capture_fit with {\"profile\":1,\"fit_id\":3,\"combat_profiles\":true}, then export the revision as eft, multi_buy, xml, dna, chat_link or esi. These formats also accept rocket Caracals imported from EFT, DNA, a fitting link or ESI. For the active Caracal call capture_live_fit, then use eft, multi_buy, dna or chat_link. Live captures omit Notes. Use capture_fit for XML or ESI. Edits and forks keep the same formats. ESI and XML carry the description. ESI keeps loose stacks separate. A reloaded launcher adds a new magazine when loaded_charges is true. EFT preserves rack positions and offline state. MultiBuy groups included magazines and carried rockets. In EFT and MultiBuy both options default to true and notes are omitted. Use the same capture for EFT and MultiBuy on a saved All 5 Vexor with Damage Control I, 10MN Afterburner I, Dual 150mm Railgun I and optional Hobgoblin I. EFT lists the bay separately from carried Hobgoblin I and Antimatter Charge M stacks. MultiBuy includes the full bay quantity regardless of deployment. The committed archived Vexor capture, supported deployment edit and forks also export as ESI. It preserves stored global module order with compact per-rack flags, separate ordered cargo stacks under flag 5 and the full drone bay under flag 87 regardless of deployment. ESI omits module states and truncates titles over 50 Unicode characters to the first 47 plus an ellipsis, and notes over 400 to the first 397 plus an ellipsis. Reimport the Vexor JSON with its description, unloaded modules and stowed drones. Vexor ESI imports and live captures cannot be exported as ESI. Use a committed capture or its workspace child for both ships. MultiBuy combines item quantities without market prices. The dna and chat_link formats also accept saved Kestrels and their children. They consolidate loaded charges with workspace ammunition and omit module positions, states and notes. Use html_safe for an escaped EFT report (NUL in text returns invalid_html_text). The interchange scope is otherwise ordinary Kestrel equipment. Source guards apply to edits and forks. Check import outcomes for omissions. For Stats text or EFS 0.06 fitting JSON supply pilot all_0 or all_5, e.g. {\"workspace\":1,\"revision\":2,\"format\":\"stats\",\"pilot\":\"all_5\"}. A rocket Caracal can report up to five active, online or offline Rocket Launcher I with Mjolnir Rocket or no charge and optional Mjolnir Rocket cargo. Use a created, imported, saved or live revision. For either Caracal capture, use pilot captured to keep its All 5 character. EFS keeps physical slot gaps and lists one item ID per cargo stack. Reports also cover a bare Kestrel, one active Light Missile Launcher I in high slot 0, or the capacitor example in describe_environment. Use Scourge Light Missile or all unloaded launchers. The typed example also supports an active 5MN Microwarpdrive I in medium slot 0. For the saved fit’s damage pattern and target resistances, first call capture_fit with {\"profile\":1,\"fit_id\":3,\"combat_profiles\":true}. Export its returned workspace and revision. Kestrel reports accept pilot captured for default level 3 and Missile Launcher Operation 4 or 5. EFS uses the saved character name, targeting skills and drone control skills. Other skills loaded by the Kestrel report evaluator must be level 3. Reports use reload off. Ordinary captures use uniform damage and an ideal target. If the capture has global_incoming_damage=true, supply incoming_damage_weights from Pyfa's current global pattern in EM, thermal, kinetic, explosive order, e.g. [1,0,0,0] for EM. The saved fit's weights can be stale. With managed Pyfa use inspect_live_tabs with include_damage_patterns:true and read damage_patterns.service for the next switch or damage_patterns.active for the current fit. Stats and EFS keep the captured target. Omit this option for all other exports. For a saved collection use export_fit_collection with format=xml or html."
    )]
    async fn export_fit(
        &self,
        Parameters(request): Parameters<ExportFitRequest>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<ExportResult>, rmcp::Json<Issue>> {
        self.preview
            .export_fit_with_global_pattern(
                request.fit,
                request.incoming_damage_weights,
                &context.ct,
            )
            .await
            .map(Json)
            .map_err(rmcp::Json)
    }

    #[tool(
        description = guidance::EXPORT_FIT_COLLECTION,
        input_schema = object_schema::<CollectionExport>(),
        output_schema = object_output::<CollectionResponse>(),
    )]
    async fn export_fit_collection(
        &self,
        Parameters(request): Parameters<CollectionExport>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<CollectionResponse>, rmcp::Json<Issue>> {
        match request {
            CollectionExport::Xml(q) => self
                .preview
                .backup_saved_fits(q, &context.ct)
                .await
                .map(CollectionResponse::Xml),
            CollectionExport::Html(q) => self
                .preview
                .export_saved_html(q, &context.ct)
                .await
                .map(CollectionResponse::Html),
        }
        .map(Json)
        .map_err(rmcp::Json)
    }

    #[tool(
        input_schema = object_schema::<EstimateFitPrice>(),
        output_schema = object_output::<PriceEstimate>(),
        description = "Estimate an ordinary Kestrel with your own ISK quotes or a committed fit's Pyfa price cache. For an in-memory revision supply workspace, revision and quotes. Use an ordinary capture_fit revision without special options, or EFT, DNA, EFT Config, XML or offline ESI JSON, including file imports, edits and forks. Use a materialized purchase workspace and revision with caller quotes to reprice its original or optimized fit. Cargo is included by default. For a committed saved fit use {\"profile\":1,\"fit_id\":3,\"quotes\":[{\"type_id\":602,\"unit_isk\":1000000}]}, with IDs from attach_profile and browse_saved_fits. For the persisted Pyfa cache use {\"profile\":1,\"fit_id\":3,\"quote_source\":\"pyfa_cache\"}. Cache estimates report each stored timestamp, price, status and validity at the current or requested as_of_unix_seconds. Set validity_override_seconds to change the 86,400-second freshness period for successful fetches, including zero for expiry at the stored timestamp. Failure and timeout use their retry windows. Positive retained prices contribute to known subtotals. Missing rows and cached zero are unavailable. The configured provider order and solar system describe Pyfa's refresh preferences. Pyfa does not store which provider supplied a price. Cache access is offline and read-only. A saved estimate applies Pyfa's persisted price switches or overrides in include_cargo, include_drones_and_fighters and include_implants_and_boosters. It returns the committed source, pricing snapshot hash and effective switches. Saved estimates cover ordinary Kestrel equipment, fitted or carried faction Ballistic Control Systems, fitted Small Synchronizers and supported ammunition cargo. For nonempty drones/fighters or applied implants/boosters, exclude the group or receive unsupported_price_component. Excluded unpriced groups are named in the result. An omitted or null caller quote is unavailable. Zero is a known caller quote. Results include known subtotals, selected total, completeness, missing IDs and combined lines. Offline modules count. Ammunition counts when present in cargo. A zero-quantity stack needs no quote. Duplicate quotes, invalid prices, overflow and unsupported types or equipment produce a typed issue."
    )]
    fn estimate_fit_price(
        &self,
        Parameters(request): Parameters<EstimateFitPrice>,
    ) -> Result<Json<PriceEstimate>, rmcp::Json<Issue>> {
        self.preview
            .estimate_fit_price(request)
            .map(Json)
            .map_err(rmcp::Json)
    }

    #[tool(
        input_schema = object_schema::<PlanSavedFitPurchase>(),
        description = "Build a read-only optimized MultiBuy plan for a committed Kestrel by profile and fit_id. Set game_data_language to localize both orders. Omit it for English. Supply caller quotes or select quote_source pyfa_cache for the relevant stored rows. Cached quotes are read offline. Read the replacement workflow's two-hour success freshness at the current or requested as_of_unix_seconds. The plan uses positive stored values even after expiry. Try {\"profile\":1,\"fit_id\":3,\"quotes\":[{\"type_id\":15681,\"unit_isk\":100},{\"type_id\":15683,\"unit_isk\":25}]}. Supports ordinary fittings and the faction Ballistic Control System family. One fitted Small Synchronizer type preserves its faction set. With a rig, fitted_synchronizer_module_count counts fitted members, including offline ones and excluding cargo. The original and proposed orders include canonical MultiBuy text and type quantities. Decisions expose eligible and tied alternatives. The pinned Pyfa tie order selects the first cheapest alternative, and a tie with the original keeps it. Zero, null and omitted quotes are unavailable for replacement. Set loaded_charges or include_cargo to false to omit that group. Both default to true. Ships with local drones or fighters and unsupported fitted or carried items are outside scope. Set materialize_revision to true with loaded charges and cargo included to create an immutable original and optimized pair from the same saved snapshot. Empty replacement maps return unchanged. The child preserves the stock command’s physical cargo behavior, which can differ from the grouped proposed order. Reprice the returned revisions with estimate_fit_price or export them as MultiBuy."
    )]
    fn plan_saved_fit_purchase(
        &self,
        Parameters(request): Parameters<PlanSavedFitPurchase>,
    ) -> Result<Json<SavedFitPurchase>, rmcp::Json<Issue>> {
        self.preview
            .plan_saved_fit_purchase(request)
            .map(Json)
            .map_err(rmcp::Json)
    }

    #[tool(
        description = r#"Search a qualified Kestrel's first launcher with {"operation":"start","workspace":1,"base":2,"pilot":"all_5","objective":"total_dps","budget":2}. Snapshot the source and pilot. Try charge 210 then 211, favoring 210 on ties. Poll with {"operation":"get","job":"HANDLE"}. Use cancel to stop after the current candidate, then get until completed or cancelled. Coverage is partial unless both charges succeeded. Use release on a finished job to free its slot. One runs, three can queue, eight are retained. Handles expire at server exit."#
    )]
    fn search_fits(
        &self,
        Parameters(action): Parameters<SearchAction>,
    ) -> Result<Json<SearchStatus>, rmcp::Json<Issue>> {
        match action {
            SearchAction::Start(request) => self.preview.start_search(request),
            SearchAction::Get(handle) => self.preview.get_search(handle),
            SearchAction::Cancel(handle) => self.preview.cancel_search(handle),
            SearchAction::Release(handle) => self.preview.release_search(handle),
        }
        .map(Json)
        .map_err(rmcp::Json)
    }

    #[tool(
        input_schema = object_schema::<EvaluateRequest>(),
        output_schema = object_output::<EvaluateResponse>(),
        description = guidance::EVALUATE_FITS
    )]
    async fn evaluate_fits(
        &self,
        request: EvaluateRequest,
        context: RequestContext<RoleServer>,
    ) -> Result<EvaluateResponse, rmcp::Json<Issue>> {
        let result = match request {
            EvaluateRequest::Sources(request) => self
                .preview
                .analyze(request, &context.ct)
                .await
                .map(EvaluateResponse::Sources),
            EvaluateRequest::Candidates(request) => self
                .preview
                .evaluate_local(request, &context.ct)
                .await
                .map(EvaluateResponse::Candidates),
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
        result.map_err(rmcp::Json)
    }

    #[tool(
        description = "Convert Pyfa character-editor skill text into a local pilot for evaluate_fits. Supply text and an explicit base pilot representing a custom character. Mix exact skill names from en, fr, ja, ko, ru and zh without a language selector. For ambiguous skills, confirm the type ID and use its English name. Use Arabic levels 0–5 or uppercase Roman I–V. Applies prerequisite training and strict dependent clearing in line order. An unlearned skill is represented by effective level 0. Unknown names, invalid lines and oversized inputs fail atomically; unlike Pyfa's editor no partial changes occur. No profile or clipboard is changed."
    )]
    fn import_skill_text(
        &self,
        Parameters(request): Parameters<ImportSkillText>,
    ) -> Result<Json<ImportedSkillText>, rmcp::Json<Issue>> {
        self.preview
            .import_skill_text(request)
            .map(Json)
            .map_err(rmcp::Json)
    }

    #[tool(
        description = "Release a finished workspace and its revision handles. Revisions stay in memory until this call or server exit."
    )]
    fn release_workspace(
        &self,
        Parameters(request): Parameters<ReleaseWorkspace>,
    ) -> Result<Json<ReleaseResult>, rmcp::Json<Issue>> {
        match &self.esi {
            Some(Ok(client)) => client.release_workspace(&self.preview, request),
            _ => self.preview.release(request),
        }
        .map(Json)
        .map_err(rmcp::Json)
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for Server {
    async fn list_tools(
        &self,
        _request: Option<rmcp::model::PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<rmcp::model::ListToolsResult, rmcp::ErrorData> {
        use rmcp::model::{CacheScope, ListToolsResult, ProtocolVersion, ResultType};
        let current = context
            .protocol_version()
            .is_some_and(|v| v >= ProtocolVersion::V_2026_07_28);
        let offline = self.preview.has_offline_registration();
        let live = self.live.is_some();
        let mut tools = self.tool_router.list_all();
        tools.retain(|tool| tool_catalog::advertised(&tool.name, offline, live));
        Ok(ListToolsResult {
            result_type: Some(ResultType::COMPLETE),
            tools,
            meta: None,
            next_cursor: None,
            ttl_ms: current.then_some(0),
            cache_scope: current.then_some(CacheScope::Public),
        })
    }

    fn get_tool(&self, name: &str) -> Option<rmcp::model::Tool> {
        #[cfg(not(rufa_bundled_tools))]
        return self.tool_router.get(name).cloned();
        #[cfg(rufa_bundled_tools)]
        self.tool_router.get_tool(name)
    }

    async fn list_resources(
        &self,
        _request: Option<rmcp::model::PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<rmcp::model::ListResourcesResult, rmcp::ErrorData> {
        let current = context
            .protocol_version()
            .is_some_and(|v| v >= rmcp::model::ProtocolVersion::V_2026_07_28);
        Ok(skills::list_resources(current))
    }

    async fn read_resource(
        &self,
        request: rmcp::model::ReadResourceRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<rmcp::model::ReadResourceResponse, rmcp::ErrorData> {
        let current = context
            .protocol_version()
            .is_some_and(|v| v >= rmcp::model::ProtocolVersion::V_2026_07_28);
        skills::read_resource(&request.uri, current)
    }

    async fn list_skills(
        &self,
        _request: Option<rmcp::model::PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<rmcp::model::ListSkillsResult, rmcp::ErrorData> {
        let current = context
            .protocol_version()
            .is_some_and(|v| v >= rmcp::model::ProtocolVersion::V_2026_07_28);
        Ok(skills::list_skills(current))
    }

    async fn get_skill(
        &self,
        request: rmcp::model::GetSkillRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<rmcp::model::GetSkillResult, rmcp::ErrorData> {
        let current = context
            .protocol_version()
            .is_some_and(|v| v >= rmcp::model::ProtocolVersion::V_2026_07_28);
        skills::get_skill(&request.uri, current)
    }

    async fn read_resource_directory(
        &self,
        request: rmcp::model::ReadResourceDirectoryRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<rmcp::model::ReadResourceDirectoryResult, rmcp::ErrorData> {
        let current = context
            .protocol_version()
            .is_some_and(|v| v >= rmcp::model::ProtocolVersion::V_2026_07_28);
        skills::read_resource_directory(&request.uri, current)
    }

    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_resources()
                .enable_skills_with_directory_read()
                .build(),
        )
            .with_instructions("Start with evaluate_fits for known fits. Check describe_environment when coverage or settings are uncertain. Read results from structuredContent. Successful calls have an empty content list. Tool errors also include text. Use the player’s language in conversation. Import EFT and skill text as supplied, including mixed languages. Set game_data_language per lookup or export when requested (en, fr, ja, ko, ru, zh). The default is English. Use type IDs to resolve ambiguous translations. For analysis call evaluate_fits with sources and pilots. Ask for fitting, capacitor and fitted_ammunition together in views when needed. Try independent alternatives with branches. Use derive_fit to keep a revision for editing or export. Use attach_profile and capture_fit for committed fits. When attach_profile returns managed_live access with effective_fit_capture, use capture_live_fit for the qualified selected Kestrel. Live Kestrel Heat capture requires access.live_kestrel_heat_capture. Live Crystal Kestrel capture requires access.live_crystal_implant_capture. Live projected targeting capture requires access.live_projected_targeting_capture and projected_targeting=true. Live Caracal ammunition capture requires access.live_caracal_ammunition_capture. Live Vexor drone deployment capture requires access.live_vexor_drone_capture. Use sources with workspace and revision and pilots=[\"captured\"] to evaluate a snapshot with its own pilot. Use the fleet input to assign a fit revision and pilot to each named ship, add directed links, and evaluate revision swaps. For explicit pilots send candidates to evaluate_fits, one fit and pilot per row. Save tools require an operator-configured managed offline profile or cooperating Pyfa desktop at startup. Release the workspace when you finish.")
    }
}

enum EsiMode<'a> {
    Disabled,
    Enabled {
        registration: Option<&'a std::path::Path>,
        remember: Option<&'a str>,
        check_on_start: bool,
        push: Option<esi::PushConfig>,
        no_esi_push: bool,
    },
}

fn current_exe_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(Path::to_path_buf))
}

fn user_home_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        std::env::var_os("USERPROFILE")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    }
}

fn detect_eve_db(exe_dir: Option<&Path>) -> Result<PathBuf, Box<dyn std::error::Error>> {
    let Some(dir) = exe_dir.filter(|dir| dir.is_absolute()) else {
        return Err(
            "Could not determine the rufa executable directory; pass --eve-db PATH.".into(),
        );
    };
    let candidates = rufa::preview::setup::game_candidates(dir);
    for candidate in &candidates {
        if candidate.is_file() {
            return Ok(candidate.clone());
        }
    }
    let checked = candidates
        .iter()
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>()
        .join(", ");
    Err(format!(
        "Could not find eve.db beside rufa (checked {checked}). Place rufa in your Pyfa folder ({}) or pass --eve-db PATH.",
        rufa::PYFA_BUILD.pyfa_release
    )
    .into())
}

fn detect_pyfa_profile(
    exe_dir: Option<&Path>,
    home_dir: Option<&Path>,
    registered: Option<&Path>,
) -> Option<DetectedPyfaProfile> {
    // Selection alone never authorizes writes. Attachment rechecks identity.
    let discovered = rufa::preview::setup::profile_candidates(exe_dir, home_dir)
        .into_iter()
        .find(|(dir, _)| dir.join("saveddata.db").is_file())
        .and_then(|(dir, kind)| Some((dir.canonicalize().ok()?, kind)));
    let (path, kind) = match (registered, discovered) {
        (Some(profile), Some((found, kind))) if profile == found => (found, kind),
        (Some(profile), _) => (profile.to_owned(), "registered"),
        (None, found) => found?,
    };
    Some(DetectedPyfaProfile {
        save_directory: path.to_str()?.to_owned(),
        kind,
        read_only: registered.is_none(),
    })
}

fn parse_positive_minutes(
    flag: &str,
    raw: &OsString,
) -> Result<std::time::Duration, Box<dyn std::error::Error>> {
    let text = raw
        .to_str()
        .ok_or_else(|| format!("{flag} requires a positive whole number of minutes"))?;
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return Err(
            format!("{flag} requires a positive whole number of minutes (got {text:?})").into(),
        );
    }
    let minutes = text
        .parse::<u64>()
        .map_err(|_| format!("{flag} value {text:?} overflows the supported range"))?;
    if minutes == 0 {
        return Err(format!("{flag} must be at least 1 minute").into());
    }
    let seconds = minutes
        .checked_mul(60)
        .ok_or_else(|| format!("{flag} value {minutes} minutes overflows seconds"))?;
    let duration = std::time::Duration::from_secs(seconds);
    std::time::Instant::now()
        .checked_add(duration)
        .ok_or_else(|| {
            format!("{flag} value {minutes} minutes cannot be represented on the server clock")
        })?;
    Ok(duration)
}

fn esi_options(
    args: &[OsString],
) -> Result<(&[OsString], EsiMode<'_>), Box<dyn std::error::Error>> {
    let split = match args {
        [flag, _, backup_flag, _, ..]
            if flag == "--offline-profile" && backup_flag == "--offline-backup" =>
        {
            4
        }
        [flag, _, hash_flag, _, ..]
            if flag == "--live-registration" && hash_flag == "--registration-sha256" =>
        {
            4
        }
        _ => args
            .iter()
            .position(|arg| {
                arg.to_str().is_some_and(|s| {
                    s.starts_with("--esi-") || s == "--no-esi" || s == "--no-esi-push"
                })
            })
            .unwrap_or(args.len()),
    };
    let (remaining, esi_args) = args.split_at(split);
    let mut no_esi = false;
    let mut registration: Option<&std::path::Path> = None;
    let mut remember: Option<&str> = None;
    let mut session_only = false;
    let mut push_on_demand = false;
    let mut no_esi_push = false;
    let mut review_timeout: Option<std::time::Duration> = None;
    let mut push_timeout: Option<std::time::Duration> = None;
    let mut check_on_start = false;
    let mut tail = esi_args;
    while let Some((current, next)) = tail.split_first() {
        if check_on_start {
            return Err("--esi-check-on-start must be the last ESI argument".into());
        }
        let name = current.to_string_lossy();
        match current.to_str() {
            Some("--no-esi") => {
                if no_esi {
                    return Err("--no-esi may be specified at most once".into());
                }
                no_esi = true;
                tail = next;
            }
            Some("--esi-registration") => {
                if registration.is_some() {
                    return Err("--esi-registration may be specified at most once".into());
                }
                let Some((path, after)) = next
                    .split_first()
                    .filter(|(path, _)| !path.to_string_lossy().starts_with("--"))
                else {
                    return Err("--esi-registration requires a PATH argument".into());
                };
                registration = Some(std::path::Path::new(path));
                tail = after;
            }
            Some("--esi-remember") => {
                if remember.is_some() {
                    return Err("--esi-remember may be specified at most once".into());
                }
                let Some((slot, after)) = next
                    .split_first()
                    .filter(|(slot, _)| !slot.to_string_lossy().starts_with("--"))
                else {
                    return Err("--esi-remember requires a SLOT argument".into());
                };
                remember = Some(slot.to_str().ok_or("Invalid ESI slot")?);
                tail = after;
            }
            Some("--esi-session-only") => {
                if session_only {
                    return Err("--esi-session-only may be specified at most once".into());
                }
                session_only = true;
                tail = next;
            }
            Some("--esi-push-on-demand") => {
                if push_on_demand {
                    return Err("--esi-push-on-demand may be specified at most once".into());
                }
                push_on_demand = true;
                tail = next;
            }
            Some("--no-esi-push") => {
                if no_esi_push {
                    return Err("--no-esi-push may be specified at most once".into());
                }
                no_esi_push = true;
                tail = next;
            }
            Some(flag @ ("--esi-review-minutes" | "--esi-push-minutes")) => {
                let target = if flag == "--esi-review-minutes" {
                    &mut review_timeout
                } else {
                    &mut push_timeout
                };
                if target.is_some() {
                    return Err(format!("{flag} may be specified at most once").into());
                }
                let Some((value, after)) = next.split_first() else {
                    return Err(format!("{flag} requires a positive integer value").into());
                };
                *target = Some(parse_positive_minutes(flag, value)?);
                tail = after;
            }
            Some("--esi-check-on-start") => {
                check_on_start = true;
                tail = next;
            }
            _ => return Err(format!("Unexpected ESI argument: {name}").into()),
        }
    }
    if no_esi {
        if esi_args.len() > 1 {
            return Err("--no-esi cannot be combined with other ESI arguments".into());
        }
        return Ok((remaining, EsiMode::Disabled));
    }
    if session_only && remember.is_some() {
        return Err("--esi-session-only cannot be combined with --esi-remember".into());
    }
    if no_esi_push && push_on_demand {
        return Err("--no-esi-push cannot be combined with --esi-push-on-demand".into());
    }
    if no_esi_push && (review_timeout.is_some() || push_timeout.is_some()) {
        return Err(
            "--esi-review-minutes and --esi-push-minutes cannot be combined with --no-esi-push"
                .into(),
        );
    }
    let effective_remember = if registration.is_some() {
        // Explicit custom registration preserves 0.1.3/0.1.4 opt-in semantics.
        remember
    } else if session_only {
        None
    } else {
        Some(remember.unwrap_or(esi::DEFAULT_REMEMBER_SLOT))
    };
    if check_on_start && effective_remember.is_none() {
        return Err(
            "--esi-check-on-start requires a remembered ESI slot (--esi-remember SLOT)".into(),
        );
    }
    let push_enabled = if registration.is_some() {
        // Explicit custom registration keeps legacy/read-only mode unless --esi-push-on-demand is passed.
        push_on_demand
    } else {
        !no_esi_push
    };
    if !push_enabled {
        if review_timeout.is_some() {
            return Err("--esi-review-minutes requires --esi-push-on-demand".into());
        }
        if push_timeout.is_some() {
            return Err("--esi-push-minutes requires --esi-push-on-demand".into());
        }
    }
    let push = push_enabled.then(|| esi::PushConfig {
        review_timeout: review_timeout.unwrap_or(esi::PushConfig::default().review_timeout),
        push_timeout: push_timeout.unwrap_or(esi::PushConfig::default().push_timeout),
    });
    Ok((
        remaining,
        EsiMode::Enabled {
            registration,
            remember: effective_remember,
            check_on_start,
            push,
            no_esi_push,
        },
    ))
}

fn parse_action<T: serde::de::DeserializeOwned>(
    raw: serde_json::Map<String, serde_json::Value>,
) -> Result<T, rmcp::ErrorData> {
    serde_json::from_value(serde_json::Value::Object(raw)).map_err(|error| {
        rmcp::ErrorData::invalid_params(format!("failed to deserialize parameters: {error}"), None)
    })
}

pub fn run(args: impl Iterator<Item = OsString>) -> Result<(), Box<dyn std::error::Error>> {
    const USAGE: &str = "Usage: rufa mcp [--eve-db PATH] [--offline-profile PATH --offline-backup PATH | --live-registration PATH --registration-sha256 HASH] [ESI flags]";
    let all_args: Vec<OsString> = args.collect();
    let exe_dir = current_exe_dir();
    let (eve_db, tail) = match all_args.as_slice() {
        [flag, path, rest @ ..] if flag == "--eve-db" => (PathBuf::from(path), rest),
        [flag] if flag == "--eve-db" => return Err(USAGE.into()),
        rest => (detect_eve_db(exe_dir.as_deref())?, rest),
    };
    let (remaining, esi_mode) = esi_options(tail)?;
    let mut preview = Preview::open(&eve_db).map_err(|err| {
        format!(
            "Could not open {} for Pyfa {}. {err}. Supply the matching database with --eve-db PATH.",
            eve_db.display(),
            rufa::PYFA_BUILD.pyfa_release
        )
    })?;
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
            live = Some(client);
        }
        _ => return Err(USAGE.into()),
    };
    let registered = live
        .as_ref()
        .map(LiveClient::profile)
        .or_else(|| preview.offline_profile_directory());
    let detected = detect_pyfa_profile(exe_dir.as_deref(), user_home_dir().as_deref(), registered);
    preview.set_detected_profile(detected);
    let live = live.map(LiveDesktop::new);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async move {
        let (esi, remember_enabled, check_on_start) = match esi_mode {
            EsiMode::Disabled => (None, false, false),
            EsiMode::Enabled {
                registration,
                remember,
                check_on_start,
                push,
                no_esi_push,
            } => {
                let loaded = match registration {
                    Some(path) => esi::Registration::load(path, no_esi_push),
                    None => Ok(esi::Registration::builtin()),
                };
                let client = loaded.and_then(|reg| esi::Esi::launch(reg, remember, push));
                (Some(client), remember.is_some(), check_on_start)
            }
        };
        let tool_router = Server::tool_router(esi.as_ref(), remember_enabled);
        #[cfg(rufa_bundled_tools)]
        let tool_router = tool_catalog::SessionTools::new(
            tool_router,
            matches!(&esi, Some(Ok(client)) if client.push_enabled()),
        );
        let server = Server {
            preview: Arc::new(preview),
            tool_router,
            live,
            esi,
            market: Arc::new(market::MarketClient::default()),
            dynamic_items: Arc::default(),
        };
        let (input, output) = stdio();
        serve_mcp(server, input, output, check_on_start).await?;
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
    let transport = wire::transport(
        input,
        output,
        #[cfg(rufa_bundled_tools)]
        Arc::clone(&server.tool_router),
    );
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

#[cfg(test)]
mod esi_cli_tests {
    use super::*;

    fn args(items: &[&str]) -> Vec<OsString> {
        items.iter().map(OsString::from).collect()
    }

    #[test]
    fn preserves_existing_commands_and_supports_zero_config_defaults() {
        // Zero-config defaults enable built-in ESI + default remembered slot + on-demand push.
        let empty = args(&[]);
        let (rem, mode) = esi_options(&empty).unwrap();
        assert!(rem.is_empty());
        match mode {
            EsiMode::Enabled {
                registration,
                remember,
                check_on_start,
                push,
                no_esi_push,
            } => {
                assert!(registration.is_none());
                assert_eq!(remember, Some(esi::DEFAULT_REMEMBER_SLOT));
                assert!(!check_on_start);
                assert!(!no_esi_push);
                let push = push.unwrap();
                assert_eq!(push.review_timeout.as_secs(), 300);
                assert_eq!(push.push_timeout.as_secs(), 300);
            }
            EsiMode::Disabled => panic!("expected built-in ESI enabled by default"),
        }

        // Opt-out and zero-config customizations.
        let disabled_args = args(&["--no-esi"]);
        let (_, disabled) = esi_options(&disabled_args).unwrap();
        assert!(matches!(disabled, EsiMode::Disabled));

        let session_args = args(&["--esi-session-only"]);
        let (_, session_only) = esi_options(&session_args).unwrap();
        assert!(matches!(
            session_only,
            EsiMode::Enabled {
                registration: None,
                remember: None,
                check_on_start: false,
                push: Some(_),
                no_esi_push: false,
            }
        ));

        let no_push_args = args(&["--no-esi-push"]);
        let (_, no_push) = esi_options(&no_push_args).unwrap();
        assert!(matches!(
            no_push,
            EsiMode::Enabled {
                registration: None,
                remember: Some("default"),
                check_on_start: false,
                push: None,
                no_esi_push: true,
            }
        ));

        let timeout_args = args(&["--esi-review-minutes", "15", "--esi-push-minutes", "12"]);
        let (_, builtin_timeouts) = esi_options(&timeout_args).unwrap();
        match builtin_timeouts {
            EsiMode::Enabled {
                registration: None,
                remember: Some("default"),
                push: Some(push),
                ..
            } => {
                assert_eq!(push.review_timeout.as_secs(), 900);
                assert_eq!(push.push_timeout.as_secs(), 720);
            }
            _ => panic!("expected built-in ESI with custom timeouts"),
        }

        let legacy = args(&[
            "--offline-profile",
            "p",
            "--offline-backup",
            "b",
            "--esi-registration",
            "r.json",
            "--esi-remember",
            "pilot",
            "--esi-check-on-start",
        ]);
        let (rem, mode) = esi_options(&legacy).unwrap();
        assert_eq!(rem.len(), 4);
        assert!(matches!(
            mode,
            EsiMode::Enabled {
                registration: Some(_),
                remember: Some("pilot"),
                check_on_start: true,
                push: None,
                no_esi_push: false,
            }
        ));

        let reordered = args(&[
            "--esi-registration",
            "r.json",
            "--esi-push-minutes",
            "20",
            "--esi-remember",
            "pilot",
            "--esi-review-minutes",
            "30",
            "--esi-push-on-demand",
            "--esi-check-on-start",
        ]);
        let (rem, mode) = esi_options(&reordered).unwrap();
        assert!(rem.is_empty());
        match mode {
            EsiMode::Enabled {
                push: Some(push),
                check_on_start: true,
                ..
            } => {
                assert_eq!(push.review_timeout.as_secs(), 1800);
                assert_eq!(push.push_timeout.as_secs(), 1200);
            }
            _ => panic!("expected reordered custom registration push config"),
        }

        // Single override keeps the other default at 300 s.
        let review_only = args(&[
            "--esi-registration",
            "r.json",
            "--esi-push-on-demand",
            "--esi-review-minutes",
            "16",
        ]);
        let (_, mode) = esi_options(&review_only).unwrap();
        let EsiMode::Enabled {
            push: Some(push), ..
        } = mode
        else {
            panic!("expected push");
        };
        assert_eq!(push.review_timeout.as_secs(), 960);
        assert_eq!(push.push_timeout.as_secs(), 300);

        let push_only = args(&[
            "--esi-registration",
            "r.json",
            "--esi-push-on-demand",
            "--esi-push-minutes",
            "11",
        ]);
        let (_, mode) = esi_options(&push_only).unwrap();
        let EsiMode::Enabled {
            push: Some(push), ..
        } = mode
        else {
            panic!("expected push");
        };
        assert_eq!(push.review_timeout.as_secs(), 300);
        assert_eq!(push.push_timeout.as_secs(), 660);

        // One minute minimum accepted.
        let minimum = args(&[
            "--esi-registration",
            "r.json",
            "--esi-push-on-demand",
            "--esi-review-minutes",
            "1",
            "--esi-push-minutes",
            "1",
        ]);
        let (_, mode) = esi_options(&minimum).unwrap();
        let EsiMode::Enabled {
            push: Some(push), ..
        } = mode
        else {
            panic!("expected push");
        };
        assert_eq!(push.review_timeout.as_secs(), 60);
        assert_eq!(push.push_timeout.as_secs(), 60);
    }

    #[test]
    fn auto_detects_eve_db_and_pyfa_profile_in_expected_order() {
        let root = std::env::temp_dir().join(format!("rufa-detect-{}", uuid::Uuid::new_v4()));
        let exe_dir = root.join("pyfa");
        let app_dir = exe_dir.join("app");
        let home_dir = root.join("home");
        std::fs::create_dir_all(&app_dir).unwrap();
        std::fs::create_dir_all(home_dir.join(".pyfa")).unwrap();

        // Missing eve.db gives actionable error mentioning checked paths.
        let err = detect_eve_db(Some(&exe_dir)).unwrap_err().to_string();
        assert!(err.contains("--eve-db"), "{err}");

        // Windows Pyfa layout: <exe_dir>/app/eve.db.
        std::fs::write(app_dir.join("eve.db"), b"stub").unwrap();
        assert_eq!(
            detect_eve_db(Some(&exe_dir)).unwrap(),
            app_dir.join("eve.db")
        );

        // Direct <exe_dir>/eve.db takes priority over app/eve.db.
        std::fs::write(exe_dir.join("eve.db"), b"stub").unwrap();
        assert_eq!(
            detect_eve_db(Some(&exe_dir)).unwrap(),
            exe_dir.join("eve.db")
        );

        // Profile auto-detection: ~/.pyfa default first when no portable saveddata/ exists.
        let detect = |registered| detect_pyfa_profile(Some(&exe_dir), Some(&home_dir), registered);
        assert!(detect(None).is_none());
        std::fs::write(home_dir.join(".pyfa").join("saveddata.db"), b"stub").unwrap();
        let detected = detect(None).unwrap();
        assert_eq!(detected.kind, "default");
        assert!(detected.read_only);
        let registered = home_dir.join(".pyfa").canonicalize().unwrap();
        assert!(!detect(Some(&registered)).unwrap().read_only);

        // Portable <exe_dir>/saveddata/saveddata.db takes priority when present.
        let portable = exe_dir.join("saveddata");
        std::fs::create_dir_all(&portable).unwrap();
        std::fs::write(portable.join("saveddata.db"), b"stub").unwrap();
        let managed = detect(Some(&registered)).unwrap();
        assert_eq!(managed.kind, "registered");
        assert_eq!(Path::new(&managed.save_directory), registered);
        assert!(!managed.read_only);
        let detected = detect(None).unwrap();
        assert_eq!(detected.kind, "portable");
        assert!(detected.read_only);
        let portable = portable.canonicalize().unwrap();
        assert!(!detect(Some(&portable)).unwrap().read_only);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn rejects_invalid_push_timeout_flags_and_ordering() {
        let cases: &[(&[&str], &str)] = &[
            (&["--esi-registration", "--no-esi"], "--esi-registration"),
            (&["--esi-remember", "--no-esi-push"], "--esi-remember"),
            (&["--no-esi", "--esi-push-on-demand"], "--no-esi"),
            (&["--no-esi-push", "--esi-push-on-demand"], "--no-esi-push"),
            (
                &["--no-esi-push", "--esi-review-minutes", "10"],
                "--no-esi-push",
            ),
            (
                &["--esi-session-only", "--esi-remember", "pilot"],
                "--esi-session-only",
            ),
            (
                &["--esi-session-only", "--esi-check-on-start"],
                "--esi-check-on-start",
            ),
            (
                &["--esi-registration", "r.json", "--esi-review-minutes", "10"],
                "--esi-push-on-demand",
            ),
            (
                &["--esi-registration", "r.json", "--esi-push-minutes", "10"],
                "--esi-push-on-demand",
            ),
            (
                &[
                    "--esi-registration",
                    "r.json",
                    "--esi-push-on-demand",
                    "--esi-review-minutes",
                    "0",
                ],
                "--esi-review-minutes",
            ),
            (
                &[
                    "--esi-registration",
                    "r.json",
                    "--esi-push-on-demand",
                    "--esi-push-minutes",
                    "-5",
                ],
                "--esi-push-minutes",
            ),
            (
                &[
                    "--esi-registration",
                    "r.json",
                    "--esi-push-on-demand",
                    "--esi-review-minutes",
                    "+5",
                ],
                "--esi-review-minutes",
            ),
            (
                &[
                    "--esi-registration",
                    "r.json",
                    "--esi-push-on-demand",
                    "--esi-push-minutes",
                    "1.5",
                ],
                "--esi-push-minutes",
            ),
            (
                &[
                    "--esi-registration",
                    "r.json",
                    "--esi-push-on-demand",
                    "--esi-review-minutes",
                ],
                "--esi-review-minutes",
            ),
            (
                &[
                    "--esi-registration",
                    "r.json",
                    "--esi-push-on-demand",
                    "--esi-review-minutes",
                    "99999999999999999999999",
                ],
                "--esi-review-minutes",
            ),
            (
                &[
                    "--esi-registration",
                    "r.json",
                    "--esi-push-on-demand",
                    "--esi-push-minutes",
                    "307445734561825860",
                ],
                "--esi-push-minutes",
            ),
            (
                &[
                    "--esi-registration",
                    "r.json",
                    "--esi-push-on-demand",
                    "--esi-review-minutes",
                    "307445734561825861",
                ],
                "overflows seconds",
            ),
            (
                &[
                    "--esi-registration",
                    "r.json",
                    "--esi-push-on-demand",
                    "--esi-review-minutes",
                    "5",
                    "--esi-review-minutes",
                    "6",
                ],
                "--esi-review-minutes",
            ),
            (
                &[
                    "--esi-registration",
                    "r.json",
                    "--esi-push-on-demand",
                    "--esi-push-on-demand",
                ],
                "--esi-push-on-demand",
            ),
            (
                &[
                    "--esi-registration",
                    "r.json",
                    "--esi-remember",
                    "p",
                    "--esi-check-on-start",
                    "--esi-push-on-demand",
                ],
                "--esi-check-on-start",
            ),
            (
                &["--esi-registration", "r.json", "--esi-check-on-start"],
                "--esi-check-on-start",
            ),
        ];
        for (argv, expected) in cases {
            let err = esi_options(&args(argv))
                .err()
                .unwrap_or_else(|| panic!("expected error for {argv:?}"));
            assert!(
                err.to_string().contains(expected),
                "argv={argv:?}: expected {expected:?} in {err}"
            );
        }
    }
}
