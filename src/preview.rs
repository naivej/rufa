//! In-memory workspaces, saved fit capture, and fit comparisons.

mod addition_paste;
mod analysis;
mod attribute_override_edit;
mod builtin_implant_sets;
#[path = "preview/catalog.rs"]
mod catalog_browse;
mod catalog_prices;
mod character_links;
mod character_refresh;
mod character_roster_edit;
mod character_skill_edit;
pub use character_links::SavedEsiLink;
mod characters;
mod combat_profile_edit;
mod combat_profile_export;
mod combat_profile_import;
mod combat_profile_library;
mod combat_profiles;
mod dna;
mod drone_stacks;
mod dynamic_item;
pub use dynamic_item::{DynamicItemKey, DynamicItemResponse};
mod eft;
mod eft_cfg;
mod esi;
mod esi_import;
mod ewar;
mod fighter_variation;
mod fit_file_backup;
mod fit_files;
mod fitting_restrictions;
mod fleet;
mod implant_library;
mod implant_set_edit;
mod implant_set_import;
mod item_attributes;
mod item_effects;
mod item_text;
pub mod live_client;
mod live_mcp;
mod local_batch;
mod market_jargon;
mod market_overrides;
mod market_recent;
mod market_search;
mod market_tree;
mod model;
mod multi_buy;
mod mutated_drone;
mod mutated_module;
mod offline_mcp;
mod override_comparison;
mod override_csv;
mod pilot_security;
mod powergrid_limits;
mod preferences;
mod price;
mod price_cache_clear;
mod profile_settings;
mod profile_storage;
mod profiles;
mod projected_ecm;
mod projected_targeting;
mod purchase_plan;
mod purchase_revision;
mod raw_search;
mod replacements;
mod report;
mod report_html;
mod revision_batch;
mod saved_browser;
mod saved_fit_search;
mod scheduler;
mod search;
pub mod setup;
mod ship_groups;
mod skill_text;
mod sweep;
mod tengu;
mod vexor;
mod xml;

use std::{
    collections::{BTreeMap, HashMap},
    path::Path,
    sync::{Arc, Mutex},
};

use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

use crate::{
    CapacitorEvaluation, CatalogError, Fit, Module, ModuleState, PYFA_BUILD, Pilot,
    RefineEvaluator, Slot, Spool, SpoolKind, TypeId, VERSION, catalog, refine_data, refine_drones,
    refine_fighters,
    refine_scenario::{CapacitorSchedule, DISINTEGRATOR_MAX_CYCLES, VEDMAK},
};
pub use analysis::{Analysis, AnalyzeFits};
pub use attribute_override_edit::{
    AttributeOverrideResult, EditAttributeOverrides, EditedAttributeOverrides,
    ExportedAttributeOverrides, OverrideEdit, OverrideEditOutcome, OverrideEditReceipt,
    OverrideImport, OverrideValueChange,
};
pub use builtin_implant_sets::{BrowseBuiltinImplantSets, BuiltinImplantSet, BuiltinImplantSets};
pub use catalog_browse::{
    BrowseCatalog, CatalogItem, CatalogItemDetails, CatalogPage, CatalogView, GameDataLanguage,
    InspectCatalogItem,
};
pub use catalog_prices::{
    CatalogPriceComparison, CatalogPriceOrder, CatalogPriceRow, CompareCatalogPrices,
};
pub use character_refresh::{
    CharacterRefreshCommit, CharacterRefreshTarget, PreparedSkillRefresh, RefreshedCharacter,
    SecurityRefreshIssue, SkillRefresh,
};
pub use character_roster_edit::{
    CharacterClone, CharacterCloneChange, CharacterImplantChange, CharacterRosterEdit,
    CharacterRosterImplant, CharacterRosterSource, CharacterSecurityChange,
    EditSavedCharacterRoster, EditedCharacterRoster, EsiLinkChange, EvemonImportSummary,
    EvemonSkipReason, EvemonSkippedSkill, SavedCharacterState,
};
pub use character_skill_edit::{
    CharacterSkillEdit, CharacterSkillEditOutcome, CharacterSkillEditReceipt, CharacterSkillLevel,
    EditSavedCharacterSkills, EditedCharacterSkills,
};
pub use characters::{
    BrowseSavedCharacters, CharacterPreset, CharacterSecurityStatus, CharacterSecurityStatusSource,
    CharacterSkill, CharacterSkillSource, InspectPyfaCharacter, PyfaCharacter, SavedCharacter,
    SavedCharacterPage,
};
pub use combat_profile_edit::{
    CombatClearCounts, CombatGeometryInfinity, CombatGeometryValue, CombatProfileEdit,
    CombatProfileEditOutcome, CombatProfileEditResult, CombatProfileEditRow,
    CombatProfileEditValues, EditCombatProfiles, EditedCombatProfiles, EditedTargetValues,
    StoredCombatGeometry,
};
pub use combat_profile_export::{ExportCombatProfiles, ExportedCombatProfiles};
pub use combat_profile_import::{
    CombatImportLineIssue, CombatImportLineOutcome, CombatImportOutcome, CombatImportReceipt,
    ImportCombatProfiles, ImportedCombatProfileLine, ImportedCombatProfiles,
};
pub use combat_profile_library::{
    BrowseCombatProfiles, CombatProfileEntry, CombatProfileKind, CombatProfilePage,
};
use eft::{EftCatalog, ImportIssue, MAX_CACHED_IMPORTS};
pub use fit_file_backup::{BackupSavedFits, SavedFitsBackup};
pub use fit_files::{FitFilesImport, ImportFitFiles};
pub(crate) use fleet::RemoteRepairTimeSeries;
pub use fleet::{
    EvaluateFleet, EvaluateRemoteRepairGraph, EvaluateRemoteRepairTimeGraph, FleetEvaluation,
    FleetPilot, ProjectionAdjustment, ProjectionAdjustmentReason, RemoteRepairGraphEvaluation,
    RemoteRepairTimeEvaluation,
};
pub use implant_library::{
    BrowseSavedImplantSets, ExportSavedImplantSets, ExportedSavedImplantSets,
    InspectSavedImplantSet, SavedImplantSetDetail, SavedImplantSetPage,
};
pub use implant_set_edit::{
    EditSavedImplantSet, EditedSavedImplantSet, ImplantSetEdit, ImplantSetEditOutcome,
    ImplantSetEditRow, ImplantSetEditSnapshot,
};
pub use implant_set_import::{
    BlockOutcome, ImplantImportReceipt, ImportOutcome, ImportSavedImplantSets, ImportedBlock,
    ImportedLine, ImportedSavedImplantSets, LineOutcome,
};
pub use item_attributes::{AttributeComparison, CatalogAttribute};
pub use item_effects::CatalogEffect;
pub(crate) use live_mcp::inspect_live_replacement;
pub use live_mcp::{
    InspectLiveHistory, InspectLiveTabs, LiveDesktop, LiveHistory, LiveLogging, LiveLoggingAction,
    LiveTabs, ManageLiveLogging, SelectLiveFit, SelectedLiveFit, StepLiveHistory,
    SteppedLiveHistory,
};
pub use market_overrides::{AttributeOverrides, OverridePage, SavedOverride, UnresolvedOverride};
pub use market_recent::{BrowseRecentMarketItems, RecentMarketItems};
pub use market_tree::{
    BrowseMarketGroups, BrowseMarketItems, FitMarketCharges, MarketGroup, MarketGroupPage,
    MarketItemColumns, MarketItemPage, MarketMember,
};
pub use model::CaptureLiveFit;
use model::{
    AdjustedState, CapacitorEnvironment, CapturedPropulsionContext, Change, CrystalImplantContext,
    EftRackObservations, ExportFormat, FitEdit, FitEdits, FittedModule, GraphEnvironment,
    Implementation, Imported, LOCAL_SETTINGS, Limits, LocalCandidate, LocalFittingEnvironment,
    LocalRevisionReference, LocalVariant, ModuleMutation, PilotPreset, RevisionOrigin,
    RevisionView, SETTINGS, Settings, StructureSecurity, SupportedModule, SystemSecuritySelection,
    Variant,
};
pub use model::{
    AttachProfile, AttachResult, CaptureFit, CaptureResult, ComparisonMetrics, ComparisonRequest,
    ComparisonSettings, DeriveFit, DeriveResult, DetectedPyfaProfile, Environment, EvaluateFits,
    EvaluateLocalFits, EvaluationResult, ExportFit, ExportResult, ExportedFitFile, FittingLimit,
    ImportFormat, Issue, LocalColumn, LocalEvaluationResult, LocalFitMetrics, LocalMetrics,
    MutationClamp, ProfileAccess, ProjectedTargetingModule, ReactiveArmorPattern, ReleaseResult,
    ReleaseWorkspace, SavedFitRestrictionInspection,
};
pub use offline_mcp::{
    CopySavedFit, DeleteSavedFit, RecoverDeletedFit, RecoverSaveReceipt, SaveFit, SaveFitRequest,
    SaveResult,
};
pub use offline_mcp::{
    EditSavedFitNotes, EditSavedFitNotesResult, RenameSavedFit, RenameSavedFitResult,
    SelectSavedFitCombatProfiles, SelectSavedFitCombatProfilesResult, SelectSavedFitPilot,
    SelectSavedFitPilotResult,
};
pub use override_comparison::AttributeOverrideComparison;
pub use preferences::{
    AdditionsTabLabels, EsiPreferences, InspectPyfaPreferences, MarketMetaChoice,
    NetworkAccessPreferences, ProxyMode, ProxySettings, PyfaEsiServer, PyfaPreferences,
    ReopenFitsPreferences, StatViewMode,
};
#[doc(hidden)]
pub use preferences::{
    ApplicationProfileOptions, DamageStatsOptions, DroneGraphPreferences, PreferenceGroups,
    PyfaPreferencesInspection,
};
#[doc(hidden)]
pub use price::market::{
    MarketNetwork, MarketPriceInputs, MarketPriceItem, MarketProvider, MarketQuotePurpose, Quote,
    ResolveMarketQuotes, StoredPrice,
};
pub use price::{EstimateFitPrice, PriceEstimate};
pub use price_cache_clear::{
    ClearPriceCache, PriceCacheClear, PriceCacheClearOutcome, PriceCacheClearReceipt,
};
#[doc(hidden)]
pub use profile_storage::managed_save::NewFitDefaults;
pub use profile_storage::managed_save::{
    CoordinatedOfflineProfile, HistoryDirection, HistoryStep, HistoryStepReceipt,
    LiveHistoryStepWrite, LiveReplacement, ManagedLiveProfile, ManagedWrite, OfflineSaveCommand,
    OfflineSaveReceipt, ReplacementBase, ScopedSaveReceipt, inspect_profile_generation,
    verify_live_install, verify_offline_save, verify_offline_save_scoped,
};
use profiles::{Attachment, MAX_PROFILES, Profiles, SAVED_DATA_SCHEMA, SavedSource};
pub use purchase_plan::{PlanSavedFitPurchase, SavedFitPurchase};
pub use purchase_revision::PurchaseProvenance;
pub use replacements::MarketReplacements;
pub use report_html::{ExportSavedHtml, HtmlReportMode, SavedHtmlReport};
pub use saved_browser::{
    AddFitChoice, AddFitPage, BrowseAddFits, BrowseSavedFits, RecentSavedFit, RecentSavedFitList,
    RecentSavedFits, SavedCommandFit, SavedCommandLayout, SavedCommandSources, SavedFit,
    SavedFitPage, SavedFitTimeSource, SavedGenericLink,
};
pub use saved_fit_search::{SavedFitMatch, SavedFitSearch, SearchSavedFits};
use scheduler::{MAX_CACHED_RESULTS, MAX_EVALUATIONS, ScheduledPilot, Scheduler};
pub use search::{SearchHandle, SearchObjective, SearchRequest, SearchStatus};
pub use ship_groups::{
    BrowseShipGroups, ShipBrowserUiLocale, ShipGroupHull, ShipGroupPage, ShipGroupSummary, ShipRace,
};
pub use skill_text::{
    CatalogSkillDependent, CatalogSkillDependentPage, CatalogSkillInfo, CatalogSkillRequirement,
    ImportSkillText, ImportedSkillText, InspectCatalogSkills,
};
pub use sweep::{LocalCandidates, TypeSweep};

const MAX_WORKSPACES: usize = 8;
const MAX_REVISIONS: usize = 32;
const MAX_IMPORTS: usize = 8;
const MAX_EFT_BYTES: usize = 4096;
const MAX_EFT_LINES: usize = 32;
// The only admitted equipment whose group has a one-module fitting restriction.
const DAMAGE_CONTROL_I: crate::TypeId = 2046;
const CORE_SCANNER_PROBE_I: crate::TypeId = 30013;
const AFTERBURNER_I: crate::TypeId = 439;
const MAX_EDITS: usize = 8;
const MAX_VARIANTS: usize = 8;
const PILOTS: [PilotPreset; 3] = [PilotPreset::All0, PilotPreset::All5, PilotPreset::Captured];
const MAX_LOCAL_CANDIDATES: usize = 128;
// Eight 4096-byte EFT inputs can expand sixfold under JSON escaping.
pub const MAX_INPUT_LINE_BYTES: usize = 256 * 1024;
const MAX_COMPARISONS: usize = 16;
const REFINE_REVISION: &str = "489604fedc820e5739456716ce0def318a1eb8c9";
const CAPACITOR_EXAMPLE_EFT: &str = "[Kestrel, Four missiles with active tank]\n\n\
    Ballistic Control System I\nDamage Control I\n\n\
    1MN Afterburner I\nSmall Shield Booster I\nCap Recharger I\nSmall Shield Extender I\n\n\
    Light Missile Launcher I, Scourge Light Missile\n\
    Light Missile Launcher I, Scourge Light Missile\n\
    Light Missile Launcher I, Scourge Light Missile\n\
    Light Missile Launcher I, Scourge Light Missile\n";
const KESTREL_RACKS: [(Slot, usize); 4] = [
    (Slot::High, 4),
    (Slot::Med, 4),
    (Slot::Low, 2),
    (Slot::Rig, 3),
];

impl ImportFormat {
    fn for_text(self, raw: &str, index: usize) -> Result<Self, Issue> {
        if !matches!(self, Self::Auto) {
            return Ok(self);
        }
        if raw.len() > esi_import::MAX_BYTES {
            return Err(Issue::new(
                "resource_limit",
                format!("inputs[{index}]"),
                format!(
                    "A fitting text input can use at most {} UTF-8 bytes.",
                    esi_import::MAX_BYTES
                ),
                false,
            ));
        }
        let first = eft::first_content_line(raw).unwrap_or_default();
        Ok(Self::signature(first).unwrap_or(Self::Eft))
    }

    fn signature(first: &str) -> Option<Self> {
        Some(if eft_cfg::has_xml_declaration(first) {
            Self::Xml
        } else if first.starts_with('{') {
            Self::Esi
        } else if first.starts_with('[')
            && first
                .rsplit_once(']')
                .is_some_and(|(heading, _)| heading.contains(','))
        {
            Self::Eft
        } else if dna::signature(first).is_some() {
            Self::Dna
        } else {
            return None;
        })
    }
}

/// One client's in-memory workspaces, verified game data, and bounded evaluator.
pub struct Preview {
    drone_rolls: &'static refine_drones::mutation::Rolls,
    scrambler_bounds: crate::refine_scrambler::OptimalBounds,
    scrambler_clipboard: mutated_module::ScramblerClipboard,
    catalog: EftCatalog,
    browse_index: catalog_browse::BrowseIndex,
    attributes: item_attributes::AttributeIndex,
    item_text: item_text::ItemText,
    builtin_implant_sets: Box<[BuiltinImplantSet]>,
    skill_index: skill_text::SkillIndex,
    jargon: market_jargon::Cache,
    jargon_reads: Arc<Semaphore>,
    profiles: Mutex<Profiles>,
    workspaces: Mutex<Workspaces>,
    engine: Arc<RefineEvaluator>,
    scheduler: Scheduler,
    comparisons: Semaphore,
    searches: search::Searches,
    offline_registration: Option<offline_mcp::OfflineRegistration>,
    detected_profile: Option<DetectedPyfaProfile>,
    library_imports: Arc<Semaphore>,
    saved_capture_reads: Arc<Semaphore>,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct EsiPushItem {
    pub flag: String,
    pub type_id: TypeId,
    pub name: String,
    pub quantity: u64,
    pub is_loaded_magazine: bool,
}

pub struct PreparedEsiPush {
    pub workspace: u64,
    pub revision: u64,
    pub loaded_charges: bool,
    pub include_notes: bool,
    pub body: String,
    pub eft_text: String,
    pub ship_type_id: TypeId,
    pub ship_name: String,
    pub origin: String,
    pub final_name: String,
    pub name_truncated: bool,
    pub description_for_browser: String,
    pub notes_truncated: bool,
    pub items: Vec<EsiPushItem>,
    pub differences: Vec<String>,
    pub warnings: Vec<String>,
    pub fitting_diagnostics: Vec<String>,
}

impl PreparedEsiPush {
    /// Approximate heap and inline bytes retained while a prepared push body is held.
    pub fn retained_bytes(&self) -> usize {
        let Self {
            workspace: _,
            revision: _,
            loaded_charges: _,
            include_notes: _,
            body,
            eft_text,
            ship_type_id: _,
            ship_name,
            origin,
            final_name,
            name_truncated: _,
            description_for_browser,
            notes_truncated: _,
            items,
            differences,
            warnings,
            fitting_diagnostics,
        } = self;
        let strings = |list: &Vec<String>| {
            list.capacity() * size_of::<String>() + list.iter().map(String::capacity).sum::<usize>()
        };
        size_of::<Self>()
            + body.capacity()
            + eft_text.capacity()
            + ship_name.capacity()
            + origin.capacity()
            + final_name.capacity()
            + description_for_browser.capacity()
            + items.capacity() * size_of::<EsiPushItem>()
            + items
                .iter()
                .map(|i| i.flag.capacity() + i.name.capacity())
                .sum::<usize>()
            + strings(warnings)
            + strings(differences)
            + strings(fitting_diagnostics)
    }

    /// Bytes for the compact metadata fields kept after the prepared payload is released.
    pub fn compact_metadata_bytes(&self) -> usize {
        self.origin.len() + self.final_name.len() + self.ship_name.len()
    }
}

impl Preview {
    pub fn open(eve_db: &Path) -> Result<Self, CatalogError> {
        catalog::with_verified(eve_db, Self::from_database)
    }

    fn from_database(db: catalog::VerifiedDb) -> Result<Self, CatalogError> {
        // The smaller reference tables are independent of the main type scan.
        let reader = db.reader()?;
        std::thread::scope(|scope| {
            let reference = std::thread::Builder::new()
                .name("rufa-references".into())
                .spawn_scoped(scope, move || -> Result<_, CatalogError> {
                    let traits = item_text::Table::traits(&reader)?;
                    let rules = eft::EftRules::load(&reader)?;
                    Ok((traits, rules))
                })?;
            let (scanned, inventory) =
                refine_data::Snapshot::scan(&db, catalog_browse::Inventory::load)?;
            let shared_attributes = Arc::clone(&scanned.attributes);
            let fitting = std::thread::Builder::new()
                .name("rufa-fitting".into())
                .spawn_scoped(scope, move || -> Result<_, CatalogError> {
                    let snapshot = Arc::new(scanned.assemble()?);
                    let (scheduler, engine) = Scheduler::new(snapshot.clone())?;
                    Ok((snapshot, scheduler, engine))
                })?;
            let (traits, rules) = reference.join().map_err(|_| {
                CatalogError::Refine("catalog reference preparation stopped".into())
            })??;
            let indexes = inventory.index(&db, traits, &shared_attributes)?;
            let browse_index = indexes.browse;
            let skill_index = indexes.skills;
            let attributes = item_attributes::AttributeIndex::load(&db, shared_attributes)?;
            let scrambler_clipboard = mutated_module::ScramblerClipboard::load(&db, &browse_index)?;
            let builtin_implant_sets = builtin_implant_sets::load(&db, &browse_index)?;
            let (snapshot, scheduler, engine) = fitting
                .join()
                .map_err(|_| CatalogError::Refine("fitting preparation stopped".into()))??;
            let catalog = EftCatalog::from_catalog(rules, &browse_index, &snapshot)?;
            let item_text = indexes.text;
            Ok(Self {
                drone_rolls: snapshot.drone_rolls,
                scrambler_bounds: snapshot.scrambler.bounds,
                scrambler_clipboard,
                catalog,
                builtin_implant_sets,
                item_text,
                browse_index,
                attributes,
                skill_index,
                jargon: market_jargon::Cache::default(),
                jargon_reads: Arc::new(Semaphore::new(market_search::MAX_SUBSCRIBERS)),
                profiles: Mutex::new(Profiles::default()),
                workspaces: Mutex::new(Workspaces::default()),
                scheduler,
                engine,
                comparisons: Semaphore::new(MAX_COMPARISONS),
                searches: search::Searches::new(),
                offline_registration: None,
                detected_profile: None,
                library_imports: Arc::new(Semaphore::new(2)),
                saved_capture_reads: Arc::new(Semaphore::new(2)),
            })
        })
    }

    pub fn browse_catalog(&self, request: BrowseCatalog) -> Result<CatalogPage, Issue> {
        request.validate()?;
        let jargon = if let Some(profile) = request.profile {
            self.market_dictionary(profile, &CancellationToken::new())?
        } else {
            None
        };
        self.browse_index.browse(request, jargon.as_deref())
    }

    fn market_dictionary(
        &self,
        profile: u64,
        cancellation: &CancellationToken,
    ) -> Result<Option<Arc<market_jargon::Dictionary>>, Issue> {
        let attachment = self.profiles()?.get(profile)?;
        self.jargon.load(&attachment, cancellation)
    }

    pub async fn search_market_catalog(
        self: &Arc<Self>,
        request: BrowseCatalog,
        cancellation: CancellationToken,
    ) -> Result<CatalogPage, Issue> {
        request.validate()?;
        let jargon = if let Some(profile) = request.profile {
            market_search::check_cancelled(&cancellation)?;
            let permit = self.jargon_reads.clone().try_acquire_owned().map_err(|_| {
                Issue::new(
                    "market_search_busy",
                    "profile",
                    "Retry after the current Market profile reads finish.",
                    true,
                )
            })?;
            let preview = Arc::clone(self);
            let token = cancellation.clone();
            tokio::select! {
                biased;
                _ = cancellation.cancelled() => return Err(market_search::cancelled()),
                result = tokio::task::spawn_blocking(move || {
                    let _permit = permit;
                    preview.market_dictionary(profile, &token)
                }) => {
                    result.map_err(|_| market_search::read_failed())??
                }
            }
        } else {
            None
        };
        let preview = Arc::clone(self);
        let scan_jargon = jargon.clone();
        self.browse_index
            .browse_market_async(
                &request,
                jargon.as_deref(),
                &cancellation,
                move |text, language, cancellation| {
                    preview.browse_index.scan_market(
                        text,
                        language,
                        scan_jargon.as_deref(),
                        cancellation,
                    )
                },
            )
            .await
    }

    pub fn browse_market_groups(
        &self,
        request: BrowseMarketGroups,
    ) -> Result<MarketGroupPage, Issue> {
        self.browse_index.browse_market_groups(request)
    }

    pub fn browse_market_items(&self, request: BrowseMarketItems) -> Result<MarketItemPage, Issue> {
        self.browse_market_items_cancellable(request, CancellationToken::new())
    }

    pub fn browse_market_items_cancellable(
        &self,
        request: BrowseMarketItems,
        cancellation: CancellationToken,
    ) -> Result<MarketItemPage, Issue> {
        request.validate()?;
        if let Some(group) = request.market_group_id {
            return self.browse_index.browse_market_items(&request, group);
        }
        if let Some(selection) = request.attribute_overrides {
            let profile = self.profiles()?.get(selection.profile)?;
            return selection.browse(
                &profile,
                &request,
                &self.browse_index,
                &self.attributes,
                cancellation,
            );
        }
        let selection = request.fit_charges.expect("validated Market selector");
        let revision = self
            .lock()?
            .revision(
                selection.workspace,
                selection.revision,
                "fit_charges.revision",
            )
            .map_err(|mut issue| {
                if issue.field == "workspace" {
                    issue.field = "fit_charges.workspace".into();
                }
                issue
            })?;
        let fit = &revision.fit;
        let hull = fit.ship_type_id;
        if !matches!(hull, refine_data::KESTREL | refine_data::CARACAL)
            || !revision.projected_ecm.is_empty()
            || !revision.projected_modules.is_empty()
            || fit.modules.iter().any(|module| {
                module.mutation.is_some()
                    || !(eft::supports_rig(hull, module.type_id)
                        || ordinary_modules(hull).any(|spec| spec.id == module.type_id))
            })
        {
            return Err(Issue::new(
                "unsupported_market_charge_fit",
                "fit_charges.revision",
                "Use an ordinary Kestrel or Caracal revision with standard fitting modules and without projections or mutated modules.",
                false,
            ));
        }
        let mut ids = Vec::new();
        if !request.empty_filter() {
            for module in &fit.modules {
                ids.extend_from_slice(self.catalog.compatible_charges(module.type_id));
            }
            ids.sort_unstable();
            ids.dedup();
        }
        Ok(self.browse_index.market_item_page(&request, &ids, None))
    }

    pub fn import_skill_text(&self, request: ImportSkillText) -> Result<ImportedSkillText, Issue> {
        self.skill_index.import(request)
    }

    pub async fn inspect_catalog_item(
        &self,
        request: InspectCatalogItem,
        cancellation: CancellationToken,
    ) -> Result<CatalogItemDetails, Issue> {
        let (include_damage_weights, include_attributes, compare_attributes, include_effects) =
            match &request {
                InspectCatalogItem::Id {
                    include_damage_weights,
                    include_attributes,
                    compare_attributes,
                    include_effects,
                    ..
                }
                | InspectCatalogItem::Name {
                    include_damage_weights,
                    include_attributes,
                    compare_attributes,
                    include_effects,
                    ..
                } => (
                    *include_damage_weights,
                    *include_attributes,
                    *compare_attributes,
                    *include_effects,
                ),
            };
        let (type_id, rigs, compare, skill_info, description, traits, language, item_columns) =
            match request {
                InspectCatalogItem::Id {
                    type_id,
                    replacement_rigs,
                    compare_prices,
                    skill_info,
                    include_description,
                    include_traits,
                    game_data_language,
                    include_item_columns,
                    ..
                } => (
                    type_id,
                    replacement_rigs,
                    compare_prices,
                    skill_info,
                    include_description,
                    include_traits,
                    game_data_language,
                    include_item_columns,
                ),
                InspectCatalogItem::Name {
                    name,
                    replacement_rigs,
                    compare_prices,
                    skill_info,
                    include_description,
                    include_traits,
                    game_data_language,
                    include_item_columns,
                    ..
                } => {
                    if name.len() > 256 {
                        return Err(Issue::new(
                            "invalid_name",
                            "name",
                            "Supply at most 256 UTF-8 bytes.",
                            false,
                        ));
                    }
                    let id = self.catalog.resolve_type(&name)
                        .map_err(|ids| Issue::new("ambiguous_type", "name", format!("Multiple types share this name. Choose a type_id from {ids:?}."), false))?
                        .ok_or_else(|| Issue::new("unknown_type", "name", "No exact English or localized name matched after Pyfa's single alias lookup.", false))?;
                    (
                        id,
                        replacement_rigs,
                        compare_prices,
                        skill_info,
                        include_description,
                        include_traits,
                        game_data_language,
                        include_item_columns,
                    )
                }
            };
        let mut details = self
            .browse_index
            .inspect(type_id, rigs.as_deref(), item_columns)?;
        let text_index = language.unwrap_or_default().item_text_index();
        if description {
            details.description = self.item_text.description(type_id, text_index);
        }
        if traits {
            details.traits = self.item_text.traits(type_id, text_index);
        }
        if include_damage_weights {
            details.damage_weights = catalog_browse::item_damage_weights(type_id);
        }
        if include_attributes {
            details.attributes = Some(self.attributes.for_item(type_id, |id| {
                self.browse_index.item(id).map(|item| item.name.clone())
            }));
        }
        if compare_attributes {
            details.attribute_comparison = Some(Box::new(
                self.attributes
                    .compare(&self.browse_index, &details.variation_type_ids)?,
            ));
        }
        if include_effects {
            let effects = item_effects::for_item(type_id);
            details.assistive = Some(effects.iter().any(|effect| effect.assistive));
            details.offensive = Some(effects.iter().any(|effect| effect.offensive));
            details.effects = Some(effects);
        }
        if let Some(request) = skill_info {
            details.skill_info = Some(self.skill_index.inspect(
                type_id,
                request,
                &self.browse_index,
                language.unwrap_or_default(),
            )?);
        }
        if let Some(compare) = compare {
            details.price_comparison = Some(Box::new(
                self.compare_catalog_prices(&details.variation_type_ids, compare, cancellation)
                    .await?,
            ));
        }
        Ok(details)
    }

    pub fn set_detected_profile(&mut self, profile: Option<DetectedPyfaProfile>) {
        self.detected_profile = profile;
    }

    pub fn detected_pyfa_profile(&self) -> Option<DetectedPyfaProfile> {
        self.detected_profile.clone()
    }

