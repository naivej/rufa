//! Item restrictions Pyfa checks before placing a module during import.

use std::collections::{HashMap, HashSet};

use rusqlite::Connection;

use crate::{Slot, TypeId, catalog::CatalogError};

#[cfg_attr(test, derive(Default))]
pub(super) struct FittingRestrictions {
    hulls: HashMap<TypeId, Hull>,
    modules: HashMap<TypeId, RestrictedModule>,
    fitting_groups: HashMap<TypeId, u32>,
}

struct Hull {
    group: u32,
    rig_size: u32,
}

struct RestrictedModule {
    slot: Slot,
    group: u32,
    max_group_fitted: usize,
    rig_size: Option<u32>,
    ship_types: Vec<TypeId>,
    ship_groups: Vec<u32>,
}

pub(super) struct RejectedModule {
    pub slot: Slot,
    pub code: &'static str,
    pub detail: String,
}

impl FittingRestrictions {
    pub(super) fn load(db: &Connection, hull_ids: &[TypeId]) -> Result<Self, CatalogError> {
        let mut hull_query = db.prepare(
            "SELECT t.groupID, CAST(a.value AS INTEGER) FROM invtypes AS t
             JOIN dgmtypeattribs AS a ON a.typeID = t.typeID
             JOIN dgmattribs AS d USING (attributeID)
             WHERE t.typeID = ?1 AND d.attributeName = 'rigSize'",
        )?;
        let mut hulls = HashMap::with_capacity(hull_ids.len());
        for &id in hull_ids {
            let hull = hull_query.query_row([id], |row| {
                Ok(Hull {
                    group: row.get(0)?,
                    rig_size: row.get(1)?,
                })
            })?;
            hulls.insert(id, hull);
        }

        // Start from the module category and use the type and attribute indexes.
        let mut query = db.prepare(
            "SELECT t.typeID, d.attributeName, CAST(a.value AS INTEGER), e.effectName, t.groupID
             FROM invgroups AS g CROSS JOIN invtypes AS t ON t.groupID = g.groupID
             CROSS JOIN dgmtypeattribs AS a ON a.typeID = t.typeID
             CROSS JOIN dgmattribs AS d ON d.attributeID = a.attributeID
             CROSS JOIN dgmtypeeffects AS s ON s.typeID = t.typeID
             CROSS JOIN dgmeffects AS e ON e.effectID = s.effectID
             WHERE g.categoryID = 7 AND a.value IS NOT NULL
               AND a.attributeID IN (
                   SELECT attributeID FROM dgmattribs
                   WHERE attributeName IN ('rigSize', 'fitsToShipType', 'maxGroupFitted')
                   OR attributeName GLOB 'canFitShipGroup*' OR attributeName GLOB 'canFitShipType*'
               )
               AND e.effectName IN ('hiPower', 'medPower', 'loPower', 'rigSlot')",
        )?;
        let mut rows = query.query([])?;
        let mut modules = HashMap::new();
        while let Some(row) = rows.next()? {
            let id = row.get(0)?;
            let attribute: String = row.get(1)?;
            let value = row.get(2)?;
            let effect: String = row.get(3)?;
            let group = row.get(4)?;
            let slot = match effect.as_str() {
                "hiPower" => Slot::High,
                "medPower" => Slot::Med,
                "loPower" => Slot::Low,
                "rigSlot" => Slot::Rig,
                _ => unreachable!("restricted to fitting rack effects"),
            };
            let module = modules.entry(id).or_insert_with(|| RestrictedModule {
                slot,
                group,
                max_group_fitted: 0,
                rig_size: None,
                ship_types: Vec::new(),
                ship_groups: Vec::new(),
            });
            if module.slot != slot {
                return Err(CatalogError::Refine(format!(
                    "Module {id} has conflicting rack effects in the pinned database"
                )));
            }
            match attribute.as_str() {
                "rigSize" => module.rig_size = Some(value),
                "maxGroupFitted" => module.max_group_fitted = value as usize,
                attribute if attribute.starts_with("canFitShipGroup") => {
                    module.ship_groups.push(value)
                }
                _ => module.ship_types.push(value),
            }
        }
        // An admitted module counts against another type's limit even if it has
        // no personal limit. Load all members of groups with a fitting limit.
        let limited_groups = modules
            .values()
            .filter(|module| module.max_group_fitted > 0)
            .map(|module| module.group)
            .collect::<HashSet<_>>();
        let mut members = db.prepare("SELECT typeID FROM invtypes WHERE groupID = ?1")?;
        let mut fitting_groups = HashMap::new();
        for group in limited_groups {
            let mut rows = members.query([group])?;
            while let Some(row) = rows.next()? {
                fitting_groups.insert(row.get(0)?, group);
            }
        }
        Ok(Self {
            hulls,
            modules,
            fitting_groups,
        })
    }

    pub(super) fn group(&self, id: TypeId) -> Option<u32> {
        self.fitting_groups.get(&id).copied()
    }

    pub(super) fn group_limit(&self, id: TypeId) -> Option<(u32, usize)> {
        let module = self.modules.get(&id)?;
        (module.max_group_fitted > 0).then_some((module.group, module.max_group_fitted))
    }

    pub(super) fn rejected_module(
        &self,
        hull_id: TypeId,
        module_id: TypeId,
        name: &str,
    ) -> Option<RejectedModule> {
        let hull = self.hulls.get(&hull_id)?;
        let module = self.modules.get(&module_id)?;
        if (!module.ship_types.is_empty() || !module.ship_groups.is_empty())
            && !module.ship_types.contains(&hull_id)
            && !module.ship_groups.contains(&hull.group)
        {
            return Some(RejectedModule {
                slot: module.slot,
                code: "restricted_hull",
                detail: format!("'{name}' cannot fit ship type {hull_id}. The module was omitted."),
            });
        }
        let rig_size = module.rig_size?;
        if module.slot == Slot::Rig && rig_size != hull.rig_size {
            Some(RejectedModule {
                slot: module.slot,
                code: "rig_size_mismatch",
                detail: format!(
                    "'{name}' has rig size {rig_size}. Ship type {hull_id} uses size {}. The rig was omitted.",
                    hull.rig_size
                ),
            })
        } else {
            None
        }
    }
}
