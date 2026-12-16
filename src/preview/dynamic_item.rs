//! Resolve one Pyfa showinfo link against an explicit ESI source before applying a normal fit edit.

use std::collections::{BTreeMap, BTreeSet};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use super::{
    DeriveResult, FitEdit, ImportFormat, Issue, MAX_EFT_BYTES, MAX_EFT_LINES, Preview,
    RevisionSource, addition_paste, check_derive_cancellation, drone_stacks, eft, mutated_module,
};
use crate::{Mutation, TypeId, refine_drones::mutation, refine_scrambler};

pub const FIELD: &str = "edits.dynamic_item";
const LINK: &str = "edits.dynamic_item.link";
const DATA: &str = "edits.dynamic_item.response";
const ATTRIBUTES: &str = "edits.dynamic_item.response.dogma_attributes";
const MAX_ATTRIBUTES: usize = 512;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DynamicItemPaste {
    pub dynamic_item: DynamicItemInput,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(tag = "source", rename_all = "snake_case", deny_unknown_fields)]
pub enum DynamicItemInput {
    /// Contact EVE's public Tranquility endpoint for the IDs in the link. Windows only.
    Eve { link: String },
    /// Apply a supplied ESI result offline. Give the type and item IDs used for that lookup.
    Provided {
        link: String,
        type_id: TypeId,
        item_id: u64,
        response: DynamicItemResponse,
    },
}

#[derive(Clone, Copy, Debug, Deserialize, JsonSchema)]
struct Attribute {
    attribute_id: u32,
    value: f64,
}

/// Public dynamic item fields used by Pyfa. Other ESI metadata does not affect a roll.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct DynamicItemResponse {
    source_type_id: TypeId,
    mutator_type_id: TypeId,
    dogma_attributes: Vec<Attribute>,
    type_id: Option<TypeId>,
    item_id: Option<u64>,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, JsonSchema)]
