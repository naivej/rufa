//! Snapshot the whole batch before evaluating any of it. Failures belong to
//! their original candidate, even when a later fit finishes first.

use super::scheduler::LocalPlan as Plan;
use super::{
    ComparisonMetrics, EvaluateLocalFits, Fit, Implementation, Issue, LOCAL_SETTINGS,
    LocalCandidate, LocalCandidates, LocalColumn, LocalEvaluationResult, LocalFitMetrics,
    LocalMetrics, LocalRevisionReference, LocalVariant, MAX_LOCAL_CANDIDATES, ModuleState, Preview,
    ReactiveArmorPattern, Settings, StructureSecurity, SystemSecuritySelection, Workspaces,
    check_bay_survival, check_length, content_hash, drone_stacks, fighter_light_slots_issue,
    fitting_metrics, implementation, mutated_drone, mutation_clamp_issue, pilot_security,
    powergrid_limits, reactive_armor_pattern_scope, refine_data, refine_fighters, scheduler,
};
use std::sync::{Arc, OnceLock};
use tokio_util::sync::CancellationToken;

impl LocalColumn {
    // A new column must opt in before it can collapse distinct damage types.
    pub(super) fn ignores_damage_type(&self) -> bool {
        matches!(
            self,
            Self::PaperDps
                | Self::PaperVolleyHp
                | Self::CpuFreeTf
                | Self::PowergridFreeMw
                | Self::CalibrationFree
                | Self::DroneBayFreeM3
                | Self::CargoFreeM3
                | Self::MaxSpeedMPerS
                | Self::EffectiveShieldRepairHpPerS
                | Self::EffectiveSustainedShieldRepairHpPerS
                | Self::EffectiveArmorRepairHpPerS
        )
    }

    fn value(self, fit: &crate::Evaluation) -> Option<f64> {
        use crate::Resource;
        let free = |resource| {
            fit.resources
                .get(&resource)
                .map(|[used, total]| total - used)
        };
        match self {
            Self::PaperDps => Some(fit.paper_dps.total),
            Self::PaperDpsEm => Some(fit.paper_dps.em),
            Self::PaperDpsThermal => Some(fit.paper_dps.thermal),
            Self::PaperDpsKinetic => Some(fit.paper_dps.kinetic),
            Self::PaperDpsExplosive => Some(fit.paper_dps.explosive),
            Self::PaperDpsPure => Some(fit.paper_dps.pure),
            Self::PaperVolleyHp => Some(fit.paper_volley_hp.total),
            Self::PaperVolleyHpEm => Some(fit.paper_volley_hp.em),
            Self::PaperVolleyHpThermal => Some(fit.paper_volley_hp.thermal),
            Self::PaperVolleyHpKinetic => Some(fit.paper_volley_hp.kinetic),
            Self::PaperVolleyHpExplosive => Some(fit.paper_volley_hp.explosive),
            Self::PaperVolleyHpPure => Some(fit.paper_volley_hp.pure),
            Self::CpuFreeTf => free(Resource::CpuTf),
            Self::PowergridFreeMw => free(Resource::PowergridMw),
            Self::CalibrationFree => free(Resource::Calibration),
            Self::DroneBayFreeM3 => free(Resource::DroneBayM3),
            Self::CargoFreeM3 => free(Resource::CargoM3),
            Self::MaxSpeedMPerS => fit
                .propulsion
                .as_ref()
                .map(|p| p.max_speed_m_per_s)
                .or_else(|| fit.travel.as_ref().map(|t| t.max_speed_m_per_s)),
            Self::EffectiveShieldRepairHpPerS => fit.effective_shield_repair_hp_per_s,
            Self::EffectiveSustainedShieldRepairHpPerS => {
                fit.effective_sustained_shield_repair_hp_per_s
            }
            Self::EffectiveArmorRepairHpPerS => fit.effective_armor_repair_hp_per_s,
        }
    }
}

struct FitInput {
    fit: Arc<Fit>,
    known_hash: Option<[u8; 32]>,
    stored_security: Option<crate::SystemSecurity>,
    stored_pilot_security: pilot_security::FitSelection,
    reactive_armor_pattern: Option<ReactiveArmorPattern>,
}

impl FitInput {
    fn inline(fit: Arc<Fit>) -> Self {
        Self {
            fit,
            known_hash: None,
            stored_security: None,
            stored_pilot_security: Default::default(),
            reactive_armor_pattern: None,
        }
    }

