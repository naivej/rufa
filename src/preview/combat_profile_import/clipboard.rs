use std::{borrow::Cow, sync::OnceLock};

use regex_syntax::hir::{Class, ClassUnicode, HirKind};

use super::{CombatImportValues, CombatProfileKind};
use crate::preview::eft::is_pyfa_whitespace;

pub(super) fn lines(text: &str) -> impl Iterator<Item = &str> {
    let mut previous_cr = false;
    text.split_inclusive(['\r', '\n']).filter_map(move |line| {
        let after_cr = std::mem::replace(&mut previous_cr, line.ends_with('\r'));
        if after_cr && line == "\n" {
            return None;
        }
        Some(line.trim_end_matches(['\r', '\n']))
    })
}

pub(super) fn record(
    kind: CombatProfileKind,
    line: &str,
) -> Option<(&str, impl Iterator<Item = &str>)> {
    let line = line.split('#').next()?;
    let (label, data) = line.rsplit_once('=')?;
    let accepted = match kind {
        CombatProfileKind::DamagePatterns => {
            label.trim_matches(is_pyfa_whitespace) == "DamageProfile"
        }
        CombatProfileKind::Targets => {
            matches!(
                label.trim_matches(is_pyfa_whitespace),
                "TargetProfile" | "TargetResists"
            )
        }
    };
    if !accepted {
        return None;
    }
    let mut data = data.split(',');
    let name = data.next()?.trim_matches(is_pyfa_whitespace);
    Some((name, data))
}

pub(super) struct Problem {
    pub code: &'static str,
    pub detail: &'static str,
    pub fatal: bool,
}

pub(super) fn parse<'a>(
    kind: CombatProfileKind,
    fields: impl Iterator<Item = &'a str>,
) -> Result<CombatImportValues, Problem> {
    match kind {
        CombatProfileKind::DamagePatterns => damage(fields),
        CombatProfileKind::Targets => target(fields),
    }
}

fn damage<'a>(fields: impl Iterator<Item = &'a str>) -> Result<CombatImportValues, Problem> {
    let malformed = || Problem {
        code: "invalid_damage_integer",
        detail: "DamageProfile requires four decimal integers after its name.",
        fatal: false,
    };
    let mut fields = fields.take(4);
    let mut weights = [0.0; 4];
    for weight in &mut weights {
        let raw = fields.next().ok_or_else(malformed)?;
        // CPython's numeric conversion excludes ASCII information separators.
        let raw = raw.trim_matches(char::is_whitespace);
        let number = normalize_number(raw).ok_or_else(malformed)?;
        let digits = number.strip_prefix(['+', '-']).unwrap_or(&number);
        // The pinned Python 3.14 release defaults to 4300 decimal digits for int().
        if digits.is_empty() || digits.len() > 4300 || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return Err(malformed());
        }
        *weight = number.parse::<f64>().map_err(|_| malformed())?;
    }
    if weights.iter().any(|weight| weight.is_infinite()) {
        return Err(Problem {
            code: "damage_integer_overflow",
            detail: "A damage integer exceeds the range Pyfa can save as a SQLite float. Later lines were skipped.",
            fatal: true,
        });
    }
    Ok(CombatImportValues::Damage(weights))
}

fn target<'a>(fields: impl Iterator<Item = &'a str>) -> Result<CombatImportValues, Problem> {
    let mut fields = fields.take(7);
    let mut resistances = [0.0; 4];
    let mut count = 0;
    for (resistance, field) in resistances.iter_mut().zip(fields.by_ref().take(4)) {
        let mut percent = target_number(field)?;
        if percent.is_infinite() {
            percent = 0.0;
        }
        if (0.0..=100.0).contains(&percent) {
            *resistance = percent / 100.0;
            count += 1;
        }
    }
    let mut geometry = [None; 3];
    if let (Some(speed), Some(signature), Some(radius)) =
        (fields.next(), fields.next(), fields.next())
    {
        for (index, (value, field)) in geometry
            .iter_mut()
            .zip([speed, signature, radius])
            .enumerate()
        {
            let number = target_number(field)?;
            // SQLite binds NaN as NULL. Pyfa replaces infinities on speed and
            // radius, while signature retains the exact supplied infinity.
            *value = if index != 1 && number.is_infinite() {
                Some(0.0)
            } else {
                (!number.is_nan()).then_some(number)
            };
        }
        count += 3;
    }
    // Pyfa admits either four or seven assigned fields. Fields omitted by
    // range checks keep the constructor defaults when geometry supplies three.
    if !matches!(count, 4 | 7) {
        return Err(Problem {
            code: "invalid_target_fields",
            detail: "The target did not have four or seven accepted fields. Resistance percentages outside 0 through 100 were skipped.",
            fatal: false,
        });
    }
    let [speed, signature, radius] = geometry;
    Ok(CombatImportValues::Target {
        resistances,
        speed,
        signature,
        radius,
    })
}

fn target_number(field: &str) -> Result<f64, Problem> {
    let field = field.trim_matches(is_pyfa_whitespace);
    if field.is_empty() {
        return Ok(0.0);
    }
    normalize_number(field)
        .and_then(|number| number.parse::<f64>().ok())
        .ok_or(Problem {
            code: "invalid_target_number",
            detail: "Pyfa stops importing on an unreadable target number. Later lines were skipped.",
            fatal: true,
        })
}

// Normalize Python's Unicode decimal digits and numeric separators for Rust's
// ASCII parser. Both the pinned Python and regex-syntax use Unicode 16.
fn normalize_number(raw: &str) -> Option<Cow<'_, str>> {
    if raw.is_ascii() && !raw.contains('_') {
        return Some(Cow::Borrowed(raw));
    }
    let mut normalized = String::with_capacity(raw.len());
    let mut chars = raw
        .chars()
        .map(|character| {
            character
                .is_ascii()
                .then_some(character)
                .or_else(|| decimal_digit(character))
        })
        .peekable();
    let mut previous_digit = false;
    while let Some(character) = chars.next() {
        let character = character?;
        if character == '_' {
            if !previous_digit
                || !chars
                    .peek()
                    .is_some_and(|next| next.is_some_and(|c| c.is_ascii_digit()))
            {
                return None;
            }
            previous_digit = false;
        } else {
            normalized.push(character);
            previous_digit = character.is_ascii_digit();
        }
    }
    Some(Cow::Owned(normalized))
}

fn decimal_digit(character: char) -> Option<char> {
    static DIGITS: OnceLock<ClassUnicode> = OnceLock::new();
    let digits = DIGITS.get_or_init(|| {
        let class = regex_syntax::parse(r"\p{Nd}").expect("valid Unicode decimal digit class");
        let HirKind::Class(Class::Unicode(digits)) = class.into_kind() else {
            unreachable!("decimal digit class is Unicode");
        };
        digits
    });
    let ranges = digits.ranges();
    let range = ranges.get(ranges.partition_point(|range| range.end() < character))?;
    (character >= range.start()).then(|| {
        let digit = (u32::from(character) - u32::from(range.start())) % 10;
        char::from(b'0' + digit as u8)
    })
}
