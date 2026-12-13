//! Read selected persisted Pyfa preferences without executing pickle data.
use std::{collections::BTreeMap, path::Path};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{
    model::Issue,
    profile_settings::{
        DEFAULT_SPOOL_SCALE, EOS, FACTOR_RELOAD, FITTING, GLOBAL_CHARACTER, GLOBAL_DAMAGE_PATTERN,
        GRAPH, NETWORK, NetworkAccess, STRICT_SKILL_LEVELS, Value, read_graph_settings,
        read_id_list_settings, read_network_settings, read_primitive_settings,
        read_settings_with_string_refs,
    },
    profiles::Attachment,
};

const HTML: &str = "pyfaServiceHTMLExportSettings";
const UPDATE: &str = "pyfaServiceUpdateSettings";
const CONTEXT: &str = "pyfaContextMenuSettings";
const STAT_VIEWS: &str = "pyfaServiceStatViewSettings";
const PREVIOUS_OPEN_FITS: &str = "pyfaPrevOpenFits";
const REMEMBERED_FITS_KEY: &str = "pyfaOpenFits";
const CONTEXT_ACTIONS: [&str; 8] = [
    "ammoPattern",
    "changeAffectingSkills",
    "metaSwap",
    "project",
    "moduleFill",
    "spoolup",
    "additionsCopyPaste",
    "cargoFill",
];
// The nine entries are the views requested by the pinned StatsPane, in order.
const STAT_PANE: [(&str, StatViewMode); 9] = [
    ("resources", StatViewMode::Full),
    ("resistances", StatViewMode::Full),
    ("recharge", StatViewMode::Full),
    ("firepower", StatViewMode::Full),
    ("outgoing", StatViewMode::Full),
    ("capacitor", StatViewMode::Full),
    ("targetingMisc", StatViewMode::Minimal),
    ("bombing", StatViewMode::Hidden),
    ("price", StatViewMode::Full),
];

#[derive(Clone, Copy, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StatViewMode {
    Hidden,
    Minimal,
    Full,
}

impl StatViewMode {
    fn parse(raw: &Value) -> Option<Self> {
        match raw {
            Value::Int(0) | Value::Bool(false) => Some(Self::Hidden),
            Value::Int(1) | Value::Bool(true) => Some(Self::Minimal),
            Value::Int(2) => Some(Self::Full),
            _ => None,
        }
    }
}

