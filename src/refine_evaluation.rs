use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::Path,
};

use refine_core::{
    AddMode, Fit as RefineFit, ItemCommon, ItemTypeId, ModRack, ModuleState as RefineState,
    OptionExt::Enabled,
    RackPos, SecZone, SecZoneCorruption, SkillLevel, SolOwned, Src,
    stats::{
        StatCritOptions, StatDmgEntry, StatResource, StatSlot, StatTimeOptions, StatTimeOptionsSim,
    },
    val::{ValOptions, ValResult},
};

use crate::{
    CatalogError, Damage, Evaluation, EvaluationEngine, EvaluationError, Fit, ImplantSource,
    Module, ModuleState, ResolvedModule, Resource, Scenario, Slot, SpoolKind, SystemSecurity,
    TypeId, catalog,
    refine_cargo::CargoVolumes,
    refine_data::{self, item_id},
    refine_drones,
};

/// The Refine evaluator for preview and development fitting workflows.
///
/// Open once for a verified game database. Each evaluation uses independent fit and pilot state.
pub struct RefineEvaluator {
    source: Src,
    skills: Vec<TypeId>,
    local: bool,
    catalog_profile: bool,
    bare_skills: HashMap<TypeId, Vec<TypeId>>,
    drone_skills: HashMap<TypeId, Vec<TypeId>>,
    ordinary_drone_hulls: HashSet<TypeId>,
    mixed_skills: Vec<TypeId>,
    cargo_volumes: Option<CargoVolumes>,
    catalog_modules: HashMap<TypeId, refine_data::CatalogModule>,
}

impl RefineEvaluator {
    pub const RESOURCE_FIELDS: &[&str] = &[
        Resource::CpuTf.issue(),
        Resource::PowergridMw.issue(),
        Resource::HighSlots.issue(),
        Resource::MedSlots.issue(),
        Resource::LowSlots.issue(),
        Resource::RigSlots.issue(),
        Resource::TurretHardpoints.issue(),
        Resource::LauncherHardpoints.issue(),
    ];
    pub const METRIC_FIELDS: &[&str] = &[
        "resources",
        "modules",
        "fitting_issues",
        "missing_skills",
        "paper_dps",
        "paper_volley_hp",
    ];

    pub fn open(eve_db: impl AsRef<Path>) -> Result<Self, CatalogError> {
        let db = catalog::open_verified(eve_db.as_ref())?;
        Self::from_verified(&db)
    }

    pub(crate) fn from_verified(db: &rusqlite::Connection) -> Result<Self, CatalogError> {
        let (source, skills) = refine_data::prepare(db)?;
        Ok(Self {
            source,
            skills,
            local: false,
            catalog_profile: false,
            bare_skills: HashMap::new(),
            drone_skills: HashMap::new(),
            ordinary_drone_hulls: HashSet::new(),
            mixed_skills: Vec::new(),
            cargo_volumes: None,
            catalog_modules: HashMap::new(),
        })
    }

    /// Open the development evaluator for qualified local fitting comparisons.
    pub fn open_local(eve_db: impl AsRef<Path>) -> Result<Self, CatalogError> {
        Self::open_local_profile(eve_db, false)
    }

    /// Open the broader catalog profile used by differential replay.
    #[doc(hidden)]
    pub fn open_catalog(eve_db: impl AsRef<Path>) -> Result<Self, CatalogError> {
        Self::open_local_profile(eve_db, true)
    }

    fn open_local_profile(
        eve_db: impl AsRef<Path>,
        catalog_profile: bool,
    ) -> Result<Self, CatalogError> {
        let db = catalog::open_verified(eve_db.as_ref())?;
        let refine_data::PreparedLocal {
            source,
            skills,
            bare_skills,
            drone_skills,
            ordinary_drone_hulls,
            mixed_skills,
            catalog_modules,
        } = if catalog_profile {
            refine_data::prepare_catalog(&db)?
        } else {
            refine_data::prepare_local(&db)?
        };
        let cargo_volumes = CargoVolumes::load(&db)?;
        Ok(Self {
            source,
            skills,
            local: true,
            catalog_profile,
            bare_skills,
            drone_skills,
            ordinary_drone_hulls,
            mixed_skills,
            cargo_volumes: Some(cargo_volumes),
            catalog_modules,
        })
    }

    pub fn check_metric(field: &str) -> Result<(), EvaluationError> {
        if Self::METRIC_FIELDS.contains(&field) || matches!(field, "hp" | "resonance" | "ehp") {
            Ok(())
        } else {
            Err(EvaluationError::new(
                "unsupported_metric",
                format!("metrics.{field}"),
                "this metric is outside the qualified Refine comparison",
            ))
        }
    }
}

impl EvaluationEngine for RefineEvaluator {
    fn evaluate(&self, fit: &Fit, scenario: &Scenario) -> Result<Evaluation, EvaluationError> {
        self.evaluate_with_pilot(fit, scenario, false, false)
            .map(|result| result.0)
    }
}

