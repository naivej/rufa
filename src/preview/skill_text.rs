//! Shared Pyfa skill relationships for character editing and Item Stats.
mod training;
pub use training::{FitTraining, FitTrainingRequest};

use std::{
    collections::{HashMap, HashSet},
    fmt::Write,
    sync::Arc,
};

use rusqlite::Connection;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{
    GameDataLanguage, Issue,
    catalog_browse::{BrowseIndex, NameIndex},
    eft,
};
use crate::{Pilot, TypeId, catalog::CatalogError};

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ImportSkillText {
    pub text: String,
    pub base: Pilot,
}

#[derive(Serialize, JsonSchema)]
pub struct ImportedSkillText {
    pub pilot: Pilot,
    pub lines_applied: usize,
}

pub(super) struct SkillIndex {
    skills: HashSet<TypeId>,
    // Only other skills make a translation ambiguous when importing skill text.
    // For instance, 17940 and the non-skill 57207 are both named 采矿驳船操作.
    names: NameIndex,
    requirements: HashMap<TypeId, Vec<(TypeId, u8)>>,
    dependents: HashMap<TypeId, Dependents>,
    alpha_clones: HashMap<i64, HashMap<TypeId, u8>>,
}

pub(super) trait SkillLevels {
    fn current(&self, id: TypeId) -> u8;
    fn set_level(&mut self, id: TypeId, level: Option<u8>);
}

impl SkillLevels for Pilot {
    fn current(&self, id: TypeId) -> u8 {
        current(self, id)
    }

    fn set_level(&mut self, id: TypeId, level: Option<u8>) {
        let level = level.unwrap_or(0);
        if level == self.default_skill_level {
            self.skill_levels.remove(&id);
        } else {
            self.skill_levels.insert(id, level);
        }
    }
}

struct Dependents {
    // Store each edge once. Pyfa's editor uses source order and visits skills only.
    entries: Vec<(TypeId, u8)>,
    skill_order: Vec<usize>,
    display_order: Vec<usize>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InspectCatalogSkills {
    /// Start the direct dependents page at this zero-based offset.
    #[serde(default)]
    pub dependent_offset: usize,
    /// Number of dependents to return, from 1 to 100. Defaults to 50.
    #[serde(default = "dependent_limit")]
    pub dependent_limit: usize,
}

fn dependent_limit() -> usize {
    50
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct CatalogSkillInfo {
    pub requirements: Vec<CatalogSkillRequirement>,
    /// Null for non-skills. An empty page means the skill has no dependents.
    pub dependents: Option<CatalogSkillDependentPage>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct CatalogSkillRequirement {
    pub type_id: TypeId,
    pub name: Arc<str>,
    pub level: u8,
    /// Zero-based index of the parent requirement row. Null for direct requirements.
    pub parent_index: Option<usize>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct CatalogSkillDependent {
    pub type_id: TypeId,
    pub name: Arc<str>,
    pub level: u8,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct CatalogSkillDependentPage {
    pub items: Vec<CatalogSkillDependent>,
    pub total: usize,
    pub next_offset: Option<usize>,
}

// Pyfa iterates JSON object members in their stored order. A sorted map can
// change the order of prerequisite training and subsequent strict clearing.
struct OrderedSkills(Vec<(TypeId, u8)>);
impl<'de> Deserialize<'de> for OrderedSkills {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = OrderedSkills;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a skill ID to level object")
            }
            fn visit_map<M: serde::de::MapAccess<'de>>(
                self,
                mut map: M,
            ) -> Result<Self::Value, M::Error> {
                let mut entries = Vec::new();
                while let Some((id, level)) = map.next_entry::<String, u8>()? {
                    let id = id.parse().map_err(serde::de::Error::custom)?;
                    entries.push((id, level));
                }
                Ok(OrderedSkills(entries))
            }
        }
        deserializer.deserialize_map(Visitor)
    }
}

fn invalid(field: impl Into<String>, detail: impl Into<String>) -> Issue {
    Issue::new("invalid_skill_text", field, detail, false)
}

#[derive(Default)]
pub(super) struct SkillEdges {
    skills: HashSet<TypeId>,
    requirements: HashMap<TypeId, Vec<(TypeId, u8)>>,
    reverse_edges: HashMap<TypeId, Vec<(TypeId, u8)>>,
}

impl SkillEdges {
    pub(super) fn prerequisites(&self, id: TypeId) -> impl Iterator<Item = TypeId> + '_ {
        self.requirements
            .get(&id)
            .into_iter()
            .flatten()
            .map(|&(skill, _)| skill)
    }

