//! Public MCP choices map to the existing typed Pyfa operations.
use super::*;
use rufa::preview::{
    AttributeOverrides, BrowseRecentMarketItems, CatalogItems, CombatProfileEditRow,
    CombatProfileKind, ExportedAttributeOverrides, FitMarketCharges, InspectCatalogItems,
    RecentMarketItems,
};

#[derive(JsonSchema)]
#[schemars(untagged)]
pub(super) enum CatalogRequest {
    Search(BrowseCatalog),
    Exact(InspectCatalogItem),
    List(InspectCatalogItems),
    Browse(CatalogBrowser),
}

impl<'de> Deserialize<'de> for CatalogRequest {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        if value.get("text").is_some() {
            serde_json::from_value(value).map(Self::Search)
        } else if value.get("type_ids").is_some() {
            serde_json::from_value(value).map(Self::List)
        } else if value.get("type_id").is_some() || value.get("name").is_some() {
            serde_json::from_value(value).map(Self::Exact)
        } else if value.get("view").is_some() {
            serde_json::from_value(value).map(Self::Browse)
        } else {
            return Err(serde::de::Error::custom("Supply text for search, name or type_id for one exact item, type_ids for up to 128 display names, or view for ship_groups, market_groups, items or recent."));
        }.map_err(serde::de::Error::custom)
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(tag = "view", rename_all = "snake_case")]
#[schemars(transform = close_item_views)]
pub(super) enum CatalogBrowser {
    ShipGroups(BrowseShipGroups),
    MarketGroups(BrowseMarketGroups),
    Items(MarketSelection),
    Recent(BrowseRecentMarketItems),
}

#[derive(Deserialize, JsonSchema)]
#[serde(
    untagged,
    deny_unknown_fields,
    expecting = "For view=items choose market_group_id or fit_charges with workspace and revision. Fitted charges already include published compatible variants. Omit include_variations, debug and published for fit_charges. Use read_attribute_overrides for the saved grid."
)]
pub(super) enum MarketSelection {
    Group {
        market_group_id: u32,
        #[serde(default = "include_variations_by_default")]
        include_variations: bool,
        #[serde(default)]
        debug: bool,
        #[serde(default)]
        include_shortcuts: bool,
        #[serde(flatten)]
        page: ItemPage,
    },
    Charges {
        fit_charges: FitMarketCharges,
        #[serde(default)]
        include_shortcuts: bool,
        #[serde(flatten)]
        page: ItemPage,
    },
}

// Flattened fields leave the generated schemas open. Each items alternative
// must also accept the outer view tag before rejecting extra selectors.
fn close_item_views(schema: &mut schemars::Schema) {
    for view in schema.get_mut("oneOf").unwrap().as_array_mut().unwrap() {
        if let Some(options) = view
            .get_mut("anyOf")
            .and_then(serde_json::Value::as_array_mut)
        {
            for option in options {
                option["properties"]["view"] = serde_json::json!({"const":"items","type":"string"});
                option["additionalProperties"] = false.into();
            }
        }
    }
}

fn include_variations_by_default() -> bool {
    true
}
fn default_limit() -> usize {
    50
}

#[derive(Deserialize, JsonSchema)]
pub(super) struct ItemPage {
    #[serde(default)]
    game_data_language: GameDataLanguage,
    #[serde(default)]
    include_item_columns: bool,
    /// Omit to include every meta group. Zero matches items without a meta group.
    #[schemars(length(max = 32))]
    meta_group_ids: Option<Vec<u32>>,
    after_type_id: Option<u32>,
    /// Page size from 1 to 100. Follow next_after_type_id even on empty filtered pages.
    #[serde(default = "default_limit")]
    #[schemars(range(min = 1, max = 100))]
    limit: usize,
}

impl ItemPage {
    fn request(self) -> BrowseMarketItems {
        BrowseMarketItems {
            game_data_language: self.game_data_language,
            include_item_columns: self.include_item_columns,
            meta_group_ids: self.meta_group_ids,
            after_type_id: self.after_type_id,
            limit: self.limit,
            market_group_id: None,
            fit_charges: None,
            attribute_overrides: None,
            debug: false,
            include_variations: true,
            include_shortcuts: false,
        }
    }
}

