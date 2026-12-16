//! Edit only Pyfa's pilot-to-account association. Never access Pyfa's key or grant fields.
use super::{
    Connection, Issue, character_roster_edit::unexpected_rows, combat_profile_import::check_table,
    params, problem, storage_error,
};
use crate::preview::{
    SavedEsiLink,
    character_links::{self, MAX_LINKS},
    character_roster_edit::{CharacterRosterEdit, EsiLinkChange, UNSUPPORTED, roster_conflict},
};
use sha2::{Digest, Sha256};

const ACCOUNT_SCHEMA: &str = r#"
    CREATE TABLE "ssoCharacter" (
        "ID" INTEGER NOT NULL, client VARCHAR NOT NULL, "characterID" INTEGER NOT NULL,
        "characterName" VARCHAR NOT NULL, server VARCHAR NOT NULL, "refreshToken" VARCHAR NOT NULL,
        "accessToken" VARCHAR NOT NULL, "accessTokenExpires" DATETIME NOT NULL,
        created DATETIME, modified DATETIME, PRIMARY KEY ("ID"),
        CONSTRAINT "uix_client_server_characterID" UNIQUE (client, server, "characterID"),
        CONSTRAINT "uix_client_server_characterName" UNIQUE (client, server, "characterName"))"#;
const MAP_SCHEMA: &str = r#"
    CREATE TABLE "ssoCharacterMap" (
        "characterID" INTEGER NOT NULL, "ssoCharacterID" INTEGER NOT NULL,
        PRIMARY KEY ("characterID","ssoCharacterID"),
        FOREIGN KEY ("characterID") REFERENCES characters ("ID"),
        FOREIGN KEY ("ssoCharacterID") REFERENCES "ssoCharacter" ("ID"))"#;

pub(super) fn check_links(db: &Connection) -> Result<(), Issue> {
    check_table(db, "ssoCharacter", ACCOUNT_SCHEMA, UNSUPPORTED)?;
    check_table(db, "ssoCharacterMap", MAP_SCHEMA, UNSUPPORTED)
}

struct Selection {
    account: SavedEsiLink,
    current: Option<SavedEsiLink>,
    count: usize,
    installation: [u8; 32],
}

fn selection(db: &Connection, pilot: i64, eve: i64) -> Result<Selection, Issue> {
    if eve <= 0 {
        return Err(problem(
            "invalid_input",
            "edit.eve_character_id",
            "Use the positive EVE character ID shown by the player.",
        ));
    }
    let mut statement = db.prepare_cached(
        "SELECT ID, characterID, CASE WHEN octet_length(characterName)<=2048 THEN characterName END,
                server, CASE WHEN octet_length(client)<=128 THEN client END
           FROM ssoCharacter WHERE characterID=?1 AND server='Tranquility' LIMIT 2",
    ).map_err(storage_error)?;
    let mut rows = statement.query([eve]).map_err(storage_error)?;
    let row = rows.next().map_err(storage_error)?.ok_or_else(|| {
        problem(
            "esi_character_not_saved",
            "edit.eve_character_id",
            "This Tranquility character is not saved in this Pyfa profile. Use Manage ESI Characters in Pyfa first.",
        )
    })?;
    let account = character_links::account(row)?;
    // Bind the stored installation marker to this row without retaining or displaying the marker.
    let marker = row
        .get_ref(4)
        .map_err(storage_error)?
        .as_str()
        .map_err(|_| character_links::invalid())?;
    // Pyfa config.getClientSecret() returns a lowercase SHA3-256 hex digest.
    if marker.len() != 64
        || !marker
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(character_links::invalid());
    }
    let mut hash = Sha256::new();
    hash.update(b"rufa.saved-esi-link.v1");
    hash.update(account.saved_account_id.to_le_bytes());
    hash.update(account.eve_character_id.to_le_bytes());
    hash.update(marker.as_bytes());
    let installation = hash.finalize().into();
    if rows.next().map_err(storage_error)?.is_some() {
        return Err(problem(
            "ambiguous_esi_character",
            "edit.eve_character_id",
            "This EVE ID occurs under more than one Pyfa installation. Select the account in Pyfa instead.",
        ));
    }
    let (mut links, index) = character_links::read(db, pilot, Some(account.saved_account_id))?;
    let count = links.len();
    let current = index.map(|i| links.swap_remove(i));
    Ok(Selection {
        account,
        current,
        count,
        installation,
    })
}

