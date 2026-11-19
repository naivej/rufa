//! In-memory workspaces, saved fit capture, and fit comparisons.

mod combat_profiles;
mod dna;
mod eft;
mod eft_cfg;
mod esi;
mod esi_import;
mod ewar;
mod fleet;
#[cfg(windows)]
pub mod live_client;
#[cfg(windows)]
mod live_mcp;
mod model;
mod multi_buy;
#[cfg(windows)]
mod offline_mcp;
mod price;
mod profile_settings;
mod profile_storage;
mod profiles;
mod scheduler;
mod search;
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
    CapacitorEvaluation, CatalogError, Fit, Module, ModuleState, PYFA_BUILD, RefineEvaluator, Slot,
    VERSION, catalog, refine_data,
};
use eft::{EftCatalog, ImportIssue, MAX_CACHED_IMPORTS};
pub use fleet::{
    EvaluateFleet, EvaluateRemoteRepairGraph, EvaluateRemoteRepairTimeGraph, FleetEvaluation,
    RemoteRepairGraphEvaluation, RemoteRepairTimeEvaluation,
};
#[cfg(windows)]
pub use live_mcp::LiveDesktop;
#[cfg(windows)]
pub(crate) use live_mcp::inspect_live_replacement;
#[cfg(windows)]
pub use model::CaptureLiveFit;
pub use model::{
    AttachProfile, AttachResult, CaptureFit, CaptureResult, ComparisonMetrics, ComparisonRequest,
    DeriveFit, DeriveResult, Environment, EvaluateFits, EvaluateLocalFits, EvaluationResult,
    ExportFit, ExportResult, ImportFormat, Issue, LocalEvaluationResult, ReleaseResult,
    ReleaseWorkspace, RetainFit, RetentionResult,
};
use model::{
    CapacitorEnvironment, Change, ExportFormat, FitEdit, FittedModule, GraphEnvironment,
    Implementation, Imported, LOCAL_SETTINGS, Limits, LocalFittingEnvironment, LocalVariant,
    PilotPreset, RevisionOrigin, RevisionView, SETTINGS, SupportedModule, Variant,
};
#[cfg(windows)]
pub use offline_mcp::{
    PrepareOfflineSave, PreparedOfflineSave, RecoverDeletedFit, RecoverSaveReceipt, SaveFit,
    SaveResult,
};
pub use price::{EstimateFitPrice, PriceEstimate};
#[cfg(windows)]
pub use profile_storage::managed_save::{
    CoordinatedOfflineProfile, LiveReplacement, ManagedLiveProfile, ManagedWrite,
    OfflineSaveCommand, OfflineSaveReceipt, ReplacementBase, inspect_profile_generation,
    verify_live_install, verify_offline_save,
};
use profiles::{Attachment, MAX_PROFILES, Profiles, SAVED_DATA_SCHEMA, SavedSource};
use scheduler::{MAX_CACHED_RESULTS, MAX_EVALUATIONS, MAX_WORKERS, ScheduledPilot, Scheduler};
pub use search::{SearchHandle, SearchObjective, SearchRequest, SearchStatus};

const MAX_WORKSPACES: usize = 8;
const MAX_REVISIONS: usize = 32;
const MAX_IMPORTS: usize = 8;
const MAX_EFT_BYTES: usize = 4096;
const MAX_EFT_LINES: usize = 32;
// The only admitted equipment whose group has a one-module fitting restriction.
const DAMAGE_CONTROL_I: crate::TypeId = 2046;
const MAX_EDITS: usize = 8;
const MAX_VARIANTS: usize = 8;
const MAX_COMPARISONS: usize = 16;
const REFINE_REVISION: &str = "6c4b7617b52dd6ea6172d6723b45ffcd8e3a416e";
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

/// One client's in-memory workspaces, verified game data, and bounded evaluator.
pub struct Preview {
    catalog: EftCatalog,
    profiles: Mutex<Profiles>,
    workspaces: Mutex<Workspaces>,
    engine: Arc<RefineEvaluator>,
    scheduler: Scheduler,
    comparisons: Semaphore,
    searches: search::Searches,
    #[cfg(windows)]
    offline_registration: Option<offline_mcp::OfflineRegistration>,
}

impl Preview {
    pub fn open(eve_db: &Path) -> Result<Self, CatalogError> {
        let db = catalog::open_verified(eve_db)?;
        let engine = Arc::new(RefineEvaluator::from_verified(&db)?);
        Ok(Self {
            catalog: EftCatalog::from_verified(&db)?,
            profiles: Mutex::new(Profiles::default()),
            workspaces: Mutex::new(Workspaces::default()),
            scheduler: Scheduler::new(engine.clone(), eve_db.to_path_buf()),
            engine,
            comparisons: Semaphore::new(MAX_COMPARISONS),
            searches: search::Searches::new(),
            #[cfg(windows)]
            offline_registration: None,
        })
    }

