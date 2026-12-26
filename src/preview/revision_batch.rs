//! Schedule comparisons against the immutable revisions captured by Preview.
//! A bad revision or pilot fails its own row. Cancellation stops the whole batch.

use std::sync::Arc;

use futures_util::{TryStreamExt, stream::FuturesUnordered};
use tokio_util::sync::CancellationToken;

use super::{
    ComparisonRequest, EvaluateFits, Issue, MAX_VARIANTS, PilotPreset, Preview, Revision,
    RevisionSource, Variant, projected_targeting, unknown_revision,
};

struct Comparison<'a> {
    preview: &'a Preview,
    metrics: &'a ComparisonRequest,
    fighter_target: Option<&'a Revision>,
    cancel: &'a CancellationToken,
}

impl Preview {
    /// Refill on any completion, even when the first input is slow.
    /// Cancellation drops the waiters and returns spare queue slots.
    pub(super) async fn ordered_variants<T, F: Future<Output = Result<T, Issue>>>(
        &self,
        pending: impl Iterator<Item = F>,
    ) -> Result<Vec<T>, Issue> {
        let mut window = self.scheduler.batch_window(&self.comparisons);
        let mut results = Vec::with_capacity(pending.size_hint().0);
        async fn indexed<T>(
            (i, future): (usize, impl Future<Output = Result<T, Issue>>),
        ) -> Result<(usize, T), Issue> {
            future.await.map(|row| (i, row))
        }
        let mut jobs = pending.enumerate().fuse();
        let mut ready = FuturesUnordered::new();
        loop {
            let limit = jobs
                .size_hint()
                .1
                .unwrap_or(MAX_VARIANTS)
                .saturating_add(ready.len());
            let capacity = window.refill(ready.len(), limit.min(MAX_VARIANTS));
            for job in jobs.by_ref().take(capacity - ready.len()) {
                ready.push(indexed(job));
            }
            let next = tokio::select! {
                next = ready.try_next() => next?,
                _ = window.borrow_second_slot(), if capacity == 1 && limit > 1 => continue,
            };
            let Some((i, row)) = next else {
                break;
            };
            results.resize_with(results.len().max(i + 1), || None);
            results[i] = Some(row);
        }
        Ok(results
            .into_iter()
            .map(|row| row.expect("every row completed"))
            .collect())
    }

    pub(super) async fn measure(
        &self,
        input: &Revision,
        pilot: PilotPreset,
        metrics: &ComparisonRequest,
        cancel: &CancellationToken,
    ) -> Result<Variant, Issue> {
        let comparison = Comparison {
            preview: self,
            metrics,
            fighter_target: None,
            cancel,
        };
        comparison.evaluate(input, 0, pilot).await
    }

    pub(super) async fn compare_revisions(
        &self,
        request: &EvaluateFits,
        revisions: &[Option<Arc<Revision>>],
        fighter_target: Option<&Revision>,
        cancel: &CancellationToken,
    ) -> Result<Vec<Variant>, Issue> {
        let batch = Comparison {
            preview: self,
            metrics: &request.metrics,
            fighter_target,
            cancel,
        };
        let pilots = &request.pilots;
        let pair = |position: usize| {
            (
                request.revisions[position / pilots.len()],
                pilots[position % pilots.len()],
            )
        };
        let mut repeats = Vec::new();
        let pending = (0..revisions.len() * pilots.len()).filter_map(|position| {
            let index = position / pilots.len();
            let input = revisions[index].as_deref();
            let (revision, pilot) = pair(position);
            // Missing revisions carry their own input index in the error path.
            if input.is_some()
                && let Some(first) = (0..position).find(|&p| pair(p) == (revision, pilot))
            {
                repeats.push((position, first));
                return None;
            }
            Some(batch.row(index, revision, input, pilot))
        });
        let mut rows = self.ordered_variants(pending).await?;
        // Insert repeats in input order so each first occurrence is already
        // at its original position. Large rendered metrics stay shared by Arc.
        for (position, first) in repeats {
            rows.insert(position, rows[first].clone());
        }
        Ok(rows)
    }
}

