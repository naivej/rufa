use refine_core::{ItemCommon, ItemId, Sol, Value};
use rusqlite::Connection;

use crate::{
    CatalogError, EvaluationError, Fit, ModuleState, Mutation, ResolvedModule, Scenario, TypeId,
    WarpScramblerMetrics,
    refine_data::{self, GameData, aid, item_id},
    refine_evaluation::engine_error,
};

pub(crate) const BASE: TypeId = 448;
pub(crate) const ABYSSAL: TypeId = 47732;
pub(crate) const MUTAPLASMID: TypeId = 47730;
pub(crate) const OPTIMAL: u32 = 54;
const STRENGTH: i32 = 105;
const MID_SLOTS: u32 = 4;
const COVERAGE: &str = "Use a Kestrel with one or two Warp Scrambler II in its medium rack. At most one may be Abyssal from a Unstable Warp Scrambler Mutaplasmid.";

#[derive(Clone, Copy)]
pub(crate) struct OptimalBounds {
    pub min_m: f64,
    pub max_m: f64,
}

impl OptimalBounds {
    pub(crate) fn load(db: &Connection) -> Result<Self, CatalogError> {
        let (base, low, high): (f64, f64, f64) = db.query_row(
            "SELECT d.value, a.min, a.max FROM mutaplasmidAttributes a
             JOIN mutaplasmids m USING(typeID)
             JOIN mutaplasmidItems i USING(typeID)
             JOIN dgmtypeattribs d ON d.typeID = i.applicableTypeID AND d.attributeID = a.attributeID
             WHERE m.typeID = ?1 AND i.applicableTypeID = ?2 AND m.resultingTypeID = ?3
               AND a.attributeID = ?4",
            (MUTAPLASMID, BASE, ABYSSAL, OPTIMAL),
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        let min_m = base * round_multiplier(low);
        let max_m = base * round_multiplier(high);
        if !(min_m.is_finite()
            && max_m.is_finite()
            && 0.0 < min_m
            && min_m <= base
            && base <= max_m)
        {
            return Err(CatalogError::Refine(
                "Invalid qualified scrambler mutation bounds in eve.db.".into(),
            ));
        }
        Ok(Self { min_m, max_m })
    }

    pub(crate) fn clamp(self, value: f64) -> f64 {
        value.clamp(self.min_m, self.max_m)
    }

    #[cfg(feature = "mcp-preview")]
    fn clip(self, requested: f64) -> Option<(f64, f64)> {
        let applied = self.clamp(requested);
        (requested != applied).then_some((requested, applied))
    }
}

pub(crate) fn round_multiplier(value: f64) -> f64 {
    // Pyfa rounds the catalog multiplier before applying it to the base value.
    (value * 1000.0).round_ties_even() / 1000.0
}

pub(crate) struct ScramblerData {
    pub bounds: OptimalBounds,
    attributes: Vec<(i32, i32, f64, f64)>,
}

impl ScramblerData {
    pub(crate) fn load(db: &Connection) -> Result<Self, CatalogError> {
        let bounds = OptimalBounds::load(db)?;
        let mut query = db.prepare(
            "SELECT attributeID, min, max FROM mutaplasmidAttributes WHERE typeID = ?1 ORDER BY attributeID",
        )?;
        let attributes = query
            .query_map([MUTAPLASMID], |row| {
                Ok((
                    MUTAPLASMID as i32,
                    row.get(0)?,
                    round_multiplier(row.get(1)?),
                    round_multiplier(row.get(2)?),
                ))
            })?
            .collect::<Result<_, _>>()?;
        Ok(Self { bounds, attributes })
    }

