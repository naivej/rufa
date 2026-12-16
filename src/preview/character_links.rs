//! Read only the public identities linked to one saved pilot. A saved link does not prove consent.

use rusqlite::{Connection, Row, params};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{Issue, profile_storage::db_error};

pub(super) const MAX_LINKS: usize = 64;

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
pub struct SavedEsiLink {
    /// Pyfa's local record ID. This is not an EVE character ID or a connection handle.
    pub saved_account_id: i64,
    pub eve_character_id: i64,
    pub name: String,
    pub server: String,
}

pub(super) fn invalid() -> Issue {
    Issue::new(
        "invalid_esi_link",
        "character_id",
        "The saved EVE link is incomplete or invalid. Check Manage ESI Characters in Pyfa.",
        false,
    )
}

pub(super) fn account(row: &Row<'_>) -> Result<SavedEsiLink, Issue> {
    let value = SavedEsiLink {
        saved_account_id: row.get(0).map_err(|_| invalid())?,
        eve_character_id: row.get(1).map_err(|_| invalid())?,
        name: row.get(2).map_err(|_| invalid())?,
        server: row.get(3).map_err(|_| invalid())?,
    };
    if value.saved_account_id <= 0
        || value.eve_character_id <= 0
        || value.name.trim().is_empty()
        || value.name.len() > 1024
        || value.name.contains('\0')
        || value.server.trim().is_empty()
        || value.server.len() > 64
        || value.server.contains('\0')
    {
        return Err(invalid());
    }
    Ok(value)
}

pub(super) fn limit() -> Issue {
    Issue::new(
        "resource_limit",
        "character_id",
        "A saved pilot can have up to 64 EVE links in this operation. Check the links in Pyfa.",
        false,
    )
}

pub(super) fn read(
    db: &Connection,
    pilot: i64,
    installation_of: Option<i64>,
) -> Result<(Vec<SavedEsiLink>, Option<usize>), Issue> {
    // SQLite compares installation markers only when an edit selects a particular saved account.
    let mut query = db
        .prepare_cached(
            "SELECT s.ID, s.characterID,
                CASE WHEN octet_length(s.characterName)<=2048 THEN s.characterName END,
                CASE WHEN octet_length(s.server)<=128 THEN s.server END,
                CASE WHEN ?2 IS NULL THEN 0 ELSE
                    s.client=(SELECT client FROM ssoCharacter WHERE ID=?2) END
           FROM ssoCharacterMap m LEFT JOIN ssoCharacter s ON s.ID=m.ssoCharacterID
          WHERE m.characterID=?1 ORDER BY m.ssoCharacterID LIMIT ?3",
        )
        .map_err(db_error)?;
    let mut rows = query
        .query(params![pilot, installation_of, MAX_LINKS as i64 + 1])
        .map_err(db_error)?;
    let mut links = Vec::new();
    let mut matching = None;
    while let Some(row) = rows.next().map_err(db_error)? {
        if links.len() == MAX_LINKS {
            return Err(limit());
        }
        let entry = account(row)?;
        if row.get::<_, bool>(4).map_err(|_| invalid())? && matching.replace(links.len()).is_some()
        {
            return Err(Issue::new(
                "ambiguous_esi_link",
                "character_id",
                "More than one EVE character is linked for that Pyfa installation. Resolve the duplicate in Pyfa.",
                false,
            ));
        }
        links.push(entry);
    }
    Ok((links, matching))
}
