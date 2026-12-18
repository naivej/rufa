//! Numeric CSV used by Pyfa's Attribute Editor. Keep duplicate assignments in file order.

use std::{borrow::Cow, fmt::Write};

use super::Issue;

// Leave space in a 256 KiB stdio request for the envelope and escaped CRCRLF.
const MAX_BYTES: usize = 192 * 1024;
const MAX_RECORDS: usize = 4096;
const MAX_FIELD: usize = 131_072;

fn error(code: &'static str, line: usize, detail: &str) -> Issue {
    Issue::new(code, "edit.text", format!("Line {line} {detail}"), false)
}

// Numeric fields cannot contain a comma or an escaped quote. Only a pair
// of surrounding quotes can be removed before Python's int/float conversion.
fn number(field: &str) -> Option<Cow<'_, str>> {
    let raw = match field.strip_prefix('"') {
        Some(quoted) => quoted.strip_suffix('"')?,
        None => field,
    };
    let raw = raw.trim();
    if !raw.contains('_') {
        return Some(Cow::Borrowed(raw));
    }
    // Python allows numeric separators only between decimal digits.
    let bytes = raw.as_bytes();
    for (i, _) in raw.match_indices('_') {
        if i == 0 || !bytes[i - 1].is_ascii_digit() || !bytes.get(i + 1)?.is_ascii_digit() {
            return None;
        }
    }
    Some(Cow::Owned(raw.replace('_', "")))
}

fn id(field: &str) -> Option<u32> {
    let raw = number(field)?;
    // CPython limits the number of decimal digits even for leading zeroes.
    if raw.trim_start_matches('+').len() > 4300 {
        return None;
    }
    raw.parse().ok().filter(|&n| n > 0)
}

fn record(line: &str) -> Option<(u32, u32, f64)> {
    let (item, rest) = line.split_once(',')?;
    let (attribute, value) = rest.split_once(',')?;
    let value = number(value)?.parse::<f64>().ok()?;
    value
        .is_finite()
        .then_some((id(item)?, id(attribute)?, value))
}

pub(super) fn check_size(text: &str) -> Result<(), Issue> {
    if text.len() > MAX_BYTES {
        let prefix = &text.as_bytes()[..MAX_BYTES];
        let breaks = prefix
            .iter()
            .filter(|&&b| matches!(b, b'\r' | b'\n'))
            .count();
        let pairs = prefix.windows(2).filter(|pair| *pair == b"\r\n").count();
        return Err(error(
            "resource_limit",
            1 + breaks - pairs,
            "exceeds the 192 KiB CSV limit.",
        ));
    }
    Ok(())
}

pub(super) fn parse(text: &str) -> Result<Vec<(u32, u32, f64)>, Issue> {
    check_size(text)?;
    let mut rows = Vec::new();
    let mut line = 0;
    let mut previous_cr = false;
    for part in text.split_inclusive(['\r', '\n']) {
        let after_cr = std::mem::replace(&mut previous_cr, part.ends_with('\r'));
        if after_cr && part == "\n" {
            continue;
        }
        line += 1;
        let raw = part.trim_end_matches(['\r', '\n']);
        if raw.is_empty() {
            continue;
        }
        if rows.len() == MAX_RECORDS {
            return Err(error(
                "resource_limit",
                line,
                "exceeds the 4096-record CSV limit.",
            ));
        }
        if !raw.bytes().all(|b| matches!(b, b'\t' | b' '..=b'~')) {
            return Err(error(
                "invalid_override_csv",
                line,
                "requires printable ASCII or tabs.",
            ));
        }
        // Python's csv.reader checks the unquoted field before numeric conversion.
        if raw.len() > MAX_FIELD
            && raw.split(',').any(|field| {
                field
                    .strip_prefix('"')
                    .and_then(|s| s.strip_suffix('"'))
                    .unwrap_or(field)
                    .len()
                    > MAX_FIELD
            })
        {
            return Err(error(
                "invalid_override_csv",
                line,
                "exceeds the 131072-character limit for one CSV field.",
            ));
        }
        rows.push(record(raw).ok_or_else(|| {
            error(
                "invalid_override_csv",
                line,
                "requires positive item and attribute IDs and a finite value, separated by commas.",
            )
        })?);
    }
    Ok(rows)
}

fn python_float(value: f64) -> String {
    // serde_json supplies round-tripping, ties-to-even digits. Python switches
    // to scientific notation one decade earlier and pads single-digit exponents.
    let mut text = serde_json::to_string(&value).expect("finite override value");
    if let Some(digits) = text.trim_start_matches('-').strip_prefix("0.0000") {
        let sign = if value.is_sign_negative() { "-" } else { "" };
        let (first, rest) = digits.split_at(1);
        let point = if rest.is_empty() { "" } else { "." };
        return format!("{sign}{first}{point}{rest}e-05");
    }
    if let Some((_, exponent)) = text.split_once("e-")
        && exponent.len() == 1
    {
        text.insert(text.len() - 1, '0');
    }
    text
}

