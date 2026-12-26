use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::catalog::{Identity, Item};
use crate::{
    Catalog, Fit, ImplantSource, Module, ModuleState, Pilot, Scenario, Slot, SpoolKind, TypeId,
};

const KESTREL: TypeId = 602;
const KESTREL_MODULES: [TypeId; 7] = [377, 399, 439, 499, 1195, 2046, 12274];
const STANDARD_LIGHT_MISSILE_GROUP: u16 = 384;
const MISSILE_LAUNCHER_OPERATION: TypeId = 3319;
const LIGHT_MISSILES: TypeId = 3321;
const CALDARI_FRIGATE: TypeId = 3330;
const POWER_GRID_MANAGEMENT: TypeId = 3413;
const CPU_MANAGEMENT: TypeId = 3426;
const ENERGY_GRID_UPGRADES: TypeId = 3424;
const SHIELD_UPGRADES: TypeId = 3425;
const WEAPON_UPGRADES: TypeId = 3318;
const ADVANCED_WEAPON_UPGRADES: TypeId = 11207;
const DRONES: TypeId = 3436;
const WARHEAD_UPGRADES: TypeId = 20315;
const RAPID_LAUNCH: TypeId = 21071;

pub(crate) fn catalog_items(
    identities: &HashMap<TypeId, Identity>,
) -> impl Iterator<Item = TypeId> + '_ {
    [
        KESTREL,
        MISSILE_LAUNCHER_OPERATION,
        LIGHT_MISSILES,
        CALDARI_FRIGATE,
        POWER_GRID_MANAGEMENT,
        CPU_MANAGEMENT,
        ENERGY_GRID_UPGRADES,
        SHIELD_UPGRADES,
        WEAPON_UPGRADES,
        ADVANCED_WEAPON_UPGRADES,
        DRONES,
        WARHEAD_UPGRADES,
        RAPID_LAUNCH,
    ]
    .into_iter()
    .chain(KESTREL_MODULES)
    .chain(
        identities
            .iter()
            .filter_map(|(&id, item)| (item.group == STANDARD_LIGHT_MISSILE_GROUP).then_some(id)),
    )
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[cfg_attr(feature = "mcp-preview", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Resource {
    CpuTf,
    PowergridMw,
    Calibration,
    DroneBayM3,
    DroneBandwidthMbitPerS,
    DronesActive,
    FighterBayM3,
    FighterTubes,
    CargoM3,
    TurretHardpoints,
    LauncherHardpoints,
    LowSlots,
    MedSlots,
    HighSlots,
    RigSlots,
    SubsystemSlots,
    ServiceSlots,
    FLightSlots,
    FSupportSlots,
    FHeavySlots,
}

impl Resource {
    pub(crate) const fn issue(self) -> &'static str {
        match self {
            Self::CpuTf => "cpu_tf",
            Self::PowergridMw => "powergrid_mw",
            Self::Calibration => "calibration",
            Self::DroneBayM3 => "drone_bay_m3",
            Self::DroneBandwidthMbitPerS => "drone_bandwidth_mbit_per_s",
            Self::DronesActive => "drones_active",
            Self::FighterBayM3 => "fighter_bay_m3",
            Self::FighterTubes => "fighter_tubes",
            Self::CargoM3 => "cargo_m3",
            Self::TurretHardpoints => "turret_hardpoints",
            Self::LauncherHardpoints => "launcher_hardpoints",
            Self::LowSlots => "low_slots",
            Self::MedSlots => "med_slots",
            Self::HighSlots => "high_slots",
            Self::RigSlots => "rig_slots",
            Self::SubsystemSlots => "subsystem_slots",
            Self::ServiceSlots => "service_slots",
            Self::FLightSlots => "f_light_slots",
            Self::FSupportSlots => "f_support_slots",
            Self::FHeavySlots => "f_heavy_slots",
        }
    }
}

impl Slot {
    pub(crate) fn resource(self) -> Resource {
        match self {
            Self::High => Resource::HighSlots,
            Self::Med => Resource::MedSlots,
            Self::Low => Resource::LowSlots,
            Self::Rig => Resource::RigSlots,
            Self::Subsystem => Resource::SubsystemSlots,
            Self::Service => Resource::ServiceSlots,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "mcp-preview", derive(schemars::JsonSchema))]
pub struct ResolvedModule {
    pub type_id: TypeId,
    pub charge_type_id: Option<TypeId>,
    pub slot: Slot,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slot_index: Option<u32>,
    pub state: ModuleState,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "mcp-preview", derive(schemars::JsonSchema))]
pub struct Damage<T = f64> {
    pub em: T,
    pub thermal: T,
    pub kinetic: T,
    pub explosive: T,
    pub pure: T,
    pub total: T,
}

impl Damage {
    fn add(&mut self, [em, thermal, kinetic, explosive]: [f64; 4], factor: f64) {
        self.em += em * factor;
        self.thermal += thermal * factor;
        self.kinetic += kinetic * factor;
        self.explosive += explosive * factor;
        self.total = self.em + self.thermal + self.kinetic + self.explosive + self.pure;
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "mcp-preview", derive(schemars::JsonSchema))]
pub struct FighterSquadron {
    /// Zero-based position in the ordered fit fighter list.
    pub stack_index: usize,
    pub type_id: TypeId,
    pub quantity: u32,
    pub active: bool,
    /// Stored ability selection with defaults resolved.
    pub active_effect_ids: Vec<u32>,
    /// Abilities running in the evaluated state. Stowed squadrons have none.
    pub effective_active_effect_ids: Vec<u32>,
    pub max_velocity_m_per_s: f64,
    pub signature_radius_m: f64,
}

/// Fitted ship speed and activation cycles from the same local evaluation.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "mcp-preview", derive(schemars::JsonSchema))]
pub struct PropulsionMetrics {
    pub max_speed_m_per_s: f64,
    pub modules: Vec<PropulsionModule>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "mcp-preview", derive(schemars::JsonSchema))]
