use refine_core::{
    AddMode, Count, Fit as RefineFit, ItemCommon, ModuleRack, ModuleState as RefineState, PValue,
    SecZone, SecZoneCorruption, SkillLevel, UnitInterval,
    stats::{
        StatCapDeltaSrcKinds, StatCapSim, StatCapSimPyfaError, StatCapSimTraceRequest,
        err::StatFitShipError,
    },
};
use serde::Serialize;

#[cfg(feature = "mcp-preview")]
use crate::Module;
use crate::{
    CapacitorTrace, EvaluationError, Fit, ModuleState, Scenario, Spool, SpoolKind, TypeId,
    refine_data,
};

// Qualified repairers and disintegrators have one spoolable effect. Never
// select an arbitrary effect when a future hull or module supplies several.
#[cfg(feature = "mcp-preview")]
pub(crate) fn single_spool_effect(
    info: refine_core::ItemSpoolInfo,
) -> Option<refine_core::SpoolCycleInfo> {
    let [cycles] = info.cycles.as_slice() else {
        return None;
    };
    Some(*cycles)
}

pub(crate) const WARP_CORE_STABILIZER: TypeId = 10998;
pub(crate) const RAILGUN: TypeId = 10678;
pub(crate) const RAILGUN_CHARGE: TypeId = 215;
pub(crate) const MERLIN: TypeId = 603;
pub(crate) const CONTROLLED_BURSTS: TypeId = 3316;
pub(crate) const VEDMAK: TypeId = 47270;
pub(crate) const DISINTEGRATOR: TypeId = 47273;
pub(crate) const PLASMA: TypeId = 47886;
pub(crate) const DISINTEGRATOR_MAX_CYCLES: u32 = 31;
pub(crate) const DISINTEGRATOR_SKILLS: &[TypeId] = &[
    3300,
    3310,
    3315,
    CONTROLLED_BURSTS,
    3318,
    11207,
    47868,
    47870,
    47871,
];
pub(crate) const RAVEN: TypeId = 638;
pub(crate) const BOMB_LAUNCHER: TypeId = 27914;
pub(crate) const VOID_BOMB: TypeId = 27924;
pub(crate) const TRANSFER: TypeId = 529;
pub(crate) const NEUTRALIZER: TypeId = 533;
pub(crate) const NOSFERATU: TypeId = 13001;

pub(crate) fn has_vedmak_disintegrator(fit: &Fit) -> bool {
    fit.ship_type_id == VEDMAK
        && fit
            .modules
            .iter()
            .any(|module| module.type_id == DISINTEGRATOR)
}

#[derive(Clone, Copy)]
pub(crate) enum CapacitorSchedule {
    WarpCoreStabilizer,
    Railgun,
    Simultaneous,
    Disintegrator,
    VoidBomb,
    LocalNosferatu,
    ProjectedNosferatu,
}

impl CapacitorSchedule {
    pub(crate) fn for_evaluation(fit: &Fit, catalog_profile: bool) -> Option<Self> {
        Self::for_fit(fit).filter(|schedule| {
            !catalog_profile || matches!(schedule, Self::LocalNosferatu | Self::ProjectedNosferatu)
        })
    }

    pub(crate) fn for_fit(fit: &Fit) -> Option<Self> {
        match fit.ship_type_id {
            MERLIN => Some(Self::Railgun),
            VEDMAK => Some(Self::Disintegrator),
            RAVEN => Some(Self::VoidBomb),
            refine_data::KESTREL
                if fit.modules.is_empty() && fit.unsupported_equipment(false).is_none() =>
            {
                Some(Self::ProjectedNosferatu)
            }
            refine_data::KESTREL
                if fit.modules.iter().any(|module| module.type_id == NOSFERATU) =>
            {
                Some(Self::LocalNosferatu)
            }
            refine_data::KESTREL if fit.modules.len() == 1 && fit.modules[0].type_id == 399 => {
                Some(Self::Simultaneous)
            }
            refine_data::KESTREL
                if fit
                    .modules
                    .iter()
                    .any(|module| module.type_id == WARP_CORE_STABILIZER) =>
            {
                Some(Self::WarpCoreStabilizer)
            }
            _ => None,
        }
    }