const LOCALE: &str = "localeSettings";
const PRICES: &str = "pyfaPriceMenuSettings";
const MAX_TEXT_BYTES: usize = 4096;

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InspectPyfaPreferences {
    pub profile: u64,
    /// Include the General page's saved fitting controls and Additions tab label choice.
    #[serde(default)]
    pub include_general_controls: bool,
    /// Include saved reopening preference and remembered fit IDs.
    #[serde(default)]
    pub include_reopen_fits: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
pub struct Preference<T> {
    pub value: T,
    /// `persisted` means the key was present; `default` means it was absent.
    pub source: &'static str,
}

#[derive(Clone, PartialEq, Serialize, JsonSchema)]
pub struct PyfaPreferences {
    pub profile: u64,
    pub source_state: &'static str,
    pub pyfa_defaults_release: &'static str,
    /// SHA-256 of each file, or null when it was absent.
    pub files: BTreeMap<String, Option<String>>,
    pub html_minimal: Preference<bool>,
    pub html_path: Preference<String>,
    pub update_prerelease: Preference<bool>,
    pub update_version: Preference<Option<String>>,
    pub context_module_fill: Preference<bool>,
    /// Visibility settings for the eight built-in context actions, keyed by Pyfa preference name.
    pub context_actions: BTreeMap<&'static str, Preference<bool>>,
    pub stat_view_modes: BTreeMap<&'static str, Preference<StatViewMode>>,
    /// View class names requested by Pyfa’s stats pane when it starts with these settings.
    pub requested_stat_views: Vec<String>,
    /// Saved radio choices from Pyfa's Market & Prices page, keyed by the Pyfa setting.
    pub market_meta_filters: BTreeMap<&'static str, Preference<MarketMetaChoice>>,
    pub fitting: FittingPreferences,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub general_controls: Option<GeneralFittingControls>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reopen_fits: Option<ReopenFitsPreferences>,
    /// Price view components included in the total when this profile is loaded.
    pub price_includes: PriceIncludes,
    pub locale: Preference<String>,
    pub eos_locale: Preference<String>,
    /// Pyfa derives this from locale when eos_locale is `Auto`.
    pub effective_eos_locale: String,
    /// Language Pyfa selects for game-data names, including its English fallback.
    pub pyfa_item_name_locale: &'static str,
}

#[derive(PartialEq)]
pub struct PyfaPreferencesInspection {
    pub preferences: PyfaPreferences,
    pub network_access: Option<NetworkAccessPreferences>,
    pub proxy_settings: Option<ProxySettings>,
    pub esi_settings: Option<EsiPreferences>,
    pub damage_stats_options: Option<DamageStatsOptions>,
    pub drone_graph_options: Option<DroneGraphPreferences>,
}

#[derive(Clone, PartialEq, Serialize, JsonSchema)]
pub struct DroneGraphPreferences {
    pub mode: Preference<crate::DroneGraphMode>,
    pub ignore_lock_range: Preference<bool>,
    pub ignore_drone_control_range: Preference<bool>,
}

#[derive(Clone, PartialEq, Serialize, JsonSchema)]
pub struct DamageStatsOptions {
    /// Checked choice for Apply Projected Items in Damage Stats.
    pub apply_projected_items: Preference<bool>,
    /// Checked choice for Ignore Target Resists in Damage Stats.
    pub ignore_target_resists: Preference<bool>,
}

#[derive(Clone, PartialEq, Serialize, JsonSchema)]
pub struct ApplicationProfileOptions {
    /// Saved Apply Projected Effects choice in Application Profile.
    pub apply_projected_effects: Preference<bool>,
    /// Saved Ignore Target Resists choice in Application Profile.
    pub ignore_target_resists: Preference<bool>,
}

#[derive(Clone, Copy, Default)]
pub struct PreferenceGroups {
    pub network_access: bool,
    pub proxy_settings: bool,
    pub esi_settings: bool,
    pub damage_stats: bool,
    pub drone_graph: bool,
    pub application_profile: bool,
}

#[derive(Clone, PartialEq, Serialize, JsonSchema)]
pub struct NetworkAccessPreferences {
    /// Checked choice for Enable Network.
    pub enabled: Preference<bool>,
    /// Checked choice for EVE Servers, even when Enable Network is off.
    pub eve_servers: Preference<bool>,
    /// Checked choice for Pricing updates, even when Enable Network is off.
    pub pricing_updates: Preference<bool>,
    /// Saved Network permission for EVE Servers.
    pub eve_allowed: bool,
    /// Saved Network permission for Pricing updates.
    pub pricing_allowed: bool,
}

impl NetworkAccessPreferences {
    fn parse(settings: &BTreeMap<String, Value>) -> Result<Self, Issue> {
        let access = value(
            settings,
            NETWORK,
            NetworkAccess::KEY,
            NetworkAccess::default(),
            NetworkAccess::from_setting,
        )?;
        let choice = |value| Preference {
            value,
            source: access.source,
        };
        Ok(Self {
            enabled: choice(access.value.enabled()),
            eve_servers: choice(access.value.eve_servers()),
            pricing_updates: choice(access.value.pricing_updates()),
            eve_allowed: access.value.allows_eve(),
            pricing_allowed: access.value.allows_pricing(),
        })
    }
}

#[derive(Clone, Copy, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProxyMode {
    Direct,
    Automatic,
    Manual,
}

#[derive(Clone, PartialEq, Serialize, JsonSchema)]
pub struct ProxySettings {
    /// Saved selection only. Automatic detection depends on the Pyfa host.
    pub mode: Preference<ProxyMode>,
    /// Nonempty saved address text, even when manual controls are disabled.
    pub address_present: bool,
    /// Nonempty saved port text. This does not validate the endpoint.
    pub port_present: bool,
    /// Nonempty saved username.
    pub login_present: bool,
    /// Nonempty saved password.
    pub password_present: bool,
    /// Both auth fields saved as strings, including a blank password. Direct mode ignores them.
    pub auth_configured: bool,
}