pub struct PropulsionModule {
    pub type_id: TypeId,
    pub slot_index: u32,
    pub cycle_ms: f64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "mcp-preview", derive(schemars::JsonSchema))]
pub struct SubsystemAttributes {
    pub shield_hp: f64,
    pub armor_hp: f64,
    pub capacitor_gj: f64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "mcp-preview", derive(schemars::JsonSchema))]
pub struct Evaluation {
    pub resources: BTreeMap<Resource, [f64; 2]>,
    pub modules: Vec<ResolvedModule>,
    pub missing_skills: BTreeMap<TypeId, [u8; 2]>,
    pub fitting_issues: Vec<String>,
    pub paper_dps: Damage,
    pub paper_volley_hp: Damage,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub breacher: Option<BreacherMetrics>,
    /// Reinforced local shield repair in EHP/s for qualified fits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effective_shield_repair_hp_per_s: Option<f64>,
    /// Sustained local shield repair in EHP/s for the qualified Cyclone.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effective_sustained_shield_repair_hp_per_s: Option<f64>,
    #[serde(
        default,
        flatten,
        deserialize_with = "ShieldRechargeMetrics::deserialize_optional",
        skip_serializing_if = "Option::is_none"
    )]
    pub shield_recharge: Option<Box<ShieldRechargeMetrics>>,
    /// Effective local armor repair in EHP/s for qualified fits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effective_armor_repair_hp_per_s: Option<f64>,
    /// Fitted armor fractions of EM, thermal, kinetic and explosive damage taken.
    #[cfg(feature = "refine-engine")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub armor_resonance: Option<Box<crate::Resonance>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub propulsion: Option<Box<PropulsionMetrics>>,
    /// Modified hull capacities for the qualified charged Tengu.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subsystem_attributes: Option<Box<SubsystemAttributes>>,
    /// Ordered squadron state and mobility for the qualified Thanatos comparison.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fighter_squadrons: Vec<FighterSquadron>,
    /// Effective stance and fitted attributes of a bare Confessor.
    #[cfg(feature = "refine-engine")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tactical_mode: Option<Box<TacticalModeMetrics>>,
    /// Fitted travel attributes for the qualified Helios comparison.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub travel: Option<Box<TravelMetrics>>,
    /// Fitted range and scramble strength for a qualified scrambler rack.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warp_scramblers: Vec<WarpScramblerMetrics>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "mcp-preview", derive(schemars::JsonSchema))]
