use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock},
};

use tokio::sync::{Semaphore, watch};
use tokio_util::sync::CancellationToken;

use super::model::{Issue, PilotPreset};
use crate::{Evaluation, EvaluationEngine, EvaluationError, Fit, RefineEvaluator, Scenario};

// These bounds include work that has lost all waiters but is still running.
pub(super) const MAX_EVALUATIONS: usize = 32;
pub(super) const MAX_WORKERS: usize = 2;
pub(super) const MAX_CACHED_RESULTS: usize = 64;

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
enum ScenarioKey {
    Preset(PilotPreset),
    Saved([u8; 32]),
    Local([u8; 32]),
}

pub(super) enum ScheduledPilot {
    Preset(PilotPreset),
    Local {
        scenario: Arc<Scenario>,
        scenario_hash: [u8; 32],
    },
    Saved {
        scenario: Arc<Scenario>,
        scenario_hash: [u8; 32],
    },
}

impl ScheduledPilot {
    fn key(&self) -> ScenarioKey {
        match self {
            Self::Preset(pilot) => ScenarioKey::Preset(*pilot),
            Self::Saved { scenario_hash, .. } => ScenarioKey::Saved(*scenario_hash),
            Self::Local { scenario_hash, .. } => ScenarioKey::Local(*scenario_hash),
        }
    }
}

type Key = ([u8; 32], ScenarioKey);
type Outcome = Result<Arc<Evaluation>, EvaluationError>;
type Work = dyn Fn(&Fit, ScheduledPilot) -> Outcome + Send + Sync;

// Only successful initialization is retained. The mutex makes attempts single-flight.
struct RetryInit<T> {
    value: OnceLock<T>,
    lock: Mutex<()>,
}

impl<T> RetryInit<T> {
    fn new() -> Self {
        Self {
            value: OnceLock::new(),
            lock: Mutex::new(()),
        }
    }

    fn get_or_try_init(&self, init: impl FnOnce() -> Result<T, String>) -> Result<&T, String> {
        if let Some(value) = self.value.get() {
            return Ok(value);
        }
        let _guard = self
            .lock
            .lock()
            .map_err(|_| "Local evaluator initialization lock is unavailable.".to_string())?;
        if let Some(value) = self.value.get() {
            return Ok(value);
        }
        let value = init()?;
        Ok(self.value.get_or_init(|| value))
    }
}

struct Entry {
    cancel: CancellationToken,
    result: watch::Sender<Option<Outcome>>,
}

struct State {
    entries: HashMap<Key, (Arc<Entry>, usize)>,
    outstanding: usize,
    cache: VecDeque<(Key, Arc<Evaluation>)>,
}

struct Shared {
    state: Mutex<State>,
    workers: Arc<Semaphore>,
    work: Arc<Work>,
}

pub(super) struct Scheduler {
    shared: Arc<Shared>,
}

impl Scheduler {
    pub(super) fn new(engine: RefineEvaluator, db_path: PathBuf) -> Self {
        let local = RetryInit::new();
        Self::with_work(move |fit, pilot| {
            let result = match pilot {
                ScheduledPilot::Preset(pilot) => {
                    let scenario = pilot.known_scenario().ok_or_else(|| {
                        EvaluationError::new(
                            "missing_captured_pilot",
                            "pilots",
                            "Capture a saved pilot first.",
                        )
                    })?;
                    engine.evaluate(fit, &scenario)
                }
                ScheduledPilot::Saved { scenario, .. } => engine.evaluate_captured(fit, &scenario),
                ScheduledPilot::Local { scenario, .. } => {
                    match local.get_or_try_init(|| {
                        RefineEvaluator::open_local(&db_path).map_err(|error| error.to_string())
                    }) {
                        Ok(evaluator) => evaluator.evaluate(fit, &scenario),
                        Err(error) => Err(EvaluationError::new(
                            "local_engine_unavailable",
                            "evaluation",
                            error,
                        )),
                    }
                }
            };
            result.map(Arc::new)
        })
    }