    fn pinned(r: &super::Revision) -> Result<Self, Issue> {
        r.check_local_source()?;
        Ok(Self {
            fit: Arc::clone(&r.fit),
            known_hash: Some(r.content_hash),
            stored_security: r.system_security,
            stored_pilot_security: r.pilot_security,
            reactive_armor_pattern: r.reactive_armor_pattern,
        })
    }
}

struct Batch<'a> {
    pilot: Option<&'a crate::Pilot>,
    settings: Settings,
    metrics: LocalFitMetrics,
    columns: Option<&'a [LocalColumn]>,
    scheduled: OnceLock<Result<scheduler::ScheduledPilot, Issue>>,
    unknown_skill: OnceLock<Option<crate::TypeId>>,
}

struct Candidate {
    pilot: Option<crate::Pilot>,
    target_hp: Option<u32>,
    system_security: Option<SystemSecuritySelection>,
    pilot_security: Option<pilot_security::Input>,
    incoming_damage_weights: Option<[f64; 4]>,
    source: Option<LocalRevisionReference>,
    input: Result<FitInput, Issue>,
}

impl Candidate {
    fn shared_pilot(input: Result<FitInput, Issue>) -> Self {
        Self {
            pilot: None,
            target_hp: None,
            system_security: None,
            pilot_security: None,
            incoming_damage_weights: None,
            source: None,
            input,
        }
    }

    fn resolve(candidate: LocalCandidate, workspaces: &Workspaces) -> Self {
        match candidate {
            LocalCandidate::Inline {
                fit,
                pilot,
                target_hp,
                system_security,
                pilot_security,
                incoming_damage_weights,
            } => Self {
                pilot,
                target_hp,
                system_security,
                pilot_security,
                incoming_damage_weights,
                source: None,
                input: Ok(FitInput::inline(Arc::from(fit))),
            },
            LocalCandidate::Revision {
                workspace,
                revision,
                pilot,
                target_hp,
                system_security,
                pilot_security,
                incoming_damage_weights,
            } => Self {
                pilot,
                target_hp,
                system_security,
                pilot_security,
                incoming_damage_weights,
                source: Some(LocalRevisionReference {
                    workspace,
                    revision,
                }),
                input: workspaces
                    .revision(workspace, revision, "revision")
                    .and_then(|r| FitInput::pinned(&r)),
            },
        }
    }
}

fn check_batch(cancellation: &CancellationToken) -> Result<(), Issue> {
    if cancellation.is_cancelled() {
        return Err(Issue::new(
            "cancelled",
            "candidates",
            "Comparison cancelled.",
            true,
        ));
    }
    Ok(())
}

pub(super) struct PresetFitting {
    pub(super) metrics: Arc<ComparisonMetrics>,
    pub(super) fitting_diagnostics: Vec<Issue>,
    pub(super) reactive_armor_pattern: Option<ReactiveArmorPattern>,
}

type Measured = Result<Arc<ComparisonMetrics>, Issue>;

impl Preview {
    // Reuse candidate validation and diagnostics without looking up a revision again.
    pub(super) async fn local_preset(
        &self,
        input: &super::Revision,
        pilot: crate::Pilot,
        cancel: &CancellationToken,
    ) -> Result<PresetFitting, Issue> {
        let batch = Batch {
            pilot: Some(&pilot),
            settings: LOCAL_SETTINGS,
            metrics: LocalFitMetrics::Fitting,
            columns: None,
            scheduled: OnceLock::new(),
            unknown_skill: OnceLock::new(),
        };
        let candidate = Candidate::shared_pilot(FitInput::pinned(input));
        let row = match self.plan_local(0, candidate, &batch, cancel)? {
            Plan::Rejected(row) => *row,
            Plan::Ready(job, finish) => {
                let outcome = self
                    .scheduler
                    .evaluate(
                        job.fit,
                        job.content_key,
                        job.pilot,
                        super::ComparisonRequest::Fitting,
                        cancel,
                    )
                    .await;
                check_batch(cancel)?;
                finish(outcome)
            }
        };
        match row {
            LocalVariant::Complete {
                metrics: LocalMetrics::Fitting(fit),
                fitting_diagnostics,
                reactive_armor_pattern,
                ..
            } => Ok(PresetFitting {
                metrics: fit,
                fitting_diagnostics,
                reactive_armor_pattern,
            }),
            LocalVariant::Failed { issue, .. } => Err(issue),
            _ => unreachable!("a fitting request without columns returns full metrics"),
        }
    }

