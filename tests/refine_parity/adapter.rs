//! Translates the pinned Pyfa parity fixtures for the product's Refine dependency.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::Arc,
};

use refine_core::{
    AddMode, Coordinates, Count, Fit as RefineFit, FitId, ItemCommon, ItemId, ModuleRack,
    ModuleState as RefineState, Mutation, PValue, ProjRange, SecZone, SecZoneCorruption,
    SkillLevel, SolOwned, Spool, Src, UnitInterval, Value,
    stats::{StatCritOptions, StatDmgEntry, StatResource, StatSlotOrdered, StatSlotUnordered},
    val::{ValOptions, ValResult},
};
pub(crate) use rufa::refine_data::{GameData, MissileEffects, aid, item_id};
use rufa::{
    Damage, Evaluation, EvaluationEngine, EvaluationError, Fit, Module, ModuleState,
    ResolvedModule, Resource, Scenario, Slot, SpoolKind, SystemSecurity, TypeId,
};
use serde::Deserialize;
use serde_json::Value as Json;

#[derive(Debug, Deserialize)]
pub(crate) struct FixtureExport {
    #[serde(flatten)]
    pub(crate) data: GameData,
    pub(crate) cases: Vec<Case>,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct Case {
    pub(crate) id: String,
    pub(crate) fit: Fit,
    pub(crate) scenario: Scenario,
    pub(crate) expected: Json,
}

pub(crate) struct FixtureAdapter {
    pub(crate) source: Src,
    categories: HashMap<TypeId, i32>,
    slot_effects: HashMap<TypeId, i32>,
    active_by_default: HashSet<TypeId>,
    skills: Vec<TypeId>,
}

pub(crate) struct PreparedFit {
    pub(crate) sol: SolOwned,
    pub(crate) fit_id: FitId,
    pub(crate) ship: ItemId,
    pub(crate) skills: HashSet<ItemId>,
    pub(crate) modules: Vec<(ItemId, ResolvedModule)>,
    pub(crate) projections: Vec<(ItemId, ResolvedModule, ProjRange)>,
}

fn fixture_error(field: &str, detail: impl ToString) -> EvaluationError {
    EvaluationError {
        code: "refine_parity_fixture",
        field: field.into(),
        detail: detail.to_string(),
    }
}

fn spool_option(spool: rufa::Spool) -> Result<Spool, EvaluationError> {
    if spool.force {
        return Err(fixture_error(
            "spool.force",
            "this fixture requires unforced spool settings",
        ));
    }
    let amount = spool.amount;
    match spool.kind {
        SpoolKind::Cycles
            if (0.0..=f64::from(u32::MAX)).contains(&amount) && amount.fract() == 0.0 =>
        {
            Ok(Spool::Cycles(Count::from_u32(amount as u32)))
        }
        SpoolKind::SpoolScale => UnitInterval::from_f64_checked(amount)
            .map(Spool::SpoolScale)
            .map_err(|error| fixture_error("spool.amount", error)),
        _ => Err(fixture_error(
            "spool",
            "expected a cycle count or spool scale",
        )),
    }
}

impl FixtureAdapter {
    pub(crate) fn new(export: &Arc<GameData>, missile_effects: MissileEffects) -> Self {
        let groups: HashMap<_, _> = export.groups.iter().copied().collect();
        let categories: HashMap<_, _> = export
            .items
            .iter()
            .map(|&(id, group)| (u32::try_from(id).unwrap(), groups[&group]))
            .collect();
        let slot_effects = export
            .item_effects
            .iter()
            .filter(|&&(_, effect, _)| matches!(effect, 11 | 12 | 13 | 2663))
            .map(|&(id, effect, _)| (u32::try_from(id).unwrap(), effect))
            .collect();
        let active_by_default = export
            .item_effects
            .iter()
            .filter(|&&(_, _, default)| default)
            .map(|&(id, _, _)| u32::try_from(id).unwrap())
            .collect();
        let skills = export
            .items
            .iter()
            .map(|&(id, _)| u32::try_from(id).unwrap())
            .filter(|id| categories[id] == 16)
            .collect();
        let source = rufa::refine_data::fixture_source(export, missile_effects);
        Self {
            source,
            categories,
            slot_effects,
            active_by_default,
            skills,
        }
    }