    fn with_work(work: impl Fn(&Fit, ScheduledPilot) -> Outcome + Send + Sync + 'static) -> Self {
        Self {
            shared: Arc::new(Shared {
                state: Mutex::new(State {
                    entries: HashMap::new(),
                    outstanding: 0,
                    cache: VecDeque::new(),
                }),
                workers: Arc::new(Semaphore::new(MAX_WORKERS)),
                work: Arc::new(work),
            }),
        }
    }

    pub(super) async fn evaluate(
        &self,
        fit: Arc<Fit>,
        content_key: [u8; 32],
        pilot: ScheduledPilot,
        request: &CancellationToken,
    ) -> Result<Arc<Evaluation>, Issue> {
        if request.is_cancelled() {
            return Err(cancelled());
        }
        let key = (content_key, pilot.key());
        let (entry, mut receiver, start) = {
            let mut state = self.shared.state.lock().unwrap();
            if let Some(index) = state.cache.iter().position(|(cached, _)| *cached == key) {
                let item = state.cache.remove(index).unwrap();
                let result = item.1.clone();
                state.cache.push_back(item);
                return Ok(result);
            }
            if let Some((entry, waiters)) = state.entries.get_mut(&key) {
                *waiters += 1;
                (entry.clone(), entry.result.subscribe(), false)
            } else {
                if state.outstanding >= MAX_EVALUATIONS {
                    return Err(Issue::new(
                        "resource_limit",
                        "evaluation",
                        "The evaluation queue is full. Retry after work finishes.",
                        true,
                    ));
                }
                let (sender, receiver) = watch::channel(None);
                let entry = Arc::new(Entry {
                    cancel: CancellationToken::new(),
                    result: sender,
                });
                state.entries.insert(key, (entry.clone(), 1));
                state.outstanding += 1;
                (entry, receiver, true)
            }
        };
        let _waiter = Waiter {
            shared: self.shared.clone(),
            key,
            entry: entry.clone(),
        };
        if start {
            let shared = self.shared.clone();
            let job_entry = entry.clone();
            tokio::spawn(async move {
                let permit = tokio::select! {
                    biased;
                    _ = job_entry.cancel.cancelled() => None,
                    permit = shared.workers.clone().acquire_owned() => permit.ok(),
                };
                let result = if let Some(permit) = permit {
                    if job_entry.cancel.is_cancelled() {
                        None
                    } else {
                        let work = shared.work.clone();
                        let cancellation = job_entry.cancel.clone();
                        let result = tokio::task::spawn_blocking(move || {
                            let _permit = permit;
                            (!cancellation.is_cancelled()).then(|| work(&fit, pilot))
                        })
                        .await;
                        result.unwrap_or_else(|error| {
                            Some(Err(EvaluationError::new(
                                "evaluation_failed",
                                "evaluation",
                                format!("Evaluation worker failed. {error}"),
                            )))
                        })
                    }
                } else {
                    None
                };
                let mut state = shared.state.lock().unwrap();
                state.outstanding -= 1;
                let owns = state
                    .entries
                    .get(&key)
                    .is_some_and(|(current, _)| Arc::ptr_eq(current, &job_entry));
                if owns {
                    state.entries.remove(&key);
                    if let Some(result) = result {
                        if let Ok(value) = &result {
                            state.cache.push_back((key, value.clone()));
                            if state.cache.len() > MAX_CACHED_RESULTS {
                                state.cache.pop_front();
                            }
                        }
                        job_entry.result.send_replace(Some(result));
                    }
                }
            });
        }
        loop {
            tokio::select! {
                biased;
                _ = request.cancelled() => return Err(cancelled()),
                changed = receiver.changed() => {
                    if changed.is_err() {
                        return Err(Issue::new("evaluation_failed", "evaluation", "The evaluation worker stopped.", true));
                    }
                    if let Some(result) = receiver.borrow_and_update().clone() {
                        return result.map_err(Issue::from);
                    }
                }
            }
        }
    }
}

