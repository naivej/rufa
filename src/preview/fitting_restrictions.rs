//! Item restrictions Pyfa checks before placing a module during import.

use std::{collections::HashMap, sync::Arc};

use crate::{
    Slot, TypeId, catalog::CatalogError, refine_cargo::LocalTypeCatalog, refine_data::Snapshot,
};

#[cfg_attr(test, derive(Default))]
pub(super) struct FittingRestrictions {
    hulls: HashMap<TypeId, Hull>,
    modules: HashMap<TypeId, RestrictedModule>,
    types: Arc<LocalTypeCatalog>,
}

struct Hull {
    group: u32,
    rig_size: u32,
}

struct RestrictedModule {
    slot: Slot,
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
    pub(super) fn load(data: &Snapshot, hull_ids: &[TypeId]) -> Result<Self, CatalogError> {
        let mut hulls = HashMap::with_capacity(hull_ids.len());
        const RIG_SIZE: u16 = 1547;
        for &id in hull_ids {
            let group = data.types.group(id).ok_or(CatalogError::Missing(id))?;
            let size = data
                .attributes
                .value(id, RIG_SIZE)
                .ok_or(CatalogError::Missing(id))?;
            hulls.insert(
                id,
                Hull {
                    group: group.into(),
                    rig_size: size as u32,
                },
            );
        }

        // Attribute suffixes are numbered independently in the game data.
        // Resolve their meaning once, then walk each module's own rows.
        enum Rule {
            Rig,
            Limit,
            Group,
            Type,
        }
        let rules: HashMap<_, _> = data
            .attribute_names()
            .filter_map(|(id, name)| {
                let rule = match name {
                    "rigSize" => Rule::Rig,
                    "maxGroupFitted" => Rule::Limit,
                    "fitsToShipType" => Rule::Type,
                    name if name.starts_with("canFitShipType") => Rule::Type,
                    name if name.starts_with("canFitShipGroup") => Rule::Group,
                    _ => return None,
                };
                Some((id, rule))
            })
            .collect();
        let mut modules = HashMap::new();
        for (id, category) in data.types.identities() {
            if category != 7 {
                continue;
            }
            let mut limits = data
                .attributes
                .for_type(id)
                .filter_map(|(attr, value)| {
                    rules.get(&i32::from(attr)).map(|rule| (rule, value as u32))
                })
                .peekable();
            if limits.peek().is_none() {
                continue;
            }
            let mut racks = data.item_effects(id).filter_map(|effect| match effect {
                11 => Some(Slot::Low),
                12 => Some(Slot::High),
                13 => Some(Slot::Med),
                2663 => Some(Slot::Rig),
                _ => None,
            });
            let Some(slot) = racks.next() else { continue };
            if racks.any(|other| other != slot) {
                return Err(CatalogError::Refine(format!(
                    "Module {id} has conflicting rack effects in the pinned database"
                )));
            }
            let mut module = RestrictedModule {
                slot,
                max_group_fitted: 0,
                rig_size: None,
                ship_types: Vec::new(),
                ship_groups: Vec::new(),
            };
            for (rule, value) in limits {
                match rule {
                    Rule::Rig => module.rig_size = Some(value),
                    Rule::Limit => module.max_group_fitted = value as usize,
                    Rule::Group => module.ship_groups.push(value),
                    Rule::Type => module.ship_types.push(value),
                }
            }
            modules.insert(id, module);
        }
        Ok(Self {
            hulls,
            modules,
            types: Arc::clone(&data.types),
        })
    }

    pub(super) fn group(&self, id: TypeId) -> Option<u32> {
        // A module without its own limit still counts toward a sibling's limit.
        self.types.group(id).map(u32::from)
    }

    pub(super) fn group_limit(&self, id: TypeId) -> Option<(u32, usize)> {
        let limit = self.modules.get(&id)?.max_group_fitted;
        (limit > 0).then_some((self.group(id)?, limit))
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
