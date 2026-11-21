//! Read-only price optimization for a committed Kestrel MultiBuy order.

use std::collections::HashMap;

use rusqlite::{Connection, OptionalExtension};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{
    EftCatalog, Issue, KESTREL_RACKS, Preview, content_hash,
    multi_buy::{MultiBuyItem, format_items, ordered_items},
    price::{self, Quote, SavedPriceSource},
    profile_storage::{check_schema, connect, db_error, read_cargo_rows},
    profiles::Attachment,
};
use crate::{TypeId, refine_cargo::MAX_CARGO_STACKS, refine_data};

const CALDARI_NAVY_BALLISTIC_CONTROL: TypeId = 15681;
pub(super) const SMALL_CALDARI_SYNCHRONIZER: TypeId = 96139;
// The pinned Market.getReplacements order for each of these five sources is
// this order with the source removed. Pyfa selects the first minimum on a tie.
pub(super) const FACTION_BALLISTIC_CONTROLS: [TypeId; 5] =
    [CALDARI_NAVY_BALLISTIC_CONTROL, 13937, 15683, 28563, 13935];

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PlanSavedFitPurchase {
    pub profile: u64,
    pub fit_id: u64,
    pub quotes: Vec<Quote>,
    /// Include ammunition in fitted magazines. Defaults to true.
    #[serde(default = "yes")]
    pub loaded_charges: bool,
    /// Include committed cargo. Defaults to true.
    #[serde(default = "yes")]
    pub include_cargo: bool,
}

fn yes() -> bool {
    true
}

#[derive(Serialize, JsonSchema)]
pub struct SavedFitPurchase {
    source: SavedPriceSource,
    loaded_charges: bool,
    include_cargo: bool,
    fitted_synchronizer_type_id: Option<TypeId>,
    original: PurchaseOrder,
    proposed: PurchaseOrder,
    decisions: Vec<PurchaseDecision>,
}

#[derive(Serialize, JsonSchema)]
struct PurchaseOrder {
    items: Vec<MultiBuyItem>,
    text: String,
}

impl PurchaseOrder {
    fn new(catalog: &EftCatalog, counts: HashMap<TypeId, u64>) -> Self {
        let items = ordered_items(catalog, counts);
        let text = format_items(catalog, &items);
        Self { items, text }
    }
}

#[derive(Serialize, JsonSchema)]
struct PurchaseDecision {
    source_type_id: TypeId,
    eligible_type_ids: Vec<TypeId>,
    /// Empty if the eligible alternatives have no positive quotes.
    lowest_quote_type_ids: Vec<TypeId>,
    /// Present only when the lowest alternative quote is strictly cheaper.
    replacement_type_id: Option<TypeId>,
}

impl Preview {
    pub fn plan_saved_fit_purchase(
        &self,
        request: PlanSavedFitPurchase,
    ) -> Result<SavedFitPurchase, Issue> {
        let quotes = price::checked_quotes(&request.quotes, |id| {
            price::supported(id)
                || FACTION_BALLISTIC_CONTROLS.contains(&id)
                || id == SMALL_CALDARI_SYNCHRONIZER
        })?;
        let profile = self.profiles()?.get(request.profile)?;
        let inventory = profile.read_purchase_inventory(&request, self.engine.dna_charges())?;
        let decisions: Vec<_> = FACTION_BALLISTIC_CONTROLS
            .into_iter()
            .filter(|id| inventory.counts.contains_key(id))
            .map(|id| decide(id, &quotes, inventory.synchronizer))
            .collect();
        let mut proposed_counts = HashMap::with_capacity(inventory.counts.len());
        for (&id, &quantity) in &inventory.counts {
            let proposed = decisions
                .iter()
                .find(|decision| decision.source_type_id == id)
                .and_then(|decision| decision.replacement_type_id)
                .unwrap_or(id);
            *proposed_counts.entry(proposed).or_default() += quantity;
        }
        let original = PurchaseOrder::new(&self.catalog, inventory.counts);
        let snapshot_sha256 = format!(
            "{:x}",
            content_hash(
                &(
                    &original.items,
                    inventory.synchronizer,
                    request.loaded_charges,
                    request.include_cargo,
                ),
                "fit_id",
            )?
        );
        Ok(SavedFitPurchase {
            source: SavedPriceSource {
                profile: request.profile,
                fit_id: request.fit_id,
                source_state: "persisted",
                snapshot_sha256,
            },
            loaded_charges: request.loaded_charges,
            include_cargo: request.include_cargo,
            fitted_synchronizer_type_id: inventory
                .synchronizer
                .then_some(SMALL_CALDARI_SYNCHRONIZER),
            original,
            proposed: PurchaseOrder::new(&self.catalog, proposed_counts),
            decisions,
        })
    }
}

fn decide(
    source_type_id: TypeId,
    quotes: &HashMap<TypeId, Option<f64>>,
    synchronizer: bool,
) -> PurchaseDecision {
    // Pyfa treats zero as unavailable during optimization, even when it is a
    // valid caller-supplied price for the separate fixed-price estimator.
    let quote = |id| {
        quotes
            .get(&id)
            .copied()
            .flatten()
            .filter(|&price| price > 0.0)
    };
    let eligible_type_ids: Vec<_> = FACTION_BALLISTIC_CONTROLS
        .into_iter()
        .filter(|&id| id != source_type_id)
        .filter(|&id| {
            !synchronizer
                || (source_type_id == CALDARI_NAVY_BALLISTIC_CONTROL)
                    == (id == CALDARI_NAVY_BALLISTIC_CONTROL)
        })
        .collect();
    let lowest = eligible_type_ids
        .iter()
        .filter_map(|&id| quote(id))
        .min_by(f64::total_cmp);
    let lowest_quote_type_ids: Vec<_> = lowest
        .map(|lowest| {
            eligible_type_ids
                .iter()
                .copied()
                .filter(|&id| quote(id) == Some(lowest))
                .collect()
        })
        .unwrap_or_default();
    let replacement_type_id = lowest
        .filter(|&price| quote(source_type_id).is_none_or(|current| price < current))
        .and_then(|_| lowest_quote_type_ids.first().copied());
    PurchaseDecision {
        source_type_id,
        eligible_type_ids,
        lowest_quote_type_ids,
        replacement_type_id,
    }
}

