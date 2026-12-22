use rusqlite::Connection;

use super::{SkillIndex, db_error, level, problem, visit_pilot_skills};
use crate::{
    Fit, ImplantSource, Pilot, TypeId,
    preview::{
        characters::effective_saved_pilot,
        model::{CapturedPropulsionContext, CapturedPropulsionImplant, Issue},
    },
    refine_propulsion::{CRYSTAL_ALPHA, ROGUE_NAVIGATION},
};

pub(super) const FIT_IMPLANT_REVISION_ROWS: &str =
    "SELECT links.implantID, implants.* FROM fitImplants AS links
     LEFT JOIN implants ON implants.ID=links.implantID WHERE links.fitID=?1 ORDER BY links.implantID";
pub(super) const CHARACTER_IMPLANT_REVISION_ROWS: &str =
    "SELECT links.implantID, implants.* FROM charImplants AS links
     LEFT JOIN implants ON implants.ID=links.implantID WHERE links.charID=?1 ORDER BY links.implantID";

pub(super) fn read_context(
    db: &Connection,
    fit_id: i64,
    implant_location: i64,
    (pilot_id, pilot_name, default, alpha): (i64, &str, Option<i64>, Option<i64>),
    index: &SkillIndex,
) -> Result<(Pilot, CapturedPropulsionContext), Issue> {
    let caps = match alpha {
        None | Some(0) => None,
        Some(id) => Some(index.alpha_clone(id).ok_or_else(|| {
            problem(
                "unsupported_pilot",
                "fit.pilot",
                "The saved Alpha clone has no pinned skill caps.",
            )
        })?),
    };
    if pilot_name.trim().is_empty() || pilot_name.contains('\0') {
        return Err(problem(
            "unsupported_pilot",
            "pilot.name",
            "The selected pilot must have a saved name.",
        ));
    }
    let default_skill_level = default
        .map(|raw| level(Some(raw), "pilot.default_skill_level"))
        .transpose()?;
    let mut saved_skill_levels = std::collections::BTreeMap::new();
    let mut invalid = None;
    visit_pilot_skills(db, pilot_id, None, |id, value| {
        if !index.contains(id) || saved_skill_levels.insert(id, value).is_some() {
            invalid.get_or_insert(id);
        }
    })?;
    if let Some(id) = invalid {
        return Err(problem(
            "unsupported_pilot",
            "pilot.skills",
            format!("Saved skill {id} is unknown or repeated."),
        ));
    }
    let pilot = effective_saved_pilot(index, &saved_skill_levels, default_skill_level, caps);
    let fit_implants = read_implants(db, fit_id, ImplantSource::Fit)?;
    let character_implants = read_implants(db, pilot_id, ImplantSource::Character)?;
    if fit_implants.iter().any(|fit| {
        character_implants
            .iter()
            .any(|character| character.implant_id == fit.implant_id)
    }) {
        return Err(problem(
            "unsupported_propulsion_implants",
            "fit.implants",
            "The fit and pilot must have independent saved implant rows.",
        ));
    }
    let (source, applicable_implants) = if implant_location == 1 {
        (ImplantSource::Character, character_implants.clone())
    } else {
        (ImplantSource::Fit, fit_implants.clone())
    };
    let pilot_display_name = if caps.is_some() {
        format!("{pilot_name} (α)")
    } else {
        pilot_name.to_owned()
    };
    let modified = db
        .query_row(
            "SELECT CASE WHEN octet_length(modified) <= 128 THEN modified END,
                octet_length(modified) > 128 FROM fits WHERE ID=?1",
            [fit_id],
            |row| Ok((row.get(0)?, row.get::<_, Option<bool>>(1)?)),
        )
        .map_err(db_error)?;
    if modified.1 == Some(true) {
        return Err(problem(
            "resource_limit",
            "fit.modified",
            "The saved modification time exceeds the supported length.",
        ));
    }
    Ok((
        pilot,
        CapturedPropulsionContext {
            source,
            character_implants,
            fit_implants,
            applicable_implants,
            pilot_display_name,
            alpha_clone_id: alpha,
            default_skill_level,
            saved_skill_levels,
            modified: modified.0,
        },
    ))
}