impl From<MarketSelection> for BrowseMarketItems {
    fn from(selection: MarketSelection) -> Self {
        match selection {
            MarketSelection::Group {
                market_group_id,
                include_variations,
                debug,
                include_shortcuts,
                page,
            } => Self {
                market_group_id: Some(market_group_id),
                include_variations,
                debug,
                include_shortcuts,
                ..page.request()
            },
            MarketSelection::Charges {
                fit_charges,
                include_shortcuts,
                page,
            } => Self {
                fit_charges: Some(fit_charges),
                include_shortcuts,
                ..page.request()
            },
        }
    }
}

#[derive(Serialize, JsonSchema)]
#[serde(untagged)]
pub(super) enum CatalogResponse {
    Search(CatalogPage),
    Exact(Box<CatalogItemDetails>),
    List(CatalogItems),
    Ships(ShipGroupPage),
    Market(MarketGroupPage),
    Items(MarketItemPage),
    Recent(RecentMarketItems),
}

pub(super) enum CharacterRead {
    List(BrowseSavedCharacters),
    Inspect(CharacterInspectionRequest),
}

impl<'de> Deserialize<'de> for CharacterRead {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        if value.get("preset").is_some()
            && (value.get("include_selection_revision").is_some()
                || value.get("include_esi_links").is_some())
        {
            return Err(serde::de::Error::custom(
                "Selection revisions and EVE links require a saved profile and character_id.",
            ));
        }
        if value.get("preset").is_some() || value.get("character_id").is_some() {
            serde_json::from_value(value).map(Self::Inspect)
        } else {
            serde_json::from_value(value).map(Self::List)
        }
        .map_err(serde::de::Error::custom)
    }
}

#[derive(Serialize, JsonSchema)]
#[serde(untagged)]
pub(super) enum CharacterResponse {
    List(SavedCharacterPage),
    Inspect(Box<CharacterInspectionResponse>),
}

#[derive(Deserialize, JsonSchema)]
#[serde(
    untagged,
    expecting = "Use profile to list sets, add set_id for links or view=export for clipboard text. Use view=builtin without a profile for built-in sets."
)]
pub(super) enum ImplantRead {
    List(BrowseSavedImplantSets),
    Inspect(InspectSavedImplantSet),
    View(ImplantView),
}

#[derive(Deserialize, JsonSchema)]
#[serde(tag = "view", rename_all = "snake_case")]
pub(super) enum ImplantView {
    Builtin(BrowseBuiltinImplantSets),
    Export(ExportSavedImplantSets),
}

#[derive(Serialize, JsonSchema)]
#[serde(untagged)]
pub(super) enum ImplantResponse {
    List(SavedImplantSetPage),
    Inspect(SavedImplantSetDetail),
    Builtin(BuiltinImplantSets),
    Export(ExportedSavedImplantSets),
}

#[derive(Deserialize, JsonSchema)]
#[serde(
    untagged,
    deny_unknown_fields,
    expecting = "Supply kind=damage_patterns or targets. Add profile for saved entries, then id to inspect one or view=export for clipboard text."
)]
pub(super) enum CombatRead {
    List(BrowseCombatProfiles),
    Inspect {
        profile: u64,
        kind: CombatProfileKind,
        id: i64,
    },
    Export {
        profile: u64,
        kind: CombatProfileKind,
        view: ExportView,
    },
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum ExportView {
    Export,
}

#[derive(Serialize, JsonSchema)]
#[serde(untagged)]
pub(super) enum CombatResponse {
    List(CombatProfilePage),
    Inspect {
        kind: CombatProfileKind,
        row: Box<CombatProfileEditRow>,
    },
    Export(ExportedCombatProfiles),
}

#[derive(Deserialize, JsonSchema)]
#[serde(
    untagged,
    deny_unknown_fields,
    expecting = "Supply profile for the saved grid or add view=export for CSV text."
)]
pub(super) enum OverrideRead {
    #[schemars(extend("additionalProperties" = false))]
    Grid {
        profile: u64,
        #[serde(flatten)]
        page: ItemPage,
    },
    Export {
        profile: u64,
        view: ExportView,
    },
}

