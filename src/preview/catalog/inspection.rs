//! Exact item inspection and bounded lists of catalog display values.

use super::{
    BrowseIndex, CatalogItemDetails, GameDataLanguage, Issue, MarketItemColumns,
    item_damage_weights, market_item_columns,
};
use crate::preview::{
    CompareCatalogPrices, InspectCatalogSkills, Preview, check_length, item_effects,
    item_text::ItemText,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, sync::Arc};
use tokio_util::sync::CancellationToken;

const MAX_LOOKUPS: usize = 128;

#[derive(Deserialize, JsonSchema)]
#[serde(
    untagged,
    deny_unknown_fields,
    expecting = "Supply exactly one integer type_id or exact name and only documented item options."
)]
enum Selector {
    Id {
        type_id: u32,
    },
    Name {
        /// Exact English, localized or Pyfa legacy name (case-sensitive), up to 256 UTF-8 bytes.
        name: String,
    },
}

// Flattening a selector otherwise leaves an open anyOf that also admits
// both identifiers. Keep the shared options once and close the whole object.
fn exact_selector(schema: &mut schemars::Schema) {
    let root = schema.as_object_mut().unwrap();
    let mut selectors = root.remove("anyOf").unwrap();
    let properties = root["properties"].as_object_mut().unwrap();
    for selector in selectors.as_array_mut().unwrap() {
        let variant = selector.as_object_mut().unwrap();
        let fields = variant.remove("properties").unwrap();
        properties.extend(fields.as_object().unwrap().clone());
        variant.remove("type");
    }
    root.insert("oneOf".into(), selectors);
    root.insert("additionalProperties".into(), false.into());
}

#[derive(Deserialize, JsonSchema)]
#[schemars(transform = exact_selector)]
pub struct InspectCatalogItem {
    #[serde(flatten)]
    fields: ItemFields,
    /// Include raw catalog values from Item Stats before fitting and overrides.
    #[serde(default)]
    include_attributes: bool,
    /// Compare the varying named attributes of this English variation family.
    #[serde(default)]
    compare_attributes: bool,
    /// Include the selected item's pinned Pyfa Effects page.
    #[serde(default)]
    include_effects: bool,
    /// Supply [] for all eligible shopping alternatives or fitted Synchronizer rig type IDs to restrict them.
    replacement_rigs: Option<Vec<u32>>,
    /// Read the variation family's prices from an attached Pyfa profile.
    compare_prices: Option<CompareCatalogPrices>,
    /// Read the displayed prerequisite tree and one page of direct skill dependents.
    skill_info: Option<InspectCatalogSkills>,
    #[serde(flatten)]
    selector: Selector,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InspectCatalogItems {
    /// One result per ID, in the requested order. Missing types have a per-row issue.
    #[schemars(length(min = 1, max = MAX_LOOKUPS))]
    type_ids: Vec<u32>,
    #[serde(flatten)]
    fields: ItemFields,
}

#[derive(Deserialize, JsonSchema)]
pub(super) struct ItemFields {
    /// Include the game text used by Pyfa's Description page.
    #[serde(default)]
    include_description: bool,
    /// Include the bonus text used by Pyfa's Traits page.
    #[serde(default)]
    include_traits: bool,
    /// Language for descriptions, traits and names in a type_ids list. Defaults to English.
    game_data_language: Option<GameDataLanguage>,
    /// Include Market item columns and the capacity per cargo container when applicable.
    #[serde(default)]
    include_item_columns: bool,
    /// Include raw item damage weights in EM, thermal, kinetic, explosive order when present.
    #[serde(default)]
    include_damage_weights: bool,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct ItemValues {
    /// Item text in the selected game-data language, including EVE markup. Present when requested and Pyfa has a Description page.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<Arc<str>>,
    /// Bonuses from Pyfa's Traits page in the selected game-data language, including original markup.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub traits: Option<Arc<str>>,
    /// Present when include_item_columns was requested.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item_columns: Option<MarketItemColumns>,
    /// Capacity per container as shown in Pyfa cargo labels, when item columns are requested.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cargo_container_capacity_m3: Option<f64>,
    /// Raw item damage in EM, thermal, kinetic, explosive order. Present when requested and at least one damage attribute has a value.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub damage_weights: Option<[f64; 4]>,
}

#[derive(Serialize, JsonSchema)]
pub struct CatalogItems {
    #[schemars(length(min = 1, max = MAX_LOOKUPS))]
    pub items: Vec<CatalogRow>,
}

#[derive(Serialize, JsonSchema)]
#[serde(untagged)]
pub enum CatalogRow {
    Found(Arc<ItemSummary>),
    Missing { type_id: u32, issue: Box<Issue> },
}

#[derive(Serialize, JsonSchema)]
pub struct ItemSummary {
    pub type_id: u32,
    /// Display name in game_data_language, falling back to the English name.
    pub name: Arc<str>,
    #[serde(flatten)]
    pub values: ItemValues,
}

impl ItemFields {
    pub(super) fn read(&self, catalog: &BrowseIndex, index: usize, text: &ItemText) -> ItemValues {
        let id = catalog.names.items[index].type_id;
        let lang = self
            .game_data_language
            .unwrap_or_default()
            .item_text_index();
        ItemValues {
            description: self
                .include_description
                .then(|| text.description(id, lang))
                .flatten(),
            traits: self.include_traits.then(|| text.traits(id, lang)).flatten(),
            damage_weights: self
                .include_damage_weights
                .then(|| item_damage_weights(id))
                .flatten(),
            item_columns: self
                .include_item_columns
                .then(|| market_item_columns(id, catalog.market_icon_ids[index])),
            cargo_container_capacity_m3: if self.include_item_columns {
                catalog.cargo_container_capacities.get(&id).copied()
            } else {
                None
            },
        }
    }
}

impl Preview {
    pub fn inspect_catalog_items(
        &self,
        request: InspectCatalogItems,
        cancellation: &CancellationToken,
    ) -> Result<CatalogItems, Issue> {
        let InspectCatalogItems { type_ids, fields } = request;
        check_length("type_ids", type_ids.len(), MAX_LOOKUPS)?;
        let mut items = Vec::with_capacity(type_ids.len());
        let mut found = HashMap::with_capacity(type_ids.len());
        let catalog = &self.browse_index;
        for (position, type_id) in type_ids.into_iter().enumerate() {
            if cancellation.is_cancelled() {
                return Err(Issue::new(
                    "cancelled",
                    "type_ids",
                    "Catalog lookup cancelled.",
                    true,
                ));
            }
            if let Some(index) = catalog.index_of(type_id) {
                let row = found.entry(index).or_insert_with(|| {
                    Arc::new(ItemSummary {
                        type_id,
                        name: catalog.display_name(
                            &catalog.names.items[index],
                            fields.game_data_language.unwrap_or_default(),
                        ),
                        values: fields.read(catalog, index, &self.item_text),
                    })
                });
                items.push(CatalogRow::Found(Arc::clone(row)));
            } else {
                items.push(CatalogRow::Missing {
                    type_id,
                    issue: Box::new(unknown_type(type_id, format!("type_ids[{position}]"))),
                });
            }
        }
        Ok(CatalogItems { items })
    }