    pub fn describe(&self) -> Environment {
        Environment {
            implementation: implementation(),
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
            pilots: [PilotPreset::All0, PilotPreset::All5, PilotPreset::Captured],
            settings: SETTINGS,
            capacitor: CapacitorEnvironment {
                tool: "evaluate_fits",
                coverage: "Use the example Kestrel with its afterburner and shield booster active or online. Register a schedule fit for the warp core stabilizer, projected effects or spool at All 5, or the railgun at All 0 or All 5. The railgun accepts factor_reload on or off. The Vedmak trace supports up to 120 seconds.",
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
                ecm_burst_coverage: "Use the example Kestrel, All 0 or All 5, uniform incoming damage, hisec and reload off. The afterburner and shield booster can each be active or online. The graph assumes a successful burst every 30 s. Register the example Kestrel with one or two scan-resolution-scripted Remote Sensor Dampener II modules in mid slots 2 and 3. They may be active or online. No drones or incoming projections. The damp toggle defaults on. Enemy DPS defaults to 200, scan resolution to 700 mm, uptime adjustment to 1 s and maximum cycles to 3.",
                lock_time_coverage: "The example Kestrel with All 0 or All 5. Afterburner and shield booster may each be active or online. Supply 1 to 201 strictly increasing finite target signatures of at least 1 m.",
                simulated_capacitor_coverage: "The example Kestrel with All 0 or All 5 and reload off. Afterburner and shield booster may each be active or online. Use capacitor_amount_gj by time and supply marker times, a plot range, or both. Starting charge defaults to 100 percent.",
                mobility_coverage: "The example Kestrel with All 0 or All 5. Afterburner and shield booster may each be active or online. Sample 1 to 201 ordered times from 0 to 3600 seconds. Bump targets default to 1,300,000,000 kg and inertia 0.015. Both inputs must be finite and nonnegative. Mass must remain finite through Pyfa's million-kg conversion.",
                warp_time_coverage: "The example Kestrel with All 0 or All 5 and afterburner and shield booster active or online. Up to 201 marker distances and a 500-interval plot, in metres, normalized through Pyfa kilometres. Plot bounds clip to the fit warp range. Equal clipped endpoints return one point.",
                ewar_coverage: "Register a Kestrel with one or two matching 527 webs, 12267 neutralizers, or 1969 dampeners with 29015 range scripts in active or online states. The lock_range_damp series accepts distances through 400000 m; web and neutralizer through 300000 m. All 0 or All 5. Incoming projections are outside scope.",
                missile_graph_coverage: "Use the example Kestrel with All 5, active afterburner and shield booster, no projections, and one of two target profiles: radius 25 m, signature 38 m, speed 350 m/s, angle 90 degrees; or radius 250 m, signature 400 m, speed 60 m/s, angle 90 degrees. Source speed is 120 m/s at 25 degrees. Supply 1Ã¢â‚¬â€œ201 ordered distances from 0 to 300000 m. Captured hisec Kestrels with fit implants, no projections and reload off support this graph. Use capture_fit with combat_profiles=true. Omitted physical target and resistance fractions independently inherit from the captured target. Its target angle is fixed at 90 degrees. Explicit values override the corresponding component. Use All 5 or an equivalent captured pilot.",
                application_profile_coverage: "Use the original Kestrel, All 5 and the two documented missile targets; t1/navy/all ammunition and zero, mixed [0.6,0.1,0,0.9] or full kinetic [0,0,1,0] resistance. Distance is 0Ã¢â‚¬â€œ100000 m and DPS is HP/s: provide 1Ã¢â‚¬â€œ201 ordered markers and optionally the full 251-point segment over the chosen 0Ã¢â‚¬â€œ100 km range. The admitted view imposes no lock cutoff, applies target resistance and has no projected effects; projected fits are rejected. Attacker speed is 120 m/s at 25 degrees. The pinned fixture enables Ignore Lock Range and Apply Projected. An EFT fit with four Light Missile Launcher II supports the large target at zero resistance and All ammunition tier. It reports Pyfa marker ammunition and separate plot segments at the transition.",
                spool_time_graph_coverage: "Register the Vedmak capacitor schedule fit (47270, one active 47273 with 47886), All 5, no drones or projections. Damage Stats time markers use 1-201 increasing seconds from 0 to 600, begin at zero spool and include the initial volley. The only admitted physical target has radius 100 m, signature 400 m, speed 0 and angle 0, at 10000 m with zero resists; ignore lock range is true. Attacker speed is zero. Reload occurs outside this window. Select dps, volley or damage. This request returns markers.",
                missile_time_graph_coverage: "Use the example Kestrel with All 5, four active Light Missile Launcher I with Scourge Light Missile, and the same two explicit targets and resistance fractions as missile_graph. Supply up to 201 ordered times and one optional plot range from 0 to 2500 seconds. Use series dps, volley, or damage. Supply distance_m to apply range and the requested lock cutoff. To check a web projection, replace Cap Recharger I in medium slot 2 with an active Stasis Webifier II (527). apply_projected defaults to true and applies the fitted web at the requested distance. With no distance it applies its full effect. Pyfa's time graph includes the missile magazine reload. Saved sources and other projections are outside this scope.",
            },
            local_fitting: LocalFittingEnvironment {
                tool: "evaluate_local_fits",
                coverage: "Guarded bare hull, selected local modules, cargo, mode and ordinary light-drone families. Hull, equipment, role and state combinations are checked for each candidate. The broader offline catalog is not exposed by this tool.",
                validation_status: "Qualified only for the maintained family cases and six reported result groups against the pinned Pyfa tuple.",
                metrics: RefineEvaluator::METRIC_FIELDS,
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
                candidates_per_call: MAX_VARIANTS,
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
                comparisons_in_progress: MAX_COMPARISONS,
                evaluations_in_progress: MAX_EVALUATIONS,
                evaluation_workers: MAX_WORKERS,
                cached_evaluations: MAX_CACHED_RESULTS,
                cached_imports: MAX_CACHED_IMPORTS,
                profiles: MAX_PROFILES,
            },
        }
    }

