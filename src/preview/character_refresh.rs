//! Bind a complete Get Skills observation to a selected saved pilot and its installation.
use std::{collections::BTreeMap, sync::Arc};

use rusqlite::Connection;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use super::{
    CharacterSecurityStatus, CharacterSkillEditOutcome, EditedCharacterSkills, Issue, Preview,
    SavedEsiLink,
    character_roster_edit::refresh_defaults,
    character_skill_edit::{
        SkillEditCommit, SkillEditPlan, SkillSource, changed_skills, check_cancelled, read_levels,
    },
    characters::effective_saved_pilot,
    content_hash,
    profile_storage::managed_save::{
        character_skill_raw_revision, check_refresh_schema, refresh_link, validate_operation_id,
    },
};
use crate::TypeId;

#[derive(Serialize, JsonSchema)]
pub struct RefreshedCharacter {
    #[serde(flatten)]
    pub edit: EditedCharacterSkills,
    pub refresh: SkillRefresh,
}

#[derive(Clone, Deserialize, Serialize, JsonSchema)]
pub struct SkillRefresh {
    pub account: SavedEsiLink,
    /// Number of skills in the complete EVE response, including any trained at level zero.
    pub trained_skill_count: usize,
    pub previous_security_status: Option<f64>,
    pub security_status: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub security_issue: Option<SecurityRefreshIssue>,
}

#[derive(Clone, Deserialize, Serialize, JsonSchema)]
pub struct SecurityRefreshIssue {
    pub code: String,
    pub detail: String,
    pub retryable: bool,
}

// Both types stay in memory. In particular a client cannot submit its own training
// as if it came from the connected EVE character.
pub struct CharacterRefreshTarget {
    generation: String,
    id: i64,
    account: SavedEsiLink,
    preimage: String,
    alpha: Option<i64>,
    before: BTreeMap<TypeId, Option<u8>>,
    previous_security_status: Option<f64>,
}

pub struct PreparedSkillRefresh {
    generation: String,
    plan: SkillEditPlan,
}

pub struct CharacterRefreshCommit {
    pub profile: u64,
    pub character_id: i64,
    pub eve_character_id: i64,
    pub profile_generation: String,
    pub operation_id: String,
    pub expected_character_revision: String,
}

pub(super) fn refresh_conflict() -> Issue {
    Issue::new(
        "character_conflict",
        "expected_character_revision",
        "The pilot, saved EVE link or selected training differs from the preview. Review the link and preview Get Skills again.",
        false,
    )
}

pub(super) fn refresh_preimage(
    db: &Connection,
    id: i64,
    eve: i64,
) -> Result<(SavedEsiLink, String), Issue> {
    let (account, installation) = refresh_link(db, id, eve)?;
    let raw = character_skill_raw_revision(db, id)?;
    let hash = content_hash(&(raw, &account, installation), "character_revision")?;
    Ok((account, format!("{hash:x}")))
}

impl PreparedSkillRefresh {
    pub fn result(&self) -> RefreshedCharacter {
        RefreshedCharacter {
            edit: self.plan.result.clone(),
            refresh: self
                .plan
                .refresh
                .clone()
                .expect("a prepared Get Skills plan has an EVE source"),
        }
    }

    pub(super) fn checked_plan(
        &self,
        generation: &str,
        id: i64,
        eve: i64,
        expected: &str,
        preimage: String,
    ) -> Result<SkillEditPlan, Issue> {
        let result = &self.plan.result;
        if self.generation != generation
            || result.character_id != id
            || self
                .plan
                .refresh
                .as_ref()
                .is_none_or(|refresh| refresh.account.eve_character_id != eve)
            || result.character_revision != expected
            || self.plan.raw_preimage != preimage
        {
            return Err(refresh_conflict());
        }
        Ok(self.plan.clone())
    }
}

