//! Apply one Pyfa drone roll to a physical Dominix stack, or transfer it as text.

use std::collections::BTreeMap;

use super::{
    Change, EftCatalog, FitEdit, Issue, ModuleMutation, Revision, RevisionSource,
    addition_paste::{Pane, Paste, SourceLines},
    catalog_browse::BrowseIndex,
    drone_stacks, eft,
    model::{DroneReplacement, DroneRollRange, ExportDroneStack},
    mutated_module,
};
use crate::{
    DroneStack, Fit, Mutation, TypeId,
    refine_drones::mutation::{ATTRIBUTES, BASES, RESULT, Rolls},
};

fn unsupported(field: impl Into<String>, detail: &str) -> Issue {
    Issue::new("unsupported_drone_mutation", field, detail, false)
}

fn normalize(
    rolls: &Rolls,
    mutation: &mut Mutation,
    prior: Option<&Mutation>,
    field: String,
    warnings: &mut Vec<Issue>,
) -> Result<(), Issue> {
    rolls.normalize(mutation, prior, &field, |id, requested, applied| {
        let mut issue = Issue::new(
            "mutation_value_clamped",
            format!("{field}.attribute_values.{id}"),
            format!(
                "Requested {requested} for drone attribute {id}. The mutaplasmid uses {applied}."
            ),
            false,
        );
        issue.mutation_clamp = Some(Box::new(super::MutationClamp::Drone {
            attribute_id: id,
            requested,
            applied,
        }));
        warnings.push(issue);
    })?;
    Ok(())
}

pub(super) fn normalize_input(
    rolls: &Rolls,
    fit: &mut Fit,
    warnings: &mut Vec<Issue>,
) -> Result<(), Issue> {
    drone_stacks::validate_bay(fit)?;
    for (index, stack) in fit.drones.iter_mut().enumerate() {
        if let Some(mutation) = &mut stack.mutation {
            normalize(
                rolls,
                mutation,
                None,
                format!("fit.drones[{index}].mutation"),
                warnings,
            )?;
        }
    }
    Ok(())
}

pub(super) fn prepare(
    rolls: &Rolls,
    fit: &Fit,
    edit: &mut FitEdit,
    index: usize,
    warnings: &mut Vec<Issue>,
) -> Result<(), Issue> {
    let field = || format!("edits[{index}].mutation");
    match edit {
        FitEdit::SetDroneMutation {
            stack_index,
            mutation: ModuleMutation::Set(mutation),
        } => {
            drone_stacks::validate_bay(fit)?;
            let stack = drone_stacks::get(
                &fit.drones,
                *stack_index,
                format!("edits[{index}].stack_index"),
            )?;
            let prior = stack.mutation.as_ref();
            if mutation.base_type_id != prior.map_or(stack.type_id, |m| m.base_type_id) {
                return Err(unsupported(
                    format!("{}.base_type_id", field()),
                    "Select the base type of the chosen stack.",
                ));
            }
            if prior.is_some_and(|m| mutation.mutaplasmid_type_id != m.mutaplasmid_type_id) {
                return Err(unsupported(
                    format!("{}.mutaplasmid_type_id", field()),
                    "Revert the stack first to use another mutaplasmid. Select its new position for the next edit.",
                ));
            }
            normalize(rolls, mutation, prior, field(), warnings)
        }
        FitEdit::StowBayStack {
            type_id,
            mutation: Some(mutation),
            ..
        }
        | FitEdit::AddDrone {
            type_id,
            mutation: Some(mutation),
            ..
        } => {
            if *type_id != RESULT {
                return Err(unsupported(
                    format!("edits[{index}].type_id"),
                    "Use type 60478 for a rolled light drone.",
                ));
            }
            normalize(rolls, mutation, None, field(), warnings)
        }
        _ => Ok(()),
    }
}