    pub fn describe(&self) -> Environment {
        Environment {
            implementation: implementation(),
            detected_pyfa_profile: self.detected_pyfa_profile(),
            supported_hull: refine_data::KESTREL,
            modules: refine_data::MODULES
                .iter()
                .map(|module| SupportedModule {
                    type_id: module.id,
                    slot: module.slot(),
                    default_state: module.default_state(),
                    charge_type_ids: module.charges,
                })
                .collect(),
            metrics: RefineEvaluator::METRIC_FIELDS,
            resource_fields: RefineEvaluator::RESOURCE_FIELDS,
            pilots: PILOTS,
            settings: SETTINGS,
            capacitor: CapacitorEnvironment {
                tool: "evaluate_fits",
                coverage: "Use the example Kestrel with its afterburner and shield booster active or online. Register a schedule fit for the warp core stabilizer, projected effects or spool at All 5, or the railgun at All 0 or All 5. On an All 5 Kestrel, use one active Small Energy Nosferatu II (13001) locally or project it onto a bare recipient at 5000 or 7500 m. Set projected state to online to disable the link. The railgun accepts factor_reload on or off. The Vedmak trace supports up to 120 seconds.",
                pilots: &[PilotPreset::All0, PilotPreset::All5],
                trace_through_s_max: CapacitorEvaluation::MAX_TRACE_SECONDS,
                trace_points_max: CapacitorEvaluation::MAX_TRACE_POINTS,
                settings: LOCAL_SETTINGS,
                example_eft: CAPACITOR_EXAMPLE_EFT,
                schedule_fits: crate::refine_scenario::CapacitorSchedule::examples()
                    .map(|(title, fit)| fleet::ExampleFit { title, fit }),
            },
            fleet: fleet::environment(),
            combat_profiles: combat_profiles::environment(),
            graphs: GraphEnvironment {
                x_axes: &[
                    crate::GraphAxis::Percentage,
                    crate::GraphAxis::Amount,
                    crate::GraphAxis::Time,
                ],
                series: &[
                    crate::GraphSeries::ShieldAmountHp,
                    crate::GraphSeries::ShieldAmountEhp,
                    crate::GraphSeries::ShieldRechargeHpPerS,
                    crate::GraphSeries::ShieldRechargeEhpPerS,
                    crate::GraphSeries::CapacitorAmountGj,
                    crate::GraphSeries::CapacitorRechargeGjPerS,
                ],
                max_samples: crate::GraphRequest::MAX_SAMPLES,
                settings: LOCAL_SETTINGS,
                example_eft: CAPACITOR_EXAMPLE_EFT,
                ecm_burst_coverage: "Use the example Kestrel, All 0 or All 5, uniform incoming damage, hisec and reload off. The afterburner and shield booster can each be active or online. The graph assumes a successful burst every 30 s. Register the example Kestrel with one or two scan-resolution-scripted Remote Sensor Dampener II modules in mid slots 2 and 3. They may be active or online. No drones or incoming projections. The damp toggle defaults on. source_scan_resolution_multiplier gives the fitted Damp ScanRes column as a factor (1 means blank). effective_scan_resolution_multiplier is 1 with apply_damps=false. Enemy DPS defaults to 200, scan resolution to 700 mm, uptime adjustment to 1 s and maximum cycles to 3.",
                lock_time_coverage: "The example Kestrel with All 0 or All 5. Afterburner and shield booster may each be active or online. Supply 1 to 201 strictly increasing finite target signatures of at least 1 m.",
                simulated_capacitor_coverage: "The example Kestrel with All 0 or All 5 and reload off. Afterburner and shield booster may each be active or online. Use capacitor_amount_gj by time and supply marker times, a plot range, or both. Starting charge defaults to 100 percent.",
                mobility_coverage: "The example Kestrel with All 0 or All 5. Afterburner and shield booster may each be active or online. Sample 1 to 201 ordered times from 0 to 3600 seconds. Bump targets default to 1,300,000,000 kg and inertia 0.015. Both inputs must be finite and nonnegative. Mass must remain finite through Pyfa's million-kg conversion.",
                warp_time_coverage: "The example Kestrel with All 0 or All 5 and afterburner and shield booster active or online. Up to 201 marker distances and a 500-interval plot, in metres, normalized through Pyfa kilometres. Plot bounds clip to the fit warp range. Equal clipped endpoints return one point.",
                ewar_coverage: "Register a Kestrel with one or two matching modules in active or online states. Use web with Stasis Webifier II 527, neutralizer with Medium Energy Neutralizer II 12267, lock_range_damp with Remote Sensor Dampener II 1969 and script 29015, ecm_strength with Radar ECM II 2575, tracking_disruptor_optimal with Tracking Disruptor II 2109 and script 29005, guidance_disruptor_range with Guidance Disruptor II 37546 and script 40334, or target_painter_strength with Target Painter II 19806. ECM returns the sum of each module's strongest sensor strength. Tracking disruption returns turret optimal range reduction, guidance disruption returns missile flight range reduction, and target painting returns signature radius increase. The distance limit is 400000 m for lock_range_damp, 500000 m for target_painter_strength, and 300000 m for the other series. Use All 0 or All 5 with no incoming projections.",
                target_damage_graph_coverage: "Register an Ishtar with one online Drone Damage Amplifier II in low slot 0 and five Ogre II drones, with active_quantity from zero through five. For the Ishtar only, drone_options takes mode (auto, stick_to_target or stick_to_attacker), ignore_lock_range and ignore_drone_control_range. Omitting it uses auto with both ranges enforced. To reproduce Pyfa pass the three values from inspect_pyfa_preferences with include_drone_graph_options. The Ishtar moves at 120 m/s at 25 degrees unless you supply attacker with speed_percent from 0 through 100 of its fitted maximum and angle_deg from -180 through 180. Pyfa starts at 0 percent and 90 degrees. Or register a Stormbringer with one active Medium Vorton Projector I in high slot 0 loaded with GalvaSurge Condenser Pack M. Or register a Vedmak with one active Heavy Entropic Disintegrator I in high slot 0 loaded with Tetryon Exotic Plasma M. The Vedmak graph uses a moving source at 120 m/s and 25 degrees. With Pyfa's Time input blank and a full-spool default, the graph uses the revision's stored cycle selection (0 through 31) or full spool when the selection is unset. Use All 5 and either the small moving target (radius 25 m, signature 38 m, speed 350 m/s) or large slow target (radius 250 m, signature 400 m, speed 60 m/s), both with angle 90 degrees. The Ishtar accepts either target at 0 through 10000 m/s and angles from -180 through 180 degrees. Auto follows through 2062.5 m/s and uses attacker tracking above that speed. Request 1 to 201 increasing ship-surface distances from 0 through 100000 m. Returns component paper and applied DPS with the ship lock range, drone control range, Vorton cutoff or fitted turret optimal, falloff and tracking.",
                fighter_range_graph_coverage: "Use an All 5 typed Thanatos revision. Set target_revision to select a bare Kestrel or one with an online or offline Small Shield Extender I in the same workspace. For a registered target, set target_pilot to all_0 or all_5. The default target is a bare All 5 Kestrel, and registered targets also default to All 5. Supply 1 to 201 ordered ranges from 0 through 500000 m and the target's speed as a percentage of its maximum under the selected pilot. Set plot_range_m to include Pyfa plot samples. Set factor_reload to true for steady DPS with reload. Optional settings ignore the source lock cutoff or apply the target's shield resistances.",
                missile_graph_coverage: "Use the example Kestrel with All 5, active afterburner and shield booster, no projections, and one of two target profiles: radius 25 m, signature 38 m, speed 350 m/s, angle 90 degrees; or radius 250 m, signature 400 m, speed 60 m/s, angle 90 degrees. Source speed is 120 m/s at 25 degrees. Supply 1–201 ordered distances from 0 to 300000 m. Captured hisec Kestrels with fit implants, no projections and reload off support this graph. Use capture_fit with combat_profiles=true. Omitted physical target and resistance fractions independently inherit from the captured target. Its target angle is fixed at 90 degrees. Explicit values override the corresponding component. Use All 5 or an equivalent captured pilot. For missile_graph or missile_target_graph, resistance_sweep compares extra target layers in order. Read by_resistance counts against consecutive ranges or samples. Each target plot has its own points.",
                application_profile_coverage: "Use the original Kestrel, All 5 and the two documented missile targets; t1/navy/all ammunition and zero, mixed [0.6,0.1,0,0.9] or full kinetic [0,0,1,0] resistance. Distance is 0–100000 m and DPS is HP/s: provide 1–201 ordered markers and optionally the full 251-point segment over the chosen 0–100 km range. Omit series or use dps for HP/s; use volley for HP per four-launcher volley at markers and plot points. The T2 crossover reports marker_ammunition in marker order and its transition volley per launcher; the single-segment T1 slice reports its winner in ammo. The admitted view imposes no lock cutoff, applies target resistance and has no projected effects; projected fits are rejected. Attacker speed is 120 m/s at 25 degrees. The pinned fixture enables Ignore Lock Range and Apply Projected. An EFT fit with four Light Missile Launcher II supports the large target at zero resistance and All ammunition tier. It reports Pyfa marker ammunition and separate plot segments at the transition.",
                spool_time_graph_coverage: "Register the Vedmak capacitor schedule fit (47270, one active 47273 with 47886), All 5, no drones or projections. Damage Stats time markers use 1-201 increasing seconds from 0 to 600, begin at zero spool and include the initial volley. The only admitted physical target has radius 100 m, signature 400 m, speed 0 and angle 0, at 10000 m with zero resists; ignore lock range is true. Attacker speed is zero. Reload occurs outside this window. Select dps, volley or damage. This request returns markers.",
                missile_time_graph_coverage: "Use the example Kestrel with All 5, four active Light Missile Launcher I with Scourge Light Missile, and the same two explicit targets and resistance fractions as missile_graph. Supply up to 201 ordered times and one optional plot range from 0 to 2500 seconds. Use series dps, volley, or damage. Supply distance_m to apply range and the requested lock cutoff. To check a web projection, replace Cap Recharger I in medium slot 2 with an active Stasis Webifier II (527). apply_projected defaults to true and applies the fitted web at the requested distance. With no distance it applies its full effect. Pyfa's time graph includes the missile magazine reload. For a saved Kestrel without a web, use the same capture, settings and pilot as missile_graph. Copy target and target_resistances from its resolved profiles into each time request. Other projections are outside this scope.",
            },
            local_fitting: LocalFittingEnvironment {
                tool: "evaluate_fits",
                coverage: concat!(
                    "For Vedmak Spoolup Cycles, register the Vedmak in capacitor.schedule_fits and use set_module_spool_cycles on high slot 0. Accepts 0 to 31 whole cycles or null to reset. Compare parent and child at All 5 with default fitting metrics, reload off and optional fit-wide spool. Use unforced spool_scale 0, 0.5 or 1, or cycles 2. Omit spool for full spool. Stored overrides take precedence. Read paper_dps and paper_volley_hp. ",
                    "For Remote Reps use metrics=outgoing_repairs with an inline fit or local revision. Use All 5. A Basilisk (11985) with 3608 then 12102 also accepts All 0. For an ancillary Basilisk use 41482 alone, unloaded or with 31998. Set factor_reload=true to include magazine reload. For Kestrel (602) use the fleet example, a bare hull or 27932 alone. For Dominix (645) use two active 11359. For Zarmazd (49713) use one 49770. Use active or online for the Basilisk, Kestrel hull repairer and Zarmazd. Start at high slot 0. Use unforced spool_scale 0, 0.5 or 1 (default) on the request. On the active Zarmazd, set_module_spool_cycles accepts 0 through 15 or null to reset. Module cycles take precedence. Read remote_outgoing_per_s before recipient effects, with capacitor in GJ/s and repair in HP/s. Compare armor_spool endpoints at three significant digits for the spool marker. ",
                    "Request metrics=targeting for an All 5 Astrahus (35832) with only one online Standup M-Set Enhanced Targeting System I (37234) in rig slot zero. Supply it inline or register it and use set_system_security to derive a child. Each candidate reports its selected and effective system security, target_range_m and scan_resolution_mm. The security choices are hisec, lowsec, nullsec and wspace. Null restores unset, which uses nullsec. Omit a candidate override to inherit a revision's setting or use unset for an inline fit. Compare with an immutable parent to restore the prior selection. ",
                    "For Pacifier (44993) shield_repair use All 5, Uniform and one active Small Shield Booster I (399) in medium slot zero. Set pilot_security.character to the character status or omit pilot_security for 5. A registered set_pilot_security edit overrides the character. A candidate override supersedes that edit and null restores character inheritance. Compare the checked menu entry, effective status and effective_shield_repair_hp_per_s. For a committed Pacifier, use capture_fit with combat_profiles=true and compare shield_repair with evaluate_fits and captured. ",
                    "Request metrics=structure_service with All 5 for a bare Astrahus (35832) or one Standup Manufacturing Plant I (35878) in service slot 0. Register it and apply {\"edit\":\"install_module\",\"slot\":\"service\",\"slot_index\":0,\"type_id\":35878}. Use set_state and remove_module on the same slot. A plant defaults to online in an install or inline fit. Compare offline or online fuel, slots, CPU and powergrid, full-power factor, shield HP and armor HP. Omit system_security and keep factor_reload false. ",
                    "Request metrics=bay_survival with All 5 for an inline or registered drone-only Dominix (645) carrying Hobgoblin I or II (2454, 2456) or Warrior I or II (2486, 2488), including their Light Mutated Drone (60478) rolls, or a Thanatos (23911) carrying only Firbolg I (23059), Firbolg II (40558) or Federation Navy Firbolg (83583). Empty bays return no rows. Read bay_survival by zero-based stack_index, with fitted HP, EHP, peak shield regeneration in HP/s and EHP/s, and maximum velocity in m/s for one unit. Drone rows include optimal_m, falloff_m and normalized_tracking (the Miscellanea score). The result includes counts and distinguishes selected fighter abilities from running abilities. Per-candidate incoming_damage_weights default to [25,25,25,25]. Supply finite, nonnegative EM, thermal, kinetic and explosive weights with at least one positive value. Keep local defaults for security and reload. ",
                    "Request metrics=activation for an All 5 Bifrost (37480) with one Micro Jump Field Generator (37479) in medium slot zero or an Orca (28606) with one Large Industrial Core I (58945) in high slot zero. Supply either module on a Kestrel (602) to inspect a wrong-hull state. Use offline, online or active. Supplied modules default to active when state is omitted. Set system_security per candidate to hisec or nullsec. Omit it for the local hisec default. The result gives fitted state, cycle, fuel, speed, signature, mass, warp scramble status, hull fit and system security activation restriction. Register a supported fit and use set_state to edit its fitted state. To install on the qualified hull, register it bare and use install_module. ",
                    "Request metrics=mining with an explicit All 5 pilot and reload off. Register or supply an inline Procurer (17480) with an active Strip Miner I (17482), online Mining Laser Upgrade I (22542), and five Mining Drone I (10246) in one or two differently deployed stacks. The other supported fit has only an active Modulated Strip Miner II (17912), unloaded or loaded with a Simple Asteroid Mining Crystal I (60276, 60279 or 60280). Use rack position zero. The result includes ore yield, asteroid drain, miner cycle and residue attributes. Pyfa counts a whole drone stack once any of its drones are active. ",
                    "Compare an All 5 Tholos (85087) with only one Small Breacher Pod Launcher (85084) in high slot zero. Use active, online or offline, with SCARAB Breacher Pod S (85088) or unloaded. Keep the default fitting metrics and reload off. For an inline or registered candidate, specify target_hp from 0 to 100000 or omit it for unbounded HP. paper_dps and paper_volley_hp include the target-dependent pure component, and breacher gives the launcher paper DPS and effective target selection. ",
                    "For an All 5 Helios (11172), fit at most one Covert Ops Cloaking Device II (11578), Interdiction Nullifier I (58919) and Warp Core Stabilizer I (10998), with each state explicitly offline, online or active. Supply up to one Hobgoblin I (2454), stowed or active. Use inline fits or register and edit physical module positions with set_state. The default fitting result includes travel and drone bandwidth; overages appear in fitting_diagnostics. ",
                    "Request metrics=shield_repair for a qualified All 5 Kestrel (602) with one Small Shield Booster I (399). It adds effective_shield_repair_hp_per_s against uniform incoming damage. Omit implants for the baseline. Use one Crystal per occupied implant slot. For example, set active=false on High-grade Crystal Omega (20161) to compare repair with Omega disabled. For a registered Kestrel, read_implant_sets with view=builtin lists the High-, Mid- and Low-grade choices. Use derive_fit to add, remove or toggle fit implants, change a grade with set_implant_variation or apply a saved High-grade set. To apply a set to a saved Kestrel, capture it with crystal_implants=true and Fit implants selected, then use evaluate_fits with the captured pilot. Keep reload off. ",
                    "Use inline or registered Golem (28710) fits with All 5, Bastion Module I (33400), Cruise Missile Launcher II (19739) loaded with Scourge Fury Cruise Missile (24533), and X-Large Shield Booster II (10842). Optionally add one Damage Control I (2046). Use unheated modules and set Bastion active or online to compare its effect. Select metrics=shield_repair to report reinforced EHP/s. Set factor_reload=true to include reload in missile DPS. ",
                    "Use metrics=shield_repair for an inline All 5 Cyclone (16231) with one X-Large Ancillary Shield Booster (32780) loaded with Navy Cap Booster 400 (32006) in medium slot 0 through 4. Use active, online or offline. Omit incoming_damage_weights for uniform damage or supply finite nonnegative EM, thermal, kinetic and explosive weights with at least one positive value. For pure EM use [100,0,0,0]. Explicit weights are returned with the candidate. Read reinforced shield_repair_hp_per_s and sustained_shield_repair_hp_per_s in HP/s, and effective_shield_repair_hp_per_s and effective_sustained_shield_repair_hp_per_s in EHP/s. Peak passive recharge is shield_recharge_hp_per_s in HP/s and shield_recharge_ehp_per_s in EHP/s. factor_reload defaults to false. Set it to true to include reload in sustained repair. Online and offline return zero active repair and include passive recharge. ",
                    "Select metrics=tactical_mode for an inline or typed registered bare All 5 Confessor (34317). Omit mode_type_id for Defense (34319), or select Sharpshooter (34321) or Propulsion (34323). The tactical_mode result gives the effective ID, fitted signature radius in m and armor resonance as damage fractions. Use set_tactical_mode in derive_fit to create a child revision. ",
                    "Request metrics=propulsion for an inline or typed registered Kestrel (602) with an active 1MN Afterburner I (439) in medium slot 0 and online Improved Cloaking Device II (11577) in high slot 0, with no other equipment. Pass the complete pilot from read_pyfa_characters to compare effective Alpha and Omega skills, native missing skills, ship max speed and the afterburner cycle in milliseconds. ",
                    "Request metrics=warp_scramblers for an All 5 Kestrel with one or two Warp Scrambler II (448) in the medium rack, up to one converted to Abyssal Warp Scrambler (47732) with Unstable Warp Scrambler Mutaplasmid (47730). Use active, online or offline. The result gives each physical slot, fitted state, optimal_m and scramble_strength. Supply only attribute 54 in the mutation map. An inline roll that clips reports the requested and applied meters under mutation_clamp in its fitting_diagnostics. Use set_module_mutation to convert or change a fitted scrambler, an empty attribute map to reset to default rolls, and mutation null to revert to the base type. ",
                    "For an inline or registered Thanatos (23911) with All 5, supply an empty fighter bay or up to four ordered Firbolg squadrons of 1 to 6 fighters. Choose Firbolg I (23059), Firbolg II (40558) or Federation Navy Firbolg (83583). Fit at most one online Drone Damage Amplifier II (4405) in low slot 0 through 5. Set active to false to stow or true to launch. Set active_effect_ids to select any combination of Missile Attack (6431), Microwarpdrive (6441), and Turret Attack (6465). Omit it to enable both attacks or send [] to disable all abilities. Edit typed squadrons with add_fighter, set_fighter_variation, set_fighter_active, set_fighter_ability and set_fighter_quantity in derive_fit. Inline fits and ESI revisions with a qualified squadron can carry up to 128 separate cargo stacks of any of these three Firbolg types. The fitting result reports their volume separately and adds cargo_m3 to fitting_issues above capacity. Use set_fighter_active on an ESI revision. The fighter_squadrons metric reports stored and effective IDs, maximum velocity and signature radius for each squadron. An explicit fourth launch in a supplied fit appears in fitting_diagnostics. Set factor_reload to true to include reload time in paper DPS for these Thanatos fits. ",
                    "Compare All 5 Caracal (621) and Rifter (587) rocket fits with Rocket Launcher I (10629) in active, online or offline state. Load Mjolnir Rocket (2512) or leave launchers unloaded. For unloaded launchers, fit only these launchers and optional Mjolnir Rocket cargo. Specify a physical slot on every launcher for a sparse rack, up to five on Caracal or three on Rifter. Compact inline fits also report an overage for a Caracal with six launchers or a Rifter with three launchers. Compare charge or state edits with a constructed revision or a rocket Caracal imported from EFT, DNA, a fitting link or offline ESI. ",
                    "An otherwise empty Rifter supports one Small Shield Extender I (377), one Large Shield Extender I (3839), or one of each, online or offline with All 5. Compare inline fits and revisions, including powergrid overages. A powergrid diagnostic reports required and available MW. ",
                    "Drake EFT supports Multispectrum Shield Hardener II, Heavy Missile Launcher II with Scourge Fury, Missile Guidance Computer II with the range script, 10MN Afterburner II, Type-D Restrained Shield Power Relay, EM Shield Amplifier II and Medium Thermal Shield Reinforcer II. Vulture EFT supports Heavy Missile Launcher I with Scourge Heavy Missile. Magnate EFT supports Warp Core Stabilizer I or II, Nanofiber Internal Structure II and the 5MN Y-T8 Compact Microwarpdrive. Compare at All 0 or All 5. ",
                    "Tempest EFT supports Large Armor Repairer II and 1400mm Howitzer Artillery II with optional EMP L. Compare at All 0 or All 5 for powergrid, damage and effective armor repair. An import can retain an overage. Offlining equipment on a child can repair the fit. ",
                    "Compare an All 5 Rupture (629) with a Reactive Armor Hardener (4403) in low slot 0, online or active, and an active Medium Armor Repairer II (3530) in low slot 1. Register the modules in that order, or supply the same inline fit. Use set_state or set_reactive_armor_pattern on low slot 0 to create a child. The pattern selection accepts fit_pattern, do_not_adapt, kinetic or uniform. With fitting metrics and reload off, set incoming_damage_weights to [0,0,100,0] for kinetic or [25,25,25,25] for uniform (the default). Those weights measure repair and drive adaptation when the hardener uses fit_pattern. The result reports the selected hardener pattern, the incoming weights, fitted armor_resonance as damage fractions, and effective_armor_repair_hp_per_s in EHP/s. ",
                    "Vexor EFT supports one each of Damage Control I, 10MN Afterburner I and Dual 150mm Railgun I with optional Antimatter Charge M, one Hobgoblin I bay stack with up to five deployed, and carried Antimatter Charge M or Hobgoblin I. Vexor ESI imports the same types with an unloaded railgun and stowed bay stacks. Compare a fitted Vexor with one positive bay stack at All 0 or All 5. ",
                    "Archived Tengu EFT (29984) supports Amplification Node, Supplemental Screening or Covert Reconfiguration, Accelerated Ejection Bay and Fuel Catalyst in their physical subsystem positions. Use All 0 or All 5. ",
                    "The charged Tengu supports All 5 with Electronic Efficiency Gate, Supplemental Screening or Covert Reconfiguration, Accelerated Ejection Bay, Fuel Catalyst and an active Heavy Missile Launcher II with Scourge Heavy Missile in high slot 0. Replace the fitted Defensive subsystem in place. The comparison returns subsystem_attributes with raw shield_hp, armor_hp and capacitor_gj, along with the fitted launcher and rack capacities."
                ),
                validation_status: "Qualified for the maintained family cases, including Thanatos fighter mobility and reload, against the pinned Pyfa tuple.",
                metrics: RefineEvaluator::METRIC_FIELDS,
                conditional_metrics: &[
                    RefineEvaluator::FIGHTER_SQUADRONS_METRIC,
                    RefineEvaluator::SHIELD_REPAIR_METRIC,
                    RefineEvaluator::SUSTAINED_SHIELD_REPAIR_METRIC,
                    "shield_repair_hp_per_s",
                    "sustained_shield_repair_hp_per_s",
                    "shield_recharge_hp_per_s",
                    "shield_recharge_ehp_per_s",
                    RefineEvaluator::ARMOR_REPAIR_METRIC,
                    "armor_resonance",
                    RefineEvaluator::SUBSYSTEM_ATTRIBUTES_METRIC,
                    RefineEvaluator::WARP_SCRAMBLERS_METRIC,
                    "bay_survival",
                    "remote_outgoing_per_s",
                    "armor_spool",
                    "travel",
                ],
                resource_fields: &[
                    "cpu_tf",
                    "powergrid_mw",
                    "calibration",
                    "drone_bay_m3",
                    "drone_bandwidth_mbit_per_s",
                    "drones_active",
                    "fighter_bay_m3",
                    "fighter_tubes",
                    "cargo_m3",
                    "turret_hardpoints",
                    "launcher_hardpoints",
                    "low_slots",
                    "med_slots",
                    "high_slots",
                    "rig_slots",
                    "subsystem_slots",
                    "f_light_slots",
                    "f_support_slots",
                    "f_heavy_slots",
                ],
                settings: LOCAL_SETTINGS,
                candidates_per_call: MAX_LOCAL_CANDIDATES,
                modules_per_fit: 64,
            },
            limits: Limits {
                workspaces: MAX_WORKSPACES,
                revisions_per_workspace: MAX_REVISIONS,
                eft_inputs_per_call: MAX_IMPORTS,
                eft_bytes: MAX_EFT_BYTES,
                eft_lines: MAX_EFT_LINES,
                xml_inputs_per_call: MAX_IMPORTS,
                xml_bytes: xml::MAX_BYTES,
                esi_inputs_per_call: MAX_IMPORTS,
                esi_bytes: esi_import::MAX_BYTES,
                edits_per_call: MAX_EDITS,
                revisions_per_comparison: MAX_VARIANTS,
                sources_per_analysis: MAX_IMPORTS,
                branches_per_analysis: MAX_VARIANTS,
                views_per_analysis: analysis::MAX_VIEWS,
                cells_per_analysis: analysis::MAX_CELLS,
                analysis_response_bytes: analysis::MAX_BYTES,
                comparisons_in_progress: MAX_COMPARISONS,
                evaluations_in_progress: MAX_EVALUATIONS,
                evaluation_workers: self.scheduler.worker_limit,
                cached_evaluations: MAX_CACHED_RESULTS,
                cached_imports: MAX_CACHED_IMPORTS,
                profiles: MAX_PROFILES,
            },
        }
    }

    pub fn attach_profile(&self, request: AttachProfile) -> Result<AttachResult, Issue> {
        self.attach_profile_with(request, |attachment| {
            self.offline_profile_access(attachment)
        })
    }

    fn attach_profile_with(
        &self,
        request: AttachProfile,
        deployment: impl FnOnce(&Attachment) -> Result<ProfileAccess, Issue>,
    ) -> Result<AttachResult, Issue> {
        let attachment = Attachment::open(Path::new(&request.save_directory))?;
        let access = match deployment(&attachment) {
            Ok(access) => access,
            Err(issue) => ProfileAccess::CommittedOnly { issue },
        };
        let profile = self.profiles()?.register(attachment)?;
        Ok(AttachResult {
            profile,
            saved_data_schema: SAVED_DATA_SCHEMA,
            source_state: "persisted",
            pyfa_target: PYFA_BUILD,
            profile_version_status: "unverified",
            access,
        })
    }

    pub fn browse_saved_fits(
        &self,
        request: BrowseSavedFits,
        cancellation: Option<CancellationToken>,
    ) -> Result<SavedFitPage, Issue> {
        let attachment = self.profiles()?.get(request.profile)?;
        attachment.browse_saved_fits(request, &self.browse_index, cancellation)
    }

    pub fn browse_add_fits(
        &self,
        request: BrowseAddFits,
        cancellation: CancellationToken,
    ) -> Result<AddFitPage, Issue> {
        let attachment = self.profiles()?.get(request.profile)?;
        attachment.browse_add_fits(request, &self.browse_index, cancellation)
    }

    pub fn search_saved_fits(&self, request: SearchSavedFits) -> Result<SavedFitSearch, Issue> {
        self.search_saved_fits_in_language(request, GameDataLanguage::En)
    }

    pub fn search_saved_fits_in_language(
        &self,
        request: SearchSavedFits,
        language: GameDataLanguage,
    ) -> Result<SavedFitSearch, Issue> {
        let attachment = self.profiles()?.get(request.profile)?;
        attachment.search_saved_fits(&request.text, &self.browse_index, language)
    }

    pub fn browse_saved_characters(
        &self,
        request: BrowseSavedCharacters,
    ) -> Result<SavedCharacterPage, Issue> {
        let attachment = self.profiles()?.get(request.profile)?;
        attachment.browse_saved_characters(request)
    }

    pub fn inspect_pyfa_character(
        &self,
        request: InspectPyfaCharacter,
    ) -> Result<PyfaCharacter, Issue> {
        self.inspect_character(request, characters::CharacterInspectionOptions::default())
            .map(|(character, _)| character)
    }

    pub fn inspect_pyfa_character_with_security_status(
        &self,
        request: InspectPyfaCharacter,
        cancellation: &CancellationToken,
    ) -> Result<(PyfaCharacter, CharacterSecurityStatus), Issue> {
        let (character, stored) = self.inspect_character(
            request,
            characters::CharacterInspectionOptions {
                include_security_status: true,
                include_selection_revision: false,
                include_esi_links: false,
                cancellation: Some(cancellation),
            },
        )?;
        let security_status = CharacterSecurityStatus::for_character(stored, character.preset);
        Ok((character, security_status))
    }

    #[doc(hidden)]
    pub fn inspect_pyfa_character_for_selection(
        &self,
        request: InspectPyfaCharacter,
        include_security_status: bool,
        cancellation: &CancellationToken,
    ) -> Result<(PyfaCharacter, Option<CharacterSecurityStatus>), Issue> {
        self.inspect_pyfa_character_for_mcp(
            request,
            include_security_status,
            true,
            false,
            cancellation,
        )
    }

    #[doc(hidden)]
    pub fn inspect_pyfa_character_for_mcp(
        &self,
        request: InspectPyfaCharacter,
        include_security_status: bool,
        include_selection_revision: bool,
        include_esi_links: bool,
        cancellation: &CancellationToken,
    ) -> Result<(PyfaCharacter, Option<CharacterSecurityStatus>), Issue> {
        let (character, stored) = self.inspect_character(
            request,
            characters::CharacterInspectionOptions {
                include_security_status,
                include_selection_revision,
                include_esi_links,
                cancellation: Some(cancellation),
            },
        )?;
        let security_status = include_security_status
            .then(|| CharacterSecurityStatus::for_character(stored, character.preset));
        Ok((character, security_status))
    }

    fn inspect_character(
        &self,
        request: InspectPyfaCharacter,
        options: characters::CharacterInspectionOptions<'_>,
    ) -> Result<(PyfaCharacter, Option<f64>), Issue> {
        characters::check_inspection_cancelled(options.cancellation)?;
        let (fit_requirements, include_implants, language) = match &request {
            InspectPyfaCharacter::Preset {
                fit_requirements,
                game_data_language,
                ..
            } => (fit_requirements, false, *game_data_language),
            InspectPyfaCharacter::Saved {
                fit_requirements,
                include_implants,
                game_data_language,
                ..
            } => (fit_requirements, *include_implants, *game_data_language),
        };
        let training_fit = fit_requirements
            .as_ref()
            .map(|request| {
                let revision = self.lock()?.revision(
                    request.workspace,
                    request.revision,
                    "fit_requirements.revision",
                )?;
                let implant_source = revision.training_implant_source()?;
                Ok::<_, Issue>((revision, implant_source))
            })
            .transpose();
        let ((mut character, stored_security), include_skill_text, fit_requirements) = match request
        {
            InspectPyfaCharacter::Preset {
                preset,
                skill_type_ids,
                include_skill_text,
                fit_requirements,
                ..
            } => {
                if options.include_esi_links {
                    return Err(Issue::new(
                        "invalid_input",
                        "include_esi_links",
                        "Choose a saved character_id and profile to inspect EVE links.",
                        false,
                    ));
                }
                if options.include_selection_revision {
                    return Err(Issue::new(
                        "invalid_character_selector",
                        "include_selection_revision",
                        "Use profile and character_id to inspect a saved pilot for selection.",
                        false,
                    ));
                }
                let skills =
                    characters::requested_skills(skill_type_ids, &self.browse_index, language)?;
                (
                    (characters::preset_character(preset, None, skills), None),
                    include_skill_text,
                    fit_requirements,
                )
            }
            InspectPyfaCharacter::Saved {
                profile,
                character_id,
                skill_type_ids,
                include_skill_text,
                fit_requirements,
                ..
            } => {
                let attachment = self.profiles()?.get(profile)?;
                let skills =
                    characters::requested_skills(skill_type_ids, &self.browse_index, language)?;
                let read_implants = include_implants
                    || matches!(training_fit, Ok(Some((_, crate::ImplantSource::Character))));
                (
                    attachment.inspect_saved_character(
                        character_id,
                        read_implants,
                        skills,
                        &self.skill_index,
                        options,
                    )?,
                    include_skill_text,
                    fit_requirements,
                )
            }
        };
        character.add_skill_text(
            include_skill_text,
            &self.browse_index,
            &self.skill_index,
            language,
        );
        if let Some(((revision, implant_source), request)) = training_fit?.zip(fit_requirements) {
            character.fit_requirements = Some(self.skill_index.fit_training(
                &self.browse_index,
                &character,
                &revision,
                implant_source,
                request,
                language,
            )?);
        }
        if !include_implants {
            character.implants = None;
        }
        characters::check_inspection_cancelled(options.cancellation)?;
        Ok((character, stored_security))
    }

    pub fn inspect_pyfa_preferences(
        &self,
        request: InspectPyfaPreferences,
    ) -> Result<PyfaPreferences, Issue> {
        self.inspect_pyfa_preferences_for_mcp(request, false)
            .map(|(preferences, _)| preferences)
    }

    #[doc(hidden)]
    pub fn inspect_pyfa_preferences_for_mcp(
        &self,
        request: InspectPyfaPreferences,
        include_network_access: bool,
    ) -> Result<(PyfaPreferences, Option<NetworkAccessPreferences>), Issue> {
        self.inspect_pyfa_preferences_with_options(request, include_network_access, false)
            .map(|snapshot| (snapshot.preferences, snapshot.network_access))
    }

    #[doc(hidden)]
    pub fn inspect_pyfa_preferences_with_options(
        &self,
        request: InspectPyfaPreferences,
        include_network_access: bool,
        include_damage_stats_options: bool,
    ) -> Result<PyfaPreferencesInspection, Issue> {
        self.inspect_pyfa_preference_groups(
            request,
            PreferenceGroups {
                network_access: include_network_access,
                damage_stats: include_damage_stats_options,
                ..Default::default()
            },
        )
        .map(|(snapshot, _)| snapshot)
    }

    #[doc(hidden)]
    pub fn inspect_pyfa_preference_groups(
        &self,
        request: InspectPyfaPreferences,
        groups: PreferenceGroups,
    ) -> Result<(PyfaPreferencesInspection, Option<ApplicationProfileOptions>), Issue> {
        self.profiles()?
            .get(request.profile)?
            .inspect_pyfa_preferences(&request, groups)
    }

    #[doc(hidden)]
    pub fn new_fit_defaults_for_mcp(
        &self,
        preferences: &PyfaPreferences,
    ) -> Result<NewFitDefaults, Issue> {
        let attachment = self.profiles()?.get(preferences.profile)?;
        self.offline_profile_access(&attachment)?;
        profile_storage::managed_save::read_new_fit_defaults(&attachment, &preferences.files)
    }

    pub fn capture_fit(&self, request: CaptureFit) -> Result<CaptureResult, Issue> {
        let attachment = self.profiles()?.get(request.profile)?;
        let loaded = if request.crystal_implants {
            if request.combat_profiles {
                return Err(Issue::new(
                    "unsupported_capture_scope",
                    "combat_profiles",
                    "Capture the Crystal Kestrel with the default incoming damage pattern and target.",
                    false,
                ));
            }
            attachment.capture_scoped(
                request.profile,
                request.fit_id,
                profile_storage::SnapshotScope::CrystalImplants,
            )?
        } else if request.combat_profiles {
            attachment.capture_with_profiles(request.profile, request.fit_id, true)?
        } else {
            attachment.capture(request.profile, request.fit_id)?
        };
        self.publish_saved_capture(loaded, request.workspace, None)
    }

    fn saved_capture_permit(&self) -> Result<tokio::sync::OwnedSemaphorePermit, Issue> {
        self.saved_capture_reads
            .clone()
            .try_acquire_owned()
            .map_err(|_| {
                Issue::new(
                    "resource_limit",
                    "profile",
                    "Two saved fit captures are running. Retry capture.",
                    true,
                )
            })
    }

