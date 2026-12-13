//! Pilot security on a Pacifier is separate from the system's security.
use refine_core::FitSecStatus;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{Issue, LocalFitMetrics};

#[derive(Clone, Copy, Debug, Deserialize, JsonSchema)]
#[serde(transparent)]
pub struct Selection(pub Option<f64>);

#[derive(Clone, Copy, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Input {
    /// Unrounded character security status. The All 5 preset uses 5.
    #[schemars(range(min = -10, max = 5))]
    character: f64,
    /// Omit to use the revision's selection. Null explicitly inherits the character.
    #[serde(default, deserialize_with = "present")]
    r#override: Option<Selection>,
}

fn present<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Selection>, D::Error> {
    Selection::deserialize(d).map(Some)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, JsonSchema)]
pub struct FitSelection {
    /// A null selection inherits the character's status, including after a pilot change.
    pub r#override: Option<f64>,
}

#[derive(Clone, Copy)]
pub(super) struct Captured {
    pub character: f64,
    pub selection: FitSelection,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum View {
    Captured(Resolved),
    Typed(FitSelection),
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct Resolved {
    character: f64,
    r#override: Option<f64>,
    pub effective: f64,
    /// English Pilot Security Status menu entries.
    character_label: String,
    checked: String,
}

impl Selection {
    pub(super) fn checked(self, field: impl Into<String>) -> Result<FitSelection, Issue> {
        if let Some(value) = self.0 {
            validate(value, field)?;
        }
        Ok(FitSelection { r#override: self.0 })
    }
}

fn validate(value: f64, field: impl Into<String>) -> Result<(), Issue> {
    FitSecStatus::from_f64_checked(value)
        .map(|_| ())
        .map_err(|_| {
            Issue::new(
                "invalid_pilot_security",
                field,
                "Use a pilot security status from -10 to 5.",
                false,
            )
        })
}

fn rounded(value: f64) -> String {
    // Python's round(value, 2) retains one fractional digit for whole floats.
    let mut text = format!("{value:.2}");
    if text.ends_with('0') {
        text.pop();
    }
    text
}

pub(super) fn resolve(
    ship_type_id: crate::TypeId,
    metrics: LocalFitMetrics,
    stored: FitSelection,
    input: Option<Input>,
) -> Result<Option<Resolved>, Issue> {
    if ship_type_id != crate::refine_data::PACIFIER
        || !matches!(metrics, LocalFitMetrics::ShieldRepair)
    {
        if input.is_some() || stored.r#override.is_some() {
            return Err(Issue::new(
                "unsupported_pilot_security",
                "pilot_security",
                "Use pilot security with shield_repair on a Pacifier with one active Small Shield Booster I.",
                false,
            ));
        }
        return Ok(None);
    }
    let character = input.map_or(5.0, |input| input.character) + 0.0;
    validate(character, "pilot_security.character")?;
    let choice = match input.and_then(|input| input.r#override) {
        Some(selection) => selection.checked("pilot_security.override")?,
        None => stored,
    };
    Ok(Some(resolved(character, choice)))
}

pub(super) fn resolved(character: f64, choice: FitSelection) -> Resolved {
    let character_label = format!("Character ({})", rounded(character));
    let checked = match choice.r#override {
        None => character_label.clone(),
        Some(value) => match [-10, -8, -6, -4, -2, 0, 1, 2, 3, 4, 5]
            .into_iter()
            .find(|&preset| f64::from(preset) == value)
        {
            Some(preset) => preset.to_string(),
            None => format!("Custom ({})", rounded(value)),
        },
    };
    Resolved {
        character,
        r#override: choice.r#override,
        effective: choice.r#override.unwrap_or(character),
        character_label,
        checked,
    }
}

pub(super) fn capture_scope(field: &'static str) -> Issue {
    Issue::new(
        "unsupported_capture_scope",
        field,
        "Use evaluate_fits with captured and shield_repair for a saved Pacifier. To compare an override, use set_pilot_security on a child revision.",
        false,
    )
}
