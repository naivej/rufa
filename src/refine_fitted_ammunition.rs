use std::collections::BTreeSet;

use refine_core::{ItemCommon, ItemId, Sol};
use schemars::JsonSchema;
use serde::Serialize;

use crate::{
    EvaluationError, Fit, Module, ModuleState, ResolvedModule, Slot, TypeId,
    refine_data::{
        self, CARACAL, CARACAL_HIGH_SLOTS, COMPACT_LIGHT_LAUNCHER, KESTREL, MJOLNIR_ROCKET,
        ROCKET_LAUNCHER_I,
    },
    refine_evaluation::engine_error,
};

mod modifiers;
use modifiers::ModifiedAttribute;

const LAUNCHER: TypeId = 499;
const COMPACT: TypeId = COMPACT_LIGHT_LAUNCHER.id;
const SCOURGE: TypeId = 210;
const INFERNO: TypeId = 211;
const AFTERBURNER_I: TypeId = 439;
const KESTREL_HIGH_SLOTS: usize = 4;
const THREE_LAUNCHERS: [&[TypeId]; 3] = [&[LAUNCHER; 3], &[], &[]];
const CAPACITOR_EXAMPLE: [&[TypeId]; 3] = [
    &[LAUNCHER; KESTREL_HIGH_SLOTS],
    &[AFTERBURNER_I, 399, 1195, 377],
    &[12274, 2046],
];

pub(crate) const COVERAGE: &str = "All 5 Kestrel EFT with three Light Missile Launcher I in high slots 0–2, no other fitted equipment, and optional Scourge or Inferno Light Missile, spare Light Missile Launcher I, Caldari Navy or Guristas Scourge Light Missile, or Arbalest Compact Light Missile Launcher cargo. With an empty hold or only ordinary Scourge, Inferno, spare Light Missile Launcher I or 1MN Afterburner I in cargo, the rack can have one to three Light Missile Launcher I in physical high slots 0–2. These launcher-only racks allow active, online, offline and overheated states independently. Also supports the cargo-free capacitor example and the workspace launcher variation layouts. The three-light-launcher variation layout can carry spare launchers of either type and loose Scourge or Inferno. Kestrel light launchers can use Scourge Light Missile, Inferno Light Missile or no charge. For a saved Kestrel with the captured All 5 pilot and an empty hold, fit one to three active Light Missile Launcher I in any high slots 0–3. Overheating requires three Scourge launchers in slots 0–2. Also supports an All 5 Caracal created in a workspace, imported from EFT, DNA, a fitting link or offline ESI, or captured from a supported saved or live fit, with up to five Rocket Launcher I, active, online or offline, with Mjolnir Rocket or no charge and optional Mjolnir Rocket cargo. A constructed Caracal can also carry Caldari Navy Mjolnir Rocket.";

pub(crate) const KESTREL_VARIATION_LAYOUT: &str = "Use a Kestrel with three Light Missile Launcher I or Arbalest Compact Light Missile Launcher in physical high slots 0–2. You can carry spare launchers of either type or loose Scourge or Inferno. A cargo-free Kestrel can also use an active unloaded Rocket Launcher I in high slot 0 and light launchers in physical high slots 1–3. Light launchers can be active, overheated, or offline. Use Scourge or Inferno Light Missile or leave the light launchers unloaded.";

pub(crate) fn is_light_launcher(type_id: TypeId) -> bool {
    matches!(type_id, LAUNCHER | COMPACT)
}

pub(crate) fn is_kestrel_launcher_exchange_cargo(type_id: TypeId) -> bool {
    is_light_launcher(type_id) || matches!(type_id, SCOURGE | INFERNO)
}