    pub async fn capture_propulsion_fit(
        self: &Arc<Self>,
        profile: u64,
        fit_id: u64,
        workspace: Option<u64>,
        cancellation: &CancellationToken,
    ) -> Result<CaptureResult, Issue> {
        check_capture_cancelled(Some(cancellation))?;
        let permit = self.saved_capture_permit()?;
        let preview = self.clone();
        let cancellation = cancellation.clone();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            check_capture_cancelled(Some(&cancellation))?;
            let attachment = preview.profiles()?.get(profile)?;
            let snapshot = attachment.capture_scoped(
                profile,
                fit_id,
                profile_storage::SnapshotScope::Propulsion {
                    skills: &preview.skill_index,
                    cancellation: &cancellation,
                },
            );
            check_capture_cancelled(Some(&cancellation))?;
            preview.publish_saved_capture(snapshot?, workspace, Some(&cancellation))
        })
        .await
        .map_err(|_| Issue::new("read_failed", "profile", "The fit reader stopped.", true))?
    }

    fn publish_saved_capture(
        &self,
        loaded: profiles::Captured,
        workspace: Option<u64>,
        cancellation: Option<&CancellationToken>,
    ) -> Result<CaptureResult, Issue> {
        let revision = Revision::new(
            None,
            loaded.title.into(),
            RevisionSource::Saved(loaded.origin),
            Arc::new(loaded.fit),
        )?;
        let mut workspaces = self.lock()?;
        check_capture_cancelled(cancellation)?;
        let workspace = workspaces.select(workspace)?;
        let revision = workspaces.insert(workspace, revision)?;
        Ok(CaptureResult {
            workspace,
            revision,
        })
    }

    pub fn inspect_saved_fit_restrictions(
        &self,
        profile: u64,
        fit_id: u64,
        cancellation: &CancellationToken,
    ) -> Result<SavedFitRestrictionInspection, Issue> {
        let check_cancelled = || {
            if cancellation.is_cancelled() {
                Err(Issue::new(
                    "cancelled",
                    "profile",
                    "Reading committed fitting restrictions was cancelled.",
                    true,
                ))
            } else {
                Ok(())
            }
        };
        check_cancelled()?;
        let attachment = self.profiles()?.get(profile)?;
        let result = attachment.read_snapshot(|db| {
            profile_storage::inspect_fit_restrictions(db, profile, fit_id, cancellation.clone())
        });
        check_cancelled()?;
        result
    }

    fn profiles(&self) -> Result<std::sync::MutexGuard<'_, Profiles>, Issue> {
        self.profiles.lock().map_err(|_| {
            Issue::new(
                "profile_error",
                "profile",
                "Profile storage is unavailable.",
                false,
            )
        })
    }

    pub async fn export_fit(
        &self,
        request: ExportFit,
        cancellation: &CancellationToken,
    ) -> Result<ExportResult, Issue> {
        self.export_fit_with_global_pattern(request, None, cancellation)
            .await
    }

    /// Supply the current global weights only for reports on a saved global capture.
    pub async fn export_fit_with_global_pattern(
        &self,
        request: ExportFit,
        incoming_damage_weights: Option<[f64; 4]>,
        cancellation: &CancellationToken,
    ) -> Result<ExportResult, Issue> {
        self.export_with_locations(
            request,
            incoming_damage_weights,
            cancellation,
            esi::Locations::Pyfa,
        )
        .await
    }

    /// Render the approved revision using the named locations required by EVE.
    pub async fn prepare_esi_post(
        &self,
        workspace: u64,
        revision: u64,
        loaded_charges: bool,
        cancellation: &CancellationToken,
    ) -> Result<String, Issue> {
        let request = ExportFit {
            game_data_language: GameDataLanguage::En,
            workspace,
            revision,
            loaded_charges: Some(loaded_charges),
            format: ExportFormat::Esi,
            path: None,
            pilot: None,
            include_cargo: None,
        };
        let result = self
            .export_with_locations(request, None, cancellation, esi::Locations::Eve)
            .await?;
        Ok(result.text.expect("ESI export always returns text"))
    }

    /// Validate and freeze one revision for player-approved one-time EVE creation.
    /// Blocks unresolved import omissions and respects explicit `include_notes`.
    pub fn prepare_esi_push(
        &self,
        workspace: u64,
        revision_id: u64,
        loaded_charges: bool,
        include_notes: bool,
        cancellation: &CancellationToken,
    ) -> Result<PreparedEsiPush, Issue> {
        if cancellation.is_cancelled() {
            return Err(Issue::new(
                "cancelled",
                "revision",
                "Preparation was cancelled before a review was created.",
                true,
            ));
        }
        let revision = self.lock()?.revision(workspace, revision_id, "revision")?;
        if let Some(first_omission) = revision.import_issues.first() {
            return Err(Issue::new(
                "invalid_fitting",
                "revision",
                format!(
                    "Unresolved import omission blocks sending to EVE even after editing or forking ({}: {}). Resolve the item or reimport a clean fitting.",
                    first_omission.code, first_omission.detail
                ),
                false,
            ));
        }
        revision.check_export_context()?;
        revision.check_shared_export_guards()?;
        if !revision.fit.implants.is_empty() {
            return Err(Issue::new(
                "unsupported_export_equipment",
                "revision",
                "Implants are not supported when sending fittings to EVE in this release. Remove implants on a child revision first.",
                false,
            ));
        }
        let quantities = self.engine.dna_charges();
        let origin_guard = revision.export_origin();
        let origin = match &revision.source {
            RevisionSource::Eft(_) => "eft".into(),
            RevisionSource::EftCfg(_) => "eft_cfg".into(),
            RevisionSource::Dna(_) => "dna".into(),
            RevisionSource::Xml(_) => "xml".into(),
            RevisionSource::Esi { .. } => "esi".into(),
            RevisionSource::Created => "created".into(),
            RevisionSource::Saved(saved) => format!("saved_fit_{}", saved.provenance.saved_fit_id),
            _ => {
                return Err(Issue::new(
                    "unsupported_export_origin",
                    "revision",
                    "Sending to EVE supports qualified EFT, EFT Config, DNA, XML, ESI, created Kestrel and saved Kestrel, rocket Caracal and committed Vexor revisions. Unsaved live captures are not yet qualified for EVE push.",
                    false,
                ));
            }
        };
        let admitted =
            dna::validate_export(&revision.fit, quantities, ExportFormat::Esi, origin_guard)?;
        check_export_damage_control(&admitted, "ESI")?;
        let has_private_notes = revision
            .esi_export_notes()
            .is_ok_and(|notes| !notes.is_empty());
        let notes = if include_notes {
            revision.esi_export_notes()?
        } else {
            ""
        };
        let names = self.export_names(GameDataLanguage::En);
        let ship_name = names.display_name(revision.fit.ship_type_id).to_owned();
        let payload = esi::export_push(
            &admitted,
            &revision.fit,
            esi::PushExportInput {
                ship_name: &ship_name,
                title: &revision.title,
                notes,
                include_notes,
                has_private_notes,
                magazines: loaded_charges.then_some(quantities),
            },
            |id| names.display_name(id).to_owned(),
        )?;
        let mut warnings = payload.warnings;
        for warning in revision.import_warnings.iter() {
            warnings.push(format!("{}: {}", warning.code, warning.detail));
        }
        let fitting_diagnostics = revision
            .fitting_diagnostics
            .iter()
            .map(|diagnostic| format!("{}: {}", diagnostic.code, diagnostic.detail))
            .collect();
        Ok(PreparedEsiPush {
            workspace,
            revision: revision_id,
            loaded_charges,
            include_notes,
            body: payload.body,
            eft_text: payload.eft_text,
            ship_type_id: revision.fit.ship_type_id,
            ship_name,
            origin,
            final_name: payload.final_name,
            name_truncated: payload.name_truncated,
            description_for_browser: payload.description,
            notes_truncated: payload.notes_truncated,
            items: payload.items,
            differences: payload.differences,
            warnings,
            fitting_diagnostics,
        })
    }

    pub fn has_workspace(&self, workspace: u64) -> bool {
        self.workspaces
            .lock()
            .is_ok_and(|workspaces| workspaces.entries.contains_key(&workspace))
    }

    async fn export_with_locations(
        &self,
        request: ExportFit,
        incoming_damage_weights: Option<[f64; 4]>,
        cancellation: &CancellationToken,
        locations: esi::Locations,
    ) -> Result<ExportResult, Issue> {
        if request.path.is_some() {
            if !matches!(request.format, ExportFormat::Xml) {
                return Err(Issue::new(
                    "unsupported_export_option",
                    "path",
                    "The path option applies to XML export.",
                    false,
                ));
            }
            fit_file_backup::check_cancelled(
                cancellation,
                fit_file_backup::CollectionOutput::FitXml,
            )?;
        }
        let is_report = matches!(request.format, ExportFormat::Stats | ExportFormat::Efs);
        if incoming_damage_weights.is_some() && !is_report {
            return Err(Issue::new(
                "unsupported_export_option",
                "incoming_damage_weights",
                "Supply incoming damage weights only for Stats or EFS on a saved fit with a global damage pattern.",
                false,
            ));
        }
        let supports_toggles = matches!(request.format, ExportFormat::Eft | ExportFormat::MultiBuy);
        let supports_magazines = supports_toggles || matches!(request.format, ExportFormat::Esi);
        if !supports_magazines && request.loaded_charges.is_some() {
            return Err(Issue::new(
                "unsupported_export_option",
                "loaded_charges",
                "The loaded_charges option applies to EFT, MultiBuy and ESI export.",
                false,
            ));
        }
        if !supports_toggles && request.include_cargo.is_some() {
            return Err(Issue::new(
                "unsupported_export_option",
                "include_cargo",
                "The include_cargo option applies to EFT and MultiBuy export.",
                false,
            ));
        }
        let revision = self
            .lock()?
            .revision(request.workspace, request.revision, "revision")?;
        revision.check_export_context()?;
        let saved = matches!(&revision.source, RevisionSource::Saved(_));
        let saved_interchange = saved && supports_magazines;
        if revision.is_captured_vexor() && !saved_interchange {
            return Err(Issue::new(
                "unsupported_capture_scope",
                "revision",
                "Vexor export supports EFT, MultiBuy and offline ESI JSON for a committed fit captured with combat_profiles:true. The committed fit can differ from unsaved edits in Pyfa.",
                false,
            ));
        }
        let caracal_export = supports_toggles
            || is_report
            || matches!(request.format, ExportFormat::Dna | ExportFormat::ChatLink)
            || saved && matches!(request.format, ExportFormat::Xml | ExportFormat::Esi);
        if revision.is_captured_caracal() && !caracal_export {
            return Err(Issue::new(
                "unsupported_capture_scope",
                "revision",
                "A captured rocket Caracal supports EFT, MultiBuy, DNA, a fitting link, Stats and EFS. XML and offline ESI need Notes. Use capture_fit with combat_profiles:true for the saved fit, which can differ from the live capture.",
                false,
            ));
        }
        revision.check_shared_export_guards()?;
        if is_report {
            let efs = matches!(request.format, ExportFormat::Efs);
            let pilot = report::validate(&revision, request.pilot)?;
            let metrics = self
                .scheduler
                .evaluate_report(
                    self.engine.clone(),
                    &revision,
                    pilot,
                    efs,
                    incoming_damage_weights,
                    cancellation,
                )
                .await?;
            let text = report::render(
                self.export_names(request.game_data_language),
                &revision,
                pilot,
                &metrics,
            )?;
            return Ok(ExportResult {
                workspace: request.workspace,
                revision: request.revision,
                format: request.format,
                text: Some(text),
                file: None,
            });
        }
        if request.pilot.is_some() {
            return Err(Issue::new(
                "unsupported_export_option",
                "pilot",
                "The pilot option applies to Stats and EFS export.",
                false,
            ));
        }
        let text = self.export_interchange(&request, &revision, locations)?;
        let (text, file) = if let Some(path) = request.path {
            let file = fit_file_backup::export_fit_xml_file(path, text, cancellation).await?;
            (None, Some(file))
        } else {
            (Some(text), None)
        };
        Ok(ExportResult {
            workspace: request.workspace,
            revision: request.revision,
            format: request.format,
            text,
            file,
        })
    }

    fn export_interchange(
        &self,
        request: &ExportFit,
        revision: &Revision,
        locations: esi::Locations,
    ) -> Result<String, Issue> {
        if let ExportFormat::MutatedDrone(selection) = request.format {
            return mutated_drone::export(
                &self.browse_index,
                self.drone_rolls,
                revision,
                selection,
            );
        }
        if let ExportFormat::MutatedModule(selection) = request.format {
            return self.scrambler_clipboard.export(revision, selection);
        }
        if let (ExportFormat::Eft, Some(racks)) = (request.format, revision.tengu_racks) {
            let mut modules: Vec<_> = revision
                .fit
                .modules
                .iter()
                .map(|module| (module_slot(module), module))
                .collect();
            modules.sort_unstable_by_key(|(slot, module)| {
                (ordinary_rack_order(*slot), module.slot_index)
            });
            return Ok(self
                .export_names(request.game_data_language)
                .export_fitted_modules(
                    revision.fit.ship_type_id,
                    &modules,
                    &revision.title,
                    request.loaded_charges.unwrap_or(true),
                    &racks.capacities(),
                ));
        }
        let quantities = self.engine.dna_charges();
        let origin = revision.export_origin();
        let native_notes = match (request.format, &revision.source) {
            (ExportFormat::Xml, RevisionSource::XmlFile { notes, .. }) => Some(notes.as_ref()),
            (ExportFormat::Xml, RevisionSource::Saved(saved)) => Some(saved.export_notes()?),
            _ => None,
        };
        if let Some(notes) = native_notes {
            let fit = &revision.fit;
            let admitted = revision.modules_in_export_order();
            return xml::export(
                &self.catalog,
                &admitted,
                quantities,
                xml::ExportFitting {
                    title: &revision.title,
                    notes,
                    hull: fit.ship_type_id,
                    cargo: &fit.cargo,
                    drones: &fit.drones,
                    cargo_names: xml::CargoNames::PinnedCatalog(&self.browse_index),
                },
            );
        }
        let cargo_format = match request.format {
            ExportFormat::Eft => Some("EFT"),
            ExportFormat::MultiBuy => Some("MultiBuy"),
            ExportFormat::Esi => Some("ESI"),
            ExportFormat::Xml => Some("XML"),
            ExportFormat::HtmlSafe => Some("HTML"),
            _ => None,
        };
        let dna = matches!(request.format, ExportFormat::Dna | ExportFormat::ChatLink);
        let supports_esi_origin = matches!(
            request.format,
            ExportFormat::Eft | ExportFormat::Esi | ExportFormat::Xml | ExportFormat::HtmlSafe
        );
        let supported_origin = match &revision.source {
            _ if matches!(origin, dna::ExportOrigin::RocketCaracal) => true,
            RevisionSource::Eft(_) => true,
            RevisionSource::Dna(_) | RevisionSource::Xml(_) | RevisionSource::EftCfg(_) => {
                cargo_format.is_some()
            }
            RevisionSource::Esi { .. } => supports_esi_origin,
            RevisionSource::Purchase(_) => matches!(request.format, ExportFormat::MultiBuy),
            RevisionSource::Saved(_) => {
                dna || matches!(
                    request.format,
                    ExportFormat::Eft | ExportFormat::MultiBuy | ExportFormat::Esi
                )
            }
            RevisionSource::Created => {
                matches!(
                    request.format,
                    ExportFormat::Eft | ExportFormat::Esi | ExportFormat::HtmlSafe
                )
            }
            _ => false,
        };
        if !supported_origin {
            return Err(Issue::new(
                "unsupported_export_origin",
                "revision",
                if supports_esi_origin {
                    "EFT, ESI and safe HTML export also support created Kestrel revisions. EFT, XML, ESI and safe HTML export support Kestrel EFT, EFT Config, DNA, XML and ESI text imports and their edits and forks. A rocket Caracal imported from EFT, DNA, a fitting link or ESI supports EFT, XML, ESI, MultiBuy, DNA and fitting links. XML export also supports ordinary XML-file imports. Use capture_fit for EFT, MultiBuy, XML and ESI on a saved Kestrel or rocket Caracal, or capture_live_fit for EFT and MultiBuy on the active rocket Caracal. Saved Vexors support EFT, MultiBuy and ESI."
                        .to_owned()
                } else if let Some(format) = cargo_format {
                    format!(
                        "{format} supports Kestrel EFT, EFT Config, DNA and XML imports and their edits and forks. MultiBuy also supports rocket Caracals from EFT, DNA, fitting links, ESI and saved or live capture, plus saved Kestrels and Vexors."
                    )
                } else {
                    "DNA export supports ordinary Kestrel EFT imports, rocket Caracals imported from EFT, DNA, a fitting link or ESI, saved Kestrel captures and saved or live rocket Caracal captures, including their edits and forks.".to_owned()
                },
                false,
            ));
        }
        let admitted = if matches!(&revision.source, RevisionSource::Purchase(_)) {
            revision
                .fit
                .modules
                .iter()
                .map(|module| (purchase_revision::purchase_module_slot(module), module))
                .collect()
        } else {
            dna::validate_export(&revision.fit, quantities, request.format, origin)?
        };
        if let Some(format) = cargo_format {
            check_export_damage_control(&admitted, format)?;
        }
        let imported_notes = match &revision.source {
            RevisionSource::Esi { notes, .. } => notes.as_deref().unwrap_or_default(),
            _ => "",
        };
        let optional_cargo = if request.include_cargo.unwrap_or(true) {
            &revision.fit.cargo[..]
        } else {
            &[]
        };
        Ok(match request.format {
            ExportFormat::Dna | ExportFormat::ChatLink => {
                let text = dna::export(
                    &revision.fit,
                    admitted.iter().map(|(_, module)| *module),
                    quantities,
                )?;
                if matches!(request.format, ExportFormat::ChatLink) {
                    format!("<url=fitting:{text}>{}</url>", revision.title)
                } else {
                    text
                }
            }
            ExportFormat::Eft => self.export_names(request.game_data_language).export(
                &revision.fit,
                &admitted,
                &revision.title,
                request.loaded_charges.unwrap_or(true),
                optional_cargo,
            ),
            ExportFormat::Xml => xml::export(
                &self.catalog,
                &admitted,
                quantities,
                xml::ExportFitting {
                    title: &revision.title,
                    notes: imported_notes,
                    hull: revision.fit.ship_type_id,
                    cargo: &revision.fit.cargo,
                    drones: &[],
                    cargo_names: xml::CargoNames::QualifiedEquipment,
                },
            )?,
            ExportFormat::MultiBuy => multi_buy::export(
                self.export_names(request.game_data_language),
                &revision.fit,
                &admitted,
                quantities,
                request.loaded_charges.unwrap_or(true),
                optional_cargo,
            ),
            ExportFormat::Esi => {
                let notes = revision.esi_export_notes()?;
                esi::export(
                    &admitted,
                    &revision.fit,
                    &revision.title,
                    notes,
                    request
                        .loaded_charges
                        .unwrap_or(false)
                        .then_some(quantities),
                    locations,
                )?
            }
            ExportFormat::HtmlSafe => report_html::render(
                &revision.title,
                &self.export_names(request.game_data_language).export(
                    &revision.fit,
                    &admitted,
                    &revision.title,
                    true,
                    &revision.fit.cargo,
                ),
            )?,
            ExportFormat::Stats | ExportFormat::Efs => unreachable!("calculated report"),
            ExportFormat::MutatedModule(_) | ExportFormat::MutatedDrone(_) => {
                unreachable!("selected item export")
            }
        })
    }

    pub async fn derive(
        &self,
        request: DeriveFit,
        cancellation: &CancellationToken,
    ) -> Result<DeriveResult, Issue> {
        self.derive_with_lookup(request, cancellation, |_| async {
            Err(Issue::new("dynamic_item_offline", dynamic_item::FIELD,
                "Public EVE lookup requires Rufa MCP. Use source provided with a recorded ESI response.", false))
        }).await
    }

    /// The caller supplies the public ESI reader. Only an explicit linked item can invoke it.
    pub async fn derive_with_lookup<F>(
        &self,
        request: DeriveFit,
        cancellation: &CancellationToken,
        lookup: impl FnOnce(DynamicItemKey) -> F,
    ) -> Result<DeriveResult, Issue>
    where
        F: Future<Output = Result<DynamicItemResponse, Issue>>,
    {
        check_derive_cancellation(cancellation, "operation")?;
        match request {
            DeriveFit::Import {
                workspace,
                format,
                ship_type_id,
                inputs,
            } => {
                self.import(workspace, format, ship_type_id, inputs, cancellation)
                    .await
            }
            DeriveFit::Register {
                workspace,
                title,
                fit,
            } => {
                validate_fit_title(&title)?;
                let mut warnings = Vec::new();
                let fit = if crate::refine_structure_service::applies(&fit) {
                    crate::refine_structure_service::normalize(*fit)?
                } else if crate::refine_scrambler::has_mutation(&fit)
                    || (fit.ship_type_id == refine_data::KESTREL
                        && !fit.modules.is_empty()
                        && fit
                            .modules
                            .iter()
                            .all(|module| module.type_id == crate::refine_scrambler::BASE))
                {
                    crate::refine_scrambler::check_fit(&fit)?;
                    let mut fit = *fit;
                    for (index, module) in fit.modules.iter_mut().enumerate() {
                        module.slot_index.get_or_insert(index as u32);
                        if let Some(mutation) = &mut module.mutation
                            && let Some(clip) = crate::refine_scrambler::clamp_mutation(
                                mutation,
                                self.scrambler_bounds,
                            )
                        {
                            warnings.push(mutation_clamp_issue(
                                &format!("fit.modules[{index}].mutation"),
                                clip,
                            ));
                        }
                    }
                    fit.modules.sort_by_key(ordinary_module_order);
                    fit
                } else if fit.ship_type_id == refine_data::KESTREL && !fit.implants.is_empty() {
                    implant_library::normalize_crystal_kestrel(*fit)?
                } else if fit.ship_type_id == crate::refine_structure_targeting::ASTRAHUS {
                    crate::refine_structure_targeting::normalize(*fit).map_err(Issue::from)?
                } else if crate::refine_activation::applies(&fit) {
                    crate::refine_activation::normalize(*fit).map_err(Issue::from)?
                } else if fit.ship_type_id == refine_data::CONFESSOR {
                    check_bare_confessor(&fit, "fit")?;
                    *fit
                } else if fit.ship_type_id == refine_data::rupture::RUPTURE {
                    refine_data::rupture::check_fit(&fit)?;
                    let mut fit = *fit;
                    for (index, module) in fit.modules.iter_mut().enumerate() {
                        module.slot_index.get_or_insert(index as u32);
                        module.state.get_or_insert(ModuleState::Active);
                    }
                    fit
                } else if crate::refine_breacher::has_launcher(&fit) {
                    crate::refine_breacher::check_fit(&fit)?;
                    let mut fit = *fit;
                    fit.modules[0].slot_index.get_or_insert(0);
                    fit.modules[0].state.get_or_insert(ModuleState::Active);
                    fit
                } else if fit.ship_type_id == crate::refine_procurer::PROCURER {
                    crate::refine_procurer::check_fit(&fit)?;
                    let mut fit = *fit;
                    for module in &mut fit.modules {
                        module.slot_index.get_or_insert(0);
                    }
                    fit
                } else if fit.ship_type_id == refine_data::PACIFIER {
                    crate::refine_tank::check_pacifier_repair(&fit)?;
                    let mut fit = *fit;
                    fit.modules[0].slot_index = Some(0);
                    fit.modules[0].state = Some(ModuleState::Active);
                    fit
                } else if refine_data::golem::applies(&fit) {
                    let mut fit = *fit;
                    refine_data::golem::normalize(&mut fit)?;
                    fit
                } else if fit.ship_type_id == refine_fighters::THANATOS
                    || refine_fighters::has_explicit_abilities(&fit)
                {
                    if let Some((field, detail)) = refine_fighters::fit_shape_issue(&fit) {
                        return Err(Issue::new("unsupported_fighter", field, detail, false));
                    }
                    let mut fit = *fit;
                    if let Some(module) = fit.modules.first_mut() {
                        module.slot_index.get_or_insert(0);
                        module.state.get_or_insert(ModuleState::Online);
                    }
                    fit
                } else if matches!(
                    fit.ship_type_id,
                    crate::refine_target_damage_graph::ISHTAR
                        | crate::refine_target_damage_graph::STORMBRINGER
                ) {
                    crate::refine_target_damage_graph::check_fit(&fit)?;
                    let mut fit = *fit;
                    fit.modules[0].slot_index = Some(0);
                    fit.modules[0].state = Some(
                        if fit.ship_type_id == crate::refine_target_damage_graph::STORMBRINGER {
                            ModuleState::Active
                        } else {
                            ModuleState::Online
                        },
                    );
                    fit
                } else if fit.ship_type_id == refine_drones::HELIOS {
                    let slots = refine_drones::check_helios(&fit)?;
                    let mut fit = *fit;
                    for (module, slot) in fit.modules.iter_mut().zip(slots) {
                        module.slot_index = Some(slot);
                    }
                    fit
                } else if crate::refine_propulsion::supports(&fit) {
                    let mut fit = *fit;
                    for module in &mut fit.modules {
                        module.slot_index = Some(0);
                        module.state.get_or_insert(ModuleState::Active);
                    }
                    fit
                } else if report::has_mwd(&fit) {
                    report::normalize_mwd(*fit)?
                } else if drone_stacks::applies(&fit) || drone_stacks::is_bare_dominix(&fit) {
                    let mut fit = *fit;
                    mutated_drone::normalize_input(self.drone_rolls, &mut fit, &mut warnings)?;
                    fit
                } else if fit.modules.len() > 2
                    && fit
                        .modules
                        .iter()
                        .any(|module| module.type_id == refine_data::WEBIFIER_II)
                {
                    fleet::normalize_missile_web(*fit)?
                } else if fit.modules.iter().any(|m| m.type_id == 1969)
                    && fit.modules.iter().any(|m| m.type_id != 1969)
                {
                    fleet::normalize_ecm_damps(*fit)?
                } else if ewar::applies(&fit) {
                    ewar::normalize(*fit)?
                } else if fleet::outgoing::additional_source(&fit) {
                    fleet::outgoing::normalize(*fit)?
                } else if fleet::has_ancillary_repair(&fit) {
                    fleet::normalize_ancillary_repair(*fit)?
                } else if let Some(schedule) =
                    crate::refine_scenario::CapacitorSchedule::for_fit(&fit)
                {
                    schedule.check_fit(&fit).map_err(Issue::from)?;
                    let mut fit = *fit;
                    if let Some(module) = fit.modules.first_mut() {
                        module.slot_index = Some(0);
                        module.state = Some(crate::ModuleState::Active);
                    }
                    fit
                } else {
                    fleet::normalize_fit(*fit)?
                };
                let revision =
                    Revision::new(None, title.into(), RevisionSource::Typed, Arc::new(fit))?;
                let mut workspaces = self.lock()?;
                let workspace = workspaces.select(workspace)?;
                let revision = workspaces.insert(workspace, revision)?;
                Ok(DeriveResult::Register {
                    workspace,
                    revision,
                    warnings,
                })
            }
            DeriveFit::Create {
                workspace,
                title,
                ship_type_id,
            } => {
                validate_fit_title(&title)?;
                if title.trim_matches(eft::is_pyfa_whitespace).is_empty()
                    || title.contains(eft::is_line_boundary)
                {
                    return Err(Issue::new(
                        "invalid_title",
                        "title",
                        "Use a nonblank single-line title.",
                        false,
                    ));
                }
                if ship_type_id != refine_data::KESTREL
                    && refine_data::local_rocket_high_slots(ship_type_id).is_none()
                {
                    return Err(Issue::new(
                        "unsupported_ship",
                        "ship_type_id",
                        "Create supports Kestrel (602), Caracal (621) and Rifter (587).",
                        false,
                    ));
                }
                let fit = Fit::from_modules(ship_type_id, Vec::new());
                let revision =
                    Revision::new(None, title.into(), RevisionSource::Created, Arc::new(fit))?;
                let mut workspaces = self.lock()?;
                let workspace = workspaces.select(workspace)?;
                let revision = workspaces.insert(workspace, revision)?;
                Ok(DeriveResult::Create {
                    workspace,
                    revision,
                })
            }
            DeriveFit::Edit {
                workspace,
                base,
                enforce_rufa_limits,
                edits,
            } => match edits {
                FitEdits::Typed(edits) => {
                    check_length("edits", edits.len(), MAX_EDITS)?;
                    self.edit(workspace, base, enforce_rufa_limits, edits, cancellation)
                        .await
                }
                FitEdits::Cargo(input) => {
                    self.edit_paste(
                        workspace,
                        base,
                        enforce_rufa_limits,
                        &input.cargo_text,
                        addition_paste::Pane::Cargo,
                        cancellation,
                    )
                    .await
                }
                FitEdits::Bay(input) => {
                    self.edit_paste(
                        workspace,
                        base,
                        enforce_rufa_limits,
                        &input.bay_text,
                        addition_paste::Pane::Bay,
                        cancellation,
                    )
                    .await
                }
                FitEdits::DynamicItem(input) => {
                    self.edit_dynamic_item(
                        workspace,
                        base,
                        enforce_rufa_limits,
                        input.dynamic_item,
                        lookup,
                        cancellation,
                    )
                    .await
                }
                FitEdits::FittedModule(input) => {
                    self.edit_fitted_module_paste(
                        workspace,
                        base,
                        enforce_rufa_limits,
                        &input.fitted_module_text,
                        cancellation,
                    )
                    .await
                }
            },
            DeriveFit::Fork { workspace, base } => {
                let (workspace, revision) = self.lock()?.fork(workspace, base)?;
                Ok(DeriveResult::Fork {
                    workspace,
                    revision,
                })
            }
        }
    }

    async fn edit_paste(
        &self,
        workspace: u64,
        base: u64,
        enforce_rufa_limits: bool,
        text: &str,
        pane: addition_paste::Pane,
        cancellation: &CancellationToken,
    ) -> Result<DeriveResult, Issue> {
        let paste = addition_paste::parse(&self.catalog, self.drone_rolls, text, pane)?;
        let mut result = self
            .edit(
                workspace,
                base,
                enforce_rufa_limits,
                paste.edits,
                cancellation,
            )
            .await
            .map_err(|mut issue| {
                paste.source_lines.locate(&mut issue, pane);
                issue
            })?;
        if let DeriveResult::Edit { warnings, .. } = &mut result {
            for warning in warnings.iter_mut() {
                paste.source_lines.locate(warning, pane);
            }
            warnings.extend(paste.omissions);
        }
        Ok(result)
    }

    async fn edit_fitted_module_paste(
        &self,
        workspace: u64,
        base: u64,
        enforce_rufa_limits: bool,
        text: &str,
        cancellation: &CancellationToken,
    ) -> Result<DeriveResult, Issue> {
        check_derive_cancellation(cancellation, mutated_module::PASTE_FIELD)?;
        let paste = self.scrambler_clipboard.parse(&self.catalog, text)?;
        let original = self.lock()?.revision(workspace, base, "base")?;
        let slot_index = mutated_module::paste_slot(&original)?;
        let edits = mutated_module::install_mutation(slot_index, paste.mutation);
        let mut result = self
            .edit(workspace, base, enforce_rufa_limits, edits, cancellation)
            .await
            .map_err(|mut issue| {
                mutated_module::locate_paste_issue(&mut issue);
                issue
            })?;
        if let DeriveResult::Edit {
            changes, warnings, ..
        } = &mut result
        {
            mutated_module::collapse_install(changes);
            for warning in warnings.iter_mut() {
                mutated_module::locate_paste_issue(warning);
            }
            warnings.extend(paste.omissions);
        }
        Ok(result)
    }

    async fn import(
        &self,
        workspace: Option<u64>,
        format: ImportFormat,
        ship_type_id: Option<TypeId>,
        inputs: Vec<String>,
        cancellation: &CancellationToken,
    ) -> Result<DeriveResult, Issue> {
        check_length("inputs", inputs.len(), MAX_IMPORTS)?;
        if ship_type_id.is_some() && !matches!(format, ImportFormat::EftCfg) {
            return Err(Issue::new(
                "invalid_import_hull",
                "ship_type_id",
                "Specify the hull only for EFT Config text, using format eft_cfg.",
                false,
            ));
        }
        let config_hull = ship_type_id.unwrap_or(refine_data::KESTREL);
        let parsed: Vec<_> = inputs
            .into_iter()
            .enumerate()
            .map(|(index, raw)| {
                let format = format.for_text(&raw, index)?;
                if matches!(format, ImportFormat::Esi) {
                    return esi_import::import(&self.catalog, raw.into(), index);
                }
                if matches!(format, ImportFormat::Xml) {
                    let (title, fit, issues) = xml::import(&self.catalog, &raw, index)?;
                    return Ok(ParsedImport::new(Revision::new(None, title.into(), RevisionSource::Xml(raw.into()), Arc::new(fit))?, issues));
                }
                if raw.len() > MAX_EFT_BYTES || eft::lines(&raw).take(MAX_EFT_LINES + 1).count() > MAX_EFT_LINES {
                    return Err(Issue::new(
                        "resource_limit",
                        format!("inputs[{index}]"),
                        format!("Each fit can use up to {MAX_EFT_BYTES} bytes and {MAX_EFT_LINES} lines."),
                        false,
                    ));
                }
                let raw: Arc<str> = raw.into();
                if matches!(format, ImportFormat::EftCfg) {
                    let (title, fit, issues) = eft_cfg::import(&self.catalog, &self.browse_index, &raw, index, config_hull)?;
                    return Ok(ParsedImport::new(Revision::new(None, title.into(), RevisionSource::EftCfg(raw), Arc::new(fit))?, issues));
                }
                if matches!(format, ImportFormat::Dna) {
                    let (title, fit) = dna::import(&raw).map_err(|mut issue| {
                        issue.field = format!("inputs[{index}]");
                        issue
                    })?;
                    return Ok(ParsedImport::new(Revision::new(None, title.into(), RevisionSource::Dna(raw), Arc::new(fit))?, Vec::new()));
                }
                self.parse_eft(raw, &format!("inputs[{index}]"))
            })
            .collect();
        let mut completed = Vec::with_capacity(parsed.len());
        for (input, candidate) in parsed.into_iter().enumerate() {
            check_derive_cancellation(cancellation, "inputs")?;
            completed.push(
                self.complete_import(candidate, &format!("inputs[{input}]"), cancellation)
                    .await,
            );
        }
        let mut workspaces = self.lock()?;
        check_derive_cancellation(cancellation, "inputs")?;
        let workspace = workspaces.select(workspace)?;
        let inputs = completed
            .into_iter()
            .enumerate()
            .map(|(input, parsed)| workspaces.publish_import(Some(workspace), input, parsed))
            .collect();
        Ok(DeriveResult::Import { workspace, inputs })
    }

    fn parse_eft(&self, raw: Arc<str>, field: &str) -> Result<ParsedImport, Issue> {
        let imported = self
            .catalog
            .import_cached(raw.clone())
            .map_err(|issue| at_line(field, issue))?;
        Ok(ParsedImport {
            revision: Revision::new(
                None,
                imported.title.clone(),
                RevisionSource::Eft(raw),
                imported.fit.clone(),
            )?,
            issues: imported
                .issues
                .iter()
                .cloned()
                .map(|issue| at_line(field, issue))
                .collect(),
            warnings: Vec::new(),
            eft_rack_observations: imported.rack_observations.clone(),
            tengu_subsystem_width: imported.tengu_subsystem_width,
        })
    }

    async fn complete_import(
        &self,
        parsed: Result<ParsedImport, Issue>,
        field: &str,
        cancellation: &CancellationToken,
    ) -> Result<CompletedImport, Issue> {
        let ParsedImport {
            mut revision,
            issues,
            warnings,
            eft_rack_observations,
            tengu_subsystem_width,
        } = parsed?;
        if let Some(width) = tengu_subsystem_width {
            let metrics = self
                .all_five_fitting(&revision.fit, revision.content_hash, cancellation)
                .await
                .map_err(|mut issue| {
                    issue.field = format!("{field}.{}", issue.field);
                    issue
                })?;
            check_derive_cancellation(cancellation, field)?;
            revision.tengu_racks = Some(tengu::Racks::new(fitting_metrics(&metrics), width));
        }
        let mut diagnostics = Vec::new();
        let has_observed_drones = drone_stacks::observed_stack(&revision.fit).is_some();
        let grid_diagnostics = powergrid_limits::needs_diagnostics(&revision.fit);
        if has_observed_drones || grid_diagnostics {
            let evaluation = self
                .all_five_fitting(&revision.fit, revision.content_hash, cancellation)
                .await;
            check_derive_cancellation(cancellation, field)?;
            match evaluation {
                Ok(metrics) => {
                    let metrics = fitting_metrics(&metrics);
                    if has_observed_drones {
                        diagnostics.extend(drone_stacks::bandwidth_issue(
                            &revision.fit,
                            metrics,
                            || format!("{field}.fit.drones[0].active_quantity"),
                        ));
                    } else {
                        diagnostics.extend(powergrid_limits::issue(metrics, || {
                            format!("{field}.fit.modules")
                        }));
                    }
                }
                Err(mut issue) => {
                    issue.field = format!("{field}.{}", issue.field);
                    diagnostics.push(issue);
                }
            }
        }
        if !issues.is_empty() {
            revision.import_issues = issues.into();
        }
        if !warnings.is_empty() {
            revision.import_warnings = warnings.into();
        }
        if !diagnostics.is_empty() {
            revision.fitting_diagnostics = diagnostics.clone().into();
        }
        Ok(CompletedImport {
            revision,
            diagnostics,
            eft_rack_observations,
        })
    }

    async fn all_five_fitting(
        &self,
        fit: &Arc<Fit>,
        fit_hash: [u8; 32],
        cancellation: &CancellationToken,
    ) -> Result<Arc<ComparisonMetrics>, Issue> {
        self.local_fitting(
            fit.clone(),
            fit_hash,
            LOCAL_SETTINGS.scenario(Pilot {
                default_skill_level: 5,
                skill_levels: BTreeMap::new(),
            }),
            LocalFitMetrics::Fitting,
            Default::default(),
            cancellation,
        )
        .await
    }

    async fn local_fitting(
        &self,
        fit: Arc<Fit>,
        fit_hash: [u8; 32],
        scenario: crate::Scenario,
        metrics: LocalFitMetrics,
        adjustments: scheduler::LocalAdjustments,
        cancellation: &CancellationToken,
    ) -> Result<Arc<ComparisonMetrics>, Issue> {
        let pilot = ScheduledPilot::local(&fit, scenario, metrics, adjustments)?;
        self.scheduler
            .evaluate(
                fit,
                fit_hash,
                pilot,
                ComparisonRequest::Fitting,
                cancellation,
            )
            .await
    }

    async fn edit(
        &self,
        workspace: u64,
        base: u64,
        enforce_rufa_limits: bool,
        edits: Vec<FitEdit>,
        cancellation: &CancellationToken,
    ) -> Result<DeriveResult, Issue> {
        let original = self.lock()?.revision(workspace, base, "base")?;
        let PreparedEdit {
            updated,
            changes,
            warnings,
        } = self
            .prepare_edit(
                &original,
                Some(base),
                enforce_rufa_limits,
                edits,
                cancellation,
            )
            .await?;
        check_derive_cancellation(cancellation, "edits")?;
        let revision = if let Some(updated) = updated {
            let mut workspaces = self.lock()?;
            check_derive_cancellation(cancellation, "edits")?;
            workspaces.insert(workspace, updated)?
        } else {
            original.view(base)
        };
        Ok(DeriveResult::Edit {
            workspace,
            revision,
            dynamic_item: None,
            changes,
            warnings,
        })
    }

    // Both retained edits and temporary comparisons validate against a pinned parent.
    async fn prepare_edit(
        &self,
        original: &Revision,
        base: Option<u64>,
        enforce_rufa_limits: bool,
        edits: Vec<FitEdit>,
        cancellation: &CancellationToken,
    ) -> Result<PreparedEdit, Issue> {
        if original.propulsion_context().is_some() {
            return Err(captured_propulsion_scope("base"));
        }
        if original.is_live_projected_targeting() {
            return Err(live_projected_targeting_scope("base"));
        }
        if original.is_live_kestrel_heat() {
            return Err(live_kestrel_heat_scope("base"));
        }
        if original.is_live_crystal() {
            return Err(live_crystal_scope("base"));
        }
        let captured_vexor = original.is_captured_vexor();
        if captured_vexor {
            if !matches!(original.source, RevisionSource::Saved(_)) {
                return Err(captured_vexor_read_scope("base"));
            }
            vexor::check_archived_shape(&original.fit)?;
        }
        let captured_caracal = original.is_captured_caracal();
        if matches!(original.source, RevisionSource::Purchase(_)) {
            return Err(Issue::new(
                "unsupported_edit_origin",
                "base",
                "Use plan_saved_fit_purchase for price alternatives. A purchase revision can be retained with a fork, priced or exported as MultiBuy.",
                false,
            ));
        }
        if refine_data::golem::applies(&original.fit) {
            return Err(Issue::new(
                "unsupported_edit_origin",
                "base",
                "Register a separate Golem fit with the desired module states.",
                false,
            ));
        }
        if crate::refine_breacher::has_launcher(&original.fit) {
            return Err(Issue::new(
                "unsupported_edit_origin",
                "base",
                "Register a separate Tholos with the desired launcher state.",
                false,
            ));
        }
        let rupture_armor = refine_data::rupture::applies(&original.fit);
        let typed_thanatos = original.is_typed_thanatos();
        let thanatos_import = original.fit.ship_type_id == refine_fighters::THANATOS
            && matches!(original.source, RevisionSource::Esi { .. });
        if thanatos_import
            && let Some((field, detail)) = refine_fighters::local_fitting_shape_issue(&original.fit)
        {
            return Err(Issue::new("unsupported_fighter_edit", field, detail, false));
        }
        let bay_paste = matches!(edits.first(), Some(FitEdit::StowBayStack { .. }));
        if bay_paste && !matches!(original.source, RevisionSource::Typed) {
            return Err(Issue::new(
                "unsupported_bay_fit",
                "edits.bay_text",
                "Register a typed drone-only Dominix or qualified Thanatos before pasting bay stacks.",
                false,
            ));
        }
        let drone_paste = bay_paste && original.fit.ship_type_id == drone_stacks::DOMINIX;
        let mut drones_in_bay = if drone_paste {
            drone_stacks::validate_bay(&original.fit)?
        } else {
            0
        };
        let bounded_fighter_fit = typed_thanatos || !original.fit.fighters.is_empty();
        let mut fit = original.fit.clone();
        let mut system_security = original.system_security;
        let mut pilot_security = original.pilot_security;
        let mut reactive_armor_pattern = original.reactive_armor_pattern;
        let mut projected_modules = original.projected_modules.clone();
        let mut projected_ecm = original.projected_ecm.clone();
        let mut source = original.source.clone();
        let mut authored_rifter_small_extender = original.authored_rifter_small_extender;
        let in_memory = !original.has_captured_context();
        let vexor_import = original.fit.ship_type_id == refine_data::VEXOR
            && matches!(
                original.source,
                RevisionSource::Eft(_) | RevisionSource::Esi { .. }
            );
        let mut changes = Vec::with_capacity(edits.len());
        let mut warnings = Vec::new();
        let mut checked_hash = Some(original.content_hash);
        let mut last_drone_addition = None;
        let mut only_booster_variations = true;
        let only_mutations = edits
            .iter()
            .all(|edit| matches!(edit, FitEdit::SetModuleMutation { .. }));
        let only_module_variations = edits
            .iter()
            .all(|edit| matches!(edit, FitEdit::SetModuleVariation { .. }));
        let only_projected_spool = edits
            .iter()
            .all(|edit| matches!(edit, FitEdit::SetProjectedModuleSpoolCycles { .. }));
        let only_module_spool = edits
            .iter()
            .all(|edit| matches!(edit, FitEdit::SetModuleSpoolCycles { .. }));
        for (index, mut edit) in edits.into_iter().enumerate() {
            check_derive_cancellation(cancellation, "edits")?;
            if let FitEdit::SetPilotSecurity { value } = edit {
                if fit.ship_type_id != refine_data::PACIFIER
                    || !(matches!(source, RevisionSource::Typed)
                        || original.captured_pacifier().is_some())
                {
                    return Err(Issue::new(
                        "unsupported_pilot_security_edit",
                        format!("edits[{index}].edit"),
                        "Register or capture a Pacifier with one active Small Shield Booster I before changing pilot security.",
                        false,
                    ));
                }
                let before_pilot_security = pilot_security;
                pilot_security = value.checked(format!("edits[{index}].value"))?;
                changes.push(Change::PilotSecurity {
                    before_pilot_security,
                    after_pilot_security: pilot_security,
                });
                continue;
            }
            if fit.ship_type_id == refine_data::PACIFIER {
                return Err(Issue::new(
                    "unsupported_pacifier_edit",
                    format!("edits[{index}].edit"),
                    "Use set_pilot_security on the registered or captured Pacifier.",
                    false,
                ));
            }
            if thanatos_import && !matches!(edit, FitEdit::SetFighterActive { .. }) {
                return Err(Issue::new(
                    "unsupported_fighter_edit",
                    format!("edits[{index}].edit"),
                    "Use set_fighter_active to change deployment on an imported Thanatos. Register a typed Thanatos to edit its equipment, squadron size or abilities.",
                    false,
                ));
            }
            if edit.is_projected_drone() || edit.is_projected_fighter() {
                if !matches!(source, RevisionSource::Typed | RevisionSource::Eft(_)) {
                    return Err(Issue::new(
                        if edit.is_projected_drone() {
                            "unsupported_projected_drone_origin"
                        } else {
                            "unsupported_projected_fighter_origin"
                        },
                        "base",
                        "Import the charged capacitor Kestrel from EFT or register it before editing projected drones or fighters.",
                        false,
                    ));
                }
                if !projected_modules.is_empty() {
                    return Err(owned_targeting_scope(format!("edits[{index}].edit")));
                }
                crate::refine_incoming_ecm::check_kestrel(&fit).map_err(Issue::from)?;
                changes.push(projected_ecm::apply(
                    &mut projected_ecm,
                    edit,
                    index,
                    &mut warnings,
                )?);
                continue;
            }
            if !projected_ecm.is_empty() {
                return Err(owned_ecm_scope(
                    &projected_ecm,
                    format!("edits[{index}].edit"),
                ));
            }
            if matches!(edit, FitEdit::SetModuleVariation { .. })
                && (!matches!(source, RevisionSource::Eft(_)) || !projected_modules.is_empty())
            {
                return Err(Issue::new(
                    "unsupported_module_variation_revision",
                    format!("edits[{index}].edit"),
                    format!(
                        "Import a qualified Kestrel EFT before using the fitted variation edit. {}",
                        crate::refine_fitted_ammunition::KESTREL_VARIATION_LAYOUT,
                    ),
                    false,
                ));
            }
            if let FitEdit::SetModuleSpoolCycles {
                slot,
                slot_index,
                cycles,
            } = edit
            {
                let repairer = fit.ship_type_id == refine_data::ZARMAZD
                    && matches!(fit.modules.as_slice(), [module] if module.type_id == refine_data::MUTADAPTIVE_ARMOR_REPAIRER && module.state == Some(ModuleState::Active));
                if !matches!(source, RevisionSource::Typed)
                    || !(fit.ship_type_id == VEDMAK || repairer)
                    || !projected_modules.is_empty()
                {
                    return Err(Issue::new(
                        "unsupported_module_spool_edit",
                        format!("edits[{index}].edit"),
                        "Register the local Vedmak or a Zarmazd with one active Heavy Mutadaptive Remote Armor Repairer I before editing Spoolup Cycles.",
                        false,
                    ));
                }
                if slot != Slot::High || slot_index != 0 {
                    return Err(Issue::new(
                        "unsupported_module_spool_edit",
                        format!(
                            "edits[{index}].{}",
                            if slot != Slot::High {
                                "slot"
                            } else {
                                "slot_index"
                            }
                        ),
                        "Select the disintegrator or armor repairer in high slot 0.",
                        false,
                    ));
                }
                let max_cycles = if repairer {
                    fleet::outgoing::MAX_CYCLES
                } else {
                    CapacitorSchedule::Disintegrator
                        .check_fit(&fit)
                        .map_err(|error| {
                            Issue::new(
                                "unsupported_module_spool_edit",
                                error.field,
                                error.detail,
                                false,
                            )
                        })?;
                    DISINTEGRATOR_MAX_CYCLES
                };
                if cycles.0.is_some_and(|cycles| cycles > max_cycles) {
                    return Err(Issue::new(
                        "invalid_module_spool_cycles",
                        format!("edits[{index}].cycles"),
                        format!("Use 0 through {max_cycles} cycles or null to reset."),
                        false,
                    ));
                }
                let module = &mut Arc::make_mut(&mut fit).modules[0];
                let before = module_view(module);
                module.spool = cycles.0.map(|cycles| Spool {
                    kind: SpoolKind::Cycles,
                    amount: f64::from(cycles),
                    force: false,
                });
                changes.push(Change::Slot {
                    slot,
                    slot_index,
                    before: Some(before),
                    after: Some(module_view(module)),
                    adjusted_states: Vec::new(),
                });
                checked_hash = None;
                continue;
            }
            if let FitEdit::SetReactiveArmorPattern {
                slot,
                slot_index,
                pattern,
            } = edit
            {
                if !rupture_armor
                    || slot != Slot::Low
                    || slot_index != 0
                    || !matches!(source, RevisionSource::Typed)
                {
                    return Err(Issue::new(
                        "unsupported_reactive_armor_edit",
                        format!("edits[{index}]"),
                        "Register the qualified Rupture and select its Reactive Armor Hardener in low slot 0.",
                        false,
                    ));
                }
                refine_data::rupture::check_fit(&fit).map_err(Issue::from)?;
                let mut hardener = module_view(&fit.modules[0]);
                hardener.reactive_armor_pattern = reactive_armor_pattern;
                let before = hardener.clone();
                reactive_armor_pattern =
                    (pattern != ReactiveArmorPattern::FitPattern).then_some(pattern);
                hardener.reactive_armor_pattern = reactive_armor_pattern;
                changes.push(Change::Slot {
                    slot,
                    slot_index,
                    before: Some(before),
                    after: Some(hardener),
                    adjusted_states: Vec::new(),
                });
                continue;
            }
            if let FitEdit::SetSystemSecurity {
                system_security: selection,
            } = edit
            {
                if fit.ship_type_id != crate::refine_structure_targeting::ASTRAHUS
                    || crate::refine_structure_service::applies(&fit)
                    || !matches!(source, RevisionSource::Typed)
                {
                    return Err(Issue::new(
                        "unsupported_system_security_edit",
                        format!("edits[{index}].edit"),
                        "Register an Astrahus with the qualified targeting rig before selecting system security.",
                        false,
                    ));
                }
                let before = StructureSecurity::new(system_security);
                // Pyfa keeps raw unset when its already-selected effective nullsec is clicked.
                if selection.0 != Some(before.effective) {
                    system_security = selection.0;
                }
                changes.push(Change::SystemSecurity {
                    before_system_security: before,
                    after_system_security: StructureSecurity::new(system_security),
                });
                continue;
            }
            if fit.ship_type_id == crate::refine_structure_targeting::ASTRAHUS {
                if !crate::refine_structure_service::applies(&fit)
                    || !matches!(source, RevisionSource::Typed)
                {
                    return Err(Issue::new(
                        "unsupported_structure_targeting_edit",
                        format!("edits[{index}].edit"),
                        "Use set_system_security on the registered targeting Astrahus.",
                        false,
                    ));
                }
                check_structure_service_edit(&edit, index)?;
            }
            if rupture_armor
                && !matches!(
                    edit,
                    FitEdit::SetState {
                        slot: Slot::Low,
                        slot_index: 0,
                        state: ModuleState::Online | ModuleState::Active,
                    }
                )
            {
                return Err(Issue::new(
                    "unsupported_reactive_armor_edit",
                    format!("edits[{index}]"),
                    "Use set_state to set the Reactive Armor Hardener in low slot 0 online or active, or select its pattern with set_reactive_armor_pattern.",
                    false,
                ));
            }
            if edit.is_projected_module() {
                if !matches!(source, RevisionSource::Typed | RevisionSource::Eft(_)) {
                    return Err(Issue::new(
                        "unsupported_targeting_edit_origin",
                        "base",
                        "Import the charged capacitor Kestrel from EFT or register it before editing projected modules.",
                        false,
                    ));
                }
                if projected_modules.is_empty() {
                    crate::refine_incoming_targeting::check_kestrel(&fit).map_err(Issue::from)?;
                }
                changes.push(projected_targeting::apply(
                    &mut projected_modules,
                    edit,
                    index,
                )?);
                continue;
            }
            if !projected_modules.is_empty() {
                return Err(owned_targeting_scope(format!("edits[{index}].edit")));
            }
            mutated_drone::prepare(self.drone_rolls, &fit, &mut edit, index, &mut warnings)?;
            if let FitEdit::SetModuleMutation { mutation, .. } = &mut edit {
                if !matches!(
                    original.source,
                    RevisionSource::Created | RevisionSource::Typed
                ) {
                    return Err(Issue::new(
                        "unsupported_edit_origin",
                        "base",
                        "Create or register an in-memory Kestrel to edit a fitted scrambler mutation.",
                        false,
                    ));
                }
                if let ModuleMutation::Set(mutation) = mutation {
                    let field = format!("edits[{index}].mutation");
                    crate::refine_scrambler::check_mutation(mutation, &field)?;
                    if let Some(clip) =
                        crate::refine_scrambler::clamp_mutation(mutation, self.scrambler_bounds)
                    {
                        warnings.push(mutation_clamp_issue(&field, clip));
                    }
                }
            }
            if captured_vexor {
                vexor::check_deployment_edit(&edit, index)?;
            }
            if captured_caracal
                && !matches!(
                    edit,
                    FitEdit::SetCharge {
                        slot: Slot::High,
                        ..
                    } | FitEdit::UnloadCharge {
                        slot: Slot::High,
                        ..
                    } | FitEdit::SetState {
                        slot: Slot::High,
                        state: ModuleState::Offline | ModuleState::Online | ModuleState::Active,
                        ..
                    } | FitEdit::MoveModule {
                        slot: Slot::High,
                        ..
                    }
                )
            {
                return Err(Issue::new(
                    "unsupported_captured_edit",
                    format!("edits[{index}].edit"),
                    "Captured Caracal revisions support high-slot charge, ordinary state and within-rack move edits.",
                    false,
                ));
            }
            if matches!(edit, FitEdit::SetTacticalMode { .. })
                && !matches!(original.source, RevisionSource::Typed)
            {
                return Err(Issue::new(
                    "unsupported_edit_origin",
                    "base",
                    "Register a bare Confessor before changing tactical mode.",
                    false,
                ));
            }
            if refine_data::bare_confessor(&original.fit)
                && !matches!(edit, FitEdit::SetTacticalMode { .. })
            {
                return Err(Issue::new(
                    "unsupported_mode_fit",
                    format!("edits[{index}].edit"),
                    "The bare Confessor revision supports set_tactical_mode.",
                    false,
                ));
            }
            let saved_crystal = match &mut source {
                RevisionSource::Saved(saved) if saved.crystal_implants.is_some() => Some(saved),
                _ => None,
            };
            if saved_crystal.is_some()
                && !matches!(
                    edit,
                    FitEdit::AddImplant { .. } | FitEdit::ApplySavedImplantSet { .. }
                )
            {
                return Err(Issue::new(
                    "unsupported_implant_edit_fit",
                    format!("edits[{index}].edit"),
                    "Use add_implant or apply_saved_implant_set for the saved Crystal Kestrel.",
                    false,
                ));
            }
            if edit.is_direct_implant() {
                let invalid = |detail| {
                    Issue::new(
                        "unsupported_implant_edit_fit",
                        format!("edits[{index}].edit"),
                        detail,
                        false,
                    )
                };
                if saved_crystal.is_none() && !matches!(original.source, RevisionSource::Typed) {
                    return Err(invalid(
                        "Register the typed Crystal Kestrel before editing its fit implants."
                            .into(),
                    ));
                }
                crate::refine_tank::check_crystal_repair(&fit)
                    .map_err(|issue| invalid(issue.detail))?;
                let source_before = saved_crystal
                    .as_ref()
                    .and_then(|saved| saved.crystal_implants.as_ref())
                    .map(|context| context.source);
                let change = implant_library::edit_fit_implants(
                    Arc::make_mut(&mut fit),
                    edit,
                    index,
                    source_before,
                )?;
                if let Some(saved) = saved_crystal
                    && source_before == Some(crate::ImplantSource::Character)
                {
                    Arc::make_mut(saved)
                        .crystal_implants
                        .as_mut()
                        .expect("Crystal capture")
                        .source = crate::ImplantSource::Fit;
                }
                checked_hash = None;
                changes.push(change);
                continue;
            }
            if let FitEdit::ApplySavedImplantSet { profile, set_id } = edit {
                let invalid = |detail| {
                    Issue::new(
                        "unsupported_implant_set_fit",
                        format!("edits[{index}].edit"),
                        detail,
                        false,
                    )
                };
                if let Some(saved) = saved_crystal {
                    if saved.provenance.settings.implant_source != "fit" {
                        return Err(Issue::new(
                            "unsupported_implant_edit_fit",
                            format!("edits[{index}].edit"),
                            "Select Fit implants in Pyfa, commit the change and capture the saved Kestrel again before applying a set.",
                            false,
                        ));
                    }
                } else {
                    if !matches!(original.source, RevisionSource::Typed) {
                        return Err(invalid(
                            "Register the typed Crystal Kestrel or capture the saved Kestrel with Fit implants before applying a set.".into(),
                        ));
                    }
                    implant_library::normalize_crystal_kestrel(fit.as_ref().clone())
                        .map_err(|issue| invalid(issue.detail))?;
                }
                let change =
                    self.apply_saved_implant_set(Arc::make_mut(&mut fit), profile, set_id, index)?;
                checked_hash = None;
                changes.push(change);
                continue;
            }
            let booster_edit = edit.is_booster();
            only_booster_variations &= matches!(edit, FitEdit::SetBoosterVariation { .. });
            if booster_edit && original.has_captured_context() {
                return Err(Issue::new(
                    "unsupported_booster_edit",
                    format!("edits[{index}].edit"),
                    "Use the example Kestrel or Merlin from describe_environment.capacitor in this workspace for booster edits.",
                    false,
                ));
            }
            if !booster_edit && !fit.boosters.is_empty() {
                return Err(Issue::new(
                    "unsupported_booster_edit",
                    format!("edits[{index}].edit"),
                    "Remove the booster before editing other equipment on this revision.",
                    false,
                ));
            }
            if matches!(
                edit,
                FitEdit::AddFighter { .. } | FitEdit::SetFighterVariation { .. }
            ) && !typed_thanatos
            {
                return Err(Issue::new(
                    "unsupported_fighter_edit",
                    format!("edits[{index}].edit"),
                    "Register a typed Thanatos (23911) before adding a fighter or changing its variation.",
                    false,
                ));
            }
            if bounded_fighter_fit
                && !matches!(
                    edit,
                    FitEdit::AddFighter { .. }
                        | FitEdit::SetFighterVariation { .. }
                        | FitEdit::StowBayStack { .. }
                        | FitEdit::SetFighterActive { .. }
                        | FitEdit::SetFighterAbility { .. }
                        | FitEdit::SetFighterQuantity { .. }
                )
            {
                return Err(Issue::new(
                    "unsupported_fighter_edit",
                    format!("edits[{index}].edit"),
                    "This revision supports fighter edits only. Use set_fighter_quantity to resize or remove a squadron. Register a separate typed Thanatos to change its equipment.",
                    false,
                ));
            }
            let drone_limit_field = match edit {
                FitEdit::AddDrone { .. } | FitEdit::SetDroneQuantity { .. } => Some("quantity"),
                FitEdit::CloneDroneStack { .. } => Some("stack_index"),
                _ => None,
            };
            let clamped_quantity = match edit {
                FitEdit::SetFighterQuantity { quantity, .. }
                    if quantity > refine_fighters::FIRBOLG_MAX_QUANTITY =>
                {
                    Some(quantity)
                }
                _ => None,
            };
            let mut change = apply_edit(
                Arc::make_mut(&mut fit),
                index,
                edit,
                in_memory,
                &self.catalog,
                self.drone_rolls,
            )?;
            if reactive_armor_pattern.is_some()
                && let Change::Slot {
                    before: Some(before),
                    after: Some(after),
                    ..
                } = &mut change
            {
                // On this revision, the only other qualified edit changes the same hardener's state.
                before.reactive_armor_pattern = reactive_armor_pattern;
                after.reactive_armor_pattern = reactive_armor_pattern;
            }
            if crate::refine_scrambler::has_mutation(&fit) {
                crate::refine_scrambler::check_fit(&fit)?;
            }
            if let Change::Move {
                slot_index,
                to_slot_index,
                ..
            } = &change
                && let RevisionSource::Saved(saved) = &mut source
                && saved.caracal_high_order.is_some()
                && let Some(order) = &mut Arc::make_mut(saved).caracal_high_order
            {
                // Workspace edits keep the identity of the source row at every physical slot.
                order.swap(*slot_index as usize, *to_slot_index as usize);
            }
            if let Change::Cargo { before, after, .. } = &change
                && fit.ship_type_id == refine_data::KESTREL
                && let RevisionSource::Saved(saved) = &mut source
                && saved.kestrel_cargo_edits.len() <= profiles::MAX_CARGO_EDITS
                && let Some(stack) = before.as_ref().or(after.as_ref())
            {
                let before = before.as_ref().map(|s| s.quantity);
                let after = after.as_ref().map(|s| s.quantity);
                if before != after {
                    Arc::make_mut(saved)
                        .kestrel_cargo_edits
                        .push(profiles::SavedCargoEdit {
                            type_id: stack.type_id,
                            before,
                            after,
                        });
                }
            }
            if let Change::DroneMerge { source, target, .. } = &change
                && source.mutation != target.mutation
            {
                warnings.push(Issue::new(
                    "drone_mutation_replaced",
                    format!("edits[{index}].source_index"),
                    "The stacks merged. All drones now use the target stack's base type, mutaplasmid and values. See source.mutation in this merge change for the replaced roll.",
                    false,
                ));
            }
            if let Change::DroneStow { stack, .. } = &change {
                drones_in_bay += u64::from(stack.quantity);
                drone_stacks::check_total(drones_in_bay, || format!("edits[{index}].quantity"))?;
                if stack.quantity > 0 {
                    last_drone_addition = Some(index);
                }
            }
            if fit.ship_type_id == refine_data::RIFTER {
                match &change {
                    Change::Slot {
                        before: None,
                        after: Some(module),
                        ..
                    } if module.type_id == refine_data::SMALL_SHIELD_EXTENDER_I => {
                        authored_rifter_small_extender = true;
                    }
                    Change::Slot {
                        before: Some(module),
                        after: None,
                        ..
                    } if module.type_id == refine_data::SMALL_SHIELD_EXTENDER_I => {
                        authored_rifter_small_extender = false;
                    }
                    _ => (),
                }
            }
            if let Some(detail) =
                refine_data::rifter_extender_scope_issue(&fit, authored_rifter_small_extender)
            {
                return Err(Issue::new(
                    "unsupported_fit_shape",
                    format!("edits[{index}]"),
                    detail,
                    false,
                ));
            }
            if vexor_import && let Some((_, detail)) = refine_data::vexor_eft_scope_issue(&fit) {
                return Err(Issue::new(
                    "unsupported_fit_shape",
                    format!("edits[{index}]"),
                    detail,
                    false,
                ));
            }
            if let Some(requested) = clamped_quantity {
                let maximum = refine_fighters::FIRBOLG_MAX_QUANTITY;
                warnings.push(Issue::new(
                    "fighter_quantity_clamped",
                    format!("edits[{index}].quantity"),
                    format!(
                        "Requested {requested} fighters. Applied the Firbolg maximum of {maximum}."
                    ),
                    false,
                ));
            }
            checked_hash = None;
            let drone_launch = matches!(&change, Change::DroneActiveQuantity { before, after, .. }
                if after.active_quantity > before.active_quantity);
            let fighter_overage = matches!(&change, Change::Fighter {
                before: Some(before), after: Some(after), ..
            } if !before.active && after.active)
                && refine_fighters::launched_squadrons(&fit)
                    > refine_fighters::THANATOS_LIGHT_SLOTS;
            let grid_increases = powergrid_limits::increases_use(&fit, &change);
            let dominix_launch = drone_launch && fit.ship_type_id == drone_stacks::DOMINIX;
            if (drone_launch && !dominix_launch) || fighter_overage || grid_increases {
                let fit_hash = content_hash(fit.as_ref(), "fit")?.into();
                let metrics = self.all_five_fitting(&fit, fit_hash, cancellation).await?;
                check_derive_cancellation(cancellation, "edits")?;
                let metrics = fitting_metrics(&metrics);
                let issue = if drone_launch {
                    drone_stacks::bandwidth_issue(&fit, metrics, || {
                        format!("edits[{index}].active_quantity")
                    })
                } else if fighter_overage {
                    fighter_light_slots_issue(&fit, metrics, || format!("edits[{index}].active"))
                } else {
                    powergrid_limits::issue(metrics, || format!("edits[{index}].state"))
                };
                if let Some(issue) = issue {
                    if enforce_rufa_limits {
                        return Err(issue);
                    }
                    warnings.push(issue);
                }
                checked_hash = Some(fit_hash);
            }
            let growth = match (drone_limit_field, &change) {
                (Some(field), Change::DroneStack(change)) => change.after.as_ref().map(|after| {
                    (
                        field,
                        after.quantity > change.before.as_ref().map_or(0, |s| s.quantity),
                        after.active_quantity
                            > change.before.as_ref().map_or(0, |s| s.active_quantity),
                    )
                }),
                _ if dominix_launch => Some(("active_quantity", false, true)),
                _ => None,
            };
            if let Some((field, bay_increases, active_increases)) = growth
                && (bay_increases || active_increases)
            {
                let (fitting, has_empty_stack) = drone_stacks::without_empty_stacks(&fit);
                let hash = content_hash(fitting.as_ref(), "fit")?.into();
                let metrics = self.all_five_fitting(&fitting, hash, cancellation).await?;
                check_derive_cancellation(cancellation, "edits")?;
                for issue in drone_stacks::growth_issues(
                    fitting_metrics(&metrics),
                    bay_increases,
                    active_increases,
                    || format!("edits[{index}].{field}"),
                ) {
                    if enforce_rufa_limits {
                        return Err(issue);
                    }
                    warnings.push(issue);
                }
                if !has_empty_stack {
                    checked_hash = Some(hash);
                }
            }
            changes.push(change);
        }
        if fit
            .modules
            .iter()
            .any(|module| module.type_id == refine_data::COMPACT_LIGHT_LAUNCHER.id)
            && !crate::refine_fitted_ammunition::is_kestrel_variation_layout(&fit)
        {
            return Err(Issue::new(
                "unsupported_module_variation_fit",
                "edits",
                format!(
                    "The resulting fit cannot be compared with the Arbalest fitted. {} Restore that layout or remove or revert the Arbalest in the same batch.",
                    crate::refine_fitted_ammunition::KESTREL_VARIATION_LAYOUT,
                ),
                false,
            ));
        }
        if !changes.is_empty()
            && changes.iter().all(|change| match change {
                Change::ProjectedDrones {
                    projected_drones_before,
                    projected_drones_after,
                } => projected_drones_before == projected_drones_after,
                Change::ProjectedFighters {
                    projected_fighters_before,
                    projected_fighters_after,
                    ..
                } => projected_fighters_before == projected_fighters_after,
                Change::ImplantSet { added_type_ids, .. } => added_type_ids.is_empty(),
                Change::Implants {
                    implants_before,
                    implants_after,
                    source_before,
                    source_after,
                } => implants_before == implants_after && source_before == source_after,
                Change::Slot { before, after, .. }
                    if only_mutations || only_module_variations || only_module_spool =>
                {
                    before == after
                }
                Change::Booster { before, after, .. } if only_booster_variations => before == after,
                Change::DroneVariation { replacements, .. } => replacements.is_empty(),
                Change::ProjectedModule { before, after, .. } if only_projected_spool => {
                    before == after
                }
                Change::ProjectedModuleVariation { replacements, .. } => replacements.is_empty(),
                Change::FighterVariation { replacements, .. } => replacements.is_empty(),
                Change::DroneMutation(change)
                | Change::DroneRoll {
                    replacement: change,
                    ..
                } => change.before.mutation == change.after.mutation,
                Change::DroneStack(change) => matches!((&change.before, &change.after),
                    (Some(before), Some(after)) if before.quantity == after.quantity),
                Change::SystemSecurity {
                    before_system_security,
                    after_system_security,
                } => before_system_security.selected == after_system_security.selected,
                Change::PilotSecurity {
                    before_pilot_security,
                    after_pilot_security,
                } => before_pilot_security == after_pilot_security,
                _ => false,
            })
        {
            check_derive_cancellation(cancellation, "edits")?;
            return Ok(PreparedEdit {
                updated: None,
                changes,
                warnings,
            });
        }
        let fit_hash = match checked_hash {
            Some(hash) => hash,
            None => content_hash(fit.as_ref(), "fit")?.into(),
        };
        if let Some(index) = last_drone_addition {
            // A paste groups the stowed rows in one action. Its last positive
            // addition introduces or increases any resulting bay overage.
            let (fitting, has_empty_stack) = drone_stacks::without_empty_stacks(&fit);
            let hash = if has_empty_stack {
                content_hash(fitting.as_ref(), "fit")?.into()
            } else {
                fit_hash
            };
            let metrics = self.all_five_fitting(&fitting, hash, cancellation).await?;
            check_derive_cancellation(cancellation, "edits")?;
            if let Some(issue) = drone_stacks::volume_issue(
                fitting_metrics(&metrics),
                format!("edits[{index}].quantity"),
            ) {
                if enforce_rufa_limits {
                    return Err(issue);
                }
                warnings.push(issue);
            }
        }
        let tengu_racks = if let Some(racks) = original.tengu_racks {
            let metrics = self.all_five_fitting(&fit, fit_hash, cancellation).await?;
            check_derive_cancellation(cancellation, "edits")?;
            Some(tengu::Racks::new(
                fitting_metrics(&metrics),
                racks.subsystem_width,
            ))
        } else {
            None
        };
        if captured_caracal {
            crate::refine_fitted_ammunition::check_caracal(&fit, false).map_err(Issue::from)?;
        }
        let fitting_diagnostics = self
            .refresh_fitting_diagnostics(original, &fit, fit_hash, &warnings, cancellation)
            .await?;
        let updated = Revision {
            parent: base,
            import_issues: original.import_issues.clone(),
            import_warnings: original.import_warnings.clone(),
            fitting_diagnostics,
            title: original.title.clone(),
            source,
            fit,
            system_security,
            pilot_security,
            reactive_armor_pattern,
            projected_modules,
            projected_ecm,
            content_hash: fit_hash,
            authored_rifter_small_extender,
            tengu_racks,
        };
        check_derive_cancellation(cancellation, "edits")?;
        Ok(PreparedEdit {
            updated: Some(updated),
            changes,
            warnings,
        })
    }

    async fn refresh_fitting_diagnostics(
        &self,
        original: &Revision,
        fit: &Arc<Fit>,
        fit_hash: [u8; 32],
        warnings: &[Issue],
        cancellation: &CancellationToken,
    ) -> Result<Arc<[Issue]>, Issue> {
        let mut diag: Vec<Issue> = warnings.to_vec();
        let push_unique = |list: &mut Vec<Issue>, issue: Issue| {
            if !list.iter().any(|existing| existing.code == issue.code) {
                list.push(issue);
            }
        };
        if fit.modules == original.fit.modules
            && fit.drones == original.fit.drones
            && fit.fighters == original.fit.fighters
        {
            for issue in original.fitting_diagnostics.iter() {
                push_unique(&mut diag, issue.clone());
            }
            return Ok(diag.into());
        }
        let needs_grid = powergrid_limits::needs_diagnostics(fit);
        let needs_observed_drones = drone_stacks::observed_stack(fit).is_some();
        if original.fitting_diagnostics.is_empty()
            && warnings.is_empty()
            && !needs_grid
            && !needs_observed_drones
        {
            return Ok(Arc::default());
        }
        let (measurable, has_empty) = drone_stacks::without_empty_stacks(fit);
        let hash = if has_empty {
            content_hash(measurable.as_ref(), "fit")?.into()
        } else {
            fit_hash
        };
        match self.all_five_fitting(&measurable, hash, cancellation).await {
            Ok(evaluation) => {
                check_derive_cancellation(cancellation, "edits")?;
                let metrics = fitting_metrics(&evaluation);
                if let Some(issue) = powergrid_limits::diagnostic(fit, metrics) {
                    push_unique(&mut diag, issue);
                }
                if let Some(issue) = drone_stacks::bandwidth_issue(fit, metrics, || {
                    "fit.drones[0].active_quantity".into()
                }) {
                    push_unique(&mut diag, issue);
                }
                if !measurable.drones.is_empty() {
                    for issue in
                        drone_stacks::growth_issues(metrics, true, true, || "fit.drones".into())
                    {
                        push_unique(&mut diag, issue);
                    }
                }
                Ok(diag.into())
            }
            Err(err) if err.code == "cancelled" => Err(err),
            Err(_) => Ok(diag.into()),
        }
    }

    pub async fn evaluate(
        &self,
        request: EvaluateFits,
        cancellation: &CancellationToken,
    ) -> Result<EvaluationResult, Issue> {
        check_length("revisions", request.revisions.len(), MAX_VARIANTS)?;
        check_length("pilots", request.pilots.len(), PILOTS.len())?;
        if let ComparisonRequest::Capacitor {
            projected_modules, ..
        } = &request.metrics
            && projected_modules.len() > 2
        {
            return Err(Issue::new(
                "resource_limit",
                "metrics.projected_modules",
                "Supply at most two projected modules.",
                false,
            ));
        }
        if let ComparisonRequest::Bombing(options) = &request.metrics {
            options.validate().map_err(Issue::from)?;
        }
        if let ComparisonRequest::IncomingEcm {
            active_drones,
            range_m,
        } = &request.metrics
        {
            crate::refine_incoming_ecm::validate_request(*active_drones, *range_m)
                .map_err(Issue::from)?;
        }
        if let ComparisonRequest::RevisionIncomingRepair {
            spool_scale: Some(scale),
        } = request.metrics
            && !matches!(scale, 0.0 | 0.5 | 1.0)
        {
            return Err(Issue::new(
                "unsupported_spool",
                "metrics.spool_scale",
                "Use 0, 0.5 or 1 for the projected repairers' default spool scale.",
                false,
            ));
        }
        if let ComparisonRequest::IncomingTargeting { projected_modules } = &request.metrics {
            crate::refine_incoming_targeting::qualify_projections(projected_modules)
                .map_err(Issue::from)?;
        }
        if let ComparisonRequest::Graph { graph, .. } = &request.metrics {
            graph.validate().map_err(Issue::from)?;
        }
        if let ComparisonRequest::LockGraph(lock_graph) = &request.metrics {
            lock_graph.validate().map_err(Issue::from)?;
        }
        if let ComparisonRequest::EcmBurstGraph(ecm_burst_graph) = &request.metrics {
            ecm_burst_graph.validate().map_err(Issue::from)?;
        }
        if let ComparisonRequest::MobilityGraph(mobility_graph) = &request.metrics {
            mobility_graph.validate().map_err(Issue::from)?;
        }
        if let ComparisonRequest::WarpGraph(warp_graph) = &request.metrics {
            warp_graph.validate().map_err(Issue::from)?;
        }
        if let ComparisonRequest::EwarGraph(ewar_graph) = &request.metrics {
            ewar_graph.validate().map_err(Issue::from)?;
        }
        if let ComparisonRequest::ApplicationProfile(application_profile) = &request.metrics {
            application_profile.validate().map_err(Issue::from)?;
        }
        if let ComparisonRequest::Profiles {
            resistance_sweep, ..
        } = &request.metrics
        {
            if resistance_sweep.len() > crate::refine_profiles::MAX_EXTRA_LAYERS {
                return Err(Issue::new(
                    "resource_limit",
                    "metrics.resistance_sweep",
                    "Use at most 200 additional target layers.",
                    false,
                ));
            }
            crate::refine_profiles::validate_layers(resistance_sweep, "invalid_target_profile")
                .map_err(Issue::from)?;
        }
        if let ComparisonRequest::MissileGraph(missile_graph) = &request.metrics {
            missile_graph
                .validate_for(request.revisions.len() * request.pilots.len())
                .map_err(Issue::from)?;
        }
        if let ComparisonRequest::MissileTargetGraph(missile_target_graph) = &request.metrics {
            missile_target_graph
                .validate_for(request.revisions.len() * request.pilots.len())
                .map_err(Issue::from)?;
        }
        if let ComparisonRequest::FighterRangeGraph(fighter_range_graph) = &request.metrics {
            fighter_range_graph.validate().map_err(Issue::from)?;
        }
        if let ComparisonRequest::SpoolTimeGraph(spool_time_graph) = &request.metrics {
            spool_time_graph.validate().map_err(Issue::from)?;
        }
        if let ComparisonRequest::MissileTimeGraph(missile_time_graph) = &request.metrics {
            missile_time_graph.validate().map_err(Issue::from)?;
        }
        let _permit = self.comparisons.try_acquire().map_err(|_| {
            Issue::new(
                "resource_limit",
                "revisions",
                "Wait for an active comparison to finish.",
                true,
            )
        })?;
        let (revisions, fighter_target): (Vec<_>, _) = {
            let workspaces = self.lock()?;
            let workspace = workspaces.get(request.workspace)?;
            let fighter_target = match &request.metrics {
                ComparisonRequest::FighterRangeGraph(fighter_range_graph) => {
                    if let Some(id) = fighter_range_graph.target_revision {
                        let field = "metrics.target_revision";
                        let target = workspace
                            .get(&id)
                            .ok_or_else(|| unknown_revision(field.to_owned(), id))?;
                        if !fleet::supports_fighter_recipient(target) {
                            return Err(Issue::new(
                                "unsupported_graph_target",
                                field,
                                "Use a local Kestrel revision with no modules or one Small Shield Extender I.",
                                false,
                            ));
                        }
                        Some(Arc::clone(target))
                    } else {
                        None
                    }
                }
                _ => None,
            };
            let revisions = request
                .revisions
                .iter()
                .map(|id| workspace.get(id).cloned())
                .collect();
            (revisions, fighter_target)
        };
        if let ComparisonRequest::TargetDamageGraph(target_damage_graph) = &request.metrics {
            // Preserve the request-level refusal for unsupported targets. In a mixed
            // comparison the scheduler checks each source before using its cached fit.
            let has_ishtar = revisions
                .iter()
                .flatten()
                .any(|input| input.fit.ship_type_id == crate::refine_target_damage_graph::ISHTAR);
            target_damage_graph
                .validate(has_ishtar)
                .map_err(Issue::from)?;
        }
        let mut variants = self
            .compare_revisions(
                &request,
                &revisions,
                fighter_target.as_deref(),
                cancellation,
            )
            .await?;
        let mut fitting_settings: Option<ComparisonSettings> = None;
        let mut mixed_fitting_settings = false;
        // Qualified saved Heat settings match the imported preset settings in mixed batches.
        let mut rack_heat_settings = LOCAL_SETTINGS;
        let mut stock_ammunition_settings = None;
        let mut local_ammunition = false;
        // Merge only successful settings, in the caller's revision and pilot order.
        for (input, group) in revisions
            .iter()
            .zip(variants.chunks_exact(request.pilots.len()))
        {
            let Some(input) = input else { continue };
            for variant in group {
                let Variant::Complete {
                    pilot, settings, ..
                } = variant
                else {
                    continue;
                };
                match &request.metrics {
                    ComparisonRequest::Fitting => {
                        if let Some(settings) = *settings {
                            if let Some(shared) = &mut fitting_settings {
                                mixed_fitting_settings |= shared.retain_shared(settings);
                            } else {
                                fitting_settings = Some(settings.into());
                            }
                        }
                    }
                    ComparisonRequest::RackHeat {} => {
                        if let RevisionSource::Saved(source) = &input.source {
                            rack_heat_settings = source.provenance.settings;
                        }
                    }
                    ComparisonRequest::FittedAmmunition { .. } => {
                        if input.has_captured_context()
                            && let settings = input.fitting_settings(*pilot)
                            && settings.security == "nullsec"
                        {
                            stock_ammunition_settings = Some(settings);
                        } else {
                            local_ammunition = true;
                        }
                    }
                    _ => {}
                }
            }
        }
        if fitting_settings.is_some() && !mixed_fitting_settings {
            for variant in &mut variants {
                if let Variant::Complete { settings, .. } = variant {
                    *settings = None;
                }
            }
        }
        Ok(EvaluationResult {
            implementation: match &request.metrics {
                ComparisonRequest::Fitting => Implementation {
                    coverage: "Kestrel fitting, local Thanatos fitting and qualified captured rocket Caracal and Vexor fitting",
                    ..implementation()
                },
                ComparisonRequest::ShieldRepair => Implementation {
                    coverage: "Saved All 5 Crystal Kestrel shield repair with character or fit implants, including workspace revisions after applying a saved set to a Fit-source capture. Saved Pacifier shield repair with inherited or overridden pilot security",
                    ..implementation()
                },
                ComparisonRequest::Propulsion => Implementation {
                    coverage: "Saved high-security Kestrel propulsion with an active 1MN Afterburner I, online Improved Cloaking Device II and the selected Alpha or Omega pilot and implants",
                    ..implementation()
                },
                ComparisonRequest::RackHeat {} => Implementation {
                    coverage: crate::refine_rack_heat::COVERAGE,
                    ..implementation()
                },
                ComparisonRequest::FittedAmmunition { include_modifiers } => Implementation {
                    coverage: if *include_modifiers {
                        crate::refine_fitted_ammunition::MODIFIER_SCOPE
                    } else {
                        crate::refine_fitted_ammunition::COVERAGE
                    },
                    ..implementation()
                },
                ComparisonRequest::BoosterEffects | ComparisonRequest::FittedBoosterEffects => {
                    Implementation {
                        coverage: "The example All 5 Kestrel or the All 0 or All 5 Merlin railgun schedule fit with no booster, one Blue Pill Booster or AIR Overclocker Booster III",
                        ..implementation()
                    }
                }
                ComparisonRequest::Bombing(_) => Implementation {
                    coverage: crate::refine_bombing::COVERAGE,
                    ..implementation()
                },
                ComparisonRequest::C5Pulsar => Implementation {
                    coverage: "Class 5 Pulsar before and after on the example All 5 Kestrel",
                    ..implementation()
                },
                ComparisonRequest::IncomingTargeting { .. } => Implementation {
                    coverage: "Incoming scripted dampeners and target painter at 10 km on the example All 5 Kestrel",
                    ..implementation()
                },
                ComparisonRequest::RevisionIncomingRepair { .. } => Implementation {
                    coverage: "Direct Heavy Mutadaptive Remote Armor Repairer I projections on the example All 5 Kestrel",
                    ..implementation()
                },
                ComparisonRequest::RevisionIncomingTargeting {} => Implementation {
                    coverage: "Revision-owned dampeners and target painters at unset distance or 10 km on the example All 5 Kestrel",
                    ..implementation()
                },
                ComparisonRequest::IncomingEcm { .. }
                | ComparisonRequest::RevisionIncomingEcm { .. } => Implementation {
                    coverage: "Incoming ECM drone and Scarab squadron jam chance on the example All 5 Kestrel",
                    ..implementation()
                },
                ComparisonRequest::Capacitor { .. } => Implementation {
                    coverage: "Qualified Kestrel, Merlin, Vedmak and Raven capacitor schedules",
                    ..implementation()
                },
                ComparisonRequest::Profiles { .. } => Implementation {
                    coverage: "Kestrel incoming damage and target profiles",
                    ..implementation()
                },
                ComparisonRequest::Graph { graph, .. } if graph.simulated => Implementation {
                    coverage: "Kestrel simulated capacitor amount by time",
                    ..implementation()
                },
                ComparisonRequest::Graph { .. } => Implementation {
                    coverage: "Kestrel shield and capacitor graphs by charge or passive time, including Cap Recharger I online or offline for All 5 capacitor recharge by percentage",
                    ..implementation()
                },
                ComparisonRequest::EcmBurstGraph(..) => Implementation {
                    coverage: "Kestrel ECM Burst graph markers with up to two scripted scan-resolution dampeners and no drones",
                    ..implementation()
                },
                ComparisonRequest::LockGraph(..) => Implementation {
                    coverage: "Kestrel Lock Time graph by target signature",
                    ..implementation()
                },
                ComparisonRequest::MobilityGraph(..) => Implementation {
                    coverage: "Kestrel Mobility graph by time",
                    ..implementation()
                },
                ComparisonRequest::WarpGraph(..) => Implementation {
                    coverage: "Kestrel Warp Time graph by distance",
                    ..implementation()
                },
                ComparisonRequest::EwarGraph(..) => Implementation {
                    coverage: "Kestrel Electronic Warfare Stats by distance",
                    ..implementation()
                },
                ComparisonRequest::ApplicationProfile(..) => Implementation {
                    coverage: "Kestrel missile Application Profile",
                    ..implementation()
                },
                ComparisonRequest::MissileGraph(..) => Implementation {
                    coverage: "Kestrel applied missile range graph",
                    ..implementation()
                },
                ComparisonRequest::MissileTargetGraph(..) => Implementation {
                    coverage: "Kestrel missile DPS, volley and inflicted damage by target speed or signature at independently held distance and time",
                    ..implementation()
                },
                ComparisonRequest::FighterRangeGraph(..) => Implementation {
                    coverage: "Thanatos Firbolg Damage Stats by range against a registered All 0 or All 5 Kestrel, bare or with one Small Shield Extender I. The default is a bare All 5 Kestrel.",
                    ..implementation()
                },
                ComparisonRequest::TargetDamageGraph(..) => Implementation {
                    coverage: "All 5 Ishtar Ogre II, Stormbringer Vorton and Vedmak Damage Stats distance markers, including Vedmak local spool cycles, against the two recorded target geometries",
                    ..implementation()
                },
                ComparisonRequest::SpoolTimeGraph(..) => Implementation {
                    coverage: "Vedmak Damage Stats spool time markers, stationary target at 10 km",
                    ..implementation()
                },
                ComparisonRequest::MissileTimeGraph(..) => Implementation {
                    coverage: "Kestrel missile damage, volley and DPS by time",
                    ..implementation()
                },
            },
            workspace: request.workspace,
            settings: fitting_settings.unwrap_or_else(|| {
                match &request.metrics {
                    ComparisonRequest::Fitting | ComparisonRequest::Profiles { .. } => SETTINGS,
                    ComparisonRequest::ShieldRepair | ComparisonRequest::Propulsion => Settings {
                        implant_source: "per_revision",
                        ..LOCAL_SETTINGS
                    },
                    ComparisonRequest::Bombing(options) => Settings {
                        security: match options.security {
                            crate::refine_bombing::Space::Hisec => "hisec",
                            crate::refine_bombing::Space::Wspace => "wspace",
                        },
                        incoming_damage_weights: options.weights(),
                        ..LOCAL_SETTINGS
                    },
                    ComparisonRequest::C5Pulsar => model::Settings {
                        security: "wspace",
                        ..LOCAL_SETTINGS
                    },
                    ComparisonRequest::Capacitor {
                        factor_reload,
                        spool,
                        ..
                    } => model::Settings {
                        factor_reload: *factor_reload,
                        spool: *spool,
                        spool_scale: if spool.is_none() {
                            LOCAL_SETTINGS.spool_scale
                        } else {
                            None
                        },
                        ..LOCAL_SETTINGS
                    },
                    ComparisonRequest::FighterRangeGraph(fighter_range_graph, ..) => {
                        model::Settings {
                            factor_reload: fighter_range_graph.factor_reload,
                            ..LOCAL_SETTINGS
                        }
                    }
                    ComparisonRequest::RevisionIncomingRepair { spool_scale } => Settings {
                        spool_scale: Some(spool_scale.unwrap_or(1.0)),
                        ..LOCAL_SETTINGS
                    },
                    ComparisonRequest::RackHeat {} => rack_heat_settings,
                    ComparisonRequest::FittedAmmunition { .. } => {
                        match (stock_ammunition_settings, local_ammunition) {
                            (Some(_), true) => Settings {
                                security: "per_revision",
                                implant_source: "per_revision",
                                ..LOCAL_SETTINGS
                            },
                            (Some(settings), false) => settings,
                            (None, _) => LOCAL_SETTINGS,
                        }
                    }
                    ComparisonRequest::BoosterEffects
                    | ComparisonRequest::FittedBoosterEffects
                    | ComparisonRequest::IncomingEcm { .. }
                    | ComparisonRequest::RevisionIncomingEcm { .. }
                    | ComparisonRequest::IncomingTargeting { .. }
                    | ComparisonRequest::RevisionIncomingTargeting {}
                    | ComparisonRequest::Graph { .. }
                    | ComparisonRequest::EcmBurstGraph(..)
                    | ComparisonRequest::LockGraph(..)
                    | ComparisonRequest::MobilityGraph(..)
                    | ComparisonRequest::WarpGraph(..)
                    | ComparisonRequest::EwarGraph(..)
                    | ComparisonRequest::MissileGraph(..)
                    | ComparisonRequest::MissileTargetGraph(..)
                    | ComparisonRequest::SpoolTimeGraph(..)
                    | ComparisonRequest::TargetDamageGraph(..)
                    | ComparisonRequest::MissileTimeGraph(..)
                    | ComparisonRequest::ApplicationProfile(..) => LOCAL_SETTINGS,
                }
                .into()
            }),
            requested_metrics: request.metrics,
            variants,
        })
    }

    async fn evaluate_saved_propulsion(
        &self,
        revision: &Revision,
        pilot: ScheduledPilot,
        cancellation: &CancellationToken,
    ) -> Result<Arc<ComparisonMetrics>, Issue> {
        let context = revision
            .propulsion_context()
            .ok_or_else(|| captured_propulsion_scope("metrics"))?;
        let (fit, hash) = if context.applicable_implants.is_empty() {
            (revision.fit.clone(), revision.content_hash)
        } else {
            let mut fit = (*revision.fit).clone();
            fit.implants = context
                .applicable_implants
                .iter()
                .map(|row| crate::FitImplant {
                    type_id: row.type_id,
                    active: Some(row.active),
                })
                .collect();
            let hash = content_hash(&fit, "fit")?.into();
            (Arc::new(fit), hash)
        };
        self.scheduler
            .evaluate(
                fit,
                hash,
                pilot,
                ComparisonRequest::Propulsion,
                cancellation,
            )
            .await
    }

    async fn evaluate_saved_shield_repair(
        &self,
        revision: &Revision,
        pilot: ScheduledPilot,
        cancellation: &CancellationToken,
    ) -> Result<Arc<ComparisonMetrics>, Issue> {
        let ScheduledPilot::Saved { scenario, .. } = pilot else {
            return Err(Issue::new(
                "unsupported_pilot",
                "pilots",
                "Use captured for saved shield repair.",
                false,
            ));
        };
        if let Some(captured) = revision.captured_pacifier() {
            let effective = revision
                .pilot_security
                .r#override
                .unwrap_or(captured.character);
            return self
                .local_fitting(
                    revision.fit.clone(),
                    revision.content_hash,
                    (*scenario).clone(),
                    LocalFitMetrics::ShieldRepair,
                    scheduler::LocalAdjustments {
                        pilot_security: Some(refine_core::FitSecStatus::from_f64_clamped(
                            effective,
                        )),
                        ..Default::default()
                    },
                    cancellation,
                )
                .await;
        }
        let context = revision
            .crystal_implants()
            .expect("qualified Crystal capture");
        let mut scenario = (*scenario).clone();
        // The private evaluator accepts an effective fit-local list. Preserve the
        // original lists and selected source on the workspace revision.
        scenario.implant_source = crate::ImplantSource::Fit;
        scenario.pilot.skill_levels.clear();
        let (fit, hash) = if context.source == crate::ImplantSource::Character {
            let mut fit = (*revision.fit).clone();
            fit.implants.clone_from(&context.character_implants);
            let hash = content_hash(&fit, "fit")?.into();
            (Arc::new(fit), hash)
        } else {
            (revision.fit.clone(), revision.content_hash)
        };
        self.local_fitting(
            fit,
            hash,
            scenario,
            LocalFitMetrics::ShieldRepair,
            Default::default(),
            cancellation,
        )
        .await
    }

    pub fn release(&self, request: ReleaseWorkspace) -> Result<ReleaseResult, Issue> {
        let revisions = self
            .lock()?
            .entries
            .remove(&request.workspace)
            .ok_or_else(|| unknown_workspace(request.workspace))?;
        Ok(ReleaseResult {
            workspace: request.workspace,
            released_revisions: revisions.len(),
        })
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Workspaces>, Issue> {
        self.workspaces.lock().map_err(|_| {
            Issue::new(
                "workspace_error",
                "workspace",
                "Workspace storage is unavailable.",
                false,
            )
        })
    }
}

