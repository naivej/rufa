//! Read selected persisted Pyfa preferences without executing pickle data.
use std::{collections::BTreeMap, path::Path};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{
    model::Issue,
    profile_settings::{
        DEFAULT_SPOOL_SCALE, EOS, FACTOR_RELOAD, FITTING, GLOBAL_CHARACTER, GLOBAL_DAMAGE_PATTERN,
        STRICT_SKILL_LEVELS, Value, read_primitive_settings,
    },
    profiles::Attachment,
};

const HTML: &str = "pyfaServiceHTMLExportSettings";
const UPDATE: &str = "pyfaServiceUpdateSettings";
const CONTEXT: &str = "pyfaContextMenuSettings";
const LOCALE: &str = "localeSettings";
const PRICES: &str = "pyfaPriceMenuSettings";
const MAX_TEXT_BYTES: usize = 4096;

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InspectPyfaPreferences {
    pub profile: u64,
}

#[derive(Clone, PartialEq, Serialize, JsonSchema)]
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
    pub fitting: FittingPreferences,
    /// Price view components included in the total when this profile is loaded.
    pub price_includes: PriceIncludes,
    pub locale: Preference<String>,
    pub eos_locale: Preference<String>,
    /// Pyfa derives this from locale when eos_locale is `Auto`.
    pub effective_eos_locale: String,
    /// Language Pyfa selects for game-data names, including its English fallback.
    pub pyfa_item_name_locale: &'static str,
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

fn read(profile: u64, directory: &Path) -> Result<PyfaPreferences, Issue> {
    let mut files = BTreeMap::new();
    let mut settings = BTreeMap::new();
    for name in [HTML, UPDATE, CONTEXT, LOCALE, PRICES, FITTING, EOS] {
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
    let context = &settings[CONTEXT];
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
    Ok(PyfaPreferences {
        profile,
        source_state: "persisted",
        pyfa_defaults_release: "v2.70.0",
        files,
        html_minimal: value(html, HTML, "minimal", false, boolean)?,
        html_path: value(html, HTML, "path", default_path, text)?,
        update_prerelease: value(update, UPDATE, "prerelease", true, boolean)?,
        update_version: value(update, UPDATE, "version", None, |raw| match raw {
            Value::None => Some(None),
            Value::String(value) if value.len() <= MAX_TEXT_BYTES => Some(Some(value.clone())),
            _ => None,
        })?,
        context_module_fill: value(context, CONTEXT, "moduleFill", true, switch)?,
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
        price_includes: PriceIncludes::parse(&settings[PRICES])?,
        locale,
        eos_locale,
        effective_eos_locale,
        pyfa_item_name_locale,
    })
}

impl Attachment {
    pub(super) fn inspect_pyfa_preferences(&self, profile: u64) -> Result<PyfaPreferences, Issue> {
        let directory = self.directory_checked()?;
        let first = read(profile, directory)?;
        let second = read(profile, directory)?;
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
