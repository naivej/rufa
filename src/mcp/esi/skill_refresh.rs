//! Get Skills joins a Rufa read grant to a specific saved Pyfa link, never to its credentials.
use std::collections::BTreeMap;

use super::*;
use rufa::preview::{
    CharacterRefreshCommit, PreparedSkillRefresh, Preview, RefreshedCharacter, SecurityRefreshIssue,
};

pub(super) const SKILL_REFRESH_PREVIEW_LIFETIME: Duration = Duration::from_secs(300);

#[derive(Deserialize, JsonSchema)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub(in crate::mcp) enum RefreshRequest {
    Preview {
        profile: u64,
        character_id: i64,
        eve_character_id: i64,
        connection: String,
    },
    Commit {
        profile: u64,
        character_id: i64,
        eve_character_id: i64,
        connection: String,
        profile_generation: String,
        operation_id: String,
        expected_character_revision: String,
    },
}

pub(super) struct Pending {
    expires: Instant,
    profile: u64,
    preview: Arc<PreparedSkillRefresh>,
}

impl Pending {
    fn is_valid_at(&self, now: Instant, profile: u64) -> bool {
        self.expires > now && self.profile == profile
    }
}

fn unavailable() -> Issue {
    issue(
        "esi_unavailable",
        "connection",
        "Start a new Rufa connection and preview Get Skills again.",
        false,
    )
}

impl Esi {
    pub(in crate::mcp) async fn refresh_character(
        &self,
        preview: &Arc<Preview>,
        request: RefreshRequest,
        cancellation: &CancellationToken,
    ) -> Result<RefreshedCharacter, Issue> {
        match request {
            RefreshRequest::Preview {
                profile,
                character_id,
                eve_character_id,
                connection,
            } => {
                let handle = self.connection(&connection)?;
                if u64::try_from(eve_character_id).ok() != Some(handle.character.id) {
                    return Err(issue(
                        "esi_character_mismatch",
                        "eve_character_id",
                        "Use the EVE ID from this connection and the matching saved pilot link.",
                        false,
                    ));
                }
                let target = preview
                    .character_refresh_target(profile, character_id, eve_character_id, cancellation)
                    .await?;
                let fetch = |resource| {
                    self.read(ReadRequest {
                        connection: connection.clone(),
                        resource,
                    })
                };
                let read = async {
                    let ReadResult::Skills(skills) = fetch(ReadResource::Skills).await? else {
                        return Err(unavailable());
                    };
                    let trained = training(skills)?;
                    let security = match fetch(ReadResource::SecurityStatus).await {
                        Ok(ReadResult::SecurityStatus(response)) => Ok(response.security_status),
                        Err(error)
                            if matches!(
                                error.code,
                                "provider_unavailable" | "permission_denied"
                            ) =>
                        {
                            Err(SecurityRefreshIssue {
                                code: error.code.to_owned(),
                                detail: format!(
                                    "{} This refresh applies training only and keeps the saved security status.",
                                    error.detail
                                ),
                                retryable: error.retryable,
                            })
                        }
                        Err(error) => return Err(error),
                        _ => return Err(unavailable()),
                    };
                    preview.prepare_skill_refresh(target, trained, security)
                };
                let prepared = tokio::select! {
                    biased;
                    _ = cancellation.cancelled() => return Err(issue("cancelled", "connection", "Get Skills was cancelled. No changes were saved.", true)),
                    result = read => result?,
                };
                if handle.closed.is_cancelled() {
                    return Err(unknown("connection"));
                }
                let result = prepared.result();
                *handle.refresh.lock().map_err(|_| unavailable())? = Some(Pending {
                    expires: Instant::now() + self.skill_refresh_lifetime(),
                    profile,
                    preview: Arc::new(prepared),
                });
                Ok(result)
            }
            RefreshRequest::Commit {
                profile,
                character_id,
                eve_character_id,
                connection,
                profile_generation,
                operation_id,
                expected_character_revision,
            } => {
                let request = CharacterRefreshCommit {
                    profile,
                    character_id,
                    eve_character_id,
                    profile_generation,
                    operation_id,
                    expected_character_revision,
                };
                // A restart loses all handles. The offline transaction can still return an
                // exact receipt, but only an active connection can supply a new write plan.
                let Ok(handle) = self.connection(&connection) else {
                    return preview
                        .commit_skill_refresh(request, None, cancellation)
                        .await;
                };
                let _active = handle.reads.read().await;
                let prepared = handle
                    .refresh
                    .lock()
                    .map_err(|_| unavailable())?
                    .as_ref()
                    .filter(|pending| {
                        !handle.closed.is_cancelled()
                            && pending.is_valid_at(Instant::now(), profile)
                    })
                    .map(|pending| pending.preview.clone());
                preview
                    .commit_skill_refresh(request, prepared, cancellation)
                    .await
            }
        }
    }
}

fn training(skills: provider::Skills) -> Result<BTreeMap<u32, u8>, Issue> {
    let mut levels = BTreeMap::new();
    let invalid = || {
        issue(
            "invalid_esi_skills",
            "provider",
            "The EVE response has invalid or repeated skills, or the skill points do not match its total. No changes were applied. Check the character and retry.",
            false,
        )
    };
    if skills.skills.len() > 10_000 {
        return Err(invalid());
    }
    let mut total = 0_u64;
    for skill in skills.skills {
        total = total
            .checked_add(skill.skillpoints_in_skill)
            .ok_or_else(invalid)?;
        if skill.skill_id == 0
            || skill.trained_skill_level > 5
            || skill.active_skill_level > skill.trained_skill_level
            || levels
                .insert(skill.skill_id, skill.trained_skill_level)
                .is_some()
        {
            return Err(invalid());
        }
    }
    if total != skills.total_sp {
        return Err(invalid());
    }
    Ok(levels)
}
