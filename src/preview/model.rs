use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{
    Build, Evaluation, EvaluationError, Fit, ImplantSource, ModuleState, Pilot, Scenario, Slot,
    Spool, SpoolKind, SystemSecurity, TypeId,
};

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct Issue {
    pub code: &'static str,
    pub field: String,
    pub detail: String,
    pub retryable: bool,
}

impl Issue {
    pub fn new(
        code: &'static str,
        field: impl Into<String>,
        detail: impl Into<String>,
        retryable: bool,
    ) -> Self {
        Self {
            code,
            field: field.into(),
            detail: detail.into(),
            retryable,
        }
    }
}

impl From<EvaluationError> for Issue {
    fn from(error: EvaluationError) -> Self {
        Self::new(
            error.code,
            error.field,
            error.detail,
            error.code == "local_engine_unavailable",
        )
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PilotPreset {
    #[serde(rename = "all_0")]
    All0,
    #[serde(rename = "all_5")]
    All5,
    Captured,
}

impl PilotPreset {
    pub(super) fn known_scenario(self) -> Option<Scenario> {
        let default_skill_level = match self {
            Self::All0 => 0,
            Self::All5 => 5,
            Self::Captured => return None,
        };
        Some(SETTINGS.scenario(Pilot {
            default_skill_level,
            skill_levels: BTreeMap::new(),
        }))
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum DeriveFit {
    Import {
        /// Omit this field to create a workspace for the batch.
        workspace: Option<u64>,
        /// Raw EFT text for each fit, in input order.
        inputs: Vec<String>,
    },
    Edit {
        workspace: u64,
        /// Revision to branch from.
        base: u64,
        /// Apply these edits in order to one new revision.
        edits: Vec<FitEdit>,
    },
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(tag = "edit", rename_all = "snake_case", deny_unknown_fields)]
pub enum FitEdit {
    SetCharge {
        slot: Slot,
        /// Zero-based position within the rack.
        slot_index: u32,
        charge_type_id: TypeId,
    },
    SetState {
        slot: Slot,
        /// Zero-based position within the rack.
        slot_index: u32,
        state: ModuleState,
    },
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EvaluateFits {
    pub workspace: u64,
    pub revisions: Vec<u64>,
    pub pilots: Vec<PilotPreset>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EvaluateLocalFits {
    pub candidates: Vec<LocalCandidate>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LocalCandidate {
    pub fit: Fit,
    pub pilot: Pilot,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct LocalEvaluationResult {
    pub implementation: Implementation,
    pub settings: Settings,
    pub variants: Vec<LocalVariant>,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum LocalVariant {
    Complete {
        index: usize,
        pilot: Pilot,
        metrics: Evaluation,
    },
    Failed {
        index: usize,
        pilot: Pilot,
        issue: Issue,
    },
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReleaseWorkspace {
    pub workspace: u64,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AttachProfile {
    pub save_directory: String,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct AttachResult {
    pub profile: u64,
    pub saved_data_schema: u32,
    pub source_state: &'static str,
    pub pyfa_target: Build,
    pub profile_version_status: &'static str,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CaptureFit {
    pub profile: u64,
    pub fit_id: u64,
    pub workspace: Option<u64>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct CaptureResult {
    pub workspace: u64,
    pub revision: RevisionView,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Environment {
    pub implementation: Implementation,
    pub supported_hull: TypeId,
    pub modules: Vec<SupportedModule>,
    pub metrics: &'static [&'static str],
    pub resource_fields: &'static [&'static str],
    pub pilots: [PilotPreset; 3],
    pub settings: Settings,
    pub limits: Limits,
    pub local_fitting: LocalFittingEnvironment,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct LocalFittingEnvironment {
    pub tool: &'static str,
    pub coverage: &'static str,
    pub validation_status: &'static str,
    pub metrics: &'static [&'static str],
    pub resource_fields: &'static [&'static str],
    pub settings: Settings,
    pub candidates_per_call: usize,
    pub modules_per_fit: usize,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Implementation {
    pub schema_version: u32,
    pub rufa_version: &'static str,
    pub evaluator: &'static str,
    pub refine_revision: &'static str,
    pub pyfa: Build,
    pub coverage: &'static str,
    pub validation_status: &'static str,
}

pub(super) const LOCAL_SETTINGS: Settings = Settings {
    security: "hisec",
    implant_source: "fit",
    ..SETTINGS
};

pub(super) const SETTINGS: Settings = Settings {
    security: "nullsec",
    factor_reload: false,
    spool_scale: 1.0,
    incoming_damage_weights: [25.0; 4],
    implant_source: "character",
    strict_skill_levels: true,
};

#[derive(Clone, Copy, Debug, Serialize, JsonSchema)]
pub struct Settings {
    pub security: &'static str,
    pub factor_reload: bool,
    pub spool_scale: f64,
    pub incoming_damage_weights: [f64; 4],
    pub implant_source: &'static str,
    pub strict_skill_levels: bool,
}

impl Settings {
    pub(super) fn scenario(self, pilot: Pilot) -> Scenario {
        Scenario {
            pilot,
            factor_reload: self.factor_reload,
            damage_pattern: self.incoming_damage_weights,
            implant_source: if self.implant_source == "fit" {
                ImplantSource::Fit
            } else {
                ImplantSource::Character
            },
            spool: Spool {
                kind: SpoolKind::SpoolScale,
                amount: self.spool_scale,
                force: false,
            },
            system_security: if self.security == "hisec" {
                SystemSecurity::Hisec
            } else {
                SystemSecurity::Nullsec
            },
            projected_modules: Vec::new(),
            capacitor_trace: None,
        }
    }
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Limits {
    pub workspaces: usize,
    pub revisions_per_workspace: usize,
    pub eft_inputs_per_call: usize,
    pub eft_bytes: usize,
    pub eft_lines: usize,
    pub edits_per_call: usize,
    pub revisions_per_comparison: usize,
    pub comparisons_in_progress: usize,
    pub evaluations_in_progress: usize,
    pub evaluation_workers: usize,
    pub cached_evaluations: usize,
    pub cached_imports: usize,
    pub profiles: usize,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct SupportedModule {
    pub type_id: TypeId,
    pub slot: Slot,
    pub default_state: ModuleState,
    pub charge_type_ids: &'static [TypeId],
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(tag = "operation", rename_all = "snake_case")]
pub enum DeriveResult {
    Import {
        workspace: u64,
        inputs: Vec<Imported>,
    },
    Edit {
        workspace: u64,
        revision: RevisionView,
        changes: Vec<Change>,
    },
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum Imported {
    Accepted {
        input: usize,
        revision: RevisionView,
    },
    Partial {
        input: usize,
        revision: RevisionView,
        issues: Vec<Issue>,
    },
    Rejected {
        input: usize,
        issue: Issue,
    },
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct RevisionView {
    pub id: u64,
    pub parent: Option<u64>,
    pub title: String,
    pub ship_type_id: TypeId,
    /// Each array starts at slot zero. Null marks an empty slot.
    pub racks: BTreeMap<Slot, Vec<Option<FittedModule>>>,
    pub source: RevisionOrigin,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RevisionOrigin {
    Eft { bytes: usize },
    Saved { capture: Box<SavedProvenance> },
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct SavedProvenance {
    pub source_state: &'static str,
    pub profile: u64,
    pub saved_data_schema: u32,
    pub saved_fit_id: u64,
    pub saved_fit_revision: String,
    pub pilot_id: u64,
    pub pilot_name: String,
    pub pilot_revision: String,
    pub pilot: Pilot,
    pub settings_files: BTreeMap<String, Option<String>>,
    pub settings: Settings,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct FittedModule {
    pub type_id: TypeId,
    pub charge_type_id: Option<TypeId>,
    pub state: ModuleState,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Change {
    pub slot: Slot,
    pub slot_index: u32,
    pub before: FittedModule,
    pub after: FittedModule,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct EvaluationResult {
    pub implementation: Implementation,
    pub workspace: u64,
    pub settings: Settings,
    pub variants: Vec<Variant>,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum Variant {
    Complete {
        revision: u64,
        pilot: PilotPreset,
        metrics: Evaluation,
        #[serde(skip_serializing_if = "Option::is_none")]
        saved_pilot_revision: Option<String>,
    },
    Failed {
        revision: u64,
        pilot: PilotPreset,
        issue: Issue,
    },
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct ReleaseResult {
    pub workspace: u64,
    pub released_revisions: usize,
}