    fn equipment(self) -> Option<(TypeId, Option<TypeId>, ModuleRack)> {
        match self {
            Self::WarpCoreStabilizer => Some((WARP_CORE_STABILIZER, None, ModuleRack::Low)),
            Self::Railgun => Some((RAILGUN, Some(RAILGUN_CHARGE), ModuleRack::High)),
            Self::Simultaneous => Some((399, None, ModuleRack::Mid)),
            Self::Disintegrator => Some((DISINTEGRATOR, Some(PLASMA), ModuleRack::High)),
            Self::LocalNosferatu => Some((NOSFERATU, None, ModuleRack::High)),
            Self::VoidBomb | Self::ProjectedNosferatu => None,
        }
    }

    #[cfg(feature = "mcp-preview")]
    pub(crate) fn examples() -> [(&'static str, Fit); 7] {
        [
            (
                "Kestrel with Warp Core Stabilizer I",
                refine_data::KESTREL,
                Self::WarpCoreStabilizer,
            ),
            (
                "Merlin with 125mm Railgun I and Iron Charge S",
                MERLIN,
                Self::Railgun,
            ),
            (
                "Kestrel with Small Shield Booster I",
                refine_data::KESTREL,
                Self::Simultaneous,
            ),
            (
                "Vedmak with Heavy Entropic Disintegrator I and Tetryon Exotic Plasma M",
                VEDMAK,
                Self::Disintegrator,
            ),
            ("Raven with no fitted modules", RAVEN, Self::VoidBomb),
            (
                "Kestrel with Small Energy Nosferatu II",
                refine_data::KESTREL,
                Self::LocalNosferatu,
            ),
            (
                "Bare Kestrel for incoming Nosferatu",
                refine_data::KESTREL,
                Self::ProjectedNosferatu,
            ),
        ]
        .map(|(title, hull, schedule)| {
            let modules = schedule
                .equipment()
                .into_iter()
                .map(|(type_id, charge_type_id, _)| Module {
                    type_id,
                    charge_type_id,
                    slot_index: None,
                    state: Some(ModuleState::Active),
                    range_m: None,
                    spool: None,
                    mutation: None,
                })
                .collect();
            (title, Fit::from_modules(hull, modules))
        })
    }

    pub(crate) fn check_fit(self, fit: &Fit) -> Result<(), EvaluationError> {
        let reject =
            |field, detail| EvaluationError::new("unsupported_capacitor_scope", field, detail);
        if fit.unsupported_equipment(false).is_some() {
            return Err(reject(
                "fit",
                "Use only the fitted equipment shown for this capacitor schedule.",
            ));
        }
        self.check_module_layout(fit)
    }

    pub(crate) fn check_module_layout(self, fit: &Fit) -> Result<(), EvaluationError> {
        let reject =
            |field, detail| EvaluationError::new("unsupported_capacitor_scope", field, detail);
        let Some((type_id, charge_type_id, _)) = self.equipment() else {
            return if fit.modules.is_empty() {
                Ok(())
            } else {
                Err(reject(
                    "fit.modules",
                    match self {
                        Self::VoidBomb => {
                            "The qualified Raven has no fitted modules. Supply the Void Bomb as a projection."
                        }
                        _ => "Use a bare Kestrel for incoming Nosferatu.",
                    },
                ))
            };
        };
        let [module] = fit.modules.as_slice() else {
            return Err(reject(
                "fit.modules",
                "This capacitor schedule uses one module.",
            ));
        };
        if module.type_id != type_id {
            return Err(reject(
                "fit.modules[0].type_id",
                match self {
                    Self::WarpCoreStabilizer => "Use Warp Core Stabilizer I (10998).",
                    Self::Railgun => "Use 125mm Railgun I (10678).",
                    Self::Simultaneous => "Use Small Shield Booster I (399).",
                    Self::Disintegrator => "Use Heavy Entropic Disintegrator I (47273).",
                    Self::LocalNosferatu => "Use Small Energy Nosferatu II (13001).",
                    Self::VoidBomb | Self::ProjectedNosferatu => unreachable!("no fitted module"),
                },
            ));
        }
        if module.charge_type_id != charge_type_id {
            return Err(reject(
                "fit.modules[0].charge_type_id",
                match self {
                    Self::WarpCoreStabilizer => "The warp core stabilizer does not load a charge.",
                    Self::Railgun => "Load Iron Charge S (215).",
                    Self::Simultaneous => "The small shield booster does not load a charge.",
                    Self::Disintegrator => "Load Tetryon Exotic Plasma M (47886).",
                    Self::LocalNosferatu => "The Nosferatu does not load a charge.",
                    Self::VoidBomb | Self::ProjectedNosferatu => unreachable!("no fitted module"),
                },
            ));
        }
        if !matches!(module.state, None | Some(ModuleState::Active)) {
            return Err(reject("fit.modules[0].state", "Set the module to active."));
        }
        if module.slot_index.is_some_and(|slot| slot != 0) {
            return Err(reject(
                "fit.modules[0].slot_index",
                "Use the first slot in the module's rack.",
            ));
        }
        for (set, field) in [
            (module.range_m.is_some(), "fit.modules[0].range_m"),
            (module.mutation.is_some(), "fit.modules[0].mutation"),
        ] {
            if set {
                return Err(reject(
                    field,
                    "Omit this field for this capacitor schedule.",
                ));
            }
        }
        if module.spool.is_some_and(|spool| {
            !matches!(self, Self::Disintegrator)
                || spool.kind != SpoolKind::Cycles
                || !(0.0..=f64::from(DISINTEGRATOR_MAX_CYCLES)).contains(&spool.amount)
                || spool.amount.fract() != 0.0
                || spool.force
        }) {
            return Err(reject(
                "fit.modules[0].spool",
                "Omit module spool or use an unforced disintegrator override of 0 through 31 whole cycles.",
            ));
        }
        Ok(())
    }

    pub(crate) fn add_module<'a>(
        self,
        fit: &'a mut RefineFit<'_>,
        spool: Option<Spool>,
    ) -> Result<Option<refine_core::Module<'a>>, EvaluationError> {
        let Some((type_id, charge, rack)) = self.equipment() else {
            return Ok(None);
        };
        let mut module = fit
            .add_module(
                rack,
                AddMode::Append,
                refine_data::item_id(type_id),
                RefineState::Active,
            )
            .map_err(|error| {
                EvaluationError::new("refine_engine_error", "fit.modules[0]", error.to_string())
            })?;
        if let Some(charge) = charge {
            module.set_charge_type_id(refine_data::item_id(charge));
        }
        if let Some(spool) = spool {
            module.set_spool_override(Some(native_spool(spool)));
        }
        Ok(Some(module))
    }

    pub(crate) fn evaluate(
        self,
        source: &crate::refine_data::FittingSource,
        fit: &Fit,
        scenario: &Scenario,
        trace: Option<CapacitorTrace>,
    ) -> Result<CapacitorEvaluation, EvaluationError> {
        self.check_fit(fit)?;
        if scenario.factor_reload && !matches!(self, Self::Railgun) {
            return Err(EvaluationError::new(
                "unsupported_capacitor_scope",
                "metrics.factor_reload",
                "Set factor_reload to false outside the qualified Merlin railgun schedule.",
            ));
        }
        if !matches!(scenario.pilot.default_skill_level, 0 | 5)
            || !scenario.pilot.skill_levels.is_empty()
            || !matches!(self, Self::Railgun) && scenario.pilot.default_skill_level != 5
        {
            return Err(EvaluationError::new(
                "unsupported_capacitor_pilot",
                "pilots",
                match self {
                    Self::Railgun => "Use All 0 or All 5 for the railgun.",
                    _ => "Use All 5 for this capacitor schedule.",
                },
            ));
        }
        if scenario.capacitor_trace.is_some()
            || scenario.system_security != crate::SystemSecurity::Hisec
            || scenario.implant_source != crate::ImplantSource::Fit
            || scenario.damage_pattern != [25.0; 4]
        {
            return Err(EvaluationError::new(
                "unsupported_capacitor_scope",
                "scenario",
                "Use the effective capacitor settings from describe_environment.",
            ));
        }
        if !is_default_spool(scenario.spool)
            && !(matches!(self, Self::Disintegrator) && is_vedmak_fit_spool(scenario.spool))
        {
            return Err(EvaluationError::new(
                "unsupported_capacitor_scope",
                "metrics.spool",
                "Use the default spool or an unforced Vedmak fit-wide setting of spool_scale 0, 0.5 or 1, or cycles 2.",
            ));
        }
        if matches!(self, Self::Disintegrator) && trace.is_some_and(|trace| trace.through_s > 120.0)
        {
            return Err(EvaluationError::new(
                "resource_limit",
                "metrics.trace.through_s",
                "The Vedmak trace is qualified through 120 seconds.",
            ));
        }
        let nos_range = scenario
            .projected_modules
            .first()
            .and_then(|module| module.range_m);
        let nos_projection = [(
            NOSFERATU,
            None,
            if nos_range == Some(7_500.0) {
                7_500.0
            } else {
                5_000.0
            },
        )];
        let projections: &[(TypeId, Option<TypeId>, f64)] = match self {
            Self::Simultaneous => &[(NEUTRALIZER, None, 0.0), (TRANSFER, None, 0.0)],
            Self::VoidBomb => &[(BOMB_LAUNCHER, Some(VOID_BOMB), 30_000.0)],
            Self::ProjectedNosferatu if !scenario.projected_modules.is_empty() => &nos_projection,
            _ => &[],
        };
        if scenario.projected_modules.len() != projections.len() {
            return Err(EvaluationError::new(
                "unsupported_capacitor_scope",
                "metrics.projected_modules",
                match self {
                    Self::Simultaneous => {
                        "Use Small Energy Neutralizer I (533) followed by Small Remote Capacitor Transmitter I (529), each at 0 m."
                    }
                    Self::VoidBomb => {
                        "Use Bomb Launcher I (27914) with Void Bomb (27924) at 30000 m."
                    }
                    Self::ProjectedNosferatu => {
                        "Use at most one Small Energy Nosferatu II (13001) at 5000 or 7500 m."
                    }
                    _ => "Omit projected_modules for this capacitor schedule.",
                },
            ));
        }
        for (index, (input, &(type_id, charge, range))) in scenario
            .projected_modules
            .iter()
            .zip(projections)
            .enumerate()
        {
            if let Some((field, detail)) = [
                (
                    input.type_id != type_id,
                    "type_id",
                    "Use the projected module for this position from the qualified schedule.",
                ),
                (
                    input.charge_type_id != charge,
                    "charge_type_id",
                    "Use the charge shown for this projected module.",
                ),
                (
                    input.range_m != Some(range),
                    "range_m",
                    "Use the stated projected distance for this schedule.",
                ),
                (
                    !matches!(input.state, None | Some(ModuleState::Active))
                        && !(matches!(self, Self::ProjectedNosferatu)
                            && input.state == Some(ModuleState::Online)),
                    "state",
                    if matches!(self, Self::ProjectedNosferatu) {
                        "Use active, or online for a disabled Nosferatu projection."
                    } else {
                        "Set the projected module to active."
                    },
                ),
                (
                    input.slot_index.is_some(),
                    "slot_index",
                    "Omit slot_index for projected modules.",
                ),
                (
                    input.spool.is_some(),
                    "spool",
                    "Omit spool for projected modules.",
                ),
                (
                    input.mutation.is_some(),
                    "mutation",
                    "Omit mutation for projected modules.",
                ),
            ]
            .into_iter()
            .find_map(|(invalid, field, detail)| invalid.then_some((field, detail)))
            {
                return Err(EvaluationError::new(
                    "unsupported_capacitor_scope",
                    format!("metrics.projected_modules[{index}].{field}"),
                    detail,
                ));
            }
        }
        let mut sol = source.compatible();
        sol.set_sec_zone(SecZone::HiSec(SecZoneCorruption::None));
        sol.set_default_spool(native_spool(scenario.spool));
        let mut calculation = sol.add_fit();
        let ship = calculation
            .set_ship(refine_data::item_id(fit.ship_type_id), None, None)
            .get_item_id();
        let level = SkillLevel::from_i32_checked(i32::from(scenario.pilot.default_skill_level))
            .expect("qualified pilot level");
        let extra_skills: &[TypeId] = match self {
            Self::Railgun | Self::Disintegrator => &[3300, 3310, CONTROLLED_BURSTS],
            _ => &[],
        };
        for skill in refine_data::CAPACITOR_SKILLS
            .iter()
            .chain(extra_skills)
            .copied()
        {
            calculation
                .add_skill(refine_data::item_id(skill), level)
                .map_err(|error| {
                    EvaluationError::new("refine_engine_error", "scenario.pilot", error.to_string())
                })?;
        }
        let mut nosferatu = None;
        if let Some(mut module) = self.add_module(
            &mut calculation,
            fit.modules.first().and_then(|module| module.spool),
        )? && matches!(self, Self::LocalNosferatu)
        {
            let error = |detail: String| {
                EvaluationError::new("refine_engine_error", "fit.modules[0]", detail)
            };
            nosferatu = Some(NosferatuCapacitor::Local {
                capacitor_need_gj: module
                    .get_pyfa_capacitor_need()
                    .map_err(|err| error(err.to_string()))?
                    .into_f64(),
                transfer_gj: module
                    .get_attr(&refine_data::aid(90))
                    .map_err(|err| error(err.to_string()))?
                    .modified
                    .into_f64(),
            });
        }
        let fit_id = calculation.get_fit_id();
        for (index, &(type_id, charge, range)) in projections.iter().enumerate() {
            let error = |detail: String| {
                EvaluationError::new(
                    "refine_engine_error",
                    format!("metrics.projected_modules[{index}]"),
                    detail,
                )
            };
            let mut origin = sol.add_fit();
            origin.set_ship(refine_data::item_id(refine_data::KESTREL), None, None);
            let mut module = origin
                .add_module(
                    ModuleRack::High,
                    AddMode::Append,
                    refine_data::item_id(type_id),
                    RefineState::Active,
                )
                .map_err(|err| error(err.to_string()))?;
            if let Some(charge) = charge {
                module.set_charge_type_id(refine_data::item_id(charge));
            }
            if matches!(self, Self::ProjectedNosferatu)
                && scenario.projected_modules[index].state == Some(ModuleState::Online)
            {
                continue;
            }
            let mut projection = module
                .add_proj(&ship)
                .map_err(|err| error(err.to_string()))?;
            projection
                .set_range(PValue::from_f64_checked(range).expect("qualified projected range"));
        }
        let mut calculation = sol.get_fit(&fit_id).expect("retained capacitor fit");
        if matches!(self, Self::ProjectedNosferatu) {
            let balance = calculation
                .stats()
                .get_stat_cap_delta(
                    StatCapDeltaSrcKinds::new(false)
                        .with_incoming_neuts(true)
                        .with_pyfa_incoming_nosferatu(true),
                    Default::default(),
                    &[],
                )
                .map_err(|err| {
                    EvaluationError::new("capacitor_simulation", "capacitor", err.to_string())
                })?;
            nosferatu = Some(NosferatuCapacitor::Projected {
                drain_gj_per_s: (-balance.into_f64()).max(0.0),
            });
        }
        let mut result = measure(&mut calculation, scenario.factor_reload, trace)?;
        result.nosferatu = nosferatu;
        Ok(result)
    }
}