    pub async fn evaluate_local(
        &self,
        request: EvaluateLocalFits,
        cancellation: &CancellationToken,
    ) -> Result<LocalEvaluationResult, Issue> {
        check_length("candidates", request.candidates.len(), MAX_LOCAL_CANDIDATES)?;
        if let Some(columns) = &request.columns {
            if columns.is_empty() {
                return Err(Issue::new(
                    "invalid_count",
                    "columns",
                    "Select at least one column or omit columns for full metrics.",
                    false,
                ));
            }
            if !matches!(
                request.metrics,
                LocalFitMetrics::Fitting
                    | LocalFitMetrics::ShieldRepair
                    | LocalFitMetrics::Propulsion
            ) {
                return Err(Issue::new(
                    "unsupported_columns",
                    "columns",
                    "Use columns with fitting, shield_repair or propulsion.",
                    false,
                ));
            }
            if columns
                .iter()
                .enumerate()
                .any(|(i, c)| columns[..i].contains(c))
            {
                return Err(Issue::new(
                    "duplicate_column",
                    "columns",
                    "Request each column at most once.",
                    false,
                ));
            }
        }
        // A shared pilot can be used for every candidate, even with different
        // damage or security settings. Bound that expansion by the game data.
        if let Some(pilot) = &request.pilot
            && pilot.skill_levels.len() > self.skill_index.all_skills().count()
        {
            return Err(Issue::new(
                "invalid_count",
                "pilot.skill_levels",
                "The shared pilot has more skill entries than the game catalog. Use the pilot from read_pyfa_characters.",
                false,
            ));
        }
        let targeting = matches!(request.metrics, LocalFitMetrics::Targeting);
        let settings = Settings {
            security: if targeting {
                "nullsec"
            } else {
                LOCAL_SETTINGS.security
            },
            factor_reload: request.factor_reload,
            spool_scale: LOCAL_SETTINGS
                .spool_scale
                .filter(|_| request.spool.is_none()),
            spool: request.spool,
            ..LOCAL_SETTINGS
        };
        let _permit = self.comparisons.try_acquire().map_err(|_| {
            Issue::new(
                "resource_limit",
                "candidates",
                "Wait for an active comparison to finish.",
                true,
            )
        })?;
        let mut row_to_variant = None;
        let mut pilots = None;
        let candidates: Box<dyn ExactSizeIterator<Item = Candidate> + Send> = match request
            .candidates
        {
            LocalCandidates::List(list) => {
                if request.pilot.is_none()
                    && let Some(index) = list.iter().position(|row| match row {
                        LocalCandidate::Inline { pilot, .. }
                        | LocalCandidate::Revision { pilot, .. } => pilot.is_none(),
                    })
                {
                    return Err(Issue::new(
                        "missing_pilot",
                        format!("candidates[{index}].pilot"),
                        "Provide a pilot on this candidate or set one for the whole comparison.",
                        false,
                    ));
                }
                // Snapshot all referenced revisions before the first await.
                let workspaces = self.lock()?;
                let rows: Vec<_> = list
                    .into_iter()
                    .map(|item| Candidate::resolve(item, &workspaces))
                    .collect();
                Box::new(rows.into_iter())
            }
            LocalCandidates::Sweep(sweep) => {
                let sweep = sweep.expand(
                    request.pilot.as_ref(),
                    self.skill_index.all_skills().count(),
                    request.columns.as_deref().filter(|_| {
                        matches!(request.metrics, LocalFitMetrics::Fitting)
                            && !settings.factor_reload
                            && settings.spool.is_none()
                    }),
                )?;
                row_to_variant = Some(sweep.order);
                pilots = sweep.pilots;
                Box::new(
                    sweep
                        .fits
                        .map(|fit| Candidate::shared_pilot(Ok(FitInput::inline(fit)))),
                )
            }
        };
        // Rows cycle through the same pilots. Validate and prepare each
        // common scenario once, independent of the order workers finish.
        let batch = |pilot| Batch {
            pilot,
            settings,
            metrics: request.metrics,
            columns: request.columns.as_deref(),
            scheduled: OnceLock::new(),
            unknown_skill: OnceLock::new(),
        };
        let batches = match &pilots {
            Some(pilots) => pilots.iter().map(|p| batch(Some(p))).collect(),
            None => vec![batch(request.pilot.as_ref())],
        };
        let variants = self.local_rows(candidates, &batches, cancellation).await?;
        Ok(LocalEvaluationResult {
            pilot: request.pilot,
            pilots,
            implementation: Implementation {
                coverage: "guarded local fitting families",
                validation_status: "qualified maintained family cases including Thanatos fighter mobility and reload",
                ..implementation()
            },
            settings,
            columns: request.columns,
            row_to_variant,
            variants,
        })
    }