    fn add_module(
        &self,
        fit: &mut RefineFit<'_>,
        module: &Module,
    ) -> Result<(ItemId, ResolvedModule), EvaluationError> {
        let Some(slot) = self.slot_effects.get(&module.type_id) else {
            return Err(fixture_error(
                "type_id",
                format!("type {} has no slot in the parity catalog", module.type_id),
            ));
        };
        let ty = item_id(module.type_id);
        let rack = match slot {
            11 => ModuleRack::Low,
            12 => ModuleRack::High,
            13 => ModuleRack::Mid,
            2663 => {
                if module.charge_type_id.is_some()
                    || module.spool.is_some()
                    || module.mutation.is_some()
                    || matches!(
                        module.state,
                        Some(ModuleState::Active | ModuleState::Overheated)
                    )
                {
                    return Err(fixture_error(
                        "modules",
                        "expected a rig without a charge, spool, mutation or active state",
                    ));
                }
                let mut rig = fit
                    .add_rig(AddMode::Append, ty)
                    .map_err(|error| fixture_error("modules", error))?;
                if module.state == Some(ModuleState::Offline) {
                    rig.set_state(false);
                }
                let state = if rig.get_state() {
                    ModuleState::Online
                } else {
                    ModuleState::Offline
                };
                return Ok((
                    rig.get_item_id(),
                    ResolvedModule {
                        slot_index: None,
                        type_id: u32::try_from(rig.get_type_id().into_i32()).unwrap(),
                        charge_type_id: None,
                        slot: Slot::Rig,
                        state,
                    },
                ));
            }
            _ => unreachable!(),
        };
        let state = match module.state {
            Some(ModuleState::Offline) => RefineState::Offline,
            Some(ModuleState::Online) => RefineState::Online,
            Some(ModuleState::Active) => RefineState::Active,
            Some(ModuleState::Overheated) => RefineState::Overload,
            None if self.active_by_default.contains(&module.type_id) => RefineState::Active,
            None => RefineState::Online,
        };
        let base_ty = module
            .mutation
            .as_ref()
            .map_or(module.type_id, |m| m.base_type_id);
        if !self.slot_effects.contains_key(&base_ty) {
            return Err(fixture_error(
                "mutation.base_type_id",
                "the base type is outside the parity catalog",
            ));
        }
        let mut output = fit
            .add_module(rack, AddMode::Append, item_id(base_ty), state)
            .map_err(|error| fixture_error("modules", error))?;
        if let Some(m) = &module.mutation {
            if !self.categories.contains_key(&m.mutaplasmid_type_id) {
                return Err(fixture_error(
                    "mutation.mutaplasmid_type_id",
                    "the mutaplasmid is outside the parity catalog",
                ));
            }
            let Mutation::Effective(mut mutation) =
                output
                    .mutate(item_id(m.mutaplasmid_type_id))
                    .map_err(|error| fixture_error("mutation", error))?
            else {
                return Err(fixture_error(
                    "mutation",
                    "Refine did not load the mutation",
                ));
            };
            for (&id, &value) in &m.attribute_values {
                let id = i32::try_from(id)
                    .map_err(|error| fixture_error("mutation.attribute_values", error))?;
                let value = Value::from_f64_checked(value)
                    .map_err(|error| fixture_error("mutation.attribute_values", error))?;
                mutation
                    .get_full_mattr(aid(id))
                    .map_err(|error| fixture_error("mutation.attribute_values", error))?
                    .set_value(Some(value))
                    .map_err(|error| fixture_error("mutation.attribute_values", error))?;
            }
        }
        if let Some(spool) = module.spool {
            output.set_spool_override(Some(spool_option(spool)?));
        }
        let charge_type_id = if let Some(id) = module.charge_type_id {
            if self.categories.get(&id) != Some(&8) {
                return Err(fixture_error(
                    "charge_type_id",
                    "the charge is outside the parity catalog",
                ));
            }
            let loaded = output
                .set_charge_type_id(item_id(id))
                .get_type_id()
                .into_i32();
            Some(u32::try_from(loaded).unwrap())
        } else {
            None
        };
        let slot = match output.get_rack() {
            ModuleRack::Low => Slot::Low,
            ModuleRack::Mid => Slot::Med,
            ModuleRack::High => Slot::High,
        };
        let state = match output.get_state() {
            RefineState::Offline => ModuleState::Offline,
            RefineState::Online => ModuleState::Online,
            RefineState::Active => ModuleState::Active,
            RefineState::Overload => ModuleState::Overheated,
            RefineState::Disabled => {
                return Err(fixture_error("modules.state", "Refine disabled the module"));
            }
        };
        Ok((
            output.get_item_id(),
            ResolvedModule {
                slot_index: None,
                type_id: u32::try_from(output.get_type_id().into_i32()).unwrap(),
                charge_type_id,
                slot,
                state,
            },
        ))
    }

