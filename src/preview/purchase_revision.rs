//! Physical fitting revisions for a saved purchase decision.

use std::{collections::HashMap, sync::Arc};

use rusqlite::{Connection, OptionalExtension};
use schemars::JsonSchema;
use serde::Serialize;

use super::{
    DAMAGE_CONTROL_I, Issue, KESTREL_RACKS, Preview, Revision, RevisionSource, RevisionView,
    content_hash, module_slot,
    price::saved_passive_slot,
    profile_storage::{
        MAX_NAME_BYTES, MAX_NOTE_BYTES, SavedModuleAdmission, db_error, read_cargo_rows,
        read_module_rows, read_notes,
    },
    purchase_plan::unsupported,
};
use crate::{CargoStack, Fit, Slot, TypeId, refine_cargo::MAX_CARGO_STACKS, refine_data::KESTREL};

pub(super) struct PurchaseDraft {
    pub(super) fit: Fit,
    title: String,
    notes: Result<Option<String>, Issue>,
    rack_rows: [usize; 4],
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct PurchaseProvenance {
    pub profile: u64,
    pub fit_id: u64,
    pub fitting_snapshot_sha256: String,
    pub quote_snapshot_sha256: String,
}

pub(super) struct PurchaseRevisionSource {
    pub(super) provenance: PurchaseProvenance,
    pub(super) notes: Result<Option<String>, Issue>,
}

#[derive(Serialize, JsonSchema)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum PurchaseRevision {
    Unchanged,
    Derived {
        workspace: u64,
        original: Box<RevisionView>,
        optimized: Box<RevisionView>,
        fitted_changes: Vec<PurchaseModuleChange>,
        cargo_changes: Vec<PurchaseCargoChange>,
    },
}

#[derive(Serialize, JsonSchema)]
pub struct PurchaseModuleChange {
    slot: Slot,
    slot_index: u32,
    source_type_id: TypeId,
    replacement_type_id: TypeId,
}

#[derive(Serialize, JsonSchema)]
pub struct PurchaseCargoChange {
    source_type_id: TypeId,
    replacement_type_id: TypeId,
    removed_quantity: u32,
    added_quantity: u32,
}

impl PurchaseDraft {
    pub(super) fn read(
        db: &Connection,
        fit_id: i64,
        quantities: &HashMap<(TypeId, TypeId), u32>,
    ) -> Result<Self, Issue> {
        let (hull, title, complex, notes) = db
            .query_row(
                "SELECT shipID,
                    CASE WHEN octet_length(name) <= ?2 * 2 THEN name END,
                    modeID IS NOT NULL OR coalesce(ignoreRestrictions, 0) != 0
                    OR EXISTS(SELECT 1 FROM drones WHERE fitID = fits.ID)
                    OR EXISTS(SELECT 1 FROM fighters WHERE fitID = fits.ID)
                    OR EXISTS(SELECT 1 FROM boosters WHERE fitID = fits.ID)
                    OR EXISTS(SELECT 1 FROM fitImplants WHERE fitID = fits.ID)
                    OR EXISTS(SELECT 1 FROM commandLinks WHERE fitID = fits.ID)
                    OR EXISTS(SELECT 1 FROM projectedFits WHERE victimID = fits.ID)
                    OR EXISTS(SELECT 1 FROM commandFits WHERE boostedID = fits.ID),
                    CASE WHEN octet_length(notes) <= ?3 * CASE encoding WHEN 'UTF-8' THEN 1 ELSE 2 END
                         THEN notes END,
                    octet_length(notes), encoding = 'UTF-8'
                 FROM fits CROSS JOIN pragma_encoding WHERE ID = ?1",
                (fit_id, MAX_NAME_BYTES, MAX_NOTE_BYTES),
                |row| {
                    Ok((
                        row.get::<_, TypeId>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, bool>(2)?,
                        read_notes(row.get_ref(3)?, row.get(4)?, row.get(5)?),
                    ))
                },
            )
            .optional()
            .map_err(db_error)?
            .ok_or_else(|| Issue::new("fit_not_found", "fit_id", "The saved fit does not exist.", false))?;
        if hull != KESTREL || complex {
            return Err(unsupported(
                "fit",
                "Materialization supports an ordinary Kestrel with no other additions, projected or command sources, or ignored fitting restrictions.",
            ));
        }
        let title = title
            .filter(|title| title.len() <= MAX_NAME_BYTES as usize)
            .ok_or_else(|| {
                unsupported("fit.name", "The saved fit name exceeds the preview limit.")
            })?;
        let rows = read_module_rows(
            db,
            fit_id,
            &KESTREL_RACKS,
            SavedModuleAdmission::WithPassiveItems(saved_passive_slot),
            false,
            |_, _, _| {},
            |module, charge| quantities.contains_key(&(module.id, charge)),
        )?;
        if rows
            .modules
            .iter()
            .filter(|module| module.type_id == DAMAGE_CONTROL_I)
            .nth(1)
            .is_some()
        {
            return Err(unsupported(
                "fit.modules",
                "A purchase revision supports at most one Damage Control I.",
            ));
        }
        let mut fit = Fit::from_modules(hull, rows.modules);
        fit.cargo = read_cargo_rows(db, fit_id)?;
        Ok(Self {
            fit,
            title,
            notes,
            rack_rows: rows.rack_rows,
        })
    }

