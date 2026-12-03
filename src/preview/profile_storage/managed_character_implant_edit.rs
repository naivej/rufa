//! Plan and apply Pyfa Character Editor changes to physical implant rows.
use super::{
    Connection, Issue,
    character_roster_edit::{check_character_implant_schema, unexpected_rows},
    combat_profile_import::check_table,
    params, problem, pyfa_modified_now, storage_error,
};
use crate::{
    TypeId,
    preview::{
        catalog_browse::BrowseIndex,
        character_roster_edit::{
            CharacterImplantChange, CharacterRosterEdit, CharacterRosterImplant, UNSUPPORTED,
        },
    },
    refine_propulsion::{CRYSTAL_ALPHA, ROGUE_NAVIGATION},
};

pub(super) const FIT_IMPLANTS_SCHEMA: &str = "
    CREATE TABLE fitImplants (fitID INTEGER, implantID INTEGER NOT NULL, PRIMARY KEY (implantID),
        FOREIGN KEY (fitID) REFERENCES fits (ID), FOREIGN KEY (implantID) REFERENCES implants (ID))";
pub(super) const IMPLANT_SET_MAP_SCHEMA: &str = "
    CREATE TABLE implantSetMap (setID INTEGER, implantID INTEGER NOT NULL, PRIMARY KEY (implantID),
        FOREIGN KEY (setID) REFERENCES implantSets (ID), FOREIGN KEY (implantID) REFERENCES implants (ID))";
const MAX_CHARACTER_IMPLANTS: usize = 10;

pub(in crate::preview) fn check_character_implant_edit_schema(
    db: &Connection,
) -> Result<(), Issue> {
    check_character_implant_schema(db)?;
    check_table(db, "fitImplants", FIT_IMPLANTS_SCHEMA, UNSUPPORTED)?;
    check_table(db, "implantSetMap", IMPLANT_SET_MAP_SCHEMA, UNSUPPORTED)
}

pub(in crate::preview) fn next_character_implant_id(db: &Connection) -> Result<i64, Issue> {
    let greatest = db
        .query_row("SELECT MAX(ID) FROM implants", [], |row| {
            row.get::<_, Option<i64>>(0)
        })
        .map_err(storage_error)?
        .unwrap_or(0);
    greatest.checked_add(1).filter(|&id| id > 0).ok_or_else(|| {
        problem(
            "resource_limit",
            "edit.type_id",
            "Pyfa's next implant ID is outside the supported positive range.",
        )
    })
}