    pub fn attach_profile(&self, request: AttachProfile) -> Result<AttachResult, Issue> {
        let attachment = Attachment::open(Path::new(&request.save_directory))?;
        let profile = self.profiles()?.register(attachment)?;
        Ok(AttachResult {
            profile,
            saved_data_schema: SAVED_DATA_SCHEMA,
            source_state: "persisted",
            pyfa_target: PYFA_BUILD,
            profile_version_status: "unverified",
        })
    }

    pub fn capture_fit(&self, request: CaptureFit) -> Result<CaptureResult, Issue> {
        let attachment = self.profiles()?.get(request.profile)?;
        let loaded = if request.combat_profiles {
            attachment.capture_with_profiles(request.profile, request.fit_id, true)?
        } else {
            attachment.capture(request.profile, request.fit_id)?
        };
        let revision = Revision::new(
            None,
            loaded.title.into(),
            RevisionSource::Saved(loaded.origin),
            Arc::new(loaded.fit),
        )?;
        let mut workspaces = self.lock()?;
        let workspace = workspaces.select(request.workspace)?;
        let revision = workspaces.insert(workspace, revision)?;
        Ok(CaptureResult {
            workspace,
            revision,
        })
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

    pub fn export_fit(&self, request: ExportFit) -> Result<ExportResult, Issue> {
        let cargo_format = match request.format {
            ExportFormat::Eft => Some("EFT"),
            ExportFormat::MultiBuy => Some("MultiBuy"),
            ExportFormat::Esi => Some("ESI"),
            ExportFormat::Xml => Some("XML"),
            _ => None,
        };
        let supports_toggles = matches!(request.format, ExportFormat::Eft | ExportFormat::MultiBuy);
        if !supports_toggles && request.loaded_charges.is_some() {
            return Err(Issue::new(
                "unsupported_export_option",
                "loaded_charges",
                "The loaded_charges option applies to EFT and MultiBuy export.",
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
        let supports_esi_origin = matches!(
            request.format,
            ExportFormat::Eft | ExportFormat::Esi | ExportFormat::Xml
        );
        let supported_origin = match &revision.source {
            RevisionSource::Eft(_) => true,
            RevisionSource::Dna(_) | RevisionSource::Xml(_) | RevisionSource::EftCfg(_) => {
                cargo_format.is_some()
            }
            RevisionSource::Esi(_) => supports_esi_origin,
            _ => false,
        };
        if !supported_origin {
            return Err(Issue::new(
                "unsupported_export_origin",
                "revision",
                if supports_esi_origin {
                    "EFT, XML and ESI export support Kestrel EFT, EFT Config, DNA, XML and ESI imports and their edits and forks."
                        .to_owned()
                } else if let Some(format) = cargo_format {
                    format!(
                        "{format} supports Kestrel EFT, EFT Config, DNA and XML imports and their edits and forks."
                    )
                } else {
                    "Export supports Kestrel EFT imports and their edits and forks only.".to_owned()
                },
                false,
            ));
        }
        let quantities = self.engine.dna_charges();
        let admitted = dna::validate(&revision.fit, quantities, cargo_format.is_some())?;
        if let Some(format) = cargo_format
            && admitted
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
        let optional_cargo = if request.include_cargo.unwrap_or(true) {
            &revision.fit.cargo[..]
        } else {
            &[]
        };
        let text = match request.format {
            ExportFormat::Dna => dna::export(&admitted, quantities),
            ExportFormat::ChatLink => format!(
                "<url=fitting:{}>{}</url>",
                dna::export(&admitted, quantities),
                revision.title
            ),
            ExportFormat::Eft => self.catalog.export(
                &admitted,
                &revision.title,
                request.loaded_charges.unwrap_or(true),
                optional_cargo,
            ),
            ExportFormat::Xml => xml::export(
                &self.catalog,
                &admitted,
                quantities,
                &revision.fit.cargo,
                &revision.title,
            )?,
            ExportFormat::MultiBuy => multi_buy::export(
                &self.catalog,
                &admitted,
                quantities,
                request.loaded_charges.unwrap_or(true),
                optional_cargo,
            ),
            ExportFormat::Esi => esi::export(&admitted, &revision.fit.cargo, &revision.title)?,
        };
        Ok(ExportResult {
            workspace: request.workspace,
            revision: request.revision,
            format: request.format,
            text,
        })
    }

    pub fn derive(&self, request: DeriveFit) -> Result<DeriveResult, Issue> {
        match request {
            DeriveFit::Import {
                workspace,
                format,
                inputs,
            } => self.import(workspace, format, inputs),
            DeriveFit::Register {
                workspace,
                title,
                fit,
            } => {
                if title.trim().is_empty() || title.len() > 128 {
                    return Err(Issue::new(
                        "invalid_title",
                        "title",
                        "Use a fit title of 1 to 128 bytes.",
                        false,
                    ));
                }
                let is_missile_web = fit.modules.len() > 2
                    && fit
                        .modules
                        .iter()
                        .any(|module| module.type_id == refine_data::WEBIFIER_II);
                let fit = if is_missile_web {
                    fleet::normalize_missile_web(*fit)?
                } else if fit.modules.iter().any(|m| m.type_id == 1969)
                    && fit.modules.iter().any(|m| m.type_id != 1969)
                {
                    fleet::normalize_ecm_damps(*fit)?
                } else if ewar::applies(&fit) {
                    ewar::normalize(*fit)?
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
                })
            }
            DeriveFit::Edit {
                workspace,
                base,
                edits,
            } => self.edit(workspace, base, edits),
            DeriveFit::Fork { workspace, base } => {
                let (workspace, revision) = self.lock()?.fork(workspace, base)?;
                Ok(DeriveResult::Fork {
                    workspace,
                    revision,
                })
            }
        }
    }

    fn import(
        &self,
        workspace: Option<u64>,
        format: ImportFormat,
        inputs: Vec<String>,
    ) -> Result<DeriveResult, Issue> {
        check_length("inputs", inputs.len(), MAX_IMPORTS)?;
        let parsed: Vec<_> = inputs
            .into_iter()
            .enumerate()
            .map(|(index, raw)| {
                if matches!(format, ImportFormat::Esi) {
                    let (title, fit, issues) = esi_import::import(&self.catalog, &raw, index)?;
                    return Ok((Revision::new(None, title.into(), RevisionSource::Esi(raw.into()), Arc::new(fit))?, issues));
                }
                if matches!(format, ImportFormat::Xml) {
                    let (title, fit, issues) = xml::import(&self.catalog, &raw, index)?;
                    return Ok((Revision::new(None, title.into(), RevisionSource::Xml(raw.into()), Arc::new(fit))?, issues));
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
                    let (title, fit, issues) = eft_cfg::import(&self.catalog, &raw, index)?;
                    return Ok((Revision::new(None, title.into(), RevisionSource::EftCfg(raw), Arc::new(fit))?, issues));
                }
                if matches!(format, ImportFormat::Dna) {
                    let (title, fit) = dna::import(&raw).map_err(|mut issue| {
                        issue.field = format!("inputs[{index}]");
                        issue
                    })?;
                    return Ok((Revision::new(None, title.into(), RevisionSource::Dna(raw), Arc::new(fit))?, Vec::new()));
                }
                let imported = self.catalog.import_cached(raw.clone()).map_err(|issue| in_input(index, issue))?;
                Ok((
                    Revision::new(
                        None,
                        imported.title.clone(),
                        RevisionSource::Eft(raw),
                        imported.fit.clone(),
                    )?,
                    imported.issues.iter().cloned().map(|issue| in_input(index, issue)).collect::<Vec<_>>(),
                ))
            })
            .collect();
        let mut workspaces = self.lock()?;
        let workspace = workspaces.select(workspace)?;
        let inputs = parsed
            .into_iter()
            .enumerate()
            .map(|(input, parsed)| {
                match parsed.and_then(|(revision, issues)| {
                    workspaces
                        .insert(workspace, revision)
                        .map(|revision| (revision, issues))
                }) {
                    Ok((revision, issues)) if issues.is_empty() => {
                        Imported::Accepted { input, revision }
                    }
                    Ok((revision, issues)) => Imported::Partial {
                        input,
                        revision,
                        issues,
                    },
                    Err(issue) => Imported::Rejected { input, issue },
                }
            })
            .collect();
        Ok(DeriveResult::Import { workspace, inputs })
    }

    fn edit(&self, workspace: u64, base: u64, edits: Vec<FitEdit>) -> Result<DeriveResult, Issue> {
        check_length("edits", edits.len(), MAX_EDITS)?;
        let original = self.lock()?.revision(workspace, base, "base")?;
        let mut fit = (*original.fit).clone();
        let changes = edits
            .into_iter()
            .enumerate()
            .map(|(index, edit)| apply_edit(&mut fit, index, edit))
            .collect::<Result<_, _>>()?;
        let updated = Revision::new(
            Some(base),
            original.title.clone(),
            original.source.clone(),
            Arc::new(fit),
        )?;
        let revision = self.lock()?.insert(workspace, updated)?;
        Ok(DeriveResult::Edit {
            workspace,
            revision,
            changes,
        })
    }

    pub async fn evaluate(
        &self,
        request: EvaluateFits,
        cancellation: &CancellationToken,
    ) -> Result<EvaluationResult, Issue> {
        check_length("revisions", request.revisions.len(), MAX_VARIANTS)?;
        check_length("pilots", request.pilots.len(), 3)?;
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
        if let ComparisonRequest::Graph { graph, .. } = &request.metrics {
            graph.validate().map_err(Issue::from)?;
        }
        if let ComparisonRequest::LockGraph { lock_graph } = &request.metrics {
            lock_graph.validate().map_err(Issue::from)?;
        }
        if let ComparisonRequest::EcmBurstGraph { ecm_burst_graph } = &request.metrics {
            ecm_burst_graph.validate().map_err(Issue::from)?;
        }
        if let ComparisonRequest::MobilityGraph { mobility_graph } = &request.metrics {
            mobility_graph.validate().map_err(Issue::from)?;
        }
        if let ComparisonRequest::WarpGraph { warp_graph } = &request.metrics {
            warp_graph.validate().map_err(Issue::from)?;
        }
        if let ComparisonRequest::EwarGraph { ewar_graph } = &request.metrics {
            ewar_graph.validate().map_err(Issue::from)?;
        }
        if let ComparisonRequest::ApplicationProfile {
            application_profile,
        } = &request.metrics
        {
            application_profile.validate().map_err(Issue::from)?;
        }
        if let ComparisonRequest::MissileGraph { missile_graph } = &request.metrics {
            missile_graph.validate().map_err(Issue::from)?;
        }
        if let ComparisonRequest::SpoolTimeGraph { spool_time_graph } = &request.metrics {
            spool_time_graph.validate().map_err(Issue::from)?;
        }
        if let ComparisonRequest::MissileTimeGraph { missile_time_graph } = &request.metrics {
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
        let revisions: Vec<_> = {
            let workspaces = self.lock()?;
            let workspace = workspaces.get(request.workspace)?;
            request
                .revisions
                .iter()
                .map(|id| workspace.get(id).cloned())
                .collect()
        };
        let mut variants = Vec::with_capacity(revisions.len() * request.pilots.len());
        for (index, (revision, input)) in request.revisions.into_iter().zip(revisions).enumerate() {
            for &pilot in &request.pilots {
                if cancellation.is_cancelled() {
                    return Err(Issue::new(
                        "cancelled",
                        "revisions",
                        "Comparison cancelled.",
                        true,
                    ));
                }
                let (outcome, saved_pilot_revision, profiles) = match &input {
                    Some(input) => match input.pilot(pilot, &request.metrics) {
                        Ok((scheduled, saved_revision)) => {
                            match input.resolve_profiles(request.metrics.clone()) {
                                Ok((requested, profiles)) => (
                                    self.scheduler
                                        .evaluate(
                                            input.fit.clone(),
                                            input.content_hash,
                                            scheduled,
                                            requested,
                                            cancellation,
                                        )
                                        .await,
                                    saved_revision,
                                    profiles,
                                ),
                                Err(issue) => (Err(issue), None, None),
                            }
                        }
                        Err(issue) => (Err(issue), None, None),
                    },
                    None => (
                        Err(unknown_revision(format!("revisions[{index}]"), revision)),
                        None,
                        None,
                    ),
                };
                if cancellation.is_cancelled() {
                    return Err(Issue::new(
                        "cancelled",
                        "revisions",
                        "Comparison cancelled.",
                        true,
                    ));
                }
                variants.push(match outcome {
                    Ok(metrics) => Variant::Complete {
                        revision,
                        pilot,
                        metrics: (*metrics).clone(),
                        saved_pilot_revision,
                        profiles: profiles.map(Box::new),
                    },
                    Err(issue) => Variant::Failed {
                        revision,
                        pilot,
                        issue,
                    },
                });
            }
        }
        Ok(EvaluationResult {
            implementation: match &request.metrics {
                ComparisonRequest::Fitting => implementation(),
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
                    coverage: "Kestrel shield and capacitor graphs by charge or passive time",
                    ..implementation()
                },
                ComparisonRequest::EcmBurstGraph { .. } => Implementation {
                    coverage: "Kestrel ECM Burst graph markers with up to two scripted scan-resolution dampeners and no drones",
                    ..implementation()
                },
                ComparisonRequest::LockGraph { .. } => Implementation {
                    coverage: "Kestrel Lock Time graph by target signature",
                    ..implementation()
                },
                ComparisonRequest::MobilityGraph { .. } => Implementation {
                    coverage: "Kestrel Mobility graph by time",
                    ..implementation()
                },
                ComparisonRequest::WarpGraph { .. } => Implementation {
                    coverage: "Kestrel Warp Time graph by distance",
                    ..implementation()
                },
                ComparisonRequest::EwarGraph { .. } => Implementation {
                    coverage: "Kestrel web, neutralizer and lock range damp graphs",
                    ..implementation()
                },
                ComparisonRequest::ApplicationProfile { .. } => Implementation {
                    coverage: "Kestrel missile Application Profile",
                    ..implementation()
                },
                ComparisonRequest::MissileGraph { .. } => Implementation {
                    coverage: "Kestrel applied missile range graph",
                    ..implementation()
                },
                ComparisonRequest::SpoolTimeGraph { .. } => Implementation {
                    coverage: "Vedmak Damage Stats spool time markers, stationary target at 10 km",
                    ..implementation()
                },
                ComparisonRequest::MissileTimeGraph { .. } => Implementation {
                    coverage: "Kestrel missile damage, volley and DPS by time",
                    ..implementation()
                },
            },
            workspace: request.workspace,
            settings: match &request.metrics {
                ComparisonRequest::Fitting | ComparisonRequest::Profiles { .. } => SETTINGS,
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
                ComparisonRequest::Graph { .. }
                | ComparisonRequest::EcmBurstGraph { .. }
                | ComparisonRequest::LockGraph { .. }
                | ComparisonRequest::MobilityGraph { .. }
                | ComparisonRequest::WarpGraph { .. }
                | ComparisonRequest::EwarGraph { .. }
                | ComparisonRequest::MissileGraph { .. }
                | ComparisonRequest::SpoolTimeGraph { .. }
                | ComparisonRequest::MissileTimeGraph { .. }
                | ComparisonRequest::ApplicationProfile { .. } => LOCAL_SETTINGS,
            },
            requested_metrics: request.metrics,
            variants,
        })
    }

    pub async fn evaluate_local(
        &self,
        request: EvaluateLocalFits,
        cancellation: &CancellationToken,
    ) -> Result<LocalEvaluationResult, Issue> {
        check_length("candidates", request.candidates.len(), MAX_VARIANTS)?;
        let _permit = self.comparisons.try_acquire().map_err(|_| {
            Issue::new(
                "resource_limit",
                "candidates",
                "Wait for an active comparison to finish.",
                true,
            )
        })?;
        let mut variants = Vec::with_capacity(request.candidates.len());
        for (index, candidate) in request.candidates.into_iter().enumerate() {
            if cancellation.is_cancelled() {
                return Err(Issue::new(
                    "cancelled",
                    "candidates",
                    "Comparison cancelled.",
                    true,
                ));
            }
            if candidate.fit.modules.iter().any(|m| m.type_id == 2404) {
                variants.push(LocalVariant::Failed {
                    index,
                    pilot: candidate.pilot,
                    issue: Issue::new(
                        "unsupported_graph_fit",
                        "fit.modules",
                        "Light Missile Launcher II is supported only by an EFT-imported Application Profile fit.",
                        false,
                    ),
                });
                continue;
            }
            let fit_hash = content_hash(&candidate.fit, "fit")?.into();
            let pilot = candidate.pilot;
            let scenario = LOCAL_SETTINGS.scenario(pilot.clone());
            let scenario_hash = content_hash(&scenario, "scenario")?.into();
            let outcome = self
                .scheduler
                .evaluate(
                    Arc::new(candidate.fit),
                    fit_hash,
                    ScheduledPilot::Local {
                        scenario: Arc::new(scenario),
                        scenario_hash,
                    },
                    ComparisonRequest::Fitting,
                    cancellation,
                )
                .await;
            if cancellation.is_cancelled() {
                return Err(Issue::new(
                    "cancelled",
                    "candidates",
                    "Comparison cancelled.",
                    true,
                ));
            }
            variants.push(match outcome {
                Ok(result) => {
                    let ComparisonMetrics::Fitting(metrics) = result.as_ref() else {
                        unreachable!("The local request selects fitting metrics.");
                    };
                    LocalVariant::Complete {
                        index,
                        pilot,
                        metrics: metrics.clone(),
                    }
                }
                Err(issue) => LocalVariant::Failed {
                    index,
                    pilot,
                    issue,
                },
            });
        }
        Ok(LocalEvaluationResult {
            implementation: Implementation {
                coverage: "guarded local fitting families",
                validation_status: "qualified maintained family cases and six result groups",
                ..implementation()
            },
            settings: LOCAL_SETTINGS,
            variants,
        })
    }

    pub fn retain_in_memory(
        &self,
        workspace: u64,
        revision: u64,
    ) -> Result<RetentionResult, Issue> {
        self.lock()?.revision(workspace, revision, "revision")?;
        Ok(RetentionResult::Memory {
            workspace,
            revision,
            pinned: true,
            expiry: "workspace_release_or_process_exit",
        })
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

impl Workspaces {
    fn fork(&mut self, workspace: u64, base: u64) -> Result<(u64, RevisionView), Issue> {
        let original = self.revision(workspace, base, "base")?;
        let revision = Revision {
            parent: Some(base),
            title: original.title.clone(),
            source: original.source.clone(),
            fit: original.fit.clone(),
            content_hash: original.content_hash,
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
    title: Arc<str>,
    source: RevisionSource,
    fit: Arc<Fit>,
    content_hash: [u8; 32],
}

#[derive(Clone)]
enum RevisionSource {
    Eft(Arc<str>),
    EftCfg(Arc<str>),
    Dna(Arc<str>),
    Xml(Arc<str>),
    Esi(Arc<str>),
    Typed,
    Saved(Arc<SavedSource>),
    #[cfg(windows)]
    Live(Arc<live_mcp::LiveSource>),
}

impl Revision {
    fn saved_missile_context(&self) -> bool {
        matches!(&self.source, RevisionSource::Saved(source)
            if source.provenance.settings.security == "hisec" && source.provenance.settings.implant_source == "fit")
    }

    fn resolve_profiles(
        &self,
        metrics: ComparisonRequest,
    ) -> Result<(ComparisonRequest, Option<combat_profiles::ResolvedProfiles>), Issue> {
        #[cfg(windows)]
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
            && (!matches!(&metrics, ComparisonRequest::ApplicationProfile { .. })
                || !matches!(&self.source, RevisionSource::Eft(_)))
        {
            return Err(Issue::new(
                "unsupported_graph_fit",
                "fit.modules",
                "Light Missile Launcher II is supported only by an EFT-imported Application Profile fit.",
                false,
            ));
        }
        let saved = match &self.source {
            RevisionSource::Saved(source) => source.provenance.combat_profiles.unwrap_or_default(),
            _ => combat_profiles::SavedCombatProfiles::default(),
        };
        let (metrics, resolved) = match metrics {
            ComparisonRequest::EcmBurstGraph { .. }
                if matches!(&self.source, RevisionSource::Saved(_)) =>
            {
                return Err(Issue::new(
                    "unsupported_graph_fit",
                    "fit",
                    "Use the imported example Kestrel. Captured EWAR projections and saved damage patterns are outside the qualified ECM Burst scope.",
                    false,
                ));
            }
            ComparisonRequest::EwarGraph { .. }
            | ComparisonRequest::ApplicationProfile { .. }
            | ComparisonRequest::SpoolTimeGraph { .. }
            | ComparisonRequest::MissileTimeGraph { .. }
                if matches!(&self.source, RevisionSource::Saved(_)) =>
            {
                return Err(Issue::new(
                    "unsupported_graph_fit",
                    "fit",
                    "Saved sources are outside the qualified graph scope because captured projected effects are not included.",
                    false,
                ));
            }
            ComparisonRequest::MissileGraph { mut missile_graph } => {
                if matches!(&self.source, RevisionSource::Saved(_)) && !self.saved_missile_context()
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
                    ComparisonRequest::MissileGraph { missile_graph },
                    Some(resolved),
                ));
            }
            _ if self.saved_missile_context() => {
                return Err(Issue::new(
                    "unsupported_capture_scope",
                    "fit.settings",
                    "This saved hisec Kestrel with fit implants is qualified for the applied missile graph.",
                    false,
                ));
            }
            ComparisonRequest::Profiles { profiles } => {
                let resolved =
                    profiles.resolve(saved, "metrics.profiles.incoming_damage_weights")?;
                (
                    ComparisonRequest::Profiles {
                        profiles: combat_profiles::CombatProfileRequest {
                            incoming_damage_weights: Some(resolved.incoming_damage_weights),
                            target: Some(resolved.target),
                        },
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
        Ok(Self {
            parent,
            title,
            source,
            fit,
            content_hash,
        })
    }

    fn view(&self, id: u64) -> RevisionView {
        let mut racks: BTreeMap<_, _> = fleet::racks(self.fit.ship_type_id)
            .iter()
            .map(|&(rack, capacity)| (rack, vec![None; capacity]))
            .collect();
        for module in &self.fit.modules {
            let supported = supported_module(module);
            let rack = racks.get_mut(&supported.slot()).expect("supported rack");
            rack[module.slot_index.expect("imported rack position") as usize] =
                Some(module_view(module, supported));
        }
        RevisionView {
            id,
            parent: self.parent,
            title: self.title.to_string(),
            ship_type_id: self.fit.ship_type_id,
            racks,
            implants: self.fit.implants.clone(),
            cargo: self.fit.cargo.clone(),
            source: match &self.source {
                RevisionSource::Eft(text) => RevisionOrigin::Eft { bytes: text.len() },
                RevisionSource::EftCfg(text) => RevisionOrigin::EftCfg { bytes: text.len() },
                RevisionSource::Dna(text) => RevisionOrigin::Dna { bytes: text.len() },
                RevisionSource::Xml(text) => RevisionOrigin::Xml { bytes: text.len() },
                RevisionSource::Esi(text) => RevisionOrigin::Esi { bytes: text.len() },
                RevisionSource::Typed => RevisionOrigin::Typed,
                RevisionSource::Saved(source) => RevisionOrigin::Saved {
                    capture: Box::new(source.provenance.clone()),
                },
                #[cfg(windows)]
                RevisionSource::Live(source) => RevisionOrigin::Live {
                    capture: Box::new(source.provenance.clone()),
                },
            },
        }
    }

    fn pilot(
        &self,
        pilot: PilotPreset,
        metrics: &ComparisonRequest,
    ) -> Result<(ScheduledPilot, Option<String>), Issue> {
        if pilot != PilotPreset::Captured {
            return Ok((ScheduledPilot::Preset(pilot), None));
        }
        #[cfg(windows)]
        if let RevisionSource::Live(source) = &self.source {
            return Ok((
                ScheduledPilot::Saved {
                    scenario: source.scenario.clone(),
                    scenario_hash: source.scenario_hash,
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
        if matches!(metrics, ComparisonRequest::MissileGraph { .. }) {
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
        Ok((
            ScheduledPilot::Saved {
                scenario: source.scenario.clone(),
                scenario_hash: source.scenario_hash,
            },
            Some(source.provenance.pilot_revision.clone()),
        ))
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

fn apply_edit(fit: &mut Fit, index: usize, edit: FitEdit) -> Result<Change, Issue> {
    let (slot, slot_index) = match edit {
        FitEdit::SetCharge {
            slot, slot_index, ..
        }
        | FitEdit::SetState {
            slot, slot_index, ..
        } => (slot, slot_index),
    };
    let field = |name: &str| format!("edits[{index}].{name}");
    let module = fit
        .modules
        .iter_mut()
        .find(|module| {
            module.slot_index == Some(slot_index) && supported_module(module).slot() == slot
        })
        .ok_or_else(|| {
            Issue::new(
                "empty_slot",
                field("slot_index"),
                format!("There is no module in {slot:?} slot {slot_index}."),
                false,
            )
        })?;
    let supported = supported_module(module);
    let before = module_view(module, supported);
    match edit {
        FitEdit::SetCharge { charge_type_id, .. } => {
            if !supported.charges.contains(&charge_type_id) {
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
            if state == ModuleState::Overheated
                || (state == ModuleState::Active && !supported.has_active_state)
            {
                return Err(Issue::new(
                    "unsupported_module_state",
                    field("state"),
                    "Select a supported unheated state for this module.",
                    false,
                ));
            }
            module.state = Some(state);
        }
    }
    Ok(Change {
        slot,
        slot_index,
        before,
        after: module_view(module, supported),
    })
}

fn module_view(module: &Module, support: &refine_data::ModuleSupport) -> FittedModule {
    FittedModule {
        type_id: module.type_id,
        charge_type_id: module.charge_type_id,
        state: module.state.unwrap_or_else(|| support.default_state()),
        spool: module.spool,
    }
}

fn supported_module(module: &Module) -> &'static refine_data::ModuleSupport {
    fleet::module_support(module.type_id).expect("workspace contains validated module types")
}

fn in_input(index: usize, issue: ImportIssue) -> Issue {
    Issue::new(
        issue.code,
        format!("inputs[{index}].line[{}]", issue.line),
        issue.detail,
        false,
    )
}

fn append_imported_module(
    racks: &mut [Vec<Module>; 3],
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
        _ => unreachable!("ordinary Kestrel import rack"),
    };
    let modules = &mut racks[rack];
    let restricted =
        spec.id == DAMAGE_CONTROL_I && modules.iter().any(|module| module.type_id == spec.id);
    if modules.len() == KESTREL_RACKS[rack].1 && !(restrict_before_capacity && restricted) {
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
    modules.push(Module {
        type_id: spec.id,
        charge_type_id,
        slot_index: Some(modules.len() as u32),
        state: Some(spec.default_state()),
        range_m: None,
        spool: None,
        mutation: None,
    });
    None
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
    fn full_workspaces_report_limits_and_release_makes_room() {
        let database = std::env::var_os("RUFA_EVE_DB").expect("set RUFA_EVE_DB");
        let preview = Preview::open(Path::new(&database)).unwrap();
        let import = |workspace| {
            preview.derive(DeriveFit::Import {
                workspace,
                format: ImportFormat::Eft,
                inputs: vec!["[Kestrel, Limit check]".into()],
            })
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
