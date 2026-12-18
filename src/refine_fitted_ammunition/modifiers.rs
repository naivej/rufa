use std::collections::HashMap;

use refine_core::{Affector, AttrId, Item, ItemCommon, ItemId, Op, Sol};
use schemars::JsonSchema;
use serde::Serialize;

use crate::{EvaluationError, TypeId, refine_evaluation::engine_error};

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct ModifiedAttribute {
    pub attribute_id: i32,
    pub base: f64,
    pub modified: f64,
    pub modifiers: Vec<SkillModifier>,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct SkillModifier {
    pub skill_type_id: TypeId,
    pub multiplier: f64,
}

fn invalid(detail: impl ToString) -> EvaluationError {
    engine_error("fit.modules", detail)
}

// One ship per fitted comparison. Refine calculates every hull attribute when
// iter_all_modifiers is called, so resolve its single-source bonuses once per rack.
#[derive(Default)]
pub(super) struct HullSkills(Option<HashMap<AttrId, ItemId>>);

fn source_skill(
    sol: &mut Sol,
    affector: &Affector,
    hull: &mut HullSkills,
) -> Result<(bool, TypeId), EvaluationError> {
    let source = sol.get_item(&affector.item_id).map_err(invalid)?;
    let (via_hull, skill) = match source {
        Item::Skill(skill) => (false, skill),
        Item::Ship(mut ship) => {
            // Pyfa attributes a hull bonus to the skill scaling the ship's bonus attribute.
            if hull.0.is_none() {
                hull.0 = Some(
                    ship.iter_all_modifiers()
                        .map_err(invalid)?
                        .filter_map(|(key, mut modifiers)| {
                            let bonus = modifiers.next()?;
                            let [skill] = bonus.affectors.as_slice() else {
                                return None;
                            };
                            modifiers.next().is_none().then_some((key, skill.item_id))
                        })
                        .collect(),
                );
            }
            let skill = affector
                .attr_id
                .and_then(|key| hull.0.as_ref()?.get(&key))
                .ok_or_else(|| invalid("Expected one skill for the hull bonus"))?;
            (true, sol.get_skill(skill).map_err(invalid)?)
        }
        _ => return Err(invalid("Unexpected fitted modifier source")),
    };
    Ok((
        via_hull,
        TypeId::try_from(skill.get_type_id().into_i32()).map_err(invalid)?,
    ))
}

pub(super) fn read(
    sol: &mut Sol,
    id: ItemId,
    hull: &mut HullSkills,
) -> Result<Box<[ModifiedAttribute]>, EvaluationError> {
    let mut item = sol.get_item(&id).map_err(invalid)?;
    let changes: Vec<_> = item
        .iter_attrs()
        .map_err(invalid)?
        .filter(|(_, values)| values.base != values.modified)
        .collect();
    let effects: Vec<_> = item
        .iter_all_modifiers()
        .map_err(invalid)?
        .map(|(attr, effects)| (attr, effects.collect::<Vec<_>>()))
        .collect();
    let mut rows = Vec::with_capacity(changes.len());
    for (attr, values) in changes {
        let AttrId::Eve(key) = attr else {
            continue;
        };
        let attribute_id = key.into_i32();
        let mut modified = values.modified.into_f64();
        let mut modifiers = Vec::new();
        let (_, applied) = effects
            .iter()
            .find(|(key, _)| *key == attr)
            .ok_or_else(|| invalid("Missing fitted attribute modifiers"))?;
        for effect in applied {
            // Refine adds the launch radius to effective flight time for range calculations.
            // Item Stats shows flight time before this adjustment.
            if attribute_id == 281 && effect.op == Op::ExtraAdd {
                modified -= effect.applied_str.into_f64();
                continue;
            }
            let [source] = effect.affectors.as_slice() else {
                return Err(invalid("Expected one fitted bonus source"));
            };
            if effect.op != Op::PostPerc {
                return Err(invalid("Unexpected fitted bonus operation"));
            }
            let (via_hull, skill_type_id) = source_skill(sol, source, hull)?;
            let multiplier = 1.0 + effect.applied_str.into_f64() / 100.0;
            modifiers.push((
                via_hull,
                SkillModifier {
                    skill_type_id,
                    multiplier,
                },
            ));
        }
        // Direct skills precede hull bonuses in the stock attribute tree.
        modifiers.sort_unstable_by_key(|(via_hull, skill)| (*via_hull, skill.skill_type_id));
        rows.push(ModifiedAttribute {
            attribute_id,
            base: values.base.into_f64(),
            modified,
            modifiers: modifiers.into_iter().map(|(_, skill)| skill).collect(),
        });
    }
    rows.sort_unstable_by_key(|row| row.attribute_id);
    Ok(rows.into_boxed_slice())
}