pub(in crate::preview) fn refresh_link(
    db: &Connection,
    pilot: i64,
    eve: i64,
) -> Result<(SavedEsiLink, [u8; 32]), Issue> {
    let selected = selection(db, pilot, eve).map_err(|mut error| {
        if error.field == "edit.eve_character_id" {
            error.field = "eve_character_id".into();
        }
        error
    })?;
    if selected.current.as_ref() != Some(&selected.account) {
        return Err(problem(
            "esi_link_mismatch",
            "eve_character_id",
            "The selected pilot is not linked to that EVE character. Check include_esi_links with inspect_pyfa_character.",
        ));
    }
    Ok((selected.account, selected.installation))
}

pub(in crate::preview) fn plan_link(
    db: &Connection,
    edit: &CharacterRosterEdit,
    committing: bool,
) -> Result<Option<(EsiLinkChange, [u8; 32])>, Issue> {
    let (pilot, eve, replace, link) = match edit {
        CharacterRosterEdit::LinkEsi {
            character_id,
            eve_character_id,
            replace_eve_character_id,
        } => (
            *character_id,
            *eve_character_id,
            *replace_eve_character_id,
            true,
        ),
        CharacterRosterEdit::UnlinkEsi {
            character_id,
            eve_character_id,
        } => (*character_id, *eve_character_id, None, false),
        _ => return Ok(None),
    };
    let state = selection(db, pilot, eve).map_err(|error| {
        if committing
            && matches!(
                error.code,
                "ambiguous_esi_character"
                    | "esi_character_not_saved"
                    | "invalid_esi_link"
                    | "ambiguous_esi_link"
            )
        {
            roster_conflict()
        } else {
            error
        }
    })?;
    if state
        .current
        .as_ref()
        .is_some_and(|link| link.server != "Tranquility")
    {
        return Err(if committing {
            roster_conflict()
        } else {
            problem(
                "esi_link_mismatch",
                "edit.eve_character_id",
                "The pilot has an EVE link on another server for this installation. Review that link in Pyfa before switching.",
            )
        });
    }
    let wrong_target = || {
        if committing {
            roster_conflict()
        } else {
            problem(
                "esi_link_mismatch",
                "edit.eve_character_id",
                "The requested link does not match this pilot and Pyfa installation. Inspect esi_links first. To switch, supply the current ID as replace_eve_character_id.",
            )
        }
    };
    let already = state.current.as_ref() == Some(&state.account);
    if link {
        if let Some(expected) = replace {
            if state.current.as_ref().map(|a| a.eve_character_id) != Some(expected) {
                return Err(wrong_target());
            }
        } else if state.current.is_some() && !already {
            return Err(wrong_target());
        }
        if state.current.is_none() && state.count >= MAX_LINKS {
            return Err(character_links::limit());
        }
    } else if !already {
        return Err(wrong_target());
    }
    let change = EsiLinkChange {
        before: state.current,
        after: link.then_some(state.account),
    };
    Ok(Some((change, state.installation)))
}

pub(super) fn matches_link(
    db: &Connection,
    pilot: i64,
    change: &EsiLinkChange,
    installation: Option<[u8; 32]>,
    written: bool,
) -> Result<bool, Issue> {
    let Some(target) = change.after.as_ref().or(change.before.as_ref()) else {
        return Ok(false);
    };
    let state = match selection(db, pilot, target.eve_character_id) {
        Err(err)
            if matches!(
                err.code,
                "esi_character_not_saved"
                    | "ambiguous_esi_character"
                    | "invalid_esi_link"
                    | "ambiguous_esi_link"
                    | "resource_limit"
            ) =>
        {
            return Ok(false);
        }
        other => other?,
    };
    let expected = if written {
        &change.after
    } else {
        &change.before
    };
    Ok(installation == Some(state.installation)
        && &state.account == target
        && &state.current == expected)
}

pub(super) fn write_link(
    db: &Connection,
    pilot: i64,
    change: &EsiLinkChange,
) -> Result<u64, Issue> {
    let mut changed = 0;
    if let Some(old) = &change.before {
        if db
            .execute(
                "DELETE FROM ssoCharacterMap WHERE characterID=?1 AND ssoCharacterID=?2",
                params![pilot, old.saved_account_id],
            )
            .map_err(storage_error)?
            != 1
        {
            return Err(unexpected_rows());
        }
        changed += 1;
    }
    if let Some(new) = &change.after {
        if db
            .execute(
                "INSERT OR ABORT INTO ssoCharacterMap (characterID,ssoCharacterID) VALUES (?1,?2)",
                params![pilot, new.saved_account_id],
            )
            .map_err(storage_error)?
            != 1
        {
            return Err(unexpected_rows());
        }
        changed += 1;
    }
    Ok(changed)
}
