use std::{collections::BTreeMap, sync::Arc};

use rusqlite::Connection;

use crate::{CatalogError, Mutation, Slot, TypeId, refine_data, refine_scrambler};

use super::{
    Change, EftCatalog, FitEdit, ImportFormat, Issue, MAX_EFT_BYTES, MAX_EFT_LINES, ModuleMutation,
    Revision, RevisionSource, addition_paste, catalog_browse::BrowseIndex, eft, fleet,
    model::ExportModuleSlot, module_position,
};

pub(super) const PASTE_FIELD: &str = "edits.fitted_module_text";
const MAX_ATTRIBUTE_PAIRS: usize = 16;

pub(super) struct ScramblerClipboard {
    base_name: Arc<str>,
    mutaplasmid_name: Arc<str>,
    mutaplasmid_ids: Vec<TypeId>,
    attributes: Vec<MutationAttribute>,
}

pub(super) struct Paste {
    pub mutation: Mutation,
    pub omissions: Vec<Issue>,
}

struct MutationAttribute {
    id: u32,
    name: String,
    base_value: f64,
}

impl ScramblerClipboard {
    pub(super) fn load(db: &Connection, catalog: &BrowseIndex) -> Result<Self, CatalogError> {
        let name = |id: TypeId| {
            catalog
                .item(id)
                .map(|item| Arc::clone(&item.name))
                .ok_or(CatalogError::Missing(id))
        };
        let mut query = db.prepare(
            "SELECT a.attributeID, a.attributeName, b.value FROM mutaplasmidAttributes m
             JOIN dgmattribs a USING(attributeID)
             LEFT JOIN dgmtypeattribs b ON b.typeID = ?1 AND b.attributeID = a.attributeID
             WHERE m.typeID = ?2 ORDER BY a.attributeName",
        )?;
        let attributes = query
            .query_map(
                (refine_scrambler::BASE, refine_scrambler::MUTAPLASMID),
                |row| {
                    Ok(MutationAttribute {
                        id: row.get(0)?,
                        name: row.get(1)?,
                        base_value: row.get(2)?,
                    })
                },
            )?
            .collect::<Result<_, _>>()?;
        let mut mutaplasmids = db.prepare("SELECT typeID FROM mutaplasmids ORDER BY typeID")?;
        let mutaplasmid_ids = mutaplasmids
            .query_map([], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        Ok(Self {
            base_name: name(refine_scrambler::BASE)?,
            mutaplasmid_name: name(refine_scrambler::MUTAPLASMID)?,
            mutaplasmid_ids,
            attributes,
        })
    }

    pub(super) fn attribute_base(&self, id: u32) -> Option<f64> {
        self.attributes
            .iter()
            .find(|attr| attr.id == id)
            .map(|attr| attr.base_value)
    }

    pub(super) fn parse(&self, catalog: &EftCatalog, raw: &str) -> Result<Paste, Issue> {
        if raw.len() > MAX_EFT_BYTES
            || eft::lines(raw).take(MAX_EFT_LINES + 1).count() > MAX_EFT_LINES
        {
            return Err(paste_issue(
                "resource_limit",
                format!("Use up to {MAX_EFT_BYTES} UTF-8 bytes and {MAX_EFT_LINES} lines."),
            ));
        }
        if eft::first_content_line(raw)
            .and_then(ImportFormat::signature)
            .is_some()
        {
            return Err(paste_issue(
                "invalid_fitted_module_text",
                "Use operation import for fitting text.",
            ));
        }
        if addition_paste::dynamic_item_link(raw).is_some() {
            return Err(paste_issue(
                "unsupported_mutation",
                "Paste local Copy Module to Clipboard text here. Use edits.dynamic_item for a linked Abyssal Warp Scrambler.",
            ));
        }
        let mut lines = eft::lines(raw).map(|line| line.trim_matches(eft::is_pyfa_whitespace));
        let mut item = || {
            lines
                .next()
                .and_then(|name| catalog.type_id(eft::port_type_name(name)))
        };
        let base_type_id = item().ok_or_else(|| {
            paste_issue(
                "invalid_fitted_module_text",
                "Line 1 must name a base module from Pyfa.",
            )
        })?;
        let mutaplasmid_type_id = item()
            .filter(|id| self.mutaplasmid_ids.binary_search(id).is_ok())
            .ok_or_else(|| {
                paste_issue(
                    "invalid_fitted_module_text",
                    "Line 2 must name a recognized mutaplasmid.",
                )
            })?;
        if (base_type_id, mutaplasmid_type_id)
            != (refine_scrambler::BASE, refine_scrambler::MUTAPLASMID)
        {
            return Err(paste_issue(
                "unsupported_mutation",
                format!("Paste {} with {}.", self.base_name, self.mutaplasmid_name),
            ));
        }

        let mut omissions = Vec::new();
        let attribute_values =
            self.parse_attributes(lines.next().unwrap_or_default(), &mut omissions)?;
        for (index, line) in lines.enumerate() {
            if !line.is_empty() {
                omissions.push(paste_issue(
                    "omitted_fitted_module_line",
                    format!(
                        "Line {} was omitted. Pyfa reads only the first three lines.",
                        index + 4
                    ),
                ));
            }
        }
        Ok(Paste {
            mutation: Mutation {
                base_type_id,
                mutaplasmid_type_id,
                attribute_values,
            },
            omissions,
        })
    }

    fn parse_attributes(
        &self,
        line: &str,
        omissions: &mut Vec<Issue>,
    ) -> Result<BTreeMap<u32, f64>, Issue> {
        let parsed = parse_values(line, 3, PASTE_FIELD, omissions, |name| {
            self.attributes
                .iter()
                .find(|a| a.name == name)
                .map(|a| a.id)
        })?;
        let mut attribute_values = BTreeMap::new();
        for (id, (value, number)) in parsed {
            let attribute = self
                .attributes
                .iter()
                .find(|a| a.id == id)
                .expect("matched attribute");
            if !value.is_finite() {
                return Err(paste_issue(
                    "invalid_mutation_value",
                    format!(
                        "Line 3, pair {number}. Supply a finite roll for {}.",
                        attribute.name
                    ),
                ));
            }
            if id == refine_scrambler::OPTIMAL {
                attribute_values.insert(id, value);
            } else if value != attribute.base_value {
                return Err(paste_issue(
                    "unsupported_mutation_attribute",
                    format!(
                        "Line 3, pair {number}. {} {value} is outside this workflow. Omit it or use its base value {}.",
                        attribute.name, attribute.base_value,
                    ),
                ));
            }
        }
        Ok(attribute_values)
    }

    pub(super) fn export(
        &self,
        revision: &Revision,
        selection: ExportModuleSlot,
    ) -> Result<String, Issue> {
        let ExportModuleSlot { slot, slot_index } = selection;
        if !matches!(
            revision.source,
            RevisionSource::Created | RevisionSource::Typed
        ) {
            return Err(Issue::new(
                "unsupported_export_origin",
                "revision",
                "Create or register an in-memory Kestrel to export a fitted scrambler mutation.",
                false,
            ));
        }
        let fit = &revision.fit;
        if fit.ship_type_id != refine_data::KESTREL {
            return Err(Issue::new(
                "unsupported_scrambler_fit",
                "fit.ship_type_id",
                "Use a Kestrel with an Abyssal Warp Scrambler fitted in the medium rack.",
                false,
            ));
        }
        if slot != Slot::Med {
            return Err(Issue::new(
                "invalid_slot",
                "format.mutated_module.slot",
                "Select the medium rack.",
                false,
            ));
        }
        if !fleet::racks(fit.ship_type_id)
            .iter()
            .any(|&(rack, capacity)| rack == slot && (slot_index as usize) < capacity)
        {
            return Err(Issue::new(
                "invalid_slot",
                "format.mutated_module.slot_index",
                "Select a position within the medium rack.",
                false,
            ));
        }
        let position = module_position(fit, slot, slot_index).ok_or_else(|| {
            Issue::new(
                "empty_slot",
                "format.mutated_module.slot_index",
                format!("There is no module in medium slot {slot_index}."),
                false,
            )
        })?;
        let mutation = fit.modules[position].mutation.as_ref().ok_or_else(|| {
            Issue::new(
                "module_not_mutated",
                "format.mutated_module",
                "Select the physical slot containing the Abyssal Warp Scrambler.",
                false,
            )
        })?;
        refine_scrambler::check_fit(fit)?;
        Ok(self.render(mutation))
    }

    fn render(&self, mutation: &Mutation) -> String {
        let attributes = self
            .attributes
            .iter()
            .map(|attribute| {
                let value = mutation
                    .attribute_values
                    .get(&attribute.id)
                    .copied()
                    .unwrap_or(attribute.base_value);
                format!("{} {}", attribute.name, clipboard_value(value))
            })
            .collect::<Vec<_>>()
            .join(", ");
        format!(
            "{}\n  {}\n  {attributes}",
            self.base_name, self.mutaplasmid_name
        )
    }
}

pub(super) fn install_mutation(slot_index: u32, mutation: Mutation) -> Vec<FitEdit> {
    let slot = Slot::Med;
    vec![
        FitEdit::InstallModule {
            slot,
            slot_index,
            type_id: mutation.base_type_id,
        },
        FitEdit::SetModuleMutation {
            slot,
            slot_index,
            mutation: ModuleMutation::Set(mutation),
        },
    ]
}

pub(super) fn collapse_install(changes: &mut Vec<Change>) {
    // A paste installs the rolled module as a single slot change.
    if let [
        Change::Slot {
            after: installed, ..
        },
        Change::Slot { after: mutated, .. },
    ] = changes.as_mut_slice()
    {
        *installed = mutated.take();
        changes.truncate(1);
    }
}

pub(super) fn paste_slot(revision: &Revision) -> Result<u32, Issue> {
    if !matches!(
        revision.source,
        RevisionSource::Created | RevisionSource::Typed
    ) {
        return Err(Issue::new(
            "unsupported_edit_origin",
            "base",
            "Create or register an in-memory Kestrel before pasting a fitted scrambler mutation.",
            false,
        ));
    }
    let invalid = || {
        Issue::new(
            "unsupported_scrambler_fit",
            "base",
            "Use a bare Kestrel or a Kestrel with one ordinary Warp Scrambler II and no other equipment.",
            false,
        )
    };
    let fit = &revision.fit;
    if fit.ship_type_id != refine_data::KESTREL
        || fit.unsupported_equipment(false).is_some()
        || !revision.projected_ecm.is_empty()
        || !revision.projected_modules.is_empty()
        || fit.modules.len() > 1
        || fit
            .modules
            .first()
            .is_some_and(|module| module.type_id != refine_scrambler::BASE)
    {
        return Err(invalid());
    }
    if !fit.modules.is_empty() {
        refine_scrambler::check_fit(fit).map_err(|_| invalid())?;
    }
    let capacity = fleet::racks(fit.ship_type_id)
        .iter()
        .find_map(|&(slot, capacity)| (slot == Slot::Med).then_some(capacity))
        .unwrap_or_default();
    (0..capacity as u32)
        .find(|&slot_index| module_position(fit, Slot::Med, slot_index).is_none())
        .ok_or_else(invalid)
}

pub(super) fn locate_paste_issue(issue: &mut Issue) {
    if issue.field.starts_with("edits[") {
        issue.field = PASTE_FIELD.into();
    }
    if issue.mutation_clamp.is_some() {
        issue.detail = format!("Line 3, maxRange. {}", issue.detail);
    }
}

fn paste_issue(code: &'static str, detail: impl Into<String>) -> Issue {
    Issue::new(code, PASTE_FIELD, detail, false)
}

/// Pyfa's parseMutantAttrs keeps the last successfully parsed value per attribute.
pub(super) fn parse_values(
    line: &str,
    line_no: usize,
    field: &'static str,
    omissions: &mut Vec<Issue>,
    lookup: impl Fn(&str) -> Option<u32>,
) -> Result<BTreeMap<u32, (f64, usize)>, Issue> {
    let mut parsed = BTreeMap::new();
    if !line.is_empty() {
        for (index, pair) in line.split(',').enumerate() {
            let number = index + 1;
            if number > MAX_ATTRIBUTE_PAIRS {
                return Err(Issue::new(
                    "resource_limit",
                    field,
                    format!(
                        "Use up to {MAX_ATTRIBUTE_PAIRS} comma-separated attribute pairs on line {line_no}."
                    ),
                    false,
                ));
            }
            let detail = match parse_pair(pair) {
                Some((name, value)) => {
                    if let Some(id) = lookup(name) {
                        parsed.insert(id, (value, number));
                        continue;
                    }
                    format!("{name:?} does not apply to this mutaplasmid.")
                }
                None => "Pyfa skips malformed attribute pairs.".into(),
            };
            omissions.push(Issue::new(
                "omitted_mutation_attribute",
                field,
                format!("Line {line_no}, pair {number}. {detail}"),
                false,
            ));
        }
    }
    Ok(parsed)
}

fn parse_pair(pair: &str) -> Option<(&str, f64)> {
    let (name, value) = pair.trim_matches(eft::is_pyfa_whitespace).split_once(' ')?;
    if value.contains(' ') {
        return None;
    }
    let value = value.trim();
    let value = if value.is_ascii() && !value.contains('_') {
        value.parse().ok()?
    } else {
        // Python float also accepts Unicode decimal digits and underscores between digits.
        let normalized: String = value
            .chars()
            .map(|c| eft::decimal_value(c).map_or(c, |digit| char::from(b'0' + digit as u8)))
            .collect();
        let bytes = normalized.as_bytes();
        for (index, &byte) in bytes.iter().enumerate() {
            if byte == b'_'
                && !(index > 0
                    && bytes[index - 1].is_ascii_digit()
                    && bytes.get(index + 1).is_some_and(u8::is_ascii_digit))
            {
                return None;
            }
        }
        normalized.replace('_', "").parse().ok()?
    };
    Some((name.trim_matches(eft::is_pyfa_whitespace), value))
}

pub(super) fn clipboard_value(value: f64) -> String {
    // Match floatUnerr on the qualified module and drone values, then keep Python's decimal point.
    let places = (7.0 - value.abs().log10().ceil()) as usize;
    let mut rounded = format!("{value:.places$}");
    let trimmed = rounded.trim_end_matches('0');
    rounded.truncate(trimmed.len() + usize::from(trimmed.ends_with('.')));
    rounded
}