fn cancelled() -> Issue {
    Issue::new(
        "cancelled",
        "evaluation",
        "The evaluation request was cancelled.",
        true,
    )
}

// Also detaches a waiter when its future is dropped by the transport.
struct Waiter {
    shared: Arc<Shared>,
    key: Key,
    entry: Arc<Entry>,
}

impl Drop for Waiter {
    fn drop(&mut self) {
        let mut state = self.shared.state.lock().unwrap();
        if let Some((entry, waiters)) = state.entries.get_mut(&self.key)
            && Arc::ptr_eq(entry, &self.entry)
        {
            *waiters -= 1;
            if *waiters == 0 {
                state.entries.remove(&self.key);
                self.entry.cancel.cancel();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Damage;
    use std::sync::{
        Condvar,
        atomic::{AtomicUsize, Ordering},
    };

    fn fit() -> Arc<Fit> {
        Arc::new(Fit::from_modules(602, Vec::new()))
    }
    fn result() -> Arc<Evaluation> {
        Arc::new(Evaluation {
            resources: Default::default(),
            modules: vec![],
            missing_skills: Default::default(),
            fitting_issues: vec![],
            paper_dps: Damage::default(),
            paper_volley_hp: Damage::default(),
        })
    }
    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap()
    }
    async fn until(mut condition: impl FnMut() -> bool) {
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while !condition() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("scheduler did not reach expected state");
    }
    struct TestGate(Arc<(Mutex<bool>, Condvar)>);

    impl TestGate {
        fn open(&self) {
            *self.0.0.lock().unwrap() = true;
            self.0.1.notify_all();
        }
    }

    impl Drop for TestGate {
        fn drop(&mut self) {
            self.open();
        }
    }

    fn blocked_scheduler() -> (Arc<Scheduler>, Arc<AtomicUsize>, TestGate) {
        let count = Arc::new(AtomicUsize::new(0));
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let work_count = count.clone();
        let work_gate = gate.clone();
        let scheduler = Scheduler::with_work(move |_, _| {
            work_count.fetch_add(1, Ordering::SeqCst);
            let (lock, condition) = &*work_gate;
            let mut open = lock.lock().unwrap();
            while !*open {
                open = condition.wait(open).unwrap();
            }
            Ok(result())
        });
        (Arc::new(scheduler), count, TestGate(gate))
    }

    #[test]
    fn failed_local_initialization_retries_on_same_scheduler() {
        runtime().block_on(async {
            let init = RetryInit::new();
            let attempts = Arc::new(AtomicUsize::new(0));
            let work_attempts = attempts.clone();
            let scheduler = Scheduler::with_work(move |_, _| {
                init.get_or_try_init(|| {
                    if work_attempts.fetch_add(1, Ordering::SeqCst) == 0 {
                        Err("temporary database failure".to_string())
                    } else {
                        Ok(())
                    }
                })
                .map_err(|error| {
                    EvaluationError::new("local_engine_unavailable", "evaluation", error)
                })?;
                Ok(result())
            });
            let token = CancellationToken::new();
            let run = || {
                scheduler.evaluate(
                    fit(),
                    [1; 32],
                    ScheduledPilot::Preset(PilotPreset::All5),
                    &token,
                )
            };
            let first = run().await.unwrap_err();
            assert_eq!(first.code, "local_engine_unavailable");
            assert!(first.retryable);
            assert!(run().await.is_ok());
            assert!(run().await.is_ok());
            assert_eq!(attempts.load(Ordering::SeqCst), 2);
        });
    }
    fn request(
        scheduler: Arc<Scheduler>,
        key: u8,
        pilot: PilotPreset,
        token: CancellationToken,
    ) -> tokio::task::JoinHandle<Result<Arc<Evaluation>, Issue>> {
        tokio::spawn(async move {
            scheduler
                .evaluate(fit(), [key; 32], ScheduledPilot::Preset(pilot), &token)
                .await
        })
    }

    #[test]
    fn overlapping_waiters_share_work_and_one_cancel_does_not_cancel_other() {
        runtime().block_on(async {
            let (scheduler, count, gate) = blocked_scheduler();
            let first_token = CancellationToken::new();
            let first = request(scheduler.clone(), 1, PilotPreset::All5, first_token.clone());
            until(|| count.load(Ordering::SeqCst) == 1).await;
            let second = request(
                scheduler.clone(),
                1,
                PilotPreset::All5,
                CancellationToken::new(),
            );
            until(|| {
                scheduler
                    .shared
                    .state
                    .lock()
                    .unwrap()
                    .entries
                    .values()
                    .any(|(_, n)| *n == 2)
            })
            .await;
            first_token.cancel();
            assert!(first.await.unwrap().is_err());
            gate.open();
            let original = second.await.unwrap().unwrap();
            let cached = scheduler
                .evaluate(
                    fit(),
                    [1; 32],
                    ScheduledPilot::Preset(PilotPreset::All5),
                    &CancellationToken::new(),
                )
                .await
                .unwrap();
            assert!(Arc::ptr_eq(&original, &cached));
            assert_eq!(count.load(Ordering::SeqCst), 1);
            scheduler
                .evaluate(
                    fit(),
                    [1; 32],
                    ScheduledPilot::Preset(PilotPreset::All0),
                    &CancellationToken::new(),
                )
                .await
                .unwrap();
            assert_eq!(count.load(Ordering::SeqCst), 2);
        });
    }

    #[test]
    fn all_cancelled_work_cannot_publish_over_replacement() {
        runtime().block_on(async {
            let (scheduler, count, gate) = blocked_scheduler();
            let token = CancellationToken::new();
            let first = request(scheduler.clone(), 1, PilotPreset::All5, token.clone());
            until(|| count.load(Ordering::SeqCst) == 1).await;
            token.cancel();
            assert!(first.await.unwrap().is_err());
            let replacement = request(
                scheduler.clone(),
                1,
                PilotPreset::All5,
                CancellationToken::new(),
            );
            until(|| count.load(Ordering::SeqCst) == 2).await;
            gate.open();
            let value = replacement.await.unwrap().unwrap();
            until(|| scheduler.shared.state.lock().unwrap().outstanding == 0).await;
            let cached = scheduler
                .evaluate(
                    fit(),
                    [1; 32],
                    ScheduledPilot::Preset(PilotPreset::All5),
                    &CancellationToken::new(),
                )
                .await
                .unwrap();
            assert!(Arc::ptr_eq(&value, &cached));
        });
    }

    #[test]
    fn unique_work_is_bounded_and_queued_cancellation_releases_capacity() {
        runtime().block_on(async {
            let (scheduler, count, gate) = blocked_scheduler();
            let mut tasks = Vec::new();
            let mut tokens = Vec::new();
            for key in 0..MAX_EVALUATIONS {
                let token = CancellationToken::new();
                tasks.push(request(
                    scheduler.clone(),
                    key as u8,
                    PilotPreset::All5,
                    token.clone(),
                ));
                tokens.push(token);
                until(|| scheduler.shared.state.lock().unwrap().outstanding == key + 1).await;
            }
            assert!(
                scheduler
                    .evaluate(
                        fit(),
                        [255; 32],
                        ScheduledPilot::Preset(PilotPreset::All5),
                        &CancellationToken::new()
                    )
                    .await
                    .is_err()
            );
            assert!(count.load(Ordering::SeqCst) <= MAX_WORKERS);
            tokens[MAX_EVALUATIONS - 1].cancel();
            assert!(tasks.pop().unwrap().await.unwrap().is_err());
            until(|| scheduler.shared.state.lock().unwrap().outstanding == MAX_EVALUATIONS - 1)
                .await;
            let extra = request(
                scheduler.clone(),
                255,
                PilotPreset::All5,
                CancellationToken::new(),
            );
            gate.open();
            for task in tasks {
                task.await.unwrap().unwrap();
            }
            extra.await.unwrap().unwrap();
        });
    }
}
