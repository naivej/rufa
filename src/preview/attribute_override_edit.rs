//! Attribute Editor edits use the same base grid as Market inspection.
use std::sync::Arc;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use super::{
    Issue, Preview,
    catalog_browse::BrowseIndex,
    item_attributes::AttributeIndex,
    profile_storage::managed_save::{
        inspect_profile_generation, preview_overrides, validate_operation_id,
    },
};

#[derive(Deserialize, JsonSchema)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
#[schemars(extend("type" = "object"))]
pub enum EditAttributeOverrides {
    Preview {
        profile: u64,
        edit: OverrideEdit,
    },
    Commit {
        profile: u64,
        edit: OverrideEdit,
        profile_generation: String,
        operation_id: String,
        expected_override_revision: String,
    },
}

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, JsonSchema)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum OverrideEdit {
    /// Enter a grid value. The base value removes the saved entry.
    Change {
        type_id: u32,
        attribute_id: u32,
        value: f64,
    },
    /// Remove grid entries for one selected item.
    RemoveItem { type_id: u32 },
    /// Clear all grid entries and unresolved IDs in the attached profile.
    Clear {},
}

#[derive(Deserialize, Serialize, JsonSchema, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum OverrideEditOutcome {
    Preview,
    Committed,
    Unchanged,
}

#[derive(Deserialize, Serialize, JsonSchema)]
pub struct OverrideValueChange {
    pub base_value: f64,
    /// Null if there was no stored row.
    pub previous_value: Option<f64>,
    /// Null when returning to the base value.
    pub saved_value: Option<f64>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
pub struct EditedAttributeOverrides {
    pub outcome: OverrideEditOutcome,
    pub edit: OverrideEdit,
    pub override_revision: String,
    pub rows_before: usize,
    pub rows_after: usize,
    /// Current total, including entries added since a recovered commit.
    pub current_rows: usize,
    pub inserted: usize,
    pub updated: usize,
    pub removed: usize,
    /// Subset of removed rows whose item or attribute ID is unknown.
    pub unresolved_removed: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub change: Option<OverrideValueChange>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub receipt: Option<OverrideEditReceipt>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
pub struct OverrideEditReceipt {
    pub operation_id: String,
    pub profile_generation: String,
    pub backup_id: String,
    pub backup_sha256: String,
}

#[derive(Clone, Copy)]
pub(super) struct Editor<'a> {
    pub catalog: &'a BrowseIndex,
    pub attributes: &'a AttributeIndex,
    pub edit: OverrideEdit,
    pub generation: &'a str,
}

impl Preview {
    fn override_editor<'a>(&'a self, edit: OverrideEdit, generation: &'a str) -> Editor<'a> {
        Editor {
            catalog: &self.browse_index,
            attributes: &self.attributes,
            edit,
            generation,
        }
    }

    pub async fn edit_attribute_overrides(
        self: &Arc<Self>,
        request: EditAttributeOverrides,
        cancellation: &CancellationToken,
    ) -> Result<EditedAttributeOverrides, Issue> {
        let profile = match &request {
            EditAttributeOverrides::Preview { profile, .. }
            | EditAttributeOverrides::Commit { profile, .. } => *profile,
        };
        let attachment = self.profiles()?.get(profile)?;
        let coordinator = if let EditAttributeOverrides::Commit { operation_id, .. } = &request {
            validate_operation_id(operation_id)?;
            Some(
                self.offline_registration_for(&attachment)?
                    .coordinator
                    .clone(),
            )
        } else {
            None
        };
        let permit = self
            .library_imports
            .clone()
            .try_acquire_owned()
            .map_err(|_| {
                Issue::new(
                    "profile_busy",
                    "profile",
                    "Other library operations are running. Retry shortly.",
                    true,
                )
            })?;
        let preview = Arc::clone(self);
        let cancellation = cancellation.clone();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            match request {
                EditAttributeOverrides::Preview { edit, .. } => attachment.read_snapshot(|db| {
                    let generation = inspect_profile_generation(attachment.directory_checked()?)?;
                    preview_overrides(
                        db,
                        preview.override_editor(edit, &generation),
                        &cancellation,
                    )
                }),
                EditAttributeOverrides::Commit {
                    edit,
                    profile_generation,
                    operation_id,
                    expected_override_revision,
                    ..
                } => coordinator
                    .expect("commit resolved its registration")
                    .edit_attribute_overrides(
                        preview.override_editor(edit, &profile_generation),
                        &operation_id,
                        &expected_override_revision,
                        &cancellation,
                    ),
            }
        })
        .await
        .map_err(super::offline_mcp::join_error)?
    }
}
