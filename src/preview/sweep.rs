//! Expand a table of type IDs only as comparison workers need its rows.
//! Each row starts from the same typed fit and takes the normal validation path.

use super::{
    Fit, Issue, LocalCandidate, LocalColumn, MAX_INPUT_LINE_BYTES, MAX_LOCAL_CANDIDATES,
    ModuleState, Pilot, TypeId, check_length, refine_data,
};
use schemars::JsonSchema;
use serde::{
    Deserialize,
    de::{
        MapAccess, SeqAccess, Visitor,
        value::{MapAccessDeserializer, SeqAccessDeserializer},
    },
};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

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
    /// Shared inline fit.
    base: Fit,
    /// Compare each row under these pilots in order. Omit the outer pilot.
    /// Up to 128 distinct row and pilot combinations after grouping equivalent rows.
    #[serde(default, deserialize_with = "super::model::present")]
    #[schemars(
        with = "Vec<Pilot>", default, skip_serializing_if = "Option::is_none",
        length(min = 1, max = MAX_LOCAL_CANDIDATES)
    )]
    pilots: Option<Vec<Pilot>>,
    /// Zero-based array positions in base.modules or base.implants, independent of slot_index.
    #[schemars(length(min = 1), extend("uniqueItems" = true))]
    vary: Vec<TypeField>,
    /// One type ID per field in vary order. Only charge_at accepts null to unload a charge.
    /// Each row starts from base. Its first result is variants[row_to_variant[i]].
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

/// Retain the first occurrence of each distinct job. Every input row
/// names its variant, including rows whose fit will fail validation.
fn group_rows(rows: &mut Vec<Vec<Option<TypeId>>>) -> Vec<usize> {
    let mut unique_indices = HashMap::with_capacity(rows.len());
    let mut order = Vec::with_capacity(rows.len());
    rows.retain(|row| {
        let next = unique_indices.len();
        let index = *unique_indices.entry(row.clone()).or_insert(next);
        order.push(index);
        index == next
    });
    order
}

pub(super) struct Sweep<I> {
    pub order: Vec<usize>,
    pub pilots: Option<Vec<Pilot>>,
    pub fits: I,
}

impl TypeSweep {
    fn validate_pilots(&self, shared: bool, skill_count: usize) -> Result<(), Issue> {
        let Some(pilots) = &self.pilots else {
            if !shared {
                return Err(Issue::new(
                    "missing_pilot",
                    "pilot",
                    "Supply a shared pilot or a list in candidates.pilots.",
                    false,
                ));
            }
            return Ok(());
        };
        if shared {
            return Err(invalid("pilot", "Use either pilot or candidates.pilots."));
        }
        check_length("candidates.pilots", pilots.len(), MAX_LOCAL_CANDIDATES)?;
        if let Some(i) = pilots
            .iter()
            .position(|p| p.skill_levels.len() > skill_count)
        {
            return Err(Issue::new(
                "invalid_count",
                format!("candidates.pilots[{i}].skill_levels"),
                "This pilot has more skill entries than the game catalog.",
                false,
            ));
        }
        Ok(())
    }

