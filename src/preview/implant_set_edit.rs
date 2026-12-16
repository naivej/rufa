//! Preview or commit one saved Implant Set Editor change.
use std::sync::Arc;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use super::{
    Issue, Preview,
    profile_storage::managed_save::{
        inspect_profile_generation, preview_implant_set_edit, validate_operation_id,
    },
};
use crate::TypeId;

use super::implant_set_import::ImplantImportReceipt;

#[derive(Deserialize, JsonSchema)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
#[schemars(extend("type" = "object"))]
pub enum EditSavedImplantSet {
    Preview {
        profile: u64,
        edit: ImplantSetEdit,
    },
    Commit {
        profile: u64,
        edit: ImplantSetEdit,
        profile_generation: String,
        operation_id: String,
        expected_library_revision: String,
    },
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ImplantSetEdit {
    Copy {
        set_id: i64,
        name: String,
    },
    Rename {
        set_id: i64,
        name: String,
    },
    AddImplant {
        set_id: i64,
        /// A catalog implant type ID for slots 1 through 10.
        type_id: TypeId,
    },
    SetActive {
        set_id: i64,
        /// Read this physical ID from inspect_saved_implant_set for this set.
        implant_id: i64,
        /// Saved enabled state. Apply inserts absent implants enabled.
        active: bool,
    },
    RemoveImplant {
        set_id: i64,
        /// A physical implant ID from inspect_saved_implant_set for this set.
        implant_id: i64,
    },
    Delete {
        set_id: i64,
    },
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ImplantSetEditOutcome {
    /// The selected implant already has the requested state. No write or backup.
    Unchanged,
    Preview,
    Committed,
}

#[derive(Debug, Deserialize, Eq, PartialEq, Serialize, JsonSchema)]
pub struct EditedSavedImplantSet {
    pub outcome: ImplantSetEditOutcome,
    /// Binds the edit to the selected committed rows and relevant library state.
    pub library_revision: String,
    /// The original selected set, including the source when making a copy.
    pub before: ImplantSetEditSnapshot,
    pub after: ImplantSetEditSnapshot,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub receipt: Option<ImplantImportReceipt>,
    /// True on receipt recovery. The snapshots then show the original operation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub historical: Option<bool>,
}

#[derive(Debug, Deserialize, Eq, PartialEq, Serialize, JsonSchema)]
pub struct ImplantSetEditSnapshot {
    /// A copy preview has no assigned saved ID. A deletion keeps the selected ID here.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub set_id: Option<i64>,
    pub name: String,
    pub implants: Vec<ImplantSetEditRow>,
    /// True in the after snapshot for a whole-set deletion.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deleted: Option<bool>,
}

#[derive(Debug, Deserialize, Eq, PartialEq, Serialize, JsonSchema)]
pub struct ImplantSetEditRow {
    /// Newly added or copied implants receive a physical ID at commit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub implant_id: Option<i64>,
    pub type_id: TypeId,
    pub active: bool,
}

pub(super) struct ImplantSetEditCommit<'a> {
    pub generation: &'a str,
    pub operation_id: &'a str,
    pub expected_revision: &'a str,
    pub edit: &'a ImplantSetEdit,
}

impl Preview {
    pub async fn edit_saved_implant_set(
        self: &Arc<Self>,
        request: EditSavedImplantSet,
        cancellation: &CancellationToken,
    ) -> Result<EditedSavedImplantSet, Issue> {
        let profile = match &request {
            EditSavedImplantSet::Preview { profile, .. }
            | EditSavedImplantSet::Commit { profile, .. } => *profile,
        };
        let attachment = self.profiles()?.get(profile)?;
        let coordinator = if let EditSavedImplantSet::Commit { operation_id, .. } = &request {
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
        let preview = self.clone();
        let cancellation = cancellation.clone();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            match request {
                EditSavedImplantSet::Preview { edit, .. } => attachment.read_snapshot(|db| {
                    let generation = inspect_profile_generation(attachment.directory_checked()?)?;
                    preview_implant_set_edit(
                        db,
                        &generation,
                        &edit,
                        &preview.browse_index,
                        &cancellation,
                    )
                }),
                EditSavedImplantSet::Commit {
                    edit,
                    profile_generation,
                    operation_id,
                    expected_library_revision,
                    ..
                } => coordinator
                    .expect("commit resolved its registration")
                    .edit_implant_set(
                        ImplantSetEditCommit {
                            generation: &profile_generation,
                            operation_id: &operation_id,
                            expected_revision: &expected_library_revision,
                            edit: &edit,
                        },
                        &preview.browse_index,
                        &cancellation,
                    ),
            }
        })
        .await
        .map_err(super::offline_mcp::join_error)?
    }
}
