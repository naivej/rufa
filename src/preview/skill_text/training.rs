use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
    sync::Arc,
};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{BrowseIndex, CatalogSkillRequirement, Issue, Pilot, SkillIndex, TypeId, current};
use crate::{
    ImplantSource,
    preview::{PyfaCharacter, Revision, RevisionSource},
    refine_data,
};

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FitTrainingRequest {
    pub workspace: u64,
    pub revision: u64,
    /// Include one text export from Pyfa's fitting character selector.
    pub export: Option<TrainingExport>,
}

#[derive(Clone, Copy, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TrainingExport {
    Plain,
    SuperCondensed,
    Evemon,
}

#[derive(Serialize, JsonSchema)]
pub struct FitTraining {
    pub workspace: u64,
    pub revision: u64,
    /// Distinct fitted types with unmet requirements, in type ID order.
    pub items: Vec<ItemTraining>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub export: Option<TrainingText>,
}

#[derive(Serialize, JsonSchema)]
pub struct TrainingText {
    pub format: TrainingExport,
    pub text: String,
}

#[derive(Serialize, JsonSchema)]
pub struct ItemTraining {
    pub type_id: TypeId,
    pub name: Arc<str>,
    pub missing: Vec<MissingSkill>,
}

#[derive(Serialize, JsonSchema)]
pub struct MissingSkill {
    #[serde(flatten)]
    pub requirement: CatalogSkillRequirement,
    pub current_level: u8,
}

impl Revision {
    pub(in crate::preview) fn training_implant_source(&self) -> Result<ImplantSource, Issue> {
        let unsupported = || {
            Issue::new(
                "unsupported_training_fit",
                "fit_requirements.revision",
                "Use an ordinary workspace fit or a supported committed Kestrel capture, fork or edit. Training excludes live captures, other captured hulls, captured fits with projected modules and mutated items.",
                false,
            )
        };
        if self
            .fit
            .modules
            .iter()
            .any(|module| module.mutation.is_some())
        {
            return Err(unsupported());
        }
        match &self.source {
            RevisionSource::Saved(source)
                if self.fit.ship_type_id == refine_data::KESTREL
                    && self.projected_modules.is_empty() =>
            {
                // A Crystal edit can switch the active source without changing saved provenance.
                Ok(source
                    .crystal_implants
                    .as_ref()
                    .map_or(source.scenario.implant_source, |crystal| crystal.source))
            }
            _ if self.has_captured_context() => Err(unsupported()),
            _ => Ok(ImplantSource::Fit),
        }
    }
}

impl SkillIndex {
    pub(in crate::preview) fn fit_training(
        &self,
        catalog: &BrowseIndex,
        character: &PyfaCharacter,
        revision: &Revision,
        implant_source: ImplantSource,
        request: FitTrainingRequest,
    ) -> Result<FitTraining, Issue> {
        let fit = &revision.fit;
        let mut types = BTreeSet::from([fit.ship_type_id]);
        for module in &fit.modules {
            if !refine_data::is_local_rig(module.type_id) {
                types.insert(module.type_id);
                types.extend(module.charge_type_id);
            }
        }
        types.extend(fit.drones.iter().map(|row| row.type_id));
        types.extend(fit.fighters.iter().map(|row| row.type_id));
        match implant_source {
            ImplantSource::Fit => {
                // Propulsion captures store the physical rows separately, including disabled implants.
                if let Some(context) = revision.propulsion_context() {
                    types.extend(context.fit_implants.iter().map(|row| row.type_id));
                } else {
                    types.extend(fit.implants.iter().map(|row| row.type_id));
                }
            }
            ImplantSource::Character => {
                let mut slots = BTreeSet::new();
                // Pyfa keeps the first valid implant in each slot regardless of active state.
                types.extend(character.implants.iter().flatten().filter_map(|row| {
                    let type_id = TypeId::try_from(row.type_id?).ok()?;
                    let slot = catalog.implant_slot(type_id)?;
                    slots.insert(slot).then_some(type_id)
                }));
            }
        }
        types.extend(fit.boosters.iter().map(|row| row.type_id));

        let mut items = Vec::new();
        for type_id in types {
            let item = catalog.item(type_id).ok_or_else(|| unknown_type(type_id))?;
            let mut missing = Vec::new();
            self.missing_training(catalog, &character.pilot, type_id, None, &mut missing)?;
            if !missing.is_empty() {
                items.push(ItemTraining {
                    type_id,
                    name: item.name.clone(),
                    missing,
                });
            }
        }
        let export = request.export.map(|format| TrainingText {
            format,
            text: export_training(&items, format),
        });
        Ok(FitTraining {
            workspace: request.workspace,
            revision: request.revision,
            items,
            export,
        })
    }