    fn validate_rows(&self) -> Result<(), Issue> {
        let Self {
            base, vary, rows, ..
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
        Ok(())
    }

    fn check_size(&self, submitted: usize, count: usize) -> Result<(), Issue> {
        let fit_bytes = serde_json::to_vec(&self.base)
            .map_err(|e| invalid("candidates.base", e.to_string()))?
            .len();
        let base_bytes = fit_bytes.saturating_mul(submitted);
        if base_bytes > MAX_INPUT_LINE_BYTES {
            return Err(Issue::new(
                "resource_limit",
                "candidates.rows",
                "Split the rows so the repeated base fits use at most 256 KiB of JSON.",
                false,
            ));
        }
        let Some(pilots) = &self.pilots else {
            return Ok(());
        };
        if count > MAX_LOCAL_CANDIDATES {
            return Err(Issue::new(
                "resource_limit",
                "candidates.pilots",
                format!(
                    "These {} distinct rows and {} pilots need {count} comparisons. Split them into batches of at most {MAX_LOCAL_CANDIDATES}.",
                    self.rows.len(),
                    pilots.len()
                ),
                false,
            ));
        }
        // Normalization can copy a shared fit and an adjusted scenario can
        // copy its pilot. Bound both even if the engine can usually share them.
        let pilot_bytes = serde_json::to_vec(pilots)
            .map_err(|e| invalid("candidates.pilots", e.to_string()))?
            .len();
        let expanded = fit_bytes
            .saturating_mul(count.max(submitted))
            .saturating_add(pilot_bytes.saturating_mul(self.rows.len()));
        if expanded > MAX_INPUT_LINE_BYTES {
            return Err(Issue::new(
                "resource_limit",
                "candidates.pilots",
                "Split the rows so repeated fits and pilots use at most 256 KiB of JSON.",
                false,
            ));
        }
        Ok(())
    }

    pub(super) fn expand(
        mut self,
        common: Option<&Pilot>,
        skill_count: usize,
        fitting_columns: Option<&[LocalColumn]>,
    ) -> Result<Sweep<impl ExactSizeIterator<Item = Arc<Fit>>>, Issue> {
        self.validate_pilots(common.is_some(), skill_count)?;
        self.validate_rows()?;
        if let Some(columns) = fitting_columns
            && interchangeable_launchers(&self.base, &self.vary)
        {
            group_magazines(&mut self.rows, columns);
        }
        let mut order = group_rows(&mut self.rows);
        let width = self.pilots.as_ref().map_or(1, Vec::len);
        let count = self.rows.len() * width;
        self.check_size(order.len(), count)?;
        for first in &mut order {
            *first *= width;
        }
        let Self {
            base,
            vary,
            rows,
            pilots,
        } = self;
        let mut expanded = rows.into_iter().flat_map(move |row| {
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
            std::iter::repeat_n(Arc::new(fit), width)
        });
        // The scheduler needs an exact count before taking the first window.
        let fits = (0..count).map(move |_| expanded.next().expect("one fit per assignment"));
        Ok(Sweep {
            order,
            pilots,
            fits,
        })
    }
}

const SCOURGE: TypeId = 210;

fn is_standard_missile(id: TypeId) -> bool {
    matches!(id, SCOURGE | 211..=213)
}

// The selected columns do not expose positions on interchangeable launchers.
// Keep all charge types for damage channels. For totals the standard missiles
// have identical fitting requirements, base damage and Kestrel bonuses.
fn group_magazines(rows: &mut [Vec<Option<TypeId>>], columns: &[LocalColumn]) {
    let show_mix = columns.iter().any(|column| {
        matches!(
            column,
            LocalColumn::PaperDpsEm
                | LocalColumn::PaperDpsThermal
                | LocalColumn::PaperDpsKinetic
                | LocalColumn::PaperDpsExplosive
                | LocalColumn::PaperDpsPure
                | LocalColumn::PaperVolleyHpEm
                | LocalColumn::PaperVolleyHpThermal
                | LocalColumn::PaperVolleyHpKinetic
                | LocalColumn::PaperVolleyHpExplosive
                | LocalColumn::PaperVolleyHpPure
        )
    });
    // Keep each unrecognized charge at the original position for diagnostics.
    for row in rows {
        if !show_mix && row.iter().all(|id| id.is_some_and(is_standard_missile)) {
            row.fill(Some(SCOURGE));
        } else if row
            .iter()
            .flatten()
            .all(|id| refine_data::LOCAL_LIGHT_CHARGES.contains(id))
        {
            // Mixed loads keep the exact charge inventory. Changing a standard
            // type alongside a faction charge can affect the floating-point sum.
            row.sort_unstable();
        }
    }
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
