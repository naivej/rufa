//! Convert bounded Pyfa character-editor skill text to a local pilot.
use std::{
    collections::{HashMap, HashSet},
    fmt::Write,
};

use rusqlite::Connection;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{Issue, catalog_browse::BrowseIndex, eft};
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

pub(super) struct SkillTextIndex {
    requirements: HashMap<TypeId, Vec<(TypeId, u8)>>,
    dependents: HashMap<TypeId, Vec<(TypeId, u8)>>,
    alpha_clones: HashMap<i64, HashMap<TypeId, u8>>,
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

impl SkillTextIndex {
    pub(super) fn load(db: &Connection) -> Result<Self, CatalogError> {
        let mut query = db.prepare("SELECT t.typeID, t.reqskills, t.requiredfor FROM invtypes t JOIN invgroups g USING(groupID) WHERE g.categoryID = 16 ORDER BY t.typeID")?;
        let rows = query.query_map([], |row| {
            Ok((
                row.get::<_, TypeId>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        })?;
        let mut requirements = HashMap::new();
        let mut dependents = HashMap::new();
        for row in rows {
            let (id, raw, reverse) = row?;
            let parse = |raw: Option<String>| -> Result<Vec<(TypeId, u8)>, CatalogError> {
                match raw {
                    Some(raw) if !raw.is_empty() => serde_json::from_str::<OrderedSkills>(&raw)
                        .map(|entries| entries.0)
                        .map_err(|e| {
                            CatalogError::Refine(format!("invalid skill requirements: {e}"))
                        }),
                    _ => Ok(Vec::new()),
                }
            };
            requirements.insert(id, parse(raw)?);
            dependents.insert(id, parse(reverse)?);
        }
        for entries in dependents.values_mut() {
            entries.retain(|(id, _)| requirements.contains_key(id));
        }
        let mut query = db.prepare(
            "SELECT alphaCloneID, typeID, level FROM alphaClones LEFT JOIN alphaCloneSkills USING(alphaCloneID)",
        )?;
        let mut rows = query.query([])?;
        let mut alpha_clones = HashMap::<_, HashMap<_, _>>::new();
        while let Some(row) = rows.next()? {
            let skills = alpha_clones.entry(row.get(0)?).or_default();
            if let Some(id) = row.get::<_, Option<TypeId>>(1)? {
                let cap: u8 = row.get(2)?;
                if cap > 5 || !requirements.contains_key(&id) {
                    return Err(CatalogError::Refine(
                        "invalid Alpha clone skill cap".to_owned(),
                    ));
                }
                skills.insert(id, cap);
            }
        }
        Ok(Self {
            requirements,
            dependents,
            alpha_clones,
        })
    }

    pub(super) fn contains(&self, id: TypeId) -> bool {
        self.requirements.contains_key(&id)
    }

    pub(super) fn editor_text(
        &self,
        catalog: &BrowseIndex,
        pilot: &Pilot,
        condensed: bool,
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
            if condensed {
                if level <= implied.get(&skill.type_id).copied().unwrap_or_default() {
                    continue;
                }
                if !text.is_empty() {
                    text.push('\n');
                }
                write!(text, "{}\t{level}", skill.name).expect("writing to a String cannot fail");
            } else {
                writeln!(text, "{} {level}", skill.name).expect("writing to a String cannot fail");
            }
        }
        text
    }

    pub(super) fn alpha_clone(&self, id: i64) -> Option<&HashMap<TypeId, u8>> {
        self.alpha_clones.get(&id)
    }

    pub(super) fn import(
        &self,
        catalog: &eft::EftCatalog,
        request: ImportSkillText,
    ) -> Result<ImportedSkillText, Issue> {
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
            if !self.requirements.contains_key(&id) || level > 5 {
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
            let id = catalog
                .type_id(name)
                .filter(|id| self.requirements.contains_key(id))
                .ok_or_else(|| {
                    invalid(
                        format!("text.line.{count}"),
                        "Unknown exact English skill name.",
                    )
                })?;
            if current(&pilot, id) != level {
                self.train_requirements(&mut pilot, id, &mut Vec::new(), &mut work)?;
                self.set_level(&mut pilot, id, Some(level), &mut work)?;
            }
        }
        Ok(ImportedSkillText {
            pilot,
            lines_applied: count,
        })
    }

    fn train_requirements(
        &self,
        pilot: &mut Pilot,
        id: TypeId,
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
                if self.requirements.contains_key(&required) && current(pilot, required) < level {
                    self.set_level(pilot, required, Some(level), work)?;
                    self.train_requirements(pilot, required, stack, work)?;
                }
            }
        }
        stack.pop();
        Ok(())
    }

    fn set_level(
        &self,
        pilot: &mut Pilot,
        id: TypeId,
        level: Option<u8>,
        work: &mut usize,
    ) -> Result<(), Issue> {
        set_effective(pilot, id, level.unwrap_or(0));
        let mut pending = vec![(id, level)];
        let mut cleared = HashSet::new();
        while let Some((skill, value)) = pending.pop() {
            if let Some(entries) = self.dependents.get(&skill) {
                for &(dependent, minimum) in entries {
                    *work += 1;
                    if *work > 5_000_000 {
                        return Err(invalid(
                            "text",
                            "Skill dependency work exceeds the supported limit.",
                        ));
                    }
                    if value.is_none_or(|value| value < minimum) && cleared.insert(dependent) {
                        // Pyfa's None active level evaluates as zero, including
                        // when the custom character's default level is five.
                        set_effective(pilot, dependent, 0);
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

fn set_effective(pilot: &mut Pilot, id: TypeId, level: u8) {
    if level == pilot.default_skill_level {
        pilot.skill_levels.remove(&id);
    } else {
        pilot.skill_levels.insert(id, level);
    }
}