pub struct ShieldRechargeMetrics {
    /// Reinforced local shield repair in raw HP/s for the qualified Cyclone.
    pub shield_repair_hp_per_s: f64,
    /// Sustained local shield repair in raw HP/s for the qualified Cyclone.
    pub sustained_shield_repair_hp_per_s: f64,
    /// Peak passive ship shield recharge in raw HP/s for the qualified Cyclone.
    pub shield_recharge_hp_per_s: f64,
    /// Peak passive ship shield recharge in EHP/s for the qualified Cyclone.
    pub shield_recharge_ehp_per_s: f64,
}

impl ShieldRechargeMetrics {
    fn deserialize_optional<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<Box<Self>>, D::Error> {
        fn present_rate<'de, D: serde::Deserializer<'de>>(
            deserializer: D,
        ) -> Result<Option<f64>, D::Error> {
            f64::deserialize(deserializer).map(Some)
        }

        // An omitted group is valid for other fits and older results.
        // A recognized field must contain a number, and all four rates travel together.
        #[derive(Default, Deserialize)]
        #[serde(default)]
        struct Rates {
            #[serde(deserialize_with = "present_rate")]
            shield_repair_hp_per_s: Option<f64>,
            #[serde(deserialize_with = "present_rate")]
            sustained_shield_repair_hp_per_s: Option<f64>,
            #[serde(deserialize_with = "present_rate")]
            shield_recharge_hp_per_s: Option<f64>,
            #[serde(deserialize_with = "present_rate")]
            shield_recharge_ehp_per_s: Option<f64>,
        }

        let rates = Rates::deserialize(deserializer)?;
        match (
            rates.shield_repair_hp_per_s,
            rates.sustained_shield_repair_hp_per_s,
            rates.shield_recharge_hp_per_s,
            rates.shield_recharge_ehp_per_s,
        ) {
            (None, None, None, None) => Ok(None),
            (
                Some(shield_repair_hp_per_s),
                Some(sustained_shield_repair_hp_per_s),
                Some(shield_recharge_hp_per_s),
                Some(shield_recharge_ehp_per_s),
            ) => Ok(Some(Box::new(Self {
                shield_repair_hp_per_s,
                sustained_shield_repair_hp_per_s,
                shield_recharge_hp_per_s,
                shield_recharge_ehp_per_s,
            }))),
            _ => Err(serde::de::Error::custom(
                "shield recovery metrics must include all four rates",
            )),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "mcp-preview", derive(schemars::JsonSchema))]
pub struct WarpScramblerMetrics {
    pub slot_index: u32,
    pub type_id: TypeId,
    pub state: ModuleState,
    pub optimal_m: f64,
    pub scramble_strength: f64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "mcp-preview", derive(schemars::JsonSchema))]
pub struct TravelMetrics {
    pub max_speed_m_per_s: f64,
    pub target_range_m: f64,
    pub scan_resolution_mm: f64,
    /// Pyfa's release limit for the fitted drone type. Omitted when there is no drone in the bay.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drone_release_limit: Option<u32>,
    /// Signed fitted dogma status. Negative values indicate warp core strength.
    pub warp_scramble_status: f64,
    pub bubble_immune: bool,
}

/// The target selection and launcher readout for a qualified Tholos.
#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "mcp-preview", derive(schemars::JsonSchema))]
pub struct BreacherMetrics {
    /// Null for the unbounded stock default.
    pub target_hp: Option<u32>,
    pub launcher_paper_dps: f64,
}

#[cfg(feature = "refine-engine")]
#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "mcp-preview", derive(schemars::JsonSchema))]
pub struct TacticalModeMetrics {
    pub mode_type_id: TypeId,
    pub signature_radius_m: f64,
    /// Fractions of incoming EM, thermal, kinetic and explosive damage taken.
    pub armor_resonance: crate::Resonance,
}

#[derive(Clone, Debug, Error, Serialize)]
#[error("{field}: {code} ({detail})")]
pub struct EvaluationError {
    pub code: &'static str,
    pub field: String,
    pub detail: String,
}

impl EvaluationError {
    pub(crate) fn new(
        code: &'static str,
        field: impl Into<String>,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            code,
            field: field.into(),
            detail: detail.into(),
        }
    }
}

/// Evaluate a typed fit using the data and mechanics of an engine.
///
/// Return an error that identifies the input field when the engine cannot evaluate a request.
pub trait EvaluationEngine {
    fn evaluate(&self, fit: &Fit, scenario: &Scenario) -> Result<Evaluation, EvaluationError>;
}

