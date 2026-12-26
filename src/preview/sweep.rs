//! Expand a table of type IDs only as comparison workers need its rows.
//! Each row starts from the same typed fit and takes the normal validation path.

use super::{
    Fit, Issue, LocalCandidate, LocalVariant, MAX_INPUT_LINE_BYTES, MAX_LOCAL_CANDIDATES,
    ModuleState, TypeId, refine_data,
};
use schemars::JsonSchema;
use serde::{
    Deserialize,
    de::{
        MapAccess, SeqAccess, Visitor,
        value::{MapAccessDeserializer, SeqAccessDeserializer},
    },
};
use std::collections::{HashMap, HashSet};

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

/// For each requested row, the distinct fit that supplies its result.
#[derive(Default)]
pub(super) enum RowOrder {
    #[default]
    Input,
    Grouped(Vec<usize>),
}

impl RowOrder {
    fn group(rows: &mut Vec<Vec<Option<TypeId>>>) -> Self {
        let mut unique_indices = HashMap::with_capacity(rows.len());
        let mut order = Vec::with_capacity(rows.len());
        rows.retain(|row| {
            let next = unique_indices.len();
            let index = *unique_indices.entry(row.clone()).or_insert(next);
            order.push(index);
            index == next
        });
        if rows.len() == order.len() {
            Self::Input
        } else {
            Self::Grouped(order)
        }
    }

    pub fn restore(self, variants: Vec<LocalVariant>) -> Vec<LocalVariant> {
        let Self::Grouped(order) = self else {
            return variants;
        };
        order
            .into_iter()
            .enumerate()
            .map(|(index, unique)| {
                let mut row = variants[unique].clone();
                match &mut row {
                    LocalVariant::Complete { index: i, .. }
                    | LocalVariant::Failed { index: i, .. } => *i = index,
                }
                row
            })
            .collect()
    }
}

impl TypeSweep {
    pub(super) fn fits(
        self,
        totals_only: bool,
    ) -> Result<(RowOrder, impl ExactSizeIterator<Item = Fit>), Issue> {
        let Self {
            base,
            vary,
            mut rows,
        } = self;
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
        // The pinned standard charges have identical fitting requirements,
        // effect and damage amount. Kestrel and pilot bonuses apply equally to
        // each damage type. Columns report the total, never its damage split.
        // Keep the original assignments for full fits and positional errors.
        if totals_only && interchangeable_launchers(&base, &vary) {
            for row in &mut rows {
                if row.iter().all(|id| id.is_some_and(is_standard_missile)) {
                    row.fill(Some(SCOURGE));
                }
            }
        }
        let order = RowOrder::group(&mut rows);
        let fits = rows.into_iter().map(move |row| {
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
        });
        Ok((order, fits))
    }
}

const SCOURGE: TypeId = 210;

fn is_standard_missile(id: TypeId) -> bool {
    matches!(id, SCOURGE | 211..=213)
}

fn interchangeable_launchers(base: &Fit, vary: &[TypeField]) -> bool {
    use refine_data::LIGHT_MISSILE_LAUNCHER_I as LAUNCHER;
    base.ship_type_id == refine_data::KESTREL
        && base.unsupported_equipment(false).is_none()
        && base
            .modules
            .iter()
            .filter(|m| m.type_id == LAUNCHER)
            .count()
            <= 4
        && vary.iter().all(
            |field| matches!(*field, TypeField::Charge(i) if base.modules[i].type_id == LAUNCHER),
        )
        && base.modules.iter().enumerate().all(|(i, module)| {
            if module.type_id != LAUNCHER {
                // Other weapon types can change damage accumulation order.
                return refine_data::find_module(module.type_id, false).is_some_and(|m| {
                    m.charges.is_empty() && m.rack != refine_core::ModuleRack::High
                });
            }
            module.state.is_none_or(|s| s == ModuleState::Active)
                && module.mutation.is_none()
                && module.range_m.is_none()
                && module.spool.is_none()
                && (vary.contains(&TypeField::Charge(i))
                    || module.charge_type_id.is_some_and(is_standard_missile))
        })
}

fn invalid(field: impl Into<String>, detail: impl Into<String>) -> Issue {
    Issue::new("invalid_sweep", field, detail, false)
}
