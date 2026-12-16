//! Pyfa clipboard additions applied through the ordinary revision edit path.
use super::{
    EftCatalog, FitEdit, ImportFormat, Issue, MAX_EDITS, MAX_EFT_BYTES, MAX_EFT_LINES, eft,
};
use crate::TypeId;

#[derive(Clone, Copy)]
pub(super) enum Pane {
    Cargo,
    Bay,
}

impl Pane {
    pub(super) fn field(self) -> &'static str {
        match self {
            Self::Cargo => "edits.cargo_text",
            Self::Bay => "edits.bay_text",
        }
    }
}

pub(super) struct Paste {
    pub edits: Vec<FitEdit>,
    pub omissions: Vec<Issue>,
    pub source_lines: SourceLines,
}

fn decimal_digits(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| eft::decimal_value(c).is_some())
}

// Port tries a dynamic item link before it considers a list of cargo additions.
pub(super) fn dynamic_item_link(raw: &str) -> Option<(&str, &str)> {
    raw.match_indices("<url=showinfo:")
        .find_map(|(start, prefix)| {
            let rest = &raw[start + prefix.len()..];
            let (type_id, tail) = rest.split_once("//")?;
            let (item_id, body) = tail.split_once('>')?;
            (decimal_digits(type_id)
                && decimal_digits(item_id)
                && body
                    .split('\n')
                    .next()
                    .and_then(|line| line.rsplit_once("</url>"))
                    .is_some_and(|(name, _)| !name.is_empty()))
            .then_some((type_id, item_id))
        })
}

pub(super) fn parse(
    catalog: &EftCatalog,
    rolls: &crate::refine_drones::mutation::Rolls,
    raw: &str,
    pane: Pane,
) -> Result<Paste, Issue> {
    let field = pane.field();
    let (name, invalid, unsupported, omitted, line_limit) = match pane {
        Pane::Cargo => (
            "cargo",
            "invalid_cargo_text",
            "unsupported_cargo",
            "omitted_cargo_line",
            MAX_EFT_LINES,
        ),
        Pane::Bay => (
            "bay",
            "invalid_bay_text",
            "unsupported_bay",
            "omitted_bay_line",
            super::drone_stacks::MAX_STACKS,
        ),
    };
    if raw.len() > MAX_EFT_BYTES || eft::lines(raw).take(line_limit + 1).count() > line_limit {
        return Err(Issue::new(
            "resource_limit",
            field,
            format!("Use up to {MAX_EFT_BYTES} UTF-8 bytes and {line_limit} lines."),
            false,
        ));
    }
    if eft::first_content_line(raw)
        .and_then(ImportFormat::signature)
        .is_some()
    {
        return Err(Issue::new(
            invalid,
            field,
            "Use operation import for fitting text.",
            false,
        ));
    }
    if dynamic_item_link(raw).is_some() {
        return Err(Issue::new(
            unsupported,
            field,
            format!(
                "Linked items are outside the supported {name} scope. Use edits.dynamic_item for a linked Light Mutated Drone or Abyssal Warp Scrambler."
            ),
            false,
        ));
    }
    if matches!(pane, Pane::Bay)
        && let Some(paste) = super::mutated_drone::parse(catalog, rolls, raw)?
    {
        return Ok(paste);
    }
    let mut stacks: Vec<(TypeId, u32)> = Vec::new();
    let mut source_lines = Vec::new();
    let mut omissions = Vec::new();
    for (index, line) in eft::lines(raw).enumerate() {
        let line = line.trim_matches(eft::is_pyfa_whitespace);
        if line.is_empty() {
            continue;
        }
        let number = index + 1;
        let (prefix, digits) = line
            .rsplit_once('x')
            .filter(|(_, digits)| decimal_digits(digits))
            .ok_or_else(|| {
                Issue::new(
                    invalid,
                    field,
                    format!("Line {number} must end with x followed by a decimal quantity."),
                    false,
                )
            })?;
        // A literal space introduces an amount. Otherwise Pyfa looks up the entire name.
        let item_name = prefix
            .strip_suffix(' ')
            .filter(|name| !name.is_empty())
            .unwrap_or(line);
        let type_id = catalog.type_id(eft::port_type_name(item_name));
        let Some(type_id) = type_id.filter(|_| !item_name.contains([',', '/', '[', ']'])) else {
            omissions.push(Issue::new(
                omitted,
                field,
                format!("Line {number} was omitted because Pyfa could not resolve its item."),
                false,
            ));
            continue;
        };
        let overflow = || {
            Issue::new(
                "invalid_quantity",
                field,
                format!("Line {number} exceeds the supported {name} stack quantity."),
                false,
            )
        };
        let quantity = if item_name == line {
            1
        } else {
            digits
                .chars()
                .try_fold(0u32, |total, c| {
                    total.checked_mul(10)?.checked_add(eft::decimal_value(c)?)
                })
                .ok_or_else(overflow)?
        };
        if matches!(pane, Pane::Cargo)
            && let Some((_, amount)) = stacks.iter_mut().find(|(id, _)| *id == type_id)
        {
            *amount = amount.checked_add(quantity).ok_or_else(overflow)?;
        } else {
            if matches!(pane, Pane::Cargo) && stacks.len() == MAX_EDITS {
                return Err(Issue::new(
                    "resource_limit",
                    field,
                    format!("A cargo edit supports up to {MAX_EDITS} distinct items."),
                    false,
                ));
            }
            stacks.push((type_id, quantity));
            source_lines.push(number);
        }
    }
    if stacks.is_empty() {
        return Err(Issue::new(
            invalid,
            field,
            format!("No {name} items were recognized."),
            false,
        ));
    }
    let edits = stacks
        .into_iter()
        .map(|(type_id, quantity)| match pane {
            Pane::Cargo => FitEdit::AddCargo { type_id, quantity },
            Pane::Bay => FitEdit::StowBayStack {
                type_id,
                mutation: None,
                quantity,
            },
        })
        .collect();
    Ok(Paste {
        edits,
        omissions,
        source_lines: SourceLines::Items(source_lines),
    })
}

pub(super) enum SourceLines {
    Items(Vec<usize>),
    Mutation { attributes: usize },
}

impl SourceLines {
    /// Point typed edit issues back to the item, quantity header or roll that caused them.
    pub(super) fn locate(&self, issue: &mut Issue, pane: Pane) {
        let Some((index, field)) = issue
            .field
            .strip_prefix("edits[")
            .and_then(|s| s.split_once(']'))
        else {
            return;
        };
        let number = match self {
            Self::Items(lines) => {
                let Some(&line) = index.parse::<usize>().ok().and_then(|i| lines.get(i)) else {
                    return;
                };
                line
            }
            Self::Mutation { attributes } => match field {
                ".mutation.mutaplasmid_type_id" => attributes - 1,
                field if field.starts_with(".mutation.attribute_values.") => *attributes,
                _ => 1,
            },
        };
        issue.field = pane.field().into();
        issue.detail = format!("Line {number}. {}", issue.detail);
    }
}