pub(in crate::preview) fn plan_character_implant_change(
    db: &Connection,
    edit: &CharacterRosterEdit,
    character_id: i64,
    insert_id: Option<i64>,
    catalog: &BrowseIndex,
) -> Result<CharacterImplantChange, Issue> {
    let mut query = db
        .prepare_cached(
            "SELECT ci.implantID,
                CASE WHEN typeof(i.itemID)='integer' THEN i.itemID END,
                CASE WHEN typeof(i.active)='integer' THEN i.active END,
                EXISTS(SELECT 1 FROM fitImplants fi WHERE fi.implantID=ci.implantID)
                OR EXISTS(SELECT 1 FROM implantSetMap si WHERE si.implantID=ci.implantID)
         FROM charImplants ci LEFT JOIN implants i ON i.ID=ci.implantID
         WHERE ci.charID=?1 LIMIT ?2",
        )
        .map_err(storage_error)?;
    let mut rows = query
        .query(params![character_id, MAX_CHARACTER_IMPLANTS as i64 + 1])
        .map_err(storage_error)?;
    let invalid_row = || {
        problem(
            UNSUPPORTED,
            "edit.character_id",
            "The saved pilot has a missing, invalid or duplicate-slot implant row.",
        )
    };
    let mut current: Vec<(i64, CharacterRosterImplant)> = Vec::new();
    while let Some(row) = rows.next().map_err(storage_error)? {
        if current.len() == MAX_CHARACTER_IMPLANTS {
            return Err(problem(
                "resource_limit",
                "edit.character_id",
                "A pilot implant edit supports up to ten saved slot rows.",
            ));
        }
        let implant_id: i64 = row.get(0).map_err(storage_error)?;
        let type_id = row
            .get::<_, Option<i64>>(1)
            .map_err(storage_error)?
            .and_then(|id| TypeId::try_from(id).ok())
            .ok_or_else(invalid_row)?;
        let slot = catalog
            .implant_slot(type_id)
            .filter(|slot| (1..=10).contains(slot))
            .ok_or_else(invalid_row)?;
        let active = match row.get::<_, Option<i64>>(2).map_err(storage_error)? {
            Some(0) => false,
            Some(1) => true,
            _ => return Err(invalid_row()),
        };
        if implant_id <= 0 || current.iter().any(|(used, _)| *used == slot) {
            return Err(invalid_row());
        }
        if row.get::<_, bool>(3).map_err(storage_error)? {
            return Err(problem(
                UNSUPPORTED,
                "edit.character_id",
                "The saved pilot shares a physical implant with a fit or an implant set.",
            ));
        }
        current.push((
            slot,
            CharacterRosterImplant {
                implant_id: Some(implant_id),
                type_id,
                active,
            },
        ));
    }

    match edit {
        CharacterRosterEdit::AddImplant { type_id, .. } => {
            let slot = catalog
                .implant_slot(*type_id)
                .filter(|_| supported(*type_id))
                .ok_or_else(|| unsupported_type("edit.type_id"))?;
            let id = insert_id.expect("implant add planned an ID");
            if !unused_implant_id(db, id)? {
                return Err(problem(
                    UNSUPPORTED,
                    "edit.type_id",
                    "A dangling profile link already references Pyfa's next physical implant ID.",
                ));
            }
            let before = current
                .into_iter()
                .find_map(|(used, row)| (used == slot).then_some(row));
            if before.as_ref().is_some_and(|row| !supported(row.type_id)) {
                return Err(problem(
                    UNSUPPORTED,
                    "edit.type_id",
                    "This slot contains an implant outside the supported replacement scope.",
                ));
            }
            Ok(CharacterImplantChange {
                slot,
                before,
                after: Some(CharacterRosterImplant {
                    implant_id: None,
                    type_id: *type_id,
                    active: true,
                }),
            })
        }
        CharacterRosterEdit::RemoveImplant { implant_id, .. } => {
            let (slot, before) = current
                .into_iter()
                .find(|(_, row)| row.implant_id == Some(*implant_id))
                .ok_or_else(|| {
                    problem(
                        "character_implant_not_found",
                        "edit.implant_id",
                        "Use a physical implant ID from this saved pilot's implant list.",
                    )
                })?;
            if !supported(before.type_id) {
                return Err(unsupported_type("edit.implant_id"));
            }
            Ok(CharacterImplantChange {
                slot,
                before: Some(before),
                after: None,
            })
        }
        _ => unreachable!("only implant edits plan a physical change"),
    }
}

fn supported(type_id: TypeId) -> bool {
    matches!(type_id, CRYSTAL_ALPHA | ROGUE_NAVIGATION)
}

fn unsupported_type(field: &str) -> Issue {
    problem(
        UNSUPPORTED,
        field,
        "Pilot implant edits support Rogue Navigation NN-603 and High-grade Crystal Alpha.",
    )
}

fn links_outside_character(db: &Connection, id: i64) -> Result<bool, Issue> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM fitImplants WHERE implantID=?1)
             OR EXISTS(SELECT 1 FROM implantSetMap WHERE implantID=?1)",
        [id],
        |row| row.get(0),
    )
    .map_err(storage_error)
}