pub struct DynamicItemKey {
    pub type_id: TypeId,
    pub item_id: u64,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum Source {
    Eve,
    Provided,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Selection {
    #[serde(flatten)]
    key: DynamicItemKey,
    source: Source,
}

fn invalid_link() -> Issue {
    Issue::new(
        "invalid_dynamic_item_link",
        LINK,
        "Paste a showinfo item link such as <url=showinfo:47732//12345>Abyssal Warp Scrambler</url>. Use positive type and item IDs.",
        false,
    )
}

fn number(text: &str) -> Option<u64> {
    text.chars()
        .try_fold(0u64, |value, c| {
            value
                .checked_mul(10)?
                .checked_add(u64::from(eft::decimal_value(c)?))
        })
        .filter(|n| *n > 0)
}

fn parse_link(raw: &str) -> Result<DynamicItemKey, Issue> {
    if raw.len() > MAX_EFT_BYTES || eft::lines(raw).take(MAX_EFT_LINES + 1).count() > MAX_EFT_LINES
    {
        return Err(Issue::new(
            "resource_limit",
            LINK,
            format!("Use up to {MAX_EFT_BYTES} UTF-8 bytes and {MAX_EFT_LINES} lines."),
            false,
        ));
    }
    if eft::first_content_line(raw)
        .and_then(ImportFormat::signature)
        .is_some()
    {
        return Err(Issue::new(
            "invalid_dynamic_item_link",
            LINK,
            "Use operation import for fitting text.",
            false,
        ));
    }
    let (kind, item) = addition_paste::dynamic_item_link(raw).ok_or_else(invalid_link)?;
    let type_id = number(kind)
        .and_then(|n| TypeId::try_from(n).ok())
        .ok_or_else(invalid_link)?;
    let item_id = number(item)
        .filter(|n| *n <= i64::MAX as u64)
        .ok_or_else(invalid_link)?;
    if !matches!(type_id, refine_scrambler::ABYSSAL | mutation::RESULT) {
        return Err(Issue::new(
            "unsupported_dynamic_item",
            LINK,
            "Use an Abyssal Warp Scrambler (47732) or Light Mutated Drone (60478) link.",
            false,
        ));
    }
    Ok(DynamicItemKey { type_id, item_id })
}

fn wrong_item() -> Issue {
    Issue::new(
        "dynamic_item_mismatch",
        DATA,
        "The lookup IDs do not match the item link. Supply the response for the selected type and item.",
        false,
    )
}

impl DynamicItemResponse {
    fn into_mutation(
        self,
        key: DynamicItemKey,
        clipboard: &mutated_module::ScramblerClipboard,
        warnings: &mut Vec<Issue>,
    ) -> Result<Mutation, Issue> {
        if self.type_id.is_some_and(|id| id != key.type_id)
            || self.item_id.is_some_and(|id| id != key.item_id)
        {
            return Err(wrong_item());
        }
        super::check_length(ATTRIBUTES, self.dogma_attributes.len(), MAX_ATTRIBUTES)?;
        let mut values = BTreeMap::new();
        let mut duplicates = BTreeSet::new();
        let mut ignored = BTreeSet::new();
        let module = key.type_id == refine_scrambler::ABYSSAL;
        if module
            && (self.source_type_id, self.mutator_type_id)
                != (refine_scrambler::BASE, refine_scrambler::MUTAPLASMID)
        {
            return Err(Issue::new(
                "unsupported_mutation",
                DATA,
                "Use Warp Scrambler II (448) with an Unstable Warp Scrambler Mutaplasmid (47730).",
                false,
            ));
        }
        // Pyfa builds its attribute dictionary before handing the values to the item.
        for attr in self.dogma_attributes {
            let id = attr.attribute_id;
            if values.insert(id, attr.value).is_some() {
                duplicates.insert(id);
            }
        }
        let mut attribute_values = BTreeMap::new();
        let supplied = values.len();
        for (id, value) in values {
            if module {
                if let Some(base) = clipboard.attribute_base(id) {
                    if id == refine_scrambler::OPTIMAL {
                        attribute_values.insert(id, value);
                    } else if value != base {
                        return Err(Issue::new(
                            "unsupported_mutation_attribute",
                            ATTRIBUTES,
                            format!(
                                "This scrambler comparison supports a range roll. Use the base value {base} for attribute {id}."
                            ),
                            false,
                        ));
                    }
                    continue;
                }
            } else if mutation::ATTRIBUTES.contains(&id) {
                attribute_values.insert(id, value);
                continue;
            }
            ignored.insert(id);
        }
        if supplied == ignored.len() {
            return Err(Issue::new(
                "invalid_dynamic_item",
                ATTRIBUTES,
                "No supported mutation values were returned for this item.",
                false,
            ));
        }
        if !duplicates.is_empty() {
            warnings.push(Issue::new(
                "duplicate_dynamic_attributes",
                ATTRIBUTES,
                format!("Used the last supplied value for repeated attribute IDs {duplicates:?}."),
                false,
            ));
        }
        if !ignored.is_empty() {
            warnings.push(Issue::new("omitted_dynamic_attributes", ATTRIBUTES,
                format!("Applied the supported roll. Attribute IDs {ignored:?} are outside this item's mutation and were skipped."), false));
        }
        Ok(Mutation {
            base_type_id: self.source_type_id,
            mutaplasmid_type_id: self.mutator_type_id,
            attribute_values,
        })
    }
}

impl Preview {
    pub(super) async fn edit_dynamic_item<F>(
        &self,
        workspace: u64,
        base: u64,
        enforce_rufa_limits: bool,
        input: DynamicItemInput,
        lookup: impl FnOnce(DynamicItemKey) -> F,
        cancellation: &CancellationToken,
    ) -> Result<DeriveResult, Issue>
    where
        F: Future<Output = Result<DynamicItemResponse, Issue>>,
    {
        let (key, source) = match &input {
            DynamicItemInput::Eve { link } => (parse_link(link)?, Source::Eve),
            DynamicItemInput::Provided {
                link,
                type_id,
                item_id,
                ..
            } => {
                let key = parse_link(link)?;
                if key.type_id != *type_id || key.item_id != *item_id {
                    return Err(wrong_item());
                }
                (key, Source::Provided)
            }
        };
        // Check the receiving fit before contacting EVE. The normal edit checks
        // that the workspace still exists before publishing the new revision.
        let slot = {
            let original = self.lock()?.revision(workspace, base, "base")?;
            if key.type_id == refine_scrambler::ABYSSAL {
                Some(mutated_module::paste_slot(&original)?)
            } else {
                if !matches!(original.source, RevisionSource::Typed)
                    || original.fit.ship_type_id != drone_stacks::DOMINIX
                {
                    return Err(Issue::new(
                        "unsupported_bay_fit",
                        "base",
                        "Register a drone-only Dominix before applying a Light Mutated Drone link.",
                        false,
                    ));
                }
                let total = drone_stacks::validate_bay(&original.fit)?;
                super::check_length(
                    "base",
                    original.fit.drones.len() + 1,
                    drone_stacks::MAX_STACKS,
                )?;
                drone_stacks::check_total(total + 1, || "base".into())?;
                None
            }
        };
        let data = match input {
            DynamicItemInput::Provided { response, .. } => response,
            DynamicItemInput::Eve { .. } => {
                tokio::select! {
                    biased;
                    _ = cancellation.cancelled() => return Err(super::derive_cancelled(FIELD)),
                    result = lookup(key) => result?,
                }
            }
        };
        check_derive_cancellation(cancellation, FIELD)?;
        let mut notes = Vec::new();
        let mutation = data.into_mutation(key, &self.scrambler_clipboard, &mut notes)?;
        let edits = if let Some(position) = slot {
            mutated_module::install_mutation(position, mutation)
        } else {
            vec![FitEdit::StowBayStack {
                type_id: key.type_id,
                quantity: 1,
                mutation: Some(mutation),
            }]
        };
        let mut result = self
            .edit(workspace, base, enforce_rufa_limits, edits, cancellation)
            .await
            .map_err(|mut issue| {
                locate(&mut issue);
                issue
            })?;
        if let DeriveResult::Edit {
            changes,
            warnings,
            dynamic_item,
            ..
        } = &mut result
        {
            if slot.is_some() {
                mutated_module::collapse_install(changes);
            }
            *dynamic_item = Some(Selection { key, source });
            for warning in warnings.iter_mut() {
                locate(warning);
            }
            warnings.extend(notes);
        }
        Ok(result)
    }
}

fn locate(issue: &mut Issue) {
    if issue.field.starts_with("edits[") {
        issue.field = if issue.mutation_clamp.is_some() {
            ATTRIBUTES
        } else {
            FIELD
        }
        .into();
    }
}