    pub(super) fn extend(&mut self, other: Self) {
        self.skills.extend(other.skills);
        self.requirements.extend(other.requirements);
        self.reverse_edges.extend(other.reverse_edges);
    }
    pub(super) fn insert(
        &mut self,
        id: TypeId,
        skill: bool,
        raw: Option<&str>,
        reverse: Option<&str>,
    ) -> Result<(), CatalogError> {
        let parse = |raw: Option<&str>| -> Result<Vec<(TypeId, u8)>, CatalogError> {
            raw.filter(|raw| !raw.is_empty()).map_or_else(
                || Ok(Vec::new()),
                |raw| {
                    serde_json::from_str::<OrderedSkills>(raw)
                        .map(|entries| entries.0)
                        .map_err(|e| {
                            CatalogError::Refine(format!("invalid skill edges for {id}: {e}"))
                        })
                },
            )
        };
        let prerequisites = parse(raw)?;
        if !prerequisites.is_empty() {
            self.requirements.insert(id, prerequisites);
        }
        if skill {
            self.skills.insert(id);
            let entries = parse(reverse)?;
            if !entries.is_empty() {
                self.reverse_edges.insert(id, entries);
            }
        }
        Ok(())
    }

    pub(super) fn finish(
        self,
        db: &Connection,
        catalog: &BrowseIndex,
    ) -> Result<SkillIndex, CatalogError> {
        let Self {
            skills,
            requirements,
            reverse_edges,
        } = self;
        let dependents = reverse_edges
            .into_iter()
            .map(|(id, entries)| {
                let mut skill_order = Vec::new();
                let mut labels = Vec::new();
                for (index, &(dependent, level)) in entries.iter().enumerate() {
                    if skills.contains(&dependent) {
                        skill_order.push(index);
                    }
                    if let Some(item) = catalog.item(dependent) {
                        labels.push((index, level, item.name.as_ref()));
                    }
                }
                // Stable sorting preserves Pyfa's stored order when names and levels match.
                labels.sort_by_key(|&(_, level, name)| (level, name));
                let display_order = labels.into_iter().map(|(index, _, _)| index).collect();
                (
                    id,
                    Dependents {
                        entries,
                        skill_order,
                        display_order,
                    },
                )
            })
            .collect();
        let mut query = db.prepare(
            "SELECT alphaCloneID, typeID, level FROM alphaClones LEFT JOIN alphaCloneSkills USING(alphaCloneID)",
        )?;
        let mut rows = query.query([])?;
        let mut alpha_clones = HashMap::<_, HashMap<_, _>>::new();
        while let Some(row) = rows.next()? {
            let caps = alpha_clones.entry(row.get(0)?).or_default();
            if let Some(id) = row.get::<_, Option<TypeId>>(1)? {
                let cap: u8 = row.get(2)?;
                if cap > 5 || !skills.contains(&id) {
                    return Err(CatalogError::Refine(
                        "invalid Alpha clone skill cap".to_owned(),
                    ));
                }
                caps.insert(id, cap);
            }
        }
        Ok(SkillIndex {
            skills,
            names: catalog.name_index(true),
            requirements,
            dependents,
            alpha_clones,
        })
    }
}

impl SkillIndex {
    pub(super) fn contains(&self, id: TypeId) -> bool {
        self.skills.contains(&id)
    }

