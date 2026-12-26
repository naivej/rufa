use std::{collections::BTreeMap, path::PathBuf, sync::Arc};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::combat_profiles::{CapturedCombatProfiles, CombatProfileRequest, ResolvedProfiles};
use super::pilot_security;
use crate::refine_incoming_ecm::{ProjectedDrones, ProjectedFighter, Sources};

use crate::{
    Build, CapacitorEvaluation, CapacitorTrace, CargoStack, Evaluation, EvaluationError, Fit,
    FitImplant, ImplantSource, ModuleState, Pilot, Scenario, Slot, Spool, SpoolKind,
    SystemSecurity, TypeId,
};

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct Issue {
    pub code: &'static str,
    pub field: String,
    pub detail: String,
    pub retryable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fitting_limit: Option<Box<FittingLimit>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mutation_clamp: Option<Box<MutationClamp>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conflict: Option<Box<ReplacementConflict>>,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum MutationClamp {
    Range {
        requested_m: f64,
        applied_m: f64,
    },
    Drone {
        attribute_id: u32,
        requested: f64,
        applied: f64,
    },
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(tag = "resource", rename_all = "snake_case")]
pub enum FittingLimit {
    DroneBandwidthMbitPerS {
        required: f64,
        available: f64,
        unit: &'static str,
        stack_index: usize,
        type_id: TypeId,
    },
    DroneBayM3 {
        required: f64,
        available: f64,
        unit: &'static str,
    },
    DronesActive {
        required: f64,
        available: f64,
    },
    FighterLightSlots {
        required: f64,
        available: f64,
    },
    PowergridMw {
        required: f64,
        available: f64,
    },
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
pub struct ReplacementConflict {
    pub fit_id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_fit_id: Option<u64>,
    pub expected_source_revision: String,
    pub current_source_revision: Option<String>,
    pub expected_pilot_revision: String,
    pub current_pilot_revision: Option<String>,
    pub expected_effective_revision: String,
    pub current_effective_revision: String,
    pub current_first_launcher_charge_type_id: Option<u32>,
    pub requested_first_launcher_charge_type_id: Option<u32>,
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
            fitting_limit: None,
            mutation_clamp: None,
            conflict: None,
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
    pub(super) fn known_scenario(self, settings: Settings) -> Option<Scenario> {
        let default_skill_level = match self {
            Self::All0 => 0,
            Self::All5 => 5,
            Self::Captured => return None,
        };
        Some(settings.scenario(Pilot {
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
        /// Auto-detect each input by default. Supply eft_cfg for text without a filename.
        #[serde(default)]
        format: ImportFormat,
        /// EFT Config hull. Defaults to Kestrel. Use 11172 for Helios.
        ship_type_id: Option<TypeId>,
        /// Raw fit text for each fit, in input order.
        #[schemars(length(min = 1, max = super::MAX_IMPORTS))]
        inputs: Vec<String>,
    },
    /// Store a qualified typed fit as an immutable revision.
    Register {
        workspace: Option<u64>,
        title: String,
        fit: Box<Fit>,
    },
    /// Create an empty ordinary fit for a supported hull.
    Create {
        workspace: Option<u64>,
        title: String,
        ship_type_id: TypeId,
    },
    Edit {
        workspace: u64,
        /// Revision to branch from.
        base: u64,
        /// Set false to observe an audited Rufa limit as a warning. Pyfa restrictions still apply.
        #[serde(default = "default_enforce_rufa_limits")]
        enforce_rufa_limits: bool,
        /// Apply typed edits, paste cargo, bay or module text, or resolve one linked mutation.
        edits: FitEdits,
    },
    /// Copy an immutable revision into a new, independent workspace.
    Fork {
        /// Workspace containing the source revision.
        workspace: u64,
        /// Source revision; the new revision records this ID as its parent.
        base: u64,
    },
}

fn default_enforce_rufa_limits() -> bool {
    true
}

#[derive(Clone, Copy, Debug, Default, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ImportFormat {
    #[default]
    Auto,
    Eft,
    EftCfg,
    Dna,
    Xml,
    Esi,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ExportFormat {
    Dna,
    ChatLink,
    Eft,
    Xml,
    MultiBuy,
    Esi,
    HtmlSafe,
    Stats,
    Efs,
    /// Pyfa clipboard text for a selected Abyssal scrambler on an in-memory Kestrel.
    MutatedModule(ExportModuleSlot),
    /// Pyfa clipboard text for one rolled stack in a registered Dominix.
    MutatedDrone(ExportDroneStack),
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExportDroneStack {
    pub stack_index: usize,
    /// True copies the carried quantity. Omit for a single mutated drone.
    #[serde(default)]
    pub include_quantity: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExportModuleSlot {
    /// Select the medium rack (`med`).
    pub slot: Slot,
    /// Zero-based physical slot index within the selected rack, including gaps.
    pub slot_index: u32,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExportFit {
    /// Language of game names in this export. Defaults to English.
    #[serde(default)]
    pub game_data_language: super::GameDataLanguage,
    pub workspace: u64,
    pub revision: u64,
    pub format: ExportFormat,
    /// For XML only. Write to a new absolute local path. Append .xml when the name has no dot.
    /// Omit to receive text. Cancellation before publication leaves no new file.
    pub path: Option<PathBuf>,
    /// Required for Stats and EFS. Use all_0, all_5, or captured on a saved Kestrel or a saved or live rocket Caracal.
    #[serde(default)]
    pub pilot: Option<PilotPreset>,
    /// Include fitted charges. Defaults to true for EFT and MultiBuy, false for offline ESI JSON.
    #[serde(default, deserialize_with = "deserialize_export_toggle")]
    #[schemars(with = "bool")]
    pub loaded_charges: Option<bool>,
    /// Include carried ammunition in EFT or MultiBuy output. Defaults to true.
    #[serde(default, deserialize_with = "deserialize_export_toggle")]
    #[schemars(with = "bool")]
    pub include_cargo: Option<bool>,
}

fn deserialize_draws<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<BTreeMap<u32, f64>>, D::Error> {
    crate::fit::deserialize_mutation_attributes(deserializer).map(Some)
}

fn deserialize_export_toggle<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<bool>, D::Error> {
    bool::deserialize(deserializer).map(Some)
}

#[derive(Serialize, JsonSchema)]
pub struct ExportResult {
    pub workspace: u64,
    pub revision: u64,
    pub format: ExportFormat,
    /// Text when no output path was supplied.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Receipt when an XML file was published.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<ExportedFitFile>,
}

#[derive(Serialize, JsonSchema)]
pub struct ExportedFitFile {
    pub path: PathBuf,
    /// UTF-8 byte count of the published XML.
    pub bytes: usize,
    /// SHA-256 of the published XML bytes.
    pub sha256: String,
}

#[derive(Debug, JsonSchema)]
#[schemars(untagged)]
pub enum FitEdits {
    Typed(#[schemars(length(min = 1, max = super::MAX_EDITS))] Vec<FitEdit>),
    Cargo(CargoText),
    Bay(BayText),
    FittedModule(FittedModuleText),
    DynamicItem(super::dynamic_item::DynamicItemPaste),
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CargoText {
    /// Pasted lines in Pyfa's "item xquantity" format for the hull's qualified cargo.
    pub cargo_text: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BayText {
    /// Pasted Pyfa "item xquantity" lines, one stowed stack per recognized line.
    pub bay_text: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FittedModuleText {
    /// Pyfa clipboard text for a Warp Scrambler II with an Unstable Warp Scrambler Mutaplasmid.
    pub fitted_module_text: String,
}

impl<'de> Deserialize<'de> for FitEdits {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::{Error, MapAccess, SeqAccess, Visitor, value::SeqAccessDeserializer};

        // Dispatch by JSON shape so a malformed typed edit retains its specific diagnostic.
        const TEXT_FIELDS: &[&str] = &[
            "cargo_text",
            "bay_text",
            "fitted_module_text",
            "dynamic_item",
        ];
        struct EditsVisitor;
        impl<'de> Visitor<'de> for EditsVisitor {
            type Value = FitEdits;

            fn expecting(&self, context: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                context.write_str(
                    "an array of typed edits or an object with cargo_text, bay_text, fitted_module_text or dynamic_item",
                )
            }

            fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
                Vec::deserialize(SeqAccessDeserializer::new(seq)).map(FitEdits::Typed)
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let key = map.next_key::<String>()?.ok_or_else(|| {
                    A::Error::custom(
                        "missing field cargo_text, bay_text, fitted_module_text or dynamic_item",
                    )
                })?;
                let (expected, edit): (&'static [&'static str], _) = match key.as_str() {
                    "cargo_text" => (
                        &["cargo_text"],
                        FitEdits::Cargo(CargoText {
                            cargo_text: map.next_value()?,
                        }),
                    ),
                    "bay_text" => (
                        &["bay_text"],
                        FitEdits::Bay(BayText {
                            bay_text: map.next_value()?,
                        }),
                    ),
                    "fitted_module_text" => (
                        &["fitted_module_text"],
                        FitEdits::FittedModule(FittedModuleText {
                            fitted_module_text: map.next_value()?,
                        }),
                    ),
                    "dynamic_item" => (
                        &["dynamic_item"],
                        FitEdits::DynamicItem(super::dynamic_item::DynamicItemPaste {
                            dynamic_item: map.next_value()?,
                        }),
                    ),
                    _ => return Err(A::Error::unknown_field(&key, TEXT_FIELDS)),
                };
                if let Some(extra) = map.next_key::<String>()? {
                    if extra == expected[0] {
                        return Err(A::Error::duplicate_field(expected[0]));
                    }
                    return Err(if TEXT_FIELDS.contains(&extra.as_str()) {
                        A::Error::custom(
                            "supply exactly one of cargo_text, bay_text, fitted_module_text or dynamic_item",
                        )
                    } else {
                        A::Error::unknown_field(&extra, expected)
                    });
                }
                Ok(edit)
            }
        }
        deserializer.deserialize_any(EditsVisitor)
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(tag = "edit", rename_all = "snake_case", deny_unknown_fields)]
pub enum FitEdit {
    /// Select Defense (34319), Sharpshooter (34321) or Propulsion (34323) on a bare Confessor.
    SetTacticalMode {
        mode_type_id: TypeId,
    },
    /// Select system security on a registered targeting Astrahus. Null restores the unset setting.
    SetSystemSecurity {
        #[serde(deserialize_with = "SystemSecuritySelection::deserialize")]
        system_security: SystemSecuritySelection,
    },
    /// Override a registered Pacifier's pilot security from -10 to 5. Null restores character inheritance.
    #[schemars(extend("required" = ["edit", "value"]))]
    SetPilotSecurity {
        #[serde(deserialize_with = "pilot_security::Selection::deserialize")]
        value: pilot_security::Selection,
    },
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
    /// Select the adaptation pattern for the Reactive Armor Hardener in low slot 0 on the qualified Rupture.
    SetReactiveArmorPattern {
        slot: Slot,
        slot_index: u32,
        pattern: ReactiveArmorPattern,
    },
    /// Select Spoolup Cycles for the active Vedmak disintegrator or Zarmazd armor repairer in high slot 0.
    SetModuleSpoolCycles {
        slot: Slot,
        slot_index: u32,
        /// Use 0 through 31 for the Vedmak or 0 through 15 for the Zarmazd. Null resets to the fit-wide setting.
        #[serde(deserialize_with = "ModuleSpoolCycles::deserialize")]
        cycles: ModuleSpoolCycles,
    },
    /// Convert, set rolled values, reset, or revert a fitted scrambler in a physical medium slot.
    SetModuleMutation {
        slot: Slot,
        slot_index: u32,
        /// Supply the compatible mutation; an empty attribute map restores defaults and null reverts to the base item.
        mutation: ModuleMutation,
    },
    /// Install qualified equipment into a specific empty slot.
    InstallModule {
        slot: Slot,
        slot_index: u32,
        type_id: TypeId,
    },
    /// Replace a fitted Light Missile Launcher I (499) or Arbalest Compact Light Missile Launcher (8089) in a qualified Kestrel EFT high slot, retaining its charge and state.
    SetModuleVariation {
        slot: Slot,
        slot_index: u32,
        type_id: TypeId,
    },
    RemoveModule {
        slot: Slot,
        slot_index: u32,
    },
    UnloadCharge {
        slot: Slot,
        slot_index: u32,
    },
    /// Replace the projected ECM drone stack on an imported or registered capacitor Kestrel.
    SetProjectedDrones(ProjectedDrones),
    /// Change the existing drone type. A replacement clears its distance.
    SetProjectedDroneVariation {
        type_id: TypeId,
    },
    /// Remove the projected drone stack. Any Scarabs remain.
    RemoveProjectedDrones {},
    /// Append an active three-fighter squadron using ECM to the capacitor Kestrel.
    AddProjectedFighter {
        /// Scarab I (40345), Scarab II (40569) or Caldari Navy Scarab (83592).
        type_id: TypeId,
    },
    /// Resize a projected squadron. Zero removes it. Values above three clip to three.
    SetProjectedFighterQuantity {
        stack_index: usize,
        quantity: u32,
    },
    /// Enable or disable the selected squadrons without losing their ability selections.
    SetProjectedFighterActive {
        stack_indices: Vec<usize>,
        active: bool,
    },
    /// Change the selected squadrons' distance to the Kestrel. Null restores unset.
    SetProjectedFighterRange {
        stack_indices: Vec<usize>,
        range_m: Option<f64>,
    },
    /// Replace selected Scarabs in descending position order. Each replacement moves to the end with unset range.
    SetProjectedFighterVariation {
        stack_indices: Vec<usize>,
        type_id: TypeId,
    },
    /// Set all selected squadrons to the inverse of the first selection's ability.
    ToggleProjectedFighterAbility {
        /// Distinct positions in projected_fighters. Put the clicked squadron first.
        stack_indices: Vec<usize>,
        /// ECM (6437) or Microwarpdrive (6441). Only ECM affects the recipient.
        effect_id: u32,
    },
    /// Append a targeting module or a Heavy Mutadaptive Remote Armor Repairer I on the capacitor Kestrel.
    AddProjectedModule {
        type_id: TypeId,
        charge_type_id: Option<TypeId>,
        /// Omit for active. Offline keeps the row without applying its effects.
        state: Option<ModuleState>,
        /// Omit for Pyfa's unset distance. Use 10000 m for targeting modules or a nonnegative whole number of meters for repairers.
        range_m: Option<f64>,
    },
    /// Replace selected projected dampeners or painters. Replacements move to the end with unset distance.
    SetProjectedModuleVariation {
        /// Distinct module indices with the clicked module first.
        module_indices: Vec<usize>,
        /// With one clicked row, select all similar modules as in Pyfa's Alt or Ctrl action.
        #[serde(default)]
        all_similar: bool,
        /// One of the clicked module's variation_type_ids from browse_catalog.
        type_id: TypeId,
    },
    /// Set Spoolup Cycles on one projected Heavy Mutadaptive Remote Armor Repairer I.
    SetProjectedModuleSpoolCycles {
        module_index: usize,
        /// Select 0 through 15 cycles. Null restores the fit-wide default.
        #[serde(deserialize_with = "ProjectedSpoolCycles::deserialize")]
        cycles: ProjectedSpoolCycles,
    },
    /// Assign a targeting script. Null clears the charge.
    SetProjectedModuleCharge {
        /// Zero-based position in the revision's ordered projected-module collection.
        module_index: usize,
        charge_type_id: Option<TypeId>,
    },
    /// Set a projected module to active or offline.
    SetProjectedModuleState {
        module_index: usize,
        state: ModuleState,
    },
    /// Set the projected module's range in meters. Null restores the unset distance.
    SetProjectedModuleRange {
        module_index: usize,
        range_m: Option<f64>,
    },
    /// Remove an ordered projected-module row and shift later indices down by one.
    RemoveProjectedModule {
        module_index: usize,
    },
    /// Move a module within its rack. Swap occupants when the destination is occupied.
    MoveModule {
        slot: Slot,
        slot_index: u32,
        to_slot_index: u32,
    },
    /// Add units to the first matching carried stack or create a stack.
    AddCargo {
        type_id: TypeId,
        quantity: u32,
    },
    #[serde(skip)]
    #[schemars(skip)]
    StowBayStack {
        type_id: TypeId,
        mutation: Option<crate::Mutation>,
        quantity: u32,
    },
    /// Replace the quantity of the first carried stack of this type. Zero removes the stack.
    SetCargoQuantity {
        type_id: TypeId,
        quantity: u32,
    },
    /// Add an active Crystal to a registered Kestrel. Saved captures require High-grade.
    AddImplant {
        type_id: TypeId,
    },
    /// Replace a fitted Crystal with another grade in the same slot. Keep its active state.
    SetImplantVariation {
        /// Type ID of the clicked implant on the registered Kestrel.
        main_type_id: TypeId,
        /// One of its variation_type_ids from browse_catalog.
        type_id: TypeId,
    },
    /// Remove the selected implants from the registered Crystal Kestrel.
    RemoveImplants {
        type_ids: Vec<TypeId>,
    },
    /// Set selected fitted implants to the inverse of the clicked implant's current state.
    ToggleImplantStates {
        main_type_id: TypeId,
        type_ids: Vec<TypeId>,
    },
    /// Apply a committed Pyfa set of High-grade Crystals to a registered Crystal Kestrel.
    ApplySavedImplantSet {
        /// Attachment ID from read_implant_sets.
        profile: u64,
        set_id: i64,
    },
    /// Add a Blue Pill or AIR Overclocker III active without side effects. Replaces a different booster in slot 1.
    AddBooster {
        type_id: TypeId,
    },
    /// Change the fitted Blue Pill, keeping activation and side effects shared with the new type.
    SetBoosterVariation {
        /// Type ID of the fitted Blue Pill on the example Kestrel or Merlin.
        main_type_id: TypeId,
        /// Choose a variation_type_ids member from browse_catalog.
        type_id: TypeId,
    },
    /// Remove the selected fitted booster.
    RemoveBooster {
        type_id: TypeId,
    },
    /// Set activation while keeping the selected side effects.
    SetBoosterActive {
        type_id: TypeId,
        active: bool,
    },
    /// Enable or disable one effect on the selected fitted booster.
    SetBoosterSideEffect {
        type_id: TypeId,
        effect_id: u32,
        active: bool,
    },
    /// Apply a Dominix Variations menu choice. Preserve stack size and deployment.
    SetDroneVariation {
        /// Distinct zero-based positions. Put the clicked stack first to choose the family.
        stack_indices: Vec<usize>,
        /// Hobgoblin I or II (2454, 2456) or Warrior I or II (2486, 2488).
        type_id: TypeId,
    },
    /// Apply a mutaplasmid, edit absolute rolls in place or supply null to revert.
    /// Conversion and reversion move the selected stack to the end of the Dominix bay.
    SetDroneMutation {
        stack_index: usize,
        mutation: ModuleMutation,
    },
    /// Random stats for an already mutated Dominix stack. Keeps its position and deployment.
    RandomizeDroneMutation {
        stack_index: usize,
        /// Omit for fresh draws. To replay, supply all eight attribute IDs with fractions from 0 to 1.
        #[serde(default, deserialize_with = "deserialize_draws")]
        #[schemars(with = "BTreeMap<u32, f64>")]
        draws: Option<BTreeMap<u32, f64>>,
    },
    /// Reset defaults without removing the drone's mutaplasmid.
    ResetDroneMutation {
        stack_index: usize,
    },
    /// Add a stowed Hobgoblin or Warrior (I or II) or a rolled light drone to a drone-only Dominix.
    AddDrone {
        type_id: TypeId,
        /// Required only for Light Mutated Drone (60478). Always creates a separate stack.
        mutation: Option<crate::Mutation>,
        /// Omit for one mutated drone or a five-drone ordinary Market stack.
        quantity: Option<u32>,
    },
    /// Set a Dominix drone stack's size. Preserve the stowed count where possible.
    SetDroneQuantity {
        stack_index: usize,
        /// Zero removes the selected stack.
        quantity: u32,
    },
    /// Append a separate copy of the selected Dominix drone stack, including its active count.
    CloneDroneStack {
        stack_index: usize,
    },
    /// Remove drones from selected Dominix stacks, keeping active drones where possible.
    RemoveDroneStacks {
        /// Distinct zero-based indices in the revision immediately before this edit.
        stack_indices: Vec<usize>,
        /// Positive count to remove per stack. Omit to remove the selected stacks entirely.
        quantity: Option<u32>,
    },
    /// Split a quantity smaller than the stack and append it. Drone indices start at zero.
    SplitDroneStack {
        stack_index: usize,
        quantity: u32,
    },
    /// Merge into a different same-type target. The target roll replaces any different source roll.
    MergeDroneStacks {
        source_index: usize,
        target_index: usize,
    },
    /// Set how many drones are active in an eligible stack, using a zero-based index.
    SetDroneActiveQuantity {
        stack_index: usize,
        active_quantity: u32,
    },
    /// Replace selected Firbolgs in descending position order. Keep quantity, deployment and enabled abilities.
    SetFighterVariation {
        /// Distinct zero-based positions in revision.fighters.
        stack_indices: Vec<usize>,
        /// With one clicked squadron, include all similar fighters as in Pyfa's Alt or Ctrl action.
        #[serde(default)]
        all_similar: bool,
        /// Firbolg I (23059), Firbolg II (40558) or Federation Navy Firbolg (83583).
        type_id: TypeId,
    },
    /// Append six Firbolgs with both attacks enabled. The new squadron stays stowed if all three light slots are occupied.
    AddFighter {
        /// Firbolg I (23059), Firbolg II (40558) or Federation Navy Firbolg (83583).
        type_id: TypeId,
    },
    /// Launch or stow a Thanatos fighter squadron using its zero-based index.
    SetFighterActive {
        stack_index: usize,
        active: bool,
    },
    /// Assign one Firbolg ability on a registered Thanatos, whether launched or stowed.
    SetFighterAbility {
        /// Zero-based squadron index.
        stack_index: usize,
        /// Missile Attack (6431), Microwarpdrive (6441), or Turret Attack (6465).
        effect_id: u32,
        /// True enables the ability. False disables it.
        active: bool,
    },
    /// Resize or remove a Firbolg squadron on a registered Thanatos.
    SetFighterQuantity {
        /// Zero-based squadron index.
        stack_index: usize,
        /// Zero removes the squadron and shifts later indices down by one. Requests above six use six and return a warning.
        #[schemars(range(max = u32::MAX))]
        quantity: u32,
    },
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum ModuleMutation {
    Set(crate::Mutation),
    Revert(()),
}

impl FitEdit {
    pub(super) fn is_projected_drone(&self) -> bool {
        matches!(
            self,
            Self::SetProjectedDrones(_)
                | Self::SetProjectedDroneVariation { .. }
                | Self::RemoveProjectedDrones {}
        )
    }

    pub(super) fn is_projected_fighter(&self) -> bool {
        matches!(
            self,
            Self::AddProjectedFighter { .. }
                | Self::SetProjectedFighterQuantity { .. }
                | Self::SetProjectedFighterActive { .. }
                | Self::SetProjectedFighterRange { .. }
                | Self::SetProjectedFighterVariation { .. }
                | Self::ToggleProjectedFighterAbility { .. }
        )
    }

    pub(super) fn is_projected_module(&self) -> bool {
        matches!(
            self,
            Self::AddProjectedModule { .. }
                | Self::SetProjectedModuleVariation { .. }
                | Self::SetProjectedModuleSpoolCycles { .. }
                | Self::SetProjectedModuleCharge { .. }
                | Self::SetProjectedModuleState { .. }
                | Self::SetProjectedModuleRange { .. }
                | Self::RemoveProjectedModule { .. }
        )
    }

    pub(super) fn is_direct_implant(&self) -> bool {
        matches!(
            self,
            Self::AddImplant { .. }
                | Self::SetImplantVariation { .. }
                | Self::RemoveImplants { .. }
                | Self::ToggleImplantStates { .. }
        )
    }

    pub(super) fn is_booster(&self) -> bool {
        matches!(
            self,
            Self::AddBooster { .. }
                | Self::SetBoosterVariation { .. }
                | Self::RemoveBooster { .. }
                | Self::SetBoosterActive { .. }
                | Self::SetBoosterSideEffect { .. }
        )
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EvaluateFits {
    pub workspace: u64,
    #[schemars(length(min = 1, max = super::MAX_VARIANTS))]
    pub revisions: Vec<u64>,
    #[schemars(length(min = 1, max = super::PILOTS.len()))]
    pub pilots: Vec<PilotPreset>,
    #[serde(default)]
    pub metrics: ComparisonRequest,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ComparisonRequest {
    #[default]
    Fitting,
    /// Shield repair for the captured saved Crystal Kestrel and its selected implant source.
    ShieldRepair,
    /// Speed and afterburner cycle for a saved propulsion Kestrel with the captured pilot.
    Propulsion,
    /// Compare Heat cells on the All 5 Kestrel three-launcher rack.
    RackHeat {},
    /// Compare fitted launcher magazines on a scoped All 5 Kestrel or Caracal. Use the captured pilot for a saved fit.
    FittedAmmunition {
        /// Include fitted Item Stats changes and skill multipliers for an active launcher-only All 5 Kestrel EFT with an empty hold.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        include_modifiers: bool,
    },
    BoosterEffects,
    /// Compare booster effects with fitted slots, selected effects, signed penalties and duration.
    FittedBoosterEffects,
    C5Pulsar,
    /// Inspect the Bombing table at Covert Ops 0–V from the selected fit's HP, resists and signature.
    Bombing(crate::refine_bombing::Request),
    /// Compare incoming Hornet EC-300 projections on the capacitor example Kestrel at All 5.
    IncomingEcm {
        /// Number of active Hornet EC-300 drones.
        #[schemars(range(max = 5))]
        active_drones: u8,
        /// Distance from every projected drone to the Kestrel, in meters.
        #[schemars(range(min = 0))]
        range_m: f64,
    },
    /// Compare the ECM drones and Scarab squadrons on each Kestrel revision.
    RevisionIncomingEcm {
        #[serde(skip)]
        sources: Sources,
    },
    /// Compare incoming targeting effects at 10 km on the capacitor example Kestrel at All 5.
    IncomingTargeting {
        /// Supply the qualified projected modules in order. Use an empty list for the ordinary fit.
        #[schemars(length(max = 3))]
        projected_modules: Vec<crate::Module>,
    },
    /// Compare stored targeting projections on a qualified EFT-imported, registered or live capacitor Kestrel.
    RevisionIncomingTargeting {},
    /// Compare directly projected armor repairers on a registered or EFT-imported All 5 capacitor Kestrel.
    RevisionIncomingRepair {
        /// Default spool for rows without a cycle override. Use 0, 0.5 or 1 (default).
        #[serde(skip_serializing_if = "Option::is_none")]
        spool_scale: Option<f64>,
    },
    Capacitor {
        #[serde(skip_serializing_if = "Option::is_none")]
        trace: Option<CapacitorTrace>,
        /// Include reload time for the qualified Merlin railgun schedule.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        factor_reload: bool,
        /// Use a qualified unforced fit-wide spool setting for the Vedmak.
        #[serde(skip_serializing_if = "Option::is_none")]
        spool: Option<Spool>,
        /// Supply only the projections with the distances for the selected schedule.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[schemars(length(max = 2))]
        projected_modules: Vec<crate::Module>,
    },
    Profiles {
        #[serde(flatten)]
        profiles: CombatProfileRequest,
        /// Up to 200 extra target resistance layers in EM, thermal, kinetic, explosive order.
        /// Read the matching DPS and volley columns in metrics.by_resistance.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[schemars(length(max = crate::refine_profiles::MAX_EXTRA_LAYERS))]
        resistance_sweep: Vec<[f64; 4]>,
        /// Include the fitted ship's Damage Stats speed, radius and signature for qualified Kestrels.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        include_ship_geometry: bool,
    },
    Graph {
        #[serde(flatten)]
        graph: Box<crate::GraphRequest>,
        #[serde(skip_serializing_if = "Option::is_none")]
        incoming_damage_weights: Option<[f64; 4]>,
    },
    EcmBurstGraph(Box<crate::EcmBurstGraphRequest>),
    LockGraph(Box<crate::LockGraphRequest>),
    MobilityGraph(Box<crate::MobilityGraphRequest>),
    WarpGraph(Box<crate::WarpGraphRequest>),
    EwarGraph(Box<crate::EwarGraphRequest>),
    MissileGraph(Box<crate::MissileGraphRequest>),
    MissileTargetGraph(Box<crate::MissileTargetGraphRequest>),
    TargetDamageGraph(Box<crate::TargetDamageGraphRequest>),
    FighterRangeGraph(Box<crate::FighterRangeGraphRequest>),
    MissileTimeGraph(Box<crate::MissileTimeGraphRequest>),
    SpoolTimeGraph(Box<crate::SpoolTimeRequest>),
    ApplicationProfile(Box<crate::ApplicationProfileRequest>),
}

impl ComparisonRequest {
    fn is_fitting(&self) -> bool {
        matches!(self, Self::Fitting)
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EvaluateLocalFits {
    /// A candidate inherits this pilot or supplies its own. Omit it when using candidates.pilots.
    /// A candidate's pilot replaces the entire common pilot, including all skill levels.
    /// Supply at most one entry per skill in the game catalog.
    #[serde(default, deserialize_with = "present")]
    #[schemars(with = "Pilot", default, skip_serializing_if = "Option::is_none")]
    pub pilot: Option<Pilot>,
    pub candidates: super::LocalCandidates,
    /// For fitting, shield_repair or propulsion, return only these numeric columns and diagnostics.
    /// Values follow column order. Damage defaults to totals. Use a suffix such as _em for one channel.
    /// Free resources are capacity minus used. Null means unavailable.
    #[schemars(length(min = 1), extend("uniqueItems" = true))]
    pub columns: Option<Vec<LocalColumn>>,
    /// Request fitting, shield repair, propulsion, tactical mode, mining, activation, warp scramblers, targeting, structure service, outgoing repairs or bay survival for qualified hulls.
    #[serde(default)]
    pub metrics: LocalFitMetrics,
    /// Include reload for qualified damage and repair comparisons, including ancillary Remote Reps.
    #[serde(default)]
    pub factor_reload: bool,
    /// For Vedmak fitting or outgoing_repairs use unforced spool_scale 0, 0.5 or 1. Vedmak also accepts cycles 2. Omit for full spool.
    pub spool: Option<Spool>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LocalColumn {
    PaperDps,
    PaperDpsEm,
    PaperDpsThermal,
    PaperDpsKinetic,
    PaperDpsExplosive,
    PaperDpsPure,
    PaperVolleyHp,
    PaperVolleyHpEm,
    PaperVolleyHpThermal,
    PaperVolleyHpKinetic,
    PaperVolleyHpExplosive,
    PaperVolleyHpPure,
    CpuFreeTf,
    PowergridFreeMw,
    CalibrationFree,
    DroneBayFreeM3,
    CargoFreeM3,
    MaxSpeedMPerS,
    EffectiveShieldRepairHpPerS,
    EffectiveSustainedShieldRepairHpPerS,
    EffectiveArmorRepairHpPerS,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Hash, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LocalFitMetrics {
    #[default]
    Fitting,
    ShieldRepair,
    Propulsion,
    TacticalMode,
    Mining,
    Activation,
    WarpScramblers,
    Targeting,
    StructureService,
    OutgoingRepairs,
    BaySurvival,
}

/// Select hisec, lowsec, nullsec or wspace. Null means unset.
#[derive(Clone, Copy, Debug, Deserialize, JsonSchema)]
#[serde(transparent)]
pub struct SystemSecuritySelection(pub Option<SystemSecurity>);

/// An explicit cycle count or null to restore the fit-wide default.
#[derive(Clone, Copy, Debug, Deserialize, JsonSchema)]
#[serde(transparent)]
pub struct ModuleSpoolCycles(#[schemars(range(max = 31))] pub Option<u32>);

#[derive(Clone, Copy, Debug, Deserialize, JsonSchema)]
#[serde(transparent)]
pub struct ProjectedSpoolCycles(#[schemars(range(max = 15))] pub Option<u32>);

pub(super) fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(deserializer).map(Some)
}

#[derive(Debug, JsonSchema)]
#[schemars(untagged, deny_unknown_fields)]
pub enum LocalCandidate {
    Inline {
        fit: Box<Fit>,
        #[schemars(with = "Pilot", default, skip_serializing_if = "Option::is_none")]
        pilot: Option<Pilot>,
        /// Total target HP for Tholos fitting damage. Omit for the unbounded default.
        #[schemars(range(max = 100_000))]
        target_hp: Option<u32>,
        /// For activation, use hisec (the default) or nullsec. For targeting, omit or use null for unset, or select a security zone.
        system_security: Option<SystemSecuritySelection>,
        /// Pacifier shield repair only. Omit for the All 5 preset's security status.
        pilot_security: Option<pilot_security::Input>,
        /// For qualified Cyclone shield repair, Rupture fitting or bay_survival. Use EM, thermal, kinetic and explosive order.
        incoming_damage_weights: Option<[f64; 4]>,
    },
    Revision {
        workspace: u64,
        revision: u64,
        #[schemars(with = "Pilot", default, skip_serializing_if = "Option::is_none")]
        pilot: Option<Pilot>,
        /// Total target HP for Tholos fitting damage. Omit for the unbounded default.
        #[schemars(range(max = 100_000))]
        target_hp: Option<u32>,
        /// For activation, use hisec (the default) or nullsec. For targeting, omit to use the revision setting or use null for unset.
        system_security: Option<SystemSecuritySelection>,
        /// Pacifier shield repair only. Omit for the All 5 preset's security status.
        pilot_security: Option<pilot_security::Input>,
        /// For qualified Rupture fitting or bay_survival. Use EM, thermal, kinetic and explosive order.
        incoming_damage_weights: Option<[f64; 4]>,
    },
}

impl<'de> Deserialize<'de> for LocalCandidate {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // Deserialize directly so JSON skill/attribute IDs retain their numeric-key semantics.
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Input {
            #[serde(default, deserialize_with = "present")]
            fit: Option<Box<Fit>>,
            #[serde(default, deserialize_with = "present")]
            workspace: Option<u64>,
            #[serde(default, deserialize_with = "present")]
            revision: Option<u64>,
            #[serde(default, deserialize_with = "present")]
            pilot: Option<Pilot>,
            target_hp: Option<u32>,
            #[serde(default, deserialize_with = "present")]
            system_security: Option<SystemSecuritySelection>,
            pilot_security: Option<pilot_security::Input>,
            incoming_damage_weights: Option<[f64; 4]>,
        }

        let input = Input::deserialize(deserializer)?;
        let Input {
            fit,
            workspace,
            revision,
            pilot,
            target_hp,
            system_security,
            pilot_security,
            incoming_damage_weights,
        } = input;
        match (fit, workspace, revision) {
            (Some(fit), None, None) => Ok(Self::Inline {
                fit,
                pilot,
                target_hp,
                system_security,
                pilot_security,
                incoming_damage_weights,
            }),
            (None, Some(workspace), Some(revision)) => Ok(Self::Revision {
                workspace,
                revision,
                pilot,
                target_hp,
                system_security,
                pilot_security,
                incoming_damage_weights,
            }),
            _ => Err(serde::de::Error::custom(
                "Provide either fit or both workspace and revision.",
            )),
        }
    }
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct LocalEvaluationResult {
    /// For a table with multiple pilots, these apply in order to each row.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = super::MAX_LOCAL_CANDIDATES))]
    pub pilots: Option<Vec<Pilot>>,
    /// Single shared pilot unless a candidate specifies its own.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pilot: Option<Pilot>,
    pub implementation: Implementation,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub columns: Option<Vec<LocalColumn>>,
    /// Comparison defaults. Activation and targeting report effective security. Rupture fitting and bay_survival report incoming damage weights per candidate. Cyclone shield repair echoes explicit incoming damage weights.
    pub settings: Settings,
    /// First variant index for each table row, including failures. With candidates.pilots,
    /// pilot j for row i is variants[row_to_variant[i] + j].
    /// Equivalent rows can share a variant. For a candidate list, read variants directly in input order.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = super::MAX_LOCAL_CANDIDATES))]
    pub row_to_variant: Option<Vec<usize>>,
    pub variants: Vec<LocalVariant>,
}

#[derive(Clone, Copy, Debug, Serialize, JsonSchema)]
pub struct LocalRevisionReference {
    pub workspace: u64,
    pub revision: u64,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum LocalVariant {
    Complete {
        index: usize,
        #[serde(skip_serializing_if = "Option::is_none")]
        pilot: Option<Pilot>,
        #[serde(skip_serializing_if = "Option::is_none")]
        source: Option<LocalRevisionReference>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pilot_security: Option<pilot_security::Resolved>,
        #[serde(skip_serializing_if = "Option::is_none")]
        incoming_damage_weights: Option<[f64; 4]>,
        /// Hardener selection on the qualified Rupture, including Fit Pattern when no override is stored.
        #[serde(skip_serializing_if = "Option::is_none")]
        reactive_armor_pattern: Option<ReactiveArmorPattern>,
        metrics: LocalMetrics,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        fitting_diagnostics: Vec<Issue>,
    },
    Failed {
        index: usize,
        #[serde(skip_serializing_if = "Option::is_none")]
        pilot: Option<Pilot>,
        #[serde(skip_serializing_if = "Option::is_none")]
        source: Option<LocalRevisionReference>,
        issue: Issue,
    },
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum LocalMetrics {
    // The local fitting path checks the variant and shares its allocation.
    Fitting(#[schemars(with = "Evaluation")] Arc<ComparisonMetrics>),
    Columns {
        /// Same order as columns. Null means unavailable.
        values: Vec<Option<f64>>,
        missing_skills: BTreeMap<TypeId, [u8; 2]>,
        fitting_issues: Vec<String>,
    },
    Mining(crate::refine_procurer::MiningMetrics),
    Activation(crate::refine_activation::ActivationMetrics),
    Targeting {
        system_security: StructureSecurity,
        #[serde(flatten)]
        stats: crate::refine_structure_targeting::TargetingStats,
    },
    StructureService(crate::refine_structure_service::ServiceMetrics),
    OutgoingRepairs(super::fleet::outgoing::OutgoingRepairs),
    BaySurvival(crate::refine_bay_survival::BaySurvivalMetrics),
}

#[derive(Clone, Copy, Debug, Serialize, JsonSchema)]
pub struct StructureSecurity {
    /// The selected security zone or null when unset.
    pub selected: Option<SystemSecurity>,
    /// Effective zone used for the targeting calculation. Unset uses nullsec.
    pub effective: SystemSecurity,
}

impl StructureSecurity {
    pub(super) fn new(selected: Option<SystemSecurity>) -> Self {
        Self {
            selected,
            effective: selected.unwrap_or(SystemSecurity::Nullsec),
        }
    }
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
    pub access: ProfileAccess,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum ProfileAccess {
    /// The profile provides committed reads.
    CommittedOnly { issue: Issue },
    /// The profile matches the operator's registered offline deployment.
    ManagedOffline {
        profile_generation: String,
        backup_status: &'static str,
    },
    /// The profile matches the registered desktop and its negotiated capabilities.
    ManagedLive {
        profile_generation: String,
        effective_fit_capture: bool,
        /// Effective fitted ammunition capture on a qualified active Caracal.
        live_caracal_ammunition_capture: bool,
        /// Effective rack Heat capture on the qualified three-launcher All 5 Kestrel.
        live_kestrel_heat_capture: bool,
        /// Effective drone deployment capture on the archived All 5 Vexor.
        live_vexor_drone_capture: bool,
        /// Present a verified archived Vexor copy already created offline.
        live_vexor_copy_presentation: bool,
        /// Create and present named copies from committed Caracal revisions.
        live_caracal_copy: bool,
        temporary_skill_capture: bool,
        replace_active_fit: bool,
        live_tab_inventory: bool,
        live_fit_selection: bool,
        live_tab_notes: bool,
        live_tab_notes_label: bool,
        live_fit_history: bool,
        step_replacement_history: bool,
    },
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CaptureFit {
    pub profile: u64,
    pub fit_id: u64,
    /// Capture the fit's selected damage pattern and target library IDs and values.
    /// Required for the qualified saved Kestrel Heat and ammunition, Caracal, Pacifier and Vexor workflows.
    #[serde(default)]
    pub combat_profiles: bool,
    /// Capture both implant lists on the supported saved Crystal Kestrel.
    #[serde(default)]
    pub crystal_implants: bool,
    pub workspace: Option<u64>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CaptureLiveFit {
    pub profile: u64,
    pub profile_generation: String,
    pub workspace: Option<u64>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct CaptureResult {
    pub workspace: u64,
    pub revision: RevisionView,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct SavedFitRestrictionInspection {
    pub source_state: &'static str,
    pub profile: u64,
    pub fit_id: u64,
    pub ship_type_id: TypeId,
    pub title: String,
    /// SQL null represents the unset flag. Pyfa treats it as false.
    pub stored_ignore_restrictions: Option<bool>,
    pub effective_ignore_restrictions: bool,
    /// Stored rows in global position order, including explicit empty rows.
    pub local_slots: Vec<SavedFitRestrictionSlot>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub restriction_issue: Option<Issue>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct SavedFitRestrictionSlot {
    pub position: u8,
    pub slot: Slot,
    pub slot_index: u32,
    pub type_id: Option<TypeId>,
    pub charge_type_id: Option<TypeId>,
    pub state: Option<ModuleState>,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct DetectedPyfaProfile {
    pub save_directory: String,
    pub kind: &'static str,
    pub read_only: bool,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Environment {
    pub implementation: Implementation,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detected_pyfa_profile: Option<DetectedPyfaProfile>,
    pub supported_hull: TypeId,
    pub modules: Vec<SupportedModule>,
    pub metrics: &'static [&'static str],
    pub resource_fields: &'static [&'static str],
    pub pilots: [PilotPreset; 3],
    pub settings: Settings,
    pub limits: Limits,
    pub local_fitting: LocalFittingEnvironment,
    pub capacitor: CapacitorEnvironment,
    pub fleet: super::fleet::FleetEnvironment,
    pub combat_profiles: super::combat_profiles::CombatProfileEnvironment,
    pub graphs: GraphEnvironment,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct GraphEnvironment {
    pub series: &'static [crate::GraphSeries],
    pub x_axes: &'static [crate::GraphAxis],
    pub max_samples: usize,
    pub settings: Settings,
    pub example_eft: &'static str,
    pub ecm_burst_coverage: &'static str,
    pub lock_time_coverage: &'static str,
    pub simulated_capacitor_coverage: &'static str,
    pub mobility_coverage: &'static str,
    pub warp_time_coverage: &'static str,
    pub ewar_coverage: &'static str,
    pub missile_graph_coverage: &'static str,
    pub fighter_range_graph_coverage: &'static str,
    pub target_damage_graph_coverage: &'static str,
    pub missile_time_graph_coverage: &'static str,
    pub spool_time_graph_coverage: &'static str,
    pub application_profile_coverage: &'static str,
}
#[derive(Debug, Serialize, JsonSchema)]
pub struct CapacitorEnvironment {
    pub tool: &'static str,
    pub coverage: &'static str,
    pub pilots: &'static [PilotPreset],
    pub trace_through_s_max: f64,
    pub trace_points_max: usize,
    pub settings: Settings,
    pub example_eft: &'static str,
    pub schedule_fits: [super::fleet::ExampleFit; 7],
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct LocalFittingEnvironment {
    pub tool: &'static str,
    pub coverage: &'static str,
    pub validation_status: &'static str,
    pub metrics: &'static [&'static str],
    pub conditional_metrics: &'static [&'static str],
    pub resource_fields: &'static [&'static str],
    pub settings: Settings,
    pub candidates_per_call: usize,
    pub modules_per_fit: usize,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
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
    spool_scale: Some(1.0),
    spool: None,
    incoming_damage_weights: [25.0; 4],
    implant_source: "character",
    strict_skill_levels: true,
};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, JsonSchema)]
pub struct Settings {
    pub security: &'static str,
    pub factor_reload: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spool_scale: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spool: Option<Spool>,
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
            spool: self.spool.unwrap_or(Spool {
                kind: SpoolKind::SpoolScale,
                amount: self.spool_scale.unwrap_or(1.0),
                force: false,
            }),
            system_security: if self.security == "hisec" {
                SystemSecurity::Hisec
            } else {
                SystemSecurity::Nullsec
            },
            projected_modules: Vec::new(),
            capacitor_trace: None,
            target_hp: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, JsonSchema)]
pub struct ComparisonSettings {
    pub security: &'static str,
    /// Null when successful fitting comparisons disagree about Factor Reload.
    pub factor_reload: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spool_scale: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spool: Option<Spool>,
    pub incoming_damage_weights: Option<[f64; 4]>,
    pub implant_source: &'static str,
    pub strict_skill_levels: Option<bool>,
}

impl From<Settings> for ComparisonSettings {
    fn from(settings: Settings) -> Self {
        Self {
            security: settings.security,
            factor_reload: Some(settings.factor_reload),
            spool_scale: settings.spool_scale,
            spool: settings.spool,
            incoming_damage_weights: Some(settings.incoming_damage_weights),
            implant_source: settings.implant_source,
            strict_skill_levels: Some(settings.strict_skill_levels),
        }
    }
}

impl ComparisonSettings {
    pub(super) fn retain_shared(&mut self, settings: Settings) -> bool {
        let mixed = *self != settings.into();
        if self.security != settings.security {
            self.security = "per_revision";
        }
        if self.implant_source != settings.implant_source {
            self.implant_source = "per_revision";
        }
        self.factor_reload = self
            .factor_reload
            .filter(|&value| value == settings.factor_reload);
        self.spool_scale = self
            .spool_scale
            .filter(|&value| Some(value) == settings.spool_scale);
        self.spool = self.spool.filter(|&value| Some(value) == settings.spool);
        self.incoming_damage_weights = self
            .incoming_damage_weights
            .filter(|&value| value == settings.incoming_damage_weights);
        self.strict_skill_levels = self
            .strict_skill_levels
            .filter(|&value| value == settings.strict_skill_levels);
        mixed
    }
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Limits {
    pub workspaces: usize,
    pub revisions_per_workspace: usize,
    pub eft_inputs_per_call: usize,
    pub eft_bytes: usize,
    pub eft_lines: usize,
    pub xml_inputs_per_call: usize,
    pub xml_bytes: usize,
    pub esi_inputs_per_call: usize,
    pub esi_bytes: usize,
    pub edits_per_call: usize,
    pub revisions_per_comparison: usize,
    pub sources_per_analysis: usize,
    pub branches_per_analysis: usize,
    pub views_per_analysis: usize,
    pub cells_per_analysis: usize,
    pub analysis_response_bytes: usize,
    pub comparisons_in_progress: usize,
    pub evaluations_in_progress: usize,
    pub evaluation_workers: usize,
    /// Maximum retained results. Large fits and plot samples can reach the memory limits first.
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
#[schemars(extend("type" = "object"))]
pub enum DeriveResult {
    Import {
        workspace: u64,
        inputs: Vec<Imported>,
    },
    Register {
        workspace: u64,
        revision: RevisionView,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        warnings: Vec<Issue>,
    },
    Create {
        workspace: u64,
        revision: RevisionView,
    },
    Edit {
        workspace: u64,
        revision: RevisionView,
        changes: Vec<Change>,
        #[serde(skip_serializing_if = "Option::is_none")]
        dynamic_item: Option<super::dynamic_item::Selection>,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        warnings: Vec<Issue>,
    },
    Fork {
        workspace: u64,
        revision: RevisionView,
    },
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum Imported {
    Accepted {
        input: usize,
        revision: RevisionView,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        warnings: Vec<Issue>,
        #[serde(skip_serializing_if = "Option::is_none")]
        eft_rack_observations: Option<Arc<EftRackObservations>>,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        fitting_diagnostics: Vec<Issue>,
    },
    Partial {
        input: usize,
        revision: RevisionView,
        issues: Vec<Issue>,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        warnings: Vec<Issue>,
        #[serde(skip_serializing_if = "Option::is_none")]
        eft_rack_observations: Option<Arc<EftRackObservations>>,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        fitting_diagnostics: Vec<Issue>,
    },
    Rejected {
        input: usize,
        issue: Issue,
    },
}

pub type EftRackObservations = BTreeMap<Slot, EftRackObservation>;

/// Pyfa Port and first-load observations where slots or module states need separate reporting.
/// Edit the physical revision rack.
#[derive(Debug, Serialize, JsonSchema)]
pub struct EftRackObservation {
    /// Pyfa Port's returned rack, including empty rows.
    pub port: Vec<Option<FittedModule>>,
    /// The rack after Pyfa's fitting service first loads the fit.
    pub first_load: Vec<Option<FittedModule>>,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct RevisionView {
    pub id: u64,
    pub parent: Option<u64>,
    pub title: String,
    /// Imported or committed notes. An empty string is a saved empty note.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    /// A saved note could not be included. The fitting and pilot were captured.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes_issue: Option<Issue>,
    pub ship_type_id: TypeId,
    /// Effective tactical mode for the bare Confessor. Defaults to Defense.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode_type_id: Option<TypeId>,
    /// Selected and effective security for the registered targeting Astrahus.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub system_security: Option<StructureSecurity>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pilot_security: Option<pilot_security::View>,
    /// Each array starts at slot zero. Null marks an empty slot.
    pub racks: BTreeMap<Slot, Vec<Option<FittedModule>>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub implants: Vec<FitImplant>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub implant_context: Option<CrystalImplantContext>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub propulsion_context: Option<CapturedPropulsionContext>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub boosters: Vec<crate::FitBooster>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub cargo: Vec<crate::CargoStack>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub drones: Vec<crate::DroneStack>,
    /// Effective fighter squadrons in fit order.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub fighters: Vec<crate::FighterStack>,
    /// The active projected stack, separate from the local drone bay.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub projected_drones: Option<ProjectedDrones>,
    /// Projected Scarab squadrons in collection order, separate from local fighters.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub projected_fighters: Vec<ProjectedFighter>,
    /// Projected modules in the revision's collection order.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub projected_modules: Vec<ProjectedTargetingModule>,
    pub source: RevisionOrigin,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct FighterReplacement {
    pub stack_index: usize,
    pub result_index: usize,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct ProjectedModuleReplacement {
    pub before: ProjectedTargetingModule,
    pub after: ProjectedTargetingModule,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, JsonSchema)]
pub struct ProjectedTargetingModule {
    pub module_index: usize,
    pub type_id: TypeId,
    pub charge_type_id: Option<TypeId>,
    pub state: ModuleState,
    /// The stored distance, or null for Pyfa's unset distance.
    pub range_m: Option<u32>,
    /// The stored cycle override. An absent override inherits the comparison default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spool: Option<Spool>,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct CrystalImplantContext {
    /// Effective implant source on this revision.
    pub source: crate::ImplantSource,
    /// Committed clone implants, including disabled rows.
    pub character_implants: Vec<FitImplant>,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct CapturedPropulsionContext {
    /// Committed implant source selected on the fit.
    pub source: ImplantSource,
    pub character_implants: Vec<CapturedPropulsionImplant>,
    pub fit_implants: Vec<CapturedPropulsionImplant>,
    /// The selected list including disabled rows. An empty list supplies no implants.
    pub applicable_implants: Vec<CapturedPropulsionImplant>,
    /// Pyfa's committed display name, including the Alpha suffix when applicable.
    pub pilot_display_name: String,
    /// Raw saved clone ID. Both null and zero designate Omega.
    pub alpha_clone_id: Option<i64>,
    /// Training default before clone caps. Null is an unlearned default.
    pub default_skill_level: Option<u8>,
    /// Explicit stored training levels. Null and zero remain distinct.
    pub saved_skill_levels: BTreeMap<TypeId, Option<u8>>,
    /// Raw modification time from the saved fit row.
    pub modified: Option<String>,
}

#[derive(Clone, Copy, Debug, Serialize, JsonSchema)]
pub struct CapturedPropulsionImplant {
    pub implant_id: i64,
    pub type_id: TypeId,
    pub active: bool,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RevisionOrigin {
    Eft {
        bytes: usize,
    },
    EftCfg {
        bytes: usize,
    },
    EftCfgFile {
        decoded_bytes: usize,
    },
    Dna {
        bytes: usize,
    },
    Xml {
        bytes: usize,
    },
    XmlFile {
        decoded_bytes: usize,
    },
    Esi {
        bytes: usize,
    },
    Created,
    Typed,
    Purchase {
        provenance: Box<super::PurchaseProvenance>,
    },
    Saved {
        capture: Box<SavedProvenance>,
    },
    Live {
        capture: Box<LiveProvenance>,
    },
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct LiveProvenance {
    pub source_state: &'static str,
    pub profile: u64,
    pub profile_generation: String,
    pub fit_id: u64,
    pub effective_revision: String,
    /// The saved base verified against this completed desktop capture.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub save_base: Option<LiveSaveBase>,
    pub open_fit_ids: Vec<u64>,
    pub pilot_id: u64,
    pub pilot_name: String,
    pub pilot_revision: String,
    pub pilot: Pilot,
    pub pilot_has_temporary_skill_edits: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pilot_skill_edits: Vec<LiveSkillEdit>,
    /// Pyfa skill entries with no learned level. The effective calculation level is zero.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pilot_unlearned_skill_ids: Vec<TypeId>,
    pub settings: Settings,
    pub settings_source: &'static str,
    pub settings_provenance: LiveSettingsProvenance,
    pub settings_revision: String,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, Serialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum LiveSaveBase {
    Eligible {
        saved_fit_revision: String,
        pilot_revision: String,
    },
    Unavailable {
        code: String,
        field: String,
        detail: String,
    },
}

#[derive(Clone, Copy, Debug, JsonSchema, Serialize)]
pub struct LiveSettingsProvenance {
    pub security: &'static str,
    pub implant_source: &'static str,
    pub factor_reload: &'static str,
    pub strict_skill_levels: &'static str,
    pub spool_scale: &'static str,
    pub incoming_damage_weights: &'static str,
}

#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LiveSkillEdit {
    pub skill_id: TypeId,
    pub active_level: u8,
    pub saved_level: u8,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct PilotFallback {
    /// The saved fit's missing character reference. Null means Pyfa cleared it.
    pub stored_character_id: Option<u64>,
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pilot_fallback: Option<PilotFallback>,
    pub pilot: Pilot,
    pub settings_files: BTreeMap<String, Option<String>>,
    pub settings: Settings,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub combat_profiles: Option<CapturedCombatProfiles>,
}

#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
pub struct FittedModule {
    pub type_id: TypeId,
    pub charge_type_id: Option<TypeId>,
    pub state: ModuleState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spool: Option<Spool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mutation: Option<crate::Mutation>,
    /// Selected override on the qualified Reactive Armor Hardener. Omitted for Fit Pattern.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reactive_armor_pattern: Option<ReactiveArmorPattern>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Hash, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReactiveArmorPattern {
    /// Adapt to the fit's incoming damage.
    #[default]
    FitPattern,
    /// Apply the active hardener's base resistances without shifting them.
    DoNotAdapt,
    /// Adapt to 100% kinetic damage.
    Kinetic,
    /// Adapt to 25% of each damage type.
    Uniform,
}

impl ReactiveArmorPattern {
    pub(super) fn adaptation_weights(self) -> Option<[f64; 4]> {
        match self {
            Self::FitPattern => None,
            // Refine leaves the active effect at its base resistances when it receives no damage.
            Self::DoNotAdapt => Some([0.0; 4]),
            Self::Kinetic => Some([0.0, 0.0, 100.0, 0.0]),
            Self::Uniform => Some([25.0; 4]),
        }
    }
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum Change {
    ProjectedDrones {
        projected_drones_before: Option<ProjectedDrones>,
        projected_drones_after: Option<ProjectedDrones>,
    },
    ProjectedFighters {
        projected_fighters_before: Vec<ProjectedFighter>,
        projected_fighters_after: Vec<ProjectedFighter>,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        replacements: Vec<FighterReplacement>,
    },
    ProjectedModuleVariation {
        /// Original and final rows in descending source order.
        replacements: Vec<ProjectedModuleReplacement>,
        other_family_indices: Vec<usize>,
        already_selected_indices: Vec<usize>,
    },
    ProjectedModule {
        module_index: usize,
        before: Option<ProjectedTargetingModule>,
        after: Option<ProjectedTargetingModule>,
    },
    TacticalMode {
        before_mode_type_id: TypeId,
        after_mode_type_id: TypeId,
    },
    SystemSecurity {
        before_system_security: StructureSecurity,
        after_system_security: StructureSecurity,
    },
    PilotSecurity {
        before_pilot_security: pilot_security::FitSelection,
        after_pilot_security: pilot_security::FitSelection,
    },
    Slot {
        slot: Slot,
        slot_index: u32,
        before: Option<FittedModule>,
        after: Option<FittedModule>,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        adjusted_states: Vec<AdjustedState>,
    },
    Move {
        slot: Slot,
        slot_index: u32,
        to_slot_index: u32,
        moved: FittedModule,
        swapped: Option<FittedModule>,
    },
    Cargo {
        cargo_index: usize,
        before: Option<CargoStack>,
        after: Option<CargoStack>,
    },
    Booster {
        booster_type_id: TypeId,
        before: Option<crate::FitBooster>,
        after: Option<crate::FitBooster>,
    },
    Implants {
        implants_before: Vec<FitImplant>,
        implants_after: Vec<FitImplant>,
        #[serde(skip_serializing_if = "Option::is_none")]
        source_before: Option<crate::ImplantSource>,
        #[serde(skip_serializing_if = "Option::is_none")]
        source_after: Option<crate::ImplantSource>,
    },
    ImplantSet {
        set_id: i64,
        added_type_ids: Vec<TypeId>,
        already_fitted_type_ids: Vec<TypeId>,
        replaced_implants: Vec<FitImplant>,
    },
    DroneSplit {
        stack_index: usize,
        appended_stack_index: usize,
        before: crate::DroneStack,
        remaining: crate::DroneStack,
        appended: crate::DroneStack,
    },
    DroneStow {
        stack_index: usize,
        stack: crate::DroneStack,
    },
    DroneStack(DroneStackChange),
    DroneMutation(DroneReplacement),
    DroneRoll {
        #[serde(flatten)]
        replacement: DroneReplacement,
        attribute_ranges: BTreeMap<u32, DroneRollRange>,
        #[serde(skip_serializing_if = "Option::is_none")]
        draws: Option<BTreeMap<u32, f64>>,
    },
    DroneVariation {
        /// Changed stacks, in Pyfa's descending source order.
        replacements: Vec<DroneReplacement>,
        /// Original positions excluded by the clicked stack's variation family.
        other_family_indices: Vec<usize>,
        /// Original positions already using the chosen type.
        already_selected_indices: Vec<usize>,
    },
    DroneStackRemoval {
        updates: Vec<DroneStackChange>,
    },
    DroneMerge {
        source_index: usize,
        target_index: usize,
        result_index: usize,
        source: crate::DroneStack,
        target: crate::DroneStack,
        merged: crate::DroneStack,
    },
    DroneActiveQuantity {
        stack_index: usize,
        before: crate::DroneStack,
        after: crate::DroneStack,
    },
    FighterVariation {
        fighters_before: Vec<crate::FighterStack>,
        fighters_after: Vec<crate::FighterStack>,
        replacements: Vec<FighterReplacement>,
        already_selected_indices: Vec<usize>,
    },
    Fighter {
        stack_index: usize,
        /// Null when the squadron was added.
        before: Option<crate::FighterStack>,
        /// Null when the squadron was removed.
        after: Option<crate::FighterStack>,
    },
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct DroneRollRange {
    pub base: f64,
    pub minimum: f64,
    pub maximum: f64,
    pub decimal_places: usize,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct DroneReplacement {
    /// Original position before this edit.
    pub stack_index: usize,
    /// Position after all replacements in this edit.
    pub result_index: usize,
    pub before: crate::DroneStack,
    pub after: crate::DroneStack,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct DroneStackChange {
    pub stack_index: usize,
    pub before: Option<crate::DroneStack>,
    pub after: Option<crate::DroneStack>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct AdjustedState {
    pub slot: Slot,
    pub slot_index: u32,
    pub before: ModuleState,
    pub after: ModuleState,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct EvaluationResult {
    pub implementation: Implementation,
    pub workspace: u64,
    pub settings: ComparisonSettings,
    #[serde(skip_serializing_if = "ComparisonRequest::is_fitting")]
    pub requested_metrics: ComparisonRequest,
    pub variants: Vec<Variant>,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum ComparisonMetrics {
    Fitting(Evaluation),
    #[schemars(skip)]
    Mining(crate::refine_procurer::MiningMetrics),
    #[schemars(skip)]
    Activation(crate::refine_activation::ActivationMetrics),
    #[schemars(skip)]
    StructureTargeting(crate::refine_structure_targeting::TargetingStats),
    #[schemars(skip)]
    StructureService(crate::refine_structure_service::ServiceMetrics),
    #[schemars(skip)]
    OutgoingRepairs(super::fleet::outgoing::OutgoingRepairs),
    #[schemars(skip)]
    BaySurvival(crate::refine_bay_survival::BaySurvivalMetrics),
    BoosterEffects(Box<crate::BoosterEffectsEvaluation>),
    BoosterTurret(crate::BoosterTurretEvaluation),
    FittedBoosterEffects(Box<crate::FittedBoosterEvaluation<crate::BoosterEffectsEvaluation>>),
    FittedBoosterTurret(crate::FittedBoosterEvaluation<crate::BoosterTurretEvaluation>),
    RackHeat(crate::refine_rack_heat::RackHeatEvaluation),
    FittedAmmunition(crate::refine_fitted_ammunition::FittedAmmunitionEvaluation),
    C5Pulsar(Box<crate::C5PulsarEvaluation>),
    Bombing(Box<crate::refine_bombing::Evaluation>),
    IncomingEcm(crate::IncomingEcmEvaluation),
    IncomingTargeting(crate::IncomingTargetingEvaluation),
    OwnedIncomingRepair {
        projected_modules: Vec<ProjectedTargetingModule>,
        /// Spoolup Cycles for each module in collection order, including offline rows.
        effective_cycles: Vec<u32>,
        remote_incoming_per_s: crate::refine_tank::LayerValues<f64>,
        effective_armor_repair_hp_per_s: f64,
    },
    OwnedIncomingTargeting {
        target_range_m: f64,
        scan_resolution_mm: f64,
        signature_radius_m: f64,
        projected_modules: Vec<ProjectedTargetingModule>,
    },
    Capacitor(CapacitorEvaluation),
    Profiles(Box<crate::ProfileEvaluation>),
    Graph(crate::GraphEvaluation),
    EcmBurstGraph(crate::EcmBurstGraphEvaluation),
    LockGraph(crate::LockGraphEvaluation),
    MobilityGraph(crate::MobilityGraphEvaluation),
    WarpGraph(crate::WarpGraphEvaluation),
    EwarGraph(crate::EwarGraphEvaluation),
    MissileGraph(crate::MissileGraphEvaluation),
    MissileTargetGraph(crate::MissileTargetGraphEvaluation),
    FighterRangeGraph(crate::FighterRangeGraphEvaluation),
    TargetDamageGraph(crate::TargetDamageGraphEvaluation),
    MissileTimeGraph(crate::MissileTimeGraphEvaluation),
    SpoolTimeGraph(crate::SpoolTimeEvaluation),
    ApplicationProfile(crate::ApplicationProfileEvaluation),
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum Variant {
    Complete {
        revision: u64,
        pilot: PilotPreset,
        metrics: Arc<ComparisonMetrics>,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        fitting_diagnostics: Vec<Issue>,
        /// Effective pilot status and menu choice on a captured Pacifier.
        #[serde(skip_serializing_if = "Option::is_none")]
        pilot_security: Option<pilot_security::Resolved>,
        /// Effective settings when successful fitting comparisons use different settings.
        #[serde(skip_serializing_if = "Option::is_none")]
        settings: Option<Settings>,
        #[serde(skip_serializing_if = "Option::is_none")]
        saved_pilot_revision: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        profiles: Option<Box<ResolvedProfiles>>,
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
