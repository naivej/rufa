//! Refit ordinary racks on a private, previously solved system. Every solve
//! repeats the input guards, Refine validation and measurement. Incompatible
//! layouts go through the full builder, as do all projections and simulations.

use std::{
    collections::{BTreeSet, HashSet, VecDeque},
    sync::Mutex,
};

use refine_core::{FitId, ItemCommon, ItemId, Lender, SkillLevel, SolOwned};

use super::{
    EvaluationError, Fit, Module, RefineFit, ResolvedModule, TypeId, engine_error, from_item_id,
    refine_data, skill_level,
};
use crate::{DroneStack, FitImplant, Pilot};

// One ready system per active worker at most. Periodically retire even a
// popular layout, bounding the item IDs and internal history it can accrue.
const MAX_READY: usize = 4;
pub(super) const MAX_USES: usize = 256;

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
    // Only a bare fitting has no installed effects or extra skill family
    // to reconcile when replacing the ship. Cargo is measured separately.
    fn bare(&self) -> bool {
        self.local
            && self.fit.modules.is_empty()
            && self.fit.drones.is_empty()
            && self.fit.fighters.is_empty()
            && self.fit.implants.is_empty()
            && self.extra.is_empty()
            && !self.fighter_reload
            && !self.rocket_family
    }

    pub fn ordinary(&self) -> bool {
        let fit = self.fit;
        (self.bare() || !fit.modules.is_empty() || !fit.drones.is_empty() || !fit.fighters.is_empty())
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
    modules: Vec<InstalledModule>,
    pub uses: usize,
    hull: TypeId,
    bare: bool,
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
    }

    pub fn prepare_modules(
        &mut self,
        sol: &mut SolOwned,
        layout: &Layout<'_>,
    ) -> Result<(), EvaluationError> {
        // As long as the rack and slot choices match, each implicit position
        // resolves exactly as before. After that prefix, appends depend on
        // every preceding slot. Only an explicitly numbered rack can keep
        // matching items further down the list.
        let keep = self
            .modules
            .iter()
            .zip(&layout.fit.modules)
            .take_while(|(old, new)| {
                old.requested.slot_index == new.slot_index
                    && (old.requested.type_id == new.type_id
                        || refine_data::find_module(new.type_id, layout.local).is_some_and(
                            |spec| refine_data::slot_for_rack(spec.rack) == old.resolved.slot,
                        ))
            })
            .count();
        let rest = &layout.fit.modules[keep..];
        let numbered = rest.iter().all(|m| m.slot_index.is_some());
        for i in (keep..self.modules.len()).rev() {
            if numbered && rest.contains(&self.modules[i].requested) {
                continue;
            }
            let removed = self.modules.swap_remove(i);
            sol.get_module(&removed.id)
                .map_err(|error| engine_error("fit.modules", error))?
                .remove(refine_core::RemoveMode::Free);
        }
        Ok(())
    }

    pub fn module(&self, index: usize, requested: &Module) -> Option<&InstalledModule> {
        if requested.slot_index.is_none() {
            return self.modules.get(index);
        }
        self.modules.iter().find(|old| old.requested == *requested)
    }

    pub fn prepare_pilot_and_hull(
        &mut self,
        fit: &mut RefineFit<'_>,
        layout: &Layout<'_>,
        default: SkillLevel,
    ) -> Result<(), EvaluationError> {
        if self.hull != layout.fit.ship_type_id {
            fit.set_ship(refine_data::item_id(layout.fit.ship_type_id), None, None);
        }
        let pilot = layout.pilot;
        let same_levels =
            pilot.skill_levels.is_empty() && self.preset == Some(pilot.default_skill_level);
        let changed = self.selected != layout.skills;
        if same_levels && !changed {
            return Ok(());
        }
        // Remove every skill excluded from the next hull before updating
        // the common levels. Only bare hulls can change selection.
        {
            let mut skills = fit.iter_skills();
            while let Some(mut skill) = skills.next() {
                let id = from_item_id(skill.get_type_id())?;
                if changed && layout.skills.binary_search(&id).is_err() {
                    self.skills.remove(&skill.get_item_id());
                    skill.remove();
                } else if !same_levels {
                    let level = skill_level(pilot, id, default)?;
                    if skill.get_level() != level {
                        skill.set_level(level);
                    }
                }
            }
        }
        if changed {
            for &id in layout.skills {
                if self.selected.binary_search(&id).is_err() {
                    let level = skill_level(pilot, id, default)?;
                    let skill = fit
                        .add_skill(refine_data::item_id(id), level)
                        .map_err(|error| engine_error("scenario.pilot", error))?;
                    self.skills.insert(skill.get_item_id());
                }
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
        let index = ready
            .iter()
            .position(|(_, state)| state.matches(layout))
            .or_else(|| {
                ready
                    .iter()
                    .position(|(_, state)| state.bare && layout.bare())
            })?;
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
            bare: layout.bare(),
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