impl ProxySettings {
    fn parse(settings: &BTreeMap<String, Value>) -> Result<Self, Issue> {
        let mode = value(
            settings,
            NETWORK,
            "mode",
            ProxyMode::Automatic,
            |v| match v {
                Value::Int(0) => Some(ProxyMode::Direct),
                Value::Int(1) => Some(ProxyMode::Automatic),
                Value::Int(2) => Some(ProxyMode::Manual),
                _ => None,
            },
        )?;
        // Keep the actual field contents out of the result and any diagnostics.
        let presence = |key, nullable| {
            value(settings, NETWORK, key, None, |v| match v {
                Value::None if nullable => Some(None),
                Value::String(s) if s.len() <= MAX_TEXT_BYTES => Some(Some(!s.is_empty())),
                _ => None,
            })
            .map(|entry| entry.value)
        };
        let login = presence("login", true)?;
        let password = presence("password", true)?;
        Ok(Self {
            mode,
            address_present: presence("address", false)?.unwrap_or(false),
            port_present: presence("port", false)?.unwrap_or(false),
            login_present: login.unwrap_or(false),
            password_present: password.unwrap_or(false),
            auth_configured: login.is_some() && password.is_some(),
        })
    }
}

#[derive(Clone, Copy, PartialEq, Serialize, JsonSchema)]
pub enum PyfaEsiServer {
    Tranquility,
    Serenity,
}

#[derive(Clone, PartialEq, Serialize, JsonSchema)]
pub struct EsiPreferences {
    /// Saved Pyfa server. Rufa's connections remain separate.
    pub server: Preference<PyfaEsiServer>,
    pub auto_login: Preference<bool>,
    /// Whether Pyfa requests its local server when opening the sign-in dialog.
    pub start_server: bool,
    /// Saved service setting, independent of the checkbox on reopening Preferences.
    pub enforce_jwt_expiration: Preference<bool>,
    pub expiration_checkbox_on_reopen: bool,
    /// Export fit to EVE choices. Copy Fit uses separate defaults.
    pub export_charges: Preference<bool>,
    pub export_implants: Preference<bool>,
    pub export_boosters: Preference<bool>,
}

impl EsiPreferences {
    fn read(directory: &Path, files: &mut BTreeMap<String, Option<String>>) -> Result<Self, Issue> {
        const ESI: &str = "pyfaServiceEsiSettings";
        let (hash, settings) = read_settings_with_string_refs(directory, ESI)?;
        files.insert(ESI.to_owned(), hash);
        let server = value(
            &settings,
            ESI,
            "server",
            PyfaEsiServer::Tranquility,
            |v| match v {
                Value::String(s) if s == "Tranquility" => Some(PyfaEsiServer::Tranquility),
                Value::String(s) if s == "Serenity" => Some(PyfaEsiServer::Serenity),
                _ => None,
            },
        )?;
        let auto_login = value(&settings, ESI, "loginMode", true, |v| match v {
            Value::Int(0) => Some(true),
            Value::Int(1) => Some(false),
            _ => None,
        })?;
        let checked = |key| value(&settings, ESI, key, true, boolean);
        Ok(Self {
            start_server: auto_login.value && server.value == PyfaEsiServer::Tranquility,
            server,
            auto_login,
            enforce_jwt_expiration: checked("enforceJwtExpiration")?,
            // PFEsiPref initializes this checkbox with the saved value or True.
            expiration_checkbox_on_reopen: true,
            export_charges: checked("exportCharges")?,
            export_implants: checked("exportImplants")?,
            export_boosters: checked("exportBoosters")?,
        })
    }
}

#[derive(Clone, PartialEq, Serialize, JsonSchema)]
pub struct ReopenFitsPreferences {
    pub enabled: Preference<bool>,
    /// Stored order, including IDs that may no longer refer to saved fits.
    pub remembered_fit_ids: Preference<Vec<i64>>,
}

