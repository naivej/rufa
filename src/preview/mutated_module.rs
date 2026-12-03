use std::sync::Arc;

use rusqlite::Connection;

use crate::{CatalogError, Mutation, Slot, TypeId, refine_data, refine_scrambler};

use super::{
    Issue, Revision, RevisionSource, catalog_browse::BrowseIndex, fleet, model::ExportModuleSlot,
    module_position,
};

pub(super) struct ScramblerClipboard {
    base_name: Arc<str>,
    mutaplasmid_name: Arc<str>,
    attributes: Vec<MutationAttribute>,
}

struct MutationAttribute {
    id: u32,
    name: String,
    base_value: f64,
}

impl ScramblerClipboard {
    pub(super) fn load(db: &Connection, catalog: &BrowseIndex) -> Result<Self, CatalogError> {
        let name = |id: TypeId| {
            catalog
                .item(id)
                .map(|item| Arc::clone(&item.name))
                .ok_or(CatalogError::Missing(id))
        };
        let mut query = db.prepare(
            "SELECT a.attributeID, a.attributeName, b.value FROM mutaplasmidAttributes m
             JOIN dgmattribs a USING(attributeID)
             LEFT JOIN dgmtypeattribs b ON b.typeID = ?1 AND b.attributeID = a.attributeID
             WHERE m.typeID = ?2 ORDER BY a.attributeName",
        )?;
        let attributes = query
            .query_map(
                (refine_scrambler::BASE, refine_scrambler::MUTAPLASMID),
                |row| {
                    Ok(MutationAttribute {
                        id: row.get(0)?,
                        name: row.get(1)?,
                        base_value: row.get(2)?,
                    })
                },
            )?
            .collect::<Result<_, _>>()?;
        Ok(Self {
            base_name: name(refine_scrambler::BASE)?,
            mutaplasmid_name: name(refine_scrambler::MUTAPLASMID)?,
            attributes,
        })
    }

    pub(super) fn export(
        &self,
        revision: &Revision,
        selection: ExportModuleSlot,
    ) -> Result<String, Issue> {
        let ExportModuleSlot { slot, slot_index } = selection;
        if !matches!(
            revision.source,
            RevisionSource::Created | RevisionSource::Typed
        ) {
            return Err(Issue::new(
                "unsupported_export_origin",
                "revision",
                "Create or register an in-memory Kestrel to export a fitted scrambler mutation.",
                false,
            ));
        }
        let fit = &revision.fit;
        if fit.ship_type_id != refine_data::KESTREL {
            return Err(Issue::new(
                "unsupported_scrambler_fit",
                "fit.ship_type_id",
                "Use a Kestrel with an Abyssal Warp Scrambler fitted in the medium rack.",
                false,
            ));
        }
        if slot != Slot::Med {
            return Err(Issue::new(
                "invalid_slot",
                "format.mutated_module.slot",
                "Select the medium rack.",
                false,
            ));
        }
        if !fleet::racks(fit.ship_type_id)
            .iter()
            .any(|&(rack, capacity)| rack == slot && (slot_index as usize) < capacity)
        {
            return Err(Issue::new(
                "invalid_slot",
                "format.mutated_module.slot_index",
                "Select a position within the medium rack.",
                false,
            ));
        }
        let position = module_position(fit, slot, slot_index).ok_or_else(|| {
            Issue::new(
                "empty_slot",
                "format.mutated_module.slot_index",
                format!("There is no module in medium slot {slot_index}."),
                false,
            )
        })?;
        let mutation = fit.modules[position].mutation.as_ref().ok_or_else(|| {
            Issue::new(
                "module_not_mutated",
                "format.mutated_module",
                "Select the physical slot containing the Abyssal Warp Scrambler.",
                false,
            )
        })?;
        refine_scrambler::check_fit(fit)?;
        Ok(self.render(mutation))
    }

    fn render(&self, mutation: &Mutation) -> String {
        let attributes = self
            .attributes
            .iter()
            .map(|attribute| {
                let value = mutation
                    .attribute_values
                    .get(&attribute.id)
                    .copied()
                    .unwrap_or(attribute.base_value);
                format!("{} {}", attribute.name, clipboard_value(value))
            })
            .collect::<Vec<_>>()
            .join(", ");
        format!(
            "{}\n  {}\n  {attributes}",
            self.base_name, self.mutaplasmid_name
        )
    }
}

fn clipboard_value(value: f64) -> String {
    // Match floatUnerr on the qualified scrambler values, then keep Python's decimal point.
    let places = (7.0 - value.abs().log10().ceil()) as usize;
    let mut rounded = format!("{value:.places$}");
    let trimmed = rounded.trim_end_matches('0');
    rounded.truncate(trimmed.len() + usize::from(trimmed.ends_with('.')));
    rounded
}
