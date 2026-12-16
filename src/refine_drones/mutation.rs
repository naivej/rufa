//! Mutation data for the local Dominix comparison. Both the editor and Refine
//! use the same absolute values and the same rounded catalog multipliers.

use std::{collections::BTreeMap, sync::OnceLock};

use refine_core::Value;
use rusqlite::Connection;

use crate::{
    CatalogError, EvaluationError, Fit, Mutation, Pilot, TypeId,
    refine_data::{GameData, aid, item_id},
    refine_evaluation::engine_error,
    refine_scrambler::round_multiplier,
};

pub(crate) const RESULT: TypeId = 60478;
pub(crate) const BASES: [TypeId; 4] = [2454, 2456, 2486, 2488];
pub(crate) const MUTATORS: [TypeId; 8] = [60460, 60461, 60462, 60471, 85675, 85676, 85677, 85678];
pub(crate) const ATTRIBUTES: [u32; 8] = [9, 37, 54, 64, 158, 160, 263, 265];
const SCOPE: &str = "Use an All 5 drone-only Dominix with Light Mutated Drone (60478) stacks made from Hobgoblin I or II or Warrior I or II.";

pub(crate) struct Rolls {
    bases: BTreeMap<TypeId, BTreeMap<u32, f64>>,
    multipliers: BTreeMap<TypeId, BTreeMap<u32, (f64, f64)>>,
    #[cfg(feature = "mcp-preview")]
    pub names: BTreeMap<String, u32>,
}

#[cfg(feature = "mcp-preview")]
pub(crate) struct Limits {
    pub base: f64,
    low: f64,
    high: f64,
}

#[cfg(feature = "mcp-preview")]
impl Limits {
    pub(crate) fn minimum(&self) -> f64 {
        self.base * self.low
    }
    pub(crate) fn maximum(&self) -> f64 {
        self.base * self.high
    }

    pub(crate) fn validate(&self, value: f64) -> f64 {
        // Pyfa's MutatorBase.validator tests the ratio first. A valid slider
        // endpoint can differ by one ULP from base * multiplier.
        if (self.low..=self.high).contains(&(value / self.base)) {
            value
        } else {
            value.clamp(self.minimum(), self.maximum())
        }
    }
}

#[cfg(all(test, feature = "mcp-preview"))]
#[test]
fn rounded_slider_endpoint_does_not_raise_a_false_clamp() {
    // Hobgoblin I speed after closing the Firepower mutator window.
    let limits = Limits {
        base: 2800.0,
        low: 0.7,
        high: 1.15,
    };
    assert_eq!(limits.validate(3220.0), 3220.0);
    assert_eq!(limits.validate(3220.001), limits.maximum());
    assert!(limits.maximum() < 3220.0);
}

impl Rolls {
    // All callers use the single SHA-256-pinned eve.db. Retain only four
    // sets of base attributes and eight sets of multipliers across workers.
    pub(crate) fn load(db: &Connection) -> Result<&'static Self, CatalogError> {
        static ROLLS: OnceLock<Rolls> = OnceLock::new();
        if let Some(rolls) = ROLLS.get() {
            return Ok(rolls);
        }
        let invalid =
            || CatalogError::Refine("Invalid light drone mutation data in eve.db.".into());
        let mut values = db.prepare(
            "SELECT attributeID, attributeName, value FROM dgmtypeattribs JOIN dgmattribs USING(attributeID)
             WHERE typeID=?1 AND attributeID IN (9,37,54,64,158,160,263,265)",
        )?;
        let mut bases = BTreeMap::new();
        let mut names = BTreeMap::new();
        for base in BASES {
            let mut attrs = BTreeMap::new();
            for row in values.query_map([base], |r| {
                Ok((r.get(0)?, r.get::<_, String>(1)?, r.get::<_, f64>(2)?))
            })? {
                let (id, name, value) = row?;
                if !value.is_finite() || value <= 0.0 {
                    return Err(invalid());
                }
                names.insert(name, id);
                attrs.insert(id, value);
            }
            if !attrs.keys().copied().eq(ATTRIBUTES) || names.len() != ATTRIBUTES.len() {
                return Err(invalid());
            }
            bases.insert(base, attrs);
        }
        let mut options = db.prepare(
            "SELECT applicableTypeID FROM mutaplasmids JOIN mutaplasmidItems USING(typeID)
             WHERE typeID=?1 AND resultingTypeID=?2 AND applicableTypeID IN (2454,2456,2486,2488) ORDER BY applicableTypeID",
        )?;
        let mut bounds =
            db.prepare("SELECT attributeID, min, max FROM mutaplasmidAttributes WHERE typeID=?1")?;
        let mut multipliers = BTreeMap::new();
        for mutator in MUTATORS {
            let types = options
                .query_map([mutator, RESULT], |r| r.get::<_, TypeId>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            if types != BASES {
                return Err(invalid());
            }
            let mut attrs = BTreeMap::new();
            for row in bounds.query_map([mutator], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))? {
                let (id, low, high) = row?;
                let (low, high) = (round_multiplier(low), round_multiplier(high));
                if !(0.0 < low && low <= 1.0 && 1.0 <= high && low < high && high.is_finite()) {
                    return Err(invalid());
                }
                attrs.insert(id, (low, high));
            }
            if !attrs.keys().copied().eq(ATTRIBUTES) {
                return Err(invalid());
            }
            multipliers.insert(mutator, attrs);
        }
        Ok(ROLLS.get_or_init(|| Rolls {
            bases,
            multipliers,
            #[cfg(feature = "mcp-preview")]
            names,
        }))
    }

    pub(crate) fn add_dogma(&self, data: &mut GameData) {
        for (&mutator, attrs) in &self.multipliers {
            for &base in self.bases.keys() {
                data.mutations
                    .push((mutator as i32, base as i32, RESULT as i32));
            }
            for (&id, &(low, high)) in attrs {
                data.mutation_attrs
                    .push((mutator as i32, id as i32, low, high));
            }
        }
    }

    #[cfg(feature = "mcp-preview")]
    pub(crate) fn ranges<'a>(
        &'a self,
        mutation: &Mutation,
        field: &str,
    ) -> Result<impl Iterator<Item = (u32, Limits)> + use<'a>, EvaluationError> {
        check(mutation, field)?;
        let base = &self.bases[&mutation.base_type_id];
        let bounds = &self.multipliers[&mutation.mutaplasmid_type_id];
        Ok(base.iter().map(move |(&id, &base)| {
            let (low, high) = bounds[&id];
            (id, Limits { base, low, high })
        }))
    }

    #[cfg(feature = "mcp-preview")]
    pub(crate) fn normalize(
        &self,
        mutation: &mut Mutation,
        prior: Option<&Mutation>,
        field: &str,
        mut clipped: impl FnMut(u32, f64, f64),
    ) -> Result<(), EvaluationError> {
        for (id, limits) in self.ranges(mutation, field)? {
            let value = mutation.attribute_values.entry(id).or_insert_with(|| {
                prior
                    .and_then(|m| m.attribute_values.get(&id))
                    .copied()
                    .unwrap_or(limits.base)
            });
            let applied = limits.validate(*value);
            if applied != *value {
                clipped(id, *value, applied);
                *value = applied;
            }
        }
        Ok(())
    }
}

