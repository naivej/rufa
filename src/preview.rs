//! In-memory workspaces, saved fit capture, and single-ship comparisons.

mod eft;
mod model;
mod profile_settings;
mod profile_storage;
mod profiles;
mod scheduler;

use std::{
    collections::{BTreeMap, HashMap},
    path::Path,
    sync::{Arc, Mutex},
};

use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

use crate::{
    CatalogError, Fit, Module, ModuleState, PYFA_BUILD, RefineEvaluator, Slot, VERSION, catalog,
    refine_data,
};
use eft::{EftCatalog, ImportIssue, MAX_CACHED_IMPORTS};
pub use model::{
    AttachProfile, AttachResult, CaptureFit, CaptureResult, DeriveFit, DeriveResult, Environment,
    EvaluateFits, EvaluateLocalFits, EvaluationResult, Issue, LocalEvaluationResult, ReleaseResult,
    ReleaseWorkspace,
};
use model::{
    Change, FitEdit, FittedModule, Implementation, Imported, LOCAL_SETTINGS, Limits,
    LocalFittingEnvironment, LocalVariant, PilotPreset, RevisionOrigin, RevisionView, SETTINGS,
    SupportedModule, Variant,
};
use profiles::{Attachment, MAX_PROFILES, Profiles, SAVED_DATA_SCHEMA, SavedSource};
use scheduler::{MAX_CACHED_RESULTS, MAX_EVALUATIONS, MAX_WORKERS, ScheduledPilot, Scheduler};

const MAX_WORKSPACES: usize = 8;
const MAX_REVISIONS: usize = 32;
const MAX_IMPORTS: usize = 8;
const MAX_EFT_BYTES: usize = 4096;
const MAX_EFT_LINES: usize = 32;
const MAX_EDITS: usize = 8;
const MAX_VARIANTS: usize = 8;
const MAX_COMPARISONS: usize = 16;
const REFINE_REVISION: &str = "ff7d6972850241bd26777be4602934f38c25e31b";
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
    scheduler: Scheduler,
    comparisons: Semaphore,
}

impl Preview {
    pub fn open(eve_db: &Path) -> Result<Self, CatalogError> {
        let db = catalog::open_verified(eve_db)?;
        Ok(Self {
            catalog: EftCatalog::from_verified(&db)?,
            profiles: Mutex::new(Profiles::default()),
            workspaces: Mutex::new(Workspaces::default()),
            scheduler: Scheduler::new(RefineEvaluator::from_verified(&db)?, eve_db.to_path_buf()),
            comparisons: Semaphore::new(MAX_COMPARISONS),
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
        let loaded = attachment.capture(request.profile, request.fit_id)?;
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

    pub fn derive(&self, request: DeriveFit) -> Result<DeriveResult, Issue> {
        match request {
            DeriveFit::Import { workspace, inputs } => self.import(workspace, inputs),
            DeriveFit::Edit {
                workspace,
                base,
                edits,
            } => self.edit(workspace, base, edits),
        }
    }

    fn import(&self, workspace: Option<u64>, inputs: Vec<String>) -> Result<DeriveResult, Issue> {
        check_length("inputs", inputs.len(), MAX_IMPORTS)?;
        let parsed: Vec<_> = inputs
            .into_iter()
            .enumerate()
            .map(|(index, raw)| {
                if raw.len() > MAX_EFT_BYTES || raw.lines().take(MAX_EFT_LINES + 1).count() > MAX_EFT_LINES {
                    return Err(Issue::new(
                        "resource_limit",
                        format!("inputs[{index}]"),
                        format!("Each fit can use up to {MAX_EFT_BYTES} bytes and {MAX_EFT_LINES} lines."),
                        false,
                    ));
                }
                let raw: Arc<str> = raw.into();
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
                let (outcome, saved_pilot_revision) = match &input {
                    Some(input) => match input.pilot(pilot) {
                        Ok((scheduled, saved_revision)) => (
                            self.scheduler
                                .evaluate(
                                    input.fit.clone(),
                                    input.content_hash,
                                    scheduled,
                                    cancellation,
                                )
                                .await,
                            saved_revision,
                        ),
                        Err(issue) => (Err(issue), None),
                    },
                    None => (
                        Err(unknown_revision(format!("revisions[{index}]"), revision)),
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
            implementation: implementation(),
            workspace: request.workspace,
            settings: SETTINGS,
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
                Ok(metrics) => LocalVariant::Complete {
                    index,
                    pilot,
                    metrics: (*metrics).clone(),
                },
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
    Saved(Arc<SavedSource>),
}

impl Revision {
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
        let mut racks: BTreeMap<_, _> = KESTREL_RACKS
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
            source: match &self.source {
                RevisionSource::Eft(text) => RevisionOrigin::Eft { bytes: text.len() },
                RevisionSource::Saved(source) => RevisionOrigin::Saved {
                    capture: Box::new(source.provenance.clone()),
                },
            },
        }
    }

    fn pilot(&self, pilot: PilotPreset) -> Result<(ScheduledPilot, Option<String>), Issue> {
        if pilot != PilotPreset::Captured {
            return Ok((ScheduledPilot::Preset(pilot), None));
        }
        let RevisionSource::Saved(source) = &self.source else {
            return Err(Issue::new(
                "missing_captured_pilot",
                "pilots",
                "Select a saved fit revision to use its captured pilot.",
                false,
            ));
        };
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
    }
}

fn supported_module(module: &Module) -> &'static refine_data::ModuleSupport {
    refine_data::MODULES
        .iter()
        .find(|supported| supported.id == module.type_id)
        .expect("workspace contains validated module types")
}

fn in_input(index: usize, issue: ImportIssue) -> Issue {
    Issue::new(
        issue.code,
        format!("inputs[{index}].line[{}]", issue.line),
        issue.detail,
        false,
    )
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