pub(crate) fn is_default_spool(spool: Spool) -> bool {
    spool.kind == SpoolKind::SpoolScale && spool.amount == 1.0 && !spool.force
}

pub(crate) fn is_vedmak_fit_spool(spool: Spool) -> bool {
    !spool.force
        && matches!(
            (spool.kind, spool.amount),
            (SpoolKind::SpoolScale, 0.0 | 0.5 | 1.0) | (SpoolKind::Cycles, 2.0)
        )
}

pub(crate) fn native_spool(spool: Spool) -> refine_core::Spool {
    match spool.kind {
        SpoolKind::SpoolScale => refine_core::Spool::SpoolScale(
            UnitInterval::from_f64_checked(spool.amount).expect("qualified spool scale"),
        ),
        SpoolKind::Cycles => refine_core::Spool::Cycles(Count::from_u32(spool.amount as u32)),
        _ => unreachable!("qualified spool selection"),
    }
}

/// Pyfa-compatible capacitor simulation from a full capacitor.
#[derive(Clone, Debug, Serialize)]
#[cfg_attr(feature = "mcp-preview", derive(schemars::JsonSchema))]
pub struct CapacitorEvaluation {
    pub outcome: CapacitorOutcome,
    /// Post-activation points in seconds and GJ, through the inclusive cutoff.
    pub events: Option<Vec<(f64, f64)>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nosferatu: Option<NosferatuCapacitor>,
}