fn implementation() -> Implementation {
    Implementation {
        schema_version: 2,
        rufa_version: VERSION,
        evaluator: "refine",
        refine_revision: REFINE_REVISION,
        pyfa: PYFA_BUILD,
        coverage: "Kestrel single-ship preview",
        validation_status: "validated",
    }
}

#[derive(Default)]
struct Workspaces {
    next_workspace: u64,
    next_revision: u64,
    entries: HashMap<u64, HashMap<u64, Arc<Revision>>>,
}

struct PreparedEdit {
    updated: Option<Revision>,
    changes: Vec<Change>,
    warnings: Vec<Issue>,
}

struct ParsedImport {
    revision: Revision,
    issues: Vec<Issue>,
    warnings: Vec<Issue>,
    eft_rack_observations: Option<Arc<EftRackObservations>>,
    tengu_subsystem_width: Option<usize>,
}

impl ParsedImport {
    fn new(revision: Revision, issues: Vec<Issue>) -> Self {
        Self {
            revision,
            issues,
            warnings: Vec::new(),
            eft_rack_observations: None,
            tengu_subsystem_width: None,
        }
    }
}

struct CompletedImport {
    revision: Revision,
    diagnostics: Vec<Issue>,
    eft_rack_observations: Option<Arc<EftRackObservations>>,
}