    pub async fn inspect_catalog_item(
        &self,
        request: InspectCatalogItem,
        cancellation: CancellationToken,
    ) -> Result<CatalogItemDetails, Issue> {
        let InspectCatalogItem {
            selector,
            fields,
            replacement_rigs,
            include_attributes,
            compare_attributes,
            include_effects,
            skill_info,
            compare_prices,
        } = request;
        let type_id = match selector {
            Selector::Id { type_id } => type_id,
            Selector::Name { name } => {
                if name.len() > 256 {
                    return Err(Issue::new(
                        "invalid_name",
                        "name",
                        "Supply at most 256 UTF-8 bytes.",
                        false,
                    ));
                }
                self.catalog.resolve_type(&name)
                    .map_err(|ids| Issue::new("ambiguous_type", "name", format!("Multiple types share this name. Choose a type_id from {ids:?}."), false))?
                    .ok_or_else(|| Issue::new("unknown_type", "name", "No exact English or localized name matched after Pyfa's single alias lookup.", false))?
            }
        };
        let mut details = self.browse_index.inspect(
            type_id,
            replacement_rigs.as_deref(),
            &fields,
            &self.item_text,
        )?;
        if include_attributes {
            details.attributes = Some(self.attributes.for_item(type_id, |id| {
                self.browse_index.item(id).map(|item| item.name.clone())
            }));
        }
        if compare_attributes {
            details.attribute_comparison = Some(Box::new(
                self.attributes
                    .compare(&self.browse_index, &details.variation_type_ids)?,
            ));
        }
        if include_effects {
            let effects = item_effects::for_item(type_id);
            details.assistive = Some(effects.iter().any(|effect| effect.assistive));
            details.offensive = Some(effects.iter().any(|effect| effect.offensive));
            details.effects = Some(effects);
        }
        if let Some(request) = skill_info {
            details.skill_info = Some(self.skill_index.inspect(
                type_id,
                request,
                &self.browse_index,
                fields.game_data_language.unwrap_or_default(),
            )?);
        }
        if let Some(compare) = compare_prices {
            details.price_comparison = Some(Box::new(
                self.compare_catalog_prices(&details.variation_type_ids, compare, cancellation)
                    .await?,
            ));
        }
        Ok(details)
    }
}

pub(super) fn unknown_type(type_id: u32, field: impl Into<String>) -> Issue {
    Issue::new(
        "unknown_type",
        field,
        format!("Type {type_id} is absent from the pinned catalog."),
        false,
    )
}

#[test]
#[ignore = "requires the pinned Pyfa eve.db"]
fn catalog_lists_share_repeats_and_expand_only_the_requested_language() {
    use serde_json::json;
    let db = std::env::var_os("RUFA_EVE_DB").unwrap();
    let preview = Preview::open(std::path::Path::new(&db)).unwrap();
    let names = &preview.browse_index.names;
    let request = |language| {
        serde_json::from_value(json!({
        "type_ids": vec![602; MAX_LOOKUPS], "game_data_language": language, "include_traits": true
    })).unwrap()
    };
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    let Err(issue) = preview.inspect_catalog_items(request("zh"), &cancelled) else {
        panic!("cancelled catalog read succeeded");
    };
    assert_eq!(issue.code, "cancelled");
    assert_eq!(names.expanded_bytes(), 0);
    for language in ["en", "zh", "fr", "ja", "ko", "ru"] {
        let before = names.expanded_bytes();
        let result = preview
            .inspect_catalog_items(request(language), &CancellationToken::new())
            .unwrap();
        let CatalogRow::Found(first) = &result.items[0] else {
            panic!("missing Kestrel")
        };
        assert!(first.values.traits.is_some());
        assert!(
            result
                .items
                .iter()
                .all(|v| matches!(v, CatalogRow::Found(item) if Arc::ptr_eq(first, item)))
        );
        let added = names.expanded_bytes() - before;
        // Pyfa reuses the English name for the French and Russian Kestrel.
        assert_eq!(added == 0, matches!(language, "en" | "fr" | "ru"));
        assert!(added <= 64 * 1024);
    }
    assert!(names.english.get().is_none());
}