impl ReopenFitsPreferences {
    fn read(directory: &Path, files: &mut BTreeMap<String, Option<String>>) -> Result<Self, Issue> {
        let (hash, settings) =
            read_id_list_settings(directory, PREVIOUS_OPEN_FITS, REMEMBERED_FITS_KEY)?;
        files.insert(PREVIOUS_OPEN_FITS.to_owned(), hash);
        Ok(Self {
            enabled: value(&settings, PREVIOUS_OPEN_FITS, "enabled", false, checkbox)?,
            remembered_fit_ids: value(
                &settings,
                PREVIOUS_OPEN_FITS,
                REMEMBERED_FITS_KEY,
                Vec::new(),
                |raw| match raw {
                    Value::IntegerList(ids) => Some(ids.clone()),
                    _ => None,
                },
            )?,
        })
    }
}

#[derive(Clone, PartialEq, Serialize, JsonSchema)]
pub struct GeneralFittingControls {
    /// Which quantities the General page selects for Additions tab titles.
    pub additions_tab_labels: Preference<AdditionsTabLabels>,
    pub separate_racks: Preference<bool>,
    pub show_rack_labels: Preference<bool>,
    /// Pyfa enables the Show Rack Labels checkbox when Separate Racks is checked.
    pub rack_labels_enabled: bool,
    pub compact_skills_tooltip: Preference<bool>,
    pub show_fitting_tab_tooltips: Preference<bool>,
    pub open_fits_in_new_tab: Preference<bool>,
    pub show_ship_browser_tooltip: Preference<bool>,
    pub show_omega_icons: Preference<bool>,
    pub change_charges_in_matching_modules: Preference<bool>,
    pub expand_mutated_item_names: Preference<bool>,
}

#[derive(Clone, Copy, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AdditionsTabLabels {
    None,
    Active,
    All,
}

impl AdditionsTabLabels {
    fn from_setting(raw: &Value) -> Option<Self> {
        match raw {
            Value::Int(0) | Value::Bool(false) => Some(Self::None),
            Value::Int(1) | Value::Bool(true) => Some(Self::Active),
            Value::Int(2) => Some(Self::All),
            _ => None,
        }
    }
}

impl GeneralFittingControls {
    fn read(map: &BTreeMap<String, Value>) -> Result<Self, Issue> {
        // Four wx controls receive the expression "setting or False" in Pyfa.
        let fallback = |raw: &Value| match raw {
            Value::None | Value::Float(0.0) => Some(false),
            Value::String(text) if text.is_empty() => Some(false),
            _ => checkbox(raw),
        };
        let separate_racks = value(map, FITTING, "rackSlots", true, fallback)?;
        Ok(Self {
            additions_tab_labels: value(
                map,
                FITTING,
                "additionsLabels",
                AdditionsTabLabels::Active,
                AdditionsTabLabels::from_setting,
            )?,
            rack_labels_enabled: separate_racks.value,
            separate_racks,
            show_rack_labels: value(map, FITTING, "rackLabels", true, fallback)?,
            compact_skills_tooltip: value(map, FITTING, "compactSkills", true, fallback)?,
            show_fitting_tab_tooltips: value(map, FITTING, "showTooltip", true, fallback)?,
            open_fits_in_new_tab: value(map, FITTING, "openFitInNew", false, checkbox)?,
            show_ship_browser_tooltip: value(
                map,
                FITTING,
                "showShipBrowserTooltip",
                true,
                checkbox,
            )?,
            show_omega_icons: value(map, FITTING, "showOmegaIcons", false, checkbox)?,
            change_charges_in_matching_modules: value(
                map,
                FITTING,
                "ammoChangeAll",
                false,
                checkbox,
            )?,
            expand_mutated_item_names: value(map, FITTING, "expandedMutantNames", false, checkbox)?,
        })
    }
}

#[derive(Clone, PartialEq, Serialize, JsonSchema)]
pub struct FittingPreferences {
    /// Opening a fit applies the active Pyfa pilot across fits.
    pub use_global_character: Preference<bool>,
    /// New fits select character implants by default.
    pub use_character_implants_by_default: Preference<bool>,
    /// Opening a fit applies the active Pyfa incoming damage pattern across fits.
    pub use_global_damage_pattern: Preference<bool>,
    pub factor_reload: Preference<bool>,
    pub strict_skill_levels: Preference<bool>,
    /// Fraction of full spool, from 0.0 to 1.0.
    pub default_spool_scale: Preference<f64>,
}