impl Workspaces {
    fn publish_import(
        &mut self,
        workspace: Option<u64>,
        input: usize,
        parsed: Result<CompletedImport, Issue>,
    ) -> Imported {
        match parsed.and_then(|parsed| {
            let issues = parsed.revision.import_issues.clone();
            let warnings = parsed.revision.import_warnings.to_vec();
            let revision = self.insert(
                workspace.expect("a successful parse has a workspace"),
                parsed.revision,
            )?;
            Ok(if issues.is_empty() {
                Imported::Accepted {
                    input,
                    revision,
                    warnings,
                    fitting_diagnostics: parsed.diagnostics,
                    eft_rack_observations: parsed.eft_rack_observations,
                }
            } else {
                Imported::Partial {
                    input,
                    revision,
                    issues: issues.to_vec(),
                    warnings,
                    fitting_diagnostics: parsed.diagnostics,
                    eft_rack_observations: parsed.eft_rack_observations,
                }
            })
        }) {
            Ok(imported) => imported,
            Err(issue) => Imported::Rejected { input, issue },
        }
    }

    fn fork(&mut self, workspace: u64, base: u64) -> Result<(u64, RevisionView), Issue> {
        let original = self.revision(workspace, base, "base")?;
        let revision = Revision {
            parent: Some(base),
            import_issues: original.import_issues.clone(),
            import_warnings: original.import_warnings.clone(),
            fitting_diagnostics: original.fitting_diagnostics.clone(),
            title: original.title.clone(),
            source: original.source.clone(),
            fit: original.fit.clone(),
            system_security: original.system_security,
            pilot_security: original.pilot_security,
            reactive_armor_pattern: original.reactive_armor_pattern,
            projected_modules: original.projected_modules.clone(),
            projected_ecm: original.projected_ecm.clone(),
            content_hash: original.content_hash,
            authored_rifter_small_extender: original.authored_rifter_small_extender,
            tengu_racks: original.tengu_racks,
        };
        let destination = self.select(None)?;
        // A newly allocated workspace has room for its first revision.
        let view = self.insert(destination, revision)?;
        Ok((destination, view))
    }

    fn select(&mut self, workspace: Option<u64>) -> Result<u64, Issue> {
        if let Some(workspace) = workspace {
            self.get(workspace)?;
            return Ok(workspace);
        }
        if self.entries.len() >= MAX_WORKSPACES {
            return Err(Issue::new(
                "resource_limit",
                "workspace",
                "Release a workspace first.",
                true,
            ));
        }
        self.next_workspace += 1;
        self.entries.insert(self.next_workspace, HashMap::new());
        Ok(self.next_workspace)
    }

    fn get(&self, workspace: u64) -> Result<&HashMap<u64, Arc<Revision>>, Issue> {
        self.entries
            .get(&workspace)
            .ok_or_else(|| unknown_workspace(workspace))
    }

    fn revision(&self, workspace: u64, revision: u64, field: &str) -> Result<Arc<Revision>, Issue> {
        self.get(workspace)?
            .get(&revision)
            .cloned()
            .ok_or_else(|| unknown_revision(field, revision))
    }

    fn insert(&mut self, workspace: u64, revision: Revision) -> Result<RevisionView, Issue> {
        let revisions = self
            .entries
            .get_mut(&workspace)
            .ok_or_else(|| unknown_workspace(workspace))?;
        if revisions.len() >= MAX_REVISIONS {
            return Err(Issue::new(
                "resource_limit",
                "workspace",
                "Use a workspace with room for a new revision.",
                true,
            ));
        }
        self.next_revision += 1;
        let view = revision.view(self.next_revision);
        revisions.insert(self.next_revision, Arc::new(revision));
        Ok(view)
    }
}

struct Revision {
    parent: Option<u64>,
    // Omissions belong to the original import, even after edits or a workspace fork.
    import_issues: Arc<[Issue]>,
    import_warnings: Arc<[Issue]>,
    fitting_diagnostics: Arc<[Issue]>,
    title: Arc<str>,
    source: RevisionSource,
    fit: Arc<Fit>,
    system_security: Option<crate::SystemSecurity>,
    pilot_security: pilot_security::FitSelection,
    reactive_armor_pattern: Option<ReactiveArmorPattern>,
    projected_modules: Vec<crate::refine_incoming_targeting::ModuleProjection>,
    projected_ecm: crate::refine_incoming_ecm::Sources,
    // Physical fit only. Targeting and ECM key their projection inputs separately.
    content_hash: [u8; 32],
    // An imported small extender keeps its earlier editing scope until it is replaced.
    authored_rifter_small_extender: bool,
    tengu_racks: Option<tengu::Racks>,
}

#[derive(Clone)]
enum RevisionSource {
    Eft(Arc<str>),
    EftCfg(Arc<str>),
    EftCfgFile {
        raw: Arc<str>,
        notes: Option<Arc<str>>,
    },
    Dna(Arc<str>),
    Xml(Arc<str>),
    XmlFile {
        raw: Arc<str>,
        notes: Arc<str>,
    },
    Esi {
        raw: Arc<str>,
        notes: Option<Arc<str>>,
    },
    Created,
    Typed,
    Purchase(Arc<purchase_revision::PurchaseRevisionSource>),
    Saved(Arc<SavedSource>),
    Live(Arc<live_mcp::LiveSource>),
}

fn captured_caracal_read_scope(field: &str) -> Issue {
    Issue::new(
        "unsupported_capture_scope",
        field,
        "Call evaluate_fits with the captured pilot and fitted_ammunition for the high rack. Fitting also supports high-security Caracal captures with fit implants and default Caracals fitted with Rocket Launcher I.",
        false,
    )
}

fn captured_vexor_read_scope(field: &str) -> Issue {
    Issue::new(
        "unsupported_capture_scope",
        field,
        "Use evaluate_fits with fitting metrics and the captured pilot for a captured Vexor.",
        false,
    )
}

fn captured_propulsion_scope(field: &str) -> Issue {
    Issue::new(
        "unsupported_capture_scope",
        field,
        "Use capture_fit with propulsion=true and evaluate_fits with metrics.kind propulsion and the captured pilot. Change the saved loadout in Pyfa and capture again.",
        false,
    )
}

fn check_capture_cancelled(cancellation: Option<&CancellationToken>) -> Result<(), Issue> {
    if cancellation.is_some_and(CancellationToken::is_cancelled) {
        return Err(Issue::new(
            "cancelled",
            "profile",
            "Saved fit capture was cancelled.",
            true,
        ));
    }
    Ok(())
}

fn live_kestrel_heat_scope(field: &str) -> Issue {
    Issue::new(
        "unsupported_capture_scope",
        field,
        "Use evaluate_fits with rack_heat and the captured pilot for live Kestrel Heat. Apply overload or Undo in Pyfa before capturing the new state.",
        false,
    )
}

fn live_crystal_scope(field: &str) -> Issue {
    Issue::new(
        "unsupported_capture_scope",
        field,
        "Use evaluate_fits with shield_repair and the captured pilot for the live Crystal Kestrel. Change implant source or undo in Pyfa and capture again.",
        false,
    )
}

fn owned_ecm_scope(
    sources: &crate::refine_incoming_ecm::Sources,
    field: impl Into<String>,
) -> Issue {
    if !sources.fighters.is_empty() {
        return Issue::new(
            "unsupported_owned_fighter_projection",
            field,
            "Use revision_incoming_ecm to compare projected Scarabs. For other actions choose the unprojected parent or remove all projected squadrons and drones first.",
            false,
        );
    }
    Issue::new(
        "unsupported_owned_drone_projection",
        field,
        "Use revision_incoming_ecm to compare the stored drones. For other actions use the unprojected parent or remove_projected_drones in a child revision.",
        false,
    )
}

fn owned_targeting_scope(field: impl Into<String>) -> Issue {
    Issue::new(
        "unsupported_owned_targeting_projection",
        field,
        "Use revision_incoming_repair for stored armor repairers or revision_incoming_targeting for dampeners and painters. For this action, use the unprojected parent or remove the projected modules in a child revision.",
        false,
    )
}

fn live_projected_targeting_scope(field: &str) -> Issue {
    Issue::new(
        "unsupported_capture_scope",
        field,
        "Compare this read-only live revision with revision_incoming_targeting and the captured pilot. Change the projection in Pyfa and capture again.",
        false,
    )
}

impl Revision {
    fn modules_with_slots(&self) -> impl Iterator<Item = (Slot, &Module)> {
        let slot = if matches!(self.source, RevisionSource::Purchase(_)) {
            purchase_revision::purchase_module_slot
        } else {
            module_slot
        };
        self.fit
            .modules
            .iter()
            .map(move |module| (slot(module), module))
    }

    fn modules_in_export_order(&self) -> Vec<(Slot, &Module)> {
        let mut admitted: Vec<_> = self.modules_with_slots().collect();
        let saved_positions = match &self.source {
            // PurchaseDraft reads in saved position order and replaces modules in place.
            RevisionSource::Purchase(_) => return admitted,
            // The desktop adapter walks fit.modules in Pyfa position order.
            RevisionSource::Live(_) => return admitted,
            RevisionSource::Saved(saved) => Some(&saved.module_positions),
            _ => None,
        };
        // Training plans and fitting XML visit physical positions in Pyfa list order.
        admitted.sort_unstable_by_key(|(slot, module)| {
            let index = module
                .slot_index
                .expect("workspace module has a rack position");
            saved_positions.map_or((0, ordinary_rack_order(*slot), index), |positions| {
                positions.export_order(*slot, index)
            })
        });
        admitted
    }

    fn is_nonstrict_saved_capture(&self) -> bool {
        matches!(&self.source, RevisionSource::Saved(source) if !source.provenance.settings.strict_skill_levels)
    }

    fn nonstrict_capture_scope(field: &str) -> Issue {
        Issue::new(
            "unsupported_captured_settings",
            field,
            "Use evaluate_fits with fitting metrics and the captured pilot for this saved Kestrel with Strict Skill Levels disabled.",
            false,
        )
    }

    fn check_export_context(&self) -> Result<(), Issue> {
        if self.propulsion_context().is_some() {
            return Err(captured_propulsion_scope("revision"));
        }
        self.check_no_owned_targeting("revision")?;
        if self.is_live_kestrel_heat() {
            return Err(live_kestrel_heat_scope("revision"));
        }
        Ok(())
    }

    fn check_shared_export_guards(&self) -> Result<(), Issue> {
        if self.is_live_crystal() {
            return Err(live_crystal_scope("revision"));
        }
        if self.captured_pacifier().is_some() {
            return Err(pilot_security::capture_scope("revision"));
        }
        if self.crystal_implants().is_some() {
            return Err(Issue::new(
                "unsupported_capture_scope",
                "revision",
                "Use evaluate_fits to compare the saved Crystal Kestrel.",
                false,
            ));
        }
        if !self.fit.boosters.is_empty() {
            return Err(Issue::new(
                "unsupported_export_equipment",
                "revision",
                "Remove the booster on a child before exporting. Use the existing revision to preserve its selected effects and state.",
                false,
            ));
        }
        Ok(())
    }

    fn export_origin(&self) -> dna::ExportOrigin<'_> {
        match &self.source {
            RevisionSource::Saved(saved) => dna::ExportOrigin::Saved(&saved.module_positions),
            RevisionSource::Live(_) if self.is_captured_caracal() => {
                dna::ExportOrigin::RocketCaracal
            }
            RevisionSource::Eft(_) | RevisionSource::Dna(_) | RevisionSource::Esi { .. }
                if self.fit.ship_type_id == refine_data::CARACAL =>
            {
                dna::ExportOrigin::RocketCaracal
            }
            _ => dna::ExportOrigin::Ordinary,
        }
    }

    fn esi_export_notes(&self) -> Result<&str, Issue> {
        match &self.source {
            RevisionSource::Saved(saved) => saved.export_notes(),
            RevisionSource::Esi { notes, .. } => Ok(notes.as_deref().unwrap_or_default()),
            _ => Ok(""),
        }
    }

    fn check_no_owned_targeting(&self, field: &str) -> Result<(), Issue> {
        if self.is_live_projected_targeting() {
            Err(live_projected_targeting_scope(field))
        } else if !self.projected_ecm.is_empty() {
            Err(owned_ecm_scope(&self.projected_ecm, field))
        } else if self.projected_modules.is_empty() {
            Ok(())
        } else {
            Err(owned_targeting_scope(field))
        }
    }

    fn check_calculation_origin(&self) -> Result<(), Issue> {
        self.check_no_owned_targeting("revision")?;
        if self.captured_pacifier().is_some() {
            return Err(pilot_security::capture_scope("revision"));
        }
        if self.propulsion_context().is_some() {
            return Err(captured_propulsion_scope("revision"));
        }
        if self.is_nonstrict_saved_capture() {
            return Err(Self::nonstrict_capture_scope("revision"));
        }
        if self.is_live_kestrel_heat() {
            return Err(live_kestrel_heat_scope("revision"));
        }
        if self.is_live_crystal() {
            return Err(live_crystal_scope("revision"));
        }
        if self.is_captured_caracal() {
            return Err(captured_caracal_read_scope("revision"));
        }
        if self.is_captured_vexor() {
            return Err(captured_vexor_read_scope("revision"));
        }
        if self.crystal_implants().is_some() {
            return Err(Issue::new(
                "unsupported_capture_scope",
                "revision",
                "Use evaluate_fits with shield_repair for the saved Crystal Kestrel.",
                false,
            ));
        }
        if matches!(self.source, RevisionSource::Purchase(_)) {
            return Err(Issue::new(
                "unsupported_calculation_origin",
                "revision",
                "Use estimate_fit_price or MultiBuy export for an optimized purchase revision.",
                false,
            ));
        }
        Ok(())
    }

    fn has_captured_context(&self) -> bool {
        matches!(
            self.source,
            RevisionSource::Saved(_) | RevisionSource::Live(_)
        )
    }

    fn is_typed_thanatos(&self) -> bool {
        matches!(self.source, RevisionSource::Typed)
            && self.fit.ship_type_id == refine_fighters::THANATOS
    }

    fn is_captured_caracal(&self) -> bool {
        self.fit.ship_type_id == refine_data::CARACAL && self.has_captured_context()
    }

    fn is_captured_vexor(&self) -> bool {
        self.fit.ship_type_id == refine_data::VEXOR && self.has_captured_context()
    }

    fn is_live_kestrel_heat(&self) -> bool {
        match &self.source {
            RevisionSource::Live(source) => source.kestrel_heat,
            _ => false,
        }
    }

    fn is_live_crystal(&self) -> bool {
        match &self.source {
            RevisionSource::Live(source) => source.crystal_implants.is_some(),
            _ => false,
        }
    }

    fn is_live_projected_targeting(&self) -> bool {
        match &self.source {
            RevisionSource::Live(source) => source.projected_targeting,
            _ => false,
        }
    }

    fn check_local_source(&self) -> Result<(), Issue> {
        if self.propulsion_context().is_none() && self.captured_pacifier().is_none() {
            self.check_calculation_origin()?;
        }
        if !self.has_captured_context() {
            return Ok(());
        }
        Err(Issue::new(
            "unsupported_local_revision",
            "revision",
            "Use evaluate_fits for a captured revision and its Pyfa settings.",
            false,
        ))
    }

    fn captured_pacifier(&self) -> Option<pilot_security::Captured> {
        match &self.source {
            RevisionSource::Saved(source) => source.pacifier,
            _ => None,
        }
    }

    fn pacifier_status(&self) -> Option<pilot_security::Resolved> {
        self.captured_pacifier()
            .map(|c| pilot_security::resolved(c.character, self.pilot_security))
    }

    fn crystal_implants(&self) -> Option<&CrystalImplantContext> {
        match &self.source {
            RevisionSource::Saved(saved) => saved.crystal_implants.as_ref(),
            RevisionSource::Live(source) => source.crystal_implants.as_ref(),
            _ => None,
        }
    }

    fn propulsion_context(&self) -> Option<&CapturedPropulsionContext> {
        match &self.source {
            RevisionSource::Saved(saved) => saved.propulsion.as_ref(),
            _ => None,
        }
    }

    fn has_saved_hisec_fit_implants(&self) -> bool {
        matches!(self.source, RevisionSource::Saved(_)) && self.has_captured_hisec_fit_implants()
    }

    fn has_captured_hisec_fit_implants(&self) -> bool {
        let settings = self.fitting_settings(PilotPreset::Captured);
        settings.security == "hisec" && settings.implant_source == "fit"
    }

    fn saved_missile_time_source(&self) -> bool {
        self.has_saved_hisec_fit_implants()
            && self.fit.ship_type_id == refine_data::KESTREL
            && !self
                .fit
                .modules
                .iter()
                .any(|m| m.type_id == refine_data::WEBIFIER_II)
    }

    fn resolve_profiles(
        &self,
        metrics: ComparisonRequest,
    ) -> Result<(ComparisonRequest, Option<combat_profiles::ResolvedProfiles>), Issue> {
        if matches!(metrics, ComparisonRequest::RevisionIncomingEcm { .. }) {
            if !matches!(self.source, RevisionSource::Typed | RevisionSource::Eft(_)) {
                return Err(Issue::new(
                    "unsupported_incoming_ecm_revision",
                    "revision",
                    "Import or register the example Kestrel in a workspace.",
                    false,
                ));
            }
            if !self.projected_modules.is_empty() {
                return Err(owned_targeting_scope("revision"));
            }
            // A plain parent or one explicit Hornet stack shares the existing
            // temporary measurement and its cache key.
            let resolved = match (
                &self.projected_ecm.drones,
                self.projected_ecm.fighters.is_empty(),
            ) {
                (None, true) => ComparisonRequest::IncomingEcm {
                    active_drones: 0,
                    range_m: 0.0,
                },
                (
                    Some(crate::refine_incoming_ecm::ProjectedDrones {
                        type_id: crate::refine_incoming_ecm::HORNET_EC_300,
                        active_drones,
                        range_m: Some(range_m),
                    }),
                    true,
                ) => ComparisonRequest::IncomingEcm {
                    active_drones: *active_drones,
                    range_m: *range_m,
                },
                _ => ComparisonRequest::RevisionIncomingEcm {
                    sources: self.projected_ecm.clone(),
                },
            };
            return Ok((resolved, None));
        }
        if !self.projected_ecm.is_empty() {
            return Err(owned_ecm_scope(&self.projected_ecm, "revision"));
        }
        if matches!(metrics, ComparisonRequest::Propulsion) {
            return Ok((metrics, None));
        }
        if self.reactive_armor_pattern.is_some() {
            return Err(reactive_armor_pattern_scope());
        }
        if let ComparisonRequest::Bombing(options) = &metrics {
            if !matches!(self.source, RevisionSource::Typed | RevisionSource::Eft(_))
                || self.system_security.is_some()
            {
                return Err(Issue::new(
                    "unsupported_bombing_revision",
                    "revision",
                    "Use a registered or EFT-imported fit without a saved security override. Select hisec or wspace in metrics.security.",
                    false,
                ));
            }
            let projections = projected_targeting::calculation(&self.projected_modules);
            options
                .check_projections(&projections)
                .map_err(Issue::from)?;
            let plain = self.projected_modules.is_empty()
                && options.security == crate::refine_bombing::Space::Hisec;
            let bare_dominix = self.fit.ship_type_id == drone_stacks::DOMINIX
                && self.fit.modules.is_empty()
                && self.fit.unsupported_equipment(false).is_none();
            if !(plain && (fleet::supports_fighter_recipient(self) || bare_dominix)
                || crate::refine_environment::check_kestrel(&self.fit).is_ok())
            {
                return Err(Issue::new(
                    "unsupported_bombing_fit",
                    "revision",
                    "Use the capacitor example Kestrel. In high security without projections, you can also register a bare Dominix (645) or use a bare Kestrel or one with only a Small Shield Extender I.",
                    false,
                ));
            }
            return Ok((metrics, None));
        }
        let repair = self
            .projected_modules
            .first()
            .is_some_and(|row| row.is_repair());
        if matches!(metrics, ComparisonRequest::RevisionIncomingRepair { .. }) {
            if !matches!(self.source, RevisionSource::Typed | RevisionSource::Eft(_)) {
                return Err(Issue::new(
                    "unsupported_incoming_repair_revision",
                    "revision",
                    "Register the charged capacitor Kestrel or import it from EFT before comparing projected armor repair.",
                    false,
                ));
            }
            if !self.projected_modules.is_empty() && !repair {
                return Err(owned_targeting_scope("revision"));
            }
            return Ok((metrics, None));
        }
        if matches!(metrics, ComparisonRequest::RevisionIncomingTargeting {}) {
            if repair {
                return Err(owned_targeting_scope("revision"));
            }
            if !matches!(self.source, RevisionSource::Typed | RevisionSource::Eft(_))
                && !self.is_live_projected_targeting()
            {
                return Err(Issue::new(
                    "unsupported_incoming_targeting_revision",
                    "revision",
                    "Import the charged capacitor Kestrel from EFT, register it or capture its visible Projected pane before evaluating revision targeting.",
                    false,
                ));
            }
            return Ok((metrics, None));
        }
        if !self.projected_modules.is_empty() {
            return match metrics {
                ComparisonRequest::IncomingTargeting { .. } => Err(Issue::new(
                    "conflicting_targeting_projections",
                    "metrics.projected_modules",
                    "Use revision_incoming_targeting for the stored targeting rows or revision_incoming_repair for stored armor repairers.",
                    false,
                )),
                _ => Err(owned_targeting_scope("revision")),
            };
        }
        if self.is_live_crystal() {
            return if matches!(metrics, ComparisonRequest::ShieldRepair) {
                Ok((metrics, None))
            } else {
                Err(live_crystal_scope("metrics"))
            };
        }
        if self.is_live_kestrel_heat() {
            return if matches!(metrics, ComparisonRequest::RackHeat {}) {
                Ok((metrics, None))
            } else {
                Err(live_kestrel_heat_scope("metrics"))
            };
        }
        if self.is_captured_vexor() {
            return if matches!(metrics, ComparisonRequest::Fitting) {
                Ok((metrics, None))
            } else {
                Err(captured_vexor_read_scope("metrics"))
            };
        }
        if matches!(
            metrics,
            ComparisonRequest::FittedAmmunition {
                include_modifiers: true
            }
        ) && !matches!(self.source, RevisionSource::Eft(_))
        {
            return Err(Issue::new(
                "unsupported_fitted_modifiers_revision",
                "revision",
                crate::refine_fitted_ammunition::MODIFIER_SCOPE,
                false,
            ));
        }
        if self.is_captured_caracal() {
            return match metrics {
                ComparisonRequest::FittedAmmunition { .. } => Ok((metrics, None)),
                ComparisonRequest::Fitting
                    if self.fitting_settings(PilotPreset::Captured).security == "hisec"
                        || !self.fit.modules.is_empty() =>
                {
                    Ok((metrics, None))
                }
                _ => Err(captured_caracal_read_scope("metrics")),
            };
        }
        if matches!(&metrics, ComparisonRequest::FittedAmmunition { .. }) {
            if let RevisionSource::Saved(source) = &self.source
                && self.fit.ship_type_id == refine_data::KESTREL
            {
                if !source.kestrel_local_settings {
                    return Err(Issue::new(
                        "unsupported_fitted_ammunition_settings",
                        "fit.settings",
                        "Capture the high-security Kestrel with fit implants, default combat profiles, Factor Reload and global overrides off, and combat_profiles=true.",
                        false,
                    ));
                }
                return Ok((metrics, None));
            }
            let eligible = if self.fit.ship_type_id == refine_data::CARACAL {
                matches!(
                    &self.source,
                    RevisionSource::Created
                        | RevisionSource::Eft(_)
                        | RevisionSource::Dna(_)
                        | RevisionSource::Esi { .. }
                )
            } else {
                matches!(&self.source, RevisionSource::Eft(_))
            };
            if !eligible {
                return Err(Issue::new(
                    "unsupported_fitted_ammunition_revision",
                    "revision",
                    "Import a qualified Kestrel EFT or rocket Caracal, create a Caracal, use capture_fit with combat_profiles=true for a saved Kestrel or Caracal, or use capture_live_fit for a qualified active Caracal.",
                    false,
                ));
            }
        }
        if let RevisionSource::Saved(source) = &self.source {
            if matches!(&metrics, ComparisonRequest::RackHeat {}) {
                if !source.kestrel_local_settings {
                    return Err(Issue::new(
                        "unsupported_rack_heat_settings",
                        "fit.settings",
                        "Capture the high-security Kestrel with fit implants, default combat profiles, Factor Reload off and combat_profiles=true.",
                        false,
                    ));
                }
                crate::refine_rack_heat::check_saved_fit(&self.fit).map_err(Issue::from)?;
                return Ok((metrics, None));
            }
            if source.captured_overheat {
                return Err(Issue::new(
                    "unsupported_capture_scope",
                    "metrics",
                    "Use rack_heat or fitted_ammunition with the captured pilot for a qualified saved overheated Kestrel.",
                    false,
                ));
            }
        }
        if matches!(&metrics, ComparisonRequest::RackHeat {}) && self.has_captured_context() {
            return Err(Issue::new(
                "unsupported_rack_heat_revision",
                "revision",
                "Import the three-launcher Kestrel EFT, or capture a qualified saved or live three-launcher Kestrel.",
                false,
            ));
        }
        if matches!(&metrics, ComparisonRequest::ShieldRepair) {
            return if self.crystal_implants().is_some() || self.captured_pacifier().is_some() {
                Ok((metrics, None))
            } else {
                Err(Issue::new(
                    "unsupported_capture_scope",
                    "metrics",
                    "Capture a saved Crystal Kestrel with crystal_implants=true or a Pacifier with combat_profiles=true.",
                    false,
                ))
            };
        }
        if self.is_nonstrict_saved_capture() && matches!(metrics, ComparisonRequest::Fitting) {
            return Ok((metrics, None));
        }
        self.check_calculation_origin()?;
        if matches!(
            &metrics,
            ComparisonRequest::Profiles {
                include_ship_geometry: true,
                ..
            }
        ) && (self.has_captured_context()
            || !(fleet::supports_fighter_recipient(self)
                || (!report::has_mwd(&self.fit) && report::validate_fit(&self.fit).is_ok())))
        {
            return Err(Issue::new(
                "unsupported_ship_geometry",
                "metrics.include_ship_geometry",
                "Use a non-captured Kestrel, bare, with one Small Shield Extender I or supported Light Missile Launcher I, or from describe_environment.capacitor.example_eft.",
                false,
            ));
        }
        if matches!(&metrics, ComparisonRequest::FighterRangeGraph(..)) && !self.is_typed_thanatos()
        {
            return Err(Issue::new(
                "unsupported_graph_fit",
                "revision",
                "Use a typed Thanatos revision for Firbolg Damage Stats.",
                false,
            ));
        }
        if matches!(&self.source, RevisionSource::Live(_))
            && !matches!(&metrics, ComparisonRequest::Fitting)
        {
            return Err(Issue::new(
                "unsupported_capture_scope",
                "metrics",
                "Omit metrics to compare live Kestrel captures with the fitting workflow.",
                false,
            ));
        }
        if self.fit.modules.iter().any(|m| m.type_id == 2404)
            && (!matches!(&metrics, ComparisonRequest::ApplicationProfile(..))
                || !matches!(&self.source, RevisionSource::Eft(_)))
        {
            return Err(Issue::new(
                "unsupported_graph_fit",
                "fit.modules",
                "Light Missile Launcher II is supported only by an EFT-imported Application Profile fit.",
                false,
            ));
        }
        if matches!(&metrics, ComparisonRequest::C5Pulsar) && self.has_captured_context() {
            return Err(Issue::new(
                "unsupported_pulsar_revision",
                "revision",
                "Import or register the example Kestrel in a workspace.",
                false,
            ));
        }
        if matches!(&metrics, ComparisonRequest::IncomingEcm { .. }) && self.has_captured_context()
        {
            return Err(Issue::new(
                "unsupported_incoming_ecm_revision",
                "revision",
                "Import or register the example Kestrel in a workspace.",
                false,
            ));
        }
        if matches!(&metrics, ComparisonRequest::IncomingTargeting { .. })
            && self.has_captured_context()
        {
            return Err(Issue::new(
                "unsupported_incoming_targeting_revision",
                "revision",
                "Import or register the example Kestrel in a workspace.",
                false,
            ));
        }
        let saved = self.saved_combat_profiles();
        let (metrics, resolved) = match metrics {
            ComparisonRequest::EcmBurstGraph(..)
                if matches!(&self.source, RevisionSource::Saved(_)) =>
            {
                return Err(Issue::new(
                    "unsupported_graph_fit",
                    "fit",
                    "Use the imported example Kestrel. Captured EWAR projections and saved damage patterns are outside the qualified ECM Burst scope.",
                    false,
                ));
            }
            ComparisonRequest::EwarGraph(..)
            | ComparisonRequest::ApplicationProfile(..)
            | ComparisonRequest::SpoolTimeGraph(..)
            | ComparisonRequest::MissileTargetGraph(..)
                if matches!(&self.source, RevisionSource::Saved(_)) =>
            {
                return Err(Issue::new(
                    "unsupported_graph_fit",
                    "fit",
                    "Saved sources are outside the qualified graph scope because captured projected effects are not included.",
                    false,
                ));
            }
            ComparisonRequest::MissileTimeGraph(..)
                if matches!(&self.source, RevisionSource::Saved(_)) =>
            {
                if !self.saved_missile_time_source() {
                    return Err(Issue::new(
                        "unsupported_graph_fit",
                        "fit",
                        "Capture the high-security Kestrel with fit implants, no web and combat_profiles=true.",
                        false,
                    ));
                }
                // Time requests already carry an explicit target and resistance vector.
                return Ok((metrics, None));
            }
            ComparisonRequest::MissileGraph(mut missile_graph) => {
                if matches!(&self.source, RevisionSource::Saved(_))
                    && !self.has_saved_hisec_fit_implants()
                {
                    return Err(Issue::new(
                        "unsupported_graph_fit",
                        "fit.settings",
                        "Saved missile graphs require captured high security and fit implants. Use combat_profiles=true when capturing.",
                        false,
                    ));
                }
                let resolved = combat_profiles::resolve_missile(&mut missile_graph, saved.target)?;
                return Ok((
                    ComparisonRequest::MissileGraph(missile_graph),
                    Some(resolved),
                ));
            }
            _ if self.has_saved_hisec_fit_implants() => {
                return Err(Issue::new(
                    "unsupported_capture_scope",
                    "fit.settings",
                    "Use the missile range or time graph for this saved hisec Kestrel with fit implants.",
                    false,
                ));
            }
            ComparisonRequest::Profiles {
                profiles,
                resistance_sweep,
                include_ship_geometry,
            } => {
                let resolved = profiles.resolve(saved, "metrics.incoming_damage_weights")?;
                (
                    ComparisonRequest::Profiles {
                        profiles: combat_profiles::CombatProfileRequest {
                            incoming_damage_weights: Some(resolved.incoming_damage_weights),
                            target: Some(resolved.target),
                        },
                        include_ship_geometry,
                        resistance_sweep,
                    },
                    resolved,
                )
            }
            ComparisonRequest::Graph {
                graph,
                incoming_damage_weights,
            } if graph.series.uses_incoming_damage() => {
                let resolved = combat_profiles::CombatProfileRequest {
                    incoming_damage_weights,
                    target: None,
                }
                .resolve(
                    combat_profiles::SavedCombatProfiles {
                        target: None,
                        ..saved
                    },
                    "metrics.incoming_damage_weights",
                )?;
                (
                    ComparisonRequest::Graph {
                        graph,
                        incoming_damage_weights: Some(resolved.incoming_damage_weights),
                    },
                    resolved,
                )
            }
            ComparisonRequest::Graph { graph, .. } => {
                return Ok((
                    ComparisonRequest::Graph {
                        graph,
                        incoming_damage_weights: None,
                    },
                    None,
                ));
            }
            _ => return Ok((metrics, None)),
        };
        Ok((
            metrics,
            Some(combat_profiles::ResolvedProfiles::Combat(resolved)),
        ))
    }

    fn new(
        parent: Option<u64>,
        title: Arc<str>,
        source: RevisionSource,
        fit: Arc<Fit>,
    ) -> Result<Self, Issue> {
        let content_hash = content_hash(fit.as_ref(), "fit")?.into();
        let pilot_security = match &source {
            RevisionSource::Saved(saved) => saved.pacifier.map(|c| c.selection).unwrap_or_default(),
            _ => Default::default(),
        };
        Ok(Self {
            parent,
            import_issues: Arc::default(),
            import_warnings: Arc::default(),
            fitting_diagnostics: Arc::default(),
            title,
            source,
            fit,
            system_security: None,
            pilot_security,
            reactive_armor_pattern: None,
            projected_modules: Vec::new(),
            projected_ecm: Default::default(),
            content_hash,
            authored_rifter_small_extender: false,
            tengu_racks: None,
        })
    }

    fn view(&self, id: u64) -> RevisionView {
        let mut racks = self.tengu_racks.map_or_else(
            || {
                let racks = if refine_data::golem::applies(&self.fit) {
                    refine_data::golem::RACKS
                } else {
                    fleet::racks(self.fit.ship_type_id)
                };
                racks
                    .iter()
                    .map(|&(rack, capacity)| (rack, vec![None; capacity]))
                    .collect()
            },
            tengu::Racks::view,
        );
        let structure_service = crate::refine_structure_service::applies(&self.fit);
        if structure_service {
            racks.insert(
                Slot::Service,
                vec![None; crate::refine_structure_service::SERVICE_SLOTS],
            );
        }
        for (slot, module) in self.modules_with_slots() {
            let rack = racks.get_mut(&slot).expect("supported rack");
            let mut fitted = module_view(module);
            if module.type_id == refine_data::rupture::REACTIVE_ARMOR_HARDENER {
                fitted.reactive_armor_pattern = self.reactive_armor_pattern;
            }
            rack[module.slot_index.expect("imported rack position") as usize] = Some(fitted);
        }
        let (notes, notes_issue) = match &self.source {
            RevisionSource::XmlFile { notes, .. } => (Some(notes.to_string()), None),
            RevisionSource::EftCfgFile { notes, .. } | RevisionSource::Esi { notes, .. } => {
                (notes.as_deref().map(str::to_owned), None)
            }
            RevisionSource::Saved(source) => match &source.notes {
                Ok(notes) => (notes.clone(), None),
                Err(issue) => (None, Some(issue.clone())),
            },
            RevisionSource::Purchase(source) => match &source.notes {
                Ok(notes) => (notes.clone(), None),
                Err(issue) => (None, Some(issue.clone())),
            },
            _ => (None, None),
        };
        RevisionView {
            id,
            parent: self.parent,
            title: self.title.to_string(),
            notes,
            notes_issue,
            ship_type_id: self.fit.ship_type_id,
            mode_type_id: refine_data::bare_confessor(&self.fit)
                .then(|| refine_data::confessor_mode(&self.fit)),
            system_security: (self.fit.ship_type_id == crate::refine_structure_targeting::ASTRAHUS
                && !structure_service)
                .then(|| StructureSecurity::new(self.system_security)),
            pilot_security: (self.fit.ship_type_id == refine_data::PACIFIER).then(|| {
                self.pacifier_status().map_or(
                    pilot_security::View::Typed(self.pilot_security),
                    pilot_security::View::Captured,
                )
            }),
            racks,
            implants: self.fit.implants.clone(),
            implant_context: self.crystal_implants().cloned(),
            propulsion_context: self.propulsion_context().cloned(),
            boosters: self.fit.boosters.clone(),
            cargo: self.fit.cargo.clone(),
            drones: self.fit.drones.clone(),
            fighters: self.fit.fighters.clone(),
            projected_modules: projected_targeting::view(self.projected_modules.iter().copied()),
            projected_drones: self.projected_ecm.drones,
            projected_fighters: self.projected_ecm.fighters.clone(),
            source: self.origin(),
        }
    }

    fn origin(&self) -> RevisionOrigin {
        match &self.source {
            RevisionSource::Eft(text) => RevisionOrigin::Eft { bytes: text.len() },
            RevisionSource::EftCfg(text) => RevisionOrigin::EftCfg { bytes: text.len() },
            RevisionSource::EftCfgFile { raw, .. } => RevisionOrigin::EftCfgFile {
                decoded_bytes: raw.len(),
            },
            RevisionSource::Dna(text) => RevisionOrigin::Dna { bytes: text.len() },
            RevisionSource::Xml(text) => RevisionOrigin::Xml { bytes: text.len() },
            RevisionSource::XmlFile { raw, .. } => RevisionOrigin::XmlFile {
                decoded_bytes: raw.len(),
            },
            RevisionSource::Esi { raw, .. } => RevisionOrigin::Esi { bytes: raw.len() },
            RevisionSource::Created => RevisionOrigin::Created,
            RevisionSource::Typed => RevisionOrigin::Typed,
            RevisionSource::Purchase(source) => RevisionOrigin::Purchase {
                provenance: Box::new(source.provenance.clone()),
            },
            RevisionSource::Saved(source) => RevisionOrigin::Saved {
                capture: Box::new(source.provenance.clone()),
            },
            RevisionSource::Live(source) => RevisionOrigin::Live {
                capture: Box::new(source.provenance.clone()),
            },
        }
    }

    fn saved_combat_profiles(&self) -> combat_profiles::SavedCombatProfiles {
        match &self.source {
            RevisionSource::Saved(source) => source
                .provenance
                .combat_profiles
                .map(|p| p.values)
                .unwrap_or_default(),
            _ => combat_profiles::SavedCombatProfiles::default(),
        }
    }

    fn fitting_settings(&self, pilot: PilotPreset) -> Settings {
        match (&self.source, pilot) {
            (RevisionSource::Saved(source), PilotPreset::Captured) => source.provenance.settings,
            (RevisionSource::Live(source), PilotPreset::Captured) => source.provenance.settings,
            _ => SETTINGS,
        }
    }

    fn pilot(
        &self,
        pilot: PilotPreset,
        comparison: Option<&ComparisonRequest>,
    ) -> Result<(ScheduledPilot, Option<String>), Issue> {
        if matches!(comparison, Some(ComparisonRequest::Propulsion)) {
            let RevisionSource::Saved(source) = &self.source else {
                return Err(captured_propulsion_scope("metrics"));
            };
            if source.propulsion.is_none() {
                return Err(captured_propulsion_scope("metrics"));
            }
            if pilot != PilotPreset::Captured {
                return Err(Issue::new(
                    "unsupported_propulsion_pilot",
                    "pilots",
                    "Use captured to compare the saved propulsion Kestrel with its Pyfa pilot and implant source.",
                    false,
                ));
            }
            return Ok((
                ScheduledPilot::Saved {
                    scenario: source.scenario.clone(),
                    scenario_hash: source.scenario_hash,
                },
                Some(source.provenance.pilot_revision.clone()),
            ));
        }
        if self.propulsion_context().is_some() {
            return Err(captured_propulsion_scope("metrics"));
        }
        if self.is_live_projected_targeting() {
            if !matches!(
                comparison,
                Some(ComparisonRequest::RevisionIncomingTargeting {})
            ) {
                return Err(live_projected_targeting_scope("metrics"));
            }
            if pilot != PilotPreset::Captured {
                return Err(Issue::new(
                    "unsupported_incoming_targeting_pilot",
                    "pilots",
                    "Use captured for live projected targeting.",
                    false,
                ));
            }
        }
        if self.is_live_kestrel_heat() {
            if !matches!(comparison, Some(ComparisonRequest::RackHeat {})) {
                return Err(live_kestrel_heat_scope("metrics"));
            }
            if pilot != PilotPreset::Captured {
                return Err(Issue::new(
                    "unsupported_rack_heat_pilot",
                    "pilots",
                    "Use captured to compare live Kestrel Heat with Pyfa's effective pilot and settings.",
                    false,
                ));
            }
        }
        if self.captured_pacifier().is_some() {
            if !matches!(comparison, Some(ComparisonRequest::ShieldRepair)) {
                return Err(pilot_security::capture_scope("metrics"));
            }
            if pilot != PilotPreset::Captured {
                return Err(Issue::new(
                    "unsupported_captured_pilot",
                    "pilots",
                    "Use captured for a saved Pacifier and its pilot security selection.",
                    false,
                ));
            }
        }
        if self.is_captured_vexor() {
            if comparison.is_some_and(|metrics| !matches!(metrics, ComparisonRequest::Fitting)) {
                return Err(captured_vexor_read_scope("metrics"));
            }
            if pilot != PilotPreset::Captured {
                return Err(Issue::new(
                    "unsupported_captured_pilot",
                    "pilots",
                    "Use captured to compare Vexors with the Pyfa pilot recorded in each capture.",
                    false,
                ));
            }
        }
        let fitting = matches!(comparison, Some(ComparisonRequest::Fitting));
        if self.is_nonstrict_saved_capture() && (!fitting || pilot != PilotPreset::Captured) {
            return Err(Self::nonstrict_capture_scope("pilots"));
        }
        let captured_caracal = self.is_captured_caracal();
        if captured_caracal && fitting && pilot != PilotPreset::Captured {
            return Err(captured_caracal_read_scope("pilots"));
        }
        let local_captured_fitting = fitting && (captured_caracal || self.is_captured_vexor());
        let ammunition = matches!(comparison, Some(ComparisonRequest::FittedAmmunition { .. }));
        let saved_kestrel_ammunition = ammunition
            && self.fit.ship_type_id == refine_data::KESTREL
            && matches!(self.source, RevisionSource::Saved(_));
        let captured_ammunition = ammunition && (captured_caracal || saved_kestrel_ammunition);
        let ammunition_pilot = if captured_ammunition {
            PilotPreset::Captured
        } else {
            PilotPreset::All5
        };
        if ammunition && pilot != ammunition_pilot {
            return Err(Issue::new(
                "unsupported_fitted_ammunition_pilot",
                "pilots",
                if matches!(
                    comparison,
                    Some(ComparisonRequest::FittedAmmunition {
                        include_modifiers: true
                    })
                ) {
                    crate::refine_fitted_ammunition::MODIFIER_SCOPE
                } else if captured_ammunition {
                    "Use captured to compare ammunition with the Pyfa pilot recorded in the capture."
                } else {
                    "Use all_5 for a workspace Kestrel or rocket Caracal."
                },
                false,
            ));
        }
        if self.crystal_implants().is_some()
            && !matches!(comparison, Some(ComparisonRequest::ShieldRepair))
        {
            self.check_calculation_origin()?;
        }
        if pilot != PilotPreset::Captured || !fitting || captured_caracal {
            self.require_saved_reload_off()?;
        }
        if matches!(comparison, Some(ComparisonRequest::RackHeat {}))
            && matches!(self.source, RevisionSource::Saved(_))
            && pilot != PilotPreset::Captured
        {
            return Err(Issue::new(
                "unsupported_rack_heat_pilot",
                "pilots",
                "Use captured to compare saved rack Heat with the fit's pilot and settings.",
                false,
            ));
        }
        if pilot != PilotPreset::Captured {
            return Ok((ScheduledPilot::Preset(pilot), None));
        }
        if let RevisionSource::Live(source) = &self.source {
            let scenario = source.scenario.clone();
            let scenario_hash = source.scenario_hash;
            if local_captured_fitting {
                return Ok((
                    ScheduledPilot::Local {
                        scenario,
                        scenario_hash,
                        metrics: LocalFitMetrics::Fitting,
                        adjustments: Default::default(),
                    },
                    None,
                ));
            }
            return Ok((
                ScheduledPilot::Saved {
                    scenario,
                    scenario_hash,
                },
                None,
            ));
        }
        let RevisionSource::Saved(source) = &self.source else {
            return Err(Issue::new(
                "missing_captured_pilot",
                "pilots",
                "Select a captured fit revision to use its pilot.",
                false,
            ));
        };
        if local_captured_fitting {
            return Ok((
                ScheduledPilot::Local {
                    scenario: source.scenario.clone(),
                    scenario_hash: source.scenario_hash,
                    metrics: LocalFitMetrics::Fitting,
                    adjustments: Default::default(),
                },
                Some(source.provenance.pilot_revision.clone()),
            ));
        }
        if fitting && let Some(preset) = source.ordinary_preset {
            // Recheck derived revisions. Their loadout can differ from the original capture.
            crate::refine_evaluation::check_saved_skill_fit(&self.fit).map_err(Issue::from)?;
            let pilot = match preset {
                CharacterPreset::All0 => PilotPreset::All0,
                CharacterPreset::All5 => PilotPreset::All5,
            };
            return Ok((
                ScheduledPilot::Preset(pilot),
                Some(source.provenance.pilot_revision.clone()),
            ));
        }
        if matches!(comparison, Some(ComparisonRequest::Profiles { .. }))
            && source.provenance.combat_profiles.is_some()
            && source.all_five
            && source.provenance.settings == SETTINGS
        {
            combat_profiles::check_selection_fit(&self.fit)?;
            return Ok((
                ScheduledPilot::Preset(PilotPreset::All5),
                Some(source.provenance.pilot_revision.clone()),
            ));
        }
        if matches!(comparison, Some(ComparisonRequest::MissileGraph(..)))
            || (matches!(comparison, Some(ComparisonRequest::MissileTimeGraph(..)))
                && self.saved_missile_time_source())
        {
            if !source.all_five {
                return Err(Issue::new(
                    "unsupported_graph_pilot",
                    "pilots",
                    "Select all_5 or capture a custom pilot whose default and every saved skill value are 5.",
                    false,
                ));
            }
            return Ok((
                ScheduledPilot::Preset(PilotPreset::All5),
                Some(source.provenance.pilot_revision.clone()),
            ));
        }
        let rack_heat = matches!(comparison, Some(ComparisonRequest::RackHeat {}));
        if saved_kestrel_ammunition && !source.kestrel_ammunition_pilot {
            return Err(Issue::new(
                "unsupported_fitted_ammunition_pilot",
                "pilots",
                "Use Pyfa's built-in All 5 pilot for saved Kestrel ammunition.",
                false,
            ));
        }
        if rack_heat
            && (!source.all_five
                || !matches!(
                    CharacterPreset::for_name(&source.provenance.pilot_name),
                    Some(CharacterPreset::All5)
                ))
        {
            return Err(Issue::new(
                "unsupported_rack_heat_pilot",
                "pilots",
                "Use Pyfa's built-in All 5 pilot for saved rack Heat.",
                false,
            ));
        }
        let scenario = if rack_heat || saved_kestrel_ammunition {
            // The compact evaluator applies the default to each selected skill.
            // The built-in pilot's explicit effective rows all equal that default.
            Arc::new(source.provenance.settings.scenario(Pilot {
                default_skill_level: source.scenario.pilot.default_skill_level,
                skill_levels: BTreeMap::new(),
            }))
        } else {
            source.scenario.clone()
        };
        Ok((
            ScheduledPilot::Saved {
                scenario,
                scenario_hash: source.scenario_hash,
            },
            Some(source.provenance.pilot_revision.clone()),
        ))
    }

    fn require_saved_reload_off(&self) -> Result<(), Issue> {
        if let RevisionSource::Saved(source) = &self.source
            && source.scenario.factor_reload
        {
            return Err(Issue::new(
                "unsupported_reload",
                "revision",
                "Use evaluate_fits with fitting metrics and the captured pilot for a saved fit with Factor Reload. For this action, disable Factor Reload in Pyfa and capture again.",
                false,
            ));
        }
        Ok(())
    }
}