    /// Add a named participant to a shared development scenario.
    pub(crate) fn add_participant(
        &self,
        sol: &mut SolOwned,
        fit_input: &Fit,
        level: u8,
    ) -> (FitId, ItemId, Vec<ItemId>) {
        let mut fit = sol.add_fit();
        let ship = fit
            .set_ship(item_id(fit_input.ship_type_id), None, None)
            .get_item_id();
        for &skill in &self.skills {
            fit.add_skill(
                item_id(skill),
                SkillLevel::from_i32_checked(i32::from(level)).unwrap(),
            )
            .unwrap();
        }
        let modules = fit_input
            .modules
            .iter()
            .map(|module| self.add_module(&mut fit, module).unwrap().0)
            .collect();
        (fit.get_fit_id(), ship, modules)
    }

    pub(crate) fn prepare(
        &self,
        fit_input: &Fit,
        scenario: &Scenario,
    ) -> Result<PreparedFit, EvaluationError> {
        if scenario.factor_reload || scenario.system_security != SystemSecurity::Hisec {
            return Err(fixture_error(
                "scenario",
                "expected high security and paper damage without reloads",
            ));
        }
        if self.categories.get(&fit_input.ship_type_id) != Some(&6) {
            return Err(fixture_error(
                "ship_type_id",
                "the ship is outside the parity catalog",
            ));
        }
        if scenario
            .pilot
            .skill_levels
            .keys()
            .any(|id| !self.skills.contains(id))
        {
            return Err(fixture_error(
                "pilot.skill_levels",
                "a skill override is outside the parity catalog",
            ));
        }
        let mut sol = SolOwned::new(&self.source);
        sol.set_sec_zone(SecZone::HiSec(SecZoneCorruption::None));
        sol.set_default_spool(spool_option(scenario.spool)?);
        let mut fit = sol.add_fit();
        let ship = fit
            .set_ship(
                item_id(fit_input.ship_type_id),
                Some(coordinates(0.0)),
                None,
            )
            .get_item_id();
        let mut skills = HashSet::new();
        for &skill in &self.skills {
            let level = scenario
                .pilot
                .skill_levels
                .get(&skill)
                .copied()
                .unwrap_or(scenario.pilot.default_skill_level);
            let level = SkillLevel::from_i32_checked(i32::from(level))
                .map_err(|error| fixture_error("pilot", error))?;
            let item = fit
                .add_skill(item_id(skill), level)
                .map_err(|error| fixture_error("pilot", error))?;
            skills.insert(item.get_item_id());
        }
        let fit_id = fit.get_fit_id();
        let modules = fit_input
            .modules
            .iter()
            .map(|module| {
                if module.range_m.is_some() {
                    return Err(fixture_error(
                        "modules.range_m",
                        "range is for a projected module",
                    ));
                }
                self.add_module(&mut fit, module)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let mut projections = Vec::new();
        for module in &scenario.projected_modules {
            let range_m = module
                .range_m
                .filter(|value| value.is_finite() && *value >= 0.0)
                .ok_or_else(|| {
                    fixture_error(
                        "projected_modules.range_m",
                        "a finite non-negative range is required",
                    )
                })?;
            let mut origin = sol.add_fit();
            origin.set_ship(item_id(602), Some(coordinates(range_m)), None);
            let (id, resolved) = self.add_module(&mut origin, module)?;
            let mut projector = sol
                .get_module(&id)
                .map_err(|error| fixture_error("projected_modules", error))?;
            let mut projection = projector
                .add_proj(&ship)
                .map_err(|error| fixture_error("projected_modules", error))?;
            projection.set_range(PValue::from_f64_checked(range_m).unwrap());
            projections.push((id, resolved, projection.get_range()));
        }
        Ok(PreparedFit {
            sol,
            fit_id,
            ship,
            skills,
            modules,
            projections,
        })
    }
}

impl PreparedFit {
    pub(crate) fn evaluate(&mut self) -> Result<Evaluation, EvaluationError> {
        let Self {
            sol,
            fit_id,
            skills,
            modules,
            ..
        } = self;
        let mut fit = sol.get_fit(fit_id).unwrap();
        let validation = fit.validate_verbose(&ValOptions::new(true));
        let mut missing_skills = BTreeMap::<TypeId, [u8; 2]>::new();
        if let ValResult::Failed(failed) = validation.skill_reqs {
            for item in failed.items {
                if skills.contains(&item.item_id) {
                    continue;
                }
                for skill in item.missing_skills {
                    let levels = missing_skills
                        .entry(u32::try_from(skill.skill_type_id.into_i32()).unwrap())
                        .or_default();
                    levels[0] = skill.current_lvl.map_or(0, |level| level.into_u8());
                    levels[1] = levels[1].max(skill.required_lvl.into_u8());
                }
            }
        }
        let fitting_issues = [
            ("cpu_tf", validation.cpu),
            ("powergrid_mw", validation.powergrid),
        ]
        .into_iter()
        .filter(|(_, result)| result.is_failed())
        .map(|(name, _)| name.to_owned())
        .collect();
        let mut stats = fit.stats();
        let resource = |stat: StatResource| {
            stat.output
                .map(|value| [stat.used.into_f64(), value.into_f64()])
        };
        let rack = |stat: StatSlotOrdered| {
            stat.total.map(|value| {
                [
                    f64::from(stat.used_items.into_u32()),
                    f64::from(value.into_u32()),
                ]
            })
        };
        let slot = |stat: StatSlotUnordered| {
            stat.total
                .map(|value| [f64::from(stat.used.into_u32()), f64::from(value.into_u32())])
        };
        let resources = [
            (Resource::CpuTf, resource(stats.get_stat_cpu())),
            (Resource::PowergridMw, resource(stats.get_stat_powergrid())),
            (Resource::HighSlots, rack(stats.get_stat_high_slots())),
            (Resource::MedSlots, rack(stats.get_stat_mid_slots())),
            (Resource::LowSlots, rack(stats.get_stat_low_slots())),
            (Resource::RigSlots, rack(stats.get_stat_rig_slots())),
            (
                Resource::TurretHardpoints,
                slot(stats.get_stat_turret_slots()),
            ),
            (
                Resource::LauncherHardpoints,
                slot(stats.get_stat_launcher_slots()),
            ),
        ]
        .into_iter()
        .map(|(kind, pair)| {
            pair.map(|pair| (kind, pair)).ok_or_else(|| {
                fixture_error("resources", format!("Refine did not supply {kind:?}"))
            })
        })
        .collect::<Result<_, _>>()?;
        let damage = stats.get_stat_dmg(
            Default::default(),
            Default::default(),
            StatCritOptions::Exclude,
        );
        Ok(Evaluation {
            resources,
            modules: modules.iter().map(|(_, module)| module.clone()).collect(),
            missing_skills,
            fitting_issues,
            paper_dps: damage_entry(damage.dps)?,
            paper_volley_hp: damage_entry(damage.volley)?,
            breacher: None,
            fighter_squadrons: Vec::new(),
            effective_shield_repair_hp_per_s: None,
            effective_sustained_shield_repair_hp_per_s: None,
            shield_recharge: None,
            effective_armor_repair_hp_per_s: None,
            armor_resonance: None,
            propulsion: None,
            subsystem_attributes: None,
            tactical_mode: None,
            travel: None,
            warp_scramblers: Vec::new(),
        })
    }
}

impl EvaluationEngine for FixtureAdapter {
    fn evaluate(&self, fit: &Fit, scenario: &Scenario) -> Result<Evaluation, EvaluationError> {
        self.prepare(fit, scenario)?.evaluate()
    }
}

pub(crate) fn coordinates(x: f64) -> Coordinates {
    Coordinates::new(
        Value::from_f64_checked(x).unwrap(),
        Value::default(),
        Value::default(),
    )
}

fn damage_entry(damage: StatDmgEntry) -> Result<Damage, EvaluationError> {
    if damage.breacher.absolute_max.into_f64() != 0.0
        || damage.breacher.relative_max.into_f64() != 0.0
    {
        return Err(fixture_error(
            "paper_damage.pure",
            "expected paper damage without breacher output",
        ));
    }
    let [em, thermal, kinetic, explosive] =
        [damage.em, damage.thermal, damage.kinetic, damage.explosive].map(|v| v.into_f64());
    Ok(Damage {
        em,
        thermal,
        kinetic,
        explosive,
        pure: 0.0,
        total: em + thermal + kinetic + explosive,
    })
}