#[derive(Clone, Debug, Serialize)]
#[cfg_attr(feature = "mcp-preview", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NosferatuCapacitor {
    Local {
        capacitor_need_gj: f64,
        transfer_gj: f64,
    },
    Projected {
        drain_gj_per_s: f64,
    },
}

impl CapacitorEvaluation {
    /// Maximum inclusive event cutoff for the qualified schedule.
    pub const MAX_TRACE_SECONDS: f64 = 600.0;
    /// Maximum event points returned in one trace.
    pub const MAX_TRACE_POINTS: usize = 1024;
}

#[derive(Clone, Debug, Serialize)]
#[cfg_attr(feature = "mcp-preview", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CapacitorOutcome {
    Stable { equilibrium_fraction: f64 },
    Depletes { duration_s: f64 },
}

pub(crate) fn check_scope(
    fit: &Fit,
    scenario: &Scenario,
    local: bool,
) -> Result<(), EvaluationError> {
    check_scope_with_cap_recharger(fit, scenario, local, false)
}

pub(crate) fn check_scope_with_cap_recharger(
    fit: &Fit,
    scenario: &Scenario,
    local: bool,
    allow_offline_cap_recharger: bool,
) -> Result<(), EvaluationError> {
    let modules_match = check_kestrel_module_states(fit, true, allow_offline_cap_recharger)?;
    if !local
        || fit.ship_type_id != 602
        || !modules_match
        || fit.mode_type_id.is_some()
        || !fit.cargo.is_empty()
        || !fit.drones.is_empty()
        || !fit.fighters.is_empty()
        || !fit.implants.is_empty()
        || !fit.boosters.is_empty()
        || !matches!(scenario.pilot.default_skill_level, 0 | 5)
        || !scenario.pilot.skill_levels.is_empty()
        || scenario.factor_reload
        || !scenario.projected_modules.is_empty()
        || scenario.capacitor_trace.is_some()
        || scenario.system_security != crate::SystemSecurity::Hisec
        || scenario.implant_source != crate::ImplantSource::Fit
        || scenario.damage_pattern != [25.0; 4]
    {
        return Err(EvaluationError::new(
            "unsupported_capacitor_scope",
            "fit",
            "Use the example Kestrel fit, All 0 or All 5, and the reported capacitor settings",
        ));
    }
    Ok(())
}

