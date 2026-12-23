//! Bounded, memory-only search over the two qualified first-launcher charges.
use super::{
    Preview, Revision,
    model::{
        ComparisonMetrics, ComparisonRequest, FitEdit, Implementation, Issue, PilotPreset,
        RevisionView, SETTINGS, Settings,
    },
    scheduler::ScheduledPilot,
};
use crate::{Fit, Slot};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

const MAX_JOBS: usize = 8;
const MAX_ACTIVE: usize = 4;
const CHARGES: [u32; 2] = [210, 211];

#[derive(Clone, Copy, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SearchObjective {
    ThermalDps,
    KineticDps,
    TotalDps,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SearchRequest {
    pub workspace: u64,
    pub base: u64,
    pub pilot: PilotPreset,
    pub objective: SearchObjective,
    /// Number of candidates to evaluate, from 1 through 2, in order 210 then 211.
    #[schemars(range(min = 1, max = 2))]
    pub budget: usize,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SearchHandle {
    pub job: String,
}

#[derive(Clone, Copy, Debug, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum State {
    Queued,
    Running,
    Completed,
    Cancelled,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
struct Candidate {
    charge_type_id: u32,
    score_hp_per_s: Option<f64>,
    issue: Option<Issue>,
    fitting_issues: Vec<String>,
    missing_skills: std::collections::BTreeMap<u32, [u8; 2]>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct SearchStatus {
    implementation: Implementation,
    job: String,
    state: State,
    cancel_requested: bool,
    durability: &'static str,
    workspace: u64,
    base: u64,
    source: RevisionView,
    pilot: PilotPreset,
    saved_pilot_revision: Option<String>,
    settings: Settings,
    objective: SearchObjective,
    budget: usize,
    domain_charge_type_ids: [u32; 2],
    attempted: usize,
    coverage: &'static str,
    candidates: Vec<Candidate>,
    winner: Option<Candidate>,
}
struct Entry {
    status: SearchStatus,
    cancel: CancellationToken,
}
struct CandidateInput {
    charge_type_id: u32,
    fit: Arc<Fit>,
    hash: [u8; 32],
}
pub(super) struct Searches {
    incarnation: String,
    lane: Arc<Semaphore>,
    entries: Mutex<HashMap<String, Entry>>,
}
impl Searches {
    pub(super) fn new() -> Self {
        Self {
            incarnation: uuid::Uuid::new_v4().to_string(),
            lane: Arc::new(Semaphore::new(1)),
            entries: Mutex::new(HashMap::new()),
        }
    }
    fn lock(&self) -> Result<std::sync::MutexGuard<'_, HashMap<String, Entry>>, Issue> {
        self.entries.lock().map_err(|_| {
            Issue::new(
                "search_error",
                "job",
                "Search storage is unavailable.",
                false,
            )
        })
    }
}

impl Preview {
    pub fn start_search(self: &Arc<Self>, request: SearchRequest) -> Result<SearchStatus, Issue> {
        if !(1..=CHARGES.len()).contains(&request.budget) {
            return Err(Issue::new(
                "invalid_budget",
                "budget",
                "Use a candidate budget of 1 or 2.",
                false,
            ));
        }
        let original = self
            .lock()?
            .revision(request.workspace, request.base, "base")?;
        if original.fit.ship_type_id != crate::refine_data::KESTREL
            || !original
                .fit
                .modules
                .iter()
                .any(|m| m.type_id == 499 && m.slot_index == Some(0))
        {
            return Err(Issue::new(
                "unsupported_search_fit",
                "base",
                "Use a qualified Kestrel with Light Missile Launcher I in high slot 0.",
                false,
            ));
        }
        let (pilot, saved_pilot_revision) = original.pilot(request.pilot, None)?;
        original.resolve_profiles(ComparisonRequest::Fitting)?;
        let mut candidates = Vec::new();
        for charge_type_id in CHARGES {
            let mut fit = (*original.fit).clone();
            super::apply_edit(
                &mut fit,
                0,
                FitEdit::SetCharge {
                    slot: Slot::High,
                    slot_index: 0,
                    charge_type_id,
                },
                false,
                &self.catalog,
                self.drone_rolls,
            )?;
            let revision = Revision::new(
                None,
                original.title.clone(),
                original.source.clone(),
                Arc::new(fit),
            )?;
            candidates.push(CandidateInput {
                charge_type_id,
                fit: revision.fit,
                hash: revision.content_hash,
            });
        }
        let mut entries = self.searches.lock()?;
        if entries.len() >= MAX_JOBS {
            return Err(Issue::new(
                "resource_limit",
                "job",
                "Release a completed or cancelled search first.",
                true,
            ));
        }
        if entries
            .values()
            .filter(|entry| matches!(entry.status.state, State::Queued | State::Running))
            .count()
            >= MAX_ACTIVE
        {
            return Err(Issue::new(
                "resource_limit",
                "job",
                "Wait for an active or queued search to finish.",
                true,
            ));
        }
        let id = format!("{}:{}", self.searches.incarnation, uuid::Uuid::new_v4());
        let settings = match (&original.source, request.pilot) {
            (super::RevisionSource::Saved(source), PilotPreset::Captured) => {
                source.provenance.settings
            }
            (super::RevisionSource::Live(source), PilotPreset::Captured) => {
                source.provenance.settings
            }
            _ => SETTINGS,
        };
        let status = SearchStatus {
            implementation: super::implementation(),
            job: id.clone(),
            state: State::Queued,
            cancel_requested: false,
            durability: "memory_only_lost_on_process_exit",
            workspace: request.workspace,
            base: request.base,
            source: original.view(request.base),
            pilot: request.pilot,
            saved_pilot_revision,
            settings,
            objective: request.objective,
            budget: request.budget,
            domain_charge_type_ids: CHARGES,
            attempted: 0,
            coverage: "partial",
            candidates: Vec::new(),
            winner: None,
        };
        let cancel = CancellationToken::new();
        entries.insert(
            id.clone(),
            Entry {
                status,
                cancel: cancel.clone(),
            },
        );
        let response = snapshot(&entries[&id].status);
        drop(entries);
        let preview = self.clone();
        tokio::spawn(async move {
            run(preview, id, candidates, pilot, cancel).await;
        });
        Ok(response)
    }
    pub fn get_search(&self, handle: SearchHandle) -> Result<SearchStatus, Issue> {
        let entries = self.searches.lock()?;
        entries
            .get(&handle.job)
            .map(|e| snapshot(&e.status))
            .ok_or_else(unknown_job)
    }
    pub fn cancel_search(&self, handle: SearchHandle) -> Result<SearchStatus, Issue> {
        let mut entries = self.searches.lock()?;
        let entry = entries.get_mut(&handle.job).ok_or_else(unknown_job)?;
        if matches!(entry.status.state, State::Queued | State::Running) {
            entry.status.cancel_requested = true;
        }
        entry.cancel.cancel();
        Ok(snapshot(&entry.status))
    }
    pub fn release_search(&self, handle: SearchHandle) -> Result<SearchStatus, Issue> {
        let mut entries = self.searches.lock()?;
        let entry = entries.get(&handle.job).ok_or_else(unknown_job)?;
        if matches!(entry.status.state, State::Queued | State::Running) {
            return Err(Issue::new(
                "search_active",
                "job",
                "Cancel and wait for the search to stop before releasing it.",
                true,
            ));
        }
        Ok(entries
            .remove(&handle.job)
            .map(|entry| entry.status)
            .expect("entry checked"))
    }
}
fn unknown_job() -> Issue {
    Issue::new(
        "unknown_job",
        "job",
        "The search handle is unavailable in this server process.",
        false,
    )
}
fn snapshot(status: &SearchStatus) -> SearchStatus {
    // Keep the public view independent of future progress updates.
    SearchStatus {
        implementation: status.implementation.clone(),
        job: status.job.clone(),
        state: status.state,
        cancel_requested: status.cancel_requested,
        durability: status.durability,
        workspace: status.workspace,
        base: status.base,
        source: status.source.clone(),
        pilot: status.pilot,
        saved_pilot_revision: status.saved_pilot_revision.clone(),
        settings: status.settings,
        objective: status.objective,
        budget: status.budget,
        domain_charge_type_ids: status.domain_charge_type_ids,
        attempted: status.attempted,
        coverage: status.coverage,
        candidates: status.candidates.clone(),
        winner: status.winner.clone(),
    }
}
async fn run(
    preview: Arc<Preview>,
    id: String,
    candidates: Vec<CandidateInput>,
    pilot: ScheduledPilot,
    cancel: CancellationToken,
) {
    let permit = tokio::select! { biased; _ = cancel.cancelled() => None, permit = preview.searches.lane.clone().acquire_owned() => permit.ok() };
    if permit.is_none() {
        finish(&preview, &id, State::Cancelled);
        return;
    }
    let _permit = permit;
    let (budget, objective) = {
        let mut entries = preview.searches.entries.lock().unwrap();
        let Some(entry) = entries.get_mut(&id) else {
            return;
        };
        if cancel.is_cancelled() {
            entry.status.state = State::Cancelled;
            return;
        }
        entry.status.state = State::Running;
        (entry.status.budget, entry.status.objective)
    };
    for candidate in candidates.into_iter().take(budget) {
        if cancel.is_cancelled() {
            finish(&preview, &id, State::Cancelled);
            return;
        }
        let result = preview
            .scheduler
            .evaluate_search_candidate(candidate.fit, candidate.hash, pilot.clone(), &cancel)
            .await;
        let outcome = match result {
            Ok(value) => match value.as_ref() {
                ComparisonMetrics::Fitting(value) => {
                    let damage = value.paper_dps;
                    let score = match objective {
                        SearchObjective::ThermalDps => damage.thermal,
                        SearchObjective::KineticDps => damage.kinetic,
                        SearchObjective::TotalDps => damage.total,
                    };
                    Candidate {
                        charge_type_id: candidate.charge_type_id,
                        score_hp_per_s: Some(score),
                        issue: None,
                        fitting_issues: value.fitting_issues.clone(),
                        missing_skills: value.missing_skills.clone(),
                    }
                }
                _ => unreachable!("fitting request returns fitting metrics"),
            },
            Err(issue) if issue.code == "cancelled" => {
                finish(&preview, &id, State::Cancelled);
                return;
            }
            Err(issue) => Candidate {
                charge_type_id: candidate.charge_type_id,
                score_hp_per_s: None,
                issue: Some(issue),
                fitting_issues: Vec::new(),
                missing_skills: Default::default(),
            },
        };
        let mut entries = preview.searches.entries.lock().unwrap();
        let Some(entry) = entries.get_mut(&id) else {
            return;
        };
        record_candidate(&mut entry.status.winner, &outcome);
        entry.status.candidates.push(outcome);
        entry.status.attempted += 1;
    }
    finish(
        &preview,
        &id,
        if cancel.is_cancelled() {
            State::Cancelled
        } else {
            State::Completed
        },
    );
}
fn record_candidate(winner: &mut Option<Candidate>, outcome: &Candidate) {
    if let Some(score) = outcome.score_hp_per_s
        && winner
            .as_ref()
            .and_then(|w| w.score_hp_per_s)
            .is_none_or(|previous| score > previous)
    {
        *winner = Some(outcome.clone());
    }
}
fn finish(preview: &Preview, id: &str, state: State) {
    if let Ok(mut entries) = preview.searches.entries.lock()
        && let Some(entry) = entries.get_mut(id)
    {
        entry.status.state = state;
        if entry.status.attempted == CHARGES.len()
            && entry.status.candidates.iter().all(|c| c.issue.is_none())
        {
            entry.status.coverage = "complete";
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equal_scores_keep_the_first_candidate_and_failures_never_win() {
        let mut winner = None;
        let failed = Candidate {
            charge_type_id: 210,
            score_hp_per_s: None,
            issue: Some(Issue::new("failed", "candidate", "failed", false)),
            fitting_issues: Vec::new(),
            missing_skills: Default::default(),
        };
        record_candidate(&mut winner, &failed);
        assert!(winner.is_none());
        let first = Candidate {
            charge_type_id: 210,
            score_hp_per_s: Some(10.0),
            issue: None,
            fitting_issues: Vec::new(),
            missing_skills: Default::default(),
        };
        let second = Candidate {
            charge_type_id: 211,
            score_hp_per_s: Some(10.0),
            issue: None,
            fitting_issues: Vec::new(),
            missing_skills: Default::default(),
        };
        record_candidate(&mut winner, &first);
        record_candidate(&mut winner, &second);
        assert_eq!(winner.unwrap().charge_type_id, 210);
    }

    #[test]
    fn independent_search_registries_use_distinct_incarnations() {
        assert_ne!(Searches::new().incarnation, Searches::new().incarnation);
    }

    #[test]
    #[ignore = "requires the pinned Pyfa eve.db"]
    fn queued_cancellation_frees_capacity_and_source_release_preserves_snapshot() {
        use super::super::{
            CAPACITOR_EXAMPLE_EFT,
            model::{DeriveFit, DeriveResult, Imported, ReleaseWorkspace},
        };
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            let db = std::env::var_os("RUFA_EVE_DB").expect("set RUFA_EVE_DB");
            let preview = Arc::new(Preview::open(std::path::Path::new(&db)).unwrap());
            let DeriveResult::Import { workspace, inputs } = preview
                .derive(
                    DeriveFit::Import {
                        workspace: None,
                        format: Default::default(),
                        ship_type_id: None,
                        inputs: vec![CAPACITOR_EXAMPLE_EFT.into()],
                    },
                    &CancellationToken::new(),
                )
                .await
                .unwrap()
            else {
                panic!("expected import")
            };
            let Imported::Accepted { revision, .. } = &inputs[0] else {
                panic!("expected accepted fit")
            };
            let base = revision.id;
            let request = || SearchRequest {
                workspace,
                base,
                pilot: PilotPreset::All5,
                objective: SearchObjective::ThermalDps,
                budget: 2,
            };
            let lane = preview.searches.lane.clone().acquire_owned().await.unwrap();
            let jobs: Vec<_> = (0..MAX_ACTIVE)
                .map(|_| preview.start_search(request()).unwrap().job)
                .collect();
            assert_eq!(
                preview.start_search(request()).unwrap_err().code,
                "resource_limit"
            );
            let cancelled = preview
                .cancel_search(SearchHandle {
                    job: jobs[0].clone(),
                })
                .unwrap();
            assert!(cancelled.cancel_requested);
            for _ in 0..1000 {
                if preview
                    .get_search(SearchHandle {
                        job: jobs[0].clone(),
                    })
                    .unwrap()
                    .state
                    == State::Cancelled
                {
                    break;
                }
                tokio::task::yield_now().await;
            }
            assert_eq!(
                preview
                    .get_search(SearchHandle {
                        job: jobs[0].clone()
                    })
                    .unwrap()
                    .state,
                State::Cancelled
            );
            let replacement = preview.start_search(request()).unwrap().job;
            preview.release(ReleaseWorkspace { workspace }).unwrap();
            drop(lane);
            for job in jobs.into_iter().skip(1).chain(std::iter::once(replacement)) {
                for _ in 0..5000 {
                    if preview
                        .get_search(SearchHandle { job: job.clone() })
                        .unwrap()
                        .state
                        == State::Completed
                    {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(2)).await;
                }
                let status = preview.get_search(SearchHandle { job }).unwrap();
                assert_eq!(status.state, State::Completed);
                assert_eq!(status.attempted, 2);
                assert_eq!(status.coverage, "complete");
            }
        });
    }

    #[test]
    #[ignore = "requires the pinned Pyfa eve.db"]
    fn running_cancellation_keeps_lane_and_interactive_worker_available() {
        use super::super::{
            CAPACITOR_EXAMPLE_EFT,
            model::{DeriveFit, DeriveResult, Imported},
            scheduler::Scheduler,
        };
        use std::sync::{
            Condvar,
            atomic::{AtomicBool, Ordering},
        };
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            let db = std::env::var_os("RUFA_EVE_DB").expect("set RUFA_EVE_DB");
            let mut preview = Preview::open(std::path::Path::new(&db)).unwrap();
            let started = Arc::new(AtomicBool::new(false));
            let gate = Arc::new((Mutex::new(false), Condvar::new()));
            let work_started = started.clone();
            let work_gate = gate.clone();
            preview.scheduler = Scheduler::with_work(move |fit, _, _, _| {
                if fit
                    .modules
                    .iter()
                    .any(|m| m.slot_index == Some(0) && m.charge_type_id == Some(210))
                {
                    work_started.store(true, Ordering::Release);
                    let (lock, condition) = &*work_gate;
                    let guard = lock.lock().unwrap();
                    let _guard = condition
                        .wait_timeout_while(guard, std::time::Duration::from_secs(10), |open| {
                            !*open
                        })
                        .unwrap();
                }
                Ok(Arc::new(ComparisonMetrics::Fitting(crate::Evaluation {
                    resources: Default::default(),
                    modules: vec![],
                    missing_skills: Default::default(),
                    fitting_issues: vec![],
                    paper_dps: crate::Damage::default(),
                    paper_volley_hp: crate::Damage::default(),
                    breacher: None,
                    fighter_squadrons: Vec::new(),
                    tactical_mode: None,
                    travel: None,
                    warp_scramblers: Vec::new(),
                    effective_shield_repair_hp_per_s: None,
                    effective_sustained_shield_repair_hp_per_s: None,
                    shield_recharge: None,
                    effective_armor_repair_hp_per_s: None,
                    armor_resonance: None,
                    propulsion: None,
                    subsystem_attributes: None,
                })))
            });
            let preview = Arc::new(preview);
            let DeriveResult::Import { workspace, inputs } = preview
                .derive(
                    DeriveFit::Import {
                        workspace: None,
                        format: Default::default(),
                        ship_type_id: None,
                        inputs: vec![CAPACITOR_EXAMPLE_EFT.into()],
                    },
                    &CancellationToken::new(),
                )
                .await
                .unwrap()
            else {
                panic!("expected import")
            };
            let Imported::Accepted { revision, .. } = &inputs[0] else {
                panic!("expected accepted fit")
            };
            let base = revision.id;
            let request = || SearchRequest {
                workspace,
                base,
                pilot: PilotPreset::All5,
                objective: SearchObjective::ThermalDps,
                budget: 2,
            };
            let first = preview.start_search(request()).unwrap().job;
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                while !started.load(Ordering::Acquire) {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
            let second = preview.start_search(request()).unwrap().job;
            let cancelled = preview
                .cancel_search(SearchHandle { job: first.clone() })
                .unwrap();
            assert_eq!(cancelled.state, State::Running);
            assert!(cancelled.cancel_requested);
            let now = std::time::Instant::now();
            let interactive_cancel = CancellationToken::new();
            let interactive = preview.scheduler.evaluate(
                Arc::new(Fit::from_modules(crate::refine_data::KESTREL, vec![])),
                [42; 32],
                ScheduledPilot::Preset(PilotPreset::All5),
                ComparisonRequest::Fitting,
                &interactive_cancel,
            );
            tokio::time::timeout(std::time::Duration::from_secs(2), interactive)
                .await
                .unwrap()
                .unwrap();
            println!(
                "interactive latency while search evaluator blocked: {:?}",
                now.elapsed()
            );
            assert_eq!(
                preview
                    .get_search(SearchHandle {
                        job: second.clone()
                    })
                    .unwrap()
                    .state,
                State::Queued
            );
            assert_eq!(
                preview
                    .get_search(SearchHandle { job: first.clone() })
                    .unwrap()
                    .state,
                State::Running
            );
            let (lock, condition) = &*gate;
            *lock.lock().unwrap() = true;
            condition.notify_all();
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                loop {
                    if preview
                        .get_search(SearchHandle {
                            job: second.clone(),
                        })
                        .unwrap()
                        .state
                        == State::Completed
                    {
                        break;
                    }
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
            let final_first = preview.get_search(SearchHandle { job: first }).unwrap();
            assert_eq!(final_first.state, State::Cancelled);
            assert_eq!(final_first.attempted, 1);
            assert_eq!(final_first.coverage, "partial");
            assert_eq!(final_first.candidates[0].charge_type_id, 210);
        });
    }
}