fn unused_implant_id(db: &Connection, id: i64) -> Result<bool, Issue> {
    let no_row_or_character_link: bool = db
        .query_row(
            "SELECT NOT (EXISTS(SELECT 1 FROM implants WHERE ID=?1)
                  OR EXISTS(SELECT 1 FROM charImplants WHERE implantID=?1))",
            [id],
            |row| row.get(0),
        )
        .map_err(storage_error)?;
    Ok(no_row_or_character_link && !links_outside_character(db, id)?)
}

pub(super) fn implant_preimage_matches(
    db: &Connection,
    change: &CharacterImplantChange,
    insert_id: Option<i64>,
) -> Result<bool, Issue> {
    if let Some(id) = insert_id
        && (next_character_implant_id(db)? != id || !unused_implant_id(db, id)?)
    {
        return Ok(false);
    }
    match change.before.as_ref().and_then(|row| row.implant_id) {
        Some(id) => Ok(!links_outside_character(db, id)?),
        None => Ok(true),
    }
}

pub(super) fn write_implant_change(
    db: &Connection,
    character_id: i64,
    change: &mut CharacterImplantChange,
    insert_id: Option<i64>,
) -> Result<u64, Issue> {
    let mut changed_rows = 0;
    if let Some(after) = &mut change.after {
        // Pyfa flushes the new row before deleting a displaced orphan. This
        // preserves SQLite's next ROWID when the displaced row was the highest.
        let id = insert_id.expect("implant add planned an ID");
        if db
            .execute(
                "INSERT OR ABORT INTO implants (itemID, active, created) VALUES (?1, 1, ?2)",
                params![after.type_id, pyfa_modified_now(db)?],
            )
            .map_err(storage_error)?
            != 1
            || db.last_insert_rowid() != id
            || db
                .execute(
                    "INSERT OR ABORT INTO charImplants (charID, implantID) VALUES (?1, ?2)",
                    params![character_id, id],
                )
                .map_err(storage_error)?
                != 1
        {
            return Err(unexpected_rows());
        }
        after.implant_id = Some(id);
        changed_rows += 2;
    }
    if let Some(before) = &change.before {
        let id = before.implant_id.expect("existing implant has an ID");
        if db
            .execute(
                "DELETE FROM charImplants WHERE charID=?1 AND implantID=?2",
                params![character_id, id],
            )
            .map_err(storage_error)?
            != 1
            || db
                .execute(
                    "DELETE FROM implants WHERE ID=?1 AND itemID=?2 AND active=?3",
                    params![id, before.type_id, before.active],
                )
                .map_err(storage_error)?
                != 1
        {
            return Err(unexpected_rows());
        }
        changed_rows += 2;
    }
    if !implant_result_matches(db, character_id, change)? {
        return Err(unexpected_rows());
    }
    Ok(changed_rows)
}