/// Native evaluator backed by a verified Pyfa game-data catalog.
pub struct Evaluator<'catalog> {
    catalog: &'catalog Catalog,
}

struct FittedModule<'catalog> {
    item: &'catalog Item,
    charge: Option<&'catalog Item>,
    group: u16,
    resolved: ResolvedModule,
}

#[derive(Default)]
struct ModuleGroup {
    fitted: u32,
    online: u32,
    active: u32,
}

struct MissileModifiers {
    damage: f64,
    cycle: f64,
}

impl<'catalog> Evaluator<'catalog> {
    pub fn new(catalog: &'catalog Catalog) -> Self {
        Self { catalog }
    }

    pub fn evaluate(&self, fit: &Fit, scenario: &Scenario) -> Result<Evaluation, EvaluationError> {
        EvaluationEngine::evaluate(self, fit, scenario)
    }
}

impl EvaluationEngine for Evaluator<'_> {
    fn evaluate(&self, fit: &Fit, scenario: &Scenario) -> Result<Evaluation, EvaluationError> {
        self.check_scenario(scenario)?;
        if let Some(field) = fit.unsupported_equipment(false) {
            return Err(EvaluationError::new(
                "unsupported_equipment",
                format!("fit.{field}"),
                "The native evaluator supports fitted modules only",
            ));
        }
        let hull = self.hull(fit.ship_type_id)?;
        let modules = fit
            .modules
            .iter()
            .enumerate()
            .map(|(index, module)| self.module(index, module))
            .collect::<Result<Vec<_>, _>>()?;
        let pilot = &scenario.pilot;
        let mut resources = self.resources(hull, pilot);
        let mut groups = HashMap::<_, ModuleGroup>::new();
        let mut required = hull.skills.clone();
        let mut ballistic_damage = Vec::new();
        let mut ballistic_cycle = Vec::new();

        for module in &modules {
            let item = module.item;
            collect_skills(&mut required, item);
            if let Some(charge) = module.charge {
                collect_skills(&mut required, charge);
            }

            resources.get_mut(&module.resolved.slot.resource()).unwrap()[0] += 1.0;
            if item.has_effect(40) {
                resources.get_mut(&Resource::LauncherHardpoints).unwrap()[0] += 1.0;
            }

            let group = groups.entry(module.group).or_default();
            group.fitted += 1;
            if module.resolved.state >= ModuleState::Active {
                group.active += 1;
            }
            if module.resolved.state < ModuleState::Online {
                continue;
            }

            group.online += 1;
            let (cpu, power) = self.fitting_cost(item, pilot);
            resources.get_mut(&Resource::CpuTf).unwrap()[0] += cpu;
            resources.get_mut(&Resource::PowergridMw).unwrap()[0] += power;
            resources.get_mut(&Resource::Calibration).unwrap()[0] += item.attr("upgradeCost");

            if item.has_effect(763) {
                ballistic_damage.push(item.attr("missileDamageMultiplierBonus"));
            }
            if item.has_effect(889) {
                ballistic_cycle.push(item.attr("speedMultiplier"));
            }
        }

        let missile = MissileModifiers {
            damage: stacking_multiplier(&mut ballistic_damage),
            cycle: stacking_multiplier(&mut ballistic_cycle),
        };
        let mut volley = Damage::default();
        let mut dps = Damage::default();
        for module in &modules {
            if let Some((damage, cycle_s)) = self.missile_damage(module, hull, scenario, &missile) {
                volley.add(damage, 1.0);
                dps.add(damage, cycle_s.recip());
            }
        }
        let fitting_issues = restrictions(&resources, &groups, &modules);
        let missing_skills = required
            .into_iter()
            .filter_map(|(id, required)| {
                let level = pilot_level(pilot, id);
                (level < required).then_some((id, [level, required]))
            })
            .collect();

        Ok(Evaluation {
            resources,
            modules: modules.into_iter().map(|module| module.resolved).collect(),
            missing_skills,
            fitting_issues,
            paper_dps: dps,
            paper_volley_hp: volley,
            breacher: None,
            fighter_squadrons: Vec::new(),
            #[cfg(feature = "refine-engine")]
            tactical_mode: None,
            travel: None,
            warp_scramblers: Vec::new(),
            effective_shield_repair_hp_per_s: None,
            effective_sustained_shield_repair_hp_per_s: None,
            shield_recharge: None,
            effective_armor_repair_hp_per_s: None,
            #[cfg(feature = "refine-engine")]
            armor_resonance: None,
            propulsion: None,
            subsystem_attributes: None,
        })
    }
}