#[cfg(feature = "mcp-preview")]
pub(crate) fn check_kestrel_module_layout(
    fit: &Fit,
    allow_online_propulsion_and_repair: bool,
) -> Result<bool, EvaluationError> {
    check_kestrel_module_states(fit, allow_online_propulsion_and_repair, false)
}

fn check_kestrel_module_states(
    fit: &Fit,
    allow_online_propulsion_and_repair: bool,
    allow_offline_cap_recharger: bool,
) -> Result<bool, EvaluationError> {
    if fit.modules.len() != 10 {
        return Err(EvaluationError::new(
            "unsupported_capacitor_scope",
            "fit.modules",
            "Use the example fit from describe_environment",
        ));
    }
    let mut racks: [Vec<&crate::Module>; 3] = Default::default();
    for (index, module) in fit.modules.iter().enumerate() {
        let rack = match module.type_id {
            499 => 0,
            439 | 399 | 1195 | 377 => 1,
            12274 | 2046 => 2,
            _ => {
                return Err(EvaluationError::new(
                    "unsupported_capacitor_scope",
                    "fit.modules",
                    "Module is outside the qualified capacitor scope",
                ));
            }
        };
        let can_be_online =
            allow_online_propulsion_and_repair && matches!(module.type_id, 439 | 399);
        let can_be_offline = allow_offline_cap_recharger && module.type_id == 1195;
        let default_state = if matches!(module.type_id, 499 | 439 | 399) {
            crate::ModuleState::Active
        } else {
            crate::ModuleState::Online
        };
        if let Some(state) = module.state
            && state != default_state
            && !(can_be_online && state == crate::ModuleState::Online)
            && !(can_be_offline && state == crate::ModuleState::Offline)
        {
            let requirement = match (module.type_id, can_be_online) {
                (439, true) => "The afterburner must be active or online.",
                (399, true) => "The shield booster must be active or online.",
                (439, false) => "The afterburner must be active.",
                (399, false) => "The shield booster must be active.",
                (499, _) => "The launcher must be active.",
                (1195, _) if can_be_offline => "The Cap Recharger I must be online or offline.",
                _ => "This module must be online.",
            };
            return Err(EvaluationError::new(
                "unsupported_capacitor_scope",
                format!("fit.modules[{index}].state"),
                requirement,
            ));
        }
        racks[rack].push(module);
    }
    let expected: [&[u32]; 3] = [
        &[499, 499, 499, 499],
        &[439, 399, 1195, 377],
        &[12274, 2046],
    ];
    Ok(racks.iter().zip(expected).all(|(rack, types)| {
        rack.len() == types.len()
            && rack
                .iter()
                .zip(types)
                .enumerate()
                .all(|(index, (module, &id))| {
                    module.type_id == id
                        && !module.slot_index.is_some_and(|slot| slot as usize != index)
                        && module.charge_type_id == (id == 499).then_some(210)
                        && module.range_m.is_none()
                        && module.spool.is_none()
                        && module.mutation.is_none()
                })
    }))
}

