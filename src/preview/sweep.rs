//! Expand a table of type IDs only as comparison workers need its rows.
//! Each row starts from the same typed fit and takes the normal validation path.

use super::{Fit, Issue, LocalCandidate, MAX_INPUT_LINE_BYTES, MAX_LOCAL_CANDIDATES, TypeId};
use schemars::JsonSchema;
use serde::{
    Deserialize,
    de::{
        MapAccess, SeqAccess, Visitor,
        value::{MapAccessDeserializer, SeqAccessDeserializer},
    },
};
use std::collections::HashSet;

#[derive(Debug, JsonSchema)]
#[schemars(untagged, inline)]
pub enum LocalCandidates {
    List(#[schemars(length(min = 1, max = MAX_LOCAL_CANDIDATES))] Vec<LocalCandidate>),
    Sweep(Box<TypeSweep>),
}

impl LocalCandidates {
    pub(super) fn len(&self) -> usize {
        match self {
            Self::List(list) => list.len(),
            Self::Sweep(sweep) => sweep.rows.len(),
        }
    }
}

// An untagged serde enum would buffer every individual fit and lose the
// selected form's field errors and the numeric keys of explicit skill maps.
impl<'de> Deserialize<'de> for LocalCandidates {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Inputs;
        impl<'de> Visitor<'de> for Inputs {
            type Value = LocalCandidates;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a candidate list or a table with base, vary and rows")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, rows: A) -> Result<Self::Value, A::Error> {
                Vec::deserialize(SeqAccessDeserializer::new(rows)).map(LocalCandidates::List)
            }

            fn visit_map<A: MapAccess<'de>>(self, table: A) -> Result<Self::Value, A::Error> {
                Box::deserialize(MapAccessDeserializer::new(table)).map(LocalCandidates::Sweep)
            }
        }
        deserializer.deserialize_any(Inputs)
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TypeSweep {
    /// Shared inline fit. Supply one pilot for the batch.
    base: Fit,
    /// Zero-based array positions in base.modules or base.implants, independent of slot_index.
    #[schemars(length(min = 1), extend("uniqueItems" = true))]
    vary: Vec<TypeField>,
    /// One type ID per field in vary order. Only charge_at accepts null to unload a charge.
    /// Each row starts from base.
    #[schemars(length(min = 1, max = MAX_LOCAL_CANDIDATES))]
    rows: Vec<Vec<Option<TypeId>>>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, JsonSchema, PartialEq)]
enum TypeField {
    #[serde(rename = "charge_at")]
    Charge(usize),
    #[serde(rename = "module_at")]
    Module(usize),
    #[serde(rename = "implant_at")]
    Implant(usize),
}

impl TypeSweep {
    pub(super) fn fits(self) -> Result<impl ExactSizeIterator<Item = Fit>, Issue> {
        let Self { base, vary, rows } = self;
        if vary.is_empty() {
            return Err(invalid(
                "candidates.vary",
                "Choose at least one field to vary.",
            ));
        }
        let mut seen = HashSet::new();
        for (index, &field) in vary.iter().enumerate() {
            let exists = match field {
                TypeField::Charge(i) | TypeField::Module(i) => i < base.modules.len(),
                TypeField::Implant(i) => i < base.implants.len(),
            };
            if !exists || !seen.insert(field) {
                return Err(invalid(
                    format!("candidates.vary[{index}]"),
                    "Select each field once using its zero-based position in base.modules or base.implants.",
                ));
            }
        }
        for (index, row) in rows.iter().enumerate() {
            if row.len() != vary.len() {
                return Err(invalid(
                    format!("candidates.rows[{index}]"),
                    "Supply one type ID for each field in vary order.",
                ));
            }
            for (column, (field, id)) in vary.iter().zip(row).enumerate() {
                if id.is_none() && !matches!(field, TypeField::Charge(_)) {
                    return Err(invalid(
                        format!("candidates.rows[{index}][{column}]"),
                        "Only charge_at accepts null. Supply a type ID for a module or implant.",
                    ));
                }
            }
        }
        // Prevent a single large input from multiplying into many retained
        // fits. Use the same budget as a batch of fully specified candidates.
        let size = serde_json::to_vec(&base)
            .map_err(|e| invalid("candidates.base", e.to_string()))?
            .len();
        if size.saturating_mul(rows.len()) > MAX_INPUT_LINE_BYTES {
            return Err(Issue::new(
                "resource_limit",
                "candidates.rows",
                "Split the rows so the repeated base fits use at most 256 KiB of JSON.",
                false,
            ));
        }
        Ok(rows.into_iter().map(move |row| {
            let mut fit = base.clone();
            for (&field, id) in vary.iter().zip(row) {
                match field {
                    TypeField::Charge(i) => fit.modules[i].charge_type_id = id,
                    TypeField::Module(i) => fit.modules[i].type_id = id.expect("validated module"),
                    TypeField::Implant(i) => {
                        fit.implants[i].type_id = id.expect("validated implant")
                    }
                }
            }
            fit
        }))
    }
}

fn invalid(field: impl Into<String>, detail: impl Into<String>) -> Issue {
    Issue::new("invalid_sweep", field, detail, false)
}
