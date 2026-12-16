//! Read-only estimates from fixed quotes or an attached Pyfa price cache.
use std::collections::{HashMap, HashSet};

use rusqlite::OptionalExtension;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{
    Issue, KESTREL_RACKS, Preview, RevisionSource, content_hash, dna,
    preferences::{Preference, PriceIncludes},
    profile_storage::{
        SavedModuleAdmission, check_schema, connect, db_error, read_cargo_rows, read_module_rows,
    },
    profiles::Attachment,
    purchase_plan::{FACTION_BALLISTIC_CONTROLS, SMALL_CALDARI_SYNCHRONIZER},
};
use crate::{CargoStack, Slot, TypeId, refine_cargo::MAX_CARGO_STACKS, refine_data};

pub(super) mod cache;
use cache::{CacheSnapshot, PriceCache, PriceProviderSettings, observation_time};
#[cfg(windows)]
pub(super) mod market;

#[derive(Debug, JsonSchema)]
#[schemars(untagged)]
pub enum EstimateFitPrice {
    Workspace(WorkspacePrice),
    Saved(SavedPrice),
    Cached(CachedSavedPrice),
}

impl<'de> Deserialize<'de> for EstimateFitPrice {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        if value.get("quote_source").is_some() {
            serde_json::from_value(value).map(Self::Cached)
        } else if value.get("profile").is_some() || value.get("fit_id").is_some() {
            serde_json::from_value(value).map(Self::Saved)
        } else {
            serde_json::from_value(value).map(Self::Workspace)
        }
        .map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkspacePrice {
    pub workspace: u64,
    pub revision: u64,
    pub quotes: Vec<Quote>,
    /// Include cargo in the selected total; defaults to true.
    #[serde(default = "yes")]
    pub include_cargo: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SavedPrice {
    #[serde(flatten)]
    selection: SavedPriceSelection,
    pub quotes: Vec<Quote>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CachedSavedPrice {
    #[serde(flatten)]
    selection: SavedPriceSelection,
    quote_source: CachedQuoteSource,
    /// Inspect Pyfa's cache at this Unix time in seconds. Defaults to the current time.
    as_of_unix_seconds: Option<f64>,
    /// Override freshness for successful fetches in seconds. Defaults to 86,400.
    /// Zero expires at the stored timestamp. Failures and timeouts use their retry windows.
    validity_override_seconds: Option<f64>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum CachedQuoteSource {
    PyfaCache,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct SavedPriceSelection {
    pub profile: u64,
    pub fit_id: u64,
    /// Overrides the persisted Pyfa cargo switch for this estimate.
    pub include_cargo: Option<bool>,
    /// Overrides the persisted Pyfa drones and fighters switch for this estimate.
    pub include_drones_and_fighters: Option<bool>,
    /// Overrides the persisted Pyfa implants and boosters switch for this estimate.
    pub include_implants_and_boosters: Option<bool>,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Quote {
    pub type_id: TypeId,
    /// A null quote means unavailable; zero is an available price.
    #[serde(deserialize_with = "required_nullable")]
    #[schemars(schema_with = "nullable_price_schema")]
    pub unit_isk: Option<f64>,
}

fn required_nullable<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<f64>, D::Error> {
    Option::<f64>::deserialize(d)
}

fn nullable_price_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
    generator.subschema_for::<Option<f64>>()
}

#[derive(Serialize, JsonSchema)]
#[serde(untagged)]
pub enum PriceEstimate {
    Workspace(WorkspaceEstimate),
    Saved(SavedEstimate),
}

#[derive(Serialize, JsonSchema)]
pub struct WorkspaceEstimate {
    workspace: u64,
    revision: u64,
    include_cargo: bool,
    #[serde(flatten)]
    breakdown: PriceBreakdown,
}

#[derive(Serialize, JsonSchema)]
pub struct SavedEstimate {
    source: SavedPriceSource,
    /// Source `request` indicates a component switch overridden for this estimate.
    price_includes: PriceIncludes,
    /// Groups with equipment whose prices are outside scope and were excluded from the total.
    unpriced_excluded_components: Vec<UnpricedGroup>,
    /// Available for a saved estimate made with quote_source set to pyfa_cache.
    #[serde(skip_serializing_if = "Option::is_none")]
    price_cache: Option<Box<PriceCache>>,
    #[serde(flatten)]
    breakdown: PriceBreakdown,
}

#[derive(Serialize, JsonSchema)]
pub(super) struct SavedPriceSource {
    pub(super) profile: u64,
    pub(super) fit_id: u64,
    pub(super) source_state: &'static str,
    /// SHA-256 of the committed pricing inputs and effective component switches.
    pub(super) snapshot_sha256: String,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum UnpricedGroup {
    DronesAndFighters,
    ImplantsAndBoosters,
}

#[derive(Serialize)]
struct SavedPriceComponents {
    modules: Vec<TypeId>,
    cargo: Vec<CargoStack>,
    drones_and_fighters: bool,
    implants_and_boosters: bool,
}

struct SavedPriceSnapshot {
    components: SavedPriceComponents,
    price_includes: PriceIncludes,
    cache: Option<CacheSnapshot>,
}

enum SavedQuoteSource {
    Fixed(HashMap<TypeId, Option<f64>>),
    Cache {
        as_of_unix_seconds: f64,
        validity_override_seconds: Option<f64>,
    },
}

#[derive(Serialize, JsonSchema)]
struct PriceBreakdown {
    ship: ComponentTotal,
    fittings: ComponentTotal,
    cargo: ComponentTotal,
    total: ComponentTotal,
    lines: Vec<PriceLine>,
}

#[derive(Default, Serialize, JsonSchema)]
struct ComponentTotal {
    known_isk: f64,
    complete: bool,
    missing_type_ids: Vec<TypeId>,
}

#[derive(Clone, Copy, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum Component {
    Ship,
    Fittings,
    Cargo,
}

#[derive(Serialize, JsonSchema)]
struct PriceLine {
    component: Component,
    type_id: TypeId,
    quantity: u64,
    unit_isk: Option<f64>,
    cost_isk: Option<f64>,
}

fn issue(code: &'static str, field: impl Into<String>, detail: impl Into<String>) -> Issue {
    Issue::new(code, field, detail, false)
}

pub(super) fn supported(id: TypeId) -> bool {
    id == refine_data::KESTREL
        || refine_data::MODULES
            .iter()
            .any(|m| m.id == id || m.charges.contains(&id))
}

pub(super) fn saved_passive_slot(id: TypeId) -> Option<Slot> {
    if id == SMALL_CALDARI_SYNCHRONIZER {
        Some(Slot::Rig)
    } else {
        FACTION_BALLISTIC_CONTROLS
            .contains(&id)
            .then_some(Slot::Low)
    }
}

fn ammunition(id: TypeId) -> bool {
    refine_data::MODULES.iter().any(|m| m.charges.contains(&id))
}

pub(super) fn saved_price_cargo(id: TypeId) -> bool {
    ammunition(id) || FACTION_BALLISTIC_CONTROLS.contains(&id)
}

impl Preview {
    pub fn estimate_fit_price(&self, request: EstimateFitPrice) -> Result<PriceEstimate, Issue> {
        match request {
            EstimateFitPrice::Workspace(request) => self
                .estimate_workspace_price(request)
                .map(PriceEstimate::Workspace),
            EstimateFitPrice::Saved(request) => {
                let quotes = checked_quotes(&request.quotes, |id| {
                    supported(id) || saved_passive_slot(id).is_some()
                })?;
                self.estimate_saved_price(request.selection, SavedQuoteSource::Fixed(quotes))
                    .map(PriceEstimate::Saved)
            }
            EstimateFitPrice::Cached(request) => {
                let CachedQuoteSource::PyfaCache = request.quote_source;
                let as_of_unix_seconds = observation_time(request.as_of_unix_seconds)?;
                self.estimate_saved_price(
                    request.selection,
                    SavedQuoteSource::Cache {
                        as_of_unix_seconds,
                        validity_override_seconds: request.validity_override_seconds,
                    },
                )
                .map(PriceEstimate::Saved)
            }
        }
    }

    fn estimate_workspace_price(
        &self,
        request: WorkspacePrice,
    ) -> Result<WorkspaceEstimate, Issue> {
        let revision = self
            .lock()?
            .revision(request.workspace, request.revision, "revision");
        let purchase = revision
            .as_ref()
            .is_ok_and(|revision| matches!(revision.source, RevisionSource::Purchase(_)));
        let quotes = checked_quotes(&request.quotes, |id| {
            supported(id) || purchase && super::purchase_plan::supports_quote(id)
        })?;
        let revision = revision?;
        revision.check_no_owned_targeting("revision")?;
        let saved_positions = match &revision.source {
            RevisionSource::Saved(source)
                if revision.fit.ship_type_id == refine_data::KESTREL
                    && source.provenance.combat_profiles.is_none()
                    && source.crystal_implants.is_none()
                    && source.propulsion.is_none() =>
            {
                Some(&source.module_positions)
            }
            _ => None,
        };
        if !purchase
            && saved_positions.is_none()
            && !matches!(
                &revision.source,
                RevisionSource::Created
                    | RevisionSource::Eft(_)
                    | RevisionSource::Dna(_)
                    | RevisionSource::Esi { .. }
                    | RevisionSource::Xml(_)
                    | RevisionSource::XmlFile { .. }
                    | RevisionSource::EftCfg(_)
                    | RevisionSource::EftCfgFile { .. }
            )
        {
            return Err(issue(
                "unsupported_price_origin",
                "revision",
                "Use an ordinary created, imported or captured Kestrel revision, or its edit or fork. To price the current saved fit supply profile and fit_id.",
            ));
        }
        if !purchase {
            let admitted = dna::validate_export(
                &revision.fit,
                self.engine.dna_charges(),
                super::ExportFormat::MultiBuy,
                saved_positions.map_or(dna::ExportOrigin::Ordinary, dna::ExportOrigin::Saved),
            )
            .map_err(|mut err| {
                err.code = "unsupported_price_fit";
                if revision.fit.ship_type_id == refine_data::CARACAL {
                    err.detail = "Workspace pricing does not cover Caracals. For item quantities from a rocket Caracal imported from EFT, DNA, a fitting link or offline ESI, use export_fit with format multi_buy.".to_owned();
                }
                err
            })?;
            let mut seen = HashSet::new();
            for (slot, module) in admitted {
                if slot != Slot::High && !seen.insert(module.type_id) {
                    return Err(issue(
                        "unsupported_price_fit",
                        "fit.modules",
                        format!(
                            "Multiple non-launcher modules of type {} are outside the price scope.",
                            module.type_id
                        ),
                    ));
                }
            }
        }
        validate_price_cargo(
            &revision.fit.cargo,
            if purchase {
                saved_price_cargo
            } else {
                ammunition
            },
        )?;
        let breakdown = price_breakdown(
            revision.fit.modules.iter().map(|module| module.type_id),
            &revision.fit.cargo,
            &quotes,
            request.include_cargo,
        )?;
        Ok(WorkspaceEstimate {
            workspace: request.workspace,
            revision: request.revision,
            include_cargo: request.include_cargo,
            breakdown,
        })
    }

    fn estimate_saved_price(
        &self,
        request: SavedPriceSelection,
        quote_source: SavedQuoteSource,
    ) -> Result<SavedEstimate, Issue> {
        let attachment = self.profiles()?.get(request.profile)?;
        let SavedPriceSnapshot {
            components,
            mut price_includes,
            cache,
        } = attachment.read_saved_price(
            request.fit_id,
            matches!(quote_source, SavedQuoteSource::Cache { .. }),
        )?;
        apply_override(&mut price_includes.cargo, request.include_cargo);
        apply_override(
            &mut price_includes.drones_and_fighters,
            request.include_drones_and_fighters,
        );
        apply_override(
            &mut price_includes.implants_and_boosters,
            request.include_implants_and_boosters,
        );
        let mut unpriced_excluded_components = Vec::new();
        for (present, included, group, field, detail) in [
            (
                components.drones_and_fighters,
                price_includes.drones_and_fighters.value,
                UnpricedGroup::DronesAndFighters,
                "include_drones_and_fighters",
                "Pricing saved drones and fighters is outside this Kestrel scope. Set include_drones_and_fighters to false to exclude them.",
            ),
            (
                components.implants_and_boosters,
                price_includes.implants_and_boosters.value,
                UnpricedGroup::ImplantsAndBoosters,
                "include_implants_and_boosters",
                "Pricing saved applied implants and boosters is outside this Kestrel scope. Set include_implants_and_boosters to false to exclude them.",
            ),
        ] {
            if present {
                if included {
                    return Err(issue("unsupported_price_component", field, detail));
                }
                unpriced_excluded_components.push(group);
            }
        }
        let (quotes, snapshot_hash, price_cache) = match quote_source {
            SavedQuoteSource::Fixed(quotes) => {
                validate_price_cargo(&components.cargo, saved_price_cargo)?;
                (
                    quotes,
                    content_hash(&(&components, &price_includes), "fit_id")?,
                    None,
                )
            }
            SavedQuoteSource::Cache {
                as_of_unix_seconds,
                validity_override_seconds,
            } => {
                let cache = cache.expect("cached estimates read a cache snapshot");
                let quotes = cache.quotes().collect();
                let hash = content_hash(&(&components, &price_includes, &cache), "fit_id")?;
                (
                    quotes,
                    hash,
                    Some(Box::new(
                        cache.observe(as_of_unix_seconds, validity_override_seconds)?,
                    )),
                )
            }
        };
        let breakdown = price_breakdown(
            components.modules.into_iter(),
            &components.cargo,
            &quotes,
            price_includes.cargo.value,
        )?;
        Ok(SavedEstimate {
            source: SavedPriceSource {
                profile: request.profile,
                fit_id: request.fit_id,
                source_state: "persisted",
                snapshot_sha256: format!("{snapshot_hash:x}"),
            },
            price_includes,
            unpriced_excluded_components,
            price_cache,
            breakdown,
        })
    }
}

impl Attachment {
    fn read_saved_price(&self, fit_id: u64, read_cache: bool) -> Result<SavedPriceSnapshot, Issue> {
        let fit_id = i64::try_from(fit_id).map_err(|_| {
            issue(
                "fit_not_found",
                "fit_id",
                "Fit ID is outside the SQLite integer range.",
            )
        })?;
        let directory = self.directory_checked()?;
        let before = PriceIncludes::read(directory)?;
        let cache_settings = read_cache
            .then(|| PriceProviderSettings::read(directory))
            .transpose()?;
        let mut database = connect(directory)?;
        let snapshot = database.transaction().map_err(db_error)?;
        check_schema(&snapshot)?;
        let (hull, drones_and_fighters, implants_and_boosters): (TypeId, bool, bool) = snapshot
            .query_row(
                "SELECT shipID,
                    EXISTS(SELECT 1 FROM drones WHERE fitID = fits.ID
                        AND coalesce(projected, 0) = 0 AND coalesce(amount, 1) <> 0)
                    OR EXISTS(SELECT 1 FROM fighters WHERE fitID = fits.ID
                        AND coalesce(projected, 0) = 0 AND coalesce(amount, 1) <> 0),
                    EXISTS(SELECT 1 FROM boosters WHERE fitID = fits.ID)
                    OR CASE implantLocation WHEN 1 THEN
                        EXISTS(SELECT 1 FROM charImplants WHERE charID = fits.characterID)
                    ELSE
                        EXISTS(SELECT 1 FROM fitImplants WHERE fitID = fits.ID)
                    END
                FROM fits WHERE ID = ?1",
                [fit_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()
            .map_err(db_error)?
            .ok_or_else(|| issue("fit_not_found", "fit_id", "The saved fit does not exist."))?;
        if hull != refine_data::KESTREL {
            return Err(issue(
                "unsupported_price_fit",
                "fit.ship_type_id",
                "Use a saved Kestrel with supported equipment.",
            ));
        }
        let modules: Vec<_> = read_module_rows(
            &snapshot,
            fit_id,
            &KESTREL_RACKS,
            SavedModuleAdmission::WithPassiveItems(saved_passive_slot),
            true,
            |_, _, _| {},
            |module, charge| module.charges.contains(&charge),
        )?
        .modules
        .into_iter()
        .map(|module| module.type_id)
        .collect();
        let cargo = read_cargo_rows(&snapshot, fit_id)?;
        let cache = if let Some((settings_hash, providers)) = cache_settings {
            validate_price_cargo(&cargo, saved_price_cargo)?;
            let ids = std::iter::once(hull)
                .chain(modules.iter().copied())
                .chain(cargo.iter().map(|stack| stack.type_id))
                .collect();
            Some((
                settings_hash,
                CacheSnapshot::read(&snapshot, ids, providers)?,
            ))
        } else {
            None
        };
        snapshot.commit().map_err(db_error)?;
        let after = PriceIncludes::read(directory)?;
        let after_cache_hash = read_cache
            .then(|| PriceProviderSettings::read(directory))
            .transpose()?
            .map(|(hash, _)| hash);
        self.directory_checked()?;
        if before != after || cache.as_ref().map(|(hash, _)| hash) != after_cache_hash.as_ref() {
            return Err(Issue::new(
                "profile_busy",
                "profile.settings",
                "The persisted price settings changed during the estimate. Retry.",
                true,
            ));
        }
        Ok(SavedPriceSnapshot {
            components: SavedPriceComponents {
                modules,
                cargo,
                drones_and_fighters,
                implants_and_boosters,
            },
            price_includes: before.1,
            cache: cache.map(|(_, cache)| cache),
        })
    }
}

fn apply_override(setting: &mut Preference<bool>, value: Option<bool>) {
    if let Some(value) = value {
        *setting = Preference {
            value,
            source: "request",
        };
    }
}

pub(super) fn checked_quotes(
    quotes: &[Quote],
    supports: impl Fn(TypeId) -> bool,
) -> Result<HashMap<TypeId, Option<f64>>, Issue> {
    if quotes.len() > MAX_CARGO_STACKS {
        return Err(issue(
            "resource_limit",
            "quotes",
            format!("Supply at most {MAX_CARGO_STACKS} quotes."),
        ));
    }
    let mut checked = HashMap::with_capacity(quotes.len());
    for (index, quote) in quotes.iter().enumerate() {
        if !supports(quote.type_id) {
            return Err(issue(
                "unsupported_quote",
                format!("quotes[{index}].type_id"),
                format!(
                    "Type {} is outside the supported price scope.",
                    quote.type_id
                ),
            ));
        }
        if quote
            .unit_isk
            .is_some_and(|price| !price.is_finite() || price < 0.0)
        {
            return Err(issue(
                "invalid_quote",
                format!("quotes[{index}].unit_isk"),
                "Use a finite nonnegative ISK price or null.",
            ));
        }
        if checked.insert(quote.type_id, quote.unit_isk).is_some() {
            return Err(issue(
                "duplicate_quote",
                format!("quotes[{index}].type_id"),
                format!("Type {} has more than one quote.", quote.type_id),
            ));
        }
    }
    Ok(checked)
}

fn validate_price_cargo(
    stacks: &[CargoStack],
    supports: impl Fn(TypeId) -> bool,
) -> Result<(), Issue> {
    if stacks.len() > MAX_CARGO_STACKS {
        return Err(issue(
            "resource_limit",
            "fit.cargo",
            format!("At most {MAX_CARGO_STACKS} cargo stacks are supported."),
        ));
    }
    for stack in stacks {
        if !supports(stack.type_id) {
            return Err(issue(
                "unsupported_price_fit",
                "fit.cargo",
                format!(
                    "Cargo type {} is outside the supported price scope.",
                    stack.type_id
                ),
            ));
        }
    }
    Ok(())
}

fn price_breakdown(
    modules: impl Iterator<Item = TypeId>,
    stacks: &[CargoStack],
    quotes: &HashMap<TypeId, Option<f64>>,
    include_cargo: bool,
) -> Result<PriceBreakdown, Issue> {
    let mut lines = Vec::new();
    let mut ship = ComponentTotal {
        complete: true,
        ..Default::default()
    };
    let mut fittings = ComponentTotal {
        complete: true,
        ..Default::default()
    };
    let mut cargo = ComponentTotal {
        complete: true,
        ..Default::default()
    };
    add(
        &mut ship,
        &mut lines,
        quotes,
        Component::Ship,
        refine_data::KESTREL,
        1,
    )?;
    for type_id in modules {
        add(
            &mut fittings,
            &mut lines,
            quotes,
            Component::Fittings,
            type_id,
            1,
        )?;
    }
    for stack in stacks {
        add(
            &mut cargo,
            &mut lines,
            quotes,
            Component::Cargo,
            stack.type_id,
            u64::from(stack.quantity),
        )?;
    }
    let mut total = ComponentTotal {
        complete: true,
        ..Default::default()
    };
    for component in [&ship, &fittings]
        .into_iter()
        .chain(include_cargo.then_some(&cargo))
    {
        total.known_isk = checked_sum(total.known_isk, component.known_isk)?;
        for &id in &component.missing_type_ids {
            if !total.missing_type_ids.contains(&id) {
                total.missing_type_ids.push(id);
            }
        }
    }
    total.complete = total.missing_type_ids.is_empty();
    Ok(PriceBreakdown {
        ship,
        fittings,
        cargo,
        total,
        lines,
    })
}

fn checked_sum(a: f64, b: f64) -> Result<f64, Issue> {
    let sum = a + b;
    if sum.is_finite() {
        Ok(sum)
    } else {
        Err(issue(
            "price_overflow",
            "quotes",
            "Price calculation exceeds the finite ISK range.",
        ))
    }
}

fn add(
    total: &mut ComponentTotal,
    lines: &mut Vec<PriceLine>,
    quotes: &HashMap<TypeId, Option<f64>>,
    component: Component,
    id: TypeId,
    quantity: u64,
) -> Result<(), Issue> {
    let unit = quotes.get(&id).copied().flatten();
    let cost = if quantity == 0 {
        Some(0.0)
    } else {
        unit.map(|p| p * quantity as f64)
    };
    if cost.is_some_and(|value| !value.is_finite()) {
        return Err(issue(
            "price_overflow",
            "quotes",
            "Price calculation exceeds the finite ISK range.",
        ));
    }
    if let Some(cost) = cost {
        total.known_isk = checked_sum(total.known_isk, cost)?;
    } else if !total.missing_type_ids.contains(&id) {
        total.missing_type_ids.push(id);
        total.complete = false;
    }
    if let Some(line) = lines
        .iter_mut()
        .find(|line| line.component == component && line.type_id == id)
    {
        line.quantity += quantity;
        line.cost_isk = match (line.cost_isk, cost) {
            (Some(a), Some(b)) => Some(checked_sum(a, b)?),
            _ => None,
        };
    } else {
        lines.push(PriceLine {
            component,
            type_id: id,
            quantity,
            unit_isk: unit,
            cost_isk: cost,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_cargo_and_unavailable_zero_stack_preserve_known_cost() {
        let quotes = HashMap::from([(210, Some(2.5)), (211, None)]);
        let mut total = ComponentTotal {
            complete: true,
            ..Default::default()
        };
        let mut lines = Vec::new();
        add(&mut total, &mut lines, &quotes, Component::Cargo, 210, 2).unwrap();
        add(&mut total, &mut lines, &quotes, Component::Cargo, 211, 0).unwrap();
        add(&mut total, &mut lines, &quotes, Component::Cargo, 210, 3).unwrap();
        assert_eq!(total.known_isk, 12.5);
        assert!(total.complete);
        assert_eq!(
            lines
                .iter()
                .map(|line| (line.type_id, line.quantity, line.cost_isk))
                .collect::<Vec<_>>(),
            vec![(210, 5, Some(12.5)), (211, 0, Some(0.0))]
        );
        add(&mut total, &mut lines, &quotes, Component::Cargo, 211, 1).unwrap();
        assert!(!total.complete);
        assert_eq!(total.missing_type_ids, vec![211]);
        assert_eq!(lines[1].cost_isk, None);
    }

    #[test]
    fn finite_quotes_cannot_overflow_a_subtotal() {
        let quotes = HashMap::from([(210, Some(f64::MAX))]);
        let mut total = ComponentTotal {
            complete: true,
            ..Default::default()
        };
        let err = add(
            &mut total,
            &mut Vec::new(),
            &quotes,
            Component::Cargo,
            210,
            2,
        )
        .err()
        .unwrap();
        assert_eq!(err.code, "price_overflow");
    }
}