pub(crate) fn measure(
    fit: &mut RefineFit<'_>,
    factor_reload: bool,
    trace: Option<CapacitorTrace>,
) -> Result<CapacitorEvaluation, EvaluationError> {
    // Qualify each loadout within the bounded trace before entering Refine.
    if let Some(trace) = trace
        && (!trace.through_s.is_finite()
            || !(0.0..=CapacitorEvaluation::MAX_TRACE_SECONDS).contains(&trace.through_s))
    {
        return Err(EvaluationError::new(
            "resource_limit",
            "metrics.trace.through_s",
            "The qualified capacitor trace supports 0 through 600 seconds",
        ));
    }
    let trace = trace.map(|trace| StatCapSimTraceRequest {
        start_cap_gj: trace.starting_cap_gj,
        end_time_s: trace.through_s,
    });
    let result = fit
        .stats()
        .get_stat_cap_sim_pyfa(factor_reload, trace)
        .map_err(|error| match error {
            StatFitShipError::StatSpecific(StatCapSimPyfaError::StartCharge) => EvaluationError::new(
                "invalid_capacitor_trace",
                "metrics.trace.starting_cap_gj",
                "Supply a finite starting charge from zero through the ship's capacitor capacity.",
            ),
            _ => EvaluationError::new("capacitor_simulation", "capacitor", error.to_string()),
        })?;
    if result
        .trace
        .as_ref()
        .is_some_and(|points| points.len() > CapacitorEvaluation::MAX_TRACE_POINTS)
    {
        return Err(EvaluationError::new(
            "resource_limit",
            "metrics.trace",
            "The capacitor trace exceeds 1024 points",
        ));
    }
    let outcome = match result.summary {
        StatCapSim::Stable(value) => CapacitorOutcome::Stable {
            equilibrium_fraction: value.into_f64(),
        },
        StatCapSim::Time(value) => CapacitorOutcome::Depletes {
            duration_s: value.into_f64(),
        },
    };
    Ok(CapacitorEvaluation {
        outcome,
        events: result.trace,
        nosferatu: None,
    })
}