    async fn local_rows(
        &self,
        candidates: impl ExactSizeIterator<Item = Candidate>,
        batches: &[Batch<'_>],
        cancellation: &CancellationToken,
    ) -> Result<Vec<LocalVariant>, Issue> {
        let alone = self.comparisons.available_permits() == super::MAX_COMPARISONS - 1;
        let plans = candidates.enumerate().map(|(index, row)| {
            self.plan_local(index, row, &batches[index % batches.len()], cancellation)
        });
        let result = self.scheduler.local_rows(plans, alone, cancellation).await;
        check_batch(cancellation)?;
        result
    }

    fn plan_local<'a>(
        &'a self,
        index: usize,
        candidate: Candidate,
        batch: &'a Batch<'_>,
        cancellation: &CancellationToken,
    ) -> Result<Plan<impl FnOnce(Measured) -> LocalVariant + 'a>, Issue> {
        check_batch(cancellation)?;
        let Candidate {
            pilot,
            target_hp,
            system_security,
            pilot_security,
            incoming_damage_weights,
            source,
            input,
        } = candidate;
        let Batch {
            settings,
            metrics,
            columns,
            ..
        } = *batch;
        let effective = pilot
            .as_ref()
            .or(batch.pilot)
            .expect("checked batch pilots");
        let failed = |pilot, issue| {
            Ok(Plan::Rejected(Box::new(LocalVariant::Failed {
                index,
                pilot,
                source,
                issue,
            })))
        };
        let targeting = matches!(metrics, LocalFitMetrics::Targeting);
        let structure_service = matches!(metrics, LocalFitMetrics::StructureService);
        let outgoing = matches!(metrics, LocalFitMetrics::OutgoingRepairs);
        let bay_survival = matches!(metrics, LocalFitMetrics::BaySurvival);
        let FitInput {
            mut fit,
            known_hash,
            stored_security,
            stored_pilot_security,
            reactive_armor_pattern,
        } = match input {
            Ok(input) => input,
            Err(issue) => return failed(pilot, issue),
        };
        if settings.spool.is_some()
            && !outgoing
            && (!matches!(metrics, LocalFitMetrics::Fitting)
                || !crate::refine_scenario::has_vedmak_disintegrator(&fit))
        {
            return failed(
                pilot,
                Issue::new(
                    "unsupported_spool",
                    "spool",
                    "Use fit-wide spool with Vedmak fitting metrics or outgoing_repairs.",
                    false,
                ),
            );
        }
        let explicit_security = system_security.and_then(|security| security.0);
        let pilot_security = match pilot_security::resolve(
            fit.ship_type_id,
            metrics,
            stored_pilot_security,
            pilot_security,
        ) {
            Ok(resolved) => resolved,
            Err(issue) => {
                return failed(pilot, issue);
            }
        };
        let rupture_fitting =
            matches!(metrics, LocalFitMetrics::Fitting) && refine_data::rupture::applies(&fit);
        let cyclone_repair = matches!(metrics, LocalFitMetrics::ShieldRepair)
            && fit.ship_type_id == crate::refine_tank::CYCLONE;
        if bay_survival
            && let Err(issue) = check_bay_survival(
                &fit,
                effective,
                system_security,
                settings.factor_reload,
                incoming_damage_weights,
            )
        {
            return failed(pilot, issue);
        }
        if reactive_armor_pattern.is_some() && !rupture_fitting {
            return failed(pilot, reactive_armor_pattern_scope());
        }
        if !targeting
            && !matches!(metrics, LocalFitMetrics::Activation)
            && (explicit_security.is_some()
                || (rupture_fitting || structure_service || outgoing) && system_security.is_some())
        {
            return failed(
                pilot,
                Issue::new(
                    "unsupported_system_security",
                    "system_security",
                    "Use system_security for a qualified activation or targeting comparison.",
                    false,
                ),
            );
        }
        if target_hp.is_some() && !matches!(metrics, LocalFitMetrics::Fitting) {
            return failed(
                pilot,
                Issue::new(
                    "unsupported_target_hp",
                    "target_hp",
                    "Use fitting metrics for the qualified Tholos target comparison.",
                    false,
                ),
            );
        }
        if incoming_damage_weights.is_some() && !rupture_fitting && !bay_survival && !cyclone_repair
        {
            return failed(
                pilot,
                Issue::new(
                    "unsupported_damage_pattern",
                    "incoming_damage_weights",
                    "Use incoming damage weights for qualified Rupture fitting, Cyclone shield repair or bay_survival.",
                    false,
                ),
            );
        }
        if settings.factor_reload
            && !outgoing
            && fit.ship_type_id != refine_fighters::THANATOS
            && !(matches!(
                metrics,
                LocalFitMetrics::ShieldRepair | LocalFitMetrics::Fitting
            ) && refine_data::golem::applies(&fit))
            && !cyclone_repair
        {
            return failed(
                pilot,
                Issue::new(
                    "unsupported_reload",
                    "factor_reload",
                    "Reload factoring supports qualified Thanatos fits, Golem fitting and shield repair, Cyclone shield repair and ancillary Basilisk outgoing repairs.",
                    false,
                ),
            );
        }
        if !targeting && !structure_service && fit.modules.iter().any(|m| m.type_id == 2404) {
            return failed(
                pilot,
                Issue::new(
                    "unsupported_graph_fit",
                    "fit.modules",
                    "Light Missile Launcher II is supported only by an EFT-imported Application Profile fit.",
                    false,
                ),
            );
        }
        let unknown_skill = || {
            effective
                .skill_levels
                .keys()
                .find(|&&id| !self.skill_index.contains(id))
                .copied()
        };
        if matches!(metrics, LocalFitMetrics::Propulsion)
            && let Some(id) = if pilot.is_none() {
                *batch.unknown_skill.get_or_init(unknown_skill)
            } else {
                unknown_skill()
            }
        {
            return failed(
                pilot,
                Issue::new(
                    "unsupported_skill",
                    format!("scenario.pilot.skill_levels.{id}"),
                    format!("Skill {id} is outside the pinned Pyfa catalog"),
                    false,
                ),
            );
        }
        let mut roll_diagnostics = Vec::new();
        if source.is_none()
            && fit.drones.iter().any(|stack| stack.mutation.is_some())
            && let Err(issue) = mutated_drone::normalize_input(
                self.drone_rolls,
                Arc::make_mut(&mut fit),
                &mut roll_diagnostics,
            )
        {
            return failed(pilot, issue);
        }
        let fit_hash = match known_hash {
            Some(hash) => hash,
            None => content_hash(fit.as_ref(), "fit")?.into(),
        };
        let damage_pattern = incoming_damage_weights.unwrap_or(settings.incoming_damage_weights);
        let adaptation_override = reactive_armor_pattern.filter(|&pattern| {
            fit.modules.first().and_then(|module| module.state) != Some(ModuleState::Online)
                && pattern.adaptation_weights() != Some(damage_pattern)
        });
        let structure_security =
            StructureSecurity::new(system_security.map_or(stored_security, |security| security.0));
        let schedule = || {
            let mut scenario = settings.scenario(effective.clone());
            scenario.target_hp = target_hp;
            scenario.damage_pattern = damage_pattern;
            if targeting {
                scenario.system_security = structure_security.effective;
            } else if let Some(security) = explicit_security {
                scenario.system_security = security;
            }
            scheduler::ScheduledPilot::local(
                &fit,
                scenario,
                metrics,
                scheduler::LocalAdjustments {
                    reactive_armor_pattern: adaptation_override,
                    pilot_security: pilot_security.as_ref().map(|status| {
                        refine_core::FitSecStatus::from_f64_clamped(status.effective)
                    }),
                },
            )
        };
        // Reuse the immutable scenario and its digest for the common case.
        // Targeting inherits security and Cyclone normalizes its damage weights.
        let scheduled = if pilot.is_none()
            && target_hp.is_none()
            && incoming_damage_weights.is_none()
            && explicit_security.is_none()
            && !targeting
            && !cyclone_repair
            && adaptation_override.is_none()
            && pilot_security.is_none()
        {
            batch.scheduled.get_or_init(schedule).clone()
        } else {
            schedule()
        }?;
        let job = scheduler::LocalJob {
            fit: fit.clone(),
            content_key: fit_hash,
            pilot: scheduled,
        };
        Ok(Plan::Ready(job, move |outcome: Measured| match outcome {
            Ok(result) => {
                let (metrics, mut fitting_diagnostics) = match result.as_ref() {
                    ComparisonMetrics::Mining(metrics) => {
                        (LocalMetrics::Mining(metrics.clone()), Vec::new())
                    }
                    ComparisonMetrics::Activation(metrics) => {
                        (LocalMetrics::Activation(metrics.clone()), Vec::new())
                    }
                    ComparisonMetrics::StructureTargeting(stats) => (
                        LocalMetrics::Targeting {
                            system_security: structure_security,
                            stats: stats.clone(),
                        },
                        Vec::new(),
                    ),
                    ComparisonMetrics::StructureService(metrics) => {
                        (LocalMetrics::StructureService(metrics.clone()), Vec::new())
                    }
                    ComparisonMetrics::OutgoingRepairs(metrics) => {
                        (LocalMetrics::OutgoingRepairs(metrics.clone()), Vec::new())
                    }
                    ComparisonMetrics::BaySurvival(metrics) => {
                        (LocalMetrics::BaySurvival(metrics.clone()), Vec::new())
                    }
                    _ => {
                        let metrics = fitting_metrics(&result);
                        let mutation_clips = (source.is_none()
                            && fit.ship_type_id == refine_data::KESTREL)
                            .then(|| {
                                fit.modules
                                    .iter()
                                    .enumerate()
                                    .filter_map(|(index, module)| {
                                        let clip = crate::refine_scrambler::observe_clip(
                                            module.mutation.as_ref()?,
                                            self.scrambler_bounds,
                                        )?;
                                        Some(mutation_clamp_issue(
                                            &format!("fit.modules[{index}].mutation"),
                                            clip,
                                        ))
                                    })
                            })
                            .into_iter()
                            .flatten();
                        let diagnostics = drone_stacks::bandwidth_issue(&fit, metrics, || {
                            "fit.drones[0].active_quantity".into()
                        })
                        .into_iter()
                        .chain(fighter_light_slots_issue(&fit, metrics, || {
                            "fit.fighters".into()
                        }))
                        .chain(powergrid_limits::diagnostic(&fit, metrics))
                        .chain(mutation_clips)
                        .collect();
                        // Project after validation and calculation. A later full request can
                        // reuse the same result, including data omitted from this response.
                        let view = match columns {
                            Some(columns) => LocalMetrics::Columns {
                                values: columns.iter().map(|c| c.value(metrics)).collect(),
                                missing_skills: metrics.missing_skills.clone(),
                                fitting_issues: metrics.fitting_issues.clone(),
                            },
                            None => LocalMetrics::Fitting(Arc::clone(&result)),
                        };
                        (view, diagnostics)
                    }
                };
                fitting_diagnostics.extend(roll_diagnostics);
                LocalVariant::Complete {
                    index,
                    pilot,
                    source,
                    pilot_security,
                    incoming_damage_weights: match result.as_ref() {
                        ComparisonMetrics::Fitting(fit) if fit.armor_resonance.is_some() => {
                            Some(damage_pattern)
                        }
                        ComparisonMetrics::BaySurvival(_) => Some(damage_pattern),
                        _ if cyclone_repair => incoming_damage_weights,
                        _ => None,
                    },
                    reactive_armor_pattern: rupture_fitting
                        .then(|| reactive_armor_pattern.unwrap_or_default()),
                    metrics,
                    fitting_diagnostics,
                }
            }
            Err(mut issue) => {
                if issue.field == "scenario.damage_pattern" {
                    issue.field = "incoming_damage_weights".into();
                }
                if settings.factor_reload
                    && let Some(field) = issue
                        .field
                        .strip_prefix("scenario.")
                        .filter(|field| field.starts_with("pilot."))
                {
                    issue.field = field.into();
                }
                LocalVariant::Failed {
                    index,
                    pilot,
                    source,
                    issue,
                }
            }
        }))
    }
}