impl<'catalog> Evaluator<'catalog> {
    fn check_scenario(&self, scenario: &Scenario) -> Result<(), EvaluationError> {
        if !scenario.projected_modules.is_empty() {
            return Err(EvaluationError::new(
                "unsupported_projection",
                "scenario.projected_modules",
                "the local evaluator supports fitted modules only",
            ));
        }
        if scenario.capacitor_trace.is_some() {
            return Err(EvaluationError::new(
                "unsupported_capacitor_trace",
                "scenario.capacitor_trace",
                "the local evaluator does not simulate capacitor events",
            ));
        }
        if scenario.pilot.default_skill_level > 5 {
            return Err(EvaluationError::new(
                "invalid_skill_level",
                "scenario.pilot.default_skill_level",
                "expected 0 through 5",
            ));
        }
        for (&id, &level) in &scenario.pilot.skill_levels {
            let field = || format!("scenario.pilot.skill_levels.{id}");
            if self
                .catalog
                .identities
                .get(&id)
                .is_none_or(|identity| identity.category != 16)
            {
                return Err(EvaluationError::new(
                    "unknown_skill",
                    field(),
                    format!("{id} is not a skill type"),
                ));
            }
            if level > 5 {
                return Err(EvaluationError::new(
                    "invalid_skill_level",
                    field(),
                    "expected 0 through 5",
                ));
            }
        }
        if !scenario
            .damage_pattern
            .iter()
            .all(|value| value.is_finite() && *value >= 0.0)
        {
            return Err(EvaluationError::new(
                "invalid_damage_pattern",
                "scenario.damage_pattern",
                "expected finite nonnegative weights",
            ));
        }
        if scenario.implant_source != ImplantSource::Fit {
            return Err(EvaluationError::new(
                "unsupported_implant_source",
                "scenario.implant_source",
                "the local evaluator needs fit-sourced implants",
            ));
        }
        if scenario.spool.kind != SpoolKind::SpoolScale
            || scenario.spool.amount != 1.0
            || scenario.spool.force
        {
            return Err(EvaluationError::new(
                "unsupported_spool",
                "scenario.spool",
                "the local evaluator supports the default spool option",
            ));
        }
        Ok(())
    }

