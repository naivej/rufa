use std::{ffi::OsString, path::PathBuf, sync::Arc};

use rmcp::{
    Json, RoleServer, ServerHandler, ServiceExt,
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{ProgressNotificationParam, ServerCapabilities, ServerConfig},
    service::RequestContext,
    tool, tool_handler, tool_router,
    transport::{async_rw::AsyncRwTransport, stdio},
};
use rufa::preview::{
    AttachProfile, AttachResult, BackupSavedFits, BrowseCatalog, BrowseSavedFits, CaptureFit,
    CaptureResult, CatalogItem, CatalogPage, DeriveFit, DeriveResult, Environment,
    EstimateFitPrice, EvaluateFits, EvaluateFleet, EvaluateLocalFits, EvaluateRemoteRepairGraph,
    EvaluateRemoteRepairTimeGraph, EvaluationResult, ExportFit, ExportResult, ExportSavedHtml,
    FitFilesImport, FleetEvaluation, ImportFitFiles, ImportSkillText, ImportedSkillText,
    InspectCatalogItem, InspectPyfaPreferences, Issue, LocalEvaluationResult, Preview,
    PriceEstimate, PyfaPreferences, ReleaseResult, ReleaseWorkspace, RemoteRepairGraphEvaluation,
    RemoteRepairTimeEvaluation, RetainFit, RetentionResult, SavedFitPage, SavedFitsBackup,
    SavedHtmlReport, SearchHandle, SearchRequest, SearchStatus,
};
#[cfg(windows)]
use rufa::preview::{
    CaptureLiveFit, CopySavedFit, DeleteSavedFit, LiveDesktop, PrepareOfflineSave,
    PreparedOfflineSave, RecoverDeletedFit, RecoverSaveReceipt, SaveFit, SaveResult,
    live_client::LiveClient,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[cfg(windows)]
mod esi;

// Eight 4096-byte EFT inputs can expand sixfold under JSON escaping.
const MAX_INPUT_LINE_BYTES: usize = 256 * 1024;

#[derive(Clone)]
struct Server {
    preview: Arc<Preview>,
    tool_router: ToolRouter<Self>,
    #[cfg(windows)]
    live: Option<LiveDesktop>,
    #[cfg(windows)]
    esi: Option<Result<Arc<esi::Esi>, Issue>>,
}

#[cfg(windows)]
const ESI_TOOLS: &[&str] = &[
    "begin_esi_connection",
    "get_esi_connection",
    "cancel_esi_connection",
    "read_esi_character",
    "release_esi_connection",
];

#[cfg(windows)]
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

#[cfg(windows)]
#[derive(Serialize, JsonSchema)]
struct LiveDeployment {
    profile_generation: String,
    effective_fit_capture: bool,
    temporary_skill_capture: bool,
    replace_active_fit: bool,
}

// Schemars omits the root type for union schemas. Every variant here is an object.
fn object_schema<T: JsonSchema + 'static>() -> Arc<rmcp::model::JsonObject> {
    let mut schema = (*rmcp::handler::server::common::schema_for_type::<T>()).clone();
    schema.insert("type".into(), "object".into());
    Arc::new(schema)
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

#[tool_router]
impl Server {
    #[cfg(windows)]
    #[tool(
        description = "Start a five-minute EVE sign-in attempt. Present sign_in_url to the player. They open the local Rufa page in a browser on the machine running Rufa, choose Continue, and sign in on EVE Online. Never ask for credentials or callback data. Use get_esi_connection with attempt to check the outcome. Consent is limited to reading skills and saved fittings."
    )]
    fn begin_esi_connection(&self) -> Result<Json<esi::BeginResult>, Json<Issue>> {
        self.esi()?.begin().map(Json).map_err(Json)
    }

    #[cfg(windows)]
    #[tool(
        description = "Check the result of begin_esi_connection using its attempt handle. Wait while the player is signing in. A connected result returns the character, granted scopes and a connection handle for read_esi_character. Start again if sign-in expires."
    )]
    fn get_esi_connection(
        &self,
        Parameters(request): Parameters<esi::AttemptRequest>,
    ) -> Result<Json<esi::AttemptStatus>, Json<Issue>> {
        self.esi()?
            .status(&request.attempt, false)
            .map(Json)
            .map_err(Json)
    }

    #[cfg(windows)]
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

    #[cfg(windows)]
    #[tool(
        description = "Read the connected character’s skills or saved EVE fittings. Supply the connection handle and resource skills or fittings. Skills include trained and active levels. Use trained levels for fit skill requirements. If Rufa reports esi_reauth_required, start a new EVE sign-in."
    )]
    async fn read_esi_character(
        &self,
        Parameters(request): Parameters<esi::ReadRequest>,
    ) -> Result<Json<esi::ReadResult>, Json<Issue>> {
        self.esi()?.read(request).await.map(Json).map_err(Json)
    }

    #[cfg(windows)]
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

    #[tool(
        description = "Browse raw pinned game data by case-insensitive literal English name substring. Supply at least 3 characters; optionally filter category_id, group_id and raw published flag. Results are ordered by type ID and paginated. This is not Pyfa market search: jargon, regex, market visibility overrides and localized names are not applied. Catalog presence does not imply fitting or evaluation support."
    )]
    fn browse_catalog(
        &self,
        Parameters(request): Parameters<BrowseCatalog>,
    ) -> Result<Json<CatalogPage>, Json<Issue>> {
        self.preview.browse_catalog(request).map(Json).map_err(Json)
    }

    #[tool(
        description = "Inspect one exact type_id in the pinned catalog for its group, category, publication, raw variation parent and raw French, Japanese, Korean, Russian and Chinese names. A null name means the database has no translation. variation_type_ids lists Pyfa's English-locale variation family in type ID order, including unpublished items and forced overrides. Drone and fighter families can use a shared group. Implant families can depend on the English name. Booster families depend on slot and market group. Catalog discovery and fitting support are checked independently. Unknown IDs are rejected."
    )]
    fn inspect_catalog_item(
        &self,
        Parameters(request): Parameters<InspectCatalogItem>,
    ) -> Result<Json<CatalogItem>, Json<Issue>> {
        self.preview
            .inspect_catalog_item(request)
            .map(Json)
            .map_err(Json)
    }

    #[tool(
        description = "Choose where to keep a fit revision. Use destination memory with workspace and revision to confirm it stays pinned until the workspace is released or this server exits. On a managed Windows profile use destination pyfa with save containing a save_fit request. Use mode replace for a live candidate with eligible save_base, expected_source_revision and expected_pilot_revision from that base, and expected_effective_revision from the live capture. This changes the first launcher charge of the active Kestrel and gives Pyfa one Undo entry. Check persistence and desktop visibility in the receipt. Retry the same save and operation_id for the same result.",
        input_schema = object_schema::<RetainFit>()
    )]
    async fn retain_fit(
        &self,
        Parameters(request): Parameters<RetainFit>,
        _context: RequestContext<RoleServer>,
    ) -> Result<Json<RetentionResult>, Json<Issue>> {
        match request {
            RetainFit::Memory {
                workspace,
                revision,
            } => self
                .preview
                .retain_in_memory(workspace, revision)
                .map(Json)
                .map_err(Json),
            #[cfg(windows)]
            RetainFit::Pyfa { save } => {
                self.save_fit(Parameters(*save), _context)
                    .await
                    .map(|Json(result)| {
                        Json(RetentionResult::Pyfa {
                            save: Box::new(result),
                        })
                    })
            }
        }
    }

    #[tool(
        description = "Show the engine, supported inputs, metrics, resource_fields and validation status before evaluating fits. implementation.pyfa identifies the target Pyfa release, EVE client build and game database dump time in Unix seconds. Use resource_fields to identify the fitting resource values in each result."
    )]
    fn describe_environment(&self) -> Json<Environment> {
        Json(self.preview.describe())
    }

    #[tool(
        description = "Attach a Pyfa profile for read-only access to committed saved data. Supply the absolute local path of its save directory in save_directory. The supported saved-data schema is 51. The result identifies the profile, Pyfa target, schema, and persisted source state. Use the returned profile handle with capture_fit."
    )]
    fn attach_profile(
        &self,
        Parameters(request): Parameters<AttachProfile>,
    ) -> Result<Json<AttachResult>, Json<Issue>> {
        self.preview.attach_profile(request).map(Json).map_err(Json)
    }

    #[tool(
        description = "Browse committed saved fits in an attached Pyfa profile. Filter by ship_type_id or search case-insensitive words in the fit and hull names. Names over 4096 UTF-8 bytes are omitted; unresolved_name_matches counts scanned rows that might match search text in an omitted name. Results are ordered by fit ID. Pass next_after_id back as after_id to continue, including after an empty page. Each page reads its own SQLite snapshot. Use capture_fit on a nonnegative fit ID to check fit support and create a workspace revision."
    )]
    fn browse_saved_fits(
        &self,
        Parameters(request): Parameters<BrowseSavedFits>,
    ) -> Result<Json<SavedFitPage>, Json<Issue>> {
        self.preview
            .browse_saved_fits(request)
            .map(Json)
            .map_err(Json)
    }

    #[tool(
        description = "Inspect selected persisted Pyfa v2.70.0 preferences for an attached Windows profile. Read HTML export, update notification, module-fill visibility, locale and price component switches. price_includes reports cargo, drones and fighters together, and implants and boosters together. Pass its cargo.value as include_cargo to estimate_fit_price to use the saved cargo choice. Each value identifies a persisted key or the Pyfa default. File hashes identify the snapshots. The default HTML path uses the attached directory. Unsupported or corrupt settings and selected text over 4096 UTF-8 bytes return a typed issue."
    )]
    fn inspect_pyfa_preferences(
        &self,
        Parameters(request): Parameters<InspectPyfaPreferences>,
    ) -> Result<Json<PyfaPreferences>, Json<Issue>> {
        self.preview
            .inspect_pyfa_preferences(request)
            .map(Json)
            .map_err(Json)
    }

    #[tool(
        description = "Capture a committed saved fit and pilot from an attached profile into an immutable workspace revision. Supply the profile handle and numeric fit_id. Omit workspace to create one. Set combat_profiles to true to capture the fit's saved incoming damage and target profiles. The result identifies the workspace, revision, and captured provenance. Use pilots [\"captured\"] in evaluate_fits to use the captured pilot. This tool reads persisted profile state."
    )]
    fn capture_fit(
        &self,
        Parameters(request): Parameters<CaptureFit>,
    ) -> Result<Json<CaptureResult>, Json<Issue>> {
        self.preview.capture_fit(request).map(Json).map_err(Json)
    }

    #[cfg(windows)]
    #[tool(
        description = "Duplicate the independent saved Kestrel in the registered offline Pyfa profile. Use profile_generation from prepare_offline_save and the expected source and pilot revisions from capture_fit. Supply fit_id and a unique operation_id. Pyfa's name is the source name plus ' copy'. Copy accepts source names up to 128 UTF-8 bytes and produces names up to 133 bytes. Shorten longer names with rename_saved_fit before copying them again. Duplicate names are allowed. The copy receives independent fit and module rows, the original notes and shared local pilot. It uses Pyfa's Uniform default. This scope requires the qualified 13-row Kestrel including empty slots and a local pilot with default level 3 and Missile Launcher Operation 4. Fits with account associations, additional equipment or command and projection relationships are outside this scope. Retry identical inputs with the same operation_id or call recover_save_receipt after a lost reply. The receipt verifies committed state."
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

    #[cfg(windows)]
    #[tool(
        description = "Permanently remove one qualified independent Kestrel from the registered offline Pyfa profile. Select the saved fit_id explicitly, get profile_generation from prepare_offline_save, and pass the expected saved and pilot revisions from capture_fit. Use a unique operation_id. This scope requires the 13-row Kestrel including empty slots, and a local pilot with default level 3 and Missile Launcher Operation 4. Account associations, projection and command relationships, and additional equipment prevent deletion. Delete accepts existing names up to 133 UTF-8 bytes, including generated copy names. A verified protected preimage is written before changing fit rows. The delete receipt records the former saved fit ID and name. Retry identical inputs or call recover_save_receipt after a lost reply. To restore the original fit ID and rows from that receipt, call recover_deleted_fit with the deletion operation ID and a fresh operation ID."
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

    #[cfg(windows)]
    #[tool(
        description = "Rename the independent saved Kestrel in the registered offline Pyfa profile. Use profile_generation from prepare_offline_save. From capture_fit set expected_source_revision to revision.source.capture.saved_fit_revision and expected_pilot_revision to revision.source.capture.pilot_revision. Supply fit_id, operation_id and a nonempty new name without NUL. The existing name can contain up to 133 UTF-8 bytes. The new name can contain up to 128 UTF-8 bytes. Duplicate names are accepted. The qualified four-launcher Kestrel requires a local pilot at default level 3 with Missile Launcher Operation 4 and no account association. Custom triggers on fits or miscdata prevent writes. A changed name returns the pre-write backup and durable receipt. Retry identical inputs with the same operation_id or call recover_save_receipt after restart. A matching current name returns unchanged without a backup or receipt."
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

    #[cfg(windows)]
    #[tool(
        description = "Prepare offline saving for the attached profile registered by the server operator at startup. Supply profile only. The operator must ensure every Pyfa launch and migration for this profile uses the same lease. The returned profile_generation is fixed at startup; paths and coordination are not chosen by MCP callers."
    )]
    fn prepare_offline_save(
        &self,
        Parameters(request): Parameters<PrepareOfflineSave>,
    ) -> Result<Json<PreparedOfflineSave>, Json<Issue>> {
        self.preview
            .prepare_offline_save(request)
            .map(Json)
            .map_err(Json)
    }

    #[cfg(windows)]
    #[tool(
        description = "Show the registered desktop profile generation, effective capture, temporary skill and active replacement capabilities. Attach the registered profile and use this generation in capture_live_fit or save_fit."
    )]
    fn describe_live_desktop(&self) -> Result<Json<LiveDeployment>, Json<Issue>> {
        self.live
            .as_ref()
            .map(|desktop| {
                Json(LiveDeployment {
                    profile_generation: desktop.generation().to_owned(),
                    effective_fit_capture: desktop.capture_enabled(),
                    temporary_skill_capture: desktop.temporary_skill_capture(),
                    replace_active_fit: desktop.replace_enabled(),
                })
            })
            .ok_or_else(|| {
                Json(Issue::new(
                    "desktop_unavailable",
                    "profile",
                    "Start MCP with the cooperating desktop registration.",
                    true,
                ))
            })
    }

    #[cfg(windows)]
    #[tool(
        description = "Capture the active, visible Pyfa Kestrel from the cooperating Windows desktop into an immutable workspace revision. Supply the attached profile and profile_generation from describe_live_desktop. Omit workspace to create one. Supports the qualified Kestrel with Scourge (210) or Inferno (211) in its first launcher, nullsec defaults and the custom pilot with default level 3 and Missile Launcher Operation at 4 or 5. A temporary change from 4 to 5 includes its active and saved levels in pilot_skill_edits. Enable Pyfa's Ammo, Base Name and State columns and close open editors. Retry desktop_busy after the view refreshes. For the effective pilot, call evaluate_fits with pilots [\"captured\"] and metrics omitted. Live capture is read-only."
    )]
    async fn capture_live_fit(
        &self,
        Parameters(request): Parameters<CaptureLiveFit>,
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
        desktop
            .capture_fit(&self.preview, request, &context.ct)
            .await
            .map(Json)
            .map_err(Json)
    }

    #[cfg(windows)]
    #[tool(
        description = "Create a named fit from a saved Kestrel candidate with the first launcher changed from 210 to 211. For an eligible live-derived candidate set mode to replace and supply the expected_effective_revision from the live capture plus the source and pilot revisions from its save_base. Replacement keeps the active fit name and ID and supports 210 or 211 in the first launcher. Use the attached profile, registered profile_generation, workspace, revision, source_fit_id and the source and pilot revisions from the capture. The server operator selects the offline profile or managed Pyfa desktop at startup. Retry identical inputs with the same operation_id. Changing open_after_save or any command input with that operation ID returns a conflict. A committed receipt identifies the saved fit and verified pre-write backup. Check desktop_visibility and open_action separately. With an offline save, a requested open stays pending. Recover uncertain outcomes with recover_save_receipt. The candidate stays in its workspace if the save fails."
    )]
    async fn save_fit(
        &self,
        Parameters(request): Parameters<SaveFit>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<SaveResult>, Json<Issue>> {
        match &self.live {
            Some(desktop) => desktop.save(&self.preview, request, &context.ct).await,
            None => self.preview.save_fit(request, &context.ct).await,
        }
        .map(Json)
        .map_err(Json)
    }

    #[cfg(windows)]
    #[tool(
        description = "Recover the durable receipt by attached profile, registered profile_generation and operation_id. Use this after restart or an uncertain save. The tool verifies the saved revision. Set apply_to_desktop to true to present the committed fit in the registered desktop using the open choice from its receipt. Recovery needs no workspace and never repeats the write."
    )]
    async fn recover_save_receipt(
        &self,
        Parameters(request): Parameters<RecoverSaveReceipt>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<SaveResult>, Json<Issue>> {
        match &self.live {
            Some(desktop) => desktop.recover(&self.preview, request, &context.ct).await,
            None => {
                self.preview
                    .recover_save_receipt(request, &context.ct)
                    .await
            }
        }
        .map(Json)
        .map_err(Json)
    }

    #[cfg(windows)]
    #[tool(
        description = "Recover the deleted qualified Kestrel preimage from a prior attested save receipt in the registered offline profile. Supply the attached profile, matching profile_generation, original_operation_id, a fresh operation_id and explicit open_after_save. Rejects existing IDs, changed pilot or settings, unattested backups and conflicts. Retry identical inputs with the same operation_id. Recovery preserves unrelated fits and returns its durable receipt. With open_after_save true, presentation is pending; after a managed desktop restart use recover_save_receipt with apply_to_desktop true."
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
        input_schema = object_schema::<DeriveFit>(),
        description = "Create a bare Kestrel or Caracal, import EFT, bounded standard Kestrel Ship DNA, XML or offline ESI JSON, register a typed fleet fit or the Kestrel report example with an active 5MN Microwarpdrive I (434), edit a revision, or fork a revision into a fresh workspace. Create with {\"operation\":\"create\",\"title\":\"Example\",\"ship_type_id\":602}; omit workspace to create one. Ordinary Kestrel revisions admit install_module on an empty slot using slot, slot_index and supported type_id; the module starts unloaded. remove_module and unload_charge use slot and slot_index. Use move_module with to_slot_index to move or swap within the same rack. For ordinary Kestrel ammunition, add_cargo and set_cargo_quantity accept type_id and quantity. They change the first matching stack, and add_cargo creates a stack if needed. Create a Caracal with ship_type_id 621 and install Rocket Launcher I (10629) in high slots 0–4. Its supported charge and cargo is Mjolnir Rocket (2512), with ordinary move, state, unload and zero-remove semantics. Register a drone-only Dominix (645) with ordered Hobgoblin I (2454) or Warrior II (2488) stacks in fit.drones. Supply 1 to 64 stacks with up to 256 drones total. For this fit, use split_drone_stack with zero-based stack_index and a quantity smaller than the stack, including zero, or merge_drone_stacks with distinct zero-based source_index and target_index of the same type and a nonempty source. Each edit returns the affected stacks and the full ordered revision. Reuse an earlier immutable revision to recover that state. Module installation enforces the bounded equipment and Damage Control restriction. Results use null for an empty before or after slot. The base revision remains unchanged. On in-memory Kestrel revisions, set_state accepts overheated for Light Missile Launcher I (499). Use evaluate_local_fits for heated numerical comparisons. Saved or live captured heat and other equipment are outside this editing allowance. With no format, detect each supported EFT, XML, offline ESI JSON, standard DNA or complete fitting link independently. Supply eft_cfg explicitly for Config text. For example, import EFT with {\"operation\":\"import\",\"inputs\":[\"[Kestrel, Test]\\n\\nScourge Light Missile x100\\n\"]}. Ordinary Kestrel EFT accepts Scourge Light Missile, Inferno Light Missile and Scourge Rocket cargo rows in exact Name xN form with ASCII decimal quantities, including zero and leading zeroes. Repeated types sum in first-encounter order across sections, with a maximum of 4294967295 per type. Cargo rows do not occupy rack slots; mixed cargo and module sections collapse empty slots while separate rack sections preserve them. Other quantity items, non-ASCII quantities, mutations and cargo combined with offline or charge syntax are rejected. EFT inputs are limited to 32 lines and 4096 UTF-8 bytes. For EFT Config use {\"operation\":\"import\",\"format\":\"eft_cfg\",\"inputs\":[\"[Patrol]\\nLight Missile Launcher I,Scourge Light Missile\\nCargohold=Inferno Light Missile,0\\n\"]}. Each input is one bounded Kestrel.cfg-equivalent text with a lone [Title] header on its first line. Accepts up to eight inputs of 4096 UTF-8 bytes and 32 lines each. Use canonical Module or Module,Charge rows without added spaces. Supported charges load with Pyfa default module states. Cargohold=Name,quantity accepts ASCII decimal u32 quantities; omitting quantity defaults to one. Duplicate and zero cargo stacks remain separate and ordered. Unknown exact inline charge names and duplicate Damage Control I produce partial outcomes. Legacy charge aliases, including Caldari Navy and Standup aliases, and headers containing an XML declaration marker are rejected. Other equipment, incompatible charges, extra headers, notes, invalid quantities and overfull racks are rejected. EFT Config source kind and bytes survive edits and forks. EFT Config origins support EFT, XML, MultiBuy and ESI export. For DNA use {\"operation\":\"import\",\"format\":\"dna\",\"inputs\":[\"602:499;4:210;100::\"]}. DNA accepts a single canonical line or complete fitting link, ordinary supported modules within rack capacities, and their known charges as cargo. It rejects duplicate non-launcher modules and unsupported types. For XML use {\"operation\":\"import\",\"format\":\"xml\",\"inputs\":[\"<?xml version=\\\"1.0\\\"?><fittings><fitting name=\\\"Example\\\"><description/><shipType value=\\\"Kestrel\\\"/></fitting></fittings>\"]}. A batch accepts up to eight XML documents of at most 4096 UTF-8 bytes each, with one fitting per document. Use an XML 1.0 declaration with double-quoted version, optional double-quoted UTF-8 encoding and insignificant spaces, and the standard EVE fittings, fitting, shipType and empty description shape without namespaces, with canonical Kestrel and supported ordinary equipment. Modules take compact rack positions in encounter order, Pyfa default online or active states and no fitted charges. Supported ammunition in case-insensitive cargo flags remains in separate ordered stacks with ASCII decimal quantities from 0 to 4294967295. Review warnings for ammunition outside cargo, overfull racks and duplicate Damage Control I dropped by Pyfa. Repeated other supported non-launchers are allowed within rack capacity. Unfamiliar names and historical aliases, known out-of-scope equipment, notes, mutations, DTDs, noncanonical structure, other hulls and multi-fit documents are rejected. Empty descriptions including <description/> are required. Absent or empty titles become empty. After XML decoding Pyfa additionally decodes literal &lt; and &gt;. XML provenance and immutable source are retained. XML-origin revisions can be exported as EFT, XML, MultiBuy or ESI. For ESI use {\"operation\":\"import\",\"format\":\"esi\",\"inputs\":[\"{\\\"name\\\":\\\"Example\\\",\\\"ship_type_id\\\":602,\\\"description\\\":\\\"\\\",\\\"items\\\":[{\\\"flag\\\":27,\\\"quantity\\\":1,\\\"type_id\\\":499}]}\"]}. Accepts up to eight inputs of 8192 UTF-8 bytes each. Requires name, ship_type_id 602, empty description and items; reject malformed, missing or duplicate known fields, nonempty notes, unsupported types and non-unsigned numeric fields; ignore extra JSON fields. Flags and fitted quantities accept u64 values; cargo quantities accept u32 values. Stably sort numeric flags: 5 is cargo, 87 and 158 are rejected, other flags place modules compactly in their actual racks, ignoring fitted quantity. Modules are unloaded with Pyfa default states. Supported ammunition cargo remains separate in sorted stable order, at most 128 stacks with u32 quantities including zero. Partial issues report original item indexes for ammunition flagged as fitting, duplicate Damage Control I and rack overflow. Verbatim title and source provenance survive edits and forks. Empty items are valid to import but ESI export rejects them. ESI-origin revisions can be exported as EFT, XML or ESI in this slice. For a fork use {\"operation\":\"fork\",\"workspace\":1,\"base\":2}. The returned revision shares the original immutable inputs and can be edited independently. For a fleet fit use operation register with title and fit from describe_environment fleet.example_fits. Omit workspace to create one. Supply the same workspace for later revisions in a fleet. For an edit, supply workspace, base revision, and edits. For example, set a Basilisk repair module online with {\"operation\":\"edit\",\"workspace\":1,\"base\":2,\"edits\":[{\"edit\":\"set_state\",\"slot\":\"high\",\"slot_index\":0,\"state\":\"online\"}]}. Slot positions start at zero. Keep the returned revision IDs for evaluation."
    )]
    fn derive_fit(
        &self,
        Parameters(request): Parameters<DeriveFit>,
    ) -> Result<Json<DeriveResult>, Json<Issue>> {
        self.preview.derive(request).map(Json).map_err(Json)
    }

    #[tool(
        description = "Open a selection of 1 to 8 absolute local fitting file paths for review in a workspace. Each file may contain up to 64 KiB of UTF-8, optional UTF-8 BOM, or BOM-marked UTF-16. XML declaration takes priority over filename. Bracketed headings use the filename before the first dot as the EFT Config hull regardless of extension. One Kestrel file can have multiple bounded sections with notes. Repeated headers use Pyfa's first-occurrence slicing. Compatible ESI JSON or standard Ship DNA text can also be read. Up to 32 fittings across all files. XML supports Kestrel (602), Rifter (587) and Caracal (621) with notes and supported ordinary low, medium and high modules. It preserves up to 128 published cargo stacks in order, including ammunition, refit modules and other items. Pyfa routes drone and fighter types to their bay before reading the slot flag. Rifter and Caracal admit Hobgoblin I drone stacks. Rack-full, unavailable hardpoint and duplicate Damage Control I rows are reported as omissions. XML notes use Pyfa's default tag replacement. Native XML and Config resolve pinned Pyfa type aliases. Known hardware outside the scope produces a fitting rejection. Unresolved or unpublished XML hardware is reported as an omission. Review each file's format and each fitting's outcome, including any omissions or rejections. Unreadable, unrecognized and malformed XML or JSON files abort before workspace publication. MCP progress reports parsed files. Cancellation before publication leaves the workspace untouched. Returned revisions are in memory and the saved profile is untouched."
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
        description = "Back up a committed attached Pyfa profile's fit collection as a new EVE XML file. Supply profile and an absolute local path. Append .xml when the filename has no dot. Supports up to 32 Kestrels, Rifters and Caracals with the ordinary modules, drone stacks and published cargo accepted by import_fit_files. Any out-of-scope fit prevents publication. Pyfa XML preserves titles and notes within its 400-character limit. The file omits module states and slot gaps, active drone counts, fitting overrides, projected equipment, profile settings, pilots and fit relationships. Restoring uses default fitting restrictions and can omit exported modules, such as a third launcher on a Rifter. Fitted charges and carried items become exact consolidated cargo rows. Inspect import_fit_files warnings for omissions and the returned drone stacks for bay assignments. Per-type totals above the u32 import limit prevent backup publication. Returns fit IDs in file order, path, byte count and SHA-256. Cancellation before publication leaves no new file. An existing destination produces an error. Use import_fit_files to inspect this backup or Pyfa File Open to save a restored collection."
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
        description = "Export one effective workspace revision as text. For EFT use {\"workspace\":1,\"revision\":2,\"format\":\"eft\",\"include_cargo\":false}. For MultiBuy use {\"workspace\":1,\"revision\":2,\"format\":\"multi_buy\",\"loaded_charges\":true,\"include_cargo\":true}. For ESI use {\"workspace\":1,\"revision\":2,\"format\":\"esi\"}. ESI returns offline JSON. EFT preserves empty slots and offline states. Use xml for compact racks with loaded charges exported to cargo. MultiBuy combines item quantities without market prices. The dna and chat_link formats omit module positions and states. Use html_safe for an escaped EFT report (NUL in text returns invalid_html_text). The interchange scope is ordinary Kestrel equipment. Source format and equipment guards apply to edits and forks. Check the import outcome for omitted items before exporting. For Stats text or EFS 0.06 fitting JSON supply pilot all_0 or all_5, e.g. {\"workspace\":1,\"revision\":2,\"format\":\"stats\",\"pilot\":\"all_5\"}. Reports cover a bare Kestrel, one active Light Missile Launcher I in high slot 0, or the capacitor example in describe_environment. Use Scourge Light Missile or all unloaded launchers. The typed example also supports an active 5MN Microwarpdrive I in medium slot 0. Reports use equal incoming damage weights and reload off. For a saved collection use backup_saved_fits or export_saved_html."
    )]
    async fn export_fit(
        &self,
        Parameters(request): Parameters<ExportFit>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<ExportResult>, Json<Issue>> {
        self.preview
            .export_fit(request, &context.ct)
            .await
            .map(Json)
            .map_err(Json)
    }

    #[tool(
        description = "Export a committed saved-fit collection from one attached Pyfa profile. Send {\"profile\":1,\"mode\":\"full\"} to receive UTF-8 HTML text and a byte count and SHA-256. Full groups Frigate fits by ship name, then saved ID. It preserves each supported fit's EFT equipment and quantities and escapes the titles and EFT. The document uses self-contained formatting with no remote assets. Minimal lists each saved title and its copyable Ship DNA. Both modes report the IDs in the committed snapshot. Supports up to 32 saved ordinary Kestrels and empty-rack Rifters with optional Hobgoblin I stacks. Unsupported fitted equipment and mutations, projected module rows, fitted implants or boosters, and local fighters are rejected before publication. As in Pyfa EFT, projected drones and fighters are omitted. Pass an absolute local path to publish a new file atomically and return its path instead of text. Filenames without a dot receive .html. Existing files are protected and cancellation is checked before publication. The document has a 64 KiB limit. Mode and destination are explicit."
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
        description = "Estimate a created or imported ordinary Kestrel revision from caller-supplied fixed ISK quotes. Supports EFT, DNA, EFT Config, XML and offline ESI JSON, including file imports and subsequent edits and forks. Use {\"workspace\":1,\"revision\":1,\"quotes\":[{\"type_id\":602,\"unit_isk\":1000000},{\"type_id\":499,\"unit_isk\":null}],\"include_cargo\":true}. Omitted quotes and null are unavailable. Zero is a known quote. Cargo is included in the total by default. Results provide known subtotals, completeness, missing IDs and per-component type lines. Offline modules count. Ammunition counts when present in cargo. A zero-quantity stack needs no quote. Duplicate quotes, nonfinite or negative prices, arithmetic overflow and unsupported types, equipment or origins are rejected. Duplicate non-launcher modules are outside scope. Prices come entirely from the request."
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
        description = "Start a memory-only search over first-launcher charges 210 and 211 on a qualified Kestrel. Supply workspace, base, pilot, objective (thermal_dps, kinetic_dps, total_dps), and budget 1 or 2. Candidates run in that order and ties favor 210. One search runs at a time, with up to three queued and eight retained. The source and pilot are snapshotted before acceptance. Poll get_job, cancel with cancel_job, and release finished results with release_job. Job handles expire when the server process exits."
    )]
    fn start_search(
        &self,
        Parameters(request): Parameters<SearchRequest>,
    ) -> Result<Json<SearchStatus>, Json<Issue>> {
        self.preview.start_search(request).map(Json).map_err(Json)
    }

    #[tool(
        description = "Get progress and completed candidate scores for a search job in this server process. Coverage is partial unless both candidates succeeded."
    )]
    fn get_job(
        &self,
        Parameters(handle): Parameters<SearchHandle>,
    ) -> Result<Json<SearchStatus>, Json<Issue>> {
        self.preview.get_search(handle).map(Json).map_err(Json)
    }

    #[tool(
        description = "Request cancellation of a search. The current candidate completes before the search stops. Poll get_job for its terminal state and retained partial results."
    )]
    fn cancel_job(
        &self,
        Parameters(handle): Parameters<SearchHandle>,
    ) -> Result<Json<SearchStatus>, Json<Issue>> {
        self.preview.cancel_search(handle).map(Json).map_err(Json)
    }

    #[tool(
        description = "Release a completed or cancelled memory-only search and its results. Active jobs must be cancelled and allowed to stop first."
    )]
    fn release_job(
        &self,
        Parameters(handle): Parameters<SearchHandle>,
    ) -> Result<Json<SearchStatus>, Json<Issue>> {
        self.preview.release_search(handle).map(Json).map_err(Json)
    }

    #[tool(
        input_schema = object_schema::<EvaluateRequest>(),
        output_schema = object_schema::<EvaluateResponse>(),
        description = "Compare fit revisions in a workspace. For single ships use {\"workspace\":1,\"revisions\":[1,2],\"pilots\":[\"all_0\",\"all_5\"]}. Use captured for a saved pilot. Omit metrics for fitting. Use metrics {\"kind\":\"profiles\",\"profiles\":{\"incoming_damage_weights\":[100,0,0,0],\"target\":{\"resistances\":[0.1,0.2,0.3,0.4]}}} for HP, EHP and damage before and after target resistances. Damage arrays use EM, thermal, kinetic and explosive order. Omitted profiles inherit captured values or use Pyfa defaults. An empty target object selects the ideal target. Use metrics {\"kind\":\"graph\",\"graph\":{\"series\":\"shield_recharge_ehp_per_s\",\"samples_pct\":[0,25,50,100]}} for typed charge curves with units and ordered points. Set graph.x_axis to amount to return sample positions in HP, EHP or GJ. samples_pct selects positions from 0 to 100. For a passive time curve set graph.x_axis to time and supply starting_pct from 0 to 100 and strictly increasing samples_s from 0 to 3600. The capacitor time curves show passive recharge. For a simulated capacitor amount curve, set series to capacitor_amount_gj, x_axis to time and simulated to true. Starting charge defaults to 100 percent. Supply marker times in samples_s, a plot interval in plot_range_s, or both. Use seconds from 0 to 3600. Markers at or after the last simulation event return null. The plot includes both sides of an event jump and ends at the final event. Add incoming_damage_weights to metrics to set the EHP profile explicitly. Use metrics {\"kind\":\"capacitor\",\"trace\":{\"starting_cap_gj\":200,\"through_s\":60}} for ordered post-activation [seconds, GJ] points through the inclusive end time. Omit trace for the summary alone. Register one of describe_environment.capacitor.schedule_fits for additional schedules. Set metrics.factor_reload to true to include Merlin railgun reload. For the Kestrel with only a shield booster, set metrics.projected_modules to a type 533 neutralizer followed by a type 529 transmitter, each with range_m 0. For the bare Raven, supply type 27914 with charge_type_id 27924 and range_m 30000. For the Vedmak, supply metrics.spool with kind spool_scale and amount 0, 0.5 or 1, or kind cycles and amount 2. You may instead register its module with two unforced spool cycles and keep fit-wide spool at default. The Vedmak trace supports 0 through 120 seconds. For ECM Burst markers on the example Kestrel use metrics {\"kind\":\"ecm_burst_graph\",\"ecm_burst_graph\":{\"series\":\"damage_by_enemy_dps\",\"samples\":[1,200,600]}}. Other series are lock_time_by_scan_resolution, lock_uptime_by_scan_resolution and damage_by_scan_resolution. Supply 1 to 201 increasing samples in 1-1000 mm or 1-600 HP/s. See describe_environment for fixed defaults. Use apply_damps, enemy_dps, enemy_scan_resolution_mm, uptime_adjustment_s and max_cycles to adjust the graph. For Lock Time use metrics {\"kind\":\"lock_graph\",\"lock_graph\":{\"signatures_m\":[1,25,500]}}. It returns seconds for 1 to 201 increasing target signatures of at least 1 m. For Mobility use metrics {\"kind\":\"mobility_graph\",\"mobility_graph\":{\"series\":\"speed\",\"samples_s\":[0,1,30]}}. Series are speed and bump_speed in m/s, distance and bump_distance in m, and momentum in kg*m/s. Bump targets default to 1,300,000,000 kg and inertia 0.015; supply target_mass_kg for bump series and target_inertia for bump_distance. For Warp Time use metrics {\"kind\":\"warp_graph\",\"warp_graph\":{\"distances_m\":[0,150000],\"plot_range_m\":[0,7479893535000]}}. Distances use metres, normalized through Pyfa kilometres. Marker coordinates echo the requested metres. Plot bounds are clipped to the returned maximum warp range and use 500 intervals, or one point if clipped endpoints coincide. For Vedmak spool in Damage Stats use metrics.kind spool_time_graph. Register the Vedmak capacitor schedule fit and use All 5. Supply 1 to 201 seconds from 0 through 600, the stationary 400 m signature target at 10000 m, zero resistance, and series dps, volley or damage. For missile damage by time use metrics.kind missile_time_graph. Supply its explicit target, resistance fractions, series dps, volley or damage, and optional distance_m. Supply samples_s, plot_range_s or both. Magazine reloads are included. To compare an active Stasis Webifier II in medium slot 2, register the typed Kestrel and change apply_projected. The default is true. For applied missile DPS and volley use metrics {\"kind\":\"missile_graph\",\"missile_graph\":{\"ranges_m\":[1000,50000],\"target\":{\"radius_m\":25,\"signature_m\":38,\"speed_m_per_s\":350,\"angle_deg\":90},\"target_resistances\":[0,0,0.5,0],\"ignore_lock_range\":false}}. Use the qualified original Kestrel and All 5; describe_environment lists both target profiles. For a stored hisec fit with fit implants, use capture_fit with combat_profiles=true. Omit target or target_resistances to inherit that component from the captured target. Supply explicit values to override. Use All 5 or an equivalent captured pilot. For a four-launcher Light Missile Launcher II Application Profile, import the fit as EFT and use the large target, zero resistance and All tier. The result includes ammunition per marker and plot segment. For an Application Profile use metrics {\"kind\":\"application_profile\",\"application_profile\":{\"tier\":\"navy\",\"target\":{\"radius_m\":25,\"signature_m\":38,\"speed_m_per_s\":350,\"angle_deg\":90},\"target_resistances\":[0,0,0,0],\"distances_m\":[0,10000],\"include_plot\":true}}. Use the qualified original Kestrel, All 5 and no projections. Marker distances must be strictly increasing from 0 to 100000 m; the optional segment has 251 points over the chosen 0â€“100 km range, not Pyfa's fit-specific default. Supported tiers are t1, navy and all; target resistances are zero, [0.6,0.1,0,0.9] or [0,0,1,0]. The admitted view imposes no lock cutoff, applies target resistance, and uses attacker speed 120 m/s at 25 degrees. Projected fits are rejected so no projected effects are applied. The pinned fixture enables Ignore Lock Range and Apply Projected. For an EWAR graph, register a Kestrel with one or two matching type 527 webs, 12267 neutralizers, or 1969 dampeners with the 29015 targeting range script. Then use metrics {\"kind\":\"ewar_graph\",\"ewar_graph\":{\"series\":\"web\",\"ranges_m\":[0,10000],\"target_resistance\":0.25,\"ignore_lock_range\":false}}. The other series are \"neutralizer\" and \"lock_range_damp\". The latter accepts distances through 400000 m; the others through 300000 m. Incoming projections are outside scope. For an ordinary Remote Repairs time graph use {\"workspace\":1,\"remote_repair_time_graph\":{\"revision\":2,\"pilot\":\"all_5\",\"series\":\"total\",\"distance_m\":null,\"ignore_lock_range\":false,\"samples_s\":[0,8,40],\"plot_range_s\":[0,80]}}. Series rps and total return marker values and distinct plotted steps through 2500 seconds. Use the ordinary Basilisk example or register describe_environment.fleet.ancillary_repair_fit. Set the repairer active or online. Set ancillary_reload to false to model continuous ancillary repair. It defaults to true. For a Remote Repairs range curve, use {\"workspace\":1,\"remote_repair_graph\":{\"revision\":2,\"pilot\":\"all_5\",\"ranges_m\":[0,30000,80000],\"ignore_lock_range\":false}}. It accepts the active Basilisk example and returns ordered distance in m and average shield HP/s with its lock range. For a fleet, supply workspace and fleet with ships, links and optional swaps. Each ship has a unique id, revision and pilot. A stasis_web link takes source, recipient, active and range_m. Ships in this workflow report max_speed_m_per_s. See describe_environment.fleet.stasis_web_coverage for the qualified fits. A shield_repair or capacitor_transfer link takes source, recipient, active and range_m and applies one effect. To match a Pyfa fit projection with both Basilisk modules active, supply both links with the same active state and range. An energy_neutralizer link takes source, recipient, active and range_m. Use the qualified Medium Energy Neutralizer II Kestrel against the fitted Kestrel. Incoming drain is reported separately as remote_capacitor_drain_gj_per_s. A command_boost link takes source, recipient and active. Each swap takes ship_id and revision and changes only that ship's fit in the base scenario. The base result comes first. Fleet metrics report each ship's HP, resonance, paper DPS, incoming and outgoing HP/s and GJ/s. Call describe_environment for qualified fits, settings and limits. Review each variant outcome and issue."
    )]
    async fn evaluate_fits(
        &self,
        Parameters(request): Parameters<EvaluateRequest>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<EvaluateResponse>, Json<Issue>> {
        match request {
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
        }
        .map(Json)
        .map_err(Json)
    }

    #[tool(
        description = "Evaluate up to eight local fit and pilot candidates. Each candidate takes a pilot and either a typed fit or a flat workspace and revision reference. For example use {\"candidates\":[{\"fit\":{\"ship_type_id\":602},\"pilot\":{\"default_skill_level\":5,\"skill_levels\":{}}}]}. Fit and reference fields are mutually exclusive. References resolve workspace membership before evaluation and preserve the complete fit. Each referenced outcome echoes source with workspace and revision. Missing members and captured saved or live origins, including forks, return a typed issue for that candidate. Valid siblings still evaluate. Use evaluate_fits for captured contexts. Local evaluation uses hisec, fit implants, reload off, spool scale 1 and equal damage weights. Each ordered variant reports its pilot and either metrics or a typed issue. The guarded evaluator covers selected bare hulls and local module, cargo, mode and light-drone families. The qualified Caracal supports All 5 with a bare hull or loaded Rocket Launcher I modules. For sparse high slots supply explicit positions 0–4 for every module. Fully compact inline modules remain supported. An unloaded Caracal returns a typed issue. Unsupported hull, equipment and state combinations return an issue. It supports at most 64 modules per fit."
    )]
    async fn evaluate_local_fits(
        &self,
        Parameters(request): Parameters<EvaluateLocalFits>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<LocalEvaluationResult>, Json<Issue>> {
        self.preview
            .evaluate_local(request, &context.ct)
            .await
            .map(Json)
            .map_err(Json)
    }

    #[tool(
        description = "Convert Pyfa character-editor skill text into a local pilot for evaluate_local_fits. Supply text and an explicit base pilot representing a custom character. Lines use exact English skill names and Arabic levels 0–5 or uppercase Roman I–V. Applies prerequisite training and strict dependent clearing in line order. An unlearned skill is represented by effective level 0. Unknown names, invalid lines and oversized inputs fail atomically; unlike Pyfa's editor no partial changes occur. No profile or clipboard is changed."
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

    #[tool(description = "Release the workspace and revision handles when you finish.")]
    fn release_workspace(
        &self,
        Parameters(request): Parameters<ReleaseWorkspace>,
    ) -> Result<Json<ReleaseResult>, Json<Issue>> {
        self.preview.release(request).map(Json).map_err(Json)
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for Server {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_instructions("Call describe_environment for supported coverage. Use derive_fit to create or import fits or register a qualified typed fleet fit. Use attach_profile and capture_fit for committed fits. On a cooperating Windows desktop, discover the registration with describe_live_desktop and use capture_live_fit for the effective selected Kestrel. Use evaluate_fits for captured revisions and their Pyfa contexts. Use the fleet input to assign a fit revision and pilot to each named ship, add directed links, and evaluate revision swaps. Use evaluate_local_fits for typed local fits or eligible workspace revisions with explicit pilots. Windows save tools require an operator-configured managed offline profile or cooperating Pyfa desktop at startup. Release the workspace when you finish.")
    }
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
    #[cfg(windows)]
    let (remaining, esi_registration) = match remaining.as_slice() {
        [previous @ .., flag, path] if flag == "--esi-registration" => {
            (previous, Some(PathBuf::from(path)))
        }
        previous => (previous, None),
    };
    let preview = Preview::open(&eve_db)?;
    #[cfg(windows)]
    let (preview, live) = {
        let mut preview = preview;
        let live = match remaining {
            [] => None,
            [flag, profile, backup_flag, backup]
                if flag == "--offline-profile" && backup_flag == "--offline-backup" =>
            {
                preview
                    .register_offline_deployment(
                        std::path::Path::new(profile),
                        std::path::Path::new(backup),
                    )
                    .map_err(|issue| format!("{}: {}", issue.code, issue.detail))?;
                None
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
                Some(LiveDesktop::new(client))
            }
            _ => return Err(USAGE.into()),
        };
        (preview, live)
    };
    #[cfg(not(windows))]
    if !remaining.is_empty() {
        return Err("Managed profile saves require Windows.".into());
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async move {
        #[cfg(windows)]
        let esi =
            esi_registration.map(|path| esi::Registration::load(&path).and_then(esi::Esi::launch));
        #[cfg(windows)]
        let tool_router = {
            let mut router = Server::tool_router();
            if esi.is_none() {
                for tool in ESI_TOOLS {
                    router.remove_route(tool);
                }
            }
            router
        };
        #[cfg(not(windows))]
        let tool_router = Server::tool_router();
        let server = Server {
            preview: Arc::new(preview),
            tool_router,
            #[cfg(windows)]
            live,
            #[cfg(windows)]
            esi,
        };
        let (input, output) = stdio();
        let transport = AsyncRwTransport::<RoleServer, _, _>::new(input, output)
            .with_max_line_length(MAX_INPUT_LINE_BYTES);
        match server.serve(transport).await {
            Ok(service) => {
                service.waiting().await?;
            }
            Err(rmcp::service::ServerInitializeError::ConnectionClosed(_)) => {}
            Err(error) => return Err(error.into()),
        }
        Ok(())
    })
}