#[derive(Clone, PartialEq, Serialize, JsonSchema)]
pub struct PriceIncludes {
    pub cargo: Preference<bool>,
    pub drones_and_fighters: Preference<bool>,
    pub implants_and_boosters: Preference<bool>,
}

#[derive(Clone, PartialEq, Serialize, JsonSchema)]
pub struct MarketMetaChoice {
    /// Zero-based selection in the pinned Pyfa preference control.
    pub selection: usize,
    /// English text shown for this selection.
    pub label: &'static str,
}

fn market_meta_filters(
    settings: &BTreeMap<String, Value>,
) -> Result<BTreeMap<&'static str, Preference<MarketMetaChoice>>, Issue> {
    const KEEP: &str = "No changes to meta buttons";
    const ALL: &str = "Enable all meta buttons";
    let controls: [(&str, usize, &[&str]); 4] = [
        (
            "marketMGSearchMode",
            0,
            &[
                KEEP,
                "Enable all meta buttons for a duration of search / recents",
                ALL,
            ],
        ),
        ("marketMGMarketSelectMode", 0, &[KEEP, ALL]),
        (
            "marketMGEmptyMode",
            1,
            &[
                KEEP,
                "Enable leftmost available meta button",
                "Enable all available meta buttons",
            ],
        ),
        (
            "marketMGJumpMode",
            0,
            &[
                KEEP,
                "Enable item's meta button",
                "Enable item's meta button, disable others",
                ALL,
            ],
        ),
    ];
    controls
        .into_iter()
        .map(|(key, default, labels)| {
            let choice = |selection| {
                labels
                    .get(selection)
                    .map(|&label| MarketMetaChoice { selection, label })
            };
            let selected = value(
                settings,
                PRICES,
                key,
                MarketMetaChoice {
                    selection: default,
                    label: labels[default],
                },
                |raw| match raw {
                    Value::Int(n) => choice(usize::try_from(*n).ok()?),
                    Value::Bool(on) => choice(usize::from(*on)),
                    _ => None,
                },
            )?;
            Ok((key, selected))
        })
        .collect()
}

impl PriceIncludes {
    fn parse(settings: &BTreeMap<String, Value>) -> Result<Self, Issue> {
        Ok(Self {
            cargo: value(settings, PRICES, "cargo", true, switch)?,
            drones_and_fighters: value(settings, PRICES, "drones", true, switch)?,
            implants_and_boosters: value(settings, PRICES, "character", false, switch)?,
        })
    }

    pub(super) fn read(directory: &Path) -> Result<(Option<String>, Self), Issue> {
        let (hash, settings) = read_primitive_settings(directory, PRICES, true)?;
        Ok((hash, Self::parse(&settings)?))
    }
}

pub(super) fn value<T>(
    map: &BTreeMap<String, Value>,
    file: &str,
    key: &str,
    default: T,
    convert: impl FnOnce(&Value) -> Option<T>,
) -> Result<Preference<T>, Issue> {
    match map.get(key) {
        None => Ok(Preference {
            value: default,
            source: "default",
        }),
        Some(raw) => convert(raw)
            .map(|value| Preference {
                value,
                source: "persisted",
            })
            .ok_or_else(|| {
                Issue::new(
                    "unsupported_profile_settings",
                    format!("settings/{file}"),
                    format!("{key} has an unsupported value or type."),
                    false,
                )
            }),
    }
}

fn boolean(raw: &Value) -> Option<bool> {
    match raw {
        Value::Bool(value) => Some(*value),
        _ => None,
    }
}

fn checkbox(raw: &Value) -> Option<bool> {
    match raw {
        Value::Int(number) => Some(*number != 0),
        _ => boolean(raw),
    }
}

// Pyfa ships these switches as 0/1 and its context-menu handlers save bools.
fn switch(raw: &Value) -> Option<bool> {
    match raw {
        Value::Int(0) => Some(false),
        Value::Int(1) => Some(true),
        _ => boolean(raw),
    }
}

pub(super) fn text(raw: &Value) -> Option<String> {
    match raw {
        Value::String(value) if value.len() <= MAX_TEXT_BYTES => Some(value.clone()),
        _ => None,
    }
}