pub(super) fn encode(rows: impl IntoIterator<Item = (u32, u32, f64)>) -> String {
    let mut output = String::new();
    for (item, attribute, value) in rows {
        // csv.writer emits CRLF and Windows text mode translates LF a second time.
        let ending = if cfg!(windows) { "\r\r\n" } else { "\r\n" };
        write!(output, "{item},{attribute},{}{ending}", python_float(value)).unwrap();
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoted_fields_mixed_line_endings_and_repeated_assignments_keep_order() {
        let csv = "\r\n\"499\",\"50\",\"17.5\"\r\n499,30,6\n499,50,1.6e1\n\n439,50,0\r\r\n210,117,+9.05E1\n";
        assert_eq!(
            parse(csv).unwrap(),
            [
                (499, 50, 17.5),
                (499, 30, 6.0),
                (499, 50, 16.0),
                (439, 50, 0.0),
                (210, 117, 90.5)
            ]
        );
        assert_eq!(
            parse("+4_99, 050,\t-.2_5\r1,2,1.").unwrap(),
            [(499, 50, -0.25), (1, 2, 1.0)]
        );
        assert!(parse("\r\r\n\n").unwrap().is_empty());
    }

    #[test]
    fn invalid_fields_report_the_physical_line_without_returning_a_prefix() {
        for bad in [
            " ",
            "1,2",
            "1,2,3,4",
            "0,2,3",
            "1,-2,3",
            "4294967296,2,3",
            "1,2,",
            "1,2,NaN",
            "1,2,-inf",
            "1,2,1e309",
            "1,2,1__2",
            "1,2,3_",
            "1,2,\"3",
            "1,2,\"3,4\"",
            "1,2,\"3\n4\"",
            "1,2,３",
            "1,2,\x0b3",
            "1,2,3\x7f",
        ] {
            let issue = parse(&format!("1,2,3\r\n\r\r\n{bad}")).unwrap_err();
            assert_eq!(issue.code, "invalid_override_csv", "{bad}");
            assert_eq!(issue.field, "edit.text");
            assert!(issue.detail.starts_with("Line 4 "), "{bad}");
        }
    }

    #[test]
    fn platform_csv_matches_python_float_spelling_and_round_trips() {
        let values = [
            1.0,
            0.0,
            -0.0,
            1e20,
            1e16,
            1e15,
            1e-4,
            1e-5,
            -1.23e-5,
            1e-6,
            1e-10,
            f64::from_bits(1),
        ];
        let rows = values.map(|v| (499, 50, v));
        let text = encode(rows);
        let expected = concat!(
            "499,50,1.0\r\r\n499,50,0.0\r\r\n499,50,-0.0\r\r\n499,50,1e+20\r\r\n",
            "499,50,1e+16\r\r\n499,50,1000000000000000.0\r\r\n499,50,0.0001\r\r\n",
            "499,50,1e-05\r\r\n499,50,-1.23e-05\r\r\n499,50,1e-06\r\r\n",
            "499,50,1e-10\r\r\n499,50,5e-324\r\r\n"
        );
        #[cfg(unix)]
        let expected = expected.replace("\r\r\n", "\r\n");
        assert_eq!(text, expected);
        assert_eq!(parse(&text).unwrap(), rows);
    }

    #[test]
    fn csv_field_limit_counts_padding_but_excludes_quotes() {
        let value = " ".repeat(131_071) + "1";
        assert_eq!(parse(&format!("1,2,\"{value}\"")).unwrap(), [(1, 2, 1.0)]);
        let error = parse(&format!("1,2, {value}")).unwrap_err();
        assert_eq!(error.code, "invalid_override_csv");
        assert!(error.detail.contains("131072"));
    }

    #[test]
    fn byte_and_record_limits_allow_a_full_export_including_duplicate_keys() {
        // AttributeIndex uses u16 definition IDs for all exportable rows.
        let mut text = encode([(u32::MAX, u32::from(u16::MAX), f64::MIN); MAX_RECORDS]);
        assert_eq!(parse(&text).unwrap().len(), MAX_RECORDS);
        text.push_str("1,2,3");
        assert_eq!(parse(&text).unwrap_err().code, "resource_limit");
        let mut padded = "\n".repeat(MAX_BYTES);
        assert!(parse(&padded).unwrap().is_empty());
        padded.push('x');
        assert_eq!(parse(&padded).unwrap_err().code, "resource_limit");
    }
}
