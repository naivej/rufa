//! Read-only price optimization for a committed Kestrel MultiBuy order.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use rusqlite::{Connection, OptionalExtension};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{
    Issue, KESTREL_RACKS, Preview,
    catalog_browse::BrowseIndex,
    content_hash,
    multi_buy::{MultiBuyItem, format_items, ordered_items},
    price::{
        self, CachedQuoteSource, Quote, SavedPriceSource,
        cache::{CacheSnapshot, PriceCache, PriceProviderSettings, observation_time},
    },
    profile_storage::{db_error, read_cargo_rows},
    profiles::Attachment,
    purchase_revision::{PurchaseDraft, PurchaseRevision},
};
use crate::{CargoStack, TypeId, refine_cargo::MAX_CARGO_STACKS, refine_data};

const CALDARI_NAVY_BALLISTIC_CONTROL: TypeId = 15681;
// The pinned Price.findCheaperReplacements call uses a two-hour success window.
const REPLACEMENT_VALIDITY_SECONDS: f64 = 7_200.0;
pub(super) const SMALL_SYNCHRONIZERS: [TypeId; 9] = [
    95809, 96130, 96136, 96139, 96541, 96587, 96625, 96696, 96723,
];
// Faction modules accepted by the qualified saved Kestrel purchase workflow.
pub(super) const FACTION_BALLISTIC_CONTROLS: [TypeId; 5] =
    [CALDARI_NAVY_BALLISTIC_CONTROL, 13937, 15683, 28563, 13935];

pub(super) fn supports_quote(id: TypeId) -> bool {
    price::supported(id)
        || FACTION_BALLISTIC_CONTROLS.contains(&id)
        || SMALL_SYNCHRONIZERS.contains(&id)
}

#[derive(JsonSchema)]
#[schemars(untagged)]
pub enum PlanSavedFitPurchase {
    Fixed(FixedPurchase),
    Cached(CachedPurchase),
}