    fn hull(&self, id: TypeId) -> Result<&'catalog Item, EvaluationError> {
        let field = "fit.ship_type_id";
        let identity = self
            .catalog
            .identities
            .get(&id)
            .ok_or_else(|| unknown_type(field, id))?;
        if identity.category != 6 {
            return Err(EvaluationError::new(
                "expected_ship",
                field,
                format!("type {id}"),
            ));
        }
        if id != KESTREL {
            return Err(EvaluationError::new(
                "unsupported_ship",
                field,
                format!("type {id}"),
            ));
        }
        Ok(&self.catalog.items[&id])
    }

    fn module(
        &self,
        index: usize,
        spec: &Module,
    ) -> Result<FittedModule<'catalog>, EvaluationError> {
        let field = |name| format!("fit.modules[{index}].{name}");
        if spec.range_m.is_some() {
            return Err(EvaluationError::new(
                "unsupported_module_range",
                field("range_m"),
                "the local evaluator does not apply projected effects",
            ));
        }
        if spec.slot_index.is_some() {
            return Err(EvaluationError::new(
                "unsupported_slot_position",
                field("slot_index"),
                "the comparison evaluator uses list order within each rack",
            ));
        }
        if spec.spool.is_some() {
            return Err(EvaluationError::new(
                "unsupported_module_spool",
                field("spool"),
                "the local evaluator does not apply module spool overrides",
            ));
        }
        if spec.mutation.is_some() {
            return Err(EvaluationError::new(
                "unsupported_mutation",
                field("mutation"),
                "the local evaluator supports unmodified module types only",
            ));
        }
        let id = spec.type_id;
        let identity = self
            .catalog
            .identities
            .get(&id)
            .ok_or_else(|| unknown_type(field("type_id"), id))?;
        if identity.category != 7 {
            return Err(EvaluationError::new(
                "expected_module",
                field("type_id"),
                format!("type {id}"),
            ));
        }
        if !KESTREL_MODULES.contains(&id) {
            return Err(EvaluationError::new(
                "unsupported_module",
                field("type_id"),
                format!("type {id}"),
            ));
        }
        let item = &self.catalog.items[&id];
        let slot = if item.has_effect(12) {
            Slot::High
        } else if item.has_effect(13) {
            Slot::Med
        } else {
            Slot::Low
        };

        let charge = spec
            .charge_type_id
            .map(|id| {
                let identity = self
                    .catalog
                    .identities
                    .get(&id)
                    .ok_or_else(|| unknown_type(field("charge_type_id"), id))?;
                let compatible_group = [
                    "chargeGroup0",
                    "chargeGroup1",
                    "chargeGroup2",
                    "chargeGroup3",
                    "chargeGroup4",
                ]
                .iter()
                .any(|name| item.attr(name) == f64::from(identity.group));
                let detail = || format!("charge {id} on module {}", spec.type_id);
                if !compatible_group || identity.category != 8 {
                    return Err(EvaluationError::new(
                        "incompatible_charge",
                        field("charge_type_id"),
                        detail(),
                    ));
                }
                let charge = self.catalog.items.get(&id).ok_or_else(|| {
                    EvaluationError::new("unsupported_charge", field("charge_type_id"), detail())
                })?;
                let charge_size = item.attr("chargeSize");
                if charge.attr("volume") > item.attr("capacity")
                    || (charge_size > 0.0 && charge_size != charge.attr("chargeSize"))
                {
                    return Err(EvaluationError::new(
                        "incompatible_charge",
                        field("charge_type_id"),
                        detail(),
                    ));
                }
                Ok(charge)
            })
            .transpose()?;

        let active = (item.has_effect(4) || item.has_effect(101) || item.has_effect(6731))
            && item.attr("activationBlocked") <= 0.0;
        let overheatable = item.has_effect(3001) || item.has_effect(3175) || item.has_effect(3201);
        let state = spec.state.unwrap_or(if active {
            ModuleState::Active
        } else {
            ModuleState::Online
        });
        if (state >= ModuleState::Active && !active)
            || (state == ModuleState::Overheated && !overheatable)
        {
            return Err(EvaluationError::new(
                "invalid_module_state",
                field("state"),
                format!("{state:?} for module {id}"),
            ));
        }

        Ok(FittedModule {
            item,
            charge,
            group: identity.group,
            resolved: ResolvedModule {
                type_id: id,
                charge_type_id: spec.charge_type_id,
                slot,
                slot_index: None,
                state,
            },
        })
    }

    fn resources(&self, hull: &Item, pilot: &Pilot) -> BTreeMap<Resource, [f64; 2]> {
        use Resource::*;
        let capacities = [
            (
                CpuTf,
                hull.attr("cpuOutput")
                    * self.skill_factor(pilot, CPU_MANAGEMENT, "cpuOutputBonus2"),
            ),
            (
                PowergridMw,
                hull.attr("powerOutput")
                    * self.skill_factor(
                        pilot,
                        POWER_GRID_MANAGEMENT,
                        "powerEngineeringOutputBonus",
                    ),
            ),
            (Calibration, hull.attr("upgradeCapacity")),
            (DroneBayM3, hull.attr("droneCapacity")),
            (DroneBandwidthMbitPerS, hull.attr("droneBandwidth")),
            (
                DronesActive,
                hull.attr("maxActiveDrones")
                    + self.skill_value(pilot, DRONES, "maxActiveDroneBonus"),
            ),
            (FighterBayM3, hull.attr("fighterCapacity")),
            (FighterTubes, hull.attr("fighterTubes")),
            (CargoM3, hull.attr("capacity")),
            (TurretHardpoints, hull.attr("turretSlotsLeft")),
            (LauncherHardpoints, hull.attr("launcherSlotsLeft")),
            (LowSlots, hull.attr("lowSlots")),
            (MedSlots, hull.attr("medSlots")),
            (HighSlots, hull.attr("hiSlots")),
            (RigSlots, hull.attr("rigSlots")),
            (SubsystemSlots, hull.attr("maxSubSystems")),
            (FLightSlots, hull.attr("fighterLightSlots")),
            (FSupportSlots, hull.attr("fighterSupportSlots")),
            (FHeavySlots, hull.attr("fighterHeavySlots")),
        ];
        capacities
            .into_iter()
            .map(|(resource, available)| (resource, [0.0, available]))
            .collect()
    }

    fn skill_value(&self, pilot: &Pilot, id: TypeId, attribute: &str) -> f64 {
        self.catalog.items[&id].attr(attribute) * f64::from(pilot_level(pilot, id))
    }

    fn skill_factor(&self, pilot: &Pilot, id: TypeId, attribute: &str) -> f64 {
        percent_factor(self.skill_value(pilot, id, attribute))
    }

    fn fitting_cost(&self, item: &Item, pilot: &Pilot) -> (f64, f64) {
        let mut cpu = item.attr("cpu");
        let mut power = item.attr("power");
        if item.skills.contains_key(&MISSILE_LAUNCHER_OPERATION) {
            cpu *= self.skill_factor(pilot, WEAPON_UPGRADES, "cpuNeedBonus");
            power *= self.skill_factor(pilot, ADVANCED_WEAPON_UPGRADES, "powerNeedBonus");
        }
        if item.skills.contains_key(&ENERGY_GRID_UPGRADES) {
            cpu *= self.skill_factor(pilot, ENERGY_GRID_UPGRADES, "cpuNeedBonus");
        }
        if item.skills.contains_key(&SHIELD_UPGRADES) {
            power *= self.skill_factor(pilot, SHIELD_UPGRADES, "powerNeedBonus");
        }
        (cpu, power)
    }

    fn missile_damage(
        &self,
        module: &FittedModule<'_>,
        hull: &Item,
        scenario: &Scenario,
        modifiers: &MissileModifiers,
    ) -> Option<([f64; 4], f64)> {
        let charge = module.charge?;
        let item = module.item;
        if module.resolved.state < ModuleState::Active || !item.has_effect(101) {
            return None;
        }
        let pilot = &scenario.pilot;

        let mut damage_factor = 1.0;
        if charge.skills.contains_key(&MISSILE_LAUNCHER_OPERATION) {
            damage_factor *= modifiers.damage
                * self.skill_factor(pilot, WARHEAD_UPGRADES, "damageMultiplierBonus");
        }
        if charge.skills.contains_key(&LIGHT_MISSILES) {
            damage_factor *= self.skill_factor(pilot, LIGHT_MISSILES, "damageMultiplierBonus");
        }
        let hull_factor = percent_factor(
            hull.attr("shipBonusCF2") * f64::from(pilot_level(pilot, CALDARI_FRIGATE)),
        );
        let damage = [
            (5243, "emDamage"),
            (5240, "thermalDamage"),
            (5237, "kineticDamage"),
            (5234, "explosiveDamage"),
        ]
        .map(|(effect, attr)| {
            let applies = charge.skills.contains_key(&LIGHT_MISSILES) && hull.has_effect(effect);
            charge.attr(attr) * damage_factor * if applies { hull_factor } else { 1.0 }
        });

        let mut cycle_ms = item.attr("speed");
        if item.skills.contains_key(&MISSILE_LAUNCHER_OPERATION) {
            cycle_ms *= modifiers.cycle
                * self.skill_factor(pilot, MISSILE_LAUNCHER_OPERATION, "rofBonus")
                * self.skill_factor(pilot, RAPID_LAUNCH, "rofBonus");
        }
        if module.resolved.state == ModuleState::Overheated {
            cycle_ms *= percent_factor(item.attr("overloadRofBonus"));
        }
        if scenario.factor_reload {
            // Effect 101 sets a 10-second missile reload. Eos removes floating
            // representation error before converting magazine capacity to int.
            let magazine = item.attr("capacity") / charge.attr("volume");
            let charges = pyfa_charge_count(magazine);
            let shots = (charges / item.attr("chargeRate")).floor();
            if shots > 0.0 {
                cycle_ms += 10_000.0 / shots;
            }
        }
        Some((damage, cycle_ms / 1000.0))
    }
}

