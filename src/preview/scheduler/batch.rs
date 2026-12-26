//! Admit groups of ready candidates using one lock. A single completion
//! stream lets any result release space for the next candidate.

use std::{collections::HashMap, sync::Arc};
use tokio::sync::{Semaphore, SemaphorePermit, mpsc};
use tokio_util::sync::CancellationToken;

use super::{
    ComparisonMetrics, ComparisonRequest, Delivery, Issue, Key, MetricKey, Policy, Product,
    ScheduledPilot, Scheduler, State, Ticket, Waiter, cancelled,
};
use crate::{
    Fit,
    preview::{LocalVariant, MAX_COMPARISONS},
};

// Leave room in the shared queue for other comparisons to make progress.
pub(super) const WINDOW: usize = super::MAX_EVALUATIONS / 2;

// Reserve a first row for every comparison. Local, revision, fleet and
// multi-view batches share only the remaining slots. The queue still
// accounts separately for jobs finishing after cancellation.
pub(super) const SPARE_ROWS: usize = super::MAX_EVALUATIONS - MAX_COMPARISONS;

pub(in crate::preview) struct Window<'a> {
    comparisons: &'a Semaphore,
    spare: &'a Semaphore,
    held: SemaphorePermit<'a>,
}

impl Window<'_> {
    // Return surplus as the batch drains. On each refill,
    // revisit the fair share as other calls come and go.
    pub(in crate::preview) fn refill(&mut self, pending: usize, limit: usize) -> usize {
        let active = (MAX_COMPARISONS - self.comparisons.available_permits()).max(1);
        let goal = (SPARE_ROWS / active)
            .min(limit.saturating_sub(1))
            .max(pending.saturating_sub(1));
        let held = self.held.num_permits();
        if goal < held {
            drop(self.held.split(held - goal));
        } else if goal > held {
            let take = (goal - held).min(self.spare.available_permits());
            if take != 0
                && let Ok(more) = self.spare.try_acquire_many(take as u32)
            {
                self.held.merge(more);
            }
        }
        self.held.num_permits() + 1
    }

    // With just one slow row in flight we might never get a completion to
    // trigger a refill. Also wake when another comparison returns a slot.
    pub(in crate::preview) async fn borrow_second_slot(&mut self) {
        let slot = self.spare.acquire().await.expect("open row budget");
        self.held.merge(slot);
    }
}

pub(in crate::preview) enum LocalPlan<F> {
    Rejected(Box<LocalVariant>),
    Ready(LocalJob, F),
}

pub(in crate::preview) struct LocalJob {
    pub(in crate::preview) fit: Arc<Fit>,
    pub(in crate::preview) content_key: [u8; 32],
    pub(in crate::preview) pilot: ScheduledPilot,
}

fn fit(value: Product) -> Arc<ComparisonMetrics> {
    let Product::Fit(metrics) = value else {
        unreachable!("a local calculation returns fit metrics")
    };
    metrics
}

impl Scheduler {
    pub(in crate::preview) fn batch_window<'a>(&'a self, comparisons: &'a Semaphore) -> Window<'a> {
        Window {
            comparisons,
            spare: &self.spare_rows,
            held: self
                .spare_rows
                .try_acquire_many(0)
                .expect("open row budget"),
        }
    }

    fn admit_local(
        &self,
        state: &mut State,
        job: LocalJob,
        reply: impl FnOnce() -> Delivery,
    ) -> (Ticket<()>, bool) {
        let LocalJob {
            fit,
            content_key,
            pilot,
        } = job;
        let key = Key::Fit(
            content_key,
            pilot.key(),
            pilot.local_metrics().unwrap_or(MetricKey::Fitting),
        );
        let work = self.shared.work.clone();
        let (_, ticket, launch) = self.admit(
            state,
            key,
            Policy::Exact,
            move |cancel| work(&fit, pilot, ComparisonRequest::Fitting, None, cancel),
            || (reply(), ()),
        );
        (ticket, launch)
    }

    pub(in crate::preview) async fn local_rows<F>(
        &self,
        mut candidates: impl ExactSizeIterator<Item = Result<LocalPlan<F>, Issue>>,
        comparisons: &Semaphore,
        cancel: &CancellationToken,
    ) -> Result<Vec<LocalVariant>, Issue>
    where
        F: FnOnce(Result<Arc<ComparisonMetrics>, Issue>) -> LocalVariant,
    {
        let count = candidates.len();
        let mut slots = self.batch_window(comparisons);
        let _workers = (count > WINDOW).then(|| self.batch_workers());
        let mut rows = Vec::with_capacity(count);
        let (tx, mut rx) = mpsc::channel(count.clamp(1, WINDOW));
        let mut pending: HashMap<usize, (Waiter, F)> = HashMap::new();
        let mut complete = Vec::new();
        let mut replies = Vec::new();
        let mut jobs = Vec::new();
        loop {
            if cancel.is_cancelled() {
                return Err(cancelled());
            }
            let remaining = count - rows.len() + pending.len();
            let window = slots.refill(pending.len(), remaining.min(WINDOW));
            while rows.len() < count && pending.len() + jobs.len() < window {
                match candidates.next().expect("checked candidate count")? {
                    LocalPlan::Rejected(row) => rows.push(Some(*row)),
                    LocalPlan::Ready(job, finish) => {
                        jobs.push((rows.len(), job, finish));
                        rows.push(None);
                    }
                }
            }
            if !jobs.is_empty() {
                let mut launches = 0;
                {
                    let mut state = self.shared.state.lock().unwrap();
                    for (index, job, finish) in jobs.drain(..) {
                        let (ticket, launch) = self
                            .admit_local(&mut state, job, || Delivery::Batch(index, tx.clone()));
                        launches += usize::from(launch);
                        match ticket {
                            Ticket::Ready(result) => complete.push((index, finish, result)),
                            Ticket::Pending(waiter, ()) => {
                                pending.insert(index, (waiter, finish));
                            }
                        }
                    }
                }
                for _ in 0..launches {
                    self.launch();
                }
                for (index, finish, result) in complete.drain(..) {
                    rows[index] = Some(finish(result.map(fit)));
                }
            }
            if rows.len() < count && pending.len() < window {
                continue;
            }
            if pending.is_empty() {
                break;
            }
            tokio::select! {
                _ = cancel.cancelled() => return Err(cancelled()),
                _ = rx.recv_many(&mut replies, window) => {}
                _ = slots.borrow_second_slot(), if window == 1 && rows.len() < count => continue,
            }
            for (index, outcome) in replies.drain(..) {
                let (mut waiter, finish) = pending.remove(&index).expect("pending candidate");
                waiter.delivered = true;
                rows[index] = Some(finish(outcome.map(fit).map_err(Issue::from)));
            }
        }
        Ok(rows
            .into_iter()
            .map(|row| row.expect("every candidate finished"))
            .collect())
    }
}
