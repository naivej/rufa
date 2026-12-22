use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
    sync::Arc,
};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{BrowseIndex, CatalogSkillRequirement, Issue, Pilot, SkillIndex, TypeId, current};
use crate::{
    ImplantSource, Slot,
    preview::{PyfaCharacter, Revision, RevisionSource, xml},
};

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FitTrainingRequest {
    pub workspace: u64,
    pub revision: u64,
    /// Clipboard text or the UTF-8 contents of a Pyfa training file.
    pub export: Option<TrainingExport>,
}

#[derive(Clone, Copy, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TrainingExport {
    Plain,
    SuperCondensed,
    Evemon,
    PlanText,
    PlanXml,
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
                "Use a fit without mutations, captured projected modules or live projected targeting.",
                false,
            )
        };
        if self
            .fit
            .modules
            .iter()
            .any(|module| module.mutation.is_some())
            || self.fit.drones.iter().any(|s| s.mutation.is_some())
        {
            return Err(unsupported());
        }
        match &self.source {
            RevisionSource::Saved(source) if self.projected_modules.is_empty() => {
                // A Crystal edit can switch the active source without changing saved provenance.
                Ok(source
                    .crystal_implants
                    .as_ref()
                    .map_or(source.scenario.implant_source, |crystal| crystal.source))
            }
            RevisionSource::Live(source) if !source.projected_targeting => {
                Ok(source.scenario.implant_source)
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
        language: super::GameDataLanguage,
    ) -> Result<FitTraining, Issue> {
        let language = if matches!(request.export, Some(TrainingExport::PlanXml)) {
            super::GameDataLanguage::En
        } else {
            language
        };
        let fit = &revision.fit;
        let plan = matches!(
            request.export,
            Some(TrainingExport::PlanText | TrainingExport::PlanXml)
        );
        let mut types = Vec::with_capacity(1 + 2 * fit.modules.len());
        let add_module = |(slot, module): (Slot, &crate::Module)| {
            if slot != Slot::Rig {
                types.push(module.type_id);
                types.extend(module.charge_type_id);
            }
        };
        if plan {
            revision
                .modules_in_export_order()
                .into_iter()
                .for_each(add_module);
        } else {
            revision.modules_with_slots().for_each(add_module);
        }
        types.extend(fit.drones.iter().map(|row| row.type_id));
        types.extend(fit.fighters.iter().map(|row| row.type_id));
        types.push(fit.ship_type_id);
        match implant_source {
            ImplantSource::Fit => {
                match (&revision.source, revision.propulsion_context()) {
                    (RevisionSource::Live(source), _)
                        if plan && source.crystal_implants.is_some() =>
                    {
                        types.extend(source.crystal_fit_order.ok_or_else(|| {
                            Issue::new(
                                "unsupported_training_fit",
                                "fit_requirements.revision",
                                "Recapture with an updated Pyfa launcher for Fit implant file order, or request clipboard text.",
                                false,
                            )
                        })?);
                    }
                    (_, Some(context)) => {
                        // Physical rows include disabled implants.
                        types.extend(context.fit_implants.iter().map(|row| row.type_id));
                    }
                    _ => types.extend(fit.implants.iter().map(|row| row.type_id)),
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

        if plan {
            // Repeated modules and charges keep their first position in Character.checkRequirements.
            let mut seen = BTreeSet::new();
            types.retain(|id| seen.insert(*id));
        } else {
            types.sort_unstable();
            types.dedup();
        }
        let mut items = Vec::new();
        for type_id in types {
            let item = catalog.item(type_id).ok_or_else(|| unknown_type(type_id))?;
            let mut missing = Vec::new();
            self.missing_training(
                catalog,
                &character.pilot,
                type_id,
                None,
                &mut missing,
                language,
            )?;
            if !missing.is_empty() {
                items.push(ItemTraining {
                    type_id,
                    name: catalog.display_name(item, language),
                    missing,
                });
            }
        }
        let export = if let Some(format) = request.export {
            let text = if plan {
                let text = export_plan(character, &items, format)?;
                items.sort_unstable_by_key(|item| item.type_id);
                text
            } else {
                export_training(&items, format)
            };
            Some(TrainingText { format, text })
        } else {
            None
        };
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
        language: super::GameDataLanguage,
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
                    name: self.skill_name(catalog, item, language),
                    level,
                    parent_index,
                },
                current_level,
            });
            // Pyfa checks children only under an unmet parent. The same skill may
            // appear under several parents, with a different level at each one.
            self.missing_training(catalog, pilot, skill, Some(index), missing, language)?;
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

fn export_plan(
    character: &PyfaCharacter,
    items: &[ItemTraining],
    format: TrainingExport,
) -> Result<String, Issue> {
    let mut name = character.name.clone().ok_or_else(|| {
        Issue::new(
            "invalid_training_name",
            "character_id",
            "Pyfa training files require a pilot name of at most 1024 UTF-8 bytes. Request a clipboard format or omit export to read the requirements.",
            false,
        )
    })?;
    // Character.name decorates any nonzero clone ID, even an obsolete clone without caps.
    if character
        .character
        .as_ref()
        .and_then(|saved| saved.alpha_clone_id)
        .is_some_and(|id| id != 0)
    {
        name.push_str(" (α)");
    }
    if matches!(format, TrainingExport::PlanText) {
        return Ok(plan_text(&name, items));
    }
    if !name.chars().all(xml::is_xml_char) {
        return Err(Issue::new(
            "invalid_training_name",
            "character_id",
            "The pilot name contains a character forbidden by XML 1.0. Use plan_text or a clipboard format.",
            false,
        ));
    }
    Ok(plan_xml(&name, items))
}

fn plan_text(name: &str, items: &[ItemTraining]) -> String {
    let mut text = format!("Pyfa exported plan for \"{name}\"\n{}\n\n", "=".repeat(79));
    let separator = "-".repeat(79);
    let mut depths = Vec::new();
    for item in items {
        writeln!(text, "{separator}\nSkills required for {}:", item.name).unwrap();
        depths.clear();
        for skill in &item.missing {
            let row = &skill.requirement;
            let depth = row.parent_index.map_or(1, |index| depths[index] + 1);
            depths.push(depth);
            writeln!(
                text,
                "{:width$}{}: {}",
                "",
                row.name,
                row.level,
                width = 4 * depth
            )
            .unwrap();
        }
    }
    writeln!(text, "{separator}").unwrap();
    text
}

fn plan_xml(name: &str, items: &[ItemTraining]) -> String {
    let mut text = String::from("<?xml version=\"1.0\" ?>\n<plan name=\"Pyfa exported plan for ");
    xml::write_attribute(&mut text, name);
    text.push_str("\" revision=\"4081\">\n");
    text.push_str("  <sorting criteria=\"None\" order=\"None\" groupByPriority=\"false\"/>\n");
    // EVEMon accepts a skill at different levels, but not the same pair twice.
    let mut seen = BTreeSet::new();
    for skill in items.iter().flat_map(|item| &item.missing) {
        let row = &skill.requirement;
        if !seen.insert((row.type_id, row.level)) {
            continue;
        }
        write!(text, "  <entry skillID=\"{}\" skill=\"", row.type_id).unwrap();
        xml::write_attribute(&mut text, &row.name);
        writeln!(
            text,
            "\" level=\"{}\" priority=\"3\" type=\"Prerequisite\">",
            row.level
        )
        .unwrap();
        text.push_str("    <notes>");
        xml::write_attribute(&mut text, &row.name);
        text.push_str("</notes>\n  </entry>\n");
    }
    text.push_str("</plan>\n");
    text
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