// Pyfa's floatUnerr followed by integer truncation for positive quantities.
pub(crate) fn pyfa_charge_count(magazine: f64) -> f64 {
    let precision = 10_f64.powf(7.0 - magazine.log10().ceil());
    ((magazine * precision).round_ties_even() / precision).floor()
}

pub(crate) fn unknown_type(field: impl Into<String>, id: TypeId) -> EvaluationError {
    EvaluationError::new(
        "unknown_type_id",
        field,
        format!("Type {id} is absent from the pinned game database."),
    )
}

fn pilot_level(pilot: &Pilot, id: TypeId) -> u8 {
    pilot
        .skill_levels
        .get(&id)
        .copied()
        .unwrap_or(pilot.default_skill_level)
}

fn collect_skills(required: &mut BTreeMap<TypeId, u8>, item: &Item) {
    for (&id, &level) in &item.skills {
        let known = required.entry(id).or_default();
        *known = (*known).max(level);
    }
}

fn percent_factor(percent: f64) -> f64 {
    1.0 + percent / 100.0
}

pub(crate) fn stacking_multiplier(multipliers: &mut [f64]) -> f64 {
    multipliers.sort_unstable_by(f64::total_cmp);
    let split = multipliers.partition_point(|&factor| factor < 1.0);
    let (decreases, increases) = multipliers.split_at(split);
    decreases
        .iter()
        .copied()
        .enumerate()
        .chain(increases.iter().rev().copied().enumerate())
        .map(|(index, factor)| 1.0 + (factor - 1.0) * (-(index as f64).powi(2) / 7.1289).exp())
        .product()
}

