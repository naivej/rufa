//! Pyfa cargo additions applied through the ordinary typed cargo edit path.
use super::{
    EftCatalog, FitEdit, ImportFormat, Issue, MAX_EDITS, MAX_EFT_BYTES, MAX_EFT_LINES, eft,
};
use crate::TypeId;

const TEXT: &str = "edits.cargo_text";

pub(super) struct Paste {
    pub edits: Vec<FitEdit>,
    pub omissions: Vec<Issue>,
    pub source_lines: Vec<usize>,
}

fn decimal_digits(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| eft::decimal_value(c).is_some())
}

// Port tries a dynamic item link before it considers a list of cargo additions.
fn has_dynamic_item_link(raw: &str) -> bool {
    raw.match_indices("<url=showinfo:").any(|(start, prefix)| {
        let rest = &raw[start + prefix.len()..];
        let Some((type_id, tail)) = rest.split_once("//") else {
            return false;
        };
        let Some((item_id, body)) = tail.split_once('>') else {
            return false;
        };
        decimal_digits(type_id)
            && decimal_digits(item_id)
            && body
                .split('\n')
                .next()
                .and_then(|line| line.rsplit_once("</url>"))
                .is_some_and(|(name, _)| !name.is_empty())
    })
}

pub(super) fn parse(catalog: &EftCatalog, raw: &str) -> Result<Paste, Issue> {
    if raw.len() > MAX_EFT_BYTES || eft::lines(raw).take(MAX_EFT_LINES + 1).count() > MAX_EFT_LINES
    {
        return Err(Issue::new(
            "resource_limit",
            TEXT,
            format!("Use up to {MAX_EFT_BYTES} UTF-8 bytes and {MAX_EFT_LINES} lines."),
            false,
        ));
    }
    if eft::first_content_line(raw)
        .and_then(ImportFormat::signature)
        .is_some()
    {
        return Err(Issue::new(
            "invalid_cargo_text",
            TEXT,
            "Use operation import for fitting text.",
            false,
        ));
    }
    if has_dynamic_item_link(raw) {
        return Err(Issue::new(
            "unsupported_cargo",
            TEXT,
            "Linked dynamic items are outside the supported cargo scope.",
            false,
        ));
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
                    "invalid_cargo_text",
                    TEXT,
                    format!("Line {number} must end with x followed by a decimal quantity."),
                    false,
                )
            })?;
        // A literal space introduces an amount. Otherwise Pyfa looks up the entire name.
        let name = prefix
            .strip_suffix(' ')
            .filter(|name| !name.is_empty())
            .unwrap_or(line);
        let type_id = catalog.type_id(eft::port_type_name(name));
        let Some(type_id) = type_id.filter(|_| !name.contains([',', '/', '[', ']'])) else {
            omissions.push(Issue::new(
                "omitted_cargo_line",
                TEXT,
                format!("Line {number} was omitted because Pyfa could not resolve its item."),
                false,
            ));
            continue;
        };
        let overflow = || {
            Issue::new(
                "invalid_quantity",
                TEXT,
                format!("Line {number} exceeds the supported cargo stack quantity."),
                false,
            )
        };
        let quantity = if name == line {
            1
        } else {
            digits
                .chars()
                .try_fold(0u32, |total, c| {
                    total.checked_mul(10)?.checked_add(eft::decimal_value(c)?)
                })
                .ok_or_else(overflow)?
        };
        if let Some((_, amount)) = stacks.iter_mut().find(|(id, _)| *id == type_id) {
            *amount = amount.checked_add(quantity).ok_or_else(overflow)?;
        } else {
            if stacks.len() == MAX_EDITS {
                return Err(Issue::new(
                    "resource_limit",
                    TEXT,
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
            "invalid_cargo_text",
            TEXT,
            "No cargo items were recognized.",
            false,
        ));
    }
    let edits = stacks
        .into_iter()
        .map(|(type_id, quantity)| FitEdit::AddCargo { type_id, quantity })
        .collect();
    Ok(Paste {
        edits,
        omissions,
        source_lines,
    })
}

/// Point a typed-edit rejection at the corresponding line in the caller's paste.
pub(super) fn locate(mut issue: Issue, lines: &[usize]) -> Issue {
    if let Some(number) = issue
        .field
        .strip_prefix("edits[")
        .and_then(|rest| rest.split_once(']'))
        .and_then(|(index, _)| index.parse::<usize>().ok())
        .and_then(|index| lines.get(index))
    {
        issue.field = TEXT.into();
        issue.detail = format!("Line {number}. {}", issue.detail);
    }
    issue
}
