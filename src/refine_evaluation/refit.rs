//! Refit ordinary racks on a private, previously solved system. Every solve
//! repeats the input guards, Refine validation and measurement. Incompatible
//! layouts go through the full builder, as do all projections and simulations.

use std::{
    collections::{BTreeSet, HashSet, VecDeque},
    sync::Mutex,
};

use refine_core::{FitId, ItemCommon, ItemId, Lender, SkillLevel, SolOwned};

use super::{
    EvaluationError, Fit, Module, RefineFit, ResolvedModule, TypeId, from_item_id, refine_data,
    skill_level,
};
use crate::{DroneStack, FitImplant, Pilot};

// One ready system per active worker at most. Periodically retire even a
// popular layout, bounding the item IDs and internal history it can accrue.
const MAX_READY: usize = 4;
const MAX_USES: usize = 256;

#[derive(Default)]
pub(super) struct Pool(Mutex<VecDeque<(Box<SolOwned>, Installed)>>);

pub(super) struct Layout<'a> {
    pub fit: &'a Fit,
    pub pilot: &'a Pilot,
    pub skills: &'a [TypeId],
    pub extra: &'a BTreeSet<TypeId>,
    pub rocket_family: bool,
    pub fighter_reload: bool,
    pub local: bool,
}

impl Layout<'_> {
    pub fn ordinary(&self) -> bool {
        let fit = self.fit;
        !(fit.modules.is_empty() && fit.drones.is_empty() && fit.fighters.is_empty())
            && fit.modules.len() <= 64
            // Keep large bays and mutated items out of the retained systems.
            && fit.drones.iter().all(|row| row.mutation.is_none())
            && fit.drones.iter().map(|row| u64::from(row.quantity)).sum::<u64>() <= 32
            && fit.boosters.is_empty()
            && fit.mode_type_id.is_none()
            && fit.implants.len() <= 16
            && fit.modules.iter().all(|m| {
                m.range_m.is_none()
                    && m.spool.is_none()
                    && m.mutation.is_none()
                    && refine_data::find_module(m.type_id, self.local).is_some()
            })
    }
}

pub(super) struct Installed {
    pub fit_id: FitId,
    pub skills: HashSet<ItemId>,
    pub modules: Vec<InstalledModule>,
    pub uses: usize,
    hull: TypeId,
    rocket_family: bool,
    fighter_reload: bool,
    had_fighters: bool,
    drones: Vec<DroneStack>,
    selected: Vec<TypeId>,
    extra: BTreeSet<TypeId>,
    preset: Option<u8>,
    implants: Vec<FitImplant>,
}

pub(super) struct InstalledModule {
    pub requested: Module,
    pub resolved: ResolvedModule,
    pub id: ItemId,
}

impl Installed {
    fn matches(&self, layout: &Layout<'_>) -> bool {
        self.hull == layout.fit.ship_type_id
            && self.rocket_family == layout.rocket_family
            && self.fighter_reload == layout.fighter_reload
            && self.selected == layout.skills
            && self.extra == *layout.extra
            && self.modules.len() == layout.fit.modules.len()
            && self
                .modules
                .iter()
                .zip(&layout.fit.modules)
                .all(|(old, new)| {
                    old.requested.slot_index == new.slot_index
                        && (old.requested.type_id == new.type_id
                            || refine_data::find_module(new.type_id, layout.local).is_some_and(
                                |spec| refine_data::slot_for_rack(spec.rack) == old.resolved.slot,
                            ))
                })
    }

    pub fn update_pilot(
        &self,
        fit: &mut RefineFit<'_>,
        pilot: &Pilot,
        default: SkillLevel,
    ) -> Result<(), EvaluationError> {
        if pilot.skill_levels.is_empty() && self.preset == Some(pilot.default_skill_level) {
            return Ok(());
        }
        // The system already holds the previous levels. Visit only the skills
        // selected for this ship, even when a saved character supplies them all.
        let mut skills = fit.iter_skills();
        while let Some(mut skill) = skills.next() {
            let level = skill_level(pilot, from_item_id(skill.get_type_id())?, default)?;
            if skill.get_level() != level {
                skill.set_level(level);
            }
        }
        Ok(())
    }

    // Return true if the caller must install drones. Recreate squadrons
    // in input order so each effective ability is read from the right row.
    pub fn prepare_bays(&self, fit: &mut RefineFit<'_>, drones: &[DroneStack]) -> bool {
        if self.had_fighters {
            let mut old = fit.iter_fighters();
            while let Some(fighter) = old.next() {
                fighter.remove();
            }
        }
        if self.drones == drones {
            return false;
        }
        let mut old = fit.iter_drones();
        while let Some(drone) = old.next() {
            drone.remove();
        }
        true
    }

    pub fn refresh_implants(&self, fit: &mut RefineFit<'_>, implants: &[FitImplant]) -> bool {
        if self.implants == implants {
            return false;
        }
        let mut old = fit.iter_implants();
        while let Some(implant) = old.next() {
            implant.remove();
        }
        true
    }
}

impl Pool {
    // Move the system out under the lock. No shared mutation and no return
    // on errors or unwinding, including partially applied module changes.
    pub fn take(&self, layout: &Layout<'_>) -> Option<(Box<SolOwned>, Installed)> {
        let mut ready = self.0.lock().unwrap();
        let index = ready.iter().position(|(_, state)| state.matches(layout))?;
        ready.remove(index)
    }

    pub fn keep(
        &self,
        layout: Layout<'_>,
        sol: Box<SolOwned>,
        fit_id: FitId,
        skills: HashSet<ItemId>,
        modules: (&[ResolvedModule], Vec<ItemId>),
        uses: usize,
    ) {
        if uses >= MAX_USES {
            return;
        }
        let (resolved, ids) = modules;
        let modules = layout
            .fit
            .modules
            .iter()
            .zip(resolved)
            .zip(ids)
            .map(|((requested, resolved), id)| InstalledModule {
                requested: requested.clone(),
                resolved: resolved.clone(),
                id,
            })
            .collect();
        let state = Installed {
            fit_id,
            skills,
            modules,
            uses,
            hull: layout.fit.ship_type_id,
            rocket_family: layout.rocket_family,
            fighter_reload: layout.fighter_reload,
            had_fighters: !layout.fit.fighters.is_empty(),
            drones: layout.fit.drones.clone(),
            selected: layout.skills.to_owned(),
            extra: layout.extra.clone(),
            preset: layout
                .pilot
                .skill_levels
                .is_empty()
                .then_some(layout.pilot.default_skill_level),
            implants: layout.fit.implants.clone(),
        };
        let mut ready = self.0.lock().unwrap();
        let retired = (ready.len() == MAX_READY).then(|| ready.pop_back());
        ready.push_front((sol, state));
        drop(ready);
        drop(retired);
    }
}
