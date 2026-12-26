//! Admit groups of ready candidates using one lock. A single completion
//! stream lets any result release space for the next candidate.

use std::{collections::HashMap, sync::Arc};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::{
    ComparisonMetrics, ComparisonRequest, Delivery, Issue, Key, MetricKey, Policy, Product,
    ScheduledPilot, Scheduler, State, Ticket, Waiter, cancelled,
};
use crate::{Fit, preview::LocalVariant};

// Leave room in the shared queue for other comparisons to make progress.
pub(super) const WINDOW: usize = super::MAX_EVALUATIONS / 2;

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
        alone: bool,
        cancel: &CancellationToken,
    ) -> Result<Vec<LocalVariant>, Issue>
    where
        F: FnOnce(Result<Arc<ComparisonMetrics>, Issue>) -> LocalVariant,
    {
        let count = candidates.len();
        let window = if alone { WINDOW } else { 1 };
        let _workers = (count > window).then(|| self.batch_workers());
        let mut rows = Vec::with_capacity(count);
        let (tx, mut rx) = mpsc::channel(window);
        let mut pending: HashMap<usize, (Waiter, F)> = HashMap::new();
        let mut complete = Vec::new();
        let mut replies = Vec::new();
        let mut jobs = Vec::new();
        loop {
            if cancel.is_cancelled() {
                return Err(cancelled());
            }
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