pub(super) fn set(
    fit: &mut Fit,
    stack_index: usize,
    mutation: ModuleMutation,
    field: impl Fn(&str) -> String,
) -> Result<DroneReplacement, Issue> {
    let before = drone_stacks::get(&fit.drones, stack_index, field("stack_index"))?.clone();
    let mut after = before.clone();
    match mutation {
        ModuleMutation::Set(roll) => {
            after.type_id = RESULT;
            after.mutation = Some(roll);
        }
        ModuleMutation::Revert(()) => {
            let old = after.mutation.take().ok_or_else(|| {
                unsupported(field("mutation"), "Select a mutated drone stack to revert.")
            })?;
            after.type_id = old.base_type_id;
        }
    }
    // Convert and Revert replace the row. Changing values keeps its position.
    let result_index = if before.type_id == after.type_id {
        fit.drones[stack_index] = after.clone();
        stack_index
    } else {
        fit.drones.remove(stack_index);
        fit.drones.push(after.clone());
        fit.drones.len() - 1
    };
    Ok(DroneReplacement {
        stack_index,
        result_index,
        before,
        after,
    })
}

type Draws = BTreeMap<u32, f64>;

pub(super) enum Stats {
    Defaults,
    Random(Option<Draws>),
}

fn random_draws(draws: Option<Draws>, field: String) -> Result<Draws, Issue> {
    if let Some(draws) = draws {
        if !draws.keys().copied().eq(ATTRIBUTES) || draws.values().any(|v| !(0.0..=1.0).contains(v))
        {
            return Err(Issue::new(
                "invalid_drone_draws",
                field,
                "Supply a fraction from 0 to 1 for each of 9, 37, 54, 64, 158, 160, 263 and 265. Omit draws for new random values.",
                false,
            ));
        }
        return Ok(draws);
    }
    let mut bytes = [0; 8 * ATTRIBUTES.len()];
    getrandom::fill(&mut bytes).map_err(|_| {
        Issue::new(
            "randomness_unavailable",
            field,
            "The operating system could not supply random values. Retry or supply draws.",
            true,
        )
    })?;
    // Independent 53-bit fractions on [0, 1), as in Python's random.random().
    Ok(ATTRIBUTES
        .into_iter()
        .zip(bytes.as_chunks::<8>().0)
        .map(|(id, chunk)| {
            let bits = u64::from_le_bytes(*chunk) >> 11;
            (id, bits as f64 / (1_u64 << 53) as f64)
        })
        .collect())
}

fn decimal_places(endpoint: f64) -> usize {
    // AttributeSlider uses floatUnerr on both endpoints, as does Pyfa's clipboard.
    let text = mutated_module::clipboard_value(endpoint);
    text.split_once('.')
        .map_or(3, |(_, fraction)| fraction.len().clamp(3, 5))
}

pub(super) fn roll(
    rolls: &Rolls,
    fit: &mut Fit,
    stack_index: usize,
    stats: Stats,
    field: impl Fn(&str) -> String,
) -> Result<Change, Issue> {
    drone_stacks::validate_bay(fit)?;
    let stack = drone_stacks::get(&fit.drones, stack_index, field("stack_index"))?;
    let mut mutation = stack.mutation.clone().ok_or_else(|| {
        unsupported(
            field("stack_index"),
            "Apply a mutaplasmid before changing a drone's stats.",
        )
    })?;
    let draws = match stats {
        Stats::Defaults => None,
        Stats::Random(draws) => Some(random_draws(draws, field("draws"))?),
    };
    let mut attribute_ranges = BTreeMap::new();
    for (id, limits) in rolls.ranges(&mutation, &field("stack_index"))? {
        let minimum = limits.minimum();
        let maximum = limits.maximum();
        let places = decimal_places(minimum).max(decimal_places(maximum));
        let base = limits.base;
        let value = if let Some(draws) = &draws {
            let raw = minimum + (maximum - minimum) * draws[&id];
            // On close Pyfa reads SpinCtrlDouble, not the preliminary value.
            // Decimal formatting rounds the binary float with ties to even.
            let rounded = format!("{raw:.places$}")
                .parse::<f64>()
                .expect("formatted finite drone value");
            limits.validate(rounded)
        } else {
            base
        };
        mutation.attribute_values.insert(id, value);
        attribute_ranges.insert(
            id,
            DroneRollRange {
                base,
                minimum,
                maximum,
                decimal_places: places,
            },
        );
    }
    let replacement = set(fit, stack_index, ModuleMutation::Set(mutation), field)?;
    Ok(Change::DroneRoll {
        replacement,
        attribute_ranges,
        draws,
    })
}