impl ItemPage {
    pub(super) fn overrides(self, profile: u64) -> BrowseMarketItems {
        BrowseMarketItems {
            attribute_overrides: Some(AttributeOverrides { profile }),
            ..self.request()
        }
    }
}

#[derive(Serialize, JsonSchema)]
#[serde(untagged)]
pub(super) enum OverrideResponse {
    Grid(MarketItemPage),
    Export(ExportedAttributeOverrides),
}

#[derive(Deserialize, JsonSchema)]
#[serde(tag = "format", rename_all = "snake_case")]
pub(super) enum CollectionExport {
    Xml(BackupSavedFits),
    Html(ExportSavedHtml),
}

#[derive(Serialize, JsonSchema)]
#[serde(untagged)]
pub(super) enum CollectionResponse {
    Xml(SavedFitsBackup),
    Html(SavedHtmlReport),
}

// Route by the supplied payload, then let its own strict type validate the
// operation and revision guards. Preserve the original deserialization error.
#[derive(Serialize, JsonSchema)]
#[serde(untagged)]
pub(super) enum ProfileChange<E, B> {
    Edit(E),
    Batch(B),
}

impl<'de, E: serde::de::DeserializeOwned, B: serde::de::DeserializeOwned> Deserialize<'de>
    for ProfileChange<E, B>
{
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        if value.get("text").is_none() && value.get("changes").is_none() {
            serde_json::from_value(value).map(Self::Edit)
        } else {
            serde_json::from_value(value).map(Self::Batch)
        }
        .map_err(serde::de::Error::custom)
    }
}

pub(super) type CharacterChange = ProfileChange<EditSavedCharacterRoster, EditSavedCharacterSkills>;
pub(super) type CharacterChanged =
    ProfileChange<Box<EditedCharacterRoster>, Box<EditedCharacterSkills>>;
pub(super) type ImplantChange = ProfileChange<EditSavedImplantSet, ImportSavedImplantSets>;
pub(super) type ImplantChanged =
    ProfileChange<Box<EditedSavedImplantSet>, Box<ImportedSavedImplantSets>>;
pub(super) type CombatChange = ProfileChange<WriteOnly<EditCombatProfiles>, ImportCombatProfiles>;
pub(super) type CombatChanged =
    ProfileChange<Box<rufa::preview::EditedCombatProfiles>, Box<ImportedCombatProfiles>>;

// The same Rust operations implement reads and edits. Only their preview
// and commit forms belong in an MCP editor, even inside a combined request.
pub(super) struct WriteOnly<T>(pub(super) T);

impl<T: JsonSchema> JsonSchema for WriteOnly<T> {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        T::schema_name()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        let mut schema = T::json_schema(generator);
        schema
            .get_mut("oneOf")
            .and_then(serde_json::Value::as_array_mut)
            .expect("operation-tagged editor")
            .retain(|v| {
                matches!(
                    v["properties"]["operation"]["const"].as_str(),
                    Some("preview" | "commit")
                )
            });
        schema
    }
}

impl<'de, T: serde::de::DeserializeOwned> Deserialize<'de> for WriteOnly<T> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        match value["operation"].as_str() {
            Some("preview" | "commit") => serde_json::from_value(value)
                .map(Self)
                .map_err(serde::de::Error::custom),
            Some("export") => Err(serde::de::Error::custom(
                "Use read_attribute_overrides with view=export for CSV.",
            )),
            Some("inspect") => Err(serde::de::Error::custom(
                "Inspect a saved entry with read_combat_profiles and id.",
            )),
            _ => Err(serde::de::Error::custom(
                "Choose operation preview or commit.",
            )),
        }
    }
}