impl<'de> Deserialize<'de> for PlanSavedFitPurchase {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        if value.get("quote_source").is_some() {
            serde_json::from_value(value).map(Self::Cached)
        } else {
            serde_json::from_value(value).map(Self::Fixed)
        }
        .map_err(serde::de::Error::custom)
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FixedPurchase {
    #[serde(flatten)]
    selection: PurchaseSelection,
    pub quotes: Vec<Quote>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CachedPurchase {
    #[serde(flatten)]
    selection: PurchaseSelection,
    quote_source: CachedQuoteSource,
    /// Time for inspecting the saved candidate quotes, in Unix seconds. Defaults to the current time.
    as_of_unix_seconds: Option<f64>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct PurchaseSelection {
    /// Language of game names in this export. Defaults to English.
    #[serde(default)]
    pub game_data_language: super::GameDataLanguage,
    pub profile: u64,
    pub fit_id: u64,
    /// Include ammunition in fitted magazines. Defaults to true.
    #[serde(default = "yes")]
    pub loaded_charges: bool,
    /// Include committed cargo. Defaults to true.
    #[serde(default = "yes")]
    pub include_cargo: bool,
    /// Create a workspace parent and an optimized child when the complete fitting has replacements.
    #[serde(default)]
    materialize_revision: bool,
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
    /// Fitted set members, including offline modules. Cargo never boosts a rig.
    #[serde(skip_serializing_if = "Option::is_none")]
    fitted_synchronizer_module_count: Option<u64>,
    original: PurchaseOrder,
    proposed: PurchaseOrder,
    decisions: Vec<PurchaseDecision>,
    /// Included for cached plans. Lists the quote rows used to choose replacements.
    #[serde(skip_serializing_if = "Option::is_none")]
    price_cache: Option<Box<PriceCache>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    materialization: Option<PurchaseRevision>,
}

#[derive(Serialize, JsonSchema)]
struct PurchaseOrder {
    items: Vec<MultiBuyItem>,
    text: String,
}

impl PurchaseOrder {
    fn new(catalog: super::eft::ExportNames<'_>, counts: HashMap<TypeId, u64>) -> Self {
        let items = ordered_items(catalog.catalog, counts);
        let text = format_items(catalog, refine_data::KESTREL, &items);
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
        let (selection, quote_source) = match request {
            PlanSavedFitPurchase::Fixed(request) => {
                let quotes = price::checked_quotes(&request.quotes, supports_quote)?;
                (request.selection, PurchaseQuotes::Fixed(quotes))
            }
            PlanSavedFitPurchase::Cached(request) => {
                let CachedQuoteSource::PyfaCache = request.quote_source;
                (
                    request.selection,
                    PurchaseQuotes::Cached(observation_time(request.as_of_unix_seconds)?),
                )
            }
        };
        if selection.materialize_revision && (!selection.loaded_charges || !selection.include_cargo)
        {
            return Err(Issue::new(
                "unsupported_purchase_options",
                "materialize_revision",
                "Materializing the optimized fitting requires loaded_charges and include_cargo.",
                false,
            ));
        }
        let profile = self.profiles()?.get(selection.profile)?;
        let PurchaseSnapshot {
            inventory,
            fitted_synchronizer_module_count,
            eligible,
            cache,
            draft,
        } = profile.read_purchase_snapshot(
            &selection,
            self.engine.dna_charges(),
            &self.browse_index,
            matches!(quote_source, PurchaseQuotes::Cached(_)),
        )?;
        let (quotes, cached) = match quote_source {
            PurchaseQuotes::Fixed(quotes) => (quotes, None),
            PurchaseQuotes::Cached(as_of) => {
                let cache = cache.expect("cached purchases read a quote snapshot");
                (cache.quotes().collect(), Some((cache, as_of)))
            }
        };
        let decisions: Vec<_> = eligible
            .into_iter()
            .map(|(id, alternatives)| decide(id, &quotes, alternatives))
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
        let original = PurchaseOrder::new(
            self.export_names(selection.game_data_language),
            inventory.counts,
        );
        // Preserve the unrigged snapshot. A rigged order can move a contributing
        // module into cargo without changing a single MultiBuy quantity.
        let set_input = fitted_synchronizer_module_count
            .map(serde_json::Value::from)
            .unwrap_or(serde_json::Value::Bool(false));
        let inputs = (
            &original.items,
            set_input,
            selection.loaded_charges,
            selection.include_cargo,
        );
        let quote_snapshot = draft
            .as_ref()
            .map(|_| {
                let hash = match &cached {
                    Some((cache, _)) => content_hash(&("pyfa_cache", cache), "quotes")?,
                    None => {
                        let ordered: BTreeMap<_, _> = quotes.iter().collect();
                        content_hash(&("fixed", ordered), "quotes")?
                    }
                };
                Ok::<_, Issue>(format!("{hash:x}"))
            })
            .transpose()?;
        let (hash, price_cache) = match cached {
            Some((cache, as_of)) => (
                content_hash(&(inputs, &cache), "fit_id")?,
                Some(Box::new(
                    cache.observe(as_of, Some(REPLACEMENT_VALIDITY_SECONDS))?,
                )),
            ),
            None => (content_hash(&inputs, "fit_id")?, None),
        };
        let materialization = draft
            .zip(quote_snapshot)
            .map(|(draft, quote_snapshot)| {
                let replacements = decisions
                    .iter()
                    .filter_map(|decision| {
                        Some((decision.source_type_id, decision.replacement_type_id?))
                    })
                    .collect();
                draft.publish(
                    self,
                    selection.profile,
                    selection.fit_id,
                    replacements,
                    quote_snapshot,
                )
            })
            .transpose()?;
        Ok(SavedFitPurchase {
            source: SavedPriceSource {
                profile: selection.profile,
                fit_id: selection.fit_id,
                source_state: "persisted",
                snapshot_sha256: format!("{hash:x}"),
            },
            loaded_charges: selection.loaded_charges,
            include_cargo: selection.include_cargo,
            fitted_synchronizer_type_id: inventory.synchronizer,
            fitted_synchronizer_module_count,
            original,
            proposed: PurchaseOrder::new(
                self.export_names(selection.game_data_language),
                proposed_counts,
            ),
            decisions,
            price_cache,
            materialization,
        })
    }
}

enum PurchaseQuotes {
    Fixed(HashMap<TypeId, Option<f64>>),
    Cached(f64),
}

fn decide(
    source_type_id: TypeId,
    quotes: &HashMap<TypeId, Option<f64>>,
    eligible_type_ids: Vec<TypeId>,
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
    synchronizer: Option<TypeId>,
}

struct PurchaseSnapshot {
    inventory: PurchaseInventory,
    fitted_synchronizer_module_count: Option<u64>,
    eligible: Vec<(TypeId, Vec<TypeId>)>,
    cache: Option<CacheSnapshot>,
    draft: Option<PurchaseDraft>,
}

impl Attachment {
    fn read_purchase_snapshot(
        &self,
        request: &PurchaseSelection,
        charge_quantities: &HashMap<(TypeId, TypeId), u32>,
        catalog: &BrowseIndex,
        read_cache: bool,
    ) -> Result<PurchaseSnapshot, Issue> {
        let fit_id = i64::try_from(request.fit_id)
            .map_err(|_| not_found("Fit ID is outside the SQLite integer range."))?;
        let (settings_hash, providers) = read_cache
            .then(|| PriceProviderSettings::read(self.directory_checked()?))
            .transpose()?
            .unzip();
        let result = self.read_snapshot(|db| {
            let draft = request
                .materialize_revision
                .then(|| PurchaseDraft::read(db, fit_id, charge_quantities))
                .transpose()?;
            let mut inventory = match &draft {
                Some(draft) => {
                    let mut inventory = PurchaseInventory::new();
                    for module in &draft.fit.modules {
                        inventory.add_fitted(
                            module.type_id,
                            module.charge_type_id,
                            charge_quantities,
                        )?;
                    }
                    inventory
                }
                None => {
                    read_purchase_fittings(db, fit_id, request.loaded_charges, charge_quantities)?
                }
            };
            // The set is known only after the last fitted row. Resolve membership
            // from the catalog before merging stacks into the bounded type totals.
            let rig = inventory.synchronizer;
            let fitted_synchronizer_module_count = rig
                .map(|id| catalog.synchronizer_module_count(id, &inventory.counts))
                .transpose()?;
            if let Some(draft) = &draft {
                inventory.add_cargo(&draft.fit.cargo)?;
            } else if request.include_cargo {
                inventory.add_cargo(&read_cargo_rows(db, fit_id)?)?;
            }
            let eligible = FACTION_BALLISTIC_CONTROLS
                .into_iter()
                .filter(|id| inventory.counts.contains_key(id))
                .map(|id| {
                    catalog
                        .purchase_alternatives(id, rig.as_slice())
                        .map(|ids| (id, ids))
                })
                .collect::<Result<Vec<_>, _>>()?;
            let cache = providers
                .map(|providers| CacheSnapshot::read(db, candidate_price_ids(&eligible), providers))
                .transpose()?;
            Ok(PurchaseSnapshot {
                inventory,
                fitted_synchronizer_module_count,
                eligible,
                cache,
                draft,
            })
        })?;
        if let Some(before) = settings_hash {
            let (after, _) = PriceProviderSettings::read(self.directory_checked()?)?;
            self.directory_checked()?;
            if before != after {
                return Err(Issue::new(
                    "profile_busy",
                    "profile.settings",
                    "The persisted price settings changed during the purchase plan. Retry.",
                    true,
                ));
            }
        }
        Ok(result)
    }
}

fn candidate_price_ids(eligible: &[(TypeId, Vec<TypeId>)]) -> BTreeSet<TypeId> {
    eligible
        .iter()
        .filter(|(_, alternatives)| !alternatives.is_empty())
        .flat_map(|(source, alternatives)| {
            std::iter::once(*source).chain(alternatives.iter().copied())
        })
        .collect()
}

fn read_purchase_fittings(
    db: &Connection,
    fit_id: i64,
    loaded_charges: bool,
    charge_quantities: &HashMap<(TypeId, TypeId), u32>,
) -> Result<PurchaseInventory, Issue> {
    let (hull, has_drone_or_fighter): (TypeId, bool) = db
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
    read_fitted_items(db, fit_id, loaded_charges, charge_quantities)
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
    let mut inventory = PurchaseInventory::new();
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
        inventory.add_fitted(id, charge.filter(|_| loaded_charges), charge_quantities)?;
    }
    Ok(inventory)
}

impl PurchaseInventory {
    fn new() -> Self {
        Self {
            counts: HashMap::new(),
            synchronizer: None,
        }
    }

    fn add_fitted(
        &mut self,
        id: TypeId,
        charge: Option<TypeId>,
        charge_quantities: &HashMap<(TypeId, TypeId), u32>,
    ) -> Result<(), Issue> {
        if SMALL_SYNCHRONIZERS.contains(&id) {
            if self.synchronizer.is_some_and(|rig| rig != id) {
                return Err(unsupported(
                    "fit.modules",
                    "Purchase planning supports a single Small Synchronizer type per fit.",
                ));
            }
            self.synchronizer = Some(id);
        } else if !FACTION_BALLISTIC_CONTROLS.contains(&id)
            && refine_data::find_module(id, false).is_none()
        {
            return Err(unsupported(
                "fit.modules",
                format!("Fitted item {id} is outside the purchase scope."),
            ));
        }
        *self.counts.entry(id).or_default() += 1;
        if let Some(charge) = charge {
            let quantity = charge_quantities.get(&(id, charge)).ok_or_else(|| {
                unsupported(
                    "fit.modules",
                    format!("Charge {charge} on fitted item {id} is outside the purchase scope."),
                )
            })?;
            *self.counts.entry(charge).or_default() += u64::from(*quantity);
        }
        Ok(())
    }

    fn add_cargo(&mut self, cargo: &[CargoStack]) -> Result<(), Issue> {
        if cargo.len() > MAX_CARGO_STACKS {
            return Err(Issue::new(
                "resource_limit",
                "fit.cargo",
                format!("At most {MAX_CARGO_STACKS} cargo stacks are supported."),
                false,
            ));
        }
        for stack in cargo {
            if !price::saved_price_cargo(stack.type_id) {
                return Err(unsupported(
                    "fit.cargo",
                    format!(
                        "Cargo type {} is outside the purchase scope.",
                        stack.type_id
                    ),
                ));
            }
            *self.counts.entry(stack.type_id).or_default() += u64::from(stack.quantity);
        }
        Ok(())
    }
}

pub(super) fn unsupported(field: &'static str, reason: impl Into<String>) -> Issue {
    Issue::new("unsupported_purchase_fit", field, reason, false)
}

fn not_found(reason: &'static str) -> Issue {
    Issue::new("fit_not_found", "fit_id", reason, false)
}