impl RefineEvaluator {
    /// Evaluate the bounded development tank comparison with the same fit state.
    pub fn evaluate_with_tank(
        &self,
        fit: &Fit,
        scenario: &Scenario,
    ) -> Result<(Evaluation, crate::TankEvaluation), EvaluationError> {
        if fit.ship_type_id != refine_data::KESTREL
            || fit.modules.iter().any(|module| {
                refine_data::is_scoped_local_module(module.type_id)
                    || (refine_data::is_local_weapon(module.type_id) && module.type_id != 499)
            })
            || !scenario.pilot.skill_levels.is_empty()
            || !matches!(scenario.pilot.default_skill_level, 0 | 5)
            || scenario.damage_pattern != [25.0; 4]
            || fit
                .modules
                .iter()
                .filter(|module| module.type_id == 2046)
                .count()
                > 1
        {
            return Err(EvaluationError::new(
                "unsupported_tank_scope",
                "metrics",
                "Tank comparison supports Kestrel with at most one Damage Control, All 0 or All 5, and uniform incoming damage",
            ));
        }
        self.evaluate_with_pilot(fit, scenario, false, true)
            .map(|(evaluation, tank)| (evaluation, tank.expect("requested tank")))
    }
    #[cfg(feature = "mcp-preview")]
    pub(crate) fn evaluate_captured(
        &self,
        fit: &Fit,
        scenario: &Scenario,
    ) -> Result<Evaluation, EvaluationError> {
        const MISSILE_LAUNCHER_OPERATION: TypeId = 3319;
        let pilot = &scenario.pilot;
        if pilot.default_skill_level != 3
            || pilot.skill_levels.get(&MISSILE_LAUNCHER_OPERATION) != Some(&4)
            || self.skills.iter().copied().any(|id| {
                id != MISSILE_LAUNCHER_OPERATION
                    && pilot.skill_levels.get(&id).is_some_and(|&level| level != 3)
            })
        {
            return Err(EvaluationError::new(
                "unsupported_captured_pilot",
                "scenario.pilot",
                "Captured comparison requires default skill level 3 and Missile Launcher Operation at level 4.",
            ));
        }
        check_captured_fit(fit)?;
        self.evaluate_with_pilot(fit, scenario, true, false)
            .map(|result| result.0)
    }