pub(super) fn content_hash(
    value: &impl serde::Serialize,
    field: &str,
) -> Result<sha2::digest::Output<Sha256>, Issue> {
    let input = serde_json::to_vec(value)
        .map_err(|error| Issue::new("workspace_error", field, error.to_string(), false))?;
    Ok(Sha256::digest(input))
}

fn validate_fit_title(title: &str) -> Result<(), Issue> {
    if title.trim().is_empty() || title.len() > 128 {
        return Err(Issue::new(
            "invalid_title",
            "title",
            "Use a fit title of 1 to 128 bytes.",
            false,
        ));
    }
    Ok(())
}

fn derive_cancelled(field: &str) -> Issue {
    Issue::new(
        "cancelled",
        field,
        "Derivation cancelled before publication.",
        true,
    )
}

fn check_derive_cancellation(cancellation: &CancellationToken, field: &str) -> Result<(), Issue> {
    if cancellation.is_cancelled() {
        return Err(derive_cancelled(field));
    }
    Ok(())
}

fn fitting_metrics(result: &ComparisonMetrics) -> &crate::Evaluation {
    let ComparisonMetrics::Fitting(metrics) = result else {
        unreachable!("Local comparisons request fitting metrics")
    };
    metrics
}

fn check_bay_survival(
    fit: &Fit,
    pilot: &Pilot,
    security: Option<SystemSecuritySelection>,
    factor_reload: bool,
    weights: Option<[f64; 4]>,
) -> Result<(), Issue> {
    match fit.ship_type_id {
        drone_stacks::DOMINIX => {
            drone_stacks::validate_bay(fit).map_err(|mut issue| {
                if issue.code == "unsupported_drone_stack_fit" {
                    issue.code = "unsupported_bay_survival_fit";
                }
                issue
            })?;
        }
        refine_fighters::THANATOS => {
            if !fit.modules.is_empty() {
                return Err(Issue::new(
                    "unsupported_bay_survival_fit",
                    "fit.modules",
                    "Use a Thanatos carrying only Firbolg squadrons.",
                    false,
                ));
            }
            if let Some((field, detail)) = refine_fighters::fit_shape_issue(fit) {
                return Err(Issue::new(
                    "unsupported_bay_survival_fit",
                    field,
                    detail,
                    false,
                ));
            }
        }
        _ => {
            return Err(Issue::new(
                "unsupported_bay_survival_fit",
                "fit.ship_type_id",
                "Use the qualified Dominix (645) or Thanatos (23911).",
                false,
            ));
        }
    }
    for (invalid, code, field, detail) in [
        (
            pilot.default_skill_level != 5 || !pilot.skill_levels.is_empty(),
            "unsupported_bay_survival_pilot",
            "pilot",
            "Use default skill level 5 with no individual overrides.",
        ),
        (
            security.is_some(),
            "unsupported_system_security",
            "system_security",
            "Omit system_security for the qualified bay survival comparison.",
        ),
        (
            factor_reload,
            "unsupported_reload",
            "factor_reload",
            "Keep factor_reload false for bay survival.",
        ),
        (
            weights.is_some_and(|values| values == [0.0; 4]),
            "invalid_damage_pattern",
            "incoming_damage_weights",
            "Use a positive weight for at least one damage type.",
        ),
    ] {
        if invalid {
            return Err(Issue::new(code, field, detail, false));
        }
    }
    Ok(())
}

fn mutation_clamp_issue(field: &str, (requested_m, applied_m): (f64, f64)) -> Issue {
    let mut issue = Issue::new(
        "mutation_value_clamped",
        format!(
            "{field}.attribute_values.{}",
            crate::refine_scrambler::OPTIMAL
        ),
        format!("Requested {requested_m} m. The mutaplasmid uses {applied_m} m."),
        false,
    );
    issue.mutation_clamp = Some(Box::new(MutationClamp::Range {
        requested_m,
        applied_m,
    }));
    issue
}

fn edit_booster(
    fit: &mut Fit,
    edit: FitEdit,
    field: impl Fn(&str) -> String,
) -> Result<Change, Issue> {
    crate::refine_booster::check_fit(fit)
        .map_err(|error| Issue::new(error.code, field("edit"), error.detail, false))?;
    let type_id = match &edit {
        FitEdit::AddBooster { type_id }
        | FitEdit::SetBoosterVariation { type_id, .. }
        | FitEdit::RemoveBooster { type_id }
        | FitEdit::SetBoosterActive { type_id, .. }
        | FitEdit::SetBoosterSideEffect { type_id, .. } => *type_id,
        _ => unreachable!("dispatched a booster edit"),
    };
    if !refine_data::COMPARISON_BOOSTERS.contains(&type_id) {
        return Err(Issue::new(
            "unsupported_booster_type",
            field("type_id"),
            "Use a Blue Pill Booster (9950, 10155, 10156, 28670, 32248) or AIR Overclocker Booster III (63821).",
            false,
        ));
    }
    let before = fit.boosters.first().cloned();
    if matches!(edit, FitEdit::AddBooster { .. }) {
        if before.as_ref().is_some_and(|row| row.type_id == type_id) {
            return Err(Issue::new(
                "duplicate_booster",
                field("type_id"),
                "This booster is already fitted.",
                false,
            ));
        }
        fit.boosters.clear();
        fit.boosters.push(crate::FitBooster {
            type_id,
            active: true,
            active_side_effect_ids: Vec::new(),
        });
    } else {
        let (main_type_id, key) = match &edit {
            FitEdit::SetBoosterVariation { main_type_id, .. } => (*main_type_id, "main_type_id"),
            _ => (type_id, "type_id"),
        };
        let booster = fit.boosters.first_mut()
            .filter(|row| row.type_id == main_type_id)
            .ok_or_else(|| {
                Issue::new(
                    "missing_booster",
                    field(key),
                    format!("Booster {main_type_id} is absent from this revision. Check its fitted type ID."),
                    false,
                )
            })?;
        match edit {
            FitEdit::SetBoosterVariation { .. } => {
                if main_type_id == refine_data::AIR_OVERCLOCKER_III {
                    return Err(Issue::new(
                        "unsupported_booster_variation",
                        field(key),
                        "AIR Overclocker Booster III has no Variations menu. Use add_booster to replace it.",
                        false,
                    ));
                }
                booster.type_id = type_id;
                booster
                    .active_side_effect_ids
                    .retain(|&id| crate::refine_booster::supports_side_effect(type_id, id));
            }
            FitEdit::RemoveBooster { .. } => fit.boosters.clear(),
            FitEdit::SetBoosterActive { active, .. } => booster.active = active,
            FitEdit::SetBoosterSideEffect {
                effect_id, active, ..
            } => {
                if !crate::refine_booster::supports_side_effect(type_id, effect_id) {
                    return Err(Issue::new(
                        "unsupported_booster_side_effect",
                        field("effect_id"),
                        crate::refine_booster::effect_choices(type_id),
                        false,
                    ));
                }
                let effects = &mut booster.active_side_effect_ids;
                if active {
                    if !effects.contains(&effect_id) {
                        effects.push(effect_id);
                        effects.sort_unstable();
                    }
                } else {
                    effects.retain(|id| *id != effect_id);
                }
            }
            _ => unreachable!("matched a fitted booster edit"),
        }
    }
    Ok(Change::Booster {
        booster_type_id: type_id,
        before,
        after: fit.boosters.first().cloned(),
    })
}

fn check_bare_confessor(fit: &Fit, field: &str) -> Result<(), Issue> {
    if !refine_data::bare_confessor(fit) {
        return Err(Issue::new(
            "unsupported_mode_fit",
            field,
            "Use a bare Confessor (34317).",
            false,
        ));
    }
    if !refine_data::CONFESSOR_MODES.contains(&refine_data::confessor_mode(fit)) {
        return Err(Issue::new(
            "invalid_ship_mode",
            format!("{field}.mode_type_id"),
            "Use Confessor Defense (34319), Sharpshooter (34321) or Propulsion (34323).",
            false,
        ));
    }
    Ok(())
}

fn apply_edit(
    fit: &mut Fit,
    index: usize,
    edit: FitEdit,
    in_memory: bool,
    catalog: &EftCatalog,
    drone_rolls: &crate::refine_drones::mutation::Rolls,
) -> Result<Change, Issue> {
    let in_memory_kestrel = in_memory && fit.ship_type_id == refine_data::KESTREL;
    let field = |name: &str| format!("edits[{index}].{name}");
    if crate::refine_activation::applies(fit)
        && !matches!(
            edit,
            FitEdit::SetState { .. } | FitEdit::RemoveModule { .. }
        )
        && !matches!(edit, FitEdit::InstallModule { type_id, .. }
            if crate::refine_activation::equipment(type_id).is_some())
    {
        return Err(Issue::new(
            "unsupported_activation_edit",
            field("edit"),
            "Use set_state or remove_module for the qualified activation module. Install it in slot zero on the qualified hull.",
            false,
        ));
    }
    if let FitEdit::SetTacticalMode { mode_type_id } = edit {
        check_bare_confessor(fit, "base")?;
        let before_mode_type_id = refine_data::confessor_mode(fit);
        fit.mode_type_id = Some(mode_type_id);
        check_bare_confessor(fit, &format!("edits[{index}]"))?;
        return Ok(Change::TacticalMode {
            before_mode_type_id,
            after_mode_type_id: mode_type_id,
        });
    }
    if edit.is_booster() {
        return edit_booster(fit, edit, field);
    }
    if fit.ship_type_id == crate::refine_tengu::TENGU {
        return tengu::edit(fit, edit, field);
    }
    let (slot, slot_index) = match edit {
        FitEdit::SetTacticalMode { .. }
        | FitEdit::SetSystemSecurity { .. }
        | FitEdit::SetPilotSecurity { .. }
        | FitEdit::SetReactiveArmorPattern { .. }
        | FitEdit::SetModuleSpoolCycles { .. } => {
            unreachable!("applied fit settings edit")
        }
        FitEdit::SetCharge {
            slot, slot_index, ..
        }
        | FitEdit::SetState {
            slot, slot_index, ..
        }
        | FitEdit::SetModuleMutation {
            slot, slot_index, ..
        }
        | FitEdit::InstallModule {
            slot, slot_index, ..
        }
        | FitEdit::SetModuleVariation {
            slot, slot_index, ..
        }
        | FitEdit::RemoveModule { slot, slot_index }
        | FitEdit::UnloadCharge { slot, slot_index }
        | FitEdit::MoveModule {
            slot, slot_index, ..
        } => (slot, slot_index),
        FitEdit::SetProjectedDrones(_)
        | FitEdit::SetProjectedDroneVariation { .. }
        | FitEdit::RemoveProjectedDrones {}
        | FitEdit::AddProjectedFighter { .. }
        | FitEdit::SetProjectedFighterQuantity { .. }
        | FitEdit::SetProjectedFighterActive { .. }
        | FitEdit::SetProjectedFighterRange { .. }
        | FitEdit::SetProjectedFighterVariation { .. }
        | FitEdit::ToggleProjectedFighterAbility { .. } => {
            unreachable!("applied an incoming ECM edit")
        }
        FitEdit::AddProjectedModule { .. }
        | FitEdit::SetProjectedModuleVariation { .. }
        | FitEdit::SetProjectedModuleSpoolCycles { .. }
        | FitEdit::SetProjectedModuleCharge { .. }
        | FitEdit::SetProjectedModuleState { .. }
        | FitEdit::SetProjectedModuleRange { .. }
        | FitEdit::RemoveProjectedModule { .. } => unreachable!("applied a projected-module edit"),
        FitEdit::AddCargo { type_id, quantity } => {
            return edit_cargo(fit, type_id, quantity, true, in_memory, field);
        }
        FitEdit::SetCargoQuantity { type_id, quantity } => {
            return edit_cargo(fit, type_id, quantity, false, in_memory, field);
        }
        FitEdit::AddBooster { .. }
        | FitEdit::SetBoosterVariation { .. }
        | FitEdit::RemoveBooster { .. }
        | FitEdit::SetBoosterActive { .. }
        | FitEdit::SetBoosterSideEffect { .. } => unreachable!("applied a booster edit"),
        FitEdit::ApplySavedImplantSet { .. }
        | FitEdit::AddImplant { .. }
        | FitEdit::RemoveImplants { .. }
        | FitEdit::SetImplantVariation { .. }
        | FitEdit::ToggleImplantStates { .. } => unreachable!("applied an implant edit"),
        FitEdit::SetDroneVariation {
            stack_indices,
            type_id,
        } => return drone_stacks::set_variation(fit, stack_indices, type_id, field),
        FitEdit::SetDroneMutation {
            stack_index,
            mutation,
        } => {
            return mutated_drone::set(fit, stack_index, mutation, field)
                .map(Change::DroneMutation);
        }
        FitEdit::RandomizeDroneMutation { stack_index, draws } => {
            return mutated_drone::roll(
                drone_rolls,
                fit,
                stack_index,
                mutated_drone::Stats::Random(draws),
                field,
            );
        }
        FitEdit::ResetDroneMutation { stack_index } => {
            return mutated_drone::roll(
                drone_rolls,
                fit,
                stack_index,
                mutated_drone::Stats::Defaults,
                field,
            );
        }
        FitEdit::AddDrone {
            type_id,
            mutation,
            quantity,
        } => {
            return drone_stacks::add(fit, type_id, mutation, quantity, field);
        }
        FitEdit::SetDroneQuantity {
            stack_index,
            quantity,
        } => return drone_stacks::set_quantity(fit, stack_index, quantity, field),
        FitEdit::CloneDroneStack { stack_index } => {
            return drone_stacks::clone_stack(fit, stack_index, field);
        }
        FitEdit::RemoveDroneStacks {
            stack_indices,
            quantity,
        } => return drone_stacks::remove(fit, stack_indices, quantity, field),
        FitEdit::SplitDroneStack {
            stack_index,
            quantity,
        } => {
            return drone_stacks::split(fit, stack_index, quantity, field);
        }
        FitEdit::MergeDroneStacks {
            source_index,
            target_index,
        } => {
            return drone_stacks::merge(fit, source_index, target_index, field);
        }
        FitEdit::SetDroneActiveQuantity {
            stack_index,
            active_quantity,
        } => {
            return drone_stacks::set_active_quantity(fit, stack_index, active_quantity, field);
        }
        FitEdit::StowBayStack {
            type_id,
            quantity,
            mutation,
        } => {
            return match fit.ship_type_id {
                drone_stacks::DOMINIX => {
                    drone_stacks::stow(fit, type_id, mutation, quantity, field)
                }
                refine_fighters::THANATOS if quantity > 0 => append_firbolg(
                    fit,
                    type_id,
                    quantity.min(refine_fighters::FIRBOLG_MAX_QUANTITY),
                    false,
                    field,
                ),
                refine_fighters::THANATOS => Err(Issue::new(
                    "unsupported_fighter_quantity",
                    field("quantity"),
                    "Pyfa keeps an empty squadron row at zero. The qualified fighter bay requires at least one fighter per row.",
                    false,
                )),
                _ => Err(Issue::new(
                    "unsupported_bay_fit",
                    field("edit"),
                    "Paste Hobgoblin or Warrior (I or II) into a drone-only Dominix, or a Firbolg variation into a qualified Thanatos.",
                    false,
                )),
            };
        }
        FitEdit::SetFighterVariation {
            stack_indices,
            all_similar,
            type_id,
        } => {
            return fighter_variation::local(
                &mut fit.fighters,
                stack_indices,
                all_similar,
                type_id,
                field,
            );
        }
        FitEdit::AddFighter { type_id } => {
            let active =
                refine_fighters::launched_squadrons(fit) < refine_fighters::THANATOS_LIGHT_SLOTS;
            return append_firbolg(
                fit,
                type_id,
                refine_fighters::FIRBOLG_MAX_QUANTITY,
                active,
                field,
            );
        }
        FitEdit::SetFighterActive { stack_index, .. }
        | FitEdit::SetFighterAbility { stack_index, .. }
        | FitEdit::SetFighterQuantity { stack_index, .. } => {
            let stack = fit.fighters.get_mut(stack_index).ok_or_else(|| {
                Issue::new(
                    "unknown_fighter_stack",
                    field("stack_index"),
                    "Choose an existing fighter stack index.",
                    false,
                )
            })?;
            let before = stack.clone();
            let after = match edit {
                FitEdit::SetFighterActive { active, .. } => {
                    stack.active = active;
                    Some(stack.clone())
                }
                FitEdit::SetFighterAbility {
                    effect_id, active, ..
                } => {
                    set_fighter_ability(stack, effect_id, active, field)?;
                    Some(stack.clone())
                }
                FitEdit::SetFighterQuantity { quantity: 0, .. } => {
                    fit.fighters.remove(stack_index);
                    None
                }
                FitEdit::SetFighterQuantity { quantity, .. } => {
                    stack.quantity = quantity.min(refine_fighters::FIRBOLG_MAX_QUANTITY);
                    Some(stack.clone())
                }
                _ => unreachable!("matched fighter edit variants"),
            };
            return Ok(Change::Fighter {
                stack_index,
                before: Some(before),
                after,
            });
        }
    };
    let position = module_position(fit, slot, slot_index);
    if let FitEdit::InstallModule { type_id, .. } = edit {
        return install_ordinary_module(fit, slot, slot_index, position, type_id, field, catalog);
    }
    if let FitEdit::SetModuleVariation { type_id, .. } = edit {
        use crate::refine_fitted_ammunition::{
            KESTREL_VARIATION_LAYOUT, is_kestrel_variation_layout, is_light_launcher,
        };
        if slot != Slot::High {
            return Err(Issue::new(
                "invalid_slot",
                field("slot"),
                "Select the fitted light missile launcher's high rack.",
                false,
            ));
        }
        let position = position.ok_or_else(|| {
            Issue::new(
                "empty_slot",
                field("slot_index"),
                "Select a high slot containing a light missile launcher.",
                false,
            )
        })?;
        let fitted_type_id = fit.modules[position].type_id;
        if !is_light_launcher(fitted_type_id) || !is_light_launcher(type_id) {
            return Err(Issue::new(
                "unsupported_module_variation",
                field("type_id"),
                "Select a Light Missile Launcher I (499) or Arbalest Compact Light Missile Launcher (8089) fitted in that slot and choose either type.",
                false,
            ));
        }
        let reverting =
            fitted_type_id == refine_data::COMPACT_LIGHT_LAUNCHER.id && fitted_type_id != type_id;
        if !reverting && !is_kestrel_variation_layout(fit) {
            return Err(Issue::new(
                "unsupported_module_variation_fit",
                field("slot_index"),
                KESTREL_VARIATION_LAYOUT,
                false,
            ));
        }
        let module = &mut fit.modules[position];
        let before = module_view(module);
        module.type_id = type_id;
        return Ok(Change::Slot {
            slot,
            slot_index,
            before: Some(before),
            after: Some(module_view(module)),
            adjusted_states: Vec::new(),
        });
    }
    if matches!(edit, FitEdit::SetModuleMutation { .. }) && slot != Slot::Med {
        return Err(Issue::new(
            "invalid_slot",
            field("slot"),
            "Choose a fitted medium-rack scrambler.",
            false,
        ));
    }
    let position = position.ok_or_else(|| {
        Issue::new(
            "empty_slot",
            field("slot_index"),
            format!("There is no module in {slot:?} slot {slot_index}."),
            false,
        )
    })?;
    if matches!(edit, FitEdit::SetModuleMutation { .. }) {
        crate::refine_scrambler::check_fit(fit)?;
    }
    if let FitEdit::MoveModule { to_slot_index, .. } = edit {
        return move_module(fit, position, slot, slot_index, to_slot_index, field);
    }
    let module = &mut fit.modules[position];
    let supported = (!matches!(slot, Slot::Rig | Slot::Service)).then(|| supported_module(module));
    let before = module_view(module);
    let mut propulsion_group = None;
    match edit {
        FitEdit::SetModuleMutation { mutation, .. } => match mutation {
            ModuleMutation::Set(mutation) => {
                module.type_id = crate::refine_scrambler::ABYSSAL;
                module.mutation = Some(mutation);
            }
            ModuleMutation::Revert(()) => {
                module.type_id = crate::refine_scrambler::BASE;
                module.mutation = None;
            }
        },
        FitEdit::SetCharge { charge_type_id, .. } => {
            if !supported.is_some_and(|supported| {
                editing_charges(fit.ship_type_id, supported).contains(&charge_type_id)
            }) {
                return Err(Issue::new(
                    "unsupported_charge",
                    field("charge_type_id"),
                    "Select a supported charge for this module.",
                    false,
                ));
            }
            module.charge_type_id = Some(charge_type_id);
        }
        FitEdit::SetState { state, .. } => {
            if (state == ModuleState::Overheated && !(in_memory_kestrel && module.type_id == 499))
                || (state == ModuleState::Active
                    && !supported.is_some_and(|supported| supported.has_active_state))
            {
                return Err(Issue::new(
                    "unsupported_module_state",
                    field("state"),
                    "Select a qualified state. Heat edits cover Light Missile Launcher I on an in-memory Kestrel.",
                    false,
                ));
            }
            module.state = Some(state);
            if state == ModuleState::Active {
                propulsion_group = active_propulsion_group(fit.ship_type_id, module.type_id);
            }
        }
        FitEdit::UnloadCharge { .. } => module.charge_type_id = None,
        FitEdit::RemoveModule { .. } => {
            fit.modules.remove(position);
            return Ok(Change::Slot {
                slot,
                slot_index,
                before: Some(before),
                after: None,
                adjusted_states: Vec::new(),
            });
        }
        FitEdit::InstallModule { .. }
        | FitEdit::SetModuleVariation { .. }
        | FitEdit::MoveModule { .. }
        | FitEdit::SetProjectedDrones(_)
        | FitEdit::SetProjectedDroneVariation { .. }
        | FitEdit::RemoveProjectedDrones {}
        | FitEdit::AddProjectedFighter { .. }
        | FitEdit::SetProjectedFighterQuantity { .. }
        | FitEdit::SetProjectedFighterActive { .. }
        | FitEdit::SetProjectedFighterRange { .. }
        | FitEdit::SetProjectedFighterVariation { .. }
        | FitEdit::ToggleProjectedFighterAbility { .. }
        | FitEdit::AddProjectedModule { .. }
        | FitEdit::SetProjectedModuleVariation { .. }
        | FitEdit::SetProjectedModuleCharge { .. }
        | FitEdit::SetProjectedModuleState { .. }
        | FitEdit::SetProjectedModuleRange { .. }
        | FitEdit::SetProjectedModuleSpoolCycles { .. }
        | FitEdit::RemoveProjectedModule { .. }
        | FitEdit::AddCargo { .. }
        | FitEdit::AddBooster { .. }
        | FitEdit::SetBoosterVariation { .. }
        | FitEdit::RemoveBooster { .. }
        | FitEdit::SetBoosterActive { .. }
        | FitEdit::SetBoosterSideEffect { .. }
        | FitEdit::ApplySavedImplantSet { .. }
        | FitEdit::SetTacticalMode { .. }
        | FitEdit::SetSystemSecurity { .. }
        | FitEdit::SetPilotSecurity { .. }
        | FitEdit::SetReactiveArmorPattern { .. }
        | FitEdit::SetModuleSpoolCycles { .. }
        | FitEdit::AddImplant { .. }
        | FitEdit::RemoveImplants { .. }
        | FitEdit::ToggleImplantStates { .. }
        | FitEdit::SetImplantVariation { .. }
        | FitEdit::SetDroneVariation { .. }
        | FitEdit::SetDroneMutation { .. }
        | FitEdit::RandomizeDroneMutation { .. }
        | FitEdit::ResetDroneMutation { .. }
        | FitEdit::AddDrone { .. }
        | FitEdit::SetDroneQuantity { .. }
        | FitEdit::CloneDroneStack { .. }
        | FitEdit::RemoveDroneStacks { .. }
        | FitEdit::SplitDroneStack { .. }
        | FitEdit::MergeDroneStacks { .. }
        | FitEdit::SetDroneActiveQuantity { .. }
        | FitEdit::AddFighter { .. }
        | FitEdit::SetFighterVariation { .. }
        | FitEdit::StowBayStack { .. }
        | FitEdit::SetFighterActive { .. }
        | FitEdit::SetFighterAbility { .. }
        | FitEdit::SetFighterQuantity { .. }
        | FitEdit::SetCargoQuantity { .. } => {
            unreachable!("edits handled before existing-slot edits")
        }
    }
    let after = module_view(module);
    let adjusted_states = propulsion_group.map_or_else(Vec::new, |group| {
        enforce_propulsion_limit(fit, slot_index, group)
    });
    Ok(Change::Slot {
        slot,
        slot_index,
        before: Some(before),
        after: Some(after),
        adjusted_states,
    })
}

