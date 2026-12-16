use std::{
    collections::{BTreeMap, HashMap},
    io,
};

use rusqlite::{Connection, params_from_iter};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::Issue;
use crate::{CatalogError, TypeId};

#[derive(Debug, Serialize, JsonSchema)]
pub struct MarketReplacements {
    /// Eligible alternatives in Pyfa's price tie order.
    pub type_ids: Vec<TypeId>,
    /// Eligible alternatives when Pyfa's debug publication overrides apply.
    pub debug_type_ids: Vec<TypeId>,
}

#[derive(Deserialize)]
struct Rules {
    order_overrides: Vec<(Vec<usize>, Vec<TypeId>)>,
    synchronizers: Vec<(u32, Vec<TypeId>)>,
}

pub(super) struct ReplacementIndex {
    ordered: HashMap<TypeId, Vec<TypeId>>,
    module_sets: HashMap<TypeId, u16>,
    rig_sets: HashMap<TypeId, u16>,
}

impl ReplacementIndex {
    pub(super) fn load(db: &Connection, raw: Vec<(TypeId, String)>) -> Result<Self, CatalogError> {
        let rules: Rules = serde_json::from_str(include_str!("pyfa_replacements.json"))
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        let mut ordered = HashMap::with_capacity(raw.len());
        for (id, text) in raw {
            let ids = text
                .split(',')
                .filter(|s| !s.is_empty())
                .map(str::parse)
                .collect::<Result<Vec<TypeId>, _>>()
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
            ordered.insert(id, ids);
        }
        // The game DB stores sorted IDs. Pyfa iterates a set and selects its
        // first cheapest item on a tie. Keep only the order differences.
        for (order, sources) in rules.order_overrides {
            for source in sources {
                let ids = ordered
                    .get_mut(&source)
                    .ok_or(CatalogError::Missing(source))?;
                *ids = order
                    .iter()
                    .map(|&position| ids.get(position).copied())
                    .collect::<Option<_>>()
                    .ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!("Invalid pinned replacement order for type {source}"),
                        )
                    })?;
            }
        }
        let mut rig_sets = HashMap::new();
        let mut effects = BTreeMap::new();
        for (index, (effect, rigs)) in rules.synchronizers.into_iter().enumerate() {
            let bit = 1u16.checked_shl(index as u32).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Too many pinned Synchronizer sets",
                )
            })?;
            effects.insert(effect, bit);
            for id in rigs {
                rig_sets.insert(id, bit);
            }
        }
        let placeholders = vec!["?"; effects.len()].join(",");
        let mut query = db.prepare(&format!(
            "SELECT typeID, effectID FROM dgmtypeeffects WHERE effectID IN ({placeholders})"
        ))?;
        let mut rows = query.query(params_from_iter(effects.keys()))?;
        let mut module_sets = HashMap::new();
        while let Some(row) = rows.next()? {
            let id: TypeId = row.get(0)?;
            let effect: u32 = row.get(1)?;
            *module_sets.entry(id).or_default() |= effects[&effect];
        }
        Ok(Self {
            ordered,
            module_sets,
            rig_sets,
        })
    }

    pub(super) fn fitted_sets(&self, rig_ids: &[TypeId]) -> Result<u16, Issue> {
        if rig_ids.len() > self.rig_sets.len() {
            return Err(Issue::new(
                "resource_limit",
                "replacement_rigs",
                format!(
                    "Supply at most {} Synchronizer rig IDs.",
                    self.rig_sets.len()
                ),
                false,
            ));
        }
        rig_ids.iter().try_fold(0, |sets, id| {
            self.rig_sets.get(id).map(|bit| sets | bit).ok_or_else(|| {
                Issue::new(
                    "unknown_synchronizer",
                    "replacement_rigs",
                    format!("Type {id} is absent from Pyfa's fitted Synchronizer sets."),
                    false,
                )
            })
        })
    }

    pub(super) fn membership(&self, id: TypeId, fitted_sets: u16) -> u16 {
        self.module_sets.get(&id).copied().unwrap_or_default() & fitted_sets
    }

    pub(super) fn candidates(
        &self,
        id: TypeId,
        fitted_sets: u16,
    ) -> impl Iterator<Item = TypeId> + '_ {
        let source = self.membership(id, fitted_sets);
        self.ordered
            .get(&id)
            .into_iter()
            .flatten()
            .copied()
            .filter(move |candidate| self.membership(*candidate, fitted_sets) == source)
    }
}