fn spool_scale(raw: &Value) -> Option<f64> {
    match raw {
        Value::Int(0) => Some(0.0),
        Value::Int(1) => Some(1.0),
        Value::Float(value) if (0.0..=1.0).contains(value) => Some(*value),
        _ => None,
    }
}

fn read(
    request: &InspectPyfaPreferences,
    directory: &Path,
    groups: PreferenceGroups,
) -> Result<(PyfaPreferencesInspection, Option<ApplicationProfileOptions>), Issue> {
    let mut files = BTreeMap::new();
    let mut settings = BTreeMap::new();
    for name in [
        HTML, UPDATE, CONTEXT, LOCALE, PRICES, FITTING, EOS, STAT_VIEWS,
    ] {
        let (hash, map) = read_primitive_settings(directory, name, true)?;
        files.insert(name.to_owned(), hash);
        settings.insert(name, map);
    }
    let default_path = directory
        .join("pyfaFits.html")
        .to_str()
        .ok_or_else(|| {
            Issue::new(
                "unsupported_profile_settings",
                "settings/pyfaServiceHTMLExportSettings",
                "The default HTML path cannot be represented as UTF-8.",
                false,
            )
        })?
        .to_owned();
    let html = &settings[HTML];
    let update = &settings[UPDATE];
    let context_actions = CONTEXT_ACTIONS
        .into_iter()
        .map(|key| Ok((key, value(&settings[CONTEXT], CONTEXT, key, true, switch)?)))
        .collect::<Result<BTreeMap<_, _>, Issue>>()?;
    let mut stat_view_modes = BTreeMap::new();
    let mut requested_stat_views = Vec::new();
    for (key, default) in STAT_PANE {
        let mode = value(
            &settings[STAT_VIEWS],
            STAT_VIEWS,
            key,
            default,
            StatViewMode::parse,
        )?;
        match mode.value {
            StatViewMode::Full => requested_stat_views.push(format!("{key}ViewFull")),
            StatViewMode::Minimal => requested_stat_views.push(format!("{key}ViewMinimal")),
            StatViewMode::Hidden => {}
        }
        stat_view_modes.insert(key, mode);
    }
    // The service also stores these two options for views absent from the pane.
    for key in ["miningyield", "drones"] {
        stat_view_modes.insert(
            key,
            value(
                &settings[STAT_VIEWS],
                STAT_VIEWS,
                key,
                StatViewMode::Full,
                StatViewMode::parse,
            )?,
        );
    }
    let fitting = &settings[FITTING];
    let eos = &settings[EOS];
    let locale = &settings[LOCALE];
    let locale = value(locale, LOCALE, "locale", "en_US".to_owned(), text)?;
    let eos_locale = value(
        &settings[LOCALE],
        LOCALE,
        "eos_locale",
        "Auto".to_owned(),
        text,
    )?;
    let effective_eos_locale = if eos_locale.value == "Auto" {
        locale.value.split('_').next().unwrap_or("").to_owned()
    } else {
        eos_locale.value.clone()
    };
    let pyfa_item_name_locale = match effective_eos_locale.as_str() {
        "fr" => "fr",
        "ja" => "ja",
        "ko" => "ko",
        "ru" => "ru",
        "zh" => "zh",
        _ => "en",
    };
    let reopen_fits = request
        .include_reopen_fits
        .then(|| ReopenFitsPreferences::read(directory, &mut files))
        .transpose()?;
    let esi_settings = groups
        .esi_settings
        .then(|| EsiPreferences::read(directory, &mut files))
        .transpose()?;
    let mut network_access = None;
    let mut proxy_settings = None;
    if groups.network_access || groups.proxy_settings {
        let (hash, network) = read_network_settings(directory)?;
        files.insert(NETWORK.to_owned(), hash);
        if groups.network_access {
            network_access = Some(NetworkAccessPreferences::parse(&network)?);
        }
        if groups.proxy_settings {
            proxy_settings = Some(ProxySettings::parse(&network)?);
        }
    }
    // The graph options share one file. Read one snapshot per pass.
    let mut damage_stats_options = None;
    let mut application_profile_options = None;
    let mut drone_graph_options = None;
    if groups.damage_stats || groups.application_profile || groups.drone_graph {
        let (hash, graph) = read_graph_settings(directory)?;
        files.insert(GRAPH.to_owned(), hash);
        let checked = |key| value(&graph, GRAPH, key, true, boolean);
        if groups.damage_stats {
            damage_stats_options = Some(DamageStatsOptions {
                apply_projected_items: checked("applyProjected")?,
                ignore_target_resists: checked("ignoreResists")?,
            });
        }
        if groups.drone_graph {
            use crate::DroneGraphMode;
            drone_graph_options = Some(DroneGraphPreferences {
                mode: value(
                    &graph,
                    GRAPH,
                    "mobileDroneMode",
                    DroneGraphMode::Auto,
                    |raw| match raw {
                        Value::Int(1) => Some(DroneGraphMode::Auto),
                        Value::Int(2) => Some(DroneGraphMode::StickToAttacker),
                        Value::Int(3) => Some(DroneGraphMode::StickToTarget),
                        _ => None,
                    },
                )?,
                ignore_lock_range: checked("ignoreLockRange")?,
                ignore_drone_control_range: value(&graph, GRAPH, "ignoreDCR", false, boolean)?,
            });
        }
        if groups.application_profile {
            application_profile_options = Some(ApplicationProfileOptions {
                apply_projected_effects: checked("ammoOptimalApplyProjected")?,
                ignore_target_resists: checked("ammoOptimalIgnoreResists")?,
            });
        }
    }
    let preferences = PyfaPreferences {
        profile: request.profile,
        source_state: "persisted",
        pyfa_defaults_release: crate::PYFA_BUILD.pyfa_release,
        files,
        html_minimal: value(html, HTML, "minimal", false, boolean)?,
        html_path: value(html, HTML, "path", default_path, text)?,
        update_prerelease: value(update, UPDATE, "prerelease", true, boolean)?,
        update_version: value(update, UPDATE, "version", None, |raw| match raw {
            Value::None => Some(None),
            Value::String(value) if value.len() <= MAX_TEXT_BYTES => Some(Some(value.clone())),
            _ => None,
        })?,
        context_module_fill: context_actions["moduleFill"].clone(),
        context_actions,
        stat_view_modes,
        requested_stat_views,
        market_meta_filters: market_meta_filters(&settings[PRICES])?,
        fitting: FittingPreferences {
            use_global_character: value(fitting, FITTING, GLOBAL_CHARACTER, false, boolean)?,
            use_character_implants_by_default: value(
                fitting,
                FITTING,
                "useCharacterImplantsByDefault",
                true,
                boolean,
            )?,
            use_global_damage_pattern: value(
                fitting,
                FITTING,
                GLOBAL_DAMAGE_PATTERN,
                false,
                boolean,
            )?,
            factor_reload: value(fitting, FITTING, FACTOR_RELOAD, false, boolean)?,
            strict_skill_levels: value(eos, EOS, STRICT_SKILL_LEVELS, true, boolean)?,
            default_spool_scale: value(eos, EOS, DEFAULT_SPOOL_SCALE, 1.0, spool_scale)?,
        },
        general_controls: request
            .include_general_controls
            .then(|| GeneralFittingControls::read(fitting))
            .transpose()?,
        reopen_fits,
        price_includes: PriceIncludes::parse(&settings[PRICES])?,
        locale,
        eos_locale,
        effective_eos_locale,
        pyfa_item_name_locale,
    };
    Ok((
        PyfaPreferencesInspection {
            preferences,
            network_access,
            proxy_settings,
            esi_settings,
            damage_stats_options,
            drone_graph_options,
        },
        application_profile_options,
    ))
}

impl Attachment {
    pub(super) fn inspect_pyfa_preferences(
        &self,
        request: &InspectPyfaPreferences,
        groups: PreferenceGroups,
    ) -> Result<(PyfaPreferencesInspection, Option<ApplicationProfileOptions>), Issue> {
        let directory = self.directory_checked()?;
        let read = || read(request, directory, groups);
        let first = read()?;
        let second = read()?;
        self.directory_checked()?;
        if first != second {
            return Err(Issue::new(
                "profile_busy",
                "profile.settings",
                "Persisted preferences changed during the read. Retry.",
                true,
            ));
        }
        Ok(first)
    }
}