fn check_structure_service_edit(edit: &FitEdit, index: usize) -> Result<(), Issue> {
    let (slot, slot_index) = match *edit {
        FitEdit::InstallModule {
            slot,
            slot_index,
            type_id,
        } => {
            if type_id != crate::refine_structure_service::MANUFACTURING_PLANT {
                return Err(Issue::new(
                    "unsupported_structure_service_edit",
                    format!("edits[{index}].type_id"),
                    "Install a Standup Manufacturing Plant I (35878).",
                    false,
                ));
            }
            (slot, slot_index)
        }
        FitEdit::SetState {
            slot, slot_index, ..
        }
        | FitEdit::RemoveModule { slot, slot_index } => (slot, slot_index),
        _ => {
            return Err(Issue::new(
                "unsupported_structure_service_edit",
                format!("edits[{index}].edit"),
                "Use install_module, set_state or remove_module for this Astrahus service fit.",
                false,
            ));
        }
    };
    if slot != Slot::Service {
        return Err(Issue::new(
            "invalid_slot",
            format!("edits[{index}].slot"),
            "Use the service rack.",
            false,
        ));
    }
    if slot_index != 0 {
        return Err(Issue::new(
            "invalid_slot",
            format!("edits[{index}].slot_index"),
            "Use service slot zero for the qualified Astrahus service.",
            false,
        ));
    }
    Ok(())
}

fn fighter_light_slots_issue(
    fit: &Fit,
    metrics: &crate::Evaluation,
    field: impl FnOnce() -> String,
) -> Option<Issue> {
    if fit.ship_type_id != refine_fighters::THANATOS || fit.fighters.is_empty() {
        return None;
    }
    let slots @ [required, available] = metrics.resources[&crate::Resource::FLightSlots];
    if !crate::refine_resources::is_over_capacity(slots) {
        return None;
    }
    let family = if fit
        .fighters
        .iter()
        .all(|stack| stack.type_id == refine_fighters::FIRBOLG_I)
    {
        "Firbolg I"
    } else {
        "Firbolg"
    };
    let mut issue = Issue::new(
        "fighter_light_slots_exceeded",
        field(),
        format!(
            "Launched {family} squadrons require {required} light fighter slots. The fit has {available}."
        ),
        false,
    );
    issue.fitting_limit = Some(Box::new(FittingLimit::FighterLightSlots {
        required,
        available,
    }));
    Some(issue)
}

fn append_firbolg(
    fit: &mut Fit,
    type_id: crate::TypeId,
    quantity: u32,
    active: bool,
    field: impl Fn(&str) -> String,
) -> Result<Change, Issue> {
    if !refine_fighters::FIRBOLGS.contains(&type_id) {
        return Err(Issue::new(
            "unsupported_fighter_edit",
            field("type_id"),
            refine_fighters::FIRBOLG_TYPES,
            false,
        ));
    }
    let stack_index = fit.fighters.len();
    if stack_index >= refine_fighters::MAX_SQUADRONS {
        return Err(Issue::new(
            "unsupported_fighter_edit",
            field("edit"),
            "This Thanatos comparison supports up to four Firbolg squadrons. Set an existing squadron's quantity to zero before adding another.",
            false,
        ));
    }
    let stack = crate::FighterStack {
        type_id,
        quantity,
        active,
        active_effect_ids: None,
    };
    fit.fighters.push(stack.clone());
    Ok(Change::Fighter {
        stack_index,
        before: None,
        after: Some(stack),
    })
}

fn set_fighter_ability(
    stack: &mut crate::FighterStack,
    effect_id: u32,
    active: bool,
    field: impl FnOnce(&str) -> String,
) -> Result<(), Issue> {
    if !refine_fighters::supports_ability(effect_id) {
        return Err(Issue::new(
            "unknown_fighter_ability",
            field("effect_id"),
            format!(
                "This Firbolg does not have fighter ability {effect_id}. Use Missile Attack (6431), Microwarpdrive (6441), or Turret Attack (6465)."
            ),
            false,
        ));
    }
    let current = refine_fighters::active_effect_ids(stack);
    if active != current.contains(&effect_id) {
        let mut updated = current.to_vec();
        if active {
            updated.push(effect_id);
            updated.sort_unstable();
        } else {
            updated.retain(|&id| id != effect_id);
        }
        stack.active_effect_ids = Some(updated);
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ActivePropulsionGroup {
    Afterburner,
    Microwarpdrive,
}

fn active_propulsion_group(
    hull: crate::TypeId,
    type_id: crate::TypeId,
) -> Option<ActivePropulsionGroup> {
    match type_id {
        AFTERBURNER_I | refine_data::AFTERBURNER_10MN_II => {
            Some(ActivePropulsionGroup::Afterburner)
        }
        refine_data::COMPACT_5MN_MICROWARPDRIVE if hull == refine_data::MAGNATE => {
            Some(ActivePropulsionGroup::Microwarpdrive)
        }
        _ => None,
    }
}

fn enforce_propulsion_limit(
    fit: &mut Fit,
    selected: u32,
    group: ActivePropulsionGroup,
) -> Vec<AdjustedState> {
    // Pyfa leaves the newly fitted or activated module active.
    let mut changes = Vec::new();
    for module in &mut fit.modules {
        if active_propulsion_group(fit.ship_type_id, module.type_id) != Some(group) {
            continue;
        }
        let slot_index = module.slot_index.expect("qualified propulsion module slot");
        let before = module.state.unwrap_or(ModuleState::Active);
        if slot_index != selected && matches!(before, ModuleState::Active | ModuleState::Overheated)
        {
            module.state = Some(ModuleState::Online);
            changes.push(AdjustedState {
                slot: Slot::Med,
                slot_index,
                before,
                after: ModuleState::Online,
            });
        }
    }
    changes
}

fn module_position(fit: &Fit, slot: Slot, slot_index: u32) -> Option<usize> {
    fit.modules
        .iter()
        .position(|module| module.slot_index == Some(slot_index) && module_slot(module) == slot)
}

fn ordinary_rack_order(slot: Slot) -> u8 {
    match slot {
        Slot::Low => 0,
        Slot::Med => 1,
        Slot::High => 2,
        Slot::Rig => 3,
        Slot::Subsystem => 4,
        Slot::Service => 5,
    }
}

fn ordinary_module_order(module: &Module) -> (u8, Option<u32>) {
    (ordinary_rack_order(module_slot(module)), module.slot_index)
}

fn move_module(
    fit: &mut Fit,
    position: usize,
    slot: Slot,
    slot_index: u32,
    to_slot_index: u32,
    field: impl Fn(&str) -> String,
) -> Result<Change, Issue> {
    if slot_index == to_slot_index
        || !fleet::racks(fit.ship_type_id)
            .iter()
            .any(|&(rack, capacity)| rack == slot && (to_slot_index as usize) < capacity)
    {
        return Err(Issue::new(
            "invalid_slot",
            field("to_slot_index"),
            "Select a different position within the same rack.",
            false,
        ));
    }
    let swapped = module_position(fit, slot, to_slot_index).map(|other| {
        let target = &mut fit.modules[other];
        target.slot_index = Some(slot_index);
        module_view(target)
    });
    let source = &mut fit.modules[position];
    source.slot_index = Some(to_slot_index);
    let moved = module_view(source);
    if fit.ship_type_id == refine_data::KESTREL || eft::ARCHIVED_HULLS.contains(&fit.ship_type_id) {
        fit.modules.sort_by_key(ordinary_module_order);
    } else {
        fit.modules.sort_by_key(|m| (module_slot(m), m.slot_index));
    }
    Ok(Change::Move {
        slot,
        slot_index,
        to_slot_index,
        moved,
        swapped,
    })
}

fn edit_cargo(
    fit: &mut Fit,
    type_id: crate::TypeId,
    quantity: u32,
    add: bool,
    in_memory: bool,
    field: impl Fn(&str) -> String,
) -> Result<Change, Issue> {
    use crate::{
        fit::CargoStack,
        refine_fitted_ammunition::{
            is_kestrel_launcher_exchange_cargo, is_kestrel_variation_layout,
        },
    };

    let hull = fit.ship_type_id;
    let supported = (in_memory
        && ((hull == refine_data::KESTREL && matches!(type_id, 439 | 499 | CORE_SCANNER_PROBE_I))
            || crate::refine_cargo::workspace_variation(hull, type_id)))
        || ordinary_ammunition(hull, type_id);
    let ordinary_rack = || {
        fit.modules
            .iter()
            .all(|module| ordinary_modules(hull).any(|spec| spec.id == module.type_id))
    };
    let launcher_exchange = || {
        in_memory
            && fit.modules.len() == 3
            && is_kestrel_launcher_exchange_cargo(type_id)
            && is_kestrel_variation_layout(fit)
    };
    if !supported || !(ordinary_rack() || launcher_exchange()) {
        return Err(Issue::new(
            "unsupported_cargo",
            field("type_id"),
            "Select a carried item in the hull's qualified cargo scope.",
            false,
        ));
    }
    if let Some(cargo_index) = fit.cargo.iter().position(|stack| stack.type_id == type_id) {
        if !add && quantity == 0 {
            return Ok(Change::Cargo {
                cargo_index,
                before: Some(fit.cargo.remove(cargo_index)),
                after: None,
            });
        }
        let stack = &mut fit.cargo[cargo_index];
        let before = stack.clone();
        stack.quantity = if add {
            stack.quantity.checked_add(quantity).ok_or_else(|| {
                Issue::new(
                    "invalid_quantity",
                    field("quantity"),
                    "The resulting stack exceeds the quantity limit.",
                    false,
                )
            })?
        } else {
            quantity
        };
        return Ok(Change::Cargo {
            cargo_index,
            before: Some(before),
            after: Some(stack.clone()),
        });
    }
    if !add {
        return Err(Issue::new(
            "cargo_not_found",
            field("type_id"),
            "The fit does not carry this item.",
            false,
        ));
    }
    if fit.cargo.len() >= crate::refine_cargo::MAX_CARGO_STACKS {
        return Err(Issue::new(
            "resource_limit",
            field("type_id"),
            format!(
                "The fit already has {} cargo stacks.",
                crate::refine_cargo::MAX_CARGO_STACKS
            ),
            false,
        ));
    }
    let cargo_index = fit.cargo.len();
    let after = CargoStack { type_id, quantity };
    fit.cargo.push(after.clone());
    Ok(Change::Cargo {
        cargo_index,
        before: None,
        after: Some(after),
    })
}

fn install_ordinary_module(
    fit: &mut Fit,
    slot: Slot,
    slot_index: u32,
    occupied: Option<usize>,
    type_id: crate::TypeId,
    field: impl Fn(&str) -> String,
    catalog: &EftCatalog,
) -> Result<Change, Issue> {
    let hull = fit.ship_type_id;
    let activation = crate::refine_activation::equipment(type_id);
    let structure_service = hull == crate::refine_structure_targeting::ASTRAHUS
        && type_id == crate::refine_structure_service::MANUFACTURING_PLANT;
    let (fitting_slot, installation_state) = if structure_service {
        (Slot::Service, ModuleState::Online)
    } else if let Some(activation) = activation {
        if hull == refine_data::KESTREL {
            return Err(Issue::new(
                "fitting_restriction",
                field("type_id"),
                "The selected module does not fit the Kestrel hull.",
                false,
            ));
        }
        if hull != activation.hull {
            return Err(Issue::new(
                "unsupported_activation_fit",
                field("type_id"),
                "Install the Micro Jump Field Generator on a Bifrost or the Large Industrial Core I on an Orca.",
                false,
            ));
        }
        if slot_index != 0 {
            return Err(Issue::new(
                "invalid_slot",
                field("slot_index"),
                "Use slot zero for the qualified activation module.",
                false,
            ));
        }
        (activation.module.slot(), activation.installation_state)
    } else if hull == refine_data::KESTREL && type_id == crate::refine_scrambler::BASE {
        if fit.modules.len() >= 2 || fit.unsupported_equipment(false).is_some() {
            return Err(Issue::new(
                "unsupported_scrambler_fit",
                field("type_id"),
                "Use a Kestrel with at most two scramblers and no other equipment.",
                false,
            ));
        }
        if !fit.modules.is_empty() {
            crate::refine_scrambler::check_fit(fit)?;
        }
        let spec = refine_data::find_module(type_id, true).expect("qualified base scrambler");
        (spec.slot(), eft::fitted_default_state(hull, spec))
    } else {
        if !matches!(hull, refine_data::KESTREL | refine_data::MAGNATE)
            && refine_data::local_rocket_high_slots(hull).is_none()
        {
            return Err(Issue::new(
                "unsupported_ship",
                field("type_id"),
                "Installation supports qualified Kestrel, Caracal, Rifter and Magnate equipment.",
                false,
            ));
        }
        let spec = ordinary_modules(hull)
            .find(|spec| spec.id == type_id)
            .ok_or_else(|| {
                Issue::new(
                    "unsupported_module",
                    field("type_id"),
                    "Select equipment from the hull's qualified fitting scope.",
                    false,
                )
            })?;
        (spec.slot(), eft::fitted_default_state(hull, spec))
    };
    if fitting_slot != slot {
        return Err(Issue::new(
            "invalid_slot",
            field("slot"),
            "Use this module's fitting rack.",
            false,
        ));
    }
    if !structure_service
        && !fleet::racks(hull)
            .iter()
            .any(|&(rack, capacity)| rack == slot && (slot_index as usize) < capacity)
    {
        return Err(Issue::new(
            "invalid_slot",
            field("slot_index"),
            "Select a position within the rack.",
            false,
        ));
    }
    if occupied.is_some() {
        return Err(Issue::new(
            "occupied_slot",
            field("slot_index"),
            "Remove the existing module before installing another.",
            false,
        ));
    }
    if !catalog.xml_files.has_free_hardpoint(fit, type_id) {
        return Err(Issue::new(
            "hardpoint_limit",
            field("type_id"),
            "No matching hardpoint is free on this hull.",
            false,
        ));
    }
    if let Some(limit) = catalog.fitted_group_limit(fit, type_id) {
        return Err(Issue::new(
            "fitted_group_limit",
            field("type_id"),
            format!("The fit already has {limit} modules from this fitting group."),
            false,
        ));
    }
    if type_id == DAMAGE_CONTROL_I
        && fit
            .modules
            .iter()
            .any(|module| module.type_id == DAMAGE_CONTROL_I)
    {
        return Err(Issue::new(
            "fitting_restriction",
            field("type_id"),
            "A Kestrel can fit only one Damage Control I.",
            false,
        ));
    }
    let module = Module {
        type_id,
        slot_index: Some(slot_index),
        state: Some(installation_state),
        charge_type_id: None,
        range_m: None,
        spool: None,
        mutation: None,
    };
    let after = module_view(&module);
    // Preserve the deterministic rack order shared by imports and exporters.
    fit.modules.push(module);
    fit.modules.sort_by_key(ordinary_module_order);
    let adjusted_states = active_propulsion_group(hull, type_id).map_or_else(Vec::new, |group| {
        enforce_propulsion_limit(fit, slot_index, group)
    });
    Ok(Change::Slot {
        slot,
        slot_index,
        before: None,
        after: Some(after),
        adjusted_states,
    })
}

fn ordinary_modules(
    hull: crate::TypeId,
) -> impl Iterator<Item = &'static refine_data::ModuleSupport> {
    refine_data::MODULES
        .iter()
        .filter(move |spec| match hull {
            refine_data::KESTREL => true,
            refine_data::CARACAL => spec.id == refine_data::ROCKET_LAUNCHER_I,
            refine_data::RIFTER => matches!(
                spec.id,
                refine_data::ROCKET_LAUNCHER_I | refine_data::SMALL_SHIELD_EXTENDER_I
            ),
            _ => false,
        })
        .chain((hull == refine_data::RIFTER).then_some(&refine_data::LARGE_SHIELD_EXTENDER_SUPPORT))
        .chain(
            (hull == refine_data::MAGNATE)
                .then_some(refine_data::MAGNATE_EFT_MODULES)
                .into_iter()
                .flatten()
                .filter_map(move |&id| eft::archived_module_support(hull, id)),
        )
}

fn ordinary_ammunition(hull: crate::TypeId, type_id: crate::TypeId) -> bool {
    ordinary_modules(hull).any(|spec| editing_charges(hull, spec).contains(&type_id))
}

fn editing_charges(hull: crate::TypeId, spec: &refine_data::ModuleSupport) -> &[crate::TypeId] {
    match (hull, spec.id) {
        (refine_data::CARACAL, refine_data::ROCKET_LAUNCHER_I) => &[refine_data::MJOLNIR_ROCKET],
        (refine_data::RIFTER, refine_data::ROCKET_LAUNCHER_I) => {
            &[refine_data::SCOURGE_ROCKET, refine_data::MJOLNIR_ROCKET]
        }
        _ => spec.charges,
    }
}

fn module_view(module: &Module) -> FittedModule {
    FittedModule {
        type_id: module.type_id,
        charge_type_id: module.charge_type_id,
        state: module.state.unwrap_or_else(|| {
            if refine_data::is_local_rig(module.type_id)
                || crate::refine_tengu::subsystem_kind(module.type_id).is_some()
            {
                ModuleState::Online
            } else {
                supported_module(module).default_state()
            }
        }),
        spool: module.spool,
        mutation: module.mutation.clone(),
        reactive_armor_pattern: None,
    }
}

fn reactive_armor_pattern_scope() -> Issue {
    Issue::new(
        "unsupported_reactive_armor_pattern",
        "revision",
        "Use evaluate_fits with candidates and fitting metrics to compare the selected hardener pattern.",
        false,
    )
}

fn module_slot(module: &Module) -> Slot {
    if refine_data::is_local_rig(module.type_id)
        || module.type_id == crate::refine_structure_targeting::TARGETING_RIG
    {
        Slot::Rig
    } else if crate::refine_tengu::subsystem_kind(module.type_id).is_some() {
        Slot::Subsystem
    } else if module.type_id == crate::refine_structure_service::MANUFACTURING_PLANT {
        Slot::Service
    } else {
        supported_module(module).slot()
    }
}

fn supported_module(module: &Module) -> &'static refine_data::ModuleSupport {
    fleet::module_support(module.type_id)
        .or_else(|| crate::refine_procurer::module_support(module.type_id))
        .or_else(|| {
            refine_data::rupture::MODULES
                .iter()
                .find(|spec| spec.id == module.type_id)
        })
        .or_else(|| {
            crate::refine_activation::equipment(module.type_id).map(|equipment| &equipment.module)
        })
        .or_else(|| refine_data::golem::module_support(module.type_id))
        .or_else(|| {
            eft::ARCHIVED_HULLS
                .into_iter()
                .find_map(|hull| eft::archived_module_support(hull, module.type_id))
        })
        .or_else(|| match module.type_id {
            id if id == refine_data::COMPACT_LIGHT_LAUNCHER.id => {
                Some(&refine_data::COMPACT_LIGHT_LAUNCHER)
            }
            crate::refine_scrambler::BASE | crate::refine_scrambler::ABYSSAL => {
                refine_data::find_module(crate::refine_scrambler::BASE, true)
            }
            refine_data::LARGE_SHIELD_EXTENDER_I => {
                Some(&refine_data::LARGE_SHIELD_EXTENDER_SUPPORT)
            }
            refine_data::REPORT_MWD => Some(&refine_data::REPORT_MWD_SUPPORT),
            crate::refine_breacher::LAUNCHER => Some(&crate::refine_breacher::LAUNCHER_SUPPORT),
            refine_data::VORTON_PROJECTOR => {
                Some(&crate::refine_target_damage_graph::VORTON_PROJECTOR_SUPPORT)
            }
            refine_data::DRONE_DAMAGE_AMPLIFIER_II
            | crate::refine_propulsion::IMPROVED_CLOAK
            | refine_drones::COVERT_OPS_CLOAK
            | refine_drones::INTERDICTION_NULLIFIER => {
                refine_data::find_module(module.type_id, true)
            }
            _ => None,
        })
        .expect("workspace contains validated module types")
}

fn at_line(field: &str, issue: ImportIssue) -> Issue {
    Issue::new(
        issue.code,
        format!("{field}.line[{}]", issue.line),
        issue.detail,
        false,
    )
}

fn append_imported_module(
    racks: &mut [Vec<Module>; 3],
    capacities: &[(Slot, usize)],
    spec: &refine_data::ModuleSupport,
    field: &str,
    name: &str,
    charge_type_id: Option<crate::TypeId>,
    restrict_before_capacity: bool,
) -> Option<Issue> {
    let rack = match spec.slot() {
        Slot::High => 0,
        Slot::Med => 1,
        Slot::Low => 2,
        _ => unreachable!("ordinary import rack"),
    };
    let modules = &mut racks[rack];
    let restricted =
        spec.id == DAMAGE_CONTROL_I && modules.iter().any(|module| module.type_id == spec.id);
    if modules.len() == capacities[rack].1 && !(restrict_before_capacity && restricted) {
        return Some(Issue::new(
            "rack_full",
            field,
            format!("'{name}' was omitted because its rack is already full."),
            false,
        ));
    }
    if restricted {
        return Some(Issue::new(
            "fitting_restriction",
            field,
            format!("'{name}' was omitted because the fit already has a Damage Control."),
            false,
        ));
    }
    modules.push(imported_module(spec, modules.len() as u32, charge_type_id));
    None
}

fn imported_module(
    spec: &refine_data::ModuleSupport,
    slot_index: u32,
    charge_type_id: Option<crate::TypeId>,
) -> Module {
    Module {
        type_id: spec.id,
        charge_type_id,
        slot_index: Some(slot_index),
        state: Some(spec.default_state()),
        range_m: None,
        spool: None,
        mutation: None,
    }
}

fn check_export_damage_control(admitted: &[(Slot, &Module)], format: &str) -> Result<(), Issue> {
    if admitted
        .iter()
        .filter(|(_, m)| m.type_id == DAMAGE_CONTROL_I)
        .nth(1)
        .is_some()
    {
        return Err(Issue::new(
            "unsupported_export_fit",
            "fit.modules",
            format!(
                "{format} supports at most one Damage Control I because Pyfa drops the duplicate during import."
            ),
            false,
        ));
    }
    Ok(())
}

fn unknown_workspace(id: u64) -> Issue {
    Issue::new(
        "unknown_workspace",
        "workspace",
        format!("Workspace {id} is unavailable."),
        false,
    )
}

fn unknown_revision(field: impl Into<String>, id: u64) -> Issue {
    Issue::new(
        "unknown_revision",
        field,
        format!("Revision {id} is unavailable in this workspace."),
        false,
    )
}