impl Comparison<'_> {
    fn check_cancelled(&self) -> Result<(), Issue> {
        if self.cancel.is_cancelled() {
            return Err(Issue::new(
                "cancelled",
                "revisions",
                "Comparison cancelled.",
                true,
            ));
        }
        Ok(())
    }

    async fn row(
        &self,
        index: usize,
        revision: u64,
        input: Option<&Revision>,
        pilot: PilotPreset,
    ) -> Result<Variant, Issue> {
        self.check_cancelled()?;
        let outcome = match input {
            Some(input) => self.evaluate(input, revision, pilot).await,
            None => Err(unknown_revision(format!("revisions[{index}]"), revision)),
        };
        self.check_cancelled()?;
        Ok(outcome.unwrap_or_else(|issue| Variant::Failed {
            revision,
            pilot,
            issue,
        }))
    }

    async fn evaluate(
        &self,
        input: &Revision,
        revision: u64,
        pilot: PilotPreset,
    ) -> Result<Variant, Issue> {
        use ComparisonRequest as Request;

        let fighters = input.is_typed_thanatos() || !input.fit.fighters.is_empty();
        if fighters && matches!(self.metrics, Request::Fitting) {
            let settings = super::LOCAL_SETTINGS;
            let scenario = pilot.known_scenario(settings).ok_or_else(|| {
                Issue::new(
                    "missing_captured_pilot",
                    "pilots",
                    "Select a captured fit revision to use its pilot.",
                    false,
                )
            })?;
            let fit = self
                .preview
                .local_preset(input, scenario.pilot, self.cancel)
                .await?;
            return Ok(Variant::Complete {
                revision,
                pilot,
                metrics: fit.metrics,
                fitting_diagnostics: fit.fitting_diagnostics,
                settings: Some(settings),
                saved_pilot_revision: None,
                profiles: None,
                pilot_security: None,
            });
        }
        if fighters
            && !(input.is_typed_thanatos()
                && matches!(self.metrics, Request::FighterRangeGraph(..)))
        {
            return Err(Issue::new(
                "unsupported_fighter_comparison",
                "revision",
                "Choose fitting with an All 5 pilot for this revision.",
                false,
            ));
        }
        if matches!(
            self.metrics,
            Request::BoosterEffects | Request::FittedBoosterEffects
        ) && input.has_captured_context()
        {
            return Err(Issue::new(
                "unsupported_booster_revision",
                "revision",
                "Use the example Kestrel or Merlin from describe_environment.capacitor in this workspace for booster effects.",
                false,
            ));
        }
        if matches!(self.metrics, Request::TargetDamageGraph(..))
            && !matches!(input.source, RevisionSource::Typed)
        {
            return Err(Issue::new(
                "unsupported_graph_revision",
                "revision",
                "Use a typed Ishtar, Stormbringer or Vedmak revision.",
                false,
            ));
        }

        let (scheduled, saved_pilot_revision) = input.pilot(pilot, Some(self.metrics))?;
        let (requested, profiles) = input.resolve_profiles(self.metrics.clone())?;
        let metrics = match requested {
            Request::ShieldRepair => {
                self.preview
                    .evaluate_saved_shield_repair(input, scheduled, self.cancel)
                    .await
            }
            Request::Propulsion => {
                self.preview
                    .evaluate_saved_propulsion(input, scheduled, self.cancel)
                    .await
            }
            Request::FighterRangeGraph(fighter_range_graph) => {
                self.preview
                    .evaluate_fighter_graph(
                        input,
                        self.fighter_target,
                        scheduled,
                        fighter_range_graph,
                        self.cancel,
                    )
                    .await
            }
            requested => {
                let owned_modules = matches!(
                    requested,
                    Request::RevisionIncomingTargeting {}
                        | Request::RevisionIncomingRepair { .. }
                        | Request::Bombing(_)
                )
                .then(|| projected_targeting::calculation(&input.projected_modules));
                self.preview
                    .scheduler
                    .evaluate_with_projections(
                        input.fit.clone(),
                        input.content_hash,
                        scheduled,
                        requested,
                        owned_modules,
                        self.cancel,
                    )
                    .await
            }
        }?;
        let settings = matches!(self.metrics, Request::Fitting | Request::Propulsion)
            .then(|| input.fitting_settings(pilot));
        Ok(Variant::Complete {
            revision,
            pilot,
            metrics,
            fitting_diagnostics: Vec::new(),
            pilot_security: input.pacifier_status(),
            settings,
            saved_pilot_revision,
            profiles: profiles.map(Box::new),
        })
    }
}