pub(super) fn implant_result_matches(
    db: &Connection,
    character_id: i64,
    change: &CharacterImplantChange,
) -> Result<bool, Issue> {
    if let Some(before) = &change.before {
        let id = before
            .implant_id
            .ok_or_else(|| storage_error("The recorded removed implant has no physical ID."))?;
        if !unused_implant_id(db, id)? {
            return Ok(false);
        }
    }
    let Some(after) = &change.after else {
        return Ok(true);
    };
    let id = after
        .implant_id
        .ok_or_else(|| storage_error("The recorded added implant has no physical ID."))?;
    let matches: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM charImplants ci JOIN implants i ON i.ID=ci.implantID
                       WHERE ci.implantID=?1 AND ci.charID=?2 AND i.itemID=?3 AND i.active=?4)",
            params![id, character_id, after.type_id, after.active],
            |row| row.get(0),
        )
        .map_err(storage_error)?;
    Ok(matches && !links_outside_character(db, id)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacing_then_removing_pilot_implant_preserves_other_owners_and_detects_id_reuse() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "PRAGMA foreign_keys=OFF;
             CREATE TABLE implants (ID INTEGER NOT NULL, itemID INTEGER, active BOOLEAN,
                                    created DATETIME, modified DATETIME, PRIMARY KEY (ID));
             CREATE TABLE charImplants (charID INTEGER, implantID INTEGER NOT NULL, PRIMARY KEY (implantID),
                         FOREIGN KEY (charID) REFERENCES characters (ID), FOREIGN KEY (implantID) REFERENCES implants (ID));
             CREATE TABLE \"fitImplants\" (\"fitID\" INTEGER, \"implantID\" INTEGER NOT NULL, PRIMARY KEY (\"implantID\"),
                         FOREIGN KEY (\"fitID\") REFERENCES fits (\"ID\"), FOREIGN KEY (\"implantID\") REFERENCES implants (\"ID\"));
             CREATE TABLE \"implantSetMap\" (\"setID\" INTEGER, \"implantID\" INTEGER NOT NULL, PRIMARY KEY (\"implantID\"),
                         FOREIGN KEY (\"setID\") REFERENCES \"implantSets\" (\"ID\"), FOREIGN KEY (\"implantID\") REFERENCES implants (\"ID\"));
             INSERT INTO implants VALUES (1, 20121, 1, NULL, NULL), (2, 13237, 1, NULL, NULL),
                                         (3, 13237, 0, NULL, NULL), (4, 13237, 1, NULL, NULL);
             INSERT INTO charImplants VALUES (1, 1), (1, 3), (2, 4);
             INSERT INTO fitImplants VALUES (1, 2);",
        )
        .unwrap();

        let new_id = next_character_implant_id(&db).unwrap();
        assert_eq!(new_id, 5);
        let mut replacement = CharacterImplantChange {
            slot: 6,
            before: Some(CharacterRosterImplant {
                implant_id: Some(3),
                type_id: ROGUE_NAVIGATION,
                active: false,
            }),
            after: Some(CharacterRosterImplant {
                implant_id: None,
                type_id: ROGUE_NAVIGATION,
                active: true,
            }),
        };
        assert!(implant_preimage_matches(&db, &replacement, Some(new_id)).unwrap());
        db.execute("INSERT INTO implantSetMap VALUES (1, 5)", [])
            .unwrap();
        assert!(!implant_preimage_matches(&db, &replacement, Some(new_id)).unwrap());
        db.execute("DELETE FROM implantSetMap", []).unwrap();

        assert_eq!(
            write_implant_change(&db, 1, &mut replacement, Some(new_id)).unwrap(),
            4
        );
        assert!(implant_result_matches(&db, 1, &replacement).unwrap());
        let related: i64 = db.query_row(
            "SELECT count(*) FROM implants WHERE ID IN (1, 2, 4) AND active=1 AND created IS NULL
             AND (SELECT count(*) FROM fitImplants WHERE fitID=1 AND implantID=2)=1
             AND (SELECT count(*) FROM charImplants WHERE charID=1 AND implantID=1)=1
             AND (SELECT count(*) FROM charImplants WHERE charID=2 AND implantID=4)=1",
            [], |row| row.get(0),
        ).unwrap();
        check_character_implant_edit_schema(&db).unwrap();
        assert_eq!(related, 3);
        let valid_stamp: bool = db
            .query_row(
                "SELECT length(created)=26 AND modified IS NULL FROM implants WHERE ID=?1",
                [new_id],
                |row| row.get(0),
            )
            .unwrap();
        assert!(valid_stamp);

        let mut removal = CharacterImplantChange {
            slot: 6,
            before: replacement.after.take(),
            after: None,
        };
        assert_eq!(write_implant_change(&db, 1, &mut removal, None).unwrap(), 2);
        assert!(implant_result_matches(&db, 1, &removal).unwrap());
        db.execute(
            "INSERT INTO implants (itemID, active) VALUES (?1, 1)",
            [ROGUE_NAVIGATION],
        )
        .unwrap();
        assert_eq!(db.last_insert_rowid(), new_id);
        assert!(!implant_result_matches(&db, 1, &removal).unwrap());
    }
}