    pub(crate) fn add_dogma(&self, data: &mut GameData) -> OptimalBounds {
        data.mutations
            .push((MUTAPLASMID as i32, BASE as i32, ABYSSAL as i32));
        data.mutation_attrs.extend_from_slice(&self.attributes);
        self.bounds
    }
}

pub(crate) fn has_mutation(fit: &Fit) -> bool {
    fit.ship_type_id == refine_data::KESTREL
        && fit.modules.iter().any(|module| {
            module.type_id == ABYSSAL || module.type_id == BASE && module.mutation.is_some()
        })
}

pub(crate) fn check_mutation(mutation: &Mutation, field: &str) -> Result<(), EvaluationError> {
    for (wrong, name) in [
        (mutation.base_type_id != BASE, "base_type_id"),
        (
            mutation.mutaplasmid_type_id != MUTAPLASMID,
            "mutaplasmid_type_id",
        ),
    ] {
        if wrong {
            return Err(EvaluationError::new(
                "unsupported_mutation",
                format!("{field}.{name}"),
                COVERAGE,
            ));
        }
    }
    for (&id, &value) in &mutation.attribute_values {
        let field = format!("{field}.attribute_values.{id}");
        if id != OPTIMAL {
            return Err(EvaluationError::new(
                "unsupported_mutation_attribute",
                field,
                "Use attribute 54 for the optimal range in meters.",
            ));
        }
        if !value.is_finite() {
            return Err(EvaluationError::new(
                "invalid_mutation_value",
                field,
                "Supply a finite optimal range in meters.",
            ));
        }
    }
    Ok(())
}

pub(crate) fn check_fit(fit: &Fit) -> Result<(), EvaluationError> {
    let invalid = |field| EvaluationError::new("unsupported_scrambler_fit", field, COVERAGE);
    if fit.ship_type_id != refine_data::KESTREL {
        return Err(invalid("fit.ship_type_id".into()));
    }
    if let Some(field) = fit.unsupported_equipment(false) {
        return Err(invalid(format!("fit.{field}")));
    }
    if !(1..=2).contains(&fit.modules.len()) {
        return Err(invalid("fit.modules".into()));
    }
    let mut occupied = [false; MID_SLOTS as usize];
    let mut mutated = false;
    for (index, module) in fit.modules.iter().enumerate() {
        let field = |name| format!("fit.modules[{index}].{name}");
        match (module.type_id, &module.mutation) {
            (BASE, None) => (),
            (ABYSSAL, Some(mutation)) if !mutated => {
                check_mutation(mutation, &field("mutation"))?;
                mutated = true;
            }
            (BASE | ABYSSAL, _) => return Err(invalid(field("mutation"))),
            _ => return Err(invalid(field("type_id"))),
        }
        for (invalid_value, name) in [
            (module.state == Some(ModuleState::Overheated), "state"),
            (module.charge_type_id.is_some(), "charge_type_id"),
            (module.range_m.is_some(), "range_m"),
            (module.spool.is_some(), "spool"),
        ] {
            if invalid_value {
                return Err(invalid(field(name)));
            }
        }
        let slot = module.slot_index.unwrap_or(index as u32);
        if module.slot_index.is_some() != fit.modules[0].slot_index.is_some() || slot >= MID_SLOTS {
            return Err(invalid(field("slot_index")));
        }
        if std::mem::replace(&mut occupied[slot as usize], true) {
            return Err(EvaluationError::new(
                "duplicate_slot",
                field("slot_index"),
                "Select distinct medium slots.",
            ));
        }
    }
    Ok(())
}

pub(crate) fn check_scenario(scenario: &Scenario) -> Result<(), EvaluationError> {
    if scenario.pilot.default_skill_level != 5 || !scenario.pilot.skill_levels.is_empty() {
        return Err(EvaluationError::new(
            "unsupported_pilot",
            "scenario.pilot",
            "Use the All 5 pilot for the qualified scrambler comparison.",
        ));
    }
    Ok(())
}

#[cfg(feature = "mcp-preview")]
pub(crate) fn clamp_mutation(mutation: &mut Mutation, bounds: OptimalBounds) -> Option<(f64, f64)> {
    let value = mutation.attribute_values.get_mut(&OPTIMAL)?;
    let clip = bounds.clip(*value)?;
    *value = clip.1;
    Some(clip)
}

#[cfg(feature = "mcp-preview")]
pub(crate) fn observe_clip(mutation: &Mutation, bounds: OptimalBounds) -> Option<(f64, f64)> {
    bounds.clip(*mutation.attribute_values.get(&OPTIMAL)?)
}

pub(crate) fn apply(
    module: &mut refine_core::Module<'_>,
    mutation: &Mutation,
    bounds: OptimalBounds,
    field: &str,
) -> Result<(), EvaluationError> {
    let refine_core::Mutation::Effective(mut native) = module
        .mutate(item_id(mutation.mutaplasmid_type_id))
        .map_err(|error| engine_error(field, error))?
    else {
        return Err(engine_error(
            field,
            "Refine did not load the qualified mutation",
        ));
    };
    if let Some(&optimal) = mutation.attribute_values.get(&OPTIMAL) {
        let value = Value::from_f64_checked(bounds.clamp(optimal))
            .map_err(|error| engine_error(field, error))?;
        native
            .get_full_mattr(aid(OPTIMAL as i32))
            .map_err(|error| engine_error(field, error))?
            .set_value(Some(value))
            .map_err(|error| engine_error(field, error))?;
    }
    Ok(())
}

pub(crate) fn measure(
    sol: &mut Sol,
    modules: &[ResolvedModule],
    ids: &[ItemId],
) -> Result<Vec<WarpScramblerMetrics>, EvaluationError> {
    let mut result = Vec::with_capacity(modules.len());
    for (resolved, id) in modules.iter().zip(ids) {
        let field = "metrics.warp_scramblers";
        let mut module = sol
            .get_module(id)
            .map_err(|error| engine_error(field, error))?;
        let mut attr = |id| {
            module
                .get_attr(&aid(id))
                .map(|attr| attr.modified.into_f64())
                .map_err(|error| engine_error(field, error))
        };
        result.push(WarpScramblerMetrics {
            slot_index: resolved.slot_index.ok_or_else(|| {
                engine_error(field, "Refine returned a scrambler without a physical slot")
            })?,
            type_id: resolved.type_id,
            state: resolved.state,
            optimal_m: attr(OPTIMAL as i32)?,
            scramble_strength: attr(STRENGTH)?,
        });
    }
    result.sort_by_key(|row| row.slot_index);
    Ok(result)
}