pub(super) fn parse(
    catalog: &EftCatalog,
    rolls: &Rolls,
    raw: &str,
) -> Result<Option<Paste>, Issue> {
    let mut lines = eft::lines(raw).map(|line| line.trim_matches(eft::is_pyfa_whitespace));
    let Some(first) = lines.next() else {
        return Ok(None);
    };
    let field = Pane::Bay.field();
    let invalid = || {
        Issue::new(
            "invalid_bay_text",
            field,
            "Paste one Pyfa drone mutation or a single copied stack with its matching [1] definition.",
            false,
        )
    };
    let (name, quantity) = if let Some(header) = first.strip_suffix(" [1]") {
        let (name, count) = header.rsplit_once(" x").ok_or_else(invalid)?;
        if count.is_empty()
            || !count.bytes().all(|c| c.is_ascii_digit())
            || lines.next() != Some("")
            || lines.next() != Some("")
            || lines.next().and_then(|s| s.strip_prefix("[1] ")) != Some(name)
        {
            return Err(invalid());
        }
        (name, count.parse::<u32>().map_err(|_| invalid())?)
    } else {
        (first, 1)
    };
    let Some(base_type_id) = catalog
        .type_id(eft::port_type_name(name))
        .filter(|t| BASES.contains(t))
    else {
        return Ok(None);
    };
    let line_no = if first.ends_with(" [1]") { 6 } else { 3 };
    let mutaplasmid_type_id = lines
        .next()
        .and_then(|item| catalog.type_id(eft::port_type_name(item)))
        .ok_or_else(|| {
            Issue::new(
                "invalid_bay_text",
                field,
                format!("Line {} must name a light drone mutaplasmid.", line_no - 1),
                false,
            )
        })?;
    let mut omissions = Vec::new();
    let values = mutated_module::parse_values(
        lines.next().unwrap_or_default(),
        line_no,
        field,
        &mut omissions,
        |name| rolls.names.get(name).copied(),
    )?;
    let attribute_values = values
        .into_iter()
        .map(|(id, (value, _))| (id, value))
        .collect();
    if lines.any(|line| !line.is_empty()) {
        return Err(invalid());
    }
    Ok(Some(Paste {
        edits: vec![FitEdit::StowBayStack {
            type_id: RESULT,
            quantity,
            mutation: Some(Mutation {
                base_type_id,
                mutaplasmid_type_id,
                attribute_values,
            }),
        }],
        omissions,
        source_lines: SourceLines::Mutation {
            attributes: line_no,
        },
    }))
}

pub(super) fn export(
    catalog: &BrowseIndex,
    rolls: &Rolls,
    revision: &Revision,
    selection: ExportDroneStack,
) -> Result<String, Issue> {
    let field = "format.mutated_drone.stack_index";
    if !matches!(revision.source, RevisionSource::Typed) || !drone_stacks::applies(&revision.fit) {
        return Err(unsupported(
            "revision",
            "Register a drone-only Dominix with a mutated stack.",
        ));
    }
    let DroneStack {
        mutation, quantity, ..
    } = drone_stacks::get(&revision.fit.drones, selection.stack_index, field.into())?;
    let roll = mutation
        .as_ref()
        .ok_or_else(|| unsupported(field, "Select a mutated drone stack."))?;
    let name = |id: TypeId| {
        catalog
            .item(id)
            .map(|item| item.name.as_ref())
            .ok_or_else(|| {
                unsupported(
                    field,
                    "The selected drone or mutaplasmid is missing from the catalog.",
                )
            })
    };
    let base = name(roll.base_type_id)?;
    let mutaplasmid = name(roll.mutaplasmid_type_id)?;
    let attributes = rolls
        .names
        .iter()
        .map(|(name, id)| {
            format!(
                "{name} {}",
                mutated_module::clipboard_value(roll.attribute_values[id])
            )
        })
        .collect::<Vec<_>>()
        .join(", ");
    if selection.include_quantity {
        Ok(format!(
            "{base} x{quantity} [1]\n\n\n[1] {base}\n  {mutaplasmid}\n  {attributes}"
        ))
    } else {
        Ok(format!("{base}\n{mutaplasmid}\n{attributes}"))
    }
}