impl Preview {
    /// Do all profile checks before asking EVE. Do not hold a database reader across HTTP.
    pub async fn character_refresh_target(
        self: &Arc<Self>,
        profile: u64,
        id: i64,
        eve: i64,
        cancellation: &CancellationToken,
    ) -> Result<CharacterRefreshTarget, Issue> {
        check_cancelled(cancellation)?;
        let attachment = self.profiles()?.get(profile)?;
        let registration = self.offline_registration_for(&attachment)?;
        let generation = registration.coordinator.generation().to_owned();
        let permit = self.skill_permit()?;
        let preview = self.clone();
        let cancellation = cancellation.clone();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            attachment.read_snapshot(|db| {
                check_cancelled(&cancellation)?;
                check_refresh_schema(db)?;
                let (default, alpha) = refresh_defaults(db, id)?;
                let (account, preimage) = refresh_preimage(db, id, eve)?;
                let before = read_levels(db, id)?;
                let index = &preview.skill_index;
                if default != Some(0) || alpha.is_some_and(|clone| index.alpha_clone(clone).is_none())
                    || before.keys().any(|&skill| !index.contains(skill))
                {
                    return Err(Issue::new("unsupported_character_refresh", "character_id",
                        "Get Skills needs a linked pilot with default level zero, known skills and a recognized clone. Check this pilot in Pyfa.", false));
                }
                let previous_security_status = CharacterSecurityStatus::stored(
                    db.query_row("SELECT secStatus FROM characters WHERE ID=?1", [id], |row| row.get(0))
                )?;
                check_cancelled(&cancellation)?;
                Ok(CharacterRefreshTarget { generation, id, account, preimage, alpha, before, previous_security_status })
            })
        }).await.map_err(super::offline_mcp::join_error)?
    }

    pub fn prepare_skill_refresh(
        &self,
        target: CharacterRefreshTarget,
        trained: BTreeMap<TypeId, u8>,
        security: Result<f64, SecurityRefreshIssue>,
    ) -> Result<PreparedSkillRefresh, Issue> {
        let CharacterRefreshTarget {
            generation,
            id,
            account,
            preimage,
            alpha,
            before,
            previous_security_status,
        } = target;
        let index = &self.skill_index;
        if trained
            .iter()
            .any(|(&skill, &level)| !index.contains(skill) || level > 5)
        {
            return Err(Issue::new(
                "invalid_esi_skills",
                "provider",
                "EVE returned an unknown skill or invalid trained level. No skills were applied. Check the game data and retry.",
                false,
            ));
        }
        let security = security.and_then(|value| {
            if (-10.0..=5.0).contains(&value) {
                Ok(value)
            } else {
                Err(SecurityRefreshIssue {
                    code: "provider_unavailable".into(),
                    detail: "EVE returned a security status outside the supported Character Editor range of -10 through 5. This refresh applies training only and keeps the saved security status.".into(),
                    retryable: true,
                })
            }
        });
        let security_status = security.as_ref().ok().copied().or(previous_security_status);
        let refresh = SkillRefresh {
            account,
            trained_skill_count: trained.len(),
            previous_security_status,
            security_status,
            security_issue: security.err(),
        };
        let revision = content_hash(
            &(
                "esi_refresh",
                &generation,
                id,
                &preimage,
                &trained,
                &refresh,
            ),
            "character_revision",
        )?;
        // Get Skills replaces training. The editor materializes unlisted skills at
        // the pilot's default on reopen. Keep unchanged rows and their timestamps.
        let stored: BTreeMap<_, _> = index
            .all_skills()
            .map(|skill| (skill, Some(trained.get(&skill).copied().unwrap_or(0))))
            .collect();
        let writes = stored
            .iter()
            .filter(|(skill, level)| before.get(skill) != Some(level))
            .map(|(&skill, _)| (skill, false))
            .collect();
        let changes = changed_skills(&before, &stored, Some(0), &writes);
        let pilot = effective_saved_pilot(
            index,
            &stored,
            Some(0),
            alpha.and_then(|clone| index.alpha_clone(clone)),
        );
        let outcome = if changes.is_empty() && previous_security_status == security_status {
            CharacterSkillEditOutcome::Unchanged
        } else {
            CharacterSkillEditOutcome::Preview
        };
        Ok(PreparedSkillRefresh {
            generation,
            plan: SkillEditPlan {
                result: EditedCharacterSkills {
                    character_id: id,
                    outcome,
                    character_revision: format!("{revision:x}"),
                    strict_skill_levels: false,
                    changes,
                    pilot,
                    receipt: None,
                },
                refresh: Some(refresh),
                stored,
                raw_preimage: preimage,
                writes,
            },
        })
    }

    /// A missing or expired authorization can only recover a matching committed receipt.
    pub async fn commit_skill_refresh(
        self: &Arc<Self>,
        request: CharacterRefreshCommit,
        prepared: Option<Arc<PreparedSkillRefresh>>,
        cancellation: &CancellationToken,
    ) -> Result<RefreshedCharacter, Issue> {
        check_cancelled(cancellation)?;
        validate_operation_id(&request.operation_id)?;
        let attachment = self.profiles()?.get(request.profile)?;
        let coordinator = self
            .offline_registration_for(&attachment)?
            .coordinator
            .clone();
        let permit = self.skill_permit()?;
        let preview = self.clone();
        let cancellation = cancellation.clone();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let (edit, refresh) = coordinator.edit_character_skills(
                SkillEditCommit {
                    generation: &request.profile_generation,
                    character_id: request.character_id,
                    source: SkillSource::Refresh {
                        eve_character_id: request.eve_character_id,
                        prepared: prepared.as_deref(),
                    },
                    expected_revision: &request.expected_character_revision,
                    operation_id: &request.operation_id,
                },
                &preview.skill_index,
                &cancellation,
            )?;
            Ok(RefreshedCharacter {
                edit,
                refresh: refresh.ok_or_else(refresh_conflict)?,
            })
        })
        .await
        .map_err(super::offline_mcp::join_error)?
    }
}