    fn missing_training(
        &self,
        catalog: &BrowseIndex,
        pilot: &Pilot,
        type_id: TypeId,
        parent_index: Option<usize>,
        missing: &mut Vec<MissingSkill>,
    ) -> Result<(), Issue> {
        let Some(prerequisites) = self.requirements.get(&type_id) else {
            return Ok(());
        };
        for &(skill, level) in prerequisites {
            if !(1..=5).contains(&level) {
                return Err(Issue::new(
                    "invalid_skill_requirement",
                    "fit_requirements.revision",
                    format!("Type {type_id} requires invalid level {level} of skill {skill}."),
                    false,
                ));
            }
            let current_level = current(pilot, skill);
            if current_level >= level {
                continue;
            }
            let item = catalog.item(skill).ok_or_else(|| unknown_type(skill))?;
            if missing.len() >= 4096 {
                return Err(Issue::new(
                    "invalid_skill_requirement",
                    "fit_requirements.revision",
                    format!(
                        "The prerequisite tree for type {type_id} exceeds 4096 unmet requirements."
                    ),
                    false,
                ));
            }
            let mut ancestor = parent_index;
            let mut depth = 0;
            while let Some(position) = ancestor {
                let parent = &missing[position].requirement;
                if parent.type_id == skill || depth >= 64 {
                    return Err(Issue::new(
                        "invalid_skill_requirement",
                        "fit_requirements.revision",
                        format!(
                            "The prerequisite tree for skill {skill} contains a cycle or exceeds the supported size."
                        ),
                        false,
                    ));
                }
                ancestor = parent.parent_index;
                depth += 1;
            }
            let index = missing.len();
            missing.push(MissingSkill {
                requirement: CatalogSkillRequirement {
                    type_id: skill,
                    name: item.name.clone(),
                    level,
                    parent_index,
                },
                current_level,
            });
            // Pyfa checks children only under an unmet parent. The same skill may
            // appear under several parents, with a different level at each one.
            self.missing_training(catalog, pilot, skill, Some(index), missing)?;
        }
        Ok(())
    }
}

fn unknown_type(id: TypeId) -> Issue {
    Issue::new(
        "unresolved_training_type",
        "fit_requirements.revision",
        format!("Type {id} has no catalog entry."),
        false,
    )
}

fn export_training(items: &[ItemTraining], format: TrainingExport) -> String {
    let mut levels = BTreeMap::<&str, (u8, u8)>::new();
    for skill in items.iter().flat_map(|item| &item.missing) {
        let required = &skill.requirement;
        let (maximum, implied) = levels.entry(&required.name).or_default();
        *maximum = (*maximum).max(required.level);
        if required.parent_index.is_some() {
            *implied = (*implied).max(required.level);
        }
    }
    let mut text = String::new();
    for (name, (level, implied)) in levels {
        if matches!(format, TrainingExport::SuperCondensed) && level <= implied {
            continue;
        }
        if matches!(format, TrainingExport::Evemon) {
            let roman = ["", "I", "II", "III", "IV", "V"][usize::from(level)];
            writeln!(text, "{name} {roman}").expect("writing to a String cannot fail");
        } else {
            writeln!(text, "{name} {level}").expect("writing to a String cannot fail");
        }
    }
    text
}
