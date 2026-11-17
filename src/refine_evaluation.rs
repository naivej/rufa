use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    path::Path,
};

use refine_core::{
    AddMode, Fit as RefineFit, ItemCommon, ItemTypeId, ModuleState as RefineState,
    OptionExt::Enabled,
    RackPos, SecZone, SkillLevel, SolOwned, Src,
    stats::{StatCritOptions, StatDmgEntry, StatResource, StatSlot},
    val::{ValOptions, ValResult},
};

use crate::{
    CatalogError, Damage, Evaluation, EvaluationEngine, EvaluationError, Fit, Module, ModuleState,
    ResolvedModule, Resource, Scenario, Slot, SpoolKind, SystemSecurity, TypeId, catalog,
    refine_data::{self, item_id},
};

/// The Refine evaluator for the qualified local Kestrel workflow.
///
/// Open once for a verified game database. Each evaluation uses independent fit and pilot state.
pub struct RefineEvaluator {
    source: Src,
    skills: Vec<TypeId>,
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
        Ok(Self { source, skills })
    }

    pub fn check_metric(field: &str) -> Result<(), EvaluationError> {
        if Self::METRIC_FIELDS.contains(&field) {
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
        self.evaluate_with_pilot(fit, scenario, false)
    }
}

impl RefineEvaluator {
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
        self.evaluate_with_pilot(fit, scenario, true)
    }

    fn evaluate_with_pilot(
        &self,
        fit: &Fit,
        scenario: &Scenario,
        captured: bool,
    ) -> Result<Evaluation, EvaluationError> {
        let default_level = check_scenario(scenario, captured)?;
        if fit.ship_type_id != refine_data::KESTREL {
            return Err(EvaluationError::new(
                "unsupported_ship",
                "fit.ship_type_id",
                format!("type {} is outside the Kestrel workflow", fit.ship_type_id),
            ));
        }
        if fit.modules.len() > 10 {
            return Err(EvaluationError::new(
                "unsupported_fit_shape",
                "fit.modules",
                "the supported Kestrel has ten high, medium and low slots in total",
            ));
        }

        let mut sol = SolOwned::new(&self.source);
        sol.set_sec_zone(SecZone::NullSec);
        let mut calculation = sol.add_fit();
        calculation.set_ship(item_id(fit.ship_type_id), None, None);
        let skills = self
            .skills
            .iter()
            .map(|&id| {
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
        let mut fitted_per_rack = [0.0; Slot::Rig as usize + 1];
        for (index, module) in fit.modules.iter().enumerate() {
            let resolved = add_module(&mut calculation, index, module, &mut occupied)?;
            fitted_per_rack[resolved.slot as usize] += 1.0;
            modules.push(resolved);
        }

        let validation = calculation.validate_verbose(
            &ValOptions::with_override_capacity(false, 12)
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
                .with_module_state(Enabled),
        );
        if validation.not_loaded_item.is_failed() {
            return Err(engine_error(
                "fit",
                "Refine could not load a supported type",
            ));
        }
        if validation.module_state.is_failed() {
            return Err(engine_error(
                "fit.modules",
                "Refine could not apply a supported state",
            ));
        }
        if validation.max_group_fitted.is_failed()
            || validation.max_group_online.is_failed()
            || validation.max_group_active.is_failed()
            || validation.max_type_fitted.is_failed()
            || validation.high_slot_count.is_failed()
            || validation.mid_slot_count.is_failed()
            || validation.low_slot_count.is_failed()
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
        let fitting_issues = [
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
        let resources = [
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
            Default::default(),
            StatCritOptions::Exclude,
        );
        Ok(Evaluation {
            resources,
            modules,
            missing_skills,
            fitting_issues,
            paper_dps: paper_damage(damage.dps, "paper_dps")?,
            paper_volley_hp: paper_damage(damage.volley, "paper_volley_hp")?,
        })
    }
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

fn check_scenario(scenario: &Scenario, captured: bool) -> Result<SkillLevel, EvaluationError> {
    for (unsupported, code, field, detail) in [
        (
            scenario.factor_reload,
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
            !captured && !scenario.pilot.skill_levels.is_empty(),
            "unsupported_pilot",
            "pilot.skill_levels",
            "the qualified pilots are All 0 and All 5",
        ),
        (
            scenario.system_security != SystemSecurity::Nullsec,
            "unsupported_system_security",
            "system_security",
            "the qualified comparison uses nullsec",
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
    if !captured && (1..=4).contains(&level) {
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
) -> Result<ResolvedModule, EvaluationError> {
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
    let support = refine_data::MODULES
        .iter()
        .find(|spec| spec.id == module.type_id)
        .ok_or_else(|| {
            EvaluationError::new(
                "unsupported_module",
                field("type_id"),
                format!(
                    "type {} is outside the qualified Kestrel workflow",
                    module.type_id
                ),
            )
        })?;
    let rack = support.rack;
    let slot = support.slot();
    if let Some(charge) = module.charge_type_id
        && !support.charges.contains(&charge)
    {
        return Err(EvaluationError::new(
            "unsupported_charge",
            field("charge_type_id"),
            format!(
                "charge {charge} on module {} is outside the qualified workflow",
                module.type_id
            ),
        ));
    }
    let state = match module.state.unwrap_or_else(|| support.default_state()) {
        ModuleState::Offline => RefineState::Offline,
        ModuleState::Online => RefineState::Online,
        ModuleState::Active if !support.has_active_state => {
            return Err(EvaluationError::new(
                "invalid_module_state",
                field("state"),
                "this module has no active state",
            ));
        }
        ModuleState::Overheated => {
            return Err(EvaluationError::new(
                "unsupported_module_state",
                field("state"),
                "the qualified comparison uses unheated modules",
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
    let charge_type_id = module
        .charge_type_id
        .map(|id| from_item_id(resolved.set_charge_type_id(item_id(id)).get_type_id()))
        .transpose()?;
    let state = match resolved.get_state() {
        RefineState::Offline => ModuleState::Offline,
        RefineState::Online => ModuleState::Online,
        RefineState::Active => ModuleState::Active,
        RefineState::Overload | RefineState::Disabled => {
            return Err(engine_error(
                field("state"),
                "Refine returned an unexpected state",
            ));
        }
    };
    Ok(ResolvedModule {
        type_id: from_item_id(resolved.get_type_id())?,
        charge_type_id,
        slot: refine_data::slot_for_rack(resolved.get_rack()),
        slot_index: Some(slot_index),
        state,
    })
}

fn from_item_id(id: ItemTypeId) -> Result<TypeId, EvaluationError> {
    TypeId::try_from(id.into_i32()).map_err(|error| engine_error("fit", error))
}

fn engine_error(field: impl Into<String>, detail: impl ToString) -> EvaluationError {
    EvaluationError::new("refine_engine_error", field, detail.to_string())
}

fn paper_damage(damage: StatDmgEntry, field: &str) -> Result<Damage, EvaluationError> {
    if damage.breacher.absolute_max.into_f64() != 0.0
        || damage.breacher.relative_max.into_f64() != 0.0
    {
        return Err(engine_error(
            field,
            "unexpected breacher damage from a supported weapon",
        ));
    }
    let [em, thermal, kinetic, explosive] =
        [damage.em, damage.thermal, damage.kinetic, damage.explosive].map(|value| value.into_f64());
    Ok(Damage {
        em,
        thermal,
        kinetic,
        explosive,
        pure: 0.0,
        total: em + thermal + kinetic + explosive,
    })
}