pub(crate) fn is_kestrel_variation_layout(fit: &Fit) -> bool {
    if fit.ship_type_id != KESTREL
        || fit.mode_type_id.is_some()
        || !fit.drones.is_empty()
        || fit.unsupported_equipment(true).is_some()
    {
        return false;
    }
    let mut high = [None; KESTREL_HIGH_SLOTS];
    for module in &fit.modules {
        let Some(slot) = module
            .slot_index
            .and_then(|index| high.get_mut(index as usize))
        else {
            return false;
        };
        if slot.replace(module).is_some()
            || module.range_m.is_some()
            || module.spool.is_some()
            || module.mutation.is_some()
        {
            return false;
        }
    }
    let light_launcher = |module: &Module| {
        is_light_launcher(module.type_id)
            && matches!(
                module.state.unwrap_or(ModuleState::Active),
                ModuleState::Offline | ModuleState::Active | ModuleState::Overheated
            )
            && module
                .charge_type_id
                .is_none_or(|charge| matches!(charge, SCOURGE | INFERNO))
    };
    match high {
        [Some(first), Some(second), Some(third), None] => {
            [first, second, third].into_iter().all(light_launcher)
                && fit
                    .cargo
                    .iter()
                    .all(|stack| is_kestrel_launcher_exchange_cargo(stack.type_id))
        }
        [Some(rocket), Some(first), Some(second), Some(third)] => {
            fit.cargo.is_empty()
                && rocket.type_id == ROCKET_LAUNCHER_I
                && rocket.state.unwrap_or(ModuleState::Active) == ModuleState::Active
                && rocket.charge_type_id.is_none()
                && [first, second, third].into_iter().all(light_launcher)
        }
        _ => false,
    }
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct FittedAmmunitionEvaluation {
    /// Physical high slots in order. Null marks an empty slot.
    pub high_slots: FittedHighSlots,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum FittedHighSlots {
    Kestrel([Option<FittedLauncher>; KESTREL_HIGH_SLOTS]),
    Caracal([Option<FittedLauncher>; CARACAL_HIGH_SLOTS as usize]),
}

impl FittedHighSlots {
    pub(crate) fn heap_bytes(&self) -> usize {
        let slots: &[_] = match self {
            Self::Kestrel(slots) => slots,
            Self::Caracal(slots) => slots,
        };
        slots
            .iter()
            .flatten()
            .flat_map(|launcher| {
                [
                    launcher.modified_attributes.as_deref(),
                    launcher
                        .magazine
                        .as_ref()
                        .and_then(|m| m.modified_attributes.as_deref()),
                ]
            })
            .flatten()
            .map(|attrs| {
                size_of_val(attrs)
                    + attrs
                        .iter()
                        .map(|a| a.modifiers.capacity() * size_of::<modifiers::SkillModifier>())
                        .sum::<usize>()
            })
            .sum()
    }
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct FittedLauncher {
    pub type_id: TypeId,
    pub state: ModuleState,
    /// Null marks an unloaded launcher.
    pub magazine: Option<FittedMagazine>,
    /// Fitted launcher changes when include_modifiers is true.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modified_attributes: Option<Box<[ModifiedAttribute]>>,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct FittedMagazine {
    pub charge_type_id: TypeId,
    /// Number of charges in the fitted magazine when fully loaded.
    pub magazine_charges: u32,
    /// Number of shots available in the fitted magazine when fully loaded.
    pub magazine_shots: u32,
    /// Fitted charge changes when include_modifiers is true.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modified_attributes: Option<Box<[ModifiedAttribute]>>,
}

fn unsupported_fit(field: impl Into<String>) -> EvaluationError {
    EvaluationError::new("unsupported_fitted_ammunition_fit", field, COVERAGE)
}

pub(crate) fn check_captured_fit(fit: &Fit) -> Result<(), EvaluationError> {
    match fit.ship_type_id {
        CARACAL => check_caracal(fit, false),
        KESTREL => check_saved_kestrel(fit),
        _ => Err(unsupported_fit("fit.ship_type_id")),
    }
}

pub(crate) fn check_workspace_fit(fit: &Fit) -> Result<(), EvaluationError> {
    if fit.ship_type_id == CARACAL {
        return check_caracal(fit, true);
    }
    if is_kestrel_variation_layout(fit) {
        return Ok(());
    }
    if fit.ship_type_id != KESTREL {
        return Err(unsupported_fit("fit.ship_type_id"));
    }
    if fit.mode_type_id.is_some() {
        return Err(unsupported_fit("fit.mode_type_id"));
    }
    if !fit.drones.is_empty() {
        return Err(unsupported_fit("fit.drones"));
    }
    if let Some(equipment) = fit.unsupported_equipment(true) {
        return Err(unsupported_fit(format!("fit.{equipment}")));
    }
    let module_count = fit.modules.len();
    let light_launcher_rack_with_optional_cargo = (1..=THREE_LAUNCHERS[0].len())
        .contains(&module_count)
        && fit
            .cargo
            .iter()
            .all(|stack| matches!(stack.type_id, SCOURGE | INFERNO | LAUNCHER | AFTERBURNER_I));
    if !fit.cargo.is_empty()
        && !light_launcher_rack_with_optional_cargo
        && (module_count != THREE_LAUNCHERS[0].len()
            || fit.cargo.iter().any(|stack| {
                !matches!(stack.type_id, SCOURGE | INFERNO | LAUNCHER)
                    && !crate::refine_cargo::workspace_variation(KESTREL, stack.type_id)
            }))
    {
        return Err(unsupported_fit("fit.cargo"));
    }
    // State changes leave the magazine installed. Only the separate capacitor
    // fixture requires the default states of all its modules.
    let (racks, require_default_states) = match module_count {
        1 | 2 if light_launcher_rack_with_optional_cargo => (&THREE_LAUNCHERS, false),
        3 => (&THREE_LAUNCHERS, false),
        10 => (&CAPACITOR_EXAMPLE, true),
        _ => return Err(unsupported_fit("fit.modules")),
    };

    let mut occupied = BTreeSet::new();
    for (index, module) in fit.modules.iter().enumerate() {
        let field = || format!("fit.modules[{index}]");
        let spec = refine_data::find_module(module.type_id, false)
            .ok_or_else(|| unsupported_fit(field()))?;
        let slot_index = module.slot_index.ok_or_else(|| unsupported_fit(field()))?;
        let slot = spec.slot();
        let default_state = spec.default_state();
        if racks
            .get(slot as usize)
            .and_then(|rack| rack.get(slot_index as usize))
            != Some(&module.type_id)
            || !occupied.insert((slot, slot_index))
            || (require_default_states && module.state.unwrap_or(default_state) != default_state)
            || module.range_m.is_some()
            || module.spool.is_some()
            || module.mutation.is_some()
            || module.charge_type_id.is_some_and(|charge| {
                module.type_id != LAUNCHER || !matches!(charge, SCOURGE | INFERNO)
            })
        {
            return Err(unsupported_fit(field()));
        }
    }
    Ok(())
}

pub(crate) const MODIFIER_SCOPE: &str = "For include_modifiers use all_5 on a Kestrel EFT with an empty hold, only one to three active Light Missile Launcher I in high slots 0–2 and Scourge, Inferno or no charge. Omit include_modifiers for other magazine comparisons.";

pub(crate) fn check_modifier_fit(fit: &Fit) -> Result<(), EvaluationError> {
    let unsupported = |field: &str| {
        EvaluationError::new("unsupported_fitted_modifiers_fit", field, MODIFIER_SCOPE)
    };
    if fit.ship_type_id != KESTREL {
        return Err(unsupported("fit.ship_type_id"));
    }
    if !fit.cargo.is_empty() {
        return Err(unsupported("fit.cargo"));
    }
    if fit.modules.iter().any(|module| {
        module.type_id != LAUNCHER
            || module.state.unwrap_or(ModuleState::Active) != ModuleState::Active
    }) {
        return Err(unsupported("fit.modules"));
    }
    check_workspace_fit(fit).map_err(|issue| unsupported(&issue.field))
}

fn check_saved_kestrel(fit: &Fit) -> Result<(), EvaluationError> {
    if let Some(equipment) = fit.unsupported_equipment(false) {
        return Err(unsupported_fit(format!("fit.{equipment}")));
    }
    if fit
        .modules
        .iter()
        .any(|module| module.state == Some(ModuleState::Overheated))
    {
        return crate::refine_rack_heat::check_saved_fit(fit)
            .map_err(|issue| unsupported_fit(issue.field));
    }
    let mut high = [false; KESTREL_HIGH_SLOTS];
    if !(1..=THREE_LAUNCHERS[0].len()).contains(&fit.modules.len()) {
        return Err(unsupported_fit("fit.modules"));
    }
    for (index, module) in fit.modules.iter().enumerate() {
        let field = || format!("fit.modules[{index}]");
        let occupied = module
            .slot_index
            .and_then(|slot| high.get_mut(slot as usize))
            .ok_or_else(|| unsupported_fit(field()))?;
        if *occupied
            || module.type_id != LAUNCHER
            || module.state != Some(ModuleState::Active)
            || module
                .charge_type_id
                .is_some_and(|charge| !matches!(charge, SCOURGE | INFERNO))
            || module.range_m.is_some()
            || module.spool.is_some()
            || module.mutation.is_some()
        {
            return Err(unsupported_fit(field()));
        }
        *occupied = true;
    }
    Ok(())
}

pub(crate) fn check_caracal(fit: &Fit, workspace: bool) -> Result<(), EvaluationError> {
    if fit.ship_type_id != CARACAL {
        return Err(unsupported_fit("fit.ship_type_id"));
    }
    if let Some(equipment) = fit.unsupported_equipment(true) {
        return Err(unsupported_fit(format!("fit.{equipment}")));
    }
    if fit.mode_type_id.is_some() {
        return Err(unsupported_fit("fit.mode_type_id"));
    }
    if !fit.drones.is_empty() {
        return Err(unsupported_fit("fit.drones"));
    }
    if fit.cargo.iter().any(|stack| {
        stack.type_id != MJOLNIR_ROCKET
            && !(workspace && crate::refine_cargo::workspace_variation(CARACAL, stack.type_id))
    }) {
        return Err(unsupported_fit("fit.cargo"));
    }
    let mut occupied = BTreeSet::new();
    for (index, module) in fit.modules.iter().enumerate() {
        if !refine_data::supports_local_rocket_module(module, CARACAL_HIGH_SLOTS, true)
            || !module.slot_index.is_some_and(|slot| occupied.insert(slot))
            || module.range_m.is_some()
            || module.spool.is_some()
            || module.mutation.is_some()
        {
            return Err(unsupported_fit(format!("fit.modules[{index}]")));
        }
    }
    Ok(())
}

pub(crate) fn measure(
    sol: &mut Sol,
    ship_type_id: TypeId,
    modules: Vec<ResolvedModule>,
    module_ids: Vec<ItemId>,
    include_modifiers: bool,
) -> Result<FittedAmmunitionEvaluation, EvaluationError> {
    let mut high_slots = match ship_type_id {
        CARACAL => FittedHighSlots::Caracal(Default::default()),
        _ => FittedHighSlots::Kestrel(Default::default()),
    };
    let slots: &mut [_] = match &mut high_slots {
        FittedHighSlots::Caracal(slots) => slots,
        FittedHighSlots::Kestrel(slots) => slots,
    };
    let mut hull = modifiers::HullSkills::default();
    for (resolved, id) in modules.into_iter().zip(module_ids) {
        if resolved.slot != Slot::High {
            continue;
        }
        let slot = resolved
            .slot_index
            .and_then(|index| slots.get_mut(index as usize))
            .ok_or_else(|| engine_error("fit.modules", "Missing fitted high slot"))?;
        let magazine = if let Some(charge_type_id) = resolved.charge_type_id {
            let mut module = sol
                .get_module(&id)
                .map_err(|error| engine_error("fit.modules", error))?;
            let charges = module
                .get_charge_count()
                .ok_or_else(|| engine_error("fit.modules", "Missing fitted magazine capacity"))?;
            let magazine = module
                .get_pyfa_missile_magazine()
                .ok_or_else(|| engine_error("fit.modules", "Missing fitted missile shot count"))?;
            Some(FittedMagazine {
                charge_type_id,
                magazine_charges: charges.into_u32(),
                magazine_shots: magazine.cycles,
                modified_attributes: if include_modifiers {
                    let charge = module
                        .get_charge()
                        .ok_or_else(|| engine_error("fit.modules", "Missing fitted charge"))?
                        .get_item_id();
                    Some(modifiers::read(sol, charge, &mut hull)?)
                } else {
                    None
                },
            })
        } else {
            None
        };
        *slot = Some(FittedLauncher {
            type_id: resolved.type_id,
            state: resolved.state,
            magazine,
            modified_attributes: include_modifiers
                .then(|| modifiers::read(sol, id, &mut hull))
                .transpose()?,
        });
    }
    Ok(FittedAmmunitionEvaluation { high_slots })
}