    pub(super) fn all_skills(&self) -> impl Iterator<Item = TypeId> + '_ {
        self.skills.iter().copied()
    }

    pub(super) fn inspect(
        &self,
        type_id: TypeId,
        request: InspectCatalogSkills,
        catalog: &BrowseIndex,
        language: GameDataLanguage,
    ) -> Result<CatalogSkillInfo, Issue> {
        if !(1..=100).contains(&request.dependent_limit) {
            return Err(Issue::new(
                "invalid_page",
                "skill_info.dependent_limit",
                "Use a dependent limit from 1 to 100.",
                false,
            ));
        }
        let mut requirements = Vec::new();
        self.append_requirements(
            type_id,
            None,
            &mut requirements,
            &mut HashSet::new(),
            catalog,
            language,
        );
        let dependents = self.contains(type_id).then(|| {
            let mut page = CatalogSkillDependentPage {
                items: Vec::new(),
                total: 0,
                next_offset: None,
            };
            if let Some(dependents) = self.dependents.get(&type_id) {
                page.total = dependents.display_order.len();
                let offset = request.dependent_offset.min(page.total);
                let end = (offset + request.dependent_limit).min(page.total);
                page.items = dependents.display_order[offset..end]
                    .iter()
                    .map(|&index| {
                        let (type_id, level) = dependents.entries[index];
                        let item = catalog.item(type_id).expect("indexed catalog dependent");
                        CatalogSkillDependent {
                            type_id,
                            name: catalog.display_name(item, language),
                            level,
                        }
                    })
                    .collect();
                page.next_offset = (end < page.total).then_some(end);
            }
            page
        });
        Ok(CatalogSkillInfo {
            requirements,
            dependents,
        })
    }

    fn append_requirements(
        &self,
        type_id: TypeId,
        parent_index: Option<usize>,
        rows: &mut Vec<CatalogSkillRequirement>,
        expanded: &mut HashSet<TypeId>,
        catalog: &BrowseIndex,
        language: GameDataLanguage,
    ) {
        if let Some(requirements) = self.requirements.get(&type_id) {
            for &(type_id, level) in requirements {
                let Some(item) = catalog.item(type_id) else {
                    continue;
                };
                let index = rows.len();
                rows.push(CatalogSkillRequirement {
                    type_id,
                    name: catalog.display_name(item, language),
                    level,
                    parent_index,
                });
                if expanded.insert(type_id) {
                    self.append_requirements(
                        type_id,
                        Some(index),
                        rows,
                        expanded,
                        catalog,
                        language,
                    );
                }
            }
        }
    }

    // Pyfa recurses into prerequisites of each skill the pilot lacks. This
    // identifies when an item's direct requirements alone would miss a skill.
    pub(super) fn unmet_nested_prerequisite(
        &self,
        pilot: &Pilot,
        type_id: TypeId,
    ) -> Option<TypeId> {
        self.requirements
            .get(&type_id)?
            .iter()
            .filter(|&&(skill, level)| current(pilot, skill) < level)
            .filter_map(|&(skill, _)| self.requirements.get(&skill))
            .flatten()
            .find_map(|&(skill, level)| (current(pilot, skill) < level).then_some(skill))
    }

    fn skill_name(
        &self,
        catalog: &BrowseIndex,
        skill: &super::CatalogItem,
        language: GameDataLanguage,
    ) -> Arc<str> {
        catalog
            .translated_type_name(skill.type_id, language)
            .filter(|name| self.names.resolve(name) == Ok(Some(skill.type_id)))
            .map(Arc::from)
            .unwrap_or_else(|| skill.name.clone())
    }

    pub(super) fn editor_text(
        &self,
        catalog: &BrowseIndex,
        pilot: &Pilot,
        condensed: bool,
        language: GameDataLanguage,
    ) -> String {
        let mut implied = HashMap::<TypeId, u8>::new();
        if condensed {
            for skill in catalog
                .skills_by_name()
                .filter(|skill| current(pilot, skill.type_id) > 0)
            {
                if let Some(requirements) = self.requirements.get(&skill.type_id) {
                    for &(id, level) in requirements {
                        let highest = implied.entry(id).or_default();
                        *highest = (*highest).max(level);
                    }
                }
            }
        }
        let mut text = String::new();
        for skill in catalog.skills_by_name() {
            let level = current(pilot, skill.type_id);
            let name = self.skill_name(catalog, skill, language);
            if condensed {
                if level <= implied.get(&skill.type_id).copied().unwrap_or_default() {
                    continue;
                }
                if !text.is_empty() {
                    text.push('\n');
                }
                write!(text, "{name}\t{level}").expect("writing to a String cannot fail");
            } else {
                writeln!(text, "{name} {level}").expect("writing to a String cannot fail");
            }
        }
        text
    }

    pub(super) fn alpha_clone(&self, id: i64) -> Option<&HashMap<TypeId, u8>> {
        self.alpha_clones.get(&id)
    }

    pub(super) fn single_alpha_clone_id(&self) -> Option<i64> {
        let mut ids = self.alpha_clones.keys().copied().filter(|&id| id > 0);
        let id = ids.next()?;
        ids.next().is_none().then_some(id)
    }

    pub(super) fn import(&self, request: ImportSkillText) -> Result<ImportedSkillText, Issue> {
        if request.text.len() > 65536
            || request.base.skill_levels.len() > 2048
            || request.base.default_skill_level > 5
        {
            return Err(invalid(
                "text",
                "Text or base pilot exceeds the supported bounds.",
            ));
        }
        for (&id, &level) in &request.base.skill_levels {
            if !self.contains(id) || level > 5 {
                return Err(invalid(
                    "base",
                    "Base pilot contains an unknown skill or level outside 0–5.",
                ));
            }
        }
        let mut pilot = request.base;
        let mut work = 0usize;
        let mut count = 0;
        for line in eft::lines(request.text.trim_matches(eft::is_pyfa_whitespace)) {
            count += 1;
            if count > 2048 {
                return Err(invalid("text", "At most 2048 lines are supported."));
            }
            let line = line.trim_matches(eft::is_pyfa_whitespace);
            let split = line.rfind(eft::is_pyfa_whitespace).ok_or_else(|| {
                invalid(
                    format!("text.line.{count}"),
                    "Expected a skill name followed by a level.",
                )
            })?;
            let name = line[..split].trim_end_matches(eft::is_pyfa_whitespace);
            let level = match &line[split..].trim_matches(eft::is_pyfa_whitespace) {
                &"0" => 0,
                &"1" | &"I" => 1,
                &"2" | &"II" => 2,
                &"3" | &"III" => 3,
                &"4" | &"IV" => 4,
                &"5" | &"V" => 5,
                _ => {
                    return Err(invalid(
                        format!("text.line.{count}"),
                        "Expected level 0–5 or Roman I–V.",
                    ));
                }
            };
            let id = self
                .names
                .resolve(name)
                .map_err(|ids| {
                    invalid(
                        format!("text.line.{count}"),
                        format!(
                            "Ambiguous skill name (type IDs {ids:?}). Use the exact English name."
                        ),
                    )
                })?
                .ok_or_else(|| {
                    invalid(
                        format!("text.line.{count}"),
                        "Unknown skill. Use the exact English or localized skill name.",
                    )
                })?;
            self.change_level(&mut pilot, id, Some(level), true, &mut work)?;
        }
        Ok(ImportedSkillText {
            pilot,
            lines_applied: count,
        })
    }

    pub(super) fn change_level(
        &self,
        levels: &mut impl SkillLevels,
        id: TypeId,
        level: Option<u8>,
        strict: bool,
        work: &mut usize,
    ) -> Result<bool, Issue> {
        if let Some(value) = level {
            if levels.current(id) == value {
                return Ok(false);
            }
            self.train_requirements(levels, id, strict, &mut Vec::new(), work)?;
        }
        self.set_level(levels, id, level, strict, work)?;
        Ok(true)
    }

    fn train_requirements(
        &self,
        levels: &mut impl SkillLevels,
        id: TypeId,
        strict: bool,
        stack: &mut Vec<TypeId>,
        work: &mut usize,
    ) -> Result<(), Issue> {
        if stack.len() >= 64 || stack.contains(&id) {
            return Err(invalid(
                "text",
                "Skill prerequisites exceed the supported depth or contain a cycle.",
            ));
        }
        stack.push(id);
        if let Some(requirements) = self.requirements.get(&id) {
            for &(required, level) in requirements {
                if level > 5 {
                    return Err(invalid("text", "Skill prerequisite level is unsupported."));
                }
                if self.contains(required) && levels.current(required) < level {
                    self.set_level(levels, required, Some(level), strict, work)?;
                    self.train_requirements(levels, required, strict, stack, work)?;
                }
            }
        }
        stack.pop();
        Ok(())
    }

    fn set_level(
        &self,
        levels: &mut impl SkillLevels,
        id: TypeId,
        level: Option<u8>,
        strict: bool,
        work: &mut usize,
    ) -> Result<(), Issue> {
        levels.set_level(id, level);
        if !strict {
            return Ok(());
        }
        let mut pending = vec![(id, level)];
        let mut cleared = HashSet::new();
        while let Some((skill, value)) = pending.pop() {
            if let Some(dependents) = self.dependents.get(&skill) {
                for &index in &dependents.skill_order {
                    let (dependent, minimum) = dependents.entries[index];
                    *work += 1;
                    if *work > 5_000_000 {
                        return Err(invalid(
                            "text",
                            "Skill dependency work exceeds the supported limit.",
                        ));
                    }
                    if value.is_none_or(|value| value < minimum) && cleared.insert(dependent) {
                        // Pyfa's unlearned level evaluates as zero even when the
                        // character has a nonzero default.
                        levels.set_level(dependent, None);
                        pending.push((dependent, None));
                    }
                }
            }
        }
        Ok(())
    }
}

fn current(pilot: &Pilot, id: TypeId) -> u8 {
    pilot
        .skill_levels
        .get(&id)
        .copied()
        .unwrap_or(pilot.default_skill_level)
}
