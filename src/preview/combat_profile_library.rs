use std::{collections::BTreeMap, ops::Bound};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{
    Issue, Preview,
    combat_profiles::{CombatProfileRequest, SavedCombatProfiles, builtins},
    profile_storage::{check_schema, combat_target, combat_weights, connect, db_error},
    profiles::Attachment,
};
use crate::TargetProfile;

#[derive(Clone, Copy, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CombatProfileKind {
    DamagePatterns,
    Targets,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BrowseCombatProfiles {
    pub kind: CombatProfileKind,
    /// Omit for built-ins, or pass an attached profile to list its saved custom entries.
    pub profile: Option<u64>,
    pub after_id: Option<i64>,
    /// 1 to 100 entries, default 50.
    #[serde(default = "default_limit")]
    pub limit: usize,
}

fn default_limit() -> usize {
    50
}

#[derive(Serialize, JsonSchema)]
pub struct CombatProfilePage {
    pub source: &'static str,
    pub kind: CombatProfileKind,
    pub entries: Vec<CombatProfileEntry>,
    pub next_after_id: Option<i64>,
}

#[derive(Serialize, JsonSchema)]
pub struct CombatProfileEntry {
    pub id: i64,
    /// Pyfa's raw name, including bracketed hierarchy components.
    pub name: Option<String>,
    /// A saved name over 4096 UTF-8 bytes is omitted. Its ID and values remain available.
    pub name_oversize: bool,
    pub values: Option<CombatProfileRequest>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub issues: Vec<Issue>,
}

impl Preview {
    pub fn browse_combat_profiles(
        &self,
        request: BrowseCombatProfiles,
    ) -> Result<CombatProfilePage, Issue> {
        if !(1..=100).contains(&request.limit) {
            return Err(Issue::new(
                "invalid_page",
                "limit",
                "Use a limit from 1 to 100.",
                false,
            ));
        }
        let (source, mut entries) = match request.profile {
            Some(profile) => {
                let attachment = self.profiles()?.get(profile)?;
                ("persisted", attachment.combat_profile_entries(&request)?)
            }
            None => {
                let data = builtins();
                let entries = match request.kind {
                    CombatProfileKind::DamagePatterns => {
                        builtin_page(&data.damage, &request, damage)
                    }
                    CombatProfileKind::Targets => builtin_page(&data.targets, &request, target),
                };
                ("built_in", entries)
            }
        };
        let next_after_id = if entries.len() > request.limit {
            entries.truncate(request.limit);
            entries.last().map(|entry| entry.id)
        } else {
            None
        };
        Ok(CombatProfilePage {
            source,
            kind: request.kind,
            entries,
            next_after_id,
        })
    }
}

fn damage(weights: [f64; 4]) -> CombatProfileRequest {
    CombatProfileRequest {
        incoming_damage_weights: Some(weights),
        target: None,
    }
}

fn target(target: TargetProfile) -> CombatProfileRequest {
    CombatProfileRequest {
        incoming_damage_weights: None,
        target: Some(target),
    }
}

fn finite_values(values: &CombatProfileRequest) -> bool {
    values
        .incoming_damage_weights
        .into_iter()
        .flatten()
        .all(f64::is_finite)
        && values.target.is_none_or(|target| {
            target
                .resistances
                .into_iter()
                .chain([target.speed_m_per_s, target.radius_m])
                .chain(target.signature_radius_m)
                .chain(target.hp)
                .all(f64::is_finite)
        })
}

fn builtin_page<T: Copy>(
    rows: &BTreeMap<i64, (String, T)>,
    request: &BrowseCombatProfiles,
    values: fn(T) -> CombatProfileRequest,
) -> Vec<CombatProfileEntry> {
    let end = request.after_id.map_or(Bound::Unbounded, Bound::Excluded);
    rows.range((Bound::Unbounded, end))
        .rev()
        .take(request.limit + 1)
        .map(|(&id, (name, row))| CombatProfileEntry {
            id,
            name: Some(name.clone()),
            name_oversize: false,
            values: Some(values(*row)),
            issues: Vec::new(),
        })
        .collect()
}

impl Attachment {
    fn combat_profile_entries(
        &self,
        request: &BrowseCombatProfiles,
    ) -> Result<Vec<CombatProfileEntry>, Issue> {
        let mut db = connect(self.directory_checked()?)?;
        let snapshot = db.transaction().map_err(db_error)?;
        check_schema(&snapshot)?;
        let (table, columns) = match request.kind {
            CombatProfileKind::DamagePatterns => ("damagePatterns", ""),
            CombatProfileKind::Targets => (
                "targetResists",
                ", maxVelocity, signatureRadius, radius, hp",
            ),
        };
        let after = if request.after_id.is_some() {
            "WHERE ID > ?2"
        } else {
            ""
        };
        // Up to 8192 storage bytes can represent 4096 UTF-8 bytes in a UTF-16 profile.
        let sql = format!("SELECT ID, CASE WHEN octet_length(name) <= 8192 THEN name END,
            coalesce(octet_length(name) > 8192, 0), emAmount, thermalAmount, kineticAmount, explosiveAmount
            {columns} FROM {table} {after} ORDER BY ID LIMIT ?1");
        let entries = {
            let mut query = snapshot.prepare(&sql).map_err(db_error)?;
            let mut params = vec![(request.limit + 1) as i64];
            params.extend(request.after_id);
            let mut rows = query
                .query(rusqlite::params_from_iter(params))
                .map_err(db_error)?;
            let mut entries = Vec::new();
            while let Some(row) = rows.next().map_err(db_error)? {
                let id = row.get(0).map_err(db_error)?;
                let result = match request.kind {
                    CombatProfileKind::DamagePatterns => combat_weights(row, 3).map(damage),
                    CombatProfileKind::Targets => combat_target(row, 3).map(target),
                };
                let mut issues = Vec::new();
                let values = match result {
                    Ok(values) if finite_values(&values) => {
                        if let Err(issue) = values.resolve(
                            SavedCombatProfiles::default(),
                            "values.incoming_damage_weights",
                        ) {
                            issues.push(issue);
                        }
                        Some(values)
                    }
                    _ => {
                        issues.push(Issue::new("invalid_profile_values", "values",
                            format!("Saved combat profile {id} has missing, nonfinite or unreadable numeric values."), false));
                        None
                    }
                };
                let mut name_oversize = row.get(2).map_err(db_error)?;
                let name = match row.get::<_, Option<String>>(1) {
                    Ok(Some(name)) if name.len() > 4096 => {
                        name_oversize = true;
                        None
                    }
                    Ok(name) => name,
                    Err(_) => {
                        issues.push(Issue::new(
                            "invalid_profile_name",
                            "name",
                            format!("The name of saved combat profile {id} is not readable text."),
                            false,
                        ));
                        None
                    }
                };
                entries.push(CombatProfileEntry {
                    id,
                    name,
                    name_oversize,
                    values,
                    issues,
                });
            }
            entries
        };
        snapshot.commit().map_err(db_error)?;
        self.directory_checked()?;
        Ok(entries)
    }
}
