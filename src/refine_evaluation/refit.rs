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
use crate::{FitImplant, Pilot};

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
    pub local: bool,
}

impl Layout<'_> {
    pub fn ordinary(&self) -> bool {
        let fit = self.fit;
        (1..=64).contains(&fit.modules.len())
            && fit.fighters.is_empty()
            && fit.drones.is_empty()
            && fit.boosters.is_empty()
            && fit.mode_type_id.is_none()
            && fit.implants.len() <= 16
            && self.pilot.skill_levels.len() <= 128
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
    pub module_ids: Vec<ItemId>,
    pub resolved: Vec<ResolvedModule>,
    pub uses: usize,
    hull: TypeId,
    rocket_family: bool,
    selected: Vec<TypeId>,
    extra: BTreeSet<TypeId>,
    pilot: Pilot,
    implants: Vec<FitImplant>,
    modules: Vec<Module>,
}

impl Installed {
    fn matches(&self, layout: &Layout<'_>) -> bool {
        self.hull == layout.fit.ship_type_id
            && self.rocket_family == layout.rocket_family
            && self.selected == layout.skills
            && self.extra == *layout.extra
            && self.modules.len() == layout.fit.modules.len()
            && self
                .modules
                .iter()
                .zip(&layout.fit.modules)
                .zip(&self.resolved)
                .all(|((old, new), installed)| {
                    old.slot_index == new.slot_index
                        && (old.type_id == new.type_id
                            || refine_data::find_module(new.type_id, layout.local).is_some_and(
                                |spec| refine_data::slot_for_rack(spec.rack) == installed.slot,
                            ))
                })
    }

    pub fn update_pilot(
        &self,
        fit: &mut RefineFit<'_>,
        pilot: &Pilot,
        default: SkillLevel,
    ) -> Result<(), EvaluationError> {
        if self.pilot != *pilot {
            let mut skills = fit.iter_skills();
            while let Some(mut skill) = skills.next() {
                let level = skill_level(pilot, from_item_id(skill.get_type_id())?, default)?;
                if skill.get_level() != level {
                    skill.set_level(level);
                }
            }
        }
        Ok(())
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

    pub fn unchanged(&self, index: usize, module: &Module) -> bool {
        self.modules[index] == *module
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
        let state = Installed {
            fit_id,
            skills,
            resolved: modules.0.to_owned(),
            module_ids: modules.1,
            uses,
            hull: layout.fit.ship_type_id,
            rocket_family: layout.rocket_family,
            selected: layout.skills.to_owned(),
            extra: layout.extra.clone(),
            pilot: layout.pilot.clone(),
            implants: layout.fit.implants.clone(),
            modules: layout.fit.modules.clone(),
        };
        let mut ready = self.0.lock().unwrap();
        let retired = (ready.len() == MAX_READY).then(|| ready.pop_back());
        ready.push_front((sol, state));
        drop(ready);
        drop(retired);
    }
}