fn check_length(field: &str, count: usize, limit: usize) -> Result<(), Issue> {
    if count == 0 || count > limit {
        return Err(Issue::new(
            "invalid_count",
            field,
            format!("Supply 1 to {limit} entries."),
            false,
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires the pinned Pyfa database via RUFA_EVE_DB"]
    fn push_freezes_named_kestrel_rows_and_preserves_omissions_on_fork() {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let db = std::env::var_os("RUFA_EVE_DB").unwrap();
                let preview = Preview::open(Path::new(&db)).unwrap();
                let cancel = CancellationToken::new();
                let request = serde_json::from_value(serde_json::json!({
                    "operation":"import", "format":"eft",
                    "inputs":[include_str!("../tests/fixtures/kestrel-insufficient-skills.eft"),
                              include_str!("../tests/fixtures/kestrel-unknown-middle-slot.eft")]
                }))
                .unwrap();
                let DeriveResult::Import { workspace, inputs } =
                    preview.derive(request, &cancel).await.unwrap()
                else {
                    panic!("expected imports")
                };
                let [
                    Imported::Accepted {
                        revision: clean, ..
                    },
                    Imported::Partial {
                        revision: partial, ..
                    },
                ] = &inputs[..]
                else {
                    panic!("{inputs:?}")
                };
                for loaded in [false, true] {
                    let push = preview
                        .prepare_esi_push(workspace, clean.id, loaded, false, &cancel)
                        .unwrap();
                    assert_eq!(
                        push.body,
                        preview
                            .prepare_esi_post(workspace, clean.id, loaded, &cancel)
                            .await
                            .unwrap()
                    );
                    assert_eq!(push.items.len(), if loaded { 11 } else { 10 });
                    let unloaded =
                        include_str!("../tests/fixtures/kestrel-insufficient-skills.eft")
                            .trim_end()
                            .replace("\r\n", "\n")
                            .replace(", Scourge Light Missile", "");
                    let cargo = if loaded {
                        "\n\n\nScourge Light Missile x160"
                    } else {
                        ""
                    };
                    assert_eq!(push.eft_text, format!("{unloaded}{cargo}"));
                    let rounds: u64 = push
                        .items
                        .iter()
                        .filter(|i| i.flag == "Cargo" && i.is_loaded_magazine)
                        .map(|i| i.quantity)
                        .sum();
                    assert_eq!(rounds, if loaded { 160 } else { 0 });
                }
                let fork = DeriveFit::Fork {
                    workspace,
                    base: partial.id,
                };
                let DeriveResult::Fork {
                    workspace: other,
                    revision,
                } = preview.derive(fork, &cancel).await.unwrap()
                else {
                    panic!("expected fork")
                };
                for (ws, id) in [(workspace, partial.id), (other, revision.id)] {
                    let error = preview
                        .prepare_esi_push(ws, id, true, false, &cancel)
                        .err()
                        .expect("unresolved launcher");
                    assert_eq!(error.code, "invalid_fitting");
                }
            });
    }

    #[test]
    #[ignore = "requires the pinned Pyfa database via RUFA_EVE_DB"]
    fn push_qualifies_created_kestrel_saved_hulls_and_diagnostics() {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let db = std::env::var_os("RUFA_EVE_DB").unwrap();
                let preview = Preview::open(Path::new(&db)).unwrap();
                let cancel = CancellationToken::new();

                // 1. Compare four-launcher Kestrel from EFT against the same fit built via derive_fit from an empty Kestrel.
                let import_req: DeriveFit = serde_json::from_value(serde_json::json!({
                    "operation": "import",
                    "format": "eft",
                    "inputs": [include_str!("../tests/fixtures/kestrel-insufficient-skills.eft")]
                }))
                .unwrap();
                let DeriveResult::Import {
                    workspace: eft_ws,
                    inputs,
                } = preview.derive(import_req, &cancel).await.unwrap()
                else {
                    panic!("expected EFT import");
                };
                let [Imported::Accepted { revision: eft_rev, .. }] = inputs.as_slice() else {
                    panic!("{inputs:?}");
                };

                let DeriveResult::Create {
                    workspace: created_ws,
                    revision: empty_kestrel,
                } = preview
                    .derive(
                        DeriveFit::Create {
                            workspace: None,
                            title: "Four missiles with active tank".into(),
                            ship_type_id: refine_data::KESTREL,
                        },
                        &cancel,
                    )
                    .await
                    .unwrap()
                else {
                    panic!("expected created Kestrel");
                };
                // Empty created Kestrel is still rejected for EVE push.
                assert_eq!(
                    preview
                        .prepare_esi_push(created_ws, empty_kestrel.id, false, false, &cancel)
                        .err()
                        .expect("empty fit")
                        .code,
                    "unsupported_export_fit"
                );
                // Created Caracal remains outside created-origin ESI push.
                let DeriveResult::Create {
                    workspace: caracal_ws,
                    revision: empty_caracal,
                } = preview
                    .derive(
                        DeriveFit::Create {
                            workspace: None,
                            title: "Created Caracal".into(),
                            ship_type_id: refine_data::CARACAL,
                        },
                        &cancel,
                    )
                    .await
                    .unwrap()
                else {
                    panic!("expected created Caracal");
                };
                assert_eq!(
                    preview
                        .prepare_esi_push(caracal_ws, empty_caracal.id, false, false, &cancel)
                        .err()
                        .expect("created Caracal")
                        .code,
                    "unsupported_export_fit"
                );

                let edit_req1: DeriveFit = serde_json::from_value(serde_json::json!({
                    "operation": "edit",
                    "workspace": created_ws,
                    "base": empty_kestrel.id,
                    "edits": [
                        {"edit": "install_module", "slot": "low", "slot_index": 0, "type_id": 12274},
                        {"edit": "install_module", "slot": "low", "slot_index": 1, "type_id": 2046},
                        {"edit": "install_module", "slot": "med", "slot_index": 0, "type_id": 439},
                        {"edit": "install_module", "slot": "med", "slot_index": 1, "type_id": 399},
                        {"edit": "install_module", "slot": "med", "slot_index": 2, "type_id": 1195},
                        {"edit": "install_module", "slot": "med", "slot_index": 3, "type_id": 377}
                    ]
                }))
                .unwrap();
                let DeriveResult::Edit {
                    revision: mid_rev, ..
                } = preview.derive(edit_req1, &cancel).await.unwrap()
                else {
                    panic!("expected first edit batch");
                };
                let edit_req2: DeriveFit = serde_json::from_value(serde_json::json!({
                    "operation": "edit",
                    "workspace": created_ws,
                    "base": mid_rev.id,
                    "edits": [
                        {"edit": "install_module", "slot": "high", "slot_index": 0, "type_id": 499},
                        {"edit": "install_module", "slot": "high", "slot_index": 1, "type_id": 499},
                        {"edit": "install_module", "slot": "high", "slot_index": 2, "type_id": 499},
                        {"edit": "install_module", "slot": "high", "slot_index": 3, "type_id": 499},
                        {"edit": "set_charge", "slot": "high", "slot_index": 0, "charge_type_id": 210},
                        {"edit": "set_charge", "slot": "high", "slot_index": 1, "charge_type_id": 210},
                        {"edit": "set_charge", "slot": "high", "slot_index": 2, "charge_type_id": 210},
                        {"edit": "set_charge", "slot": "high", "slot_index": 3, "charge_type_id": 210}
                    ]
                }))
                .unwrap();
                let DeriveResult::Edit {
                    revision: created_rev,
                    ..
                } = preview.derive(edit_req2, &cancel).await.unwrap()
                else {
                    panic!("expected edited created Kestrel");
                };

                const PYFA_KESTREL_UNLOADED: &str = concat!(
                    r#"{"name": "Four missiles with active tank", "ship_type_id": 602, "description": "", "items": ["#,
                    r#"{"flag": 11, "quantity": 1, "type_id": 12274}, "#,
                    r#"{"flag": 12, "quantity": 1, "type_id": 2046}, "#,
                    r#"{"flag": 19, "quantity": 1, "type_id": 439}, "#,
                    r#"{"flag": 20, "quantity": 1, "type_id": 399}, "#,
                    r#"{"flag": 21, "quantity": 1, "type_id": 1195}, "#,
                    r#"{"flag": 22, "quantity": 1, "type_id": 377}, "#,
                    r#"{"flag": 27, "quantity": 1, "type_id": 499}, "#,
                    r#"{"flag": 28, "quantity": 1, "type_id": 499}, "#,
                    r#"{"flag": 29, "quantity": 1, "type_id": 499}, "#,
                    r#"{"flag": 30, "quantity": 1, "type_id": 499}]}"#,
                );
                const PYFA_KESTREL_LOADED: &str = concat!(
                    r#"{"name": "Four missiles with active tank", "ship_type_id": 602, "description": "", "items": ["#,
                    r#"{"flag": 11, "quantity": 1, "type_id": 12274}, "#,
                    r#"{"flag": 12, "quantity": 1, "type_id": 2046}, "#,
                    r#"{"flag": 19, "quantity": 1, "type_id": 439}, "#,
                    r#"{"flag": 20, "quantity": 1, "type_id": 399}, "#,
                    r#"{"flag": 21, "quantity": 1, "type_id": 1195}, "#,
                    r#"{"flag": 22, "quantity": 1, "type_id": 377}, "#,
                    r#"{"flag": 27, "quantity": 1, "type_id": 499}, "#,
                    r#"{"flag": 28, "quantity": 1, "type_id": 499}, "#,
                    r#"{"flag": 29, "quantity": 1, "type_id": 499}, "#,
                    r#"{"flag": 30, "quantity": 1, "type_id": 499}, "#,
                    r#"{"flag": 5, "quantity": 160, "type_id": 210}]}"#,
                );
                const EVE_KESTREL_UNLOADED: &str = concat!(
                    r#"{"name": "Four missiles with active tank", "ship_type_id": 602, "description": "", "items": ["#,
                    r#"{"flag": "LoSlot0", "quantity": 1, "type_id": 12274}, "#,
                    r#"{"flag": "LoSlot1", "quantity": 1, "type_id": 2046}, "#,
                    r#"{"flag": "MedSlot0", "quantity": 1, "type_id": 439}, "#,
                    r#"{"flag": "MedSlot1", "quantity": 1, "type_id": 399}, "#,
                    r#"{"flag": "MedSlot2", "quantity": 1, "type_id": 1195}, "#,
                    r#"{"flag": "MedSlot3", "quantity": 1, "type_id": 377}, "#,
                    r#"{"flag": "HiSlot0", "quantity": 1, "type_id": 499}, "#,
                    r#"{"flag": "HiSlot1", "quantity": 1, "type_id": 499}, "#,
                    r#"{"flag": "HiSlot2", "quantity": 1, "type_id": 499}, "#,
                    r#"{"flag": "HiSlot3", "quantity": 1, "type_id": 499}]}"#,
                );
                const EVE_KESTREL_LOADED: &str = concat!(
                    r#"{"name": "Four missiles with active tank", "ship_type_id": 602, "description": "", "items": ["#,
                    r#"{"flag": "LoSlot0", "quantity": 1, "type_id": 12274}, "#,
                    r#"{"flag": "LoSlot1", "quantity": 1, "type_id": 2046}, "#,
                    r#"{"flag": "MedSlot0", "quantity": 1, "type_id": 439}, "#,
                    r#"{"flag": "MedSlot1", "quantity": 1, "type_id": 399}, "#,
                    r#"{"flag": "MedSlot2", "quantity": 1, "type_id": 1195}, "#,
                    r#"{"flag": "MedSlot3", "quantity": 1, "type_id": 377}, "#,
                    r#"{"flag": "HiSlot0", "quantity": 1, "type_id": 499}, "#,
                    r#"{"flag": "HiSlot1", "quantity": 1, "type_id": 499}, "#,
                    r#"{"flag": "HiSlot2", "quantity": 1, "type_id": 499}, "#,
                    r#"{"flag": "HiSlot3", "quantity": 1, "type_id": 499}, "#,
                    r#"{"flag": "Cargo", "quantity": 160, "type_id": 210}]}"#,
                );

                for (loaded, pyfa_expected, eve_expected) in [
                    (false, PYFA_KESTREL_UNLOADED, EVE_KESTREL_UNLOADED),
                    (true, PYFA_KESTREL_LOADED, EVE_KESTREL_LOADED),
                ] {
                    let from_eft = preview
                        .prepare_esi_push(eft_ws, eft_rev.id, loaded, false, &cancel)
                        .unwrap();
                    let from_created = preview
                        .prepare_esi_push(created_ws, created_rev.id, loaded, false, &cancel)
                        .unwrap();
                    assert_eq!(from_created.origin, "created");
                    assert_eq!(from_eft.body, eve_expected);
                    assert_eq!(from_created.body, eve_expected);
                    // Offline ESI JSON export matches pinned Pyfa Port.exportESI numeric flags identically.
                    let eft_offline = preview
                        .export_fit(
                            serde_json::from_value(serde_json::json!({
                                "workspace": eft_ws, "revision": eft_rev.id, "format": "esi",
                                "loaded_charges": loaded
                            }))
                            .unwrap(),
                            &cancel,
                        )
                        .await
                        .unwrap();
                    let created_offline = preview
                        .export_fit(
                            serde_json::from_value(serde_json::json!({
                                "workspace": created_ws, "revision": created_rev.id, "format": "esi",
                                "loaded_charges": loaded
                            }))
                            .unwrap(),
                            &cancel,
                        )
                        .await
                        .unwrap();
                    assert_eq!(eft_offline.text.as_deref(), Some(pyfa_expected));
                    assert_eq!(created_offline.text.as_deref(), Some(pyfa_expected));
                }

                // 2. Rocket Caracal with loose cargo keeps cargo separate from loaded magazines.
                let caracal_req: DeriveFit = serde_json::from_value(serde_json::json!({
                    "operation": "import",
                    "format": "eft",
                    "inputs": ["[Caracal, Rocket Caracal]\n\n\nRocket Launcher I, Mjolnir Rocket\nRocket Launcher I, Mjolnir Rocket\n\n\nMjolnir Rocket x500\n"]
                }))
                .unwrap();
                let DeriveResult::Import {
                    workspace: rc_ws,
                    inputs: rc_inputs,
                } = preview.derive(caracal_req, &cancel).await.unwrap()
                else {
                    panic!("expected Caracal import");
                };
                let [Imported::Accepted { revision: rc_rev, .. }] = rc_inputs.as_slice() else {
                    panic!("{rc_inputs:?}");
                };
                let rc_no_charges = preview
                    .prepare_esi_push(rc_ws, rc_rev.id, false, false, &cancel)
                    .unwrap();
                let rc_with_charges = preview
                    .prepare_esi_push(rc_ws, rc_rev.id, true, false, &cancel)
                    .unwrap();
                assert_eq!(
                    rc_with_charges.body,
                    preview
                        .prepare_esi_post(rc_ws, rc_rev.id, true, &cancel)
                        .await
                        .unwrap()
                );
                assert_eq!(
                    rc_no_charges
                        .items
                        .iter()
                        .filter(|i| i.flag == "Cargo")
                        .count(),
                    1
                );
                assert_eq!(
                    rc_with_charges
                        .items
                        .iter()
                        .filter(|i| i.flag == "Cargo")
                        .count(),
                    2
                );
                assert!(
                    rc_with_charges
                        .differences
                        .iter()
                        .any(|d| d.contains("Loose cargo"))
                );

                // 3. Saved Kestrel, saved rocket Caracal and committed Vexor qualified individually.
                let dir = std::env::temp_dir()
                    .join(format!("rufa-push-saved-test-{}", uuid::Uuid::new_v4()));
                std::fs::create_dir_all(&dir).unwrap();
                let saved_db = rusqlite::Connection::open(dir.join("saveddata.db")).unwrap();
                let long_note = format!("PRIVATE_SECRET_NOTE_{}", "N".repeat(395));
                saved_db
                    .execute_batch(concat!(
                        include_str!("../tests/fixtures/pyfa-schema-51.sql"),
                        include_str!("../tests/fixtures/kestrel-save.sql"),
                        "INSERT INTO fits (ID, shipID, name, timestamp, characterID, booster, implantLocation, ignoreRestrictions, systemSecurity, notes)
                         VALUES (2, 626, 'Committed Vexor', 2, 1, 0, 0, 0, 0, 'Vexor private note'),
                                (3, 621, 'Saved Rocket Caracal', 3, 1, 0, 0, 0, 0, 'Caracal private note');
                         INSERT INTO modules (fitID, position, itemID, dummySlot, chargeID, state, projected) VALUES
                         (2, 0, 2046, NULL, NULL, 0, 0),
                         (2, 1, 12056, NULL, NULL, 1, 0),
                         (2, 2, 567, NULL, 230, 1, 0),
                         (3, 0, 10629, NULL, 2512, 1, 0),
                         (3, 1, 10629, NULL, 2512, 1, 0);
                         INSERT INTO drones (groupID, fitID, itemID, amount, amountActive, projected) VALUES
                         (1, 2, 2454, 5, 5, 0);
                         INSERT INTO cargo (ID, fitID, itemID, amount) VALUES
                         (1, 2, 230, 200),
                         (2, 3, 2512, 500);"
                    ))
                    .unwrap();
                saved_db
                    .execute("UPDATE fits SET notes = ?1 WHERE ID = 1", [&long_note])
                    .unwrap();
                drop(saved_db);

                let attached = preview
                    .attach_profile(
                        serde_json::from_value(serde_json::json!({
                            "save_directory": dir.to_string_lossy()
                        }))
                        .unwrap(),
                    )
                    .unwrap();

                // Saved Kestrel with private notes omitted matches the pinned EVE Kestrel JSON without leaking text.
                let captured_kestrel = preview
                    .capture_fit(
                        serde_json::from_value(serde_json::json!({
                            "profile": attached.profile,
                            "fit_id": 1
                        }))
                        .unwrap(),
                    )
                    .unwrap();
                let omitted = preview
                    .prepare_esi_push(
                        captured_kestrel.workspace,
                        captured_kestrel.revision.id,
                        true,
                        false,
                        &cancel,
                    )
                    .unwrap();
                assert_eq!(omitted.origin, "saved_fit_1");
                assert_eq!(omitted.body, EVE_KESTREL_LOADED);
                assert_eq!(omitted.description_for_browser, "");
                assert!(!omitted.body.contains("PRIVATE_SECRET_NOTE"));
                assert!(
                    omitted
                        .differences
                        .iter()
                        .any(|d| d.contains("private notes were not included"))
                );
                let included = preview
                    .prepare_esi_push(
                        captured_kestrel.workspace,
                        captured_kestrel.revision.id,
                        true,
                        true,
                        &cancel,
                    )
                    .unwrap();
                assert!(included.notes_truncated);
                assert_eq!(included.description_for_browser.chars().count(), 400);
                assert!(included.description_for_browser.ends_with("..."));
                assert!(included.differences.iter().any(|d| d.contains("400 characters")));

                // Saved rocket Caracal (capture_fit) keeps loose cargo separate from loaded magazines,
                // omits private notes by default and matches Pyfa numeric flags and prepare_esi_post.
                let captured_caracal = preview
                    .capture_fit(
                        serde_json::from_value(serde_json::json!({
                            "profile": attached.profile,
                            "fit_id": 3,
                            "combat_profiles": true
                        }))
                        .unwrap(),
                    )
                    .unwrap();
                let saved_rc_no_charges = preview
                    .prepare_esi_push(
                        captured_caracal.workspace,
                        captured_caracal.revision.id,
                        false,
                        false,
                        &cancel,
                    )
                    .unwrap();
                assert_eq!(saved_rc_no_charges.origin, "saved_fit_3");
                assert_eq!(
                    saved_rc_no_charges.eft_text,
                    "[Caracal, Saved Rocket Caracal]\n\nRocket Launcher I\nRocket Launcher I\n\n\nMjolnir Rocket x500"
                );
                assert_eq!(saved_rc_no_charges.description_for_browser, "");
                assert!(!saved_rc_no_charges.body.contains("Caracal private note"));
                assert_eq!(
                    saved_rc_no_charges
                        .items
                        .iter()
                        .filter(|i| i.flag == "Cargo")
                        .count(),
                    1
                );
                let saved_rc_with_charges = preview
                    .prepare_esi_push(
                        captured_caracal.workspace,
                        captured_caracal.revision.id,
                        true,
                        true,
                        &cancel,
                    )
                    .unwrap();
                assert_eq!(
                    saved_rc_with_charges.description_for_browser,
                    "Caracal private note"
                );
                assert_eq!(
                    saved_rc_with_charges.eft_text,
                    format!("{}\nMjolnir Rocket x74", saved_rc_no_charges.eft_text)
                );
                assert_eq!(
                    saved_rc_with_charges.body,
                    preview
                        .prepare_esi_post(
                            captured_caracal.workspace,
                            captured_caracal.revision.id,
                            true,
                            &cancel,
                        )
                        .await
                        .unwrap()
                );
                assert_eq!(
                    saved_rc_with_charges
                        .items
                        .iter()
                        .filter(|i| i.flag == "Cargo")
                        .count(),
                    2
                );
                assert!(saved_rc_with_charges.items.iter().any(|i| {
                    i.flag == "Cargo" && !i.is_loaded_magazine && i.type_id == 2512 && i.quantity == 500
                }));
                assert!(saved_rc_with_charges.items.iter().any(|i| {
                    i.flag == "Cargo" && i.is_loaded_magazine && i.type_id == 2512 && i.quantity == 74
                }));
                let saved_rc_offline = preview
                    .export_fit(
                        serde_json::from_value(serde_json::json!({
                            "workspace": captured_caracal.workspace,
                            "revision": captured_caracal.revision.id,
                            "format": "esi",
                            "loaded_charges": true
                        }))
                        .unwrap(),
                        &cancel,
                    )
                    .await
                    .unwrap();
                assert_eq!(
                    saved_rc_offline.text.as_deref(),
                    Some(concat!(
                        r#"{"name": "Saved Rocket Caracal", "ship_type_id": 621, "description": "Caracal private note", "items": ["#,
                        r#"{"flag": 27, "quantity": 1, "type_id": 10629}, "#,
                        r#"{"flag": 28, "quantity": 1, "type_id": 10629}, "#,
                        r#"{"flag": 5, "quantity": 500, "type_id": 2512}, "#,
                        r#"{"flag": 5, "quantity": 74, "type_id": 2512}]}"#,
                    ))
                );

                // Committed Vexor with drones emits DroneBay rows matching Pyfa numeric flags and prepare_esi_post.
                let captured_vexor = preview
                    .capture_fit(
                        serde_json::from_value(serde_json::json!({
                            "profile": attached.profile,
                            "fit_id": 2,
                            "combat_profiles": true
                        }))
                        .unwrap(),
                    )
                    .unwrap();
                let vexor_push_no_notes = preview
                    .prepare_esi_push(
                        captured_vexor.workspace,
                        captured_vexor.revision.id,
                        false,
                        false,
                        &cancel,
                    )
                    .unwrap();
                assert_eq!(vexor_push_no_notes.origin, "saved_fit_2");
                assert_eq!(
                    vexor_push_no_notes.eft_text,
                    concat!(
                        "[Vexor, Committed Vexor]\n\nDamage Control I\n\n10MN Afterburner I",
                        "\n\nDual 150mm Railgun I\n\n\nHobgoblin I x5\n\n\nAntimatter Charge M x200"
                    )
                );
                assert_eq!(vexor_push_no_notes.description_for_browser, "");
                assert!(!vexor_push_no_notes.body.contains("Vexor private note"));
                assert!(
                    vexor_push_no_notes
                        .items
                        .iter()
                        .any(|i| i.flag == "DroneBay" && i.type_id == 2454 && i.quantity == 5)
                );
                assert!(
                    vexor_push_no_notes
                        .differences
                        .iter()
                        .any(|d| d.contains("private notes were not included"))
                );
                let vexor_push_with_notes = preview
                    .prepare_esi_push(
                        captured_vexor.workspace,
                        captured_vexor.revision.id,
                        false,
                        true,
                        &cancel,
                    )
                    .unwrap();
                assert_eq!(
                    vexor_push_with_notes.body,
                    preview
                        .prepare_esi_post(
                            captured_vexor.workspace,
                            captured_vexor.revision.id,
                            false,
                            &cancel,
                        )
                        .await
                        .unwrap()
                );
                let vexor_offline = preview
                    .export_fit(
                        serde_json::from_value(serde_json::json!({
                            "workspace": captured_vexor.workspace,
                            "revision": captured_vexor.revision.id,
                            "format": "esi",
                            "loaded_charges": false
                        }))
                        .unwrap(),
                        &cancel,
                    )
                    .await
                    .unwrap();
                assert_eq!(
                    vexor_offline.text.as_deref(),
                    Some(concat!(
                        r#"{"name": "Committed Vexor", "ship_type_id": 626, "description": "Vexor private note", "items": ["#,
                        r#"{"flag": 11, "quantity": 1, "type_id": 2046}, "#,
                        r#"{"flag": 19, "quantity": 1, "type_id": 12056}, "#,
                        r#"{"flag": 27, "quantity": 1, "type_id": 567}, "#,
                        r#"{"flag": 5, "quantity": 200, "type_id": 230}, "#,
                        r#"{"flag": 87, "quantity": 5, "type_id": 2454}]}"#,
                    ))
                );

                // 4. Real derive_fit preserves fitting_diagnostics across unrelated edits and clears on repair,
                //    and PreparedEsiPush surfaces available revision diagnostics separately from warnings.
                let DeriveResult::Create {
                    workspace: rifter_ws,
                    revision: rifter_base,
                } = preview
                    .derive(
                        DeriveFit::Create {
                            workspace: None,
                            title: "Overloaded Rifter".into(),
                            ship_type_id: refine_data::RIFTER,
                        },
                        &cancel,
                    )
                    .await
                    .unwrap()
                else {
                    panic!("expected created rifter");
                };
                let DeriveResult::Edit {
                    revision: rifter_loaded,
                    ..
                } = preview
                    .derive(
                        DeriveFit::Edit {
                            workspace: rifter_ws,
                            base: rifter_base.id,
                            enforce_rufa_limits: true,
                            edits: FitEdits::Typed(vec![
                                FitEdit::InstallModule {
                                    slot: Slot::Med,
                                    slot_index: 0,
                                    type_id: refine_data::LARGE_SHIELD_EXTENDER_I,
                                },
                                FitEdit::SetState {
                                    slot: Slot::Med,
                                    slot_index: 0,
                                    state: ModuleState::Offline,
                                },
                            ]),
                        },
                        &cancel,
                    )
                    .await
                    .unwrap()
                else {
                    panic!("expected rifter extender install");
                };
                let DeriveResult::Edit {
                    revision: rifter_overloaded,
                    warnings: overload_warnings,
                    ..
                } = preview
                    .derive(
                        DeriveFit::Edit {
                            workspace: rifter_ws,
                            base: rifter_loaded.id,
                            enforce_rufa_limits: false,
                            edits: FitEdits::Typed(vec![FitEdit::SetState {
                                slot: Slot::Med,
                                slot_index: 0,
                                state: ModuleState::Online,
                            }]),
                        },
                        &cancel,
                    )
                    .await
                    .unwrap()
                else {
                    panic!("expected overloaded rifter");
                };
                assert!(overload_warnings.iter().any(|w| w.code == "powergrid_exceeded"));
                // Unrelated module edit (installing Small Shield Extender I in slot 1, then offlining it)
                // must preserve the still-active powergrid diagnostic from slot 0.
                let DeriveResult::Edit {
                    revision: rifter_with_small,
                    ..
                } = preview
                    .derive(
                        DeriveFit::Edit {
                            workspace: rifter_ws,
                            base: rifter_overloaded.id,
                            enforce_rufa_limits: false,
                            edits: FitEdits::Typed(vec![FitEdit::InstallModule {
                                slot: Slot::Med,
                                slot_index: 1,
                                type_id: refine_data::SMALL_SHIELD_EXTENDER_I,
                            }]),
                        },
                        &cancel,
                    )
                    .await
                    .unwrap()
                else {
                    panic!("expected second extender install");
                };
                let DeriveResult::Edit {
                    revision: rifter_unrelated,
                    warnings: unrelated_warnings,
                    ..
                } = preview
                    .derive(
                        DeriveFit::Edit {
                            workspace: rifter_ws,
                            base: rifter_with_small.id,
                            enforce_rufa_limits: true,
                            edits: FitEdits::Typed(vec![FitEdit::SetState {
                                slot: Slot::Med,
                                slot_index: 1,
                                state: ModuleState::Offline,
                            }]),
                        },
                        &cancel,
                    )
                    .await
                    .unwrap()
                else {
                    panic!("expected unrelated rifter edit");
                };
                assert!(unrelated_warnings.is_empty());
                let preserved_diag = {
                    let ws = preview.lock().unwrap();
                    ws.revision(rifter_ws, rifter_unrelated.id, "revision")
                        .unwrap()
                        .fitting_diagnostics
                        .clone()
                };
                assert!(
                    preserved_diag.iter().any(|d| d.code == "powergrid_exceeded"),
                    "unrelated edit must keep active fitting_diagnostics"
                );
                // Repairing the overage clears fitting_diagnostics.
                let DeriveResult::Edit {
                    revision: rifter_repaired,
                    ..
                } = preview
                    .derive(
                        DeriveFit::Edit {
                            workspace: rifter_ws,
                            base: rifter_unrelated.id,
                            enforce_rufa_limits: true,
                            edits: FitEdits::Typed(vec![FitEdit::SetState {
                                slot: Slot::Med,
                                slot_index: 0,
                                state: ModuleState::Offline,
                            }]),
                        },
                        &cancel,
                    )
                    .await
                    .unwrap()
                else {
                    panic!("expected repaired rifter");
                };
                assert!(
                    preview
                        .lock()
                        .unwrap()
                        .revision(rifter_ws, rifter_repaired.id, "revision")
                        .unwrap()
                        .fitting_diagnostics
                        .is_empty()
                );
                // Propagate the real derive_fit diagnostic onto an ESI-eligible revision to verify separation from warnings.
                {
                    let mut workspaces = preview.lock().unwrap();
                    let ws = workspaces.entries.get_mut(&created_ws).unwrap();
                    let rev = Arc::get_mut(ws.get_mut(&created_rev.id).unwrap()).unwrap();
                    rev.fitting_diagnostics = preserved_diag;
                }
                let with_diag = preview
                    .prepare_esi_push(created_ws, created_rev.id, false, false, &cancel)
                    .unwrap();
                assert_eq!(with_diag.fitting_diagnostics.len(), 1);
                assert!(with_diag.fitting_diagnostics[0].contains("powergrid_exceeded"));
                assert!(!with_diag.warnings.iter().any(|w| w.contains("powergrid_exceeded")));

                let _ = std::fs::remove_dir_all(&dir);
            });
    }

    #[test]
    fn fork_retains_source_after_release_and_isolates_new_revisions() {
        let mut workspaces = Workspaces::default();
        let source = workspaces.select(None).unwrap();
        let original = Revision::new(
            None,
            "captured".into(),
            RevisionSource::Eft("source text".into()),
            Arc::new(Fit::from_modules(refine_data::KESTREL, vec![])),
        )
        .unwrap();
        let base = workspaces.insert(source, original).unwrap().id;
        let (branch, fork) = workspaces.fork(source, base).unwrap();
        assert_ne!(source, branch);
        assert_ne!(base, fork.id);
        assert_eq!(fork.parent, Some(base));
        assert!(matches!(fork.source, RevisionOrigin::Eft { bytes: 11 }));
        let original = workspaces.revision(source, base, "base").unwrap();
        let copied = workspaces.revision(branch, fork.id, "base").unwrap();
        assert!(Arc::ptr_eq(&original.fit, &copied.fit));
        assert_eq!(original.content_hash, copied.content_hash);
        assert_eq!(
            workspaces
                .revision(source, fork.id, "base")
                .err()
                .unwrap()
                .code,
            "unknown_revision"
        );
        assert_eq!(
            workspaces
                .revision(branch, base, "base")
                .err()
                .unwrap()
                .code,
            "unknown_revision"
        );
        workspaces.entries.remove(&source);
        assert_eq!(
            workspaces
                .revision(branch, fork.id, "base")
                .unwrap()
                .title
                .as_ref(),
            "captured"
        );
    }

    #[test]
    fn failed_fork_does_not_allocate_workspace_and_respects_capacity() {
        let mut workspaces = Workspaces::default();
        let source = workspaces.select(None).unwrap();
        assert_eq!(
            workspaces.fork(source, 99).unwrap_err().code,
            "unknown_revision"
        );
        assert_eq!(
            workspaces.fork(99, 99).unwrap_err().code,
            "unknown_workspace"
        );
        assert_eq!(workspaces.entries.len(), 1);
        let base = workspaces
            .insert(
                source,
                Revision::new(
                    None,
                    "source".into(),
                    RevisionSource::Typed,
                    Arc::new(Fit::from_modules(refine_data::KESTREL, vec![])),
                )
                .unwrap(),
            )
            .unwrap()
            .id;
        for _ in 1..MAX_WORKSPACES {
            workspaces.fork(source, base).unwrap();
        }
        assert_eq!(
            workspaces.fork(source, base).unwrap_err().code,
            "resource_limit"
        );
        assert_eq!(workspaces.entries.len(), MAX_WORKSPACES);
    }

    #[test]
    fn reported_refine_revision_matches_the_cargo_pin() {
        let dependency = include_str!("../Cargo.toml")
            .lines()
            .find(|line| line.starts_with("refine-core = {"))
            .expect("Refine dependency");
        assert!(dependency.contains(&format!("rev = \"{REFINE_REVISION}\"")));
    }

    #[test]
    #[ignore = "requires the pinned Pyfa eve.db"]
    fn adding_and_removing_fighters_preserves_prior_revisions_and_comparison_hashes() {
        let database = std::env::var_os("RUFA_EVE_DB").expect("set RUFA_EVE_DB");
        let preview = Preview::open(Path::new(&database)).unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            let cancel = CancellationToken::new();
            let DeriveResult::Register {
                workspace,
                revision,
                ..
            } = preview
                .derive(
                    DeriveFit::Register {
                        workspace: None,
                        title: "Empty fighter bay".into(),
                        fit: Box::new(Fit::from_modules(refine_fighters::THANATOS, vec![])),
                    },
                    &cancel,
                )
                .await
                .unwrap()
            else {
                panic!("expected a typed Thanatos revision");
            };
            let base = revision.id;
            let add = || FitEdit::AddFighter {
                type_id: refine_fighters::FIRBOLG_I,
            };
            let issue = preview
                .edit(
                    workspace,
                    base,
                    false,
                    (0..5).map(|_| add()).collect(),
                    &cancel,
                )
                .await
                .unwrap_err();
            assert_eq!(issue.code, "unsupported_fighter_edit");
            assert_eq!(issue.field, "edits[4].edit");
            let mut lineage = [base; 4];
            for (index, (edit, adding)) in [
                (add(), true),
                (
                    FitEdit::SetFighterQuantity {
                        stack_index: 0,
                        quantity: 0,
                    },
                    false,
                ),
                (add(), true),
            ]
            .into_iter()
            .enumerate()
            {
                let parent = lineage[index];
                let DeriveResult::Edit {
                    revision, changes, ..
                } = preview
                    .edit(workspace, parent, true, vec![edit], &cancel)
                    .await
                    .unwrap()
                else {
                    panic!("expected a fighter edit");
                };
                let [
                    Change::Fighter {
                        stack_index: 0,
                        before,
                        after,
                    },
                ] = changes.as_slice()
                else {
                    panic!("expected a change to the first squadron");
                };
                assert_eq!(before.is_none(), adding);
                assert_eq!(after.is_some(), adding);
                assert_eq!(revision.parent, Some(parent));
                lineage[index + 1] = revision.id;
            }
            let storage = preview.lock().unwrap();
            let revisions = &storage.entries[&workspace];
            assert_eq!(revisions.len(), 4);
            let [original, full, removed, added_again] = lineage.map(|id| &revisions[&id]);
            assert!(original.fit.fighters.is_empty());
            assert_eq!(full.fit.fighters[0].quantity, 6);
            assert!(full.fit.fighters[0].active);
            assert!(full.fit.fighters[0].active_effect_ids.is_none());
            assert_eq!(original.content_hash, removed.content_hash);
            assert_eq!(full.content_hash, added_again.content_hash);
        });
    }

    #[test]
    #[ignore = "requires the pinned Pyfa eve.db"]
    fn editing_a_stowed_fighter_ability_updates_the_revision_content_hash() {
        let database = std::env::var_os("RUFA_EVE_DB").expect("set RUFA_EVE_DB");
        let preview = Preview::open(Path::new(&database)).unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            let cancel = CancellationToken::new();
            let mut fit = Fit::from_modules(refine_fighters::THANATOS, vec![]);
            fit.fighters.push(crate::FighterStack {
                type_id: refine_fighters::FIRBOLG_I,
                quantity: 3,
                active: false,
                active_effect_ids: None,
            });
            let DeriveResult::Register {
                workspace,
                revision,
                ..
            } = preview
                .derive(
                    DeriveFit::Register {
                        workspace: None,
                        title: "Stowed Firbolgs".into(),
                        fit: Box::new(fit),
                    },
                    &cancel,
                )
                .await
                .unwrap()
            else {
                panic!("expected a typed fighter revision");
            };
            let base = revision.id;
            let DeriveResult::Edit { revision, .. } = preview
                .derive(
                    DeriveFit::Edit {
                        workspace,
                        base,
                        enforce_rufa_limits: true,
                        edits: FitEdits::Typed(vec![FitEdit::SetFighterAbility {
                            stack_index: 0,
                            effect_id: refine_fighters::MISSILES as u32,
                            active: false,
                        }]),
                    },
                    &cancel,
                )
                .await
                .unwrap()
            else {
                panic!("expected a fighter edit");
            };
            let workspaces = preview.lock().unwrap();
            let original = workspaces.revision(workspace, base, "base").unwrap();
            let child = workspaces
                .revision(workspace, revision.id, "revision")
                .unwrap();
            assert_eq!(original.fit.fighters[0].active_effect_ids, None);
            assert!(!child.fit.fighters[0].active);
            assert_eq!(
                refine_fighters::active_effect_ids(&child.fit.fighters[0]),
                &[refine_fighters::PRIMARY_ATTACK as u32],
            );
            assert_ne!(child.content_hash, original.content_hash);
            assert_eq!(
                child.content_hash.as_slice(),
                content_hash(child.fit.as_ref(), "fit").unwrap().as_slice(),
            );
        });
    }

    #[test]
    #[ignore = "requires the pinned Pyfa eve.db"]
    fn registered_fighter_revision_with_or_without_squadrons_rejects_unrelated_workflows() {
        use serde_json::{from_value, json};

        let database = std::env::var_os("RUFA_EVE_DB").expect("set RUFA_EVE_DB");
        let preview = &Preview::open(Path::new(&database)).unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let check_guards = |fighters| async move {
            let cancel = CancellationToken::new();
            let DeriveResult::Register {
                workspace,
                revision,
                ..
            } = preview
                .derive(
                    from_value(json!({
                        "operation": "register", "title": "Thanatos comparison candidate",
                        "fit": {
                            "ship_type_id": 23911,
                            "modules": [{"type_id": 4405, "slot_index": 5}],
                            "fighters": fighters
                        }
                    }))
                    .unwrap(),
                    &cancel,
                )
                .await
                .unwrap()
            else {
                panic!("expected a typed fighter revision");
            };
            let fighter = revision.id;
            let change = preview
                .derive(
                    DeriveFit::Edit {
                        workspace,
                        base: fighter,
                        enforce_rufa_limits: false,
                        edits: FitEdits::Typed(vec![FitEdit::RemoveModule {
                            slot: Slot::Low,
                            slot_index: 5,
                        }]),
                    },
                    &cancel,
                )
                .await
                .unwrap_err();
            assert_eq!(change.code, "unsupported_fighter_edit");
            assert_eq!(change.field, "edits[0].edit");
            assert_eq!(preview.lock().unwrap().get(workspace).unwrap().len(), 1);

            let DeriveResult::Create { revision, .. } = preview
                .derive(
                    DeriveFit::Create {
                        workspace: Some(workspace),
                        title: "Kestrel control".into(),
                        ship_type_id: refine_data::KESTREL,
                    },
                    &cancel,
                )
                .await
                .unwrap()
            else {
                panic!("expected a created Kestrel revision");
            };
            let kestrel = revision.id;
            let comparison = preview
                .evaluate(
                    EvaluateFits {
                        workspace,
                        revisions: vec![fighter, kestrel],
                        pilots: vec![PilotPreset::All5],
                        metrics: ComparisonRequest::Fitting,
                    },
                    &cancel,
                )
                .await
                .unwrap();
            let [
                Variant::Complete { revision, .. },
                Variant::Complete {
                    revision: control, ..
                },
            ] = comparison.variants.as_slice()
            else {
                panic!("expected fitting results for both ships");
            };
            assert_eq!((*revision, *control), (fighter, kestrel));

            let fleet = preview
                .evaluate_fleet(
                    from_value(json!({
                        "workspace": workspace,
                        "fleet": {"ships": [{"id": "Thanatos", "revision": fighter, "pilot": "all_5"}]}
                    }))
                    .unwrap(),
                    &cancel,
                )
                .await
                .unwrap();
            let [fleet::FleetVariant::Failed { issue, .. }] = fleet.variants.as_slice() else {
                panic!("expected a fighter fleet refusal");
            };
            assert_eq!(issue.code, "unsupported_fleet_fit");

            let remote = preview
                .evaluate_remote_repair_graph(
                    from_value(json!({
                        "workspace": workspace,
                        "remote_repair_graph": {"revision": fighter, "pilot": "all_5",
                            "ranges_m": [10000], "ignore_lock_range": true}
                    }))
                    .unwrap(),
                    &cancel,
                )
                .await
                .unwrap_err();
            assert_eq!(remote.code, "unsupported_fleet_fit");

            let timeline = preview
                .evaluate_remote_repair_time_graph(
                    from_value(json!({
                        "workspace": workspace,
                        "remote_repair_time_graph": {"revision": fighter, "pilot": "all_5",
                            "series": "rps", "samples_s": [0], "ignore_lock_range": true}
                    }))
                    .unwrap(),
                    &cancel,
                )
                .await
                .unwrap_err();
            assert_eq!(timeline.code, "unsupported_fleet_fit");

            for mode in ["create", "replace"] {
                let issue = preview
                    .resolve_save(
                        from_value(json!({
                            "workspace": workspace, "revision": fighter, "mode": mode,
                            "profile": 1, "profile_generation": "generation", "source_fit_id": 1,
                            "expected_source_revision": "source", "expected_pilot_revision": "pilot",
                            "operation_id": "typed-fighter", "name": "Test"
                        }))
                        .unwrap(),
                    )
                    .err()
                    .expect("typed fighter revision must fail provenance checks");
                assert_eq!(issue.code, "unsupported_save");
            }
        };
        runtime.block_on(check_guards(
            json!([{"type_id": 23059, "quantity": 6, "active": true}]),
        ));
        runtime.block_on(check_guards(json!([])));
    }

    #[test]
    #[ignore = "requires the pinned Pyfa eve.db"]
    fn cancelling_scheduled_helios_and_dominix_derivations_publishes_no_revisions() {
        let database = std::env::var_os("RUFA_EVE_DB").expect("set RUFA_EVE_DB");
        let mut preview = Preview::open(Path::new(&database)).unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            let DeriveResult::Register { workspace, revision, .. } = preview.derive(
                serde_json::from_value(serde_json::json!({
                    "operation": "register", "title": "Stowed",
                    "fit": {"ship_type_id": 11172, "modules": [{"type_id": 10998, "state": "online"}],
                        "drones": [{"type_id": 2454, "quantity": 1, "active_quantity": 0}]}
                })).unwrap(),
                &CancellationToken::new(),
            ).await.unwrap() else { panic!("expected typed revision"); };
            let base = revision.id;
            let DeriveResult::Register { workspace: dominix_workspace, revision: dominix, .. } = preview.derive(
                serde_json::from_value(serde_json::json!({
                    "operation": "register", "title": "Dominix",
                    "fit": {"ship_type_id": 645,
                        "drones": [{"type_id": 2454, "quantity": 1, "active_quantity": 0}]}
                })).unwrap(),
                &CancellationToken::new(),
            ).await.unwrap() else { panic!("expected typed Dominix revision"); };
            for request in [
                DeriveFit::Edit {
                    workspace, base, enforce_rufa_limits: false,
                    edits: FitEdits::Typed(vec![FitEdit::SetDroneActiveQuantity { stack_index: 0, active_quantity: 1 }]),
                },
                DeriveFit::Import {
                    workspace: Some(workspace), format: ImportFormat::EftCfg,
                    ship_type_id: Some(refine_drones::HELIOS),
                    inputs: vec!["[Stowed sibling]\nDrones_Inactive=Hobgoblin I,1\n".into(),
                        "[Observed]\nWarp Core Stabilizer I\nDrones_Active=Hobgoblin I,1\n".into()],
                },
                DeriveFit::Edit {
                    workspace: dominix_workspace, base: dominix.id, enforce_rufa_limits: true,
                    edits: FitEdits::Typed(vec![FitEdit::AddDrone { type_id: 2454, mutation: None, quantity: Some(1) }]),
                },
            ] {
                let started = Arc::new(tokio::sync::Notify::new());
                let worker_started = started.clone();
                let (release, wait) = std::sync::mpsc::channel();
                let wait = Mutex::new(wait);
                preview.scheduler = Scheduler::with_work(move |_, _, _, _| {
                    worker_started.notify_one();
                    let _ = wait.lock().unwrap().recv_timeout(std::time::Duration::from_secs(5));
                    Err(crate::EvaluationError::new("test_stop", "fit", "Worker released"))
                });
                let cancellation = CancellationToken::new();
                let pending = preview.derive(request, &cancellation);
                tokio::pin!(pending);
                tokio::select! {
                    result = &mut pending => panic!("derivation ended before cancellation: {result:?}"),
                    result = tokio::time::timeout(std::time::Duration::from_secs(5), started.notified()) => {
                        result.expect("candidate reaches the evaluation worker");
                    }
                }
                cancellation.cancel();
                let outcome = pending.await;
                release.send(()).unwrap();
                assert!(matches!(outcome, Err(issue) if issue.code == "cancelled"));
                let workspaces = preview.lock().unwrap();
                assert_eq!(workspaces.get(workspace).unwrap().len(), 1);
                assert_eq!(workspaces.get(dominix_workspace).unwrap().len(), 1);
                assert_eq!(workspaces.next_revision, dominix.id);
                assert_eq!(workspaces.revision(workspace, base, "base").unwrap().fit.drones[0].active_quantity, 0);
                assert_eq!(workspaces.revision(dominix_workspace, dominix.id, "base")
                    .unwrap().fit.drones[0].quantity, 1);
            }
        });
    }

    #[test]
    #[ignore = "requires the pinned Pyfa eve.db"]
    fn failed_helios_diagnostics_preserve_observed_fits_and_allow_repair() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let database = std::env::var_os("RUFA_EVE_DB").expect("set RUFA_EVE_DB");
        let mut preview = Preview::open(Path::new(&database)).unwrap();
        let evaluations = Arc::new(AtomicUsize::new(0));
        let worker_evaluations = evaluations.clone();
        preview.scheduler = Scheduler::with_work(move |_, _, _, _| {
            worker_evaluations.fetch_add(1, Ordering::Relaxed);
            Err(crate::EvaluationError::new(
                "local_engine_unavailable",
                "evaluation",
                "Test evaluator unavailable",
            ))
        });
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            let cancellation = CancellationToken::new();
            let observed = "Warp Core Stabilizer I\nDrones_Active=Hobgoblin I,1\n";
            let DeriveResult::Import { workspace, inputs } = preview.derive(
                DeriveFit::Import {
                    workspace: None,
                    format: ImportFormat::EftCfg,
                    ship_type_id: Some(refine_drones::HELIOS),
                    inputs: vec![
                        format!("\n \n[Observed]\n{observed}"),
                        format!("\n \n[Partial]\n{observed}Drones_Inactive=Warp Core Stabilizer I,1\n"),
                        "\n[Rejected]\nUnknown Module\n".into(),
                    ],
                },
                &cancellation,
            ).await.unwrap() else { panic!("expected ordered import outcomes"); };
            let [
                Imported::Accepted { input: 0, revision, fitting_diagnostics, eft_rack_observations: None, .. },
                Imported::Partial { input: 1, revision: partial, issues, fitting_diagnostics: partial_diagnostics, eft_rack_observations: None, .. },
                Imported::Rejected { input: 2, issue },
            ] = inputs.as_slice() else { panic!("unexpected outcomes: {inputs:?}"); };
            assert_eq!(issue.code, "unknown_module");
            assert_eq!(issue.field, "inputs[2].line[3]");
            assert_eq!(issues[0].code, "omitted_drone");
            assert_eq!(issues[0].field, "inputs[1].line[6]");
            for (index, (source, diagnostics)) in [(revision, fitting_diagnostics), (partial, partial_diagnostics)].into_iter().enumerate() {
                assert_eq!(source.drones[0].active_quantity, 1);
                let [issue] = diagnostics.as_slice() else { panic!("expected a diagnostic: {diagnostics:?}"); };
                assert_eq!(issue.field, format!("inputs[{index}].evaluation"));
                assert_eq!(issue.code, "local_engine_unavailable");
                assert_eq!(issue.detail, "Test evaluator unavailable");
                assert!(issue.retryable && issue.fitting_limit.is_none());
            }
            assert_eq!(evaluations.load(Ordering::Relaxed), 2);
            for active_quantity in [1, 0] {
                let DeriveResult::Edit { revision: child, warnings, .. } = preview.derive(
                    DeriveFit::Edit {
                        workspace, base: revision.id, enforce_rufa_limits: true,
                        edits: FitEdits::Typed(vec![FitEdit::SetDroneActiveQuantity { stack_index: 0, active_quantity }]),
                    },
                    &cancellation,
                ).await.unwrap() else { panic!("expected the permitted child"); };
                assert_eq!(child.parent, Some(revision.id));
                assert_eq!(child.drones[0].active_quantity, active_quantity);
                assert!(warnings.is_empty());
                let workspaces = preview.lock().unwrap();
                let stored = workspaces.revision(workspace, child.id, "revision").unwrap();
                assert_eq!(stored.content_hash.as_slice(), content_hash(stored.fit.as_ref(), "fit").unwrap().as_slice());
            }
            assert_eq!(evaluations.load(Ordering::Relaxed), 2);
        });
    }

    #[test]
    #[ignore = "requires the pinned Pyfa eve.db"]
    fn cancelled_report_never_returns_a_cached_export() {
        let database = std::env::var_os("RUFA_EVE_DB").expect("set RUFA_EVE_DB");
        let preview = Preview::open(Path::new(&database)).unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let DeriveResult::Create {
            workspace,
            revision,
        } = runtime
            .block_on(preview.derive(
                DeriveFit::Create {
                    workspace: None,
                    title: "Bare report".to_owned(),
                    ship_type_id: refine_data::KESTREL,
                },
                &CancellationToken::new(),
            ))
            .unwrap()
        else {
            panic!("expected created fit");
        };
        let request = || ExportFit {
            game_data_language: GameDataLanguage::En,
            workspace,
            revision: revision.id,
            format: ExportFormat::Stats,
            path: None,
            pilot: Some(PilotPreset::All5),
            loaded_charges: None,
            include_cargo: None,
        };
        runtime.block_on(async {
            let active = CancellationToken::new();
            let first = preview.export_fit(request(), &active).await.unwrap().text;
            let cancelled = CancellationToken::new();
            cancelled.cancel();
            let rejected = preview.export_fit(request(), &cancelled).await;
            assert!(matches!(rejected, Err(issue) if issue.code == "cancelled"));
            assert_eq!(
                preview.export_fit(request(), &active).await.unwrap().text,
                first
            );
        });
    }

    #[test]
    #[ignore = "requires the pinned Pyfa eve.db"]
    fn full_workspaces_report_limits_and_release_makes_room() {
        let database = std::env::var_os("RUFA_EVE_DB").expect("set RUFA_EVE_DB");
        let preview = Preview::open(Path::new(&database)).unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let import = |workspace| {
            runtime.block_on(preview.derive(
                DeriveFit::Import {
                    workspace,
                    format: ImportFormat::Eft,
                    ship_type_id: None,
                    inputs: vec!["[Kestrel, Limit check]".into()],
                },
                &CancellationToken::new(),
            ))
        };
        let DeriveResult::Import { workspace, .. } = import(None).unwrap() else {
            panic!("expected import result");
        };
        for _ in 1..MAX_REVISIONS {
            let DeriveResult::Import { inputs, .. } = import(Some(workspace)).unwrap() else {
                panic!("expected import result");
            };
            assert!(matches!(inputs.as_slice(), [Imported::Accepted { .. }]));
        }
        let DeriveResult::Import { inputs, .. } = import(Some(workspace)).unwrap() else {
            panic!("expected import result");
        };
        assert!(matches!(
            inputs.as_slice(),
            [Imported::Rejected { issue, .. }] if issue.code == "resource_limit" && issue.retryable
        ));
        for _ in 1..MAX_WORKSPACES {
            import(None).unwrap();
        }
        assert_eq!(import(None).unwrap_err().code, "resource_limit");
        let release = preview.release(ReleaseWorkspace { workspace }).unwrap();
        assert_eq!(release.released_revisions, MAX_REVISIONS);
        assert_eq!(
            import(Some(workspace)).unwrap_err().code,
            "unknown_workspace"
        );
        import(None).unwrap();
    }
}