    fn evaluate_with_pilot(
        &self,
        fit: &Fit,
        scenario: &Scenario,
        captured: bool,
        tank_requested: bool,
    ) -> Result<(Evaluation, Option<crate::TankEvaluation>), EvaluationError> {
        let default_level = check_scenario(scenario, captured, self.local)?;
        let hull_modes = match fit.ship_type_id {
            34317 => &[34319, 34321, 34323][..],
            34562 => &[34564, 34566, 34570],
            34828 => &[35676, 35677, 35678],
            35683 => &[35686, 35687, 35688],
            89807 => &[90061, 90063, 90065],
            89808 => &[90060, 90062, 90064],
            _ => &[],
        };
        if self.local
            && fit
                .mode_type_id
                .is_some_and(|mode| !hull_modes.contains(&mode))
        {
            return Err(EvaluationError::new(
                "invalid_ship_mode",
                "fit.mode_type_id",
                "The mode is not valid for this hull",
            ));
        }
        if !self.local && fit.modules.len() > 10 {
            return Err(EvaluationError::new(
                "unsupported_fit_shape",
                "fit.modules",
                "the supported Kestrel has ten high, medium and low slots in total",
            ));
        }
        if self.local && fit.modules.len() > 64 {
            return Err(EvaluationError::new(
                "unsupported_fit_shape",
                "fit.modules",
                "The local comparison supports up to 64 modules",
            ));
        }
        if let Some(field) = if self.catalog_profile {
            fit.unsupported_catalog_equipment(self.local)
        } else {
            fit.unsupported_equipment(self.local)
        } {
            return Err(EvaluationError::new(
                "unsupported_equipment",
                format!("fit.{field}"),
                "This equipment is outside the qualified Refine workflow",
            ));
        }
        if self.local && !self.catalog_profile {
            // These equipment types do not receive a mode modifier in the
            // six compared groups. Other combinations stay guarded.
            let mut mode_modules = BTreeSet::new();
            if !hull_modes.is_empty()
                && (!fit.drones.is_empty()
                    || !fit.cargo.is_empty()
                    || fit.modules.iter().any(|module| {
                        !matches!(module.type_id, 377 | 439 | 1195 | 2046)
                            || !mode_modules.insert(module.type_id)
                    }))
            {
                return Err(EvaluationError::new(
                    "unsupported_mode_fit",
                    "fit",
                    "This mode hull equipment is outside the qualified comparison",
                ));
            }
        }
        let bare_skills = self
            .local
            .then(|| self.bare_skills.get(&fit.ship_type_id))
            .flatten();
        if fit.ship_type_id != refine_data::KESTREL && bare_skills.is_none() {
            return Err(EvaluationError::new(
                "unsupported_ship",
                "fit.ship_type_id",
                format!(
                    "type {} is outside this evaluation workflow",
                    fit.ship_type_id
                ),
            ));
        }
        let rocket_count = fit
            .modules
            .iter()
            .filter(|module| module.type_id == 10629)
            .count();
        let caracal_family = self.local
            && fit.ship_type_id == refine_data::CARACAL
            && (1..=6).contains(&rocket_count)
            && fit
                .modules
                .iter()
                .filter(|module| module.type_id == 10629)
                .all(|module| {
                    module.slot_index.is_none()
                        && module.charge_type_id == Some(refine_data::MJOLNIR_ROCKET)
                        && module.state != Some(ModuleState::Overheated)
                });
        let kestrel = fit.ship_type_id == refine_data::KESTREL;
        if !kestrel
            && !self.catalog_profile
            && fit.modules.iter().any(|module| {
                !(refine_data::is_mixed_module(fit.ship_type_id, module.type_id)
                    || caracal_family && module.type_id == 10629)
            })
        {
            return Err(EvaluationError::new(
                "unsupported_fit_shape",
                "fit.modules",
                "This hull supports the qualified local module families",
            ));
        }
        if self.local
            && !self.catalog_profile
            && let Some((index, module)) = fit.modules.iter().enumerate().find(|(_, module)| {
                refine_data::is_scoped_local_module(module.type_id)
                    && !refine_data::supports_local_module(fit.ship_type_id, module.type_id)
            })
        {
            return Err(EvaluationError::new(
                "unsupported_module_hull",
                format!("fit.modules[{index}].type_id"),
                format!(
                    "Module {} on hull {} is outside the qualified local scope",
                    module.type_id, fit.ship_type_id
                ),
            ));
        }
        if self.local
            && !self.catalog_profile
            && fit.modules.iter().any(|module| {
                refine_data::is_local_weapon(module.type_id)
                    && !refine_data::supports_weapon(fit.ship_type_id, module.type_id)
            })
        {
            return Err(EvaluationError::new(
                "unsupported_weapon_hull",
                "fit.modules",
                "The weapon and hull combination is outside the qualified local scope",
            ));
        }
        let mixed = self.local
            && fit.modules.iter().any(|module| {
                refine_data::is_mixed_module(fit.ship_type_id, module.type_id)
                    && (!kestrel || refine_data::find_module(module.type_id, false).is_none())
            });
        if (!kestrel || mixed || !fit.drones.is_empty() || !fit.cargo.is_empty())
            && (!(self.catalog_profile && matches!(scenario.pilot.default_skill_level, 0 | 3 | 5)
                || accepts_local_fit_pilot(self.local, fit, &scenario.pilot))
                || scenario.factor_reload
                || scenario.system_security != SystemSecurity::Hisec
                || scenario.implant_source != ImplantSource::Fit
                || scenario.damage_pattern != [25.0; 4])
        {
            return Err(EvaluationError::new(
                "unsupported_scenario",
                "scenario",
                "The local hull comparison requires the qualified pilot and fitting settings",
            ));
        }
        let selected_skills = if kestrel || self.catalog_profile {
            &self.skills
        } else {
            bare_skills.unwrap()
        };
        let mut extra_skills = BTreeSet::new();
        if caracal_family {
            extra_skills.extend(&self.skills);
        }
        if mixed {
            extra_skills.extend(&self.mixed_skills);
        }
        if tank_requested {
            extra_skills.extend(refine_data::TANK_SKILLS);
        }
        let active_drones = refine_drones::collect_skills(
            fit,
            &scenario.pilot,
            &self.drone_skills,
            &self.ordinary_drone_hulls,
            self.catalog_profile,
            &mut extra_skills,
        )?;
        // The ninth amplifier still changes Pyfa damage. Refine keeps at most
        // eight stacking-penalized modifiers for an attribute.
        if active_drones
            && fit
                .modules
                .iter()
                .filter(|module| {
                    module.type_id == refine_data::DRONE_DAMAGE_AMPLIFIER_II
                        && module.state != Some(ModuleState::Offline)
                })
                .count()
                > 8
        {
            return Err(EvaluationError::new(
                "unsupported_drone_damage_stacking",
                "fit.modules",
                "Drone damage comparison supports up to eight online Drone Damage Amplifier II modules",
            ));
        }
        if self.local {
            for id in scenario.pilot.skill_levels.keys() {
                if selected_skills.binary_search(id).is_err() && !extra_skills.contains(id) {
                    return Err(EvaluationError::new(
                        "unsupported_skill",
                        format!("scenario.pilot.skill_levels.{id}"),
                        format!("Skill {id} is outside the local comparison"),
                    ));
                }
            }
        }

        let cargo_used = match &self.cargo_volumes {
            Some(volumes) => volumes.used(&fit.cargo)?,
            None => 0.0,
        };
        let mut sol = if self.catalog_profile {
            SolOwned::new_with_pyfa_compatibility(&self.source)
        } else {
            SolOwned::new_with_pyfa_fitting_rounding(&self.source)
        };
        sol.set_sec_zone(match scenario.system_security {
            SystemSecurity::Hisec if self.local => SecZone::HiSec(SecZoneCorruption::None),
            _ => SecZone::NullSec,
        });
        let mut calculation = sol.add_fit();
        calculation.set_ship(item_id(fit.ship_type_id), None, None);
        if self.local {
            calculation.set_character(item_id(refine_data::LOCAL_CHARACTER));
            if self.catalog_profile
                && let Some(mode) = fit.mode_type_id.or_else(|| hull_modes.first().copied())
            {
                calculation.set_stance(item_id(mode));
            }
            for implant in &fit.implants {
                calculation
                    .add_implant(item_id(implant.type_id))
                    .set_state(implant.active.unwrap_or(true));
            }
            for stack in &fit.fighters {
                if stack.active || stack.quantity > 64 {
                    return Err(EvaluationError::new(
                        "unsupported_fighter",
                        "fit.fighters",
                        "This comparison supports bounded fighter storage",
                    ));
                }
                for _ in 0..stack.quantity {
                    calculation.add_fighter(
                        item_id(stack.type_id),
                        refine_core::MinionState::InBay,
                        None,
                        None,
                    );
                }
            }
        }
        let skills = selected_skills
            .iter()
            .copied()
            .chain(
                extra_skills
                    .into_iter()
                    .filter(|id| selected_skills.binary_search(id).is_err()),
            )
            .map(|id| {
                let level = match scenario.pilot.skill_levels.get(&id) {
                    Some(&level) => {
                        SkillLevel::from_i32_checked(i32::from(level)).map_err(|error| {
                            EvaluationError::new(
                                "invalid_skill_level",
                                format!("scenario.pilot.skill_levels.{id}"),
                                error.to_string(),
                            )
                        })?
                    }
                    None => default_level,
                };
                calculation
                    .add_skill(item_id(id), level)
                    .map(|skill| skill.get_item_id())
                    .map_err(|error| engine_error("scenario.pilot", error))
            })
            .collect::<Result<HashSet<_>, _>>()?;

        let mut occupied = BTreeSet::new();
        let mut modules = Vec::with_capacity(fit.modules.len());
        let mut module_ids = Vec::with_capacity(fit.modules.len());
        let mut fitted_per_rack = [0.0; Slot::Subsystem as usize + 1];
        for (index, module) in fit.modules.iter().enumerate() {
            let (resolved, id) = add_module(
                &mut calculation,
                index,
                module,
                &mut occupied,
                self.local,
                caracal_family,
                self.catalog_modules.get(&module.type_id).copied(),
            )?;
            module_ids.push(id);
            fitted_per_rack[resolved.slot as usize] += 1.0;
            modules.push(resolved);
        }
        refine_drones::add(&mut calculation, &fit.drones);

        let validation = calculation.validate_verbose(
            &ValOptions::with_override_capacity(false, 16)
                .with_not_loaded_item(Enabled)
                .with_skill_reqs(Enabled)
                .with_cpu(Enabled)
                .with_powergrid(Enabled)
                .with_max_group_fitted(Enabled)
                .with_max_group_online(Enabled)
                .with_max_group_active(Enabled)
                .with_max_type_fitted(Enabled)
                .with_high_slot_count(Enabled)
                .with_mid_slot_count(Enabled)
                .with_low_slot_count(Enabled)
                .with_rig_size(Enabled)
                .with_ship_limit(Enabled)
                .with_launcher_slot_count(Enabled)
                .with_turret_slot_count(Enabled)
                .with_charge_group(Enabled)
                .with_charge_volume(Enabled)
                .with_module_state(Enabled),
        );
        if validation.not_loaded_item.is_failed() {
            return Err(engine_error(
                "fit",
                "Refine could not load a supported type",
            ));
        }
        if self.catalog_profile
            && (validation.charge_group.is_failed() || validation.charge_volume.is_failed())
        {
            return Err(EvaluationError::new(
                "incompatible_charge",
                "fit.modules",
                "A charge does not fit its module",
            ));
        }
        if validation.module_state.is_failed() {
            if self.local
                && let ValResult::Failed(ref failure) = validation.module_state
            {
                let index = failure
                    .modules
                    .iter()
                    .filter_map(|item| module_ids.iter().position(|id| *id == item.module_id))
                    .min()
                    .unwrap_or(0);
                return Err(EvaluationError::new(
                    "invalid_module_state",
                    format!("fit.modules[{index}].state"),
                    "This module does not support the requested state",
                ));
            }
            return Err(engine_error(
                "fit.modules",
                "Refine could not apply a supported state",
            ));
        }
        if !self.local
            && (validation.max_group_fitted.is_failed()
                || validation.max_group_online.is_failed()
                || validation.max_group_active.is_failed()
                || validation.max_type_fitted.is_failed()
                || validation.high_slot_count.is_failed()
                || validation.mid_slot_count.is_failed()
                || validation.low_slot_count.is_failed())
        {
            return Err(EvaluationError::new(
                "unsupported_fitting_restriction",
                "fit.modules",
                "the fit exceeds a slot or group limit outside the qualified workflow",
            ));
        }
        let mut missing_skills = BTreeMap::<TypeId, [u8; 2]>::new();
        if let ValResult::Failed(failure) = validation.skill_reqs {
            for item in failure.items {
                if skills.contains(&item.item_id) {
                    continue;
                }
                for skill in item.missing_skills {
                    let id = from_item_id(skill.skill_type_id)?;
                    let actual = skill.current_lvl.map_or(0, SkillLevel::into_u8);
                    let required = skill.required_lvl.into_u8();
                    let levels = missing_skills.entry(id).or_insert([actual, required]);
                    levels[1] = levels[1].max(required);
                }
            }
        }
        let mut fitting_issues: Vec<String> = [
            (Resource::CpuTf, validation.cpu.is_failed()),
            (Resource::PowergridMw, validation.powergrid.is_failed()),
        ]
        .into_iter()
        .filter(|&(_, failed)| failed)
        .map(|(resource, _)| resource.issue().to_owned())
        .collect();

        let mut stats = calculation.stats();
        let resource = |stat: StatResource| {
            stat.output
                .map(|output| [stat.used.into_f64(), output.into_f64()])
        };
        let slot = |stat: StatSlot| {
            stat.total
                .map(|total| [f64::from(stat.used.into_u32()), f64::from(total.into_u32())])
        };
        // Refine includes holes before the last module in rack usage. Pyfa counts
        // fitted modules, while still preserving their positions.
        let rack = |stat: StatSlot, kind: Slot| {
            stat.total
                .map(|total| [fitted_per_rack[kind as usize], f64::from(total.into_u32())])
        };
        let mut resources: BTreeMap<Resource, [f64; 2]> = [
            (Resource::CpuTf, resource(stats.get_stat_cpu())),
            (Resource::PowergridMw, resource(stats.get_stat_powergrid())),
            (
                Resource::HighSlots,
                rack(stats.get_stat_high_slots(), Slot::High),
            ),
            (
                Resource::MedSlots,
                rack(stats.get_stat_mid_slots(), Slot::Med),
            ),
            (
                Resource::LowSlots,
                rack(stats.get_stat_low_slots(), Slot::Low),
            ),
            (
                Resource::RigSlots,
                rack(stats.get_stat_rig_slots(), Slot::Rig),
            ),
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
        .map(|(kind, values)| {
            values.map(|pair| (kind, pair)).ok_or_else(|| {
                engine_error(
                    format!("resources.{}", kind.issue()),
                    "Refine supplied no total",
                )
            })
        })
        .collect::<Result<_, _>>()?;
        let damage = stats.get_stat_dmg(
            Default::default(),
            if self.local && scenario.factor_reload {
                StatTimeOptions::Sim(StatTimeOptionsSim::default())
            } else {
                Default::default()
            },
            StatCritOptions::Exclude,
        );
        if self.local {
            crate::refine_resources::add_local_resources(
                &mut calculation,
                &mut resources,
                cargo_used,
            )?;
            if let Some(volumes) = &self.cargo_volumes
                && !fit.fighters.is_empty()
            {
                let fighter_stacks = fit
                    .fighters
                    .iter()
                    .map(|stack| crate::fit::CargoStack {
                        type_id: stack.type_id,
                        quantity: stack.quantity,
                    })
                    .collect::<Vec<_>>();
                resources.get_mut(&Resource::FighterBayM3).unwrap()[0] =
                    volumes.used(&fighter_stacks)?;
            }
            fitting_issues = resources
                .iter()
                .filter(|(_, [used, available])| *used > *available + 1e-8)
                .map(|(resource, _)| resource.issue().to_owned())
                .collect();
            let mut fit_ids = HashSet::new();
            let mut state_ids = HashSet::new();
            if let ValResult::Failed(failure) = validation.max_group_fitted {
                for group in failure.groups {
                    fit_ids.extend(group.items.into_iter().map(|item| item.item_id));
                }
            }
            if let ValResult::Failed(failure) = validation.max_type_fitted {
                for group in failure.item_types {
                    fit_ids.extend(group.items.into_iter().map(|item| item.item_id));
                }
            }
            if let ValResult::Failed(failure) = validation.rig_size {
                fit_ids.extend(failure.rig_sizes.into_iter().map(|entry| entry.rig_id));
            }
            if let ValResult::Failed(failure) = validation.ship_limit {
                fit_ids.extend(failure.items.into_iter().map(|item| item.item_id));
            }
            for validation in [validation.launcher_slot_count, validation.turret_slot_count] {
                if let ValResult::Failed(failure) = validation {
                    fit_ids.extend(failure.users.into_iter().map(|entry| entry.item_id));
                }
            }
            for validation in [validation.max_group_online, validation.max_group_active] {
                if let ValResult::Failed(failure) = validation {
                    for group in failure.groups {
                        state_ids.extend(group.items.into_iter().map(|item| item.item_id));
                    }
                }
            }
            for (index, module) in modules.iter().enumerate() {
                let rack = match module.slot {
                    Slot::High => Resource::HighSlots,
                    Slot::Med => Resource::MedSlots,
                    Slot::Low => Resource::LowSlots,
                    Slot::Rig => Resource::RigSlots,
                    Slot::Subsystem => Resource::SubsystemSlots,
                };
                let over = |resource| resources[&resource][0] > resources[&resource][1];
                if over(rack) || fit_ids.contains(&module_ids[index]) {
                    fitting_issues.push(format!("module:{index}:fitting_restriction"));
                }
                if state_ids.contains(&module_ids[index]) {
                    fitting_issues.push(format!("module:{index}:state_restriction"));
                }
            }
        }
        let tank = if tank_requested {
            Some(crate::refine_tank::measure(&mut calculation)?)
        } else {
            None
        };
        Ok((
            Evaluation {
                resources,
                modules,
                missing_skills,
                fitting_issues,
                paper_dps: paper_damage(damage.dps, "paper_dps")?,
                paper_volley_hp: paper_damage(damage.volley, "paper_volley_hp")?,
            },
            tank,
        ))
    }
}

fn accepts_local_fit_pilot(local: bool, fit: &Fit, pilot: &crate::Pilot) -> bool {
    if pilot.default_skill_level == 5 && pilot.skill_levels.is_empty() {
        return true;
    }
    if !fit.drones.is_empty()
        && fit.modules.is_empty()
        && refine_drones::supports_active_drones(fit.ship_type_id)
    {
        return true;
    }
    if !local || !fit.drones.is_empty() || !fit.cargo.is_empty() {
        return false;
    }
    let common_all_zero = pilot.default_skill_level == 0
        && pilot.skill_levels.is_empty()
        && matches!(fit.ship_type_id, 602 | 621 | 24698 | 3514)
        && fit.modules.iter().all(|module| {
            refine_data::is_mixed_module(fit.ship_type_id, module.type_id)
                && !refine_data::is_local_weapon(module.type_id)
                && (!refine_data::is_scoped_local_module(module.type_id)
                    || refine_data::is_common_module(module.type_id))
        })
        && fit
            .modules
            .iter()
            .any(|module| refine_data::is_common_module(module.type_id));
    common_all_zero
        || accepts_local_skill_overrides(fit, pilot)
        || refine_data::supports_loss_family_pilot(fit, pilot)
}

fn accepts_local_skill_overrides(fit: &Fit, pilot: &crate::Pilot) -> bool {
    if pilot.default_skill_level != 5 || pilot.skill_levels.is_empty() {
        return false;
    }
    let modules = &fit.modules;
    let rigging_fit = fit.ship_type_id == refine_data::CARACAL
        && modules
            .iter()
            .any(|module| refine_data::is_local_rig(module.type_id))
        && modules.iter().all(|module| {
            module.type_id == 3829
                || (refine_data::is_local_rig(module.type_id)
                    && refine_data::is_common_module(module.type_id))
        });
    let tackle_fit = matches!(fit.ship_type_id, 602 | 621)
        && modules
            .iter()
            .any(|module| matches!(module.type_id, 448 | 3244))
        && modules
            .iter()
            .any(|module| matches!(module.type_id, 5973 | 5975 | 12058))
        && modules
            .iter()
            .all(|module| matches!(module.type_id, 2048 | 448 | 3244 | 5973 | 5975 | 12058));
    (rigging_fit
        && pilot
            .skill_levels
            .keys()
            .all(|&skill| matches!(skill, 26254 | 26261)))
        || (tackle_fit
            && pilot
                .skill_levels
                .keys()
                .all(|&skill| matches!(skill, 3435 | 3454)))
}

#[cfg(feature = "mcp-preview")]
fn check_captured_fit(fit: &Fit) -> Result<(), EvaluationError> {
    let modules = [
        (12274, 0, ModuleState::Online, None),
        (2046, 1, ModuleState::Online, None),
        (439, 0, ModuleState::Active, None),
        (399, 1, ModuleState::Active, None),
        (1195, 2, ModuleState::Online, None),
        (377, 3, ModuleState::Online, None),
        (499, 0, ModuleState::Active, Some(210)),
        (499, 1, ModuleState::Active, Some(210)),
        (499, 2, ModuleState::Active, Some(210)),
        (499, 3, ModuleState::Active, Some(210)),
    ];
    if fit.ship_type_id == refine_data::KESTREL
        && fit.modules.len() == modules.len()
        && fit.modules.iter().zip(modules).enumerate().all(
            |(index, (module, (type_id, slot_index, state, charge)))| {
                module.type_id == type_id
                    && module.slot_index == Some(slot_index)
                    && module.state == Some(state)
                    && (module.charge_type_id == charge
                        || (index == 6 && module.charge_type_id == Some(211)))
            },
        )
    {
        Ok(())
    } else {
        Err(EvaluationError::new(
            "unsupported_captured_fit",
            "fit.modules",
            "Captured comparison covers the qualified Kestrel loadout and its first launcher charge variant.",
        ))
    }
}

fn check_scenario(
    scenario: &Scenario,
    captured: bool,
    local: bool,
) -> Result<SkillLevel, EvaluationError> {
    if local {
        for (&id, &level) in &scenario.pilot.skill_levels {
            SkillLevel::from_i32_checked(i32::from(level)).map_err(|error| {
                EvaluationError::new(
                    "invalid_skill_level",
                    format!("scenario.pilot.skill_levels.{id}"),
                    error.to_string(),
                )
            })?;
        }
    }
    for (unsupported, code, field, detail) in [
        (
            !local && scenario.factor_reload,
            "unsupported_reload",
            "factor_reload",
            "the qualified paper damage uses reload off",
        ),
        (
            !scenario.projected_modules.is_empty(),
            "unsupported_projection",
            "projected_modules",
            "the qualified comparison uses local fits",
        ),
        (
            scenario.capacitor_trace.is_some(),
            "unsupported_capacitor_trace",
            "capacitor_trace",
            "the qualified comparison covers fitting and paper damage",
        ),
        (
            scenario.spool.kind != SpoolKind::SpoolScale
                || scenario.spool.amount != 1.0
                || scenario.spool.force,
            "unsupported_spool",
            "spool",
            "the qualified comparison uses default spool",
        ),
        (
            !local && !captured && !scenario.pilot.skill_levels.is_empty(),
            "unsupported_pilot",
            "pilot.skill_levels",
            "the qualified pilots are All 0 and All 5",
        ),
        (
            scenario.system_security != SystemSecurity::Nullsec
                && !(local && scenario.system_security == SystemSecurity::Hisec),
            "unsupported_system_security",
            "system_security",
            if local {
                "The local comparison supports hisec and nullsec"
            } else {
                "the qualified comparison uses nullsec"
            },
        ),
    ] {
        if unsupported {
            return Err(EvaluationError::new(
                code,
                format!("scenario.{field}"),
                detail,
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
    let level = scenario.pilot.default_skill_level;
    if !local && !captured && (1..=4).contains(&level) {
        return Err(EvaluationError::new(
            "unsupported_pilot",
            "scenario.pilot.default_skill_level",
            "the qualified pilots are All 0 and All 5",
        ));
    }
    SkillLevel::from_i32_checked(i32::from(level)).map_err(|error| {
        EvaluationError::new(
            "invalid_skill_level",
            "scenario.pilot.default_skill_level",
            error.to_string(),
        )
    })
}

fn add_module(
    fit: &mut RefineFit<'_>,
    index: usize,
    module: &Module,
    occupied: &mut BTreeSet<(Slot, u32)>,
    local: bool,
    caracal_family: bool,
    catalog: Option<refine_data::CatalogModule>,
) -> Result<(ResolvedModule, refine_core::ItemId), EvaluationError> {
    let field = |name| format!("fit.modules[{index}].{name}");
    for (unsupported, code, name) in [
        (
            module.range_m.is_some(),
            "unsupported_module_range",
            "range_m",
        ),
        (module.spool.is_some(), "unsupported_module_spool", "spool"),
        (
            module.mutation.is_some(),
            "unsupported_mutation",
            "mutation",
        ),
    ] {
        if unsupported {
            return Err(EvaluationError::new(
                code,
                field(name),
                "outside the qualified Kestrel workflow",
            ));
        }
    }
    if local
        && (refine_data::is_local_rig(module.type_id)
            || catalog.is_some_and(|spec| spec.rack == 2663))
    {
        if module.charge_type_id.is_some() {
            return Err(EvaluationError::new(
                "incompatible_charge",
                field("charge_type_id"),
                "This rig cannot load a charge",
            ));
        }
        if module.slot_index.is_some() {
            return Err(EvaluationError::new(
                "unsupported_rig_position",
                field("slot_index"),
                "Rigs use their order in the fit",
            ));
        }
        let state = module.state.unwrap_or(ModuleState::Online);
        if matches!(state, ModuleState::Active | ModuleState::Overheated) {
            return Err(EvaluationError::new(
                "invalid_module_state",
                field("state"),
                "This rig supports offline and online states",
            ));
        }
        let slot_index = occupied
            .range((Slot::Rig, 0)..=(Slot::Rig, u32::MAX))
            .next_back()
            .map_or(0, |&(_, previous)| previous + 1);
        let mut rig = fit.add_rig(item_id(module.type_id));
        rig.set_state(state == ModuleState::Online);
        occupied.insert((Slot::Rig, slot_index));
        return Ok((
            ResolvedModule {
                type_id: from_item_id(rig.get_type_id())?,
                charge_type_id: None,
                slot: Slot::Rig,
                slot_index: Some(slot_index),
                state,
            },
            rig.get_item_id(),
        ));
    }
    if catalog.is_some_and(|spec| spec.rack == 3772) {
        if module.charge_type_id.is_some() {
            return Err(EvaluationError::new(
                "incompatible_charge",
                field("charge_type_id"),
                "This subsystem cannot load a charge",
            ));
        }
        if module.slot_index.is_some() {
            return Err(EvaluationError::new(
                "unsupported_subsystem_position",
                field("slot_index"),
                "Subsystems use their order in the fit",
            ));
        }
        let state = module.state.unwrap_or(ModuleState::Online);
        if matches!(state, ModuleState::Active | ModuleState::Overheated) {
            return Err(EvaluationError::new(
                "invalid_module_state",
                field("state"),
                "This subsystem supports offline and online states",
            ));
        }
        let slot_index = occupied
            .range((Slot::Subsystem, 0)..=(Slot::Subsystem, u32::MAX))
            .next_back()
            .map_or(0, |&(_, previous)| previous + 1);
        let mut subsystem = fit.add_subsystem(item_id(module.type_id));
        subsystem.set_state(state == ModuleState::Online);
        occupied.insert((Slot::Subsystem, slot_index));
        return Ok((
            ResolvedModule {
                type_id: from_item_id(subsystem.get_type_id())?,
                charge_type_id: None,
                slot: Slot::Subsystem,
                slot_index: Some(slot_index),
                state,
            },
            subsystem.get_item_id(),
        ));
    }
    let support = refine_data::find_module(module.type_id, local);
    let rack = support
        .map(|module| module.rack)
        .or_else(|| match catalog?.rack {
            11 => Some(ModRack::Low),
            12 => Some(ModRack::High),
            13 => Some(ModRack::Mid),
            _ => None,
        })
        .ok_or_else(|| {
            if !local
                && refine_data::PASSIVE_HULL_MODULES
                    .iter()
                    .any(|spec| spec.id == module.type_id)
            {
                return EvaluationError::new(
                    "unsupported_fit_shape",
                    "fit.modules",
                    "This fit uses an equipment family outside the qualified preview",
                );
            }
            EvaluationError::new(
                "unsupported_module",
                field("type_id"),
                format!(
                    "type {} is outside the qualified Kestrel workflow",
                    module.type_id
                ),
            )
        })?;
    let slot = refine_data::slot_for_rack(rack);
    let has_active = support
        .map(|spec| spec.has_active_state)
        .or_else(|| catalog.map(|spec| spec.active))
        .unwrap_or(false);
    if let Some(charge) = module.charge_type_id
        && catalog.is_none()
        && !(support.is_some_and(|spec| spec.charges.contains(&charge))
            || (local
                && module.type_id == 499
                && refine_data::LOCAL_LIGHT_CHARGES.contains(&charge))
            || (caracal_family && module.type_id == 10629 && charge == refine_data::MJOLNIR_ROCKET))
    {
        let incompatible = local
            && (charge == 222
                || module.type_id == 21096
                || (matches!(module.type_id, 2083 | 17938)
                    && refine_data::LOCAL_LIGHT_CHARGES.contains(&charge)));
        return Err(EvaluationError::new(
            if incompatible {
                "incompatible_charge"
            } else {
                "unsupported_charge"
            },
            field("charge_type_id"),
            if incompatible {
                format!(
                    "Charge {charge} is incompatible with module {}",
                    module.type_id
                )
            } else {
                format!(
                    "charge {charge} on module {} is outside the qualified workflow",
                    module.type_id
                )
            },
        ));
    }
    let state = match module.state.unwrap_or(if has_active {
        ModuleState::Active
    } else {
        ModuleState::Online
    }) {
        ModuleState::Offline => RefineState::Offline,
        ModuleState::Online => RefineState::Online,
        ModuleState::Active if !has_active => {
            return Err(EvaluationError::new(
                "invalid_module_state",
                field("state"),
                "this module has no active state",
            ));
        }
        ModuleState::Overheated if local && has_active => RefineState::Overload,
        ModuleState::Overheated => {
            return Err(EvaluationError::new(
                if local {
                    "invalid_module_state"
                } else {
                    "unsupported_module_state"
                },
                field("state"),
                if local {
                    "This module does not support heat"
                } else {
                    "the qualified comparison uses unheated modules"
                },
            ));
        }
        ModuleState::Active => RefineState::Active,
    };
    let mode = match module.slot_index {
        Some(pos) => {
            if occupied.contains(&(slot, pos)) {
                return Err(EvaluationError::new(
                    "duplicate_slot",
                    field("slot_index"),
                    format!("{slot:?} slot {pos} already has a module"),
                ));
            }
            let pos = RackPos::from_usize_checked(pos as usize).map_err(|error| {
                EvaluationError::new("invalid_slot_index", field("slot_index"), error.to_string())
            })?;
            AddMode::Replace(pos)
        }
        None => AddMode::Append,
    };
    let mut resolved = fit
        .add_module(rack, mode, item_id(module.type_id), state)
        .map_err(|error| engine_error(field("slot_index"), error))?;
    let slot_index = resolved.get_pos().into_usize() as u32;
    occupied.insert((slot, slot_index));
    let charge_type_id = if let Some(id) = module.charge_type_id {
        let charge_size = refine_data::aid(128);
        let required_size = resolved
            .get_attr(&charge_size)
            .map_or(0.0, |entry| entry.modified.into_f64());
        let mut charge = resolved.set_charge_type_id(item_id(id));
        if catalog.is_some()
            && required_size > 0.0
            && charge
                .get_attr(&charge_size)
                .map_or(0.0, |entry| entry.modified.into_f64())
                != required_size
        {
            return Err(EvaluationError::new(
                "incompatible_charge",
                field("charge_type_id"),
                "The loaded charge has the wrong size",
            ));
        }
        Some(from_item_id(charge.get_type_id())?)
    } else {
        None
    };
    let state = match resolved.get_state() {
        RefineState::Offline => ModuleState::Offline,
        RefineState::Online => ModuleState::Online,
        RefineState::Active => ModuleState::Active,
        RefineState::Overload if local => ModuleState::Overheated,
        RefineState::Overload | RefineState::Disabled => {
            return Err(engine_error(
                field("state"),
                "Refine returned an unexpected state",
            ));
        }
    };
    let id = resolved.get_item_id();
    Ok((
        ResolvedModule {
            type_id: from_item_id(resolved.get_type_id())?,
            charge_type_id,
            slot: refine_data::slot_for_rack(resolved.get_rack()),
            slot_index: Some(slot_index),
            state,
        },
        id,
    ))
}

fn from_item_id(id: ItemTypeId) -> Result<TypeId, EvaluationError> {
    TypeId::try_from(id.into_i32()).map_err(|error| engine_error("fit", error))
}

fn engine_error(field: impl Into<String>, detail: impl ToString) -> EvaluationError {
    EvaluationError::new("refine_engine_error", field, detail.to_string())
}

fn paper_damage(damage: StatDmgEntry, _field: &str) -> Result<Damage, EvaluationError> {
    let [em, thermal, kinetic, explosive] =
        [damage.em, damage.thermal, damage.kinetic, damage.explosive].map(|value| value.into_f64());
    Ok(Damage {
        em,
        thermal,
        kinetic,
        explosive,
        pure: damage.breacher.absolute_max.into_f64(),
        total: em + thermal + kinetic + explosive + damage.breacher.absolute_max.into_f64(),
    })
}

#[cfg(test)]
mod passive_hull_mobility_tests {
    use super::*;

    // Pyfa pinned-source probe: tools/pyfa_passive_hull_fixtures.py and
    // the recorded passive-hulls results. Agility is the modified dogma attribute.
    #[test]
    #[ignore = "requires the pinned Pyfa eve.db"]
    fn passive_hull_speed_and_inertia_match_pinned_pyfa() {
        let db = std::env::var_os("RUFA_EVE_DB").expect("set RUFA_EVE_DB");
        let evaluator = RefineEvaluator::open_local(db).unwrap();
        let root = std::env::var_os("RUFA_FIXTURES").map_or_else(
            || std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../fixtures"),
            std::path::PathBuf::from,
        );
        let fixture = std::fs::read_to_string(
            root.join("expected/pyfa-v2.70.0/passive-hulls/passive-hulls.jsonl"),
        )
        .unwrap();
        let rows: Vec<serde_json::Value> = fixture
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let cases = [
            (1317, ModuleState::Offline),
            (1317, ModuleState::Online),
            (2603, ModuleState::Offline),
            (2603, ModuleState::Online),
        ];
        for (module_type, state) in cases {
            let state_name = match state {
                ModuleState::Offline => "offline",
                ModuleState::Online => "online",
                _ => unreachable!(),
            };
            let case_id = format!("passive-602-{module_type}-{state_name}");
            let expected = &rows.iter().find(|row| row["id"] == case_id).unwrap()["expected"];
            let expected_speed = expected["speed_m_per_s"].as_f64().unwrap();
            let expected_agility = expected["agility"].as_f64().unwrap();
            let mut sol = SolOwned::new(&evaluator.source);
            sol.set_sec_zone(SecZone::HiSec(SecZoneCorruption::None));
            let mut fit = sol.add_fit();
            fit.set_ship(item_id(refine_data::KESTREL), None, None);
            fit.set_character(item_id(refine_data::LOCAL_CHARACTER));
            for id in evaluator.skills.iter().copied().chain(
                [3327, 3453, 3394]
                    .into_iter()
                    .filter(|id| evaluator.skills.binary_search(id).is_err()),
            ) {
                fit.add_skill(item_id(id), SkillLevel::from_i32_checked(5).unwrap())
                    .unwrap();
            }
            let module: Module =
                serde_json::from_value(serde_json::json!({"type_id":module_type,"state":state}))
                    .unwrap();
            add_module(
                &mut fit,
                0,
                &module,
                &mut BTreeSet::new(),
                true,
                false,
                None,
            )
            .unwrap();
            let speed = fit.stats().get_stat_speed().unwrap().into_f64();
            let agility = fit
                .get_ship()
                .unwrap()
                .get_attr(&refine_data::aid(70))
                .unwrap()
                .modified
                .into_f64();
            assert!(
                (speed - expected_speed).abs() < 1e-8,
                "type {module_type} {state:?}: speed {speed}"
            );
            assert!(
                (agility - expected_agility).abs() < 1e-8,
                "type {module_type} {state:?}: agility {agility}"
            );
        }
    }
}
