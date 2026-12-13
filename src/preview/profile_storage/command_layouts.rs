//! Read a complete set of registerable layouts in the command association snapshot.
//! The caller still selects the fleet links. No workspace or save authority is created.

use super::{
    SAVED_FIT_TEXT_BYTES, SavedModuleAdmission, bounded_name, check_equipment_tables, command_flag,
    db_error, persisted_damage_weights, problem, read_module_rows, saved_fit_label,
};
use crate::{
    Fit, FitImplant, TypeId,
    preview::{
        Issue,
        characters::CharacterPreset,
        fleet,
        saved_browser::{SavedCommandLayout, SavedCommandSources},
        validate_fit_title,
    },
    refine_data::{KESTREL, VULTURE},
};
use rusqlite::{Connection, OptionalExtension};

pub(super) fn read(
    db: &Connection,
    sources: &SavedCommandSources,
) -> Result<Vec<SavedCommandLayout>, Issue> {
    if sources.command_fits.len() + 1 > fleet::MAX_SHIPS {
        return Err(problem(
            "invalid_count",
            "layouts",
            "Use at most five attached boosters, or omit include_layouts to inspect the links.",
        ));
    }
    if sources.command_fits.len() + sources.generic_links.len() > fleet::MAX_LINKS {
        return Err(problem(
            "invalid_count",
            "links",
            "Use at most eight links, or omit include_layouts to inspect the links.",
        ));
    }
    for (index, link) in sources.generic_links.iter().enumerate() {
        if link.link_type != "shield_harmonizing" || !(0..=5).contains(&link.strength) {
            return Err(problem(
                "unsupported_fleet_link",
                &format!("generic_links[{index}]"),
                "Use Shield Harmonizing at strength 0 through 5, or omit include_layouts to inspect other links.",
            ));
        }
    }
    let recipient = std::iter::once((sources.fit_id, KESTREL));
    let boosters = sources.command_fits.iter().map(|row| (row.fit_id, VULTURE));
    recipient
        .chain(boosters)
        .enumerate()
        .map(|(index, (id, hull))| {
            layout(db, id, hull).map_err(|mut issue| {
                issue.field = format!("layouts[{index}].{}", issue.field);
                issue.detail = format!("Saved fit {id}. {}", issue.detail);
                issue
            })
        })
        .collect()
}

fn layout(db: &Connection, id: i64, hull: TypeId) -> Result<SavedCommandLayout, Issue> {
    let (label, pilot_id, damage, settings) = db
        .query_row(
            "SELECT ID, CASE WHEN octet_length(name) <= ?2 THEN name END, octet_length(name) > ?2,
                shipID, characterID, damagePatternID,
                systemSecurity IS 0 AND implantLocation IS 0 AND pilotSecurity IS NULL
                AND booster IS 0 AND modeID IS NULL AND coalesce(ignoreRestrictions, 0) = 0
                AND targetResistsID IS NULL AND builtinTargetResistsID IS NULL
                AND coalesce(builtinDamagePatternID, -1) = -1
         FROM fits WHERE ID=?1",
            (id, SAVED_FIT_TEXT_BYTES * 2),
            |row| {
                Ok((
                    saved_fit_label(row)?,
                    row.get::<_, Option<i64>>(4)?,
                    row.get::<_, Option<i64>>(5)?,
                    row.get::<_, bool>(6)?,
                ))
            },
        )
        .optional()
        .map_err(db_error)?
        .ok_or_else(|| {
            problem(
                "fit_not_found",
                "fit_id",
                "The linked command fit does not exist.",
            )
        })?;
    if label.ship_type_id != Some(i64::from(hull)) {
        return Err(problem(
            "unsupported_ship",
            "fit.ship",
            "Use a Kestrel recipient with Vulture command sources.",
        ));
    }
    let title = bounded_name(label.name, Some(label.name_oversize), "fit.name")?;
    validate_fit_title(&title)?;
    let uniform = match damage {
        Some(key) => persisted_damage_weights(db, key)? == Some([25.0; 4]),
        None => true,
    };
    if !settings || !uniform {
        return Err(problem(
            "unsupported_fit_settings",
            "fit.settings",
            "Use high security, fit implants, Uniform damage, no target and standard fitting restrictions.",
        ));
    }
    // Pyfa resolves All 5 by the first exact name match, ignoring stored skill levels.
    let preset = CharacterPreset::All5;
    let builtin = db
        .query_row(
            "SELECT ID IS ?1 AND ID > 0 AND alphaCloneID IS NULL FROM characters
         WHERE name = ?2 ORDER BY ID LIMIT 1",
            (pilot_id, preset.name()),
            |row| row.get::<_, bool>(0),
        )
        .optional()
        .map_err(db_error)?;
    if builtin != Some(true) {
        return Err(problem(
            "unsupported_pilot",
            "fit.pilot",
            "Use Pyfa's built-in All 5 pilot without an Alpha clone.",
        ));
    }
    check_equipment_tables(db, id, hull, super::FitRead::Fit, hull == KESTREL)?;
    // Count the Vulture's entire rack, including empty highs beyond the saved export scope.
    let rows = read_module_rows(
        db,
        id,
        fleet::racks(hull),
        SavedModuleAdmission::CommandLayout,
        false,
        |_, _, _| {},
        |module, charge| module.charges.contains(&charge),
    )?;
    let mut fit = Fit::from_modules(hull, rows.modules);
    let mut implants = db
        .prepare(
            "SELECT i.itemID, i.active FROM fitImplants f LEFT JOIN implants i ON f.implantID=i.ID
         WHERE f.fitID=?1 ORDER BY f.implantID LIMIT 2",
        )
        .map_err(db_error)?;
    let mut rows = implants.query([id]).map_err(db_error)?;
    while let Some(row) = rows.next().map_err(db_error)? {
        let type_id = row
            .get::<_, Option<TypeId>>(0)
            .map_err(db_error)?
            .ok_or_else(|| {
                problem(
                    "unresolved_implant",
                    "fit.implants",
                    "The linked implant has no type.",
                )
            })?;
        fit.implants.push(FitImplant {
            type_id,
            active: Some(command_flag(row, 1, "fit.implants.active")?),
        });
    }
    let fit = fleet::normalize_fit(fit)?;
    if hull == KESTREL && !fleet::is_fitted_kestrel(&fit) {
        return Err(problem(
            "unsupported_fleet_fit",
            "fit.modules",
            "Use the fitted Kestrel command recipient from describe_environment.",
        ));
    }
    Ok(SavedCommandLayout {
        fit_id: id,
        title,
        pilot: preset,
        fit,
    })
}
