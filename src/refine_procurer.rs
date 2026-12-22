//! Qualified Procurer mining configurations from pinned Pyfa.
use crate::TypeId;

const STRIP_MINER: TypeId = 17_482;
const MODULATED_STRIP_MINER: TypeId = 17_912;
const MINING_UPGRADE: TypeId = 22_542;
const MINING_DRONE: TypeId = 10_246;
const CRYSTALS: &[TypeId] = &[60_276, 60_279, 60_280];
pub(crate) const PROCURER: TypeId = 17_480;
const SKILLS: &[TypeId] = &[
    3_386, 3_410, 3_438, 3_442, 17_940, 22_578, 60_377,
    90_727, // Mining Precision, critical chance
    90_728, // Mining Exploitation, critical yield
];

pub(crate) fn catalog_types() -> impl Iterator<Item = TypeId> {
    [
        PROCURER,
        STRIP_MINER,
        MODULATED_STRIP_MINER,
        MINING_UPGRADE,
        MINING_DRONE,
    ]
    .into_iter()
    .chain(CRYSTALS.iter().copied())
    .chain(SKILLS.iter().copied())
}

#[cfg(feature = "mcp-preview")]
mod mining {
    use std::collections::BTreeSet;

    use refine_core::{
        ItemCommon, Lender, ModuleRack, SecZone, SecZoneCorruption, SkillLevel,
        stats::{StatMiningEntry, StatMiningItemKinds, StatMiningResourceKind},
    };
    use schemars::JsonSchema;
    use serde::Serialize;

    use crate::{
        EvaluationError, Fit, Pilot, TypeId,
        refine_data::{CatalogModule, ModuleSupport, aid, find_module, item_id},
        refine_drones,
        refine_evaluation::{add_module, engine_error},
    };

    use super::*;

    static MODULATED_SUPPORT: ModuleSupport =
        ModuleSupport::new(MODULATED_STRIP_MINER, ModuleRack::High, true, CRYSTALS);