fn read_implants(
    db: &Connection,
    id: i64,
    source: ImplantSource,
) -> Result<Vec<CapturedPropulsionImplant>, Issue> {
    let (sql, field) = match source {
        ImplantSource::Fit => (FIT_IMPLANT_REVISION_ROWS, "fit.implants"),
        ImplantSource::Character => (CHARACTER_IMPLANT_REVISION_ROWS, "pilot.implants"),
    };
    // Two supported implant slots. Read one additional row to identify overflows.
    let sql = format!("{sql} LIMIT 3");
    let mut statement = db.prepare(&sql).map_err(db_error)?;
    let mut rows = statement.query([id]).map_err(db_error)?;
    let mut implants: Vec<CapturedPropulsionImplant> = Vec::new();
    let invalid = || {
        problem(
            "unsupported_propulsion_implants",
            field,
            "Use up to one High-grade Crystal Alpha and one Rogue Navigation NN-603 per saved implant list, with known enabled states.",
        )
    };
    while let Some(row) = rows.next().map_err(db_error)? {
        let implant_id: i64 = row.get(0).map_err(db_error)?;
        let type_id = row
            .get::<_, Option<i64>>("itemID")
            .map_err(db_error)?
            .and_then(|id| TypeId::try_from(id).ok())
            .filter(|id| matches!(*id, CRYSTAL_ALPHA | ROGUE_NAVIGATION))
            .ok_or_else(invalid)?;
        let active = match row.get::<_, Option<i64>>("active").map_err(db_error)? {
            Some(0) => false,
            Some(1) => true,
            _ => return Err(invalid()),
        };
        if implant_id <= 0 || implants.iter().any(|implant| implant.type_id == type_id) {
            return Err(invalid());
        }
        implants.push(CapturedPropulsionImplant {
            implant_id,
            type_id,
            active,
        });
    }
    Ok(implants)
}

pub(super) fn check_prerequisites(
    index: &SkillIndex,
    pilot: &Pilot,
    fit: &Fit,
    applicable_implants: &[CapturedPropulsionImplant],
) -> Result<(), Issue> {
    let types = std::iter::once(fit.ship_type_id)
        .chain(fit.modules.iter().map(|module| module.type_id))
        .chain(applicable_implants.iter().map(|implant| implant.type_id));
    if let Some(skill) = types
        .into_iter()
        .find_map(|id| index.unmet_nested_prerequisite(pilot, id))
    {
        return Err(problem(
            "unsupported_pilot",
            "fit.pilot",
            format!("The saved pilot is missing an indirect fitting prerequisite, skill {skill}."),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preview::catalog_browse::BrowseIndex;

    #[test]
    #[ignore = "requires the pinned Pyfa eve.db"]
    fn saved_propulsion_rejects_unmet_indirect_prerequisites() {
        let database = std::env::var_os("RUFA_EVE_DB").expect("set RUFA_EVE_DB");
        let db = Connection::open_with_flags(database, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
        let catalog = BrowseIndex::load(&db, crate::preview::GameDataLanguage::En).unwrap();
        let index = SkillIndex::load(&db, &catalog).unwrap();
        let fit = serde_json::from_value(serde_json::json!({
            "ship_type_id": 602,
            "modules": [
                {"type_id": 439, "state": "active", "slot_index": 0},
                {"type_id": 11577, "state": "online", "slot_index": 0}
            ]
        }))
        .unwrap();
        let implants = [CapturedPropulsionImplant {
            implant_id: 1,
            type_id: ROGUE_NAVIGATION,
            active: true,
        }];
        let mut pilot = Pilot {
            default_skill_level: 5,
            skill_levels: [(11579, 0), (3411, 1)].into(),
        };

        check_prerequisites(&index, &pilot, &fit, &implants).unwrap();

        pilot.skill_levels.insert(3402, 2); // Cybernetics I also lacks Science III.
        let issue = check_prerequisites(&index, &pilot, &fit, &implants).unwrap_err();
        assert_eq!(
            (issue.code, issue.field.as_str()),
            ("unsupported_pilot", "fit.pilot")
        );
        assert!(issue.detail.contains("3402"));
        check_prerequisites(&index, &pilot, &fit, &[]).unwrap();

        pilot.skill_levels.insert(3426, 3); // Cloaking also lacks CPU Management IV.
        let issue = check_prerequisites(&index, &pilot, &fit, &[]).unwrap_err();
        assert_eq!(
            (issue.code, issue.field.as_str()),
            ("unsupported_pilot", "fit.pilot")
        );
        assert!(issue.detail.contains("3426"));
    }
}