struct PurchaseInventory {
    counts: HashMap<TypeId, u64>,
    synchronizer: bool,
}

impl Attachment {
    fn read_purchase_inventory(
        &self,
        request: &PlanSavedFitPurchase,
        charge_quantities: &HashMap<(TypeId, TypeId), u32>,
    ) -> Result<PurchaseInventory, Issue> {
        let fit_id = i64::try_from(request.fit_id)
            .map_err(|_| not_found("Fit ID is outside the SQLite integer range."))?;
        let mut database = connect(self.directory_checked()?)?;
        let snapshot = database.transaction().map_err(db_error)?;
        check_schema(&snapshot)?;
        let (hull, has_drone_or_fighter): (TypeId, bool) = snapshot
            .query_row(
                "SELECT shipID,
                    EXISTS(SELECT 1 FROM drones WHERE fitID = fits.ID AND coalesce(projected, 0) = 0)
                    OR EXISTS(SELECT 1 FROM fighters WHERE fitID = fits.ID AND coalesce(projected, 0) = 0)
                FROM fits WHERE ID = ?1",
                [fit_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(db_error)?
            .ok_or_else(|| not_found("The saved fit does not exist."))?;
        if hull != refine_data::KESTREL || has_drone_or_fighter {
            return Err(unsupported(
                "fit",
                "Use a committed Kestrel with no local drones or fighters.",
            ));
        }
        let mut inventory =
            read_fitted_items(&snapshot, fit_id, request.loaded_charges, charge_quantities)?;
        if request.include_cargo {
            let cargo = read_cargo_rows(&snapshot, fit_id)?;
            if cargo.len() > MAX_CARGO_STACKS {
                return Err(Issue::new(
                    "resource_limit",
                    "fit.cargo",
                    format!("At most {MAX_CARGO_STACKS} cargo stacks are supported."),
                    false,
                ));
            }
            for stack in cargo {
                if !FACTION_BALLISTIC_CONTROLS.contains(&stack.type_id)
                    && !refine_data::MODULES
                        .iter()
                        .any(|module| module.charges.contains(&stack.type_id))
                {
                    return Err(unsupported(
                        "fit.cargo",
                        format!(
                            "Cargo type {} is outside the purchase scope.",
                            stack.type_id
                        ),
                    ));
                }
                *inventory.counts.entry(stack.type_id).or_default() += u64::from(stack.quantity);
            }
        }
        snapshot.commit().map_err(db_error)?;
        self.directory_checked()?;
        Ok(inventory)
    }
}

fn read_fitted_items(
    db: &Connection,
    fit_id: i64,
    loaded_charges: bool,
    charge_quantities: &HashMap<(TypeId, TypeId), u32>,
) -> Result<PurchaseInventory, Issue> {
    let capacity: usize = KESTREL_RACKS.iter().map(|(_, slots)| *slots).sum();
    let mut query = db
        .prepare(
            "SELECT itemID, chargeID, baseItemID IS NOT NULL OR mutaplasmidID IS NOT NULL
            FROM modules WHERE fitID = ?1 AND coalesce(projected, 0) = 0 ORDER BY position, ID LIMIT ?2",
        )
        .map_err(db_error)?;
    let mut rows = query
        .query((fit_id, capacity as i64 + 1))
        .map_err(db_error)?;
    let mut inventory = PurchaseInventory {
        counts: HashMap::new(),
        synchronizer: false,
    };
    let mut rows_seen = 0;
    while let Some(row) = rows.next().map_err(db_error)? {
        rows_seen += 1;
        if rows_seen > capacity || row.get::<_, bool>(2).map_err(db_error)? {
            return Err(unsupported(
                "fit.modules",
                "Excess rack rows and mutated modules are outside the purchase scope.",
            ));
        }
        let item = row.get::<_, Option<TypeId>>(0).map_err(db_error)?;
        let charge = row.get::<_, Option<TypeId>>(1).map_err(db_error)?;
        let Some(id) = item else {
            if charge.is_some() {
                return Err(unsupported(
                    "fit.modules",
                    "An empty slot has a saved charge.",
                ));
            }
            continue;
        };
        if id == SMALL_CALDARI_SYNCHRONIZER {
            inventory.synchronizer = true;
        } else if !FACTION_BALLISTIC_CONTROLS.contains(&id)
            && refine_data::find_module(id, false).is_none()
        {
            return Err(unsupported(
                "fit.modules",
                format!("Fitted item {id} is outside the purchase scope."),
            ));
        }
        *inventory.counts.entry(id).or_default() += 1;
        if let Some(charge) = charge.filter(|_| loaded_charges) {
            let quantity = charge_quantities.get(&(id, charge)).ok_or_else(|| {
                unsupported(
                    "fit.modules",
                    format!("Charge {charge} on fitted item {id} is outside the purchase scope."),
                )
            })?;
            *inventory.counts.entry(charge).or_default() += u64::from(*quantity);
        }
    }
    Ok(inventory)
}

fn unsupported(field: &'static str, reason: impl Into<String>) -> Issue {
    Issue::new("unsupported_purchase_fit", field, reason, false)
}

fn not_found(reason: &'static str) -> Issue {
    Issue::new("fit_not_found", "fit_id", reason, false)
}
