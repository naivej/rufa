//! Decode a single EVEMon sheet using the same skill selection as CharacterImportThread.
use std::collections::{BTreeMap, btree_map::Entry};

use roxmltree::{Document, Node, ParsingOptions};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use super::super::xml::invalid_reference;
use super::{Issue, SkillIndex, TypeId, check_inspection_cancelled};

const MAX_BYTES: usize = 192 * 1024;
const MAX_SKILLS: usize = 1024;
const MAX_NODES: u32 = 8192;
const MAX_DEPTH: usize = 64;
const MAX_ATTRIBUTES: usize = 128;

pub(super) struct Sheet {
    pub(super) name: String,
    pub(super) levels: BTreeMap<TypeId, Option<u8>>,
    pub(super) summary: ImportSummary,
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub struct ImportSummary {
    pub security_status: f64,
    /// Number of distinct imported skills, including learned zero.
    pub accepted_skills: usize,
    /// Explicit learned zeros omitted by the effective pilot view, in type ID order.
    pub learned_zero_type_ids: Vec<TypeId>,
    pub skipped: Vec<SkippedSkill>,
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub struct SkippedSkill {
    /// Zero-based position among all skill elements in document order.
    pub index: usize,
    pub type_id: i64,
    pub level: i64,
    pub reason: SkipReason,
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SkipReason {
    UnknownSkill,
    InvalidLevel,
    /// Pyfa keeps the first occurrence of the highest valid level.
    DuplicateSkill,
}

fn invalid(detail: impl Into<String>) -> Issue {
    Issue::new("invalid_xml", "edit.xml", detail, false)
}

fn limit(detail: &str) -> Issue {
    Issue::new("resource_limit", "edit.xml", detail, false)
}

// Reject invalid code points before roxmltree substitutes a replacement character.
fn check_references(text: &str) -> Result<(), Issue> {
    if text.split("&#").skip(1).any(invalid_reference) {
        return Err(invalid("Invalid numeric XML character reference."));
    }
    Ok(())
}

// roxmltree 0.21 descends recursively before returning a Document, and compares
// attributes pairwise within each tag. Bound both costs before parsing.
fn check_structure(mut xml: &str, cancellation: &CancellationToken) -> Result<(), Issue> {
    let mut depth = 0usize;
    while let Some((text, tag)) = xml.split_once('<') {
        check_inspection_cancelled(Some(cancellation))?;
        check_references(text)?;
        let terminator = if tag.starts_with("!--") {
            Some("-->")
        } else if tag.starts_with("![CDATA[") {
            Some("]]>")
        } else if tag.starts_with('?') {
            Some("?>")
        } else {
            None
        };
        if let Some(end) = terminator {
            xml = tag
                .split_once(end)
                .ok_or_else(|| invalid("Incomplete XML markup."))?
                .1;
            continue;
        }
        if tag.starts_with('!') {
            return Err(invalid(
                "Use EVEMon XML without DTDs or entity declarations.",
            ));
        }
        let mut quote = None;
        let mut attributes = 0;
        let end = tag
            .bytes()
            .position(|byte| {
                if quote == Some(byte) {
                    quote = None;
                } else if quote.is_none() {
                    match byte {
                        b'\'' | b'"' => quote = Some(byte),
                        b'=' => attributes += 1,
                        b'>' => return true,
                        _ => {}
                    }
                }
                false
            })
            .ok_or_else(|| invalid("Incomplete XML tag."))?;
        if attributes > MAX_ATTRIBUTES {
            return Err(limit("Use at most 128 attributes per XML element."));
        }
        check_references(&tag[..end])?;
        if tag.starts_with('/') {
            depth = depth.saturating_sub(1);
        } else {
            if depth >= MAX_DEPTH {
                return Err(limit("Use at most 64 nested XML elements."));
            }
            if !tag[..end].ends_with('/') {
                depth += 1;
            }
        }
        xml = &tag[end + 1..];
    }
    Ok(())
}

// minidom matches qualified tag names, including any prefix. A default
// namespace or namespace declarations on the root do not change the name.
fn tag<'input>(node: Node<'_, 'input>) -> &'input str {
    let raw = &node.document().input_text()[node.range()];
    raw[1..]
        .split([' ', '\t', '\r', '\n', '/', '>'])
        .next()
        .unwrap()
}

fn field(document: &Document<'_>, name: &str) -> Result<String, Issue> {
    let missing = || invalid(format!("Supply a {name} element containing text."));
    let child = document
        .descendants()
        .find(|node| node.is_element() && tag(*node) == name)
        .and_then(|node| node.first_child())
        .filter(Node::is_text)
        .ok_or_else(missing)?;
    // minidom reads firstChild only. roxmltree joins adjacent CDATA and text,
    // but keeps the source range of the first segment.
    let raw = document.input_text();
    let range = child.range();
    if !raw[range.start..].starts_with("<![CDATA[") && !raw[range.end..].starts_with("<![CDATA[") {
        return child.text().map(str::to_owned).ok_or_else(missing);
    }
    let mut rest = &raw[range.start..];
    let mut scalar = String::new();
    // Empty CDATA does not start a new text node in minidom.
    while let Some((text, markup)) = rest.split_once('<') {
        scalar.push_str(text);
        if let Some(next) = markup.strip_prefix("![CDATA[]]>") {
            rest = next;
            continue;
        }
        if scalar.is_empty()
            && let Some(data) = markup.strip_prefix("![CDATA[")
        {
            let (value, _) = data.split_once("]]>").ok_or_else(missing)?;
            return Ok(value.replace("\r\n", "\n").replace('\r', "\n"));
        }
        break;
    }
    // Decode character references in the first ordinary text segment only.
    let fragment = format!("<v>{scalar}</v>");
    Document::parse(&fragment)
        .map_err(|_| missing())?
        .root_element()
        .text()
        .map(str::to_owned)
        .ok_or_else(missing)
}

pub(super) fn parse(
    xml: &str,
    skills: &SkillIndex,
    cancellation: &CancellationToken,
) -> Result<Sheet, Issue> {
    parse_with(xml, |id| skills.contains(id), cancellation)
}

fn parse_with(
    xml: &str,
    is_skill: impl Fn(TypeId) -> bool,
    cancellation: &CancellationToken,
) -> Result<Sheet, Issue> {
    check_inspection_cancelled(Some(cancellation))?;
    if xml.len() > MAX_BYTES {
        return Err(limit("Use at most 192 KiB of UTF-8 EVEMon XML."));
    }
    check_structure(xml, cancellation)?;
    let document = Document::parse_with_options(
        xml,
        ParsingOptions {
            nodes_limit: MAX_NODES,
            ..ParsingOptions::default()
        },
    )
    .map_err(|error| match error {
        roxmltree::Error::NodesLimitReached => limit("Use at most 8192 XML nodes."),
        _ => invalid(format!("Malformed EVEMon XML at {}.", error.pos())),
    })?;
    check_inspection_cancelled(Some(cancellation))?;
    // The parser consumes a leading declaration. A remaining XML processing
    // instruction would be a misplaced or repeated declaration.
    if document.descendants().any(|node| {
        node.pi()
            .is_some_and(|pi| pi.target.eq_ignore_ascii_case("xml"))
    }) {
        return Err(invalid(
            "Place the XML declaration only at the beginning of the sheet.",
        ));
    }
    if !matches!(
        tag(document.root_element()),
        "SerializableCCPCharacter" | "SerializableUriCharacter"
    ) {
        return Err(invalid(
            "Use a SerializableCCPCharacter or SerializableUriCharacter sheet.",
        ));
    }
    let name = field(&document, "name")?;
    let security_status = field(&document, "securityStatus")?
        .trim()
        .parse::<f64>()
        .map_err(|_| invalid("Supply a numeric securityStatus."))?;
    if !(-10.0..=5.0).contains(&security_status) {
        return Err(Issue::new(
            "invalid_security_status",
            "edit.xml",
            "Use a finite securityStatus from -10 through 5.",
            false,
        ));
    }
    let mut accepted = BTreeMap::new();
    let mut skipped = Vec::new();
    let skills = document
        .descendants()
        .filter(|node| node.is_element() && tag(*node) == "skill");
    for (index, node) in skills.enumerate() {
        check_inspection_cancelled(Some(cancellation))?;
        if index == MAX_SKILLS {
            return Err(limit(
                "Use at most 1024 skill elements, including skipped skills.",
            ));
        }
        let integer = |key: &str| {
            node.attribute(key)
                .and_then(|value| value.trim().parse::<i64>().ok())
                .ok_or_else(|| invalid(format!("Skill {index} needs an integer {key} attribute.")))
        };
        let type_id = integer("typeID")?;
        let level = integer("level")?;
        let (index, level, reason) = match TypeId::try_from(type_id).ok().filter(|id| is_skill(*id))
        {
            None => (index, level, SkipReason::UnknownSkill),
            Some(_) if !(0..=5).contains(&level) => (index, level, SkipReason::InvalidLevel),
            Some(id) => {
                // Character.addSkill replaces the previous row only on a strict increase.
                let (index, level) = match accepted.entry(id) {
                    Entry::Vacant(entry) => {
                        entry.insert((index, level));
                        continue;
                    }
                    Entry::Occupied(mut entry) if level > entry.get().1 => {
                        entry.insert((index, level))
                    }
                    Entry::Occupied(_) => (index, level),
                };
                (index, level, SkipReason::DuplicateSkill)
            }
        };
        skipped.push(SkippedSkill {
            index,
            type_id,
            level,
            reason,
        });
    }
    skipped.sort_unstable_by_key(|row| row.index);
    let summary = ImportSummary {
        security_status,
        accepted_skills: accepted.len(),
        learned_zero_type_ids: accepted
            .iter()
            .filter_map(|(&id, &(_, level))| (level == 0).then_some(id))
            .collect(),
        skipped,
    };
    let levels = accepted
        .into_iter()
        .map(|(id, (_, level))| (id, Some(level as u8)))
        .collect();
    Ok(Sheet {
        name: format!("{name} (EVEMon)"),
        levels,
        summary,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(xml: &str) -> Result<Sheet, Issue> {
        parse_with(
            xml,
            |id| matches!(id, 3319 | 3321 | 3416),
            &CancellationToken::new(),
        )
    }

    fn sheet(content: &str) -> String {
        format!(
            "<SerializableCCPCharacter><name>A</name><securityStatus>0</securityStatus>{content}</SerializableCCPCharacter>"
        )
    }

    fn refused(xml: &str, code: &str) {
        let issue = read(xml).err().expect("expected a refused sheet");
        assert_eq!((issue.code, issue.field.as_str()), (code, "edit.xml"));
        assert!(!issue.detail.contains("PRIVATE"));
    }

    #[test]
    fn uri_sheet_keeps_first_highest_level_and_learned_zeros() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
            <SerializableUriCharacter xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">
                <!-- <skill typeID="3319" level="5"/> -->
                <name><![CDATA[Pilot <A>]]></name>
                <securityStatus> -1.125 </securityStatus>
                <skills label="A > B">
                    <skill typeID="3319" level="1"/>
                    <skill typeID="399" level="3"/>
                    <skill typeID="3319" level="4"/>
                    <skill typeID="3319" level="2"/>
                    <skill typeID="3319" level="4"/>
                    <skill typeID="3319" level="6"/>
                    <skill typeID="3416" level="0"/>
                    <skill typeID="3321" level="0"/>
                </skills>
            </SerializableUriCharacter>"#;
        let parsed = read(xml).unwrap();
        assert_eq!(parsed.name, "Pilot <A> (EVEMon)");
        assert_eq!(
            parsed.levels,
            BTreeMap::from([(3319, Some(4)), (3321, Some(0)), (3416, Some(0))])
        );
        let summary = serde_json::to_value(parsed.summary).unwrap();
        assert_eq!(
            summary,
            serde_json::json!({
                "security_status": -1.125, "accepted_skills": 3, "learned_zero_type_ids": [3321,3416],
                "skipped": [
                    {"index":0,"type_id":3319,"level":1,"reason":"duplicate_skill"},
                    {"index":1,"type_id":399,"level":3,"reason":"unknown_skill"},
                    {"index":3,"type_id":3319,"level":2,"reason":"duplicate_skill"},
                    {"index":4,"type_id":3319,"level":4,"reason":"duplicate_skill"},
                    {"index":5,"type_id":3319,"level":6,"reason":"invalid_level"}
                ]
            })
        );
    }

    #[test]
    fn ccp_empty_sheet_and_security_endpoints() {
        let xml = sheet("").replace("<name>A", "<name>A &amp; B");
        for value in ["-10", "0", "+5.0"] {
            let parsed = read(&xml.replace(">0<", &format!(">{value}<"))).unwrap();
            assert_eq!(parsed.name, "A & B (EVEMon)");
            assert!(parsed.levels.is_empty());
            assert_eq!(
                parsed.summary.security_status,
                value.parse::<f64>().unwrap()
            );
        }
        for value in ["-10.01", "5.01", "NaN", "inf", "1e999"] {
            refused(
                &xml.replace(">0<", &format!(">{value}<")),
                "invalid_security_status",
            );
        }
    }

    #[test]
    fn references_and_declarations_respect_xml_context() {
        let xml = sheet("<!-- &#x110000; --><![CDATA[&#x110000;]]>")
            .replace("<name>A", "<name>&#x41;&#66;");
        let valid = format!(r#"<?xml version="1.0"?>{xml}"#);
        assert_eq!(read(&valid).unwrap().name, "AB (EVEMon)");
        refused(&valid.replace("&#x41;", "&#x110000;"), "invalid_xml");
        refused(&sheet("<a value='&#55296;'/>"), "invalid_xml");
        refused(&sheet("<?xml version='1.0'?>"), "invalid_xml");
        refused(&format!("<?xml version='1.0'?>{valid}"), "invalid_xml");
    }

    #[test]
    fn malformed_and_external_input_does_not_escape_into_diagnostics() {
        for invalid in [
            "<PRIVATE/>".to_string(),
            sheet("").replace("<name>A</name>", ""),
            sheet("").replace(">0<", "><"),
            sheet("").replace(">0<", ">PRIVATE<"),
            sheet("<skill typeID='3319'/>"),
            sheet("<skill level='1'/>"),
            sheet("<skill typeID='3319' level='PRIVATE'/>"),
            sheet("<PRIVATE></bad>"),
            format!(
                "<!DOCTYPE SerializableCCPCharacter SYSTEM 'file:///PRIVATE'>{}",
                sheet("")
            ),
        ] {
            refused(&invalid, "invalid_xml");
        }
    }

    #[test]
    fn limits_cover_utf8_bytes_skipped_rows_depth_nodes_and_attributes() {
        let exact = sheet(&"é".repeat((MAX_BYTES - sheet("").len()) / 2));
        let exact = format!("{exact}{}", " ".repeat(MAX_BYTES - exact.len()));
        assert!(read(&exact).is_ok());
        refused(&(exact + " "), "resource_limit");
        let skill = "<skill typeID='399' level='1'/>";
        assert_eq!(
            read(&sheet(&skill.repeat(MAX_SKILLS)))
                .unwrap()
                .summary
                .skipped
                .len(),
            MAX_SKILLS
        );
        refused(&sheet(&skill.repeat(MAX_SKILLS + 1)), "resource_limit");
        let nested = |n| sheet(&format!("{}{}", "<a>".repeat(n), "</a>".repeat(n)));
        assert!(read(&nested(MAX_DEPTH - 1)).is_ok());
        refused(&nested(8000), "resource_limit");
        refused(&sheet(&"<a/>".repeat(MAX_NODES as usize)), "resource_limit");
        let attributes = (0..=MAX_ATTRIBUTES)
            .map(|i| format!(" a{i}='x'"))
            .collect::<String>();
        refused(&sheet(&format!("<a{attributes}/>")), "resource_limit");
    }

    #[test]
    fn evemon_reads_the_first_nonempty_dom_text_node() {
        let mixed = sheet("").replace(">A<", ">A &amp; B<![CDATA[C]]><");
        for (text, expected) in [
            ("4<![CDATA[.25]]>", 4.0),
            ("<![CDATA[4]]>.25", 4.0),
            ("4<![CDATA[]]>.25", 4.25),
            ("<![CDATA[]]>4", 4.0),
        ] {
            let parsed = read(&mixed.replace(">0<", &format!(">{text}<"))).unwrap();
            assert_eq!(parsed.name, "A & B (EVEMon)");
            assert_eq!(parsed.summary.security_status, expected);
        }
    }

    #[test]
    fn cancelled_import_stops_before_parsing() {
        let token = CancellationToken::new();
        token.cancel();
        let issue = parse_with("not XML", |_| true, &token).err().unwrap();
        assert_eq!(issue.code, "cancelled");
    }
}
