//! Background push batch execution and panic/cancellation guards.

use std::sync::Arc;

use super::types::ReviewId;
use crate::mcp::esi::Esi;

pub(super) struct PushExchangeGuard<'a> {
    pub esi: &'a Esi,
    pub review_id: ReviewId,
}

impl Drop for PushExchangeGuard<'_> {
    fn drop(&mut self) {
        if let Some(push) = &self.esi.push {
            push.abort_exchange(self.review_id);
        }
    }
}

struct WorkerGuard {
    esi: Arc<Esi>,
    review_id: ReviewId,
    active: bool,
}

impl Drop for WorkerGuard {
    fn drop(&mut self) {
        if self.active
            && let Some(push) = &self.esi.push
        {
            push.abort_worker(self.review_id);
        }
    }
}

impl Esi {
    pub(super) async fn run_push_batch(self: Arc<Self>, review_id: ReviewId) {
        let Some(push) = self.push.clone() else {
            return;
        };
        let mut guard = WorkerGuard {
            esi: self.clone(),
            review_id,
            active: true,
        };
        loop {
            let next_job = {
                let Ok(store) = self.store() else {
                    break;
                };
                push.next_dispatch_job(&store, review_id)
            };
            let Some(job) = next_job else {
                guard.active = false;
                return;
            };
            let reply = self
                .provider
                .post_fitting(job.character_id, job.access_token.as_str(), &job.body)
                .await;
            drop(job.access_token);
            drop(job.body);
            let keep_going = {
                let Ok(store) = self.store() else {
                    break;
                };
                push.record_dispatch_reply(&store, review_id, job.entry_idx, reply)
            };
            if !keep_going {
                guard.active = false;
                return;
            }
        }
    }
}