    pub(crate) fn module_support(type_id: TypeId) -> Option<&'static ModuleSupport> {
        match type_id {
            MODULATED_STRIP_MINER => Some(&MODULATED_SUPPORT),
            STRIP_MINER | MINING_UPGRADE => find_module(type_id, true),
            _ => None,
        }
    }

    pub(crate) fn check_pilot(pilot: &Pilot) -> Result<(), EvaluationError> {
        if pilot.default_skill_level != 5 || !pilot.skill_levels.is_empty() {
            return Err(EvaluationError::new(
                "unsupported_mining_pilot",
                "pilot",
                "Use All 5 with no skill overrides for Procurer mining.",
            ));
        }
        Ok(())
    }

    pub(crate) fn check_fit(fit: &Fit) -> Result<(), EvaluationError> {
        let unsupported = |field: &str, detail: &str| {
            EvaluationError::new("unsupported_mining_fit", field, detail)
        };
        if fit.ship_type_id != PROCURER {
            return Err(unsupported(
                "fit.ship_type_id",
                "Use a Procurer (17480) for mining metrics.",
            ));
        }
        if let Some(field) = fit.unsupported_equipment(true) {
            return Err(unsupported(
                &format!("fit.{field}"),
                "Use a Procurer with the supported miner, upgrade and drones.",
            ));
        }
        if fit.mode_type_id.is_some() || !fit.cargo.is_empty() {
            return Err(unsupported(
                "fit",
                "Use the qualified Procurer with no mode or cargo.",
            ));
        }
        if !matches!(fit.modules.len(), 1 | 2) {
            return Err(unsupported(
                "fit.modules",
                "Fit one of the qualified strip miner configurations.",
            ));
        }
        let mut strip = false;
        let mut modulated = false;
        let mut upgrade = false;
        for (index, module) in fit.modules.iter().enumerate() {
            let at = |field: &str, detail: &str| {
                unsupported(&format!("fit.modules[{index}].{field}"), detail)
            };
            let supported = module_support(module.type_id).ok_or_else(|| {
                at(
                    "type_id",
                    "Use Strip Miner I, Mining Laser Upgrade I or Modulated Strip Miner II.",
                )
            })?;
            let equipped = match module.type_id {
                STRIP_MINER => &mut strip,
                MODULATED_STRIP_MINER => &mut modulated,
                _ => &mut upgrade,
            };
            if std::mem::replace(equipped, true) {
                return Err(at("type_id", "Fit at most one of each supported module."));
            }
            if module.slot_index.is_some_and(|index| index != 0) {
                return Err(at("slot_index", "Use slot zero in each fitted rack."));
            }
            if module
                .state
                .is_some_and(|state| state != supported.default_state())
            {
                return Err(at(
                    "state",
                    "Activate the miner and bring the upgrade online.",
                ));
            }
            if module
                .charge_type_id
                .is_some_and(|id| !supported.charges.contains(&id))
            {
                return Err(at(
                    "charge_type_id",
                    "Only Modulated Strip Miner II accepts the three Simple Asteroid Mining Crystal I variants.",
                ));
            }
            if module.range_m.is_some() || module.spool.is_some() || module.mutation.is_some() {
                return Err(unsupported(
                    &format!("fit.modules[{index}]"),
                    "Use an unmodified local module.",
                ));
            }
        }
        if modulated && !strip && !upgrade && fit.drones.is_empty() {
            return Ok(());
        }
        if !strip || !upgrade || modulated {
            return Err(unsupported(
                "fit.modules",
                "Use Strip Miner I with Mining Laser Upgrade I, or Modulated Strip Miner II alone.",
            ));
        }
        if !(1..=2).contains(&fit.drones.len())
            || fit.drones.iter().any(|stack| {
                stack.type_id != MINING_DRONE
                    || stack.mutation.is_some()
                    || !(1..=5).contains(&stack.quantity)
                    || stack.active_quantity > stack.quantity
            })
            || fit.drones.iter().map(|stack| stack.quantity).sum::<u32>() != 5
        {
            return Err(unsupported(
                "fit.drones",
                "Carry five Mining Drone I in one or two stacks with a valid active quantity in each.",
            ));
        }
        Ok(())
    }

    #[derive(Clone, Debug, JsonSchema, Serialize)]
    pub struct MiningMetrics {
        pub mining: MiningEvaluation,
    }

    #[derive(Clone, Debug, JsonSchema, Serialize)]
    pub struct MiningEvaluation {
        pub miner: OreRate,
        pub drone: OreRate,
        pub total: OreRate,
        pub modules: [MiningModule; 1],
    }

    #[derive(Clone, Debug, JsonSchema, Serialize)]
    pub struct OreRate {
        yield_m3_per_s: f64,
        asteroid_drain_m3_per_s: f64,
    }

    impl From<StatMiningEntry> for OreRate {
        fn from(ore: StatMiningEntry) -> Self {
            Self {
                yield_m3_per_s: ore.yield_.into_f64(),
                asteroid_drain_m3_per_s: ore.drain.into_f64(),
            }
        }
    }

    #[derive(Clone, Debug, JsonSchema, Serialize)]
    pub struct MiningModule {
        type_id: TypeId,
        slot_index: u32,
        cycle_ms: f64,
        residue_chance_pct: f64,
        residue_volume_multiplier: f64,
    }

    /// The caller checks the fitting scope and pilot before scheduling the native evaluation.
    pub(crate) fn evaluate(
        source: &crate::refine_data::FittingSource,
        input: &Fit,
    ) -> Result<MiningMetrics, EvaluationError> {
        let mut sol = source.compatible();
        sol.set_sec_zone(SecZone::HiSec(SecZoneCorruption::None));
        let mut fit = sol.add_fit();
        fit.set_ship(item_id(PROCURER), None, None);
        fit.set_character(item_id(crate::refine_data::LOCAL_CHARACTER));
        let level = SkillLevel::from_i32_checked(5).expect("validated All 5");
        for &skill in SKILLS {
            fit.add_skill(item_id(skill), level)
                .map_err(|error| engine_error("pilot", error))?;
        }
        let mut occupied = BTreeSet::new();
        for (index, module) in input.modules.iter().enumerate() {
            let catalog = (module.type_id == MODULATED_STRIP_MINER).then_some(CatalogModule {
                rack: 12,
                active: true,
            });
            add_module(&mut fit, index, module, &mut occupied, true, false, catalog)?;
        }
        // Pyfa's mining readout uses the complete size of each stack that has
        // any active drones. Only this ephemeral stat fit projects those states.
        let mut mining_drones = input.drones.clone();
        for stack in &mut mining_drones {
            if stack.active_quantity > 0 {
                stack.active_quantity = stack.quantity;
            }
        }
        refine_drones::add(&mut fit, &mining_drones, None)?;
        let mut mining = |kind| -> OreRate {
            fit.stats()
                .get_stat_mps(kind, Default::default(), StatMiningResourceKind::Regular)
                .ore
                .into()
        };
        let miner = mining(StatMiningItemKinds::new(false).with_module(true));
        let drone = mining(StatMiningItemKinds::new(false).with_minion(true));
        let total = OreRate {
            yield_m3_per_s: miner.yield_m3_per_s + drone.yield_m3_per_s,
            asteroid_drain_m3_per_s: miner.asteroid_drain_m3_per_s + drone.asteroid_drain_m3_per_s,
        };
        let mut rack = fit.iter_modules(ModuleRack::High);
        let mut module = rack.next().expect("checked miner occupies high slot zero");
        let type_id = if input
            .modules
            .iter()
            .any(|row| row.type_id == MODULATED_STRIP_MINER)
        {
            MODULATED_STRIP_MINER
        } else {
            STRIP_MINER
        };
        let mut attr = |id| {
            module
                .get_attr(&aid(id))
                .map(|entry| entry.modified.into_f64())
                .map_err(|error| engine_error("fit.modules", error))
        };
        Ok(MiningMetrics {
            mining: MiningEvaluation {
                miner,
                drone,
                total,
                modules: [MiningModule {
                    type_id,
                    slot_index: 0,
                    cycle_ms: attr(73)?,
                    residue_chance_pct: attr(3154)?,
                    residue_volume_multiplier: attr(3153)?,
                }],
            },
        })
    }
}

#[cfg(feature = "mcp-preview")]
pub(crate) use mining::*;