fn restrictions(
    resources: &BTreeMap<Resource, [f64; 2]>,
    groups: &HashMap<u16, ModuleGroup>,
    modules: &[FittedModule<'_>],
) -> Vec<String> {
    let mut issues: Vec<_> = resources
        .iter()
        .filter(|(_, [used, available])| *used > *available + 1e-8)
        .map(|(resource, _)| resource.issue().to_owned())
        .collect();
    let over = |resource: Resource| resources[&resource][0] > resources[&resource][1];
    for (index, module) in modules.iter().enumerate() {
        let group = &groups[&module.group];
        let exceeds = |attr: &str, count: u32| {
            let limit = module.item.attr(attr);
            limit > 0.0 && f64::from(count) > limit
        };
        if over(module.resolved.slot.resource())
            || (module.item.has_effect(40) && over(Resource::LauncherHardpoints))
            || exceeds("maxGroupFitted", group.fitted)
        {
            issues.push(format!("module:{index}:fitting_restriction"));
        }
        if module.resolved.state >= ModuleState::Online
            && (exceeds("maxGroupOnline", group.online) || exceeds("maxGroupActive", group.active))
        {
            issues.push(format!("module:{index}:state_restriction"));
        }
    }
    issues
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn shield_recharge_rates_round_trip_and_reject_incomplete_or_malformed_groups() {
        let old = json!({
            "resources": {},
            "modules": [],
            "missing_skills": {},
            "fitting_issues": [],
            "paper_dps": Damage::<f64>::default(),
            "paper_volley_hp": Damage::<f64>::default(),
            "effective_shield_repair_hp_per_s": 100.0,
            "effective_sustained_shield_repair_hp_per_s": 50.0
        });
        let old_metrics: Evaluation = serde_json::from_value(old.clone()).unwrap();
        assert!(old_metrics.shield_recharge.is_none());
        assert_eq!(serde_json::to_value(old_metrics).unwrap(), old);

        let mut complete = old;
        complete["shield_repair_hp_per_s"] = json!(80.0);
        complete["sustained_shield_repair_hp_per_s"] = json!(40.0);
        complete["shield_recharge_hp_per_s"] = json!(10.0);
        complete["shield_recharge_ehp_per_s"] = json!(12.5);
        let complete_metrics: Evaluation = serde_json::from_value(complete.clone()).unwrap();
        assert_eq!(
            complete_metrics
                .shield_recharge
                .as_ref()
                .unwrap()
                .shield_recharge_ehp_per_s,
            12.5
        );
        assert_eq!(serde_json::to_value(complete_metrics).unwrap(), complete);

        let mut partial = complete.clone();
        partial
            .as_object_mut()
            .unwrap()
            .remove("shield_recharge_hp_per_s");
        assert!(serde_json::from_value::<Evaluation>(partial).is_err());
        for value in [Value::Null, json!("10.0")] {
            let mut malformed = complete.clone();
            malformed["shield_recharge_hp_per_s"] = value;
            assert!(serde_json::from_value::<Evaluation>(malformed).is_err());
        }
    }
}