fn check(mutation: &Mutation, field: &str) -> Result<(), EvaluationError> {
    if !BASES.contains(&mutation.base_type_id) {
        return Err(EvaluationError::new(
            "unsupported_drone_mutation",
            format!("{field}.base_type_id"),
            SCOPE,
        ));
    }
    if !MUTATORS.contains(&mutation.mutaplasmid_type_id) {
        return Err(EvaluationError::new(
            "unsupported_drone_mutation",
            format!("{field}.mutaplasmid_type_id"),
            "Choose a light drone mutaplasmid (60460, 60461, 60462, 60471 or 85675 through 85678).",
        ));
    }
    for (&id, &value) in &mutation.attribute_values {
        if !ATTRIBUTES.contains(&id) || !value.is_finite() {
            return Err(EvaluationError::new(
                "unsupported_mutation_attribute",
                format!("{field}.attribute_values.{id}"),
                "Supply finite absolute values for drone attributes 9, 37, 54, 64, 158, 160, 263 or 265.",
            ));
        }
    }
    Ok(())
}

pub(crate) fn check_stack(
    fit: &Fit,
    index: usize,
    pilot: &Pilot,
    catalog: bool,
) -> Result<(), EvaluationError> {
    let stack = &fit.drones[index];
    let Some(mutation) = &stack.mutation else {
        return Ok(());
    };
    let field = format!("fit.drones[{index}].mutation");
    if catalog
        || stack.type_id != RESULT
        || fit.ship_type_id != super::DOMINIX
        || !fit.modules.is_empty()
        || !fit.cargo.is_empty()
        || fit.unsupported_equipment(true).is_some()
        || fit.mode_type_id.is_some()
        || pilot.default_skill_level != 5
        || !pilot.skill_levels.is_empty()
    {
        return Err(EvaluationError::new(
            "unsupported_drone_mutation",
            field,
            SCOPE,
        ));
    }
    check(mutation, &field)
}

pub(super) fn apply(
    drone: &mut refine_core::Drone<'_>,
    mutation: &Mutation,
    row: usize,
) -> Result<(), EvaluationError> {
    let field = format!("fit.drones[{row}].mutation");
    let refine_core::Mutation::Effective(mut native) = drone
        .mutate(item_id(mutation.mutaplasmid_type_id))
        .map_err(|error| engine_error(&field, error))?
    else {
        return Err(engine_error(
            &field,
            "Refine could not apply this drone mutation",
        ));
    };
    for (&id, &raw) in &mutation.attribute_values {
        let value = Value::from_f64_checked(raw).map_err(|error| engine_error(&field, error))?;
        native
            .get_full_mattr(aid(id as i32))
            .map_err(|error| engine_error(&field, error))?
            .set_value(Some(value))
            .map_err(|error| engine_error(&field, error))?;
    }
    Ok(())
}