    pub(super) fn publish(
        self,
        preview: &Preview,
        profile: u64,
        fit_id: u64,
        replacements: HashMap<TypeId, TypeId>,
        quote_snapshot_sha256: String,
    ) -> Result<PurchaseRevision, Issue> {
        if replacements.is_empty() {
            return Ok(PurchaseRevision::Unchanged);
        }
        let mut optimized = self.fit.clone();
        let fitted_changes = optimized
            .modules
            .iter_mut()
            .filter_map(|module| {
                let replacement_type_id = *replacements.get(&module.type_id)?;
                let change = PurchaseModuleChange {
                    slot: purchase_module_slot(module),
                    slot_index: module.slot_index.expect("saved module position"),
                    source_type_id: module.type_id,
                    replacement_type_id,
                };
                module.type_id = replacement_type_id;
                Some(change)
            })
            .collect();
        let cargo_changes = rebase_cargo(&mut optimized.cargo, &replacements)?;
        let fitting_hash = content_hash(
            &(&self.fit, &self.title, &self.notes, self.rack_rows),
            "fit_id",
        )?;
        let source = RevisionSource::Purchase(Arc::new(PurchaseRevisionSource {
            provenance: PurchaseProvenance {
                profile,
                fit_id,
                fitting_snapshot_sha256: format!("{fitting_hash:x}"),
                quote_snapshot_sha256,
            },
            notes: self.notes,
        }));
        let title: Arc<str> = self.title.into();
        let original = Revision::new(None, title.clone(), source.clone(), Arc::new(self.fit))?;
        let mut optimized = Revision::new(None, title, source, Arc::new(optimized))?;

        let mut workspaces = preview.lock()?;
        let workspace = workspaces.select(None)?;
        // Both prepared revisions fit in a fresh workspace. Publish them under one lock.
        let original = workspaces.insert(workspace, original)?;
        optimized.parent = Some(original.id);
        let optimized = workspaces.insert(workspace, optimized)?;
        Ok(PurchaseRevision::Derived {
            workspace,
            original: Box::new(original),
            optimized: Box::new(optimized),
            fitted_changes,
            cargo_changes,
        })
    }
}

pub(super) fn purchase_module_slot(module: &crate::Module) -> Slot {
    saved_passive_slot(module.type_id).unwrap_or_else(|| module_slot(module))
}

fn rebase_cargo(
    cargo: &mut Vec<CargoStack>,
    replacements: &HashMap<TypeId, TypeId>,
) -> Result<Vec<PurchaseCargoChange>, Issue> {
    let mut changes = Vec::new();
    let mut cursor = 0;
    // GuiRebaseItemsCommand iterates the live list, removing by first matching type.
    // Advancing after a removal can leave the adjacent stack in place.
    while let Some(stack) = cargo.get(cursor) {
        cursor += 1;
        let source_type_id = stack.type_id;
        let added_quantity = stack.quantity;
        let Some(&replacement_type_id) = replacements.get(&source_type_id) else {
            continue;
        };
        let source = cargo
            .iter()
            .position(|stack| stack.type_id == source_type_id)
            .expect("the visited type is present");
        let removed_quantity = cargo[source].quantity.min(added_quantity);
        cargo[source].quantity -= removed_quantity;
        if cargo[source].quantity == 0 {
            cargo.remove(source);
        }
        if let Some(target) = cargo
            .iter_mut()
            .find(|stack| stack.type_id == replacement_type_id)
        {
            target.quantity = target.quantity.checked_add(added_quantity).ok_or_else(|| {
                unsupported(
                    "fit.cargo",
                    "A rebased cargo quantity exceeds the supported range.",
                )
            })?;
        } else {
            if cargo.len() >= MAX_CARGO_STACKS {
                return Err(unsupported(
                    "fit.cargo",
                    "The rebased cargo exceeds the supported stack count.",
                ));
            }
            cargo.push(CargoStack {
                type_id: replacement_type_id,
                quantity: added_quantity,
            });
        }
        changes.push(PurchaseCargoChange {
            source_type_id,
            replacement_type_id,
            removed_quantity,
            added_quantity,
        });
    }
    Ok(changes)
}
