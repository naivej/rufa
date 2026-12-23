//! The Attribute Editor's committed override list. Opening Pyfa's list can
//! remove unresolved rows. Inspecting an attached profile must preserve them.

use std::sync::Arc;

use rusqlite::{Connection, params};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use super::{
    BrowseMarketItems, Issue, MarketItemPage, catalog_browse::BrowseIndex,
    item_attributes::AttributeIndex, profile_storage::db_error, profiles::Attachment,
};
use crate::TypeId;

const MAX_ROWS: usize = 4096;
const FIELD: &str = "attribute_overrides";

#[derive(Clone, Copy, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AttributeOverrides {
    /// Handle from attach_profile. Reads committed values only.
    pub profile: u64,
}

#[derive(Serialize, JsonSchema)]
pub struct OverridePage {
    pub profile: u64,
    /// Rows Pyfa omits because the item or attribute cannot be resolved. No cleanup is performed.
    pub unresolved: Vec<UnresolvedOverride>,
}

#[derive(Serialize, JsonSchema)]
pub struct UnresolvedOverride {
    pub type_id: TypeId,
    pub attribute_id: u32,
    pub value: f64,
    pub reason: &'static str,
}

#[derive(Serialize, JsonSchema)]
pub struct SavedOverride {
    pub attribute_id: u32,
    /// Internal name shown by the Attribute Editor.
    pub name: Arc<str>,
    /// Stored override. The desktop switch that applies it is process-local.
    pub value: f64,
    /// Null if the attribute is absent from this item's grid.
    pub base_value: Option<f64>,
    /// Whether the grid highlights this value. Null for an absent attribute.
    pub modified: Option<bool>,
}

pub(super) struct StoredItem {
    pub(super) id: TypeId,
    pub(super) values: Vec<(u32, f64)>,
}

pub(super) fn comparison_rows(
    db: &Connection,
    cancellation: CancellationToken,
) -> Result<Vec<StoredItem>, Issue> {
    // The comparison covers four type IDs. A page boundary means some
    // stored input would be omitted, including filtered or unresolved rows.
    let (rows, next) = read_page(db, None, 4, cancellation)?;
    if next.is_some() {
        return Err(Issue::new(
            "unsupported_attribute_override",
            FIELD,
            "The saved overrides include more than the four supported item types. Inspect all rows with read_attribute_overrides before comparing the fit.",
            false,
        ));
    }
    Ok(rows)
}

fn cancelled() -> Issue {
    Issue::new(
        "cancelled",
        FIELD,
        "Attribute Editor inspection cancelled.",
        true,
    )
}

fn invalid_row() -> Issue {
    Issue::new(
        "unsupported_profile_input",
        FIELD,
        "Saved overrides require positive item and attribute IDs and finite numeric values.",
        false,
    )
}

// Page by distinct stored IDs, including unresolved and filtered items.
// An extra row detects a page boundary without splitting an item's values.
fn read_page(
    db: &Connection,
    after: Option<TypeId>,
    limit: usize,
    cancellation: CancellationToken,
) -> Result<(Vec<StoredItem>, Option<TypeId>), Issue> {
    db.progress_handler(1000, Some(move || cancellation.is_cancelled()))
        .map_err(db_error)?;
    // Don't use an integer sentinel on page one. SQLite can store malformed
    // REAL values outside the i64 range even in an INTEGER column.
    let sql = if after.is_some() {
        "SELECT itemID,attrID,value FROM overrides WHERE itemID>?2 ORDER BY itemID,attrID LIMIT ?1"
    } else {
        "SELECT itemID,attrID,value FROM overrides ORDER BY itemID,attrID LIMIT ?1"
    };
    let mut statement = db.prepare(sql).map_err(db_error)?;
    let budget = (MAX_ROWS + 1) as i64;
    let mut rows = match after {
        Some(id) => statement.query(params![budget, id]),
        None => statement.query([budget]),
    }
    .map_err(db_error)?;
    let mut items: Vec<StoredItem> = Vec::with_capacity(limit);
    let mut count = 0;
    while let Some(row) = rows.next().map_err(db_error)? {
        let id: TypeId = row.get(0).map_err(|_| invalid_row())?;
        if id == 0 {
            return Err(invalid_row());
        }
        if items.last().is_none_or(|last| last.id != id) {
            if items.len() == limit {
                let cursor = items.last().map(|item| item.id);
                return Ok((items, cursor));
            }
            items.push(StoredItem {
                id,
                values: Vec::new(),
            });
        }
        if count == MAX_ROWS {
            items.pop();
            let Some(last) = items.last() else {
                return Err(Issue::new(
                    "resource_limit",
                    FIELD,
                    "One type has more than 4096 saved overrides.",
                    false,
                ));
            };
            let cursor = last.id;
            return Ok((items, Some(cursor)));
        }
        let attribute: u32 = row.get(1).map_err(|_| invalid_row())?;
        let value: f64 = row.get(2).map_err(|_| invalid_row())?;
        let item = items.last_mut().expect("current stored item");
        if attribute == 0
            || !value.is_finite()
            || item.values.last().is_some_and(|v| v.0 == attribute)
        {
            return Err(invalid_row());
        }
        item.values.push((attribute, value));
        count += 1;
    }
    Ok((items, None))
}

impl AttributeOverrides {
    pub(super) fn browse(
        self,
        profile: &Attachment,
        request: &BrowseMarketItems,
        catalog: &BrowseIndex,
        attributes: &AttributeIndex,
        cancellation: CancellationToken,
    ) -> Result<MarketItemPage, Issue> {
        if cancellation.is_cancelled() {
            return Err(cancelled());
        }
        let snapshot = profile.read_snapshot(|db| {
            read_page(
                db,
                request.after_type_id,
                request.limit,
                cancellation.clone(),
            )
        });
        if cancellation.is_cancelled() {
            return Err(cancelled());
        }
        let (rows, next_after_type_id) = snapshot?;
        let mut items = Vec::new();
        let mut unresolved = Vec::new();
        for stored in rows {
            if cancellation.is_cancelled() {
                return Err(cancelled());
            }
            let type_id = stored.id;
            let member = catalog.override_item(
                type_id,
                request.include_item_columns,
                request.game_data_language,
            );
            let mut overrides = Vec::new();
            for (attribute_id, value) in stored.values {
                if let Some((name, base_value)) = attributes.override_base(type_id, attribute_id)
                    && member.is_some()
                {
                    overrides.push(SavedOverride {
                        attribute_id,
                        name,
                        value,
                        base_value,
                        modified: base_value.map(|base| base != value),
                    });
                } else {
                    unresolved.push(UnresolvedOverride {
                        type_id,
                        attribute_id,
                        value,
                        reason: if member.is_none() {
                            "unknown_type"
                        } else {
                            "unknown_attribute"
                        },
                    });
                }
            }
            if let Some(mut member) = member
                && !overrides.is_empty()
                && request
                    .meta_group_ids
                    .as_ref()
                    .is_none_or(|groups| groups.contains(&member.meta_group_id))
            {
                overrides.sort_unstable_by(|a, b| a.name.cmp(&b.name));
                member.overrides = Some(overrides);
                items.push(member);
            }
        }
        Ok(MarketItemPage {
            items,
            next_after_type_id,
            fit_charges: None,
            shortcuts: None,
            attribute_overrides: Some(OverridePage {
                profile: self.profile,
                unresolved,
            }),
        })
    }
}
