mod batch;
pub(super) use batch::{LocalJob, LocalPlan};
mod cache;
mod graphs;
mod retained;
mod reuse;

use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex, OnceLock},
};

use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use super::fleet::{
    FleetFit, FleetMetrics, FleetPilot, RemoteRepairGraphRequest, RemoteRepairGraphValues,
    RemoteRepairTimeRequest, RemoteRepairTimeValues, fighters::Attack, ranges::Formation,
};
use super::model::{
    ComparisonMetrics, ComparisonRequest, Issue, LOCAL_SETTINGS, LocalFitMetrics, PilotPreset,
    ReactiveArmorPattern, SETTINGS,
};
use super::{content_hash, projected_targeting};
use crate::refine_incoming_targeting::{ModuleProjections, qualify_projections};
use crate::{EvaluationError, Fit, RefineEvaluator, Scenario};

// These bounds include work that has lost all waiters but is still running.
pub(super) const MAX_EVALUATIONS: usize = 32;
const MAX_WORKERS: usize = 4;
#[cfg(test)]
const TEST_WORKERS: usize = 2;
pub(super) const MAX_CACHED_RESULTS: usize = cache::LIMIT;

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
enum ScenarioKey {
    Preset(PilotPreset),
    Saved([u8; 32]),
    Local([u8; 32], Option<ReactiveArmorPattern>, Option<u64>),
}

#[derive(Clone, Copy, Default)]
pub(super) struct LocalAdjustments {
    pub reactive_armor_pattern: Option<ReactiveArmorPattern>,
    pub pilot_security: Option<refine_core::FitSecStatus>,
}

#[derive(Clone)]
pub(super) enum ScheduledPilot {
    Preset(PilotPreset),
    Local {
        scenario: Arc<Scenario>,
        scenario_hash: [u8; 32],
        metrics: LocalFitMetrics,
        adjustments: LocalAdjustments,
    },
    Saved {
        scenario: Arc<Scenario>,
        scenario_hash: [u8; 32],
    },
}

impl ScheduledPilot {
    fn local_metrics(&self) -> Option<MetricKey> {
        let Self::Local { metrics, .. } = self else {
            return None;
        };
        (*metrics != LocalFitMetrics::Fitting).then_some(MetricKey::Local(*metrics))
    }

    pub(super) fn local(
        fit: &Fit,
        mut scenario: Scenario,
        metrics: LocalFitMetrics,
        adjustments: LocalAdjustments,
    ) -> Result<Self, Issue> {
        // Retain invalid inputs for the evaluator's normal validation order and errors.
        if matches!(metrics, LocalFitMetrics::ShieldRepair)
            && fit.ship_type_id == crate::refine_tank::CYCLONE
            && let Ok(weights) =
                crate::refine_tank::normalized_damage_weights(scenario.damage_pattern)
        {
            scenario.damage_pattern = weights;
        }
        let scenario_hash = content_hash(&scenario, "scenario")?.into();
        Ok(Self::Local {
            scenario: Arc::new(scenario),
            scenario_hash,
            metrics,
            adjustments,
        })
    }

    fn key(&self) -> ScenarioKey {
        match self {
            Self::Preset(pilot) => ScenarioKey::Preset(*pilot),
            Self::Saved { scenario_hash, .. } => ScenarioKey::Saved(*scenario_hash),
            Self::Local {
                scenario_hash,
                adjustments,
                ..
            } => ScenarioKey::Local(
                *scenario_hash,
                adjustments.reactive_armor_pattern,
                // Character and fit selections can share work when their effective values agree.
                adjustments
                    .pilot_security
                    .map(|value| (value.into_f64() + 0.0).to_bits()),
            ),
        }
    }
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
struct CombatProfileKey {
    incoming: [u64; 4],
    target_resistances: [u64; 4],
}

impl CombatProfileKey {
    fn new(incoming: [f64; 4], target: crate::TargetProfile) -> Self {
        Self {
            incoming: incoming.map(f64::to_bits),
            target_resistances: target.resistances.map(f64::to_bits),
        }
    }
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
enum MetricKey {
    Fitting,
    AttributeOverrides([u8; 32]),
    RackHeat,
    FittedAmmunition {
        include_modifiers: bool,
    },
    BoosterEffects {
        include_fitted_boosters: bool,
    },
    C5Pulsar,
    // Red Giant multipliers affect the displayed table, never the fitted ship.
    Bombing {
        space: crate::refine_bombing::Space,
        pulsar: bool,
        painter: Option<crate::refine_incoming_targeting::ModuleProjection>,
        weights: [u64; 4],
    },
    IncomingEcm {
        active_drones: u8,
        range_bits: u64,
    },
    StoredEcm([u8; 32]),
    IncomingTargeting(ModuleProjections),
    OwnedIncomingTargeting(ModuleProjections),
    OwnedIncomingRepair(ModuleProjections, u64),
    Local(LocalFitMetrics),
    SavedPropulsion,
    Capacitor {
        setup: [u8; 32],
        window: Option<reuse::Window>,
    },
    Profiles {
        incoming: [u64; 4],
        include_ship_geometry: bool,
    },
    Graph([u8; 32]),
    LockGraph([u8; 32]),
    EcmBurstGraph([u8; 32]),
    MobilityGraph([u8; 32]),
    WarpGraph([u8; 32]),
    EwarGraph([u8; 32]),
    MissileGraph([u8; 32]),
    MissileTargetGraph([u8; 32]),
    FighterRangeGraph([u8; 32]),
    TargetDamageGraph([u8; 32]),
    MissileTimeGraph([u8; 32]),
    SpoolTimeGraph([u8; 32]),
    ApplicationProfile([u8; 32]),
}

impl MetricKey {
    fn new(
        request: &ComparisonRequest,
        projections: Option<ModuleProjections>,
    ) -> Result<Self, Issue> {
        Ok(match request {
            ComparisonRequest::Fitting => Self::Fitting,
            ComparisonRequest::RackHeat {} => Self::RackHeat,
            ComparisonRequest::FittedAmmunition { include_modifiers } => Self::FittedAmmunition {
                include_modifiers: *include_modifiers,
            },
            ComparisonRequest::ShieldRepair => Self::Local(LocalFitMetrics::ShieldRepair),
            ComparisonRequest::Propulsion => Self::SavedPropulsion,
            ComparisonRequest::BoosterEffects | ComparisonRequest::FittedBoosterEffects => {
                Self::BoosterEffects {
                    include_fitted_boosters: matches!(
                        request,
                        ComparisonRequest::FittedBoosterEffects
                    ),
                }
            }
            ComparisonRequest::C5Pulsar => Self::C5Pulsar,
            ComparisonRequest::Bombing(options) => Self::Bombing {
                space: options.security,
                pulsar: options.pulsar(),
                painter: projections.and_then(|rows| rows[0]),
                weights: crate::refine_tank::normalized_damage_weights(options.weights())
                    .map_err(Issue::from)?
                    .map(f64::to_bits),
            },
            ComparisonRequest::RevisionIncomingEcm { sources } => {
                Self::StoredEcm(content_hash(sources, "revision_incoming_ecm")?.into())
            }
            ComparisonRequest::IncomingEcm {
                active_drones,
                range_m,
            } => Self::IncomingEcm {
                active_drones: *active_drones,
                range_bits: range_m.to_bits(),
            },
            ComparisonRequest::IncomingTargeting { projected_modules } => Self::IncomingTargeting(
                qualify_projections(projected_modules).map_err(Issue::from)?,
            ),
            ComparisonRequest::RevisionIncomingRepair { spool_scale } => Self::OwnedIncomingRepair(
                projections.expect("resolved repair projections"),
                spool_scale.unwrap_or(1.0).to_bits(),
            ),
            ComparisonRequest::RevisionIncomingTargeting {} => {
                Self::OwnedIncomingTargeting(projections.expect("resolved targeting projections"))
            }
            ComparisonRequest::Capacitor {
                trace,
                factor_reload,
                spool,
                projected_modules,
            } => Self::Capacitor {
                setup: super::content_hash(
                    &(factor_reload, spool, projected_modules),
                    "metrics.capacitor",
                )?
                .into(),
                window: trace.map(reuse::Window::from),
            },
            ComparisonRequest::Profiles {
                profiles,
                include_ship_geometry,
                ..
            } => Self::Profiles {
                incoming: crate::refine_tank::normalized_damage_weights(
                    profiles
                        .incoming_damage_weights
                        .unwrap_or(super::combat_profiles::UNIFORM_DAMAGE),
                )
                .map_err(Issue::from)?
                .map(f64::to_bits),
                include_ship_geometry: *include_ship_geometry,
            },
            ComparisonRequest::Graph {
                graph,
                incoming_damage_weights,
            } => {
                let normalized_graph;
                let effective_graph = if graph.simulated && graph.starting_pct.is_none() {
                    normalized_graph = crate::GraphRequest {
                        starting_pct: Some(100.0),
                        ..(**graph).clone()
                    };
                    &normalized_graph
                } else {
                    graph.as_ref()
                };
                Self::Graph(
                    super::content_hash(&(effective_graph, incoming_damage_weights), "metrics")?
                        .into(),
                )
            }
            ComparisonRequest::LockGraph(lock_graph) => {
                Self::LockGraph(super::content_hash(lock_graph, "metrics")?.into())
            }
            ComparisonRequest::EcmBurstGraph(ecm_burst_graph) => {
                Self::EcmBurstGraph(super::content_hash(ecm_burst_graph, "metrics")?.into())
            }
            ComparisonRequest::MobilityGraph(mobility_graph) => Self::MobilityGraph(
                super::content_hash(&mobility_graph.resolved_targets(), "metrics")?.into(),
            ),
            ComparisonRequest::WarpGraph(warp_graph) => {
                Self::WarpGraph(super::content_hash(warp_graph, "metrics")?.into())
            }
            ComparisonRequest::EwarGraph(ewar_graph) => {
                Self::EwarGraph(super::content_hash(ewar_graph, "metrics")?.into())
            }
            ComparisonRequest::ApplicationProfile(application_profile) => Self::ApplicationProfile(
                super::content_hash(application_profile, "metrics")?.into(),
            ),
            ComparisonRequest::TargetDamageGraph(target_damage_graph) => {
                Self::TargetDamageGraph(super::content_hash(target_damage_graph, "metrics")?.into())
            }
            ComparisonRequest::SpoolTimeGraph(spool_time_graph) => {
                Self::SpoolTimeGraph(super::content_hash(spool_time_graph, "metrics")?.into())
            }
            ComparisonRequest::MissileGraph(missile_graph) => {
                Self::MissileGraph(super::content_hash(missile_graph, "metrics")?.into())
            }
            ComparisonRequest::MissileTargetGraph(missile_target_graph) => {
                Self::MissileTargetGraph(
                    super::content_hash(missile_target_graph, "metrics")?.into(),
                )
            }
            ComparisonRequest::FighterRangeGraph(fighter_range_graph) => {
                Self::FighterRangeGraph(super::content_hash(fighter_range_graph, "metrics")?.into())
            }
            ComparisonRequest::MissileTimeGraph(missile_time_graph) => {
                Self::MissileTimeGraph(super::content_hash(missile_time_graph, "metrics")?.into())
            }
        })
    }
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
enum Key {
    Fit([u8; 32], ScenarioKey, MetricKey),
    Report {
        fit: [u8; 32],
        pilot: ScenarioKey,
        efs: bool,
        combat: CombatProfileKey,
        hisec_fit_implants: bool,
    },
    Fleet([u8; 32]),
    Formation([u8; 32]),
    RemoteGraph([u8; 32]),
    RemoteTimeGraph([u8; 32]),
    GraphSetup([u8; 32], ScenarioKey, [u8; 32]),
}

#[derive(Clone)]
enum Product {
    Fit(Arc<ComparisonMetrics>),
    Bombing(Arc<crate::refine_bombing::Fitted>),
    Profiles(Arc<crate::refine_profiles::Fitted>),
    Report(Arc<crate::refine_report::FitReport>),
    Fleet(Arc<Vec<FleetMetrics>>),
    Formation(Arc<Formation>),
    RemoteGraph(Arc<RemoteRepairGraphValues>),
    RemoteTimeGraph(Arc<RemoteRepairTimeValues>),
    Prepared(Arc<graphs::Prepared>),
}

impl Product {
    fn metrics(value: ComparisonMetrics) -> Self {
        Self::Fit(Arc::new(value))
    }
}

// Request-specific presentation is deliberately excluded from the fitted
// result. Validate it even when the scheduler already holds a cache hit.
enum FitView {
    Direct,
    Bombing(Vec<crate::refine_bombing::EnvironmentEffect>),
    Target(refine_core::stats::StatResistsLayer, Vec<[f64; 4]>),
}

impl FitView {
    fn for_request(metrics: &mut ComparisonRequest) -> Result<Self, Issue> {
        Ok(match metrics {
            ComparisonRequest::Bombing(options) => Self::Bombing(options.environment.clone()),
            ComparisonRequest::Profiles {
                profiles,
                resistance_sweep,
                ..
            } => Self::Target(
                profiles
                    .target
                    .unwrap_or_default()
                    .refine_resists()
                    .map_err(Issue::from)?,
                std::mem::take(resistance_sweep),
            ),
            _ => Self::Direct,
        })
    }

    fn render(self, result: Product) -> Arc<ComparisonMetrics> {
        match (self, result) {
            (_, Product::Fit(value)) => value,
            (Self::Bombing(environment), Product::Bombing(fitted)) => Arc::new(
                ComparisonMetrics::Bombing(Box::new(fitted.table(&environment))),
            ),
            (Self::Target(target, layers), Product::Profiles(fitted)) => Arc::new(
                ComparisonMetrics::Profiles(Box::new(fitted.against(target, &layers))),
            ),
            _ => unreachable!("fit key and request must agree"),
        }
    }
}

#[cfg(test)]
type Outcome = Result<Arc<ComparisonMetrics>, EvaluationError>;
type Work = dyn Fn(
        &Fit,
        ScheduledPilot,
        ComparisonRequest,
        Option<ModuleProjections>,
        &CancellationToken,
    ) -> Result<Product, EvaluationError>
    + Send
    + Sync;
type GraphWork = dyn Fn(
        Arc<Fit>,
        ScheduledPilot,
        graphs::Setup,
        &CancellationToken,
    ) -> Result<graphs::Prepared, EvaluationError>
    + Send
    + Sync;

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

    fn get_or_try_init_with<E>(
        &self,
        init: impl FnOnce() -> Result<T, E>,
        lock_error: impl FnOnce() -> E,
    ) -> Result<&T, E> {
        if let Some(value) = self.value.get() {
            return Ok(value);
        }
        let _guard = self.lock.lock().map_err(|_| lock_error())?;
        if let Some(value) = self.value.get() {
            return Ok(value);
        }
        let value = init()?;
        Ok(self.value.get_or_init(|| value))
    }
    fn get_or_try_init(&self, init: impl FnOnce() -> Result<T, String>) -> Result<&T, String> {
        self.get_or_try_init_with(init, || {
            "Local evaluator initialization lock is unavailable.".to_string()
        })
    }
}

struct Entry {
    cancel: CancellationToken,
    started: Mutex<bool>,
}

type WorkResult = Result<Product, EvaluationError>;

// A single call has one reply. A batch receives completions in any order
// from all workers on the same channel, bounded by its active window.
enum Delivery {
    Single(oneshot::Sender<WorkResult>),
    Batch(usize, mpsc::Sender<(usize, WorkResult)>),
}

impl Delivery {
    fn send(self, result: WorkResult) {
        match self {
            Self::Single(tx) => {
                let _ = tx.send(result);
            }
            Self::Batch(index, tx) => {
                // Each pending row has exactly one slot in the batch channel.
                // A disconnected caller can close it before this send.
                if let Err(mpsc::error::TrySendError::Full(_)) = tx.try_send((index, result)) {
                    unreachable!("a worker can complete its row only once");
                }
            }
        }
    }
}

enum Ticket<T> {
    Ready(Result<Product, Issue>),
    Pending(Waiter, T),
}

fn stopped() -> Issue {
    Issue::new(
        "evaluation_failed",
        "evaluation",
        "The evaluation worker stopped.",
        true,
    )
}

type Job = Box<dyn FnOnce(&CancellationToken) -> Result<Product, EvaluationError> + Send>;

struct Pending {
    key: Key,
    entry: Arc<Entry>,
    work: Job,
}

#[derive(Clone, Copy)]
enum Policy {
    Exact,
    AllowSuperset,
    FinishRunning,
}

struct InFlight {
    entry: Arc<Entry>,
    listeners: Vec<(u64, Delivery)>,
    next_id: u64,
}

impl InFlight {
    fn publish(mut self, result: WorkResult) {
        let (_, last) = self.listeners.pop().expect("a live job has subscribers");
        for (_, listener) in self.listeners {
            listener.send(result.clone());
        }
        last.send(result);
    }
}

struct State {
    // A job stays outstanding until removed from this queue or finished on a worker.
    // Running jobs that have lost their last waiter still count towards the bound.
    queue: VecDeque<Pending>,
    workers: usize,
    batches: usize,
    #[cfg(test)]
    launches: usize,
    entries: HashMap<Key, InFlight>,
    outstanding: usize,
    cache: cache::Results,
}

struct Shared {
    state: Mutex<State>,
    ready: std::sync::Condvar,
    work: Arc<Work>,
    graph_work: Arc<GraphWork>,
}

// Keep the same blocking tasks available between rows. The last caller
// releases them even if its future was dropped partway through the batch.
struct BatchWorkers<'a>(&'a Shared);

impl Drop for BatchWorkers<'_> {
    fn drop(&mut self) {
        let mut state = self.0.state.lock().unwrap();
        state.batches -= 1;
        if state.batches == 0 {
            self.0.ready.notify_all();
        }
    }
}

impl Shared {
    // Releasing a worker and observing an empty queue must be atomic
    // with respect to enqueue, so a new request can never miss its worker.
    fn drain(&self) {
        loop {
            let Pending { key, entry, work } = {
                let mut state = self.state.lock().unwrap();
                while state.queue.is_empty() && state.batches > 0 {
                    state = self.ready.wait(state).unwrap();
                }
                let Some(pending) = state.queue.pop_front() else {
                    state.workers -= 1;
                    return;
                };
                pending
            };
            let started = {
                let mut started = entry.started.lock().unwrap();
                *started = !entry.cancel.is_cancelled();
                *started
            };
            // Isolate failures to this job, outside the scheduler locks.
            let result = started.then(|| {
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&entry.cancel)))
                    .unwrap_or_else(|_| {
                        Err(EvaluationError::new(
                            "evaluation_failed",
                            "evaluation",
                            "An evaluation worker stopped.",
                        ))
                    })
            });
            // Walk nested result data before taking the queue lock.
            let completed = result
                .as_ref()
                .and_then(|r| r.as_ref().ok())
                .map(|value| (value.clone(), value.retained_bytes()));
            let mut state = self.state.lock().unwrap();
            state.outstanding -= 1;
            // A replacement can have the same key after every waiter left.
            if state
                .entries
                .get(&key)
                .is_some_and(|job| Arc::ptr_eq(&job.entry, &entry))
            {
                let job = state.entries.remove(&key).unwrap();
                if let Some(result) = result {
                    if let Some((value, cost)) = completed {
                        state.cache.remember(key, value, cost);
                    }
                    drop(state);
                    job.publish(result);
                }
            }
        }
    }
}

pub(super) struct Scheduler {
    pub(super) worker_limit: usize,
    spare_rows: tokio::sync::Semaphore,
    shared: Arc<Shared>,
    preparation: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Scheduler {
    fn drop(&mut self) {
        if let Some(worker) = self.preparation.take() {
            let _ = worker.join();
        }
    }
}

impl Scheduler {
    fn batch_workers(&self) -> BatchWorkers<'_> {
        self.shared.state.lock().unwrap().batches += 1;
        BatchWorkers(&self.shared)
    }

    pub(super) fn new(
        db: Arc<crate::refine_data::Snapshot>,
    ) -> Result<(Self, Arc<RefineEvaluator>), crate::CatalogError> {
        let engines = Arc::new(graphs::Engines::new(db.clone()));
        let primary = engines.clone();
        let vedmak = RetryInit::new();
        let target_damage = RetryInit::new();
        // Each of the two targets admits six Ishtar deployment counts and one Stormbringer fit.
        let prepared_target_damage: [[_;
            crate::refine_target_damage_graph::ProjectedFit::CACHE_ENTRIES];
            2] = std::array::from_fn(|_| std::array::from_fn(|_| RetryInit::new()));
        let application_candidates = RetryInit::new();
        // Exactly one T2 fit/pilot/target tuple is admitted, so one bounded prepared state suffices.
        let crossover_prepared = RetryInit::new();
        let t2_missile = RetryInit::new();
        let graph_engines = engines.clone();
        let preparation = engines.clone();
        // A mixed batch saturated at four workers. More parallel systems
        // increased peak memory without improving throughput.
        let worker_limit = std::thread::available_parallelism()
            .map_or(1, usize::from)
            .min(MAX_WORKERS);
        let mut scheduler = Self::with_work_and_graphs(
            worker_limit,
            move |fit, pilot, metrics, owned_modules, cancellation| {
                let engine = engines.fleet()?;
                let local_evaluator = || engines.local();
                if matches!(metrics, ComparisonRequest::RackHeat {}) {
                    let preset;
                    let scenario = match &pilot {
                        ScheduledPilot::Preset(PilotPreset::All5) => {
                            preset = PilotPreset::All5
                                .known_scenario(LOCAL_SETTINGS)
                                .expect("All 5 preset");
                            &preset
                        }
                        ScheduledPilot::Saved { scenario, .. } => scenario.as_ref(),
                        _ => {
                            return Err(EvaluationError::new(
                                "unsupported_rack_heat_pilot",
                                "pilots",
                                "Use all_5 for an imported Kestrel or captured for the qualified saved Kestrel.",
                            ));
                        }
                    };
                    crate::refine_rack_heat::check_fit(fit)?;
                    let evaluator = local_evaluator()?;
                    if cancellation.is_cancelled() {
                        return Err(EvaluationError::new(
                            "cancelled",
                            "evaluation",
                            "The rack Heat comparison was cancelled.",
                        ));
                    }
                    return evaluator
                        .evaluate_rack_heat(fit, scenario)
                        .map(|result| Product::metrics(ComparisonMetrics::RackHeat(result)));
                }
                if let ComparisonRequest::FittedAmmunition { include_modifiers } = metrics {
                    let preset;
                    let scenario = match &pilot {
                        ScheduledPilot::Preset(PilotPreset::All5) => {
                            if include_modifiers {
                                crate::refine_fitted_ammunition::check_modifier_fit(fit)?;
                            } else {
                                crate::refine_fitted_ammunition::check_workspace_fit(fit)?;
                            }
                            preset = PilotPreset::All5
                                .known_scenario(LOCAL_SETTINGS)
                                .expect("All 5 preset");
                            &preset
                        }
                        ScheduledPilot::Saved { scenario, .. } if !include_modifiers => {
                            crate::refine_fitted_ammunition::check_captured_fit(fit)?;
                            scenario.as_ref()
                        }
                        _ => {
                            return Err(EvaluationError::new(
                                "unsupported_fitted_ammunition_pilot",
                                "pilots",
                                if include_modifiers {
                                    crate::refine_fitted_ammunition::MODIFIER_SCOPE
                                } else {
                                    "Use all_5 for a workspace Kestrel or rocket Caracal, or captured for a qualified capture."
                                },
                            ));
                        }
                    };
                    let check_cancelled = || {
                        if cancellation.is_cancelled() {
                            return Err(EvaluationError::new(
                                "cancelled",
                                "evaluation",
                                "The fitted ammunition comparison was cancelled.",
                            ));
                        }
                        Ok(())
                    };
                    check_cancelled()?;
                    let evaluator = if include_modifiers {
                        engine
                    } else {
                        local_evaluator()?
                    };
                    check_cancelled()?;
                    return evaluator
                        .evaluate_fitted_ammunition(fit, scenario, include_modifiers)
                        .map(|result| {
                            Product::metrics(ComparisonMetrics::FittedAmmunition(result))
                        });
                }
                if matches!(
                    metrics,
                    ComparisonRequest::BoosterEffects | ComparisonRequest::FittedBoosterEffects
                ) {
                    use crate::refine_booster::CheckedBoosterFit;

                    let include_fitted_boosters =
                        matches!(metrics, ComparisonRequest::FittedBoosterEffects);
                    let preset = match pilot {
                        ScheduledPilot::Preset(PilotPreset::All5) => PilotPreset::All5,
                        ScheduledPilot::Preset(PilotPreset::All0)
                            if fit.ship_type_id == crate::refine_scenario::MERLIN =>
                        {
                            PilotPreset::All0
                        }
                        _ => {
                            return Err(EvaluationError::new(
                                "unsupported_booster_pilot",
                                "pilots",
                                "Use All 5 for the Kestrel or All 0 or All 5 for the Merlin.",
                            ));
                        }
                    };
                    let scenario = preset.known_scenario(LOCAL_SETTINGS).expect("known preset");
                    let check_cancelled = || {
                        if cancellation.is_cancelled() {
                            return Err(EvaluationError::new(
                                "cancelled",
                                "evaluation",
                                "The booster comparison was cancelled.",
                            ));
                        }
                        Ok(())
                    };
                    check_cancelled()?;
                    let fit = crate::refine_booster::check_fit(fit)?;
                    let evaluator = local_evaluator()?;
                    check_cancelled()?;
                    return match fit {
                        CheckedBoosterFit::Kestrel(fit) => evaluator
                            .evaluate_booster_effects(fit, &scenario, include_fitted_boosters)
                            .map(|result| {
                                Product::metrics(if include_fitted_boosters {
                                    ComparisonMetrics::FittedBoosterEffects(Box::new(result))
                                } else {
                                    ComparisonMetrics::BoosterEffects(Box::new(result.metrics))
                                })
                            }),
                        CheckedBoosterFit::Merlin(fit) => evaluator
                            .evaluate_booster_turret(
                                fit,
                                scenario.pilot.default_skill_level,
                                include_fitted_boosters,
                            )
                            .map(|result| {
                                Product::metrics(if include_fitted_boosters {
                                    ComparisonMetrics::FittedBoosterTurret(result)
                                } else {
                                    ComparisonMetrics::BoosterTurret(result.metrics)
                                })
                            }),
                    };
                }
                if let ComparisonRequest::Bombing(options) = &metrics {
                    let projections = owned_modules.expect("resolved Bombing projections");
                    let preset = match pilot {
                        ScheduledPilot::Preset(PilotPreset::All5) => PilotPreset::All5,
                        ScheduledPilot::Preset(PilotPreset::All0)
                            if options.security == crate::refine_bombing::Space::Hisec
                                && projections[0].is_none()
                                && crate::refine_environment::check_kestrel(fit).is_ok() =>
                        {
                            PilotPreset::All0
                        }
                        _ => {
                            return Err(EvaluationError::new(
                                "unsupported_bombing_pilot",
                                "pilots",
                                "Use All 5, or All 0 on the high-security capacitor example Kestrel without projections.",
                            ));
                        }
                    };
                    let scenario = preset.known_scenario(LOCAL_SETTINGS).expect("preset pilot");
                    let context = crate::refine_bombing::Context {
                        space: options.security,
                        pulsar: options.pulsar(),
                        projections,
                        weights: options.weights(),
                    };
                    let evaluator = local_evaluator()?;
                    if cancellation.is_cancelled() {
                        return Err(EvaluationError::new(
                            "cancelled",
                            "evaluation",
                            "The Bombing comparison was cancelled.",
                        ));
                    }
                    return evaluator
                        .evaluate_bombing(fit, &scenario, context)
                        .map(|value| Product::Bombing(value.into()));
                }
                if matches!(metrics, ComparisonRequest::C5Pulsar) {
                    if !matches!(pilot, ScheduledPilot::Preset(PilotPreset::All5)) {
                        return Err(EvaluationError::new(
                            "unsupported_pulsar_pilot",
                            "pilots",
                            "Use All 5 for the Class 5 Pulsar comparison.",
                        ));
                    }
                    let check_cancelled = || {
                        if cancellation.is_cancelled() {
                            return Err(EvaluationError::new(
                                "cancelled",
                                "evaluation",
                                "The Class 5 Pulsar comparison was cancelled.",
                            ));
                        }
                        Ok(())
                    };
                    check_cancelled()?;
                    crate::refine_environment::check_kestrel(fit)?;
                    let evaluator = local_evaluator()?;
                    check_cancelled()?;
                    let scenario = PilotPreset::All5
                        .known_scenario(LOCAL_SETTINGS)
                        .expect("All 5 preset");
                    return evaluator
                        .compare_c5_pulsar(fit, &scenario)
                        .map(|result| Product::metrics(ComparisonMetrics::C5Pulsar(result)));
                }
                let temporary;
                let ecm = match &metrics {
                    ComparisonRequest::IncomingEcm {
                        active_drones,
                        range_m,
                    } => {
                        temporary =
                            crate::refine_incoming_ecm::Sources::hornets(*active_drones, *range_m);
                        Some(&temporary)
                    }
                    ComparisonRequest::RevisionIncomingEcm { sources } => Some(sources),
                    _ => None,
                };
                if let Some(sources) = ecm {
                    if !matches!(pilot, ScheduledPilot::Preset(PilotPreset::All5)) {
                        return Err(EvaluationError::new(
                            "unsupported_incoming_ecm_pilot",
                            "pilots",
                            "Use All 5 to compare incoming ECM.",
                        ));
                    }
                    crate::refine_incoming_ecm::check_kestrel(fit)?;
                    let evaluator = local_evaluator()?;
                    if cancellation.is_cancelled() {
                        return Err(EvaluationError::new(
                            "cancelled",
                            "evaluation",
                            "The incoming ECM comparison was cancelled.",
                        ));
                    }
                    let scenario = PilotPreset::All5
                        .known_scenario(LOCAL_SETTINGS)
                        .expect("All 5 preset");
                    return evaluator
                        .evaluate_incoming_ecm(fit, &scenario, sources)
                        .map(|result| Product::metrics(ComparisonMetrics::IncomingEcm(result)));
                }
                if let ComparisonRequest::RevisionIncomingRepair { spool_scale } = metrics {
                    if !matches!(pilot, ScheduledPilot::Preset(PilotPreset::All5)) {
                        return Err(EvaluationError::new(
                            "unsupported_incoming_repair_pilot",
                            "pilots",
                            "Use All 5 to compare projected armor repairers.",
                        ));
                    }
                    crate::refine_incoming_targeting::check_kestrel(fit)?;
                    let evaluator = local_evaluator()?;
                    if cancellation.is_cancelled() {
                        return Err(EvaluationError::new(
                            "cancelled",
                            "evaluation",
                            "The incoming repair comparison was cancelled.",
                        ));
                    }
                    let scenario = PilotPreset::All5
                        .known_scenario(LOCAL_SETTINGS)
                        .expect("All 5 preset");
                    let projections = owned_modules.expect("resolved revision projections");
                    let result = evaluator.evaluate_incoming_repair(
                        fit,
                        &scenario,
                        projections,
                        spool_scale.unwrap_or(1.0),
                    )?;
                    return Ok(Product::metrics(ComparisonMetrics::OwnedIncomingRepair {
                        projected_modules: projected_targeting::view(
                            projections.into_iter().flatten(),
                        ),
                        effective_cycles: result.effective_cycles,
                        remote_incoming_per_s: result.remote_incoming_per_s,
                        effective_armor_repair_hp_per_s: result.effective_armor_repair_hp_per_s,
                    }));
                }
                let targeting = match &metrics {
                    ComparisonRequest::IncomingTargeting { projected_modules } => {
                        Some(qualify_projections(projected_modules)?)
                    }
                    ComparisonRequest::RevisionIncomingTargeting {} => {
                        Some(owned_modules.expect("resolved revision targeting"))
                    }
                    _ => None,
                };
                if let Some(projections) = targeting {
                    let preset;
                    let scenario = match &pilot {
                        ScheduledPilot::Preset(PilotPreset::All5) => {
                            preset = PilotPreset::All5
                                .known_scenario(LOCAL_SETTINGS)
                                .expect("All 5 preset");
                            &preset
                        }
                        ScheduledPilot::Saved { scenario, .. } if owned_modules.is_some() => {
                            scenario.as_ref()
                        }
                        _ => {
                            return Err(EvaluationError::new(
                                "unsupported_incoming_targeting_pilot",
                                "pilots",
                                "Use All 5 for the incoming targeting comparison.",
                            ));
                        }
                    };
                    crate::refine_incoming_targeting::check_kestrel(fit)?;
                    let evaluator = local_evaluator()?;
                    if cancellation.is_cancelled() {
                        return Err(EvaluationError::new(
                            "cancelled",
                            "evaluation",
                            "The incoming targeting comparison was cancelled.",
                        ));
                    }
                    let result =
                        evaluator.evaluate_incoming_targeting(fit, scenario, projections)?;
                    let metrics = if owned_modules.is_some() {
                        ComparisonMetrics::OwnedIncomingTargeting {
                            target_range_m: result.target_range_m,
                            scan_resolution_mm: result.scan_resolution_mm,
                            signature_radius_m: result.signature_radius_m,
                            projected_modules: projected_targeting::view(
                                projections.into_iter().flatten(),
                            ),
                        }
                    } else {
                        ComparisonMetrics::IncomingTargeting(result)
                    };
                    return Ok(Product::metrics(metrics));
                }
                if let ComparisonRequest::Capacitor {
                    trace,
                    factor_reload,
                    spool,
                    projected_modules,
                } = metrics
                {
                    let mut scenario = match &pilot {
                        ScheduledPilot::Preset(pilot) => pilot.known_scenario(LOCAL_SETTINGS),
                        ScheduledPilot::Local { .. } | ScheduledPilot::Saved { .. } => None,
                    }
                    .ok_or_else(|| {
                        EvaluationError::new(
                            "unsupported_capacitor_pilot",
                            "pilots",
                            "Choose all_0 or all_5 for capacitor evaluation.",
                        )
                    })?;
                    scenario.factor_reload = factor_reload;
                    if let Some(spool) = spool {
                        scenario.spool = spool;
                    }
                    scenario.projected_modules = projected_modules;
                    let evaluator = local_evaluator()?;
                    if cancellation.is_cancelled() {
                        return Err(EvaluationError::new(
                            "cancelled",
                            "evaluation",
                            "The evaluation request was cancelled.",
                        ));
                    }
                    return evaluator
                        .evaluate_capacitor(fit, &scenario, trace)
                        .map(|value| Product::metrics(ComparisonMetrics::Capacitor(value)));
                }
                if let ComparisonRequest::Profiles {
                    profiles,
                    include_ship_geometry,
                    ..
                } = metrics
                {
                    let (mut scenario, captured) = match &pilot {
                        ScheduledPilot::Preset(pilot) => {
                            (pilot.known_scenario(SETTINGS).expect("preset pilot"), false)
                        }
                        ScheduledPilot::Saved { scenario, .. } => ((**scenario).clone(), true),
                        ScheduledPilot::Local { .. } => {
                            unreachable!("workspace profile comparison")
                        }
                    };
                    scenario.damage_pattern = profiles
                        .incoming_damage_weights
                        .unwrap_or(super::combat_profiles::UNIFORM_DAMAGE);
                    return engine
                        .prepare_profiles(fit, &scenario, captured, include_ship_geometry)
                        .map(|value| Product::Profiles(value.into()));
                }
                if let ComparisonRequest::ApplicationProfile(application_profile) = &metrics {
                    let scenario = match &pilot {
                        ScheduledPilot::Preset(PilotPreset::All5) => {
                            PilotPreset::All5.known_scenario(LOCAL_SETTINGS)
                        }
                        _ => None,
                    }
                    .ok_or_else(|| {
                        EvaluationError::new(
                            "unsupported_graph_pilot",
                            "pilots",
                            "Use All 5 for the qualified Application Profile.",
                        )
                    })?;
                    if cancellation.is_cancelled() {
                        return Err(EvaluationError::new(
                            "cancelled",
                            "evaluation",
                            "Application Profile was cancelled.",
                        ));
                    }
                    if fit.modules.iter().any(|m| m.type_id == 2404) {
                        crate::refine_missile_graph::validate_crossover_scope(
                            fit,
                            &scenario,
                            application_profile,
                        )?;
                        let prepared = crossover_prepared.get_or_try_init_with(|| {
                            let evaluator = t2_missile.get_or_try_init(|| crate::refine_missile_graph::MissileGraphEvaluator::from_verified_t2(&db).map_err(|e|e.to_string())).map_err(|e|EvaluationError::new("local_engine_unavailable", "evaluation", e))?;
                            let candidates = crate::refine_missile_graph::prepare_crossover_candidates(&db).map_err(|e|EvaluationError::new("local_engine_unavailable", "evaluation", e.to_string()))?;
                            evaluator.prepare_crossover(fit, &scenario, application_profile, &candidates, &||cancellation.is_cancelled())
                        }, || EvaluationError::new("local_engine_unavailable", "evaluation", "T2 preparation lock is unavailable."))?;
                        return crate::refine_missile_graph::sample_crossover(
                            prepared,
                            application_profile,
                            &|| cancellation.is_cancelled(),
                        )
                        .map(|v| Product::metrics(ComparisonMetrics::ApplicationProfile(v)));
                    }
                    let candidates = application_candidates
                        .get_or_try_init(|| {
                            crate::refine_missile_graph::prepare_application_candidates(&db)
                                .map_err(|e| e.to_string())
                        })
                        .map_err(|e| {
                            EvaluationError::new("local_engine_unavailable", "evaluation", e)
                        })?;
                    let evaluator = engines.missile()?;
                    return evaluator
                        .evaluate_application(
                            fit,
                            &scenario,
                            application_profile,
                            candidates,
                            &|| cancellation.is_cancelled(),
                        )
                        .map(|value| {
                            Product::metrics(ComparisonMetrics::ApplicationProfile(value))
                        });
                }
                if let ComparisonRequest::TargetDamageGraph(target_damage_graph) = &metrics {
                    use crate::refine_target_damage_graph::{self as graph, GraphFit};
                    if !matches!(pilot, ScheduledPilot::Preset(PilotPreset::All5)) {
                        return Err(EvaluationError::new(
                            "unsupported_graph_pilot",
                            "pilots",
                            "Use All 5 for the target damage distance graph.",
                        ));
                    }
                    let graph_fit = graph::check_fit(fit)?;
                    let ishtar = matches!(
                        graph_fit,
                        GraphFit::Projected(graph::ProjectedFit::Ishtar(_))
                    );
                    let target_kind = target_damage_graph.target_kind(ishtar)?;
                    if target_damage_graph.attacker.is_some() && !ishtar {
                        return Err(EvaluationError::new(
                            "unsupported_graph_attacker",
                            "metrics.attacker",
                            "Set the attacker vector only for an Ishtar with Ogre II drones.",
                        ));
                    }
                    if target_damage_graph.drone_options.is_some() && !ishtar {
                        return Err(EvaluationError::new(
                            "unsupported_drone_graph_options",
                            "metrics.drone_options",
                            "Use drone_options only with the registered Ishtar and its Ogre II stack.",
                        ));
                    }
                    let graph_error = |error| {
                        EvaluationError::new("local_engine_unavailable", "evaluation", error)
                    };
                    let cancelled = || cancellation.is_cancelled();
                    let source = || {
                        target_damage
                            .get_or_try_init(|| {
                                crate::refine_data::prepare_target_damage_graph(&db)
                                    .map_err(|error| error.to_string())
                            })
                            .map_err(graph_error)
                    };
                    let lock_error = || {
                        graph_error(
                            "Target damage graph initialization lock unavailable.".to_owned(),
                        )
                    };
                    let values = match graph_fit {
                        GraphFit::Vedmak(cycles) => vedmak
                            .get_or_try_init_with(
                                || graph::prepare_vedmak(&db, &cancelled),
                                lock_error,
                            )?
                            .sample(cycles, target_damage_graph, &cancelled),
                        GraphFit::Projected(projected_fit) => {
                            let prepared = &prepared_target_damage[target_kind as usize]
                                [projected_fit.cache_index()];
                            prepared
                                .get_or_try_init_with(
                                    || {
                                        graph::calculate(
                                            source()?,
                                            projected_fit,
                                            target_kind,
                                            &cancelled,
                                        )
                                    },
                                    lock_error,
                                )?
                                .sample(target_damage_graph, &cancelled)
                        }
                    };
                    return values.map(|value| {
                        Product::metrics(ComparisonMetrics::TargetDamageGraph(value))
                    });
                }
                if let ComparisonRequest::SpoolTimeGraph(spool_time_graph) = &metrics {
                    if !matches!(pilot, ScheduledPilot::Preset(PilotPreset::All5)) {
                        return Err(EvaluationError::new(
                            "unsupported_graph_pilot",
                            "pilots",
                            "Use All 5 for the Vedmak spool graph.",
                        ));
                    }
                    spool_time_graph.validate()?;
                    crate::refine_spool_graph::validate_fit(fit)?;
                    if cancellation.is_cancelled() {
                        return Err(EvaluationError::new(
                            "cancelled",
                            "evaluation",
                            "Spool graph cancelled.",
                        ));
                    }
                    let prepared = vedmak.get_or_try_init_with(
                        || {
                            crate::refine_target_damage_graph::prepare_vedmak(&db, &|| {
                                cancellation.is_cancelled()
                            })
                        },
                        || {
                            EvaluationError::new(
                                "local_engine_unavailable",
                                "evaluation",
                                "Spool preparation lock unavailable.",
                            )
                        },
                    )?;
                    return crate::refine_spool_graph::sample(
                        &prepared.time,
                        spool_time_graph,
                        &|| cancellation.is_cancelled(),
                    )
                    .map(|v| Product::metrics(ComparisonMetrics::SpoolTimeGraph(v)));
                }
                let result = match pilot {
                    ScheduledPilot::Preset(pilot) => {
                        let scenario = pilot.known_scenario(SETTINGS).ok_or_else(|| {
                            EvaluationError::new(
                                "missing_captured_pilot",
                                "pilots",
                                "Capture a saved pilot first.",
                            )
                        })?;
                        engine.evaluate_fitting(fit, &scenario)
                    }
                    ScheduledPilot::Saved { scenario, .. } => {
                        if matches!(metrics, ComparisonRequest::Propulsion) {
                            local_evaluator()?.evaluate_propulsion(fit, &scenario, true)
                        } else {
                            engine.evaluate_captured(fit, &scenario)
                        }
                    }
                    ScheduledPilot::Local {
                        scenario,
                        metrics,
                        adjustments,
                        ..
                    } => match metrics {
                        LocalFitMetrics::Fitting => {
                            let evaluator = local_evaluator()?;
                            match adjustments
                                .reactive_armor_pattern
                                .and_then(ReactiveArmorPattern::adaptation_weights)
                            {
                                Some(weights) => evaluator
                                    .evaluate_with_rah_incoming_damage(fit, &scenario, weights),
                                None => evaluator.evaluate_fitting(fit, &scenario),
                            }
                        }
                        LocalFitMetrics::ShieldRepair => local_evaluator()?
                            .evaluate_shield_repair_with_security(
                                fit,
                                &scenario,
                                false,
                                adjustments.pilot_security,
                            )
                            .map(|(evaluation, _)| evaluation),
                        LocalFitMetrics::Propulsion => {
                            local_evaluator()?.evaluate_propulsion(fit, &scenario, false)
                        }
                        LocalFitMetrics::TacticalMode => {
                            local_evaluator()?.evaluate_tactical_mode(fit, &scenario)
                        }
                        LocalFitMetrics::WarpScramblers => {
                            local_evaluator()?.evaluate_warp_scramblers(fit, &scenario)
                        }
                        LocalFitMetrics::Mining => {
                            crate::refine_procurer::check_fit(fit)?;
                            crate::refine_procurer::check_pilot(&scenario.pilot)?;
                            return local_evaluator()?
                                .evaluate_mining(fit)
                                .map(|value| Product::metrics(ComparisonMetrics::Mining(value)));
                        }
                        LocalFitMetrics::Activation => {
                            return local_evaluator()?.evaluate_activation(fit, &scenario).map(
                                |value| Product::metrics(ComparisonMetrics::Activation(value)),
                            );
                        }
                        LocalFitMetrics::Targeting => {
                            return local_evaluator()?
                                .evaluate_structure_targeting(fit, &scenario)
                                .map(|value| {
                                    Product::metrics(ComparisonMetrics::StructureTargeting(value))
                                });
                        }
                        LocalFitMetrics::StructureService => {
                            return local_evaluator()?
                                .evaluate_structure_service(fit, &scenario)
                                .map(|value| {
                                    Product::metrics(ComparisonMetrics::StructureService(value))
                                });
                        }
                        LocalFitMetrics::OutgoingRepairs => {
                            return super::fleet::outgoing::evaluate(
                                engine,
                                fit,
                                &scenario,
                                cancellation,
                            )
                            .map(|value| {
                                Product::metrics(ComparisonMetrics::OutgoingRepairs(value))
                            });
                        }
                        LocalFitMetrics::BaySurvival => {
                            return local_evaluator()?
                                .evaluate_bay_survival(fit, &scenario, &|| {
                                    cancellation.is_cancelled()
                                })
                                .map(|value| {
                                    Product::metrics(ComparisonMetrics::BaySurvival(value))
                                });
                        }
                    },
                };
                result.map(|value| Product::metrics(ComparisonMetrics::Fitting(value)))
            },
            move |fit, pilot, setup, cancellation| {
                graph_engines.prepare(fit, pilot, setup, cancellation)
            },
        );
        // Local and fleet data are independent views of the same snapshot.
        scheduler.start_preparation(move || {
            let _ = preparation.local();
        });
        Ok((scheduler, primary.open_fleet()?.clone()))
    }

    // Preview opens before the async runtime. The preparation thread
    // occupies one worker slot and can take queued work before retiring.
    fn start_preparation(&mut self, work: impl FnOnce() + Send + 'static) {
        let shared = self.shared.clone();
        shared.state.lock().unwrap().workers += 1;
        self.preparation = std::thread::Builder::new()
            .name("rufa-local".into())
            .spawn(move || {
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work));
                shared.drain();
            })
            .ok();
        if self.preparation.is_none() {
            self.shared.state.lock().unwrap().workers -= 1;
        }
    }

    #[cfg(test)]
    pub(super) fn with_work(
        work: impl Fn(&Fit, ScheduledPilot, ComparisonRequest, &CancellationToken) -> Outcome
        + Send
        + Sync
        + 'static,
    ) -> Self {
        Self::with_work_and_graphs(
            TEST_WORKERS,
            move |fit, pilot, metrics, _, cancel| {
                work(fit, pilot, metrics, cancel).map(Product::Fit)
            },
            |_, _, _, _| {
                Err(EvaluationError::new(
                    "evaluation_failed",
                    "graph",
                    "Unexpected graph preparation",
                ))
            },
        )
    }

    fn with_work_and_graphs(
        worker_limit: usize,
        work: impl Fn(
            &Fit,
            ScheduledPilot,
            ComparisonRequest,
            Option<ModuleProjections>,
            &CancellationToken,
        ) -> Result<Product, EvaluationError>
        + Send
        + Sync
        + 'static,
        graph_work: impl Fn(
            Arc<Fit>,
            ScheduledPilot,
            graphs::Setup,
            &CancellationToken,
        ) -> Result<graphs::Prepared, EvaluationError>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        Self {
            worker_limit,
            spare_rows: tokio::sync::Semaphore::new(batch::SPARE_ROWS),
            preparation: None,
            shared: Arc::new(Shared {
                ready: std::sync::Condvar::new(),
                state: Mutex::new(State {
                    entries: HashMap::new(),
                    queue: VecDeque::new(),
                    workers: 0,
                    batches: 0,
                    #[cfg(test)]
                    launches: 0,
                    outstanding: 0,
                    cache: cache::Results::default(),
                }),
                work: Arc::new(work),
                graph_work: Arc::new(graph_work),
            }),
        }
    }

    pub(super) async fn evaluate(
        &self,
        fit: Arc<Fit>,
        content_key: [u8; 32],
        pilot: ScheduledPilot,
        metrics: ComparisonRequest,
        request: &CancellationToken,
    ) -> Result<Arc<ComparisonMetrics>, Issue> {
        self.evaluate_with_projections(fit, content_key, pilot, metrics, None, request)
            .await
    }

    pub(super) async fn evaluate_with_projections(
        &self,
        fit: Arc<Fit>,
        content_key: [u8; 32],
        pilot: ScheduledPilot,
        mut metrics: ComparisonRequest,
        owned_modules: Option<ModuleProjections>,
        request: &CancellationToken,
    ) -> Result<Arc<ComparisonMetrics>, Issue> {
        let metric_key = match pilot.local_metrics() {
            Some(key) => key,
            None => MetricKey::new(&metrics, owned_modules)?,
        };
        let key = Key::Fit(content_key, pilot.key(), metric_key);
        if let Some(setup) = graphs::Setup::for_request(&fit, &metrics).map_err(Issue::from)? {
            let source = graphs::Source {
                fit,
                key: content_key,
                pilot,
                setup,
            };
            return self
                .render_graph_with_key(key, source, metrics, request)
                .await;
        }
        let view = FitView::for_request(&mut metrics)?;
        let fallback = metric_key
            .accepts_superset()
            .then(|| (fit.clone(), pilot.clone(), metrics.clone()));
        let policy = if fallback.is_some() {
            Policy::AllowSuperset
        } else {
            Policy::Exact
        };
        let work = self.shared.work.clone();
        let (selected, result) = self
            .schedule_with_policy(key, request, policy, move |cancellation| {
                work(&fit, pilot, metrics, owned_modules, cancellation)
            })
            .await;
        let result = match result {
            Ok(Product::Fit(value)) if selected != key => return Ok(metric_key.project(&value)),
            Err(_) if selected != key && !request.is_cancelled() => {
                // A longer trace or optional fitted attributes can fail on their own.
                let (fit, pilot, metrics) = fallback.expect("superset lookup");
                let work = self.shared.work.clone();
                self.schedule(key, request, move |cancellation| {
                    work(&fit, pilot, metrics, owned_modules, cancellation)
                })
                .await?
            }
            result => result?,
        };
        Ok(view.render(result))
    }

    pub(super) async fn evaluate_ranges(
        &self,
        setup: [u8; 32],
        distances: Vec<f64>,
        sweep: Option<super::fleet::sweep::Sweep>,
        prepare: impl FnOnce(&CancellationToken) -> Result<Formation, EvaluationError> + Send + 'static,
        request: &CancellationToken,
    ) -> Result<Arc<Vec<FleetMetrics>>, Issue> {
        let key = content_hash(&(setup, &distances, &sweep), "fleet")?.into();
        if let Some(Product::Fleet(metrics)) = self.completed(Key::Fleet(key), request)? {
            return Ok(metrics);
        }
        let fitted = self
            .schedule(Key::Formation(setup), request, move |cancel| {
                prepare(cancel).map(|fleet| Product::Formation(Arc::new(fleet)))
            })
            .await?;
        let Product::Formation(fleet) = fitted else {
            unreachable!("formation key returns a fitted fleet")
        };
        self.evaluate_fleet(
            key,
            move |cancel| fleet.measure(&distances, sweep.as_ref(), cancel),
            request,
        )
        .await
    }

    pub(super) async fn evaluate_fleet(
        &self,
        content_key: [u8; 32],
        work: impl FnOnce(&CancellationToken) -> Result<Vec<FleetMetrics>, EvaluationError>
        + Send
        + 'static,
        request: &CancellationToken,
    ) -> Result<Arc<Vec<FleetMetrics>>, Issue> {
        match self
            .schedule(Key::Fleet(content_key), request, move |cancellation| {
                work(cancellation).map(|metrics| Product::Fleet(Arc::new(metrics)))
            })
            .await?
        {
            Product::Fleet(result) => Ok(result),
            _ => unreachable!("fleet cache key returns fleet metrics"),
        }
    }

    pub(super) async fn evaluate_fighter_attack(
        &self,
        attacker: FleetFit,
        recipient: FleetFit,
        pilot: FleetPilot,
        attack: Attack,
        sweep: Option<super::fleet::sweep::Sweep>,
        request: &CancellationToken,
    ) -> Result<Arc<Vec<FleetMetrics>>, Issue> {
        let source = graphs::Source::fighters(attacker, Some(recipient), pilot, attack.active)?;
        let key = Key::Fleet(content_hash(&(source.key, pilot, attack, &sweep), "fleet")?.into());
        let result = self
            .schedule_graph(key, source, request, move |prepared, cancel| {
                let graphs::Prepared::Fighters(pair) = prepared else {
                    unreachable!("fighter setup returns the fitted pair")
                };
                pair.fleet(attack, sweep.as_ref(), cancel)
                    .map(|m| Product::Fleet(Arc::new(m)))
            })
            .await
            .map_err(|mut issue| {
                if issue.field == "metrics" {
                    issue.field = "fleet.links".into();
                }
                issue
            })?;
        let Product::Fleet(metrics) = result else {
            unreachable!("fleet cache key returns fleet metrics")
        };
        Ok(metrics)
    }

    pub(super) async fn evaluate_fighter_graph(
        &self,
        attacker: &super::Revision,
        recipient: Option<&super::Revision>,
        graph: Box<crate::FighterRangeGraphRequest>,
        request: &CancellationToken,
    ) -> Result<Arc<ComparisonMetrics>, Issue> {
        let source = graphs::Source::fighters(
            attacker.into(),
            recipient.map(FleetFit::from),
            graph.target_pilot.unwrap_or(FleetPilot::All5),
            true,
        )?;
        let metrics = ComparisonRequest::FighterRangeGraph(graph);
        let key = Key::Fit(
            source.key,
            source.pilot.key(),
            MetricKey::new(&metrics, None)?,
        );
        self.render_graph_with_key(key, source, metrics, request)
            .await
    }

    pub(super) async fn evaluate_report(
        &self,
        engine: Arc<RefineEvaluator>,
        revision: &super::Revision,
        pilot: PilotPreset,
        efs: bool,
        incoming_damage_weights: Option<[f64; 4]>,
        request: &CancellationToken,
    ) -> Result<Arc<crate::refine_report::FitReport>, Issue> {
        let (pilot, _) = revision.pilot(pilot, None)?;
        let saved = revision.saved_combat_profiles();
        if incoming_damage_weights.is_some() && !saved.global_incoming_damage {
            return Err(Issue::new(
                "unsupported_export_option",
                "incoming_damage_weights",
                "This revision does not use a global damage pattern. Omit incoming_damage_weights to use its own pattern.",
                false,
            ));
        }
        let field = if incoming_damage_weights.is_some() {
            "incoming_damage_weights"
        } else {
            "revision"
        };
        let profiles = super::combat_profiles::CombatProfileRequest {
            incoming_damage_weights,
            target: None,
        }
        .resolve(saved, field)?;
        let profile_key = CombatProfileKey::new(profiles.incoming_damage_weights, profiles.target);
        let options = crate::refine_report::ReportOptions {
            efs,
            incoming_damage_weights: profiles.incoming_damage_weights,
            target_resists: profiles.target.refine_resists().map_err(Issue::from)?,
        };
        let hisec_fit_implants = revision.has_captured_hisec_fit_implants();
        let key = Key::Report {
            fit: revision.content_hash,
            pilot: pilot.key(),
            efs,
            combat: profile_key,
            hisec_fit_implants,
        };
        let fit = revision.fit.clone();
        match self
            .schedule(key, request, move |_| {
                let preset;
                let (scenario, captured) = match &pilot {
                    ScheduledPilot::Preset(pilot) => {
                        let settings = if hisec_fit_implants {
                            LOCAL_SETTINGS
                        } else {
                            SETTINGS
                        };
                        preset = pilot.known_scenario(settings).expect("preset pilot");
                        (&preset, false)
                    }
                    ScheduledPilot::Saved { scenario, .. } => (scenario.as_ref(), true),
                    ScheduledPilot::Local { .. } => {
                        unreachable!("a workspace report uses a preset or saved pilot")
                    }
                };
                engine
                    .evaluate_report(&fit, scenario, captured, options)
                    .map(|report| Product::Report(Arc::from(report)))
            })
            .await?
        {
            Product::Report(report) => Ok(report),
            _ => unreachable!("report cache key returns report metrics"),
        }
    }

    async fn render_graph_with_key(
        &self,
        key: Key,
        source: graphs::Source,
        metrics: ComparisonRequest,
        request: &CancellationToken,
    ) -> Result<Arc<ComparisonMetrics>, Issue> {
        match self
            .schedule_graph(key, source, request, move |prepared, cancel| {
                prepared.render(&metrics, cancel).map(Product::metrics)
            })
            .await?
        {
            Product::Fit(result) => Ok(result),
            _ => unreachable!("fit key returns fit result"),
        }
    }

    // A finished result can outlive its fitted inputs. Check before re-running preparation.
    fn completed(&self, key: Key, request: &CancellationToken) -> Result<Option<Product>, Issue> {
        if request.is_cancelled() {
            return Err(cancelled());
        }
        Ok(self.shared.state.lock().unwrap().cache.get(key))
    }

    async fn schedule_graph(
        &self,
        key: Key,
        source: graphs::Source,
        request: &CancellationToken,
        render: impl FnOnce(&graphs::Prepared, &CancellationToken) -> Result<Product, EvaluationError>
        + Send
        + 'static,
    ) -> Result<Product, Issue> {
        if let Some(result) = self.completed(key, request)? {
            return Ok(result);
        }
        let setup_key = Key::GraphSetup(
            source.key,
            source.pilot.key(),
            content_hash(&source.setup, "metrics")?.into(),
        );
        let prepare = self.shared.graph_work.clone();
        let fitted = self
            .schedule(setup_key, request, move |cancel| {
                prepare(source.fit, source.pilot, source.setup, cancel)
                    .map(|value| Product::Prepared(Arc::new(value)))
            })
            .await?;
        let Product::Prepared(prepared) = fitted else {
            unreachable!("graph setup key returns fitted inputs")
        };
        self.schedule(key, request, move |cancel| render(&prepared, cancel))
            .await
    }

    pub(super) async fn evaluate_remote_graph(
        &self,
        key: [u8; 32],
        fit_key: [u8; 32],
        fit: Arc<Fit>,
        graph: RemoteRepairGraphRequest,
        request: &CancellationToken,
    ) -> Result<Arc<RemoteRepairGraphValues>, Issue> {
        let source = graphs::Source::remote(fit, fit_key, graph.pilot);
        match self
            .schedule_graph(
                Key::RemoteGraph(key),
                source,
                request,
                move |prepared, cancel| {
                    let graphs::Prepared::Remote(pair) = prepared else {
                        unreachable!()
                    };
                    pair.range(&graph, cancel)
                        .map(|value| Product::RemoteGraph(Arc::new(value)))
                },
            )
            .await?
        {
            Product::RemoteGraph(result) => Ok(result),
            _ => unreachable!("remote graph cache key returns graph"),
        }
    }

    pub(super) async fn evaluate_remote_time_graph(
        &self,
        key: [u8; 32],
        fit_key: [u8; 32],
        fit: Arc<Fit>,
        graph: RemoteRepairTimeRequest,
        request: &CancellationToken,
    ) -> Result<Arc<RemoteRepairTimeValues>, Issue> {
        let source = graphs::Source::remote(fit, fit_key, graph.pilot);
        let result = self
            .schedule_graph(
                Key::RemoteTimeGraph(key),
                source,
                request,
                move |prepared, cancel| {
                    let graphs::Prepared::Remote(pair) = prepared else {
                        unreachable!()
                    };
                    pair.time(&graph, cancel)
                        .map(|value| Product::RemoteTimeGraph(Arc::new(value)))
                },
            )
            .await
            .map_err(|mut issue| {
                // Fitting is shared with the range graph. Report failures on the caller's field.
                if issue.field == "remote_repair_graph" {
                    issue.field = "remote_repair_time_graph".into();
                }
                issue
            })?;
        match result {
            Product::RemoteTimeGraph(result) => Ok(result),
            _ => unreachable!("remote time graph key returns graph"),
        }
    }

    pub(super) async fn evaluate_overrides(
        &self,
        engine: Arc<RefineEvaluator>,
        fit: Arc<Fit>,
        pilot: ScheduledPilot,
        values: Vec<crate::refine_data::AttributeValue>,
        request: &CancellationToken,
    ) -> Result<(Arc<ComparisonMetrics>, Arc<ComparisonMetrics>), Issue> {
        let hash = content_hash(&*fit, "fit")?.into();
        let disabled = self
            .evaluate(
                fit.clone(),
                hash,
                pilot.clone(),
                ComparisonRequest::Fitting,
                request,
            )
            .await?;
        if values.is_empty() {
            return Ok((disabled.clone(), disabled));
        }
        let key = Key::Fit(
            hash,
            pilot.key(),
            MetricKey::AttributeOverrides(content_hash(&values, "attribute_overrides")?.into()),
        );
        let ScheduledPilot::Saved { scenario, .. } = pilot else {
            unreachable!("override comparisons use the saved pilot")
        };
        let enabled = self
            .schedule(key, request, move |cancel| {
                engine
                    .evaluate_with_overrides(&fit, &scenario, &values, cancel)
                    .map(|metrics| Product::Fit(Arc::new(ComparisonMetrics::Fitting(metrics))))
            })
            .await?;
        match enabled {
            Product::Fit(enabled) => Ok((disabled, enabled)),
            _ => unreachable!("override key returns fitting results"),
        }
    }

    pub(super) async fn evaluate_search_candidate(
        &self,
        fit: Arc<Fit>,
        content_key: [u8; 32],
        pilot: ScheduledPilot,
        request: &CancellationToken,
    ) -> Result<Arc<ComparisonMetrics>, Issue> {
        let key = Key::Fit(content_key, pilot.key(), MetricKey::Fitting);
        let work = self.shared.work.clone();
        match self
            .schedule_with_policy(key, request, Policy::FinishRunning, move |cancellation| {
                work(&fit, pilot, ComparisonRequest::Fitting, None, cancellation)
            })
            .await
            .1?
        {
            Product::Fit(result) => Ok(result),
            _ => unreachable!("fit cache key returns fit metrics"),
        }
    }

    async fn schedule(
        &self,
        key: Key,
        request: &CancellationToken,
        work: impl FnOnce(&CancellationToken) -> Result<Product, EvaluationError> + Send + 'static,
    ) -> Result<Product, Issue> {
        self.schedule_with_policy(key, request, Policy::Exact, work)
            .await
            .1
    }

    async fn schedule_with_policy(
        &self,
        key: Key,
        request: &CancellationToken,
        policy: Policy,
        work: impl FnOnce(&CancellationToken) -> Result<Product, EvaluationError> + Send + 'static,
    ) -> (Key, Result<Product, Issue>) {
        if request.is_cancelled() {
            return (key, Err(cancelled()));
        }
        let (key, ticket, launch) = self.admit(
            &mut self.shared.state.lock().unwrap(),
            key,
            policy,
            work,
            || {
                let (tx, rx) = oneshot::channel();
                (Delivery::Single(tx), rx)
            },
        );
        if launch {
            self.launch();
        }
        let (mut waiter, mut receiver) = match ticket {
            Ticket::Ready(result) => return (key, result),
            Ticket::Pending(w, r) => (w, r),
        };
        let mut wait_for_result = false;
        let result = loop {
            tokio::select! {
                biased;
                _ = request.cancelled(), if !wait_for_result => {
                    if !matches!(policy, Policy::FinishRunning) {
                        break Err(cancelled());
                    }
                    let entry = waiter.entry.clone();
                    let started = entry.started.lock().unwrap();
                    if !*started {
                        // Unsubscribe before a queued worker can announce its start.
                        drop(waiter);
                        break Err(cancelled());
                    }
                    wait_for_result = true;
                }
                reply = &mut receiver => {
                    waiter.delivered = true;
                    break reply.map_err(|_| stopped()).and_then(|result| result.map_err(Issue::from));
                }
            }
        };
        (key, result)
    }

    fn launch(&self) {
        let shared = self.shared.clone();
        tokio::task::spawn_blocking(move || shared.drain());
    }

    fn admit<T>(
        &self,
        state: &mut State,
        key: Key,
        policy: Policy,
        work: impl FnOnce(&CancellationToken) -> Result<Product, EvaluationError> + Send + 'static,
        reply: impl FnOnce() -> (Delivery, T),
    ) -> (Key, Ticket<T>, bool) {
        use std::collections::hash_map::Entry as Slot;
        let (key, cached) = state.lookup(key, matches!(policy, Policy::AllowSuperset));
        if let Some(value) = cached {
            return (key, Ticket::Ready(Ok(value)), false);
        }
        let mut start = false;
        let job = match state.entries.entry(key) {
            Slot::Occupied(slot) => slot.into_mut(),
            Slot::Vacant(_) if state.outstanding >= MAX_EVALUATIONS => {
                let issue = Issue::new(
                    "resource_limit",
                    "evaluation",
                    "The evaluation queue is full. Retry after work finishes.",
                    true,
                );
                return (key, Ticket::Ready(Err(issue)), false);
            }
            Slot::Vacant(slot) => {
                let entry = Arc::new(Entry {
                    cancel: CancellationToken::new(),
                    started: Mutex::new(false),
                });
                state.queue.push_back(Pending {
                    key,
                    entry: entry.clone(),
                    work: Box::new(work),
                });
                state.outstanding += 1;
                if state.batches > 0 {
                    self.shared.ready.notify_one();
                }
                start = state.workers < self.worker_limit;
                if start {
                    state.workers += 1;
                    #[cfg(test)]
                    {
                        state.launches += 1;
                    }
                }
                slot.insert(InFlight {
                    entry,
                    listeners: Vec::with_capacity(1),
                    next_id: 0,
                })
            }
        };
        let (listener, receiver) = reply();
        let id = job.next_id;
        job.next_id += 1;
        job.listeners.push((id, listener));
        let waiter = Waiter {
            id,
            delivered: false,
            shared: self.shared.clone(),
            key,
            entry: job.entry.clone(),
        };
        (key, Ticket::Pending(waiter, receiver), start)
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
    id: u64,
    delivered: bool,
    shared: Arc<Shared>,
    key: Key,
    entry: Arc<Entry>,
}

impl Drop for Waiter {
    fn drop(&mut self) {
        if self.delivered {
            return;
        }
        let mut state = self.shared.state.lock().unwrap();
        if let Some(job) = state.entries.get_mut(&self.key)
            && Arc::ptr_eq(&job.entry, &self.entry)
        {
            job.listeners.retain(|(id, _)| *id != self.id);
            if job.listeners.is_empty() {
                state.entries.remove(&self.key);
                self.entry.cancel.cancel();
                if let Some(i) = state
                    .queue
                    .iter()
                    .position(|p| Arc::ptr_eq(&p.entry, &self.entry))
                {
                    state.queue.remove(i);
                    state.outstanding -= 1;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CapacitorTrace, Damage, Evaluation};
    use std::sync::{
        Condvar,
        atomic::{AtomicUsize, Ordering},
    };

    fn fit() -> Arc<Fit> {
        Arc::new(Fit::from_modules(602, Vec::new()))
    }
    fn result() -> Arc<ComparisonMetrics> {
        Arc::new(ComparisonMetrics::Fitting(Evaluation {
            resources: Default::default(),
            modules: vec![],
            missing_skills: Default::default(),
            fitting_issues: vec![],
            paper_dps: Damage::default(),
            paper_volley_hp: Damage::default(),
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
        }))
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
        let scheduler = Scheduler::with_work(move |_, _, _, _| {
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
    #[ignore = "requires the pinned Pyfa database via RUFA_EVE_DB"]
    fn independent_local_candidates_run_together_and_stop_at_batch_cancellation() {
        runtime().block_on(async {
            let db = std::env::var_os("RUFA_EVE_DB").unwrap();
            let mut preview = super::super::Preview::open(std::path::Path::new(&db)).unwrap();
            let (scheduler, calls, gate) = blocked_scheduler();
            preview.scheduler = Arc::try_unwrap(scheduler).ok().unwrap();
            let candidates = [602, 587, 603, 629].map(|ship| {
                serde_json::json!({
                    "fit": {"ship_type_id": ship, "modules": []},
                    "pilot": {"default_skill_level": 5, "skill_levels": {}}
                })
            });
            let input =
                serde_json::from_value(serde_json::json!({"candidates": candidates})).unwrap();
            let cancel = CancellationToken::new();
            let token = cancel.clone();
            let work = tokio::spawn(async move { preview.evaluate_local(input, &token).await });
            until(|| calls.load(Ordering::SeqCst) == TEST_WORKERS).await;
            cancel.cancel();
            let error = work.await.unwrap().unwrap_err();
            assert_eq!(error.code, "cancelled");
            gate.open();
            assert_eq!(calls.load(Ordering::SeqCst), TEST_WORKERS);
        });
    }

    #[test]
    #[ignore = "requires the pinned Pyfa database via RUFA_EVE_DB"]
    fn independent_local_candidates_share_live_rows_after_a_subscriber_disconnects() {
        runtime().block_on(async {
            let db = std::env::var_os("RUFA_EVE_DB").unwrap();
            let mut preview = super::super::Preview::open(std::path::Path::new(&db)).unwrap();
            let (scheduler, calls, gate) = blocked_scheduler();
            preview.scheduler = Arc::try_unwrap(scheduler).ok().unwrap();
            let preview = Arc::new(preview);
            let shared = &preview.scheduler.shared;
            let start = |ships: Vec<u32>| {
                let preview = preview.clone();
                let candidates: Vec<_> = ships
                    .into_iter()
                    .map(|id| serde_json::json!({"fit":{"ship_type_id":id,"modules":[]}}))
                    .collect();
                let input = serde_json::from_value(serde_json::json!({
                    "pilot":{"default_skill_level":5,"skill_levels":{}},
                    "candidates":candidates
                }))
                .unwrap();
                tokio::spawn(async move {
                    preview
                        .evaluate_local(input, &CancellationToken::new())
                        .await
                })
            };
            let waiters = || {
                shared
                    .state
                    .lock()
                    .unwrap()
                    .entries
                    .values()
                    .map(|job| job.listeners.len())
                    .sum::<usize>()
            };
            let first = start(vec![602; batch::SPARE_ROWS]);
            until(|| calls.load(Ordering::SeqCst) == 1 && waiters() == batch::SPARE_ROWS).await;
            // The first call has left one spare slot for the second.
            let joined = start(vec![602; 128]);
            let second = 2;
            until(|| waiters() == batch::SPARE_ROWS + second).await;
            // No spare slots remain. The last call joins the same slow
            // calculation and needs a slot for its second, independent row.
            let late = start(vec![602, 587]);
            until(|| waiters() == batch::SPARE_ROWS + second + 1).await;
            first.abort();
            assert!(first.await.unwrap_err().is_cancelled());
            // A returned slot must wake the late batch without waiting for
            // the shared calculation to finish.
            until(|| calls.load(Ordering::SeqCst) == 2).await;
            assert_eq!(waiters(), second + 2);
            gate.open();
            for (task, count) in [(joined, 128), (late, 2)] {
                let rows = task.await.unwrap().unwrap();
                assert_eq!(rows.variants.len(), count);
                assert!(
                    rows.variants
                        .iter()
                        .all(|r| matches!(r, super::super::LocalVariant::Complete { .. }))
                );
            }
            assert_eq!(calls.load(Ordering::SeqCst), 2);
            until(|| shared.state.lock().unwrap().workers == 0).await;
            assert_eq!(
                preview.scheduler.spare_rows.available_permits(),
                batch::SPARE_ROWS
            );
        });
    }

    #[test]
    #[ignore = "requires the pinned Pyfa database via RUFA_EVE_DB"]
    fn independent_local_candidates_leave_room_for_every_admitted_comparison() {
        use super::super::{LocalVariant, MAX_COMPARISONS, Preview};
        use futures_util::future::join_all;
        use serde_json::json;

        runtime().block_on(async {
            let db = std::env::var_os("RUFA_EVE_DB").unwrap();
            let mut preview = Preview::open(std::path::Path::new(&db)).unwrap();
            for abandoned in 0..=MAX_WORKERS {
                let (scheduler, started, gate) = blocked_scheduler();
                preview.scheduler = Arc::try_unwrap(scheduler).ok().unwrap();
                preview.scheduler.worker_limit = MAX_WORKERS;
                let shared = &preview.scheduler.shared;
                let cancel = CancellationToken::new();
                let ships = [
                    602, 587, 603, 629, 621, 620, 623, 622, 607, 645, 626, 627, 650, 583, 24698,
                    3514,
                ];
                if abandoned > 0 {
                    // Hold the old jobs on their workers after their canceled
                    // comparison has released its row and comparison permits.
                    let token = CancellationToken::new();
                    let candidates: Vec<_> = ships[..abandoned]
                        .iter()
                        .map(|id| json!({"fit": {"ship_type_id": id}}))
                        .collect();
                    let input = serde_json::from_value(json!({
                        "pilot": {"default_skill_level": 2, "skill_levels": {}},
                        "candidates": candidates
                    }))
                    .unwrap();
                    let (canceled, ()) =
                        tokio::join!(preview.evaluate_local(input, &token), async {
                            until(|| started.load(Ordering::SeqCst) == abandoned).await;
                            token.cancel();
                        });
                    assert_eq!(canceled.unwrap_err().code, "cancelled");
                    assert_eq!(shared.state.lock().unwrap().outstanding, abandoned);
                }
                let calls = (0..MAX_COMPARISONS).map(|i| {
                    // Distinct pilots for the first two windows. Later calls
                    // each start at a different hull before reusing shared work.
                    let level = match i {
                        0 => 5,
                        1 => 3,
                        _ => 0,
                    };
                    let mut order = ships;
                    order.rotate_left(i);
                    let candidates = order.map(|id| json!({"fit": {"ship_type_id": id}}));
                    let input = serde_json::from_value(json!({
                        "pilot": {"default_skill_level": level, "skill_levels": {}},
                        "candidates": candidates
                    }))
                    .unwrap();
                    preview.evaluate_local(input, &cancel)
                });
                let (results, ()) = tokio::join!(biased;
                    join_all(calls),
                    async {
                        let admitted = MAX_COMPARISONS + batch::SPARE_ROWS;
                        until(|| {
                            shared.state.lock().unwrap().outstanding
                                == admitted + abandoned
                        }).await;
                        assert_eq!(preview.comparisons.available_permits(), 0);
                        gate.open();
                    }
                );
                for rows in results {
                    let variants = rows.unwrap().variants;
                    assert_eq!(variants.len(), ships.len());
                    for (i, row) in variants.iter().enumerate() {
                        assert!(
                            matches!(row, LocalVariant::Complete { index, .. } if *index == i),
                            "{abandoned} abandoned jobs: {row:?}"
                        );
                    }
                }
                assert_eq!(preview.comparisons.available_permits(), MAX_COMPARISONS);
                assert_eq!(
                    preview.scheduler.spare_rows.available_permits(),
                    batch::SPARE_ROWS
                );
            }
        });
    }

    #[test]
    #[ignore = "requires the pinned Pyfa database via RUFA_EVE_DB"]
    fn independent_local_candidates_keep_moving_while_one_is_blocked() {
        runtime().block_on(async {
            let db = std::env::var_os("RUFA_EVE_DB").unwrap();
            let mut preview = super::super::Preview::open(std::path::Path::new(&db)).unwrap();
            // An overlapping comparison must not force a later batch to
            // serialize behind its first unfinished row.
            for occupied in [0, 1, super::super::MAX_COMPARISONS - 1] {
                let _others = preview.comparisons.try_acquire_many(occupied as u32).unwrap();
                for position in [0, 1, batch::WINDOW / 2, batch::WINDOW - 1, batch::WINDOW] {
                    let gate = TestGate(Arc::new((Mutex::new(false), Condvar::new())));
                    let blocked = gate.0.clone();
                    let finished = Arc::new(AtomicUsize::new(0));
                    let counter = finished.clone();
                    preview.scheduler = Scheduler::with_work(move |fit, _, _, _| {
                        if fit.ship_type_id == 602 {
                            let (lock, condition) = &*blocked;
                            let mut open = lock.lock().unwrap();
                            while !*open {
                                open = condition.wait(open).unwrap();
                            }
                        }
                        counter.fetch_add(1, Ordering::SeqCst);
                        Ok(result())
                    });
                    // The blocked row must not keep later windows from being submitted.
                    let mut candidates = [
                        602, 587, 603, 629, 621, 620, 623, 622, 607, 645, 626, 627, 650, 583, 24698, 3514,
                        12733,
                    ]
                    .map(|ship| {
                        serde_json::json!({
                            "fit": {"ship_type_id": ship, "modules": []},
                            "pilot": {"default_skill_level": 5, "skill_levels": {}}
                        })
                    });
                    candidates.swap(0, position);
                    let input =
                        serde_json::from_value(serde_json::json!({"candidates": candidates})).unwrap();
                    let token = CancellationToken::new();
                    let (rows, ()) = tokio::join!(
                        preview.evaluate_local(input, &token),
                        async {
                            until(|| finished.load(Ordering::SeqCst) == candidates.len() - 1).await;
                            gate.open();
                        }
                    );
                    let variants = rows.unwrap().variants;
                    assert_eq!(variants.len(), candidates.len());
                    for (i, row) in variants.iter().enumerate() {
                        assert!(matches!(row, super::super::LocalVariant::Complete { index, .. } if *index == i));
                    }
                }
            }
        });
    }

    async fn capacitor_workspace() -> (super::super::Preview, u64, u64) {
        use super::super::model::Imported;
        use super::super::{CAPACITOR_EXAMPLE_EFT, DeriveFit, DeriveResult, ImportFormat, Preview};

        let db = std::env::var_os("RUFA_EVE_DB").unwrap();
        let preview = Preview::open(std::path::Path::new(&db)).unwrap();
        let token = CancellationToken::new();
        let DeriveResult::Import { workspace, inputs } = preview
            .derive(
                DeriveFit::Import {
                    workspace: None,
                    format: ImportFormat::Eft,
                    ship_type_id: None,
                    inputs: vec![CAPACITOR_EXAMPLE_EFT.to_owned()],
                },
                &token,
            )
            .await
            .unwrap()
        else {
            unreachable!()
        };
        let Imported::Accepted { revision, .. } = &inputs[0] else {
            panic!("invalid example")
        };
        (preview, workspace, revision.id)
    }

    #[test]
    #[ignore = "requires the pinned Pyfa database via RUFA_EVE_DB"]
    fn revision_comparisons_share_duplicate_work_and_keep_pilot_and_error_order() {
        use super::super::EvaluateFits;
        runtime().block_on(async {
            let (mut preview, workspace, id) = capacitor_workspace().await;
            let token = CancellationToken::new();
            for reserved in [0, batch::SPARE_ROWS] {
                let (scheduler, calls, gate) = blocked_scheduler();
                preview.scheduler = Arc::try_unwrap(scheduler).ok().unwrap();
                let request = EvaluateFits {
                    workspace,
                    revisions: vec![id, 999, id, id],
                    pilots: vec![PilotPreset::All0, PilotPreset::All5, PilotPreset::Captured],
                    metrics: ComparisonRequest::Fitting,
                };
                let held = preview
                    .scheduler
                    .spare_rows
                    .try_acquire_many(reserved as u32)
                    .unwrap();
                let (work, ()) = tokio::join!(preview.evaluate(request, &token), async {
                    if reserved == batch::SPARE_ROWS {
                        until(|| calls.load(Ordering::SeqCst) == 1).await;
                    }
                    drop(held);
                    until(|| calls.load(Ordering::SeqCst) == TEST_WORKERS).await;
                    gate.open();
                });
                let result = serde_json::to_value(work.unwrap()).unwrap();
                let rows = result["variants"].as_array().unwrap();
                assert_eq!(rows.len(), 12);
                for (index, row) in rows.iter().enumerate() {
                    let revision = [id, 999, id, id][index / 3];
                    assert_eq!(row["revision"], revision);
                    assert_eq!(row["pilot"], ["all_0", "all_5", "captured"][index % 3]);
                    if revision == 999 {
                        assert_eq!(row["issue"]["code"], "unknown_revision");
                        assert_eq!(row["issue"]["field"], "revisions[1]");
                    } else if index % 3 == 2 {
                        assert_eq!(row["outcome"], "failed");
                    } else {
                        assert_eq!(row["outcome"], "complete");
                    }
                }
                assert_eq!(calls.load(Ordering::SeqCst), 2);
            }
        });
    }

    fn count_evaluations(preview: &mut super::super::Preview) -> Arc<AtomicUsize> {
        let normal = preview.scheduler.shared.work.clone();
        let prepare = preview.scheduler.shared.graph_work.clone();
        let work = Arc::new(AtomicUsize::new(0));
        let calls = work.clone();
        let setups = work.clone();
        preview.scheduler = Scheduler::with_work_and_graphs(
            TEST_WORKERS,
            move |fit, pilot, metrics, projections, cancel| {
                calls.fetch_add(1, Ordering::SeqCst);
                normal(fit, pilot, metrics, projections, cancel)
            },
            move |fit, pilot, setup, cancel| {
                setups.fetch_add(1, Ordering::SeqCst);
                prepare(fit, pilot, setup, cancel)
            },
        );
        work
    }

    #[test]
    #[ignore = "requires the pinned Pyfa database via RUFA_EVE_DB"]
    fn independent_local_candidates_reuse_a_shortlist_after_scanning_new_fits() {
        use serde_json::json;

        runtime().block_on(async {
            let db = std::env::var_os("RUFA_EVE_DB").unwrap();
            let mut preview = super::super::Preview::open(std::path::Path::new(&db)).unwrap();
            let work = count_evaluations(&mut preview);
            let cancel = CancellationToken::new();
            // A pilot revisits one batch, scans five disjoint batches of
            // alternatives and returns to the same controls in reverse order.
            let input = |level, reverse| {
                let mut rows: Vec<_> = (0..128)
                    .map(|n| [1, 4, 16, 64].map(|step| 210 + (n / step) % 4))
                    .collect();
                if reverse {
                    rows.reverse();
                }
                serde_json::from_value(json!({
                    "pilot":{"default_skill_level":level,"skill_levels":{}},
                    "candidates":{
                        "base":{"ship_type_id":602,"modules":vec![json!({"type_id":499});4]},
                        "vary":[{"charge_at":0},{"charge_at":1},{"charge_at":2},{"charge_at":3}],
                        "rows":rows,
                    }
                }))
                .unwrap()
            };
            let mut reference = Vec::new();
            for (i, level) in [5, 5, 0, 1, 2, 3, 4, 5, 0].into_iter().enumerate() {
                let before = work.load(Ordering::SeqCst);
                let reversed = i == 7;
                let reply = preview
                    .evaluate_local(input(level, reversed), &cancel)
                    .await
                    .unwrap();
                let mut fits = Vec::new();
                for row in reply.variants {
                    let row = serde_json::to_value(row).unwrap();
                    assert_eq!(row["outcome"], "complete", "{row}");
                    fits.push(row["metrics"].clone());
                }
                assert_eq!(fits.len(), 128);
                if reversed {
                    fits.reverse();
                }
                if i == 0 {
                    reference = fits;
                } else if level == 5 {
                    assert_eq!(fits, reference);
                }
                let measured = work.load(Ordering::SeqCst) - before;
                let expected = if i > 0 && level == 5 { 0 } else { 128 };
                assert_eq!(measured, expected, "call {i}, skill level {level}");
            }
        });
    }

    #[test]
    #[ignore = "requires the pinned Pyfa database via RUFA_EVE_DB"]
    fn independent_local_candidates_reuse_a_whole_magazine_sweep() {
        use serde_json::json;

        // A full result distinguishes all four slot assignments. Projected
        // totals and diagnostics are identical for these four basic missiles.
        async fn compare(columns: Option<[&str; 2]>, unique: usize) {
            let db = std::env::var_os("RUFA_EVE_DB").unwrap();
            let mut preview = super::super::Preview::open(std::path::Path::new(&db)).unwrap();
            let work = count_evaluations(&mut preview);
            let modules: Vec<_> = (0..4)
                .map(|i| json!({"type_id":499,"slot_index":i}))
                .collect();
            let vary: Vec<_> = (0..4).map(|i| json!({"charge_at":i})).collect();
            let cancel = CancellationToken::new();
            let mut first = Vec::new();
            for level in [5, 5, 0] {
                let before = work.load(Ordering::SeqCst);
                let mut results = Vec::new();
                for start in [0, 128] {
                    let rows: Vec<_> = (start..start + 128)
                        .map(|n| [1, 4, 16, 64].map(|stride| 210 + (n / stride) % 4))
                        .collect();
                    let input = serde_json::from_value(json!({
                        "pilot":{"default_skill_level":level,"skill_levels":{}},
                        "candidates":{"base":{"ship_type_id":602,"modules":modules},
                                      "vary":vary,"rows":rows},
                        "columns": columns
                    }))
                    .unwrap();
                    let launched = || preview.scheduler.shared.state.lock().unwrap().launches;
                    let before = launched();
                    let result = preview.evaluate_local(input, &cancel).await.unwrap();
                    let starts = launched() - before;
                    assert!(
                        starts <= preview.scheduler.worker_limit,
                        "started {starts} blocking tasks in a single sweep"
                    );
                    until(|| preview.scheduler.shared.state.lock().unwrap().workers == 0).await;
                    let order = result.row_to_variant.unwrap();
                    assert_eq!(order.len(), 128);
                    if unique == 1 {
                        assert_eq!(order, vec![0; 128]);
                        assert_eq!(result.variants.len(), 1);
                    } else if columns.is_some() {
                        assert!(order.into_iter().all(|index| index < result.variants.len()));
                        assert!(result.variants.len() <= unique);
                    } else {
                        assert!(order.into_iter().eq(0..128));
                        assert_eq!(result.variants.len(), 128);
                    }
                    for row in result.variants {
                        let row = serde_json::to_value(row).unwrap();
                        assert_eq!(row["outcome"], "complete", "{row}");
                        results.push(row);
                    }
                }
                let calls = work.load(Ordering::SeqCst) - before;
                if first.is_empty() {
                    assert_eq!(calls, unique);
                    first = results;
                } else if level == 5 {
                    assert_eq!(results, first);
                    assert_eq!(calls, 0, "an immediate replay must reuse both batches");
                } else {
                    assert_ne!(results, first);
                    assert_eq!(
                        calls, unique,
                        "changing the pilot requires new calculations"
                    );
                }
            }
        }
        runtime().block_on(async {
            compare(None, 256).await;
            // Four launchers with four damage types form 35 unordered mixes.
            compare(Some(["paper_dps_em", "paper_volley_hp_kinetic"]), 35).await;
            compare(Some(["paper_dps", "cpu_free_tf"]), 1).await;
        });
    }

    async fn fighter_workspace() -> (super::super::Preview, u64, u64, u64) {
        use super::super::{DeriveResult, model::Imported};
        use serde_json::json;

        let (preview, workspace, _) = capacitor_workspace().await;
        let cancel = CancellationToken::new();
        let registration = serde_json::from_value(json!({
            "operation": "register", "workspace": workspace, "title": "Thanatos",
            "fit": {"ship_type_id": 23911, "fighters": [{
                "active": true, "quantity": 6, "type_id": 23059, "active_effect_ids": [6431, 6465]
            }]}
        }))
        .unwrap();
        let DeriveResult::Register { revision, .. } =
            preview.derive(registration, &cancel).await.unwrap()
        else {
            panic!("expected registered source")
        };
        let input = serde_json::from_value(json!({
            "operation": "import", "workspace": workspace,
            "inputs": ["[Kestrel, Target]\n\n[Empty Med slot]\nSmall Shield Extender I\n"]
        }))
        .unwrap();
        let DeriveResult::Import { inputs, .. } = preview.derive(input, &cancel).await.unwrap()
        else {
            panic!("expected a target")
        };
        let Imported::Accepted {
            revision: target, ..
        } = &inputs[0]
        else {
            panic!("target was rejected")
        };
        (preview, workspace, revision.id, target.id)
    }

    #[test]
    #[ignore = "requires the pinned Pyfa database via RUFA_EVE_DB"]
    fn fleet_range_changes_reuse_ships_until_a_pilot_or_link_changes() {
        use super::super::DeriveResult;
        use serde_json::json;

        runtime().block_on(async {
            let cancel = CancellationToken::new();
            let db = std::env::var_os("RUFA_EVE_DB").unwrap();
            let preview = super::super::Preview::open(std::path::Path::new(&db)).unwrap();
            let input = serde_json::from_value(json!({
                "operation":"register", "title":"Basilisk",
                "fit":{"ship_type_id":11985,"modules":[{"type_id":3608},{"type_id":12102}]}
            })).unwrap();
            let DeriveResult::Register { workspace, revision, .. } =
                preview.derive(input, &cancel).await.unwrap() else {panic!("registration")};
            let request = |pilot, from, to, repair, transfer| serde_json::from_value(json!({
                "workspace":workspace,"fleet":{
                    "ships":[{"id":"a","pilot":pilot,"revision":revision.id},
                             {"id":"b","pilot":"all_5","revision":revision.id}],
                    "links":[
                        {"kind":"shield_repair","active":true,"source":from,"recipient":to,"range_m":repair},
                        {"kind":"capacitor_transfer","active":true,"source":from,"recipient":to,"range_m":transfer}
                    ]
                }
            })).unwrap();
            let built = || preview.engine.systems_built();
            let before = built();
            for (i, (pilot, from, to)) in [
                ("all_5", "a", "b"), ("all_0", "a", "b"), ("all_0", "b", "a")
            ].into_iter().enumerate() {
                for (repair, transfer) in [(0, 300_000), (300_000, 0), (2, 2), (300_000, 300_000)] {
                    let input = request(pilot, from, to, repair, transfer);
                    let result = preview.evaluate_fleet(input, &cancel).await.unwrap();
                    let rows = serde_json::to_value(&result.variants).unwrap();
                    let target = &rows[0]["ships"][usize::from(to == "b")]["metrics"];
                    assert_eq!(target["remote_incoming_per_s"]["shield"].as_f64().unwrap() > 0., repair < 10);
                    assert_eq!(target["remote_incoming_capacitor_gj_per_s"].as_f64().unwrap() > 0., transfer < 10);
                    assert_eq!(built() - before, i + 1);
                }
            }
            // Three six-ship formations would exceed the same native system
            // budget as eight source-recipient pairs. Keep the two newest.
            for variant in 0..6 {
                let ships: Vec<_> = ["a", "b", "c", "d", "e", "f"].into_iter()
                    .enumerate().map(|(index, id)| json!({
                        "id": id, "pilot": if index == variant { "all_0" } else { "all_5" },
                        "revision": revision.id
                    })).collect();
                let input = serde_json::from_value(json!({"workspace": workspace, "fleet": {
                    "ships": ships,
                    "links": [{"kind":"shield_repair","active":true,"source":"a","recipient":"b","range_m":5}]
                }})).unwrap();
                preview.evaluate_fleet(input, &cancel).await.unwrap();
            }
            let state = preview.scheduler.shared.state.lock().unwrap();
            let retained: Vec<_> = state.cache.values().filter_map(|product| match product {
                Product::Formation(fleet) => Some(fleet.participants()),
                _ => None,
            }).collect();
            assert_eq!(retained, [6, 6]);
        });
    }

    #[test]
    #[ignore = "requires the pinned Pyfa database via RUFA_EVE_DB"]
    fn fleet_swap_shares_unchanged_ships_and_follows_transitive_links() {
        use super::super::DeriveResult;
        use serde_json::json;
        runtime().block_on(async {
            let cancel = CancellationToken::new();
            let db = std::env::var_os("RUFA_EVE_DB").unwrap();
            let preview = super::super::Preview::open(std::path::Path::new(&db)).unwrap();
            let mut workspace = None;
            let mut ids = Vec::new();
            for state in ["active", "online"] {
                let input = serde_json::from_value(json!({
                    "operation":"register", "workspace":workspace, "title":state,
                    "fit":{"ship_type_id":11985,"modules":[{"type_id":3608,"state":state},{"type_id":12102}]}
                })).unwrap();
                let DeriveResult::Register{ workspace: id, revision, .. } = preview.derive(input, &cancel).await.unwrap() else {panic!("registration")};
                workspace = Some(id);
                ids.push(revision.id);
            }
            let ships: Vec<_> = ["a","b","c","d","e","f"].into_iter()
                .map(|name| json!({"id": name,"pilot":"all_5","revision":ids[0]})).collect();
            let links: Vec<_> = [("a","b"),("b","c"),("d","b"),("e","f"),("f","e")].into_iter()
                .map(|(a,b)| json!({"kind":"shield_repair","source":a,"recipient":b,"range_m":5000,"active":true})).collect();
            let swap = json!({"ship_id":"a","revision":ids[1]});
            let input = serde_json::from_value(json!({"workspace":workspace,"fleet":{
                "ships":ships, "links":links, "swaps":[swap,swap]
            }})).unwrap();
            let result = preview.evaluate_fleet(input, &cancel).await.unwrap();
            let variants = serde_json::to_value(&result.variants).unwrap();
            assert_eq!(variants[1],variants[2]);
            assert_ne!(variants[0]["ships"][1]["metrics"],variants[1]["ships"][1]["metrics"]);
            let state = preview.scheduler.shared.state.lock().unwrap();
            let measured: usize = state.cache.values().filter_map(|product| match product {
                Product::Fleet(metrics) => Some(metrics.len()), _ => None,
            }).sum();
            // Six control results plus a new A, B and C. D only sends
            // repairs to B, and the independent E-F cycle is unaffected.
            assert_eq!(measured, 9);
        });
    }

    #[test]
    #[ignore = "requires the pinned Pyfa database via RUFA_EVE_DB"]
    fn fighter_range_sweeps_reuse_the_carrier_and_recipient_but_not_a_different_pilot() {
        use super::super::EvaluateFits;
        use serde_json::json;
        runtime().block_on(async {
            let (mut preview, workspace, source, target) = fighter_workspace().await;
            let cancel = CancellationToken::new();
            let work = count_evaluations(&mut preview);
            for step in 1..=18 {
                for pilot in [None, Some("all_0"), Some("all_5")] {
                    let mut graph = json!({
                        "kind": "fighter_range_graph",
                        "target_speed_percent": step * 5, "apply_target_resists": step % 2 == 0,
                        "factor_reload": step % 3 == 0, "ranges_m": [step, 375000, 375001],
                        "plot_range_m": [step, 420000], "ignore_lock_range": step % 4 == 0,
                    });
                    if let Some(pilot) = pilot {
                        graph["target_revision"] = json!(target);
                        graph["target_pilot"] = json!(pilot);
                    }
                    let request = EvaluateFits {
                        workspace,
                        revisions: vec![source],
                        pilots: vec![PilotPreset::All5],
                        metrics: serde_json::from_value(graph).unwrap(),
                    };
                    let result =
                        serde_json::to_value(preview.evaluate(request, &cancel).await.unwrap())
                            .unwrap();
                    let row = &result["variants"][0];
                    assert_eq!(row["outcome"], "complete", "{row}");
                    let points = &row["metrics"]["points"];
                    assert_eq!(points[0][1], points[1][1]);
                    assert!(points[0][1].as_f64().unwrap() > 0.);
                    assert_eq!(points[2][1].as_f64() == Some(0.0), step % 4 != 0);
                    assert_eq!(row["metrics"]["target_pilot"], json!(pilot));
                }
            }
            assert_eq!(work.load(Ordering::SeqCst), 3);
        });
    }

    #[test]
    #[ignore = "requires the pinned Pyfa database via RUFA_EVE_DB"]
    fn fighter_range_sweeps_cancel_a_fleet_and_its_independent_swaps_together() {
        use super::super::{DeriveResult, model::Imported};
        use serde_json::json;

        runtime().block_on(async {
            let (mut preview, workspace, source, target) = fighter_workspace().await;
            let cancel = CancellationToken::new();
            let input = serde_json::from_value(json!({
                "operation": "import", "workspace": workspace, "inputs": ["[Kestrel, Bare]\n"]
            }))
            .unwrap();
            let DeriveResult::Import { inputs, .. } = preview.derive(input, &cancel).await.unwrap()
            else {
                panic!("expected imported target")
            };
            let Imported::Accepted { revision: bare, .. } = &inputs[0] else {
                panic!("bare target rejected")
            };
            let request = serde_json::from_value(json!({
                "workspace": workspace,
                "fleet": {
                    "ships": [
                        {"id": "carrier", "pilot": "all_5", "revision": source},
                        {"id": "target", "pilot": "all_5", "revision": target}
                    ],
                    "swaps": [
                        {"ship_id": "target", "revision": bare.id},
                        {"ship_id": "target", "revision": target}
                    ],
                    "range_sweep": {"source":"carrier", "recipient":"target",
                        "ranges_m":[0,375000,375001], "target_speeds_percent":[50,0,100]},
                    "links": [{
                        "kind": "fighter_attack", "source": "carrier", "recipient": "target",
                        "active": true, "range_m": 0, "target_speed_percent": 0
                    }]
                }
            }))
            .unwrap();
            let count = Arc::new(AtomicUsize::new(0));
            let gate = TestGate(Arc::new((Mutex::new(false), Condvar::new())));
            let calls = count.clone();
            let waiting = gate.0.clone();
            preview.scheduler = Scheduler::with_work_and_graphs(
                TEST_WORKERS,
                |_, _, _, _, _| panic!("unexpected full calculation"),
                move |_, _, _, _| {
                    calls.fetch_add(1, Ordering::SeqCst);
                    let (lock, condition) = &*waiting;
                    let mut open = lock.lock().unwrap();
                    while !*open {
                        open = condition.wait(open).unwrap();
                    }
                    Err(EvaluationError::new("cancelled", "fleet", "stopped"))
                },
            );
            let token = cancel.clone();
            let work = tokio::spawn(async move { preview.evaluate_fleet(request, &token).await });
            until(|| count.load(Ordering::SeqCst) == TEST_WORKERS).await;
            cancel.cancel();
            assert_eq!(work.await.unwrap().unwrap_err().code, "cancelled");
            gate.open();
            assert_eq!(count.load(Ordering::SeqCst), TEST_WORKERS);
        });
    }

    #[test]
    #[ignore = "requires the pinned Pyfa database via RUFA_EVE_DB"]
    fn fighter_range_sweeps_share_fleet_preparation_with_graphs_in_both_ship_orders() {
        use super::super::fleet::FleetVariant;
        use serde_json::json;

        runtime().block_on(async {
            let (mut preview, workspace, source, target) = fighter_workspace().await;
            let cancel = CancellationToken::new();
            let work = count_evaluations(&mut preview);
            for step in 0..12 {
                for pilot in ["all_5", "all_0"] {
                    for active in [true, false] {
                        let mut ships = [
                            json!({"id": "carrier", "pilot": "all_5", "revision": source}),
                            json!({"id": "target", "pilot": pilot, "revision": target}),
                        ];
                        let position = step % 2;
                        ships.swap(0, position);
                        let range = 374995 + step;
                        let sweep = active.then(|| json!({
                            "source":"carrier", "recipient":"target",
                            "ranges_m":[range, 0, 500000], "target_speeds_percent":[step * 8, 100, 0]
                        }));
                        let fleet = serde_json::from_value(json!({
                            "workspace": workspace,
                            "fleet": {
                                "ships": ships,
                                "range_sweep": sweep,
                                "links": [{
                                    "kind": "fighter_attack", "source": "carrier",
                                    "recipient": "target", "active": active, "range_m": range,
                                    "target_speed_percent": step * 8, "apply_target_resists": step % 4 < 2,
                                    "factor_reload": step % 3 == 0
                                }]
                            }
                        })).unwrap();
                        let result = preview.evaluate_fleet(fleet, &cancel).await.unwrap();
                        let FleetVariant::Complete { ships, .. } = &result.variants[0] else {
                            panic!("unexpected fleet failure: {:?}", result.variants)
                        };
                        let attack = ships[position].metrics.outgoing_fighter_damage.as_ref().unwrap();
                        assert_eq!(attack.recipient_index, 1 - position);
                        assert_eq!(attack.factor_reload, step % 3 == 0);
                        assert_eq!(attack.applied_dps > 0., active && range <= 375000);
                        assert!(ships[1-position].metrics.outgoing_fighter_damage.is_none());
                        let curve = &ships[1-position].metrics.by_range;
                        assert_eq!(curve.is_some(), active);
                        if let Some(curve) = curve {
                            assert_eq!(curve.applied_dps[0], attack.applied_dps);
                            assert!(curve.applied_dps[1] > 0.);
                            assert_eq!(curve.applied_dps[2], 0.);
                        }
                    }
                }
            }
            // One system per target pilot and active/inactive projection.
            assert_eq!(work.load(Ordering::SeqCst), 4);
            for pilot in ["all_0", "all_5"] {
                let graph = serde_json::from_value(json!({
                    "workspace": workspace, "revisions": [source], "pilots": ["all_5"],
                    "metrics": {"kind": "fighter_range_graph", "target_revision": target, "target_pilot": pilot,
                        "target_speed_percent": 25, "ranges_m": [1, 375000]}
                })).unwrap();
                let result = preview.evaluate(graph, &cancel).await.unwrap();
                assert!(matches!(&result.variants[0], super::super::Variant::Complete { .. }));
            }
            assert_eq!(work.load(Ordering::SeqCst), 4);
        });
    }

    #[test]
    #[ignore = "requires the pinned Pyfa database via RUFA_EVE_DB"]
    fn repair_ranges_and_time_markers_share_the_same_fitted_pair_per_pilot() {
        use super::super::DeriveResult;
        use serde_json::json;

        runtime().block_on(async {
            let (mut preview, workspace, _) = capacitor_workspace().await;
            let cancel = CancellationToken::new();
            let input = serde_json::from_value(json!({
                "operation":"register", "workspace":workspace, "title":"Basilisk",
                "fit":{"ship_type_id":11985,"modules":[{"type_id":3608},{"type_id":12102}]}
            }))
            .unwrap();
            let DeriveResult::Register { revision, .. } =
                preview.derive(input, &cancel).await.unwrap()
            else {
                panic!("expected registered source");
            };
            let work = count_evaluations(&mut preview);
            for step in 1..=24 {
                for (pilot, lock) in [("all_0", 80_000.0), ("all_5", 100_000.0)] {
                    let distance = 4800.0 * f64::from(step);
                    let ignore = step % 3 == 2;
                    let range = serde_json::from_value(json!({
                        "workspace":workspace, "remote_repair_graph":{"revision":revision.id,
                            "pilot":pilot,"ranges_m":[0,distance,200000],"ignore_lock_range":ignore}
                    }))
                    .unwrap();
                    let time = serde_json::from_value(json!({
                        "workspace":workspace, "remote_repair_time_graph":{"revision":revision.id,
                            "pilot":pilot,"distance_m":distance,"ignore_lock_range":ignore,
                            "samples_s":[0,step,110],"series":"rps"}
                    }))
                    .unwrap();
                    let (by_range, by_time) = tokio::join!(
                        preview.evaluate_remote_repair_graph(range, &cancel),
                        preview.evaluate_remote_repair_time_graph(time, &cancel),
                    );
                    let range = by_range.unwrap().graph;
                    let time = by_time.unwrap().graph;
                    assert_eq!(range.source_lock_range_m, lock);
                    assert_eq!(time.source_lock_range_m, lock);
                    assert_eq!(range.points[0], (0.0, 85.0));
                    let per_second = range.points[1].1;
                    if distance > lock && !ignore {
                        assert_eq!(per_second, 0.0);
                    }
                    assert!(
                        time.markers
                            .iter()
                            .all(|&(_, y)| (y - per_second).abs() < 1e-10)
                    );
                }
            }
            assert_eq!(work.load(Ordering::SeqCst), 2);
        });
    }

    #[test]
    #[ignore = "requires the pinned Pyfa database via RUFA_EVE_DB"]
    fn electronic_warfare_sweeps_fit_each_ship_and_pilot_once() {
        use super::super::{DeriveResult, EvaluateFits};
        use serde_json::json;

        runtime().block_on(async {
            let (mut preview, workspace, burst) = capacitor_workspace().await;
            let cancel = CancellationToken::new();
            let web = serde_json::from_value(json!({
                "operation": "register", "workspace": workspace, "title":"Web",
                "fit":{"ship_type_id":602,"modules":[{"type_id":527,"state":"active"}]}
            })).unwrap();
            let DeriveResult::Register { revision, .. } = preview.derive(web, &cancel).await.unwrap() else {
                panic!("expected web source");
            };
            let work = count_evaluations(&mut preview);
            for step in 1..=24 {
                let mut requests = vec![(revision.id, json!({
                    "kind":"ewar_graph", "series":"web", "ranges_m":[0,step,10001],
                    "target_resistance":f64::from(step)/25.0, "ignore_lock_range": step%2==0
                }))];
                for series in ["lock_time_by_scan_resolution","lock_uptime_by_scan_resolution",
                               "damage_by_scan_resolution","damage_by_enemy_dps"] {
                    requests.push((burst,json!({"kind":"ecm_burst_graph","series":series,"samples":[1,step+1,600],"max_cycles":step,"apply_damps":step%2==0})));
                }
                for (id,metrics) in requests {
                    let request = EvaluateFits {
                        workspace, revisions:vec![id], pilots:vec![PilotPreset::All0,PilotPreset::All5],
                        metrics:serde_json::from_value(metrics).unwrap()
                    };
                    let reply = serde_json::to_value(preview.evaluate(request, &cancel).await.unwrap()).unwrap();
                    for row in reply["variants"].as_array().unwrap() {
                        assert_eq!(row["outcome"],"complete","{row}");
                        assert_eq!(row["metrics"]["points"].as_array().unwrap().len(),3);
                    }
                }
            }
            assert_eq!(work.load(Ordering::SeqCst), 4);
        });
    }

    #[test]
    #[ignore = "requires the pinned Pyfa database via RUFA_EVE_DB"]
    fn passive_charge_sweeps_share_one_fit_per_pilot_across_axes_and_patterns() {
        use super::super::EvaluateFits;
        use serde_json::json;

        runtime().block_on(async {
            let (mut preview, workspace, id) = capacitor_workspace().await;
            let cancel = CancellationToken::new();
            let work = count_evaluations(&mut preview);
            for series in [
                "shield_amount_hp",
                "shield_recharge_hp_per_s",
                "shield_amount_ehp",
                "shield_recharge_ehp_per_s",
                "capacitor_amount_gj",
                "capacitor_recharge_gj_per_s",
            ] {
                for step in 1..=12 {
                    for axis in ["percentage", "amount", "time"] {
                        let mut graph = json!({"kind":"graph", "series":series, "x_axis":axis,
                            "incoming_damage_weights":[step,1,0,1]});
                        if axis == "time" {
                            graph["starting_pct"] = json!(step * 5);
                            graph["samples_s"] = json!([0, step, 3600]);
                        } else {
                            graph["samples_pct"] = json!([0, step, 100]);
                        }
                        let input = EvaluateFits {
                            workspace,
                            revisions: vec![id],
                            pilots: vec![PilotPreset::All5, PilotPreset::All0],
                            metrics: serde_json::from_value(graph).unwrap(),
                        };
                        let result =
                            serde_json::to_value(preview.evaluate(input, &cancel).await.unwrap())
                                .unwrap();
                        for row in result["variants"].as_array().unwrap() {
                            assert_eq!(row["outcome"], "complete", "{row}");
                            assert_eq!(row["metrics"]["points"].as_array().unwrap().len(), 3);
                        }
                    }
                }
            }
            assert_eq!(work.load(Ordering::SeqCst), 2);
        });
    }

    #[test]
    #[ignore = "requires the pinned Pyfa database via RUFA_EVE_DB"]
    fn passive_charge_sweeps_rebuild_after_an_interrupted_stat_read() {
        use super::super::EvaluateFits;
        use serde_json::json;
        runtime().block_on(async {
            let (mut preview, workspace, id) = capacitor_workspace().await;
            let token = CancellationToken::new();
            let input = move || EvaluateFits {
                workspace,
                revisions: vec![id],
                pilots: vec![PilotPreset::All5],
                metrics: serde_json::from_value(json!({"kind":"graph",
                    "series":"shield_amount_hp","samples_pct":[0,50,100]}))
                .unwrap(),
            };
            let prepare = preview.scheduler.shared.graph_work.clone();
            let attempts = Arc::new(AtomicUsize::new(0));
            let calls = attempts.clone();
            preview.scheduler = Scheduler::with_work_and_graphs(
                TEST_WORKERS,
                |_, _, _, _, _| panic!("unexpected full calculation"),
                move |fit, pilot, setup, cancel| {
                    let prepared = prepare(fit, pilot, setup, cancel)?;
                    if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                        let graphs::Prepared::Passive(ship) = &prepared else {
                            panic!()
                        };
                        let ComparisonRequest::Graph { graph, .. } = input().metrics else {
                            panic!()
                        };
                        let interrupted =
                            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                ship.sample(&graph, [25.; 4], &|| panic!("interrupted Refine read"))
                            }));
                        assert!(interrupted.is_err());
                    }
                    Ok(prepared)
                },
            );
            for expected in ["failed", "complete", "complete"] {
                let result =
                    serde_json::to_value(preview.evaluate(input(), &token).await.unwrap()).unwrap();
                assert_eq!(result["variants"][0]["outcome"], expected, "{result}");
            }
            assert_eq!(attempts.load(Ordering::SeqCst), 2);
        });
    }

    #[test]
    #[ignore = "requires the pinned Pyfa database via RUFA_EVE_DB"]
    fn repeated_rows_share_the_rendered_profile_and_preserve_missing_indices() {
        use super::super::{EvaluateFits, Variant};
        use serde_json::json;
        runtime().block_on(async {
            let (preview, workspace, id) = capacitor_workspace().await;
            let cancel = CancellationToken::new();
            for count in [0, 1, 200] {
                let layers: Vec<_> = (0..count)
                    .map(|n| [0., 0., f64::from(n) / 200., 0.])
                    .collect();
                for pilots in [
                    [PilotPreset::All0, PilotPreset::All5, PilotPreset::All0],
                    [PilotPreset::All5, PilotPreset::All5, PilotPreset::All5],
                ] {
                    let result = preview
                        .evaluate(
                            EvaluateFits {
                                workspace,
                                revisions: vec![id, u64::MAX, id, u64::MAX, id],
                                pilots: pilots.to_vec(),
                                metrics: serde_json::from_value(json!({
                                    "kind": "profiles", "resistance_sweep": layers,
                                }))
                                .unwrap(),
                            },
                            &cancel,
                        )
                        .await
                        .unwrap();
                    assert_eq!(result.variants.len(), 15);
                    let mut seen = std::collections::HashMap::new();
                    for (index, row) in result.variants.iter().enumerate() {
                        let pilot = pilots[index % 3];
                        let input = index / 3;
                        match row {
                            Variant::Failed { issue, .. } => {
                                assert_eq!(input % 2, 1);
                                assert_eq!(issue.field, format!("revisions[{input}]"));
                            }
                            Variant::Complete {
                                pilot: actual,
                                metrics,
                                ..
                            } => {
                                assert_eq!(input % 2, 0);
                                assert_eq!(*actual, pilot);
                                let first = seen.entry(pilot).or_insert(metrics);
                                assert!(
                                    Arc::ptr_eq(first, metrics),
                                    "rendered identical rows twice"
                                );
                            }
                        }
                    }
                }
            }
        });
    }

    #[test]
    #[ignore = "requires the pinned Pyfa database via RUFA_EVE_DB"]
    fn profile_resistance_sweeps_reuse_one_fit_per_damage_pattern_pilot_and_geometry() {
        use super::super::EvaluateFits;
        use serde_json::json;
        runtime().block_on(async {
            let (mut preview, workspace, id) = capacitor_workspace().await;
            let cancel = CancellationToken::new();
            let work = count_evaluations(&mut preview);
            for geometry in [false, true] {
                for pattern in [[0.; 4], [25.; 4], [1., 0., 2., 1.]] {
                    for step in 0..=80 {
                        let resistance = f64::from(step) / 80.;
                        let weights = pattern.map(|value| value * f64::from(1 + step));
                        let request = EvaluateFits {
                            workspace,
                            revisions: vec![id],
                            pilots: vec![PilotPreset::All5, PilotPreset::All0],
                            metrics: serde_json::from_value(json!({
                                "kind":"profiles", "include_ship_geometry":geometry,
                                "incoming_damage_weights":weights,
                                "target":{"resistances":[0,0,resistance,0]},
                                "resistance_sweep":[[1,0,resistance,1],[0,0,1,0],[1,1,0,1]]
                            }))
                            .unwrap(),
                        };
                        let result =
                            serde_json::to_value(preview.evaluate(request, &cancel).await.unwrap())
                                .unwrap();
                        for row in result["variants"].as_array().unwrap() {
                            assert_eq!(row["outcome"], "complete", "{row}");
                            let metrics = &row["metrics"];
                            assert_eq!(metrics.get("ship_geometry").is_some(), geometry);
                            let paper = metrics["paper_dps"]["total"].as_f64().unwrap();
                            let resisted = metrics["dps_after_target_resists"]["total"]
                                .as_f64()
                                .unwrap();
                            assert!(paper > 0.);
                            assert!((resisted - paper * (1. - resistance)).abs() < 1e-10);
                            assert_eq!(
                                metrics["by_resistance"]["dps"]["total"],
                                json!([resisted, 0., paper])
                            );
                        }
                    }
                }
            }
            assert_eq!(work.load(Ordering::SeqCst), 12);
        });
    }

    #[test]
    #[ignore = "requires the pinned Pyfa database via RUFA_EVE_DB"]
    fn missile_resistance_sweeps_share_only_compatible_fitted_damage() {
        use super::super::EvaluateFits;
        use serde_json::json;
        runtime().block_on(async {
            let (mut preview, workspace, id) = capacitor_workspace().await;
            let cancel = CancellationToken::new();
            let work = count_evaluations(&mut preview);
            for kind in [
                "missile_graph",
                "missile_time_graph",
                "missile_target_graph",
            ] {
                for lock in [false, true] {
                    for [radius, signature, speed] in [[25, 38, 350], [250, 400, 60]] {
                        for i in 0..=80 {
                            let mut graph = json!({
                                "kind":kind, "target": {"radius_m":radius,"signature_m":signature,
                                    "speed_m_per_s":speed,"angle_deg":90},
                                "target_resistances":[0,0,f64::from(i)/80.,0],
                                "ignore_lock_range":lock
                            });
                            if kind == "missile_graph" {
                                graph["ranges_m"] = json!([0, 5000, 63000]);
                            } else if kind == "missile_target_graph" {
                                graph["axis"] = json!("signature_m");
                                graph["samples"] = json!([0, 38, 500]);
                                graph["series"] = json!(if i % 2 == 0 { "volley" } else { "dps" });
                            } else {
                                graph["samples_s"] = json!([0, 120]);
                                graph["series"] = json!("volley");
                            }
                            if i % 3 == 0 && kind != "missile_time_graph" {
                                graph["resistance_sweep"] = json!([[0, 0, 1, 0], [0, 0, 0.5, 0]]);
                            }
                            let input = EvaluateFits {
                                workspace,
                                revisions: vec![id],
                                pilots: vec![PilotPreset::All5],
                                metrics: serde_json::from_value(graph).unwrap(),
                            };
                            let result = serde_json::to_value(
                                preview.evaluate(input, &cancel).await.unwrap(),
                            )
                            .unwrap();
                            assert_eq!(result["variants"][0]["outcome"], "complete", "{result}");
                        }
                    }
                }
            }
            assert_eq!(work.load(Ordering::SeqCst), 12);
        });
    }

    #[test]
    fn resampling_preserves_one_fitted_graph_per_pilot_and_fit() {
        runtime().block_on(async {
            let count = Arc::new(AtomicUsize::new(0));
            let calls = count.clone();
            let scheduler = Scheduler::with_work_and_graphs(
                TEST_WORKERS,
                |_, _, _, _, _| panic!("this graph has a separate sampling step"),
                move |_, _, _, _| {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Ok(graphs::Prepared::Navigation(
                        crate::refine_graph::Navigation::Lock { scan: 600.0 },
                    ))
                },
            );
            let cancellation = CancellationToken::new();
            let measure = |id, pilot, signature| {
                scheduler.evaluate(
                    fit(),
                    [id; 32],
                    ScheduledPilot::Preset(pilot),
                    ComparisonRequest::LockGraph(Box::new(crate::LockGraphRequest {
                        signatures_m: vec![signature],
                    })),
                    &cancellation,
                )
            };
            for id in 1..=2 {
                for pilot in [PilotPreset::All0, PilotPreset::All5] {
                    for signature in 1..=80 {
                        let result = measure(id, pilot, f64::from(signature)).await.unwrap();
                        let ComparisonMetrics::LockGraph(graph) = result.as_ref() else {
                            panic!()
                        };
                        assert_eq!(graph.points[0].0, f64::from(signature));
                    }
                    assert_eq!(
                        measure(id, pilot, 0.).await.unwrap_err().code,
                        "invalid_graph_samples"
                    );
                }
            }
            assert_eq!(count.load(Ordering::SeqCst), 4);
        });
    }

    #[test]
    fn bombing_reuses_fitted_state_across_red_giants_and_scaled_weights_only() {
        use crate::{
            ModuleState,
            refine_bombing::{EnvironmentEffect, Request, Space},
        };
        runtime().block_on(async {
            let scheduler = Scheduler::with_work(|_, _, _, _| Ok(result()));
            let cancellation = CancellationToken::new();
            let measure = |options| {
                scheduler.evaluate_with_projections(
                    fit(),
                    [3; 32],
                    ScheduledPilot::Preset(PilotPreset::All5),
                    ComparisonRequest::Bombing(options),
                    Some([None; 3]),
                    &cancellation,
                )
            };
            let ordinary = Request {
                security: Space::Wspace,
                ..Default::default()
            };
            let red = EnvironmentEffect {
                type_id: 30874,
                state: ModuleState::Online,
            };
            let pulsar = EnvironmentEffect {
                type_id: crate::refine_data::C5_PULSAR,
                ..red
            };
            let fitted = measure(ordinary.clone()).await.unwrap();
            let scaled = Request {
                incoming_damage_weights: Some([1.; 4]),
                environment: vec![red, red],
                ..ordinary.clone()
            };
            assert!(Arc::ptr_eq(&fitted, &measure(scaled).await.unwrap()));
            for changed in [
                Request::default(),
                Request {
                    environment: vec![pulsar],
                    ..ordinary.clone()
                },
                Request {
                    incoming_damage_weights: Some([1., 0., 0., 0.]),
                    ..ordinary
                },
            ] {
                assert!(!Arc::ptr_eq(&fitted, &measure(changed).await.unwrap()));
            }
        });
    }

    #[test]
    fn revision_targeting_cache_preserves_projection_order_and_separates_legacy_results() {
        use crate::{
            ModuleState,
            refine_incoming_targeting::{DAMPENER, ModuleProjection, RANGE_M, RANGE_SCRIPT},
        };

        runtime().block_on(async {
            let scheduler = Scheduler::with_work(|_, _, _, _| Ok(result()));
            let active = ModuleProjection {
                type_id: DAMPENER,
                charge_type_id: Some(RANGE_SCRIPT),
                state: ModuleState::Active,
                range_m: Some(RANGE_M),
                cycles: None,
            };
            let offline = ModuleProjection {
                state: ModuleState::Offline,
                ..active
            };
            let ordered = [Some(active), Some(offline), None];
            let reversed = [Some(offline), Some(active), None];
            let pilot = ScheduledPilot::Preset(PilotPreset::All5);
            let cancellation = CancellationToken::new();
            let compare = |rows| {
                scheduler.evaluate_with_projections(
                    fit(),
                    [1; 32],
                    pilot.clone(),
                    ComparisonRequest::RevisionIncomingTargeting {},
                    Some(rows),
                    &cancellation,
                )
            };
            let first = compare(ordered).await.unwrap();
            assert!(!Arc::ptr_eq(&first, &compare(reversed).await.unwrap()));
            assert!(Arc::ptr_eq(&first, &compare(ordered).await.unwrap()));

            let legacy = scheduler
                .evaluate(
                    fit(),
                    [1; 32],
                    pilot.clone(),
                    ComparisonRequest::IncomingTargeting {
                        projected_modules: Vec::new(),
                    },
                    &cancellation,
                )
                .await
                .unwrap();
            assert!(!Arc::ptr_eq(&legacy, &compare([None; 3]).await.unwrap()));
        });
    }

    #[test]
    fn cancelling_search_waiting_for_a_worker_never_starts_its_candidate() {
        runtime().block_on(async {
            let (scheduler, calls, gate) = blocked_scheduler();
            let workers = (0..TEST_WORKERS)
                .map(|slot| {
                    let scheduler = scheduler.clone();
                    tokio::spawn(async move {
                        scheduler
                            .evaluate(
                                fit(),
                                [slot as u8; 32],
                                ScheduledPilot::Preset(PilotPreset::All5),
                                ComparisonRequest::Fitting,
                                &CancellationToken::new(),
                            )
                            .await
                            .unwrap();
                    })
                })
                .collect::<Vec<_>>();
            until(|| calls.load(Ordering::SeqCst) == TEST_WORKERS).await;
            let cancel = CancellationToken::new();
            let candidate_scheduler = scheduler.clone();
            let candidate_cancel = cancel.clone();
            let candidate = tokio::spawn(async move {
                candidate_scheduler
                    .evaluate_search_candidate(
                        fit(),
                        [99; 32],
                        ScheduledPilot::Preset(PilotPreset::All5),
                        &candidate_cancel,
                    )
                    .await
                    .err()
                    .unwrap()
                    .code
            });
            until(|| scheduler.shared.state.lock().unwrap().outstanding == TEST_WORKERS + 1).await;
            cancel.cancel();
            let outcome = tokio::time::timeout(std::time::Duration::from_secs(10), candidate).await;
            gate.open();
            assert_eq!(outcome.unwrap().unwrap(), "cancelled");
            for worker in workers {
                worker.await.unwrap();
            }
            until(|| scheduler.shared.state.lock().unwrap().outstanding == 0).await;
            assert_eq!(calls.load(Ordering::SeqCst), TEST_WORKERS);
        });
    }

    #[test]
    fn cancelled_preparation_does_not_poison_or_cache_the_crossover() {
        let prepared = RetryInit::new();
        let attempts = std::cell::Cell::new(0);
        let first = prepared.get_or_try_init_with(
            || {
                attempts.set(attempts.get() + 1);
                Err(EvaluationError::new(
                    "cancelled",
                    "evaluation",
                    "cancelled during scan",
                ))
            },
            || EvaluationError::new("local_engine_unavailable", "evaluation", "lock unavailable"),
        );
        assert_eq!(first.unwrap_err().code, "cancelled");
        let next = prepared
            .get_or_try_init_with(
                || {
                    attempts.set(attempts.get() + 1);
                    Ok(42_u8)
                },
                || {
                    EvaluationError::new(
                        "local_engine_unavailable",
                        "evaluation",
                        "lock unavailable",
                    )
                },
            )
            .unwrap();
        assert_eq!(*next, 42);
        assert_eq!(attempts.get(), 2);
    }

    #[test]
    fn failed_application_candidate_init_retries_without_poisoning_missile_source() {
        use std::cell::Cell;
        let missile = RetryInit::new();
        let candidates = RetryInit::new();
        let source_loads = Cell::new(0);
        let candidate_loads = Cell::new(0);
        let init_source = || {
            source_loads.set(source_loads.get() + 1);
            Ok(7_u8)
        };
        // Damage Stats uses only the source and does not touch candidate preparation.
        assert_eq!(*missile.get_or_try_init(init_source).unwrap(), 7);
        assert_eq!(candidate_loads.get(), 0);
        let init_candidates = || {
            missile.get_or_try_init(init_source)?;
            candidate_loads.set(candidate_loads.get() + 1);
            if candidate_loads.get() == 1 {
                Err("temporary candidate read failure".to_owned())
            } else {
                Ok(25_u8)
            }
        };
        assert!(candidates.get_or_try_init(init_candidates).is_err());
        assert_eq!(*missile.get_or_try_init(init_source).unwrap(), 7);
        assert_eq!(*candidates.get_or_try_init(init_candidates).unwrap(), 25);
        assert_eq!(*candidates.get_or_try_init(init_candidates).unwrap(), 25);
        assert_eq!(source_loads.get(), 1);
        assert_eq!(candidate_loads.get(), 2);
    }

    #[test]
    fn local_preparation_uses_one_worker_and_joins_the_same_initializer_as_the_first_request() {
        let mut scheduler = Scheduler::with_work(|_, _, _, _| Ok(result()));
        let workers = scheduler.shared.clone();
        let engine = Arc::new(RetryInit::new());
        let shared = engine.clone();
        let (started, ready) = std::sync::mpsc::channel();
        let (finish, gate) = std::sync::mpsc::channel();
        scheduler.start_preparation(move || {
            shared
                .get_or_try_init(|| {
                    started.send(()).unwrap();
                    gate.recv().unwrap();
                    Ok(42)
                })
                .unwrap();
        });
        ready
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        assert_eq!(workers.state.lock().unwrap().workers, 1);
        std::thread::scope(|scope| {
            let waiter = scope.spawn(|| engine.get_or_try_init(|| panic!("prepared twice")));
            finish.send(()).unwrap();
            drop(scheduler);
            assert_eq!(workers.state.lock().unwrap().workers, 0);
            assert_eq!(waiter.join().unwrap(), Ok(&42));
        });
    }

    #[test]
    fn failed_local_initialization_retries_on_same_scheduler() {
        runtime().block_on(async {
            let init = RetryInit::new();
            let attempts = Arc::new(AtomicUsize::new(0));
            let work_attempts = attempts.clone();
            let scheduler = Scheduler::with_work(move |_, _, _, _| {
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
                    ComparisonRequest::Fitting,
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
    ) -> tokio::task::JoinHandle<Result<Arc<ComparisonMetrics>, Issue>> {
        tokio::spawn(async move {
            scheduler
                .evaluate(
                    fit(),
                    [key; 32],
                    ScheduledPilot::Preset(pilot),
                    ComparisonRequest::Fitting,
                    &token,
                )
                .await
        })
    }

    #[test]
    fn failed_workers_release_capacity_and_only_successes_survive_a_retry() {
        runtime().block_on(async {
            let attempts = Arc::new(AtomicUsize::new(0));
            let count = attempts.clone();
            let scheduler = Arc::new(Scheduler::with_work(move |_, _, _, _| {
                if count.fetch_add(1, Ordering::SeqCst) < TEST_WORKERS {
                    panic!("simulated evaluator panic");
                }
                Ok(result())
            }));
            let try_fit = || {
                request(
                    scheduler.clone(),
                    7,
                    PilotPreset::All5,
                    CancellationToken::new(),
                )
            };
            for _ in 0..TEST_WORKERS {
                let issue = try_fit().await.unwrap().unwrap_err();
                assert_eq!(issue.code, "evaluation_failed");
            }
            let first = try_fit().await.unwrap().unwrap();
            let next = try_fit().await.unwrap().unwrap();
            assert!(Arc::ptr_eq(&first, &next));
            until(|| scheduler.shared.state.lock().unwrap().workers == 0).await;
            assert_eq!(scheduler.shared.state.lock().unwrap().outstanding, 0);
            assert_eq!(attempts.load(Ordering::SeqCst), TEST_WORKERS + 1);
        });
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
                    .any(|job| job.listeners.len() == 2)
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
                    ComparisonRequest::Fitting,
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
                    ComparisonRequest::Fitting,
                    &CancellationToken::new(),
                )
                .await
                .unwrap();
            assert_eq!(count.load(Ordering::SeqCst), 2);
        });
    }

    #[test]
    fn default_and_explicit_full_simulated_starts_share_in_progress_and_cached_work() {
        fn graph(starting_pct: Option<f64>) -> ComparisonRequest {
            ComparisonRequest::Graph {
                graph: Box::new(crate::GraphRequest {
                    series: crate::GraphSeries::CapacitorAmountGj,
                    x_axis: crate::GraphAxis::Time,
                    samples_pct: vec![],
                    samples_s: vec![0.0],
                    starting_pct,
                    simulated: true,
                    plot_range_s: None,
                }),
                incoming_damage_weights: None,
            }
        }
        runtime().block_on(async {
            let count = Arc::new(AtomicUsize::new(0));
            let gate_state = Arc::new((Mutex::new(false), Condvar::new()));
            let work_count = count.clone();
            let work_gate = gate_state.clone();
            let gate = TestGate(gate_state);
            let scheduler = Arc::new(Scheduler::with_work_and_graphs(
                TEST_WORKERS,
                |_, _, _, _, _| Ok(Product::Fit(result())),
                move |_, _, _, _| {
                    work_count.fetch_add(1, Ordering::SeqCst);
                    let (lock, condition) = &*work_gate;
                    let mut open = lock.lock().unwrap();
                    while !*open {
                        open = condition.wait(open).unwrap();
                    }
                    Ok(graphs::Prepared::Simulated(
                        crate::refine_graph::SimulatedTimeline {
                            capacity: 100.0,
                            recharge_time_s: 100.0,
                            starting_amount: 100.0,
                            events: vec![],
                        },
                    ))
                },
            ));
            let spawn = |scheduler: Arc<Scheduler>, start| {
                tokio::spawn(async move {
                    scheduler
                        .evaluate(
                            fit(),
                            [9; 32],
                            ScheduledPilot::Preset(PilotPreset::All5),
                            graph(start),
                            &CancellationToken::new(),
                        )
                        .await
                })
            };
            let first = spawn(scheduler.clone(), None);
            until(|| count.load(Ordering::SeqCst) == 1).await;
            let second = spawn(scheduler.clone(), Some(100.0));
            until(|| {
                scheduler
                    .shared
                    .state
                    .lock()
                    .unwrap()
                    .entries
                    .values()
                    .any(|job| job.listeners.len() == 2)
            })
            .await;
            gate.open();
            let first = first.await.unwrap().unwrap();
            let second = second.await.unwrap().unwrap();
            assert!(Arc::ptr_eq(&first, &second));
            let cached = scheduler
                .evaluate(
                    fit(),
                    [9; 32],
                    ScheduledPilot::Preset(PilotPreset::All5),
                    graph(None),
                    &CancellationToken::new(),
                )
                .await
                .unwrap();
            assert!(Arc::ptr_eq(&first, &cached));
            let mut different = graph(None);
            if let ComparisonRequest::Graph { graph, .. } = &mut different {
                graph.samples_s = vec![1.0];
            }
            let other = scheduler
                .evaluate(
                    fit(),
                    [9; 32],
                    ScheduledPilot::Preset(PilotPreset::All5),
                    different,
                    &CancellationToken::new(),
                )
                .await
                .unwrap();
            assert!(!Arc::ptr_eq(&first, &other));
            assert_eq!(count.load(Ordering::SeqCst), 1);
            scheduler
                .evaluate(
                    fit(),
                    [9; 32],
                    ScheduledPilot::Preset(PilotPreset::All5),
                    graph(Some(25.0)),
                    &CancellationToken::new(),
                )
                .await
                .unwrap();
            scheduler
                .evaluate(
                    fit(),
                    [9; 32],
                    ScheduledPilot::Preset(PilotPreset::All0),
                    graph(None),
                    &CancellationToken::new(),
                )
                .await
                .unwrap();
            scheduler
                .evaluate(
                    fit(),
                    [10; 32],
                    ScheduledPilot::Preset(PilotPreset::All5),
                    graph(None),
                    &CancellationToken::new(),
                )
                .await
                .unwrap();
            assert_eq!(
                count.load(Ordering::SeqCst),
                4,
                "different start, pilot, and fit each need a separate timeline"
            );
        });
    }

    #[test]
    fn different_graph_waiters_share_timeline_and_one_cancel_keeps_other_running() {
        runtime().block_on(async {
            let count = Arc::new(AtomicUsize::new(0));
            let gate_state = Arc::new((Mutex::new(false), Condvar::new()));
            let worker_count = count.clone();
            let worker_gate = gate_state.clone();
            let gate = TestGate(gate_state);
            let scheduler = Arc::new(Scheduler::with_work_and_graphs(
                TEST_WORKERS,
                |_, _, _, _, _| Ok(Product::Fit(result())),
                move |_, _, _, cancel| {
                    worker_count.fetch_add(1, Ordering::SeqCst);
                    let (lock, condition) = &*worker_gate;
                    let mut open = lock.lock().unwrap();
                    while !*open {
                        open = condition.wait(open).unwrap();
                    }
                    assert!(!cancel.is_cancelled());
                    Ok(graphs::Prepared::Simulated(
                        crate::refine_graph::SimulatedTimeline {
                            capacity: 100.0,
                            recharge_time_s: 100.0,
                            starting_amount: 100.0,
                            events: vec![],
                        },
                    ))
                },
            ));
            let spawn = |seconds, token: CancellationToken| {
                let scheduler = scheduler.clone();
                tokio::spawn(async move {
                    let graph = crate::GraphRequest {
                        series: crate::GraphSeries::CapacitorAmountGj,
                        x_axis: crate::GraphAxis::Time,
                        samples_pct: vec![],
                        samples_s: vec![seconds],
                        starting_pct: None,
                        simulated: true,
                        plot_range_s: None,
                    };
                    scheduler
                        .evaluate(
                            fit(),
                            [11; 32],
                            ScheduledPilot::Preset(PilotPreset::All5),
                            ComparisonRequest::Graph {
                                graph: Box::new(graph),
                                incoming_damage_weights: None,
                            },
                            &token,
                        )
                        .await
                })
            };
            let first_token = CancellationToken::new();
            let first = spawn(1.0, first_token.clone());
            until(|| count.load(Ordering::SeqCst) == 1).await;
            let second = spawn(2.0, CancellationToken::new());
            until(|| {
                scheduler
                    .shared
                    .state
                    .lock()
                    .unwrap()
                    .entries
                    .values()
                    .any(|job| job.listeners.len() == 2)
            })
            .await;
            first_token.cancel();
            assert!(first.await.unwrap().is_err());
            gate.open();
            assert!(second.await.unwrap().is_ok());
            assert_eq!(count.load(Ordering::SeqCst), 1);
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
                    ComparisonRequest::Fitting,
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
                        ComparisonRequest::Fitting,
                        &CancellationToken::new()
                    )
                    .await
                    .is_err()
            );
            assert!(count.load(Ordering::SeqCst) <= TEST_WORKERS);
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

    #[test]
    fn pacifier_security_key_preserves_the_effective_value_beyond_menu_precision() {
        let fit = Fit::from_modules(crate::refine_data::PACIFIER, Vec::new());
        let key = |value| {
            ScheduledPilot::local(
                &fit,
                PilotPreset::All5.known_scenario(LOCAL_SETTINGS).unwrap(),
                LocalFitMetrics::ShieldRepair,
                LocalAdjustments {
                    pilot_security: Some(
                        refine_core::FitSecStatus::from_f64_checked(value).unwrap(),
                    ),
                    ..Default::default()
                },
            )
            .unwrap()
            .key()
        };
        assert!(key(0.0) == key(-0.0));
        assert!(key(4.25) != key(4.251));
    }

    #[test]
    fn cyclone_damage_proportions_share_cached_work_and_distinct_ratios_do_not() {
        use crate::refine_tank::{ANCILLARY_SHIELD_BOOSTER, CYCLONE, NAVY_CAP_BOOSTER_400};

        runtime().block_on(async {
            let calls = Arc::new(AtomicUsize::new(0));
            let worker_calls = calls.clone();
            let scheduler = Scheduler::with_work(move |_, _, _, _| {
                worker_calls.fetch_add(1, Ordering::Relaxed);
                Ok(result())
            });
            let fit = Arc::new(Fit::from_modules(
                CYCLONE,
                vec![crate::Module {
                    type_id: ANCILLARY_SHIELD_BOOSTER,
                    charge_type_id: Some(NAVY_CAP_BOOSTER_400),
                    slot_index: Some(0),
                    state: Some(crate::ModuleState::Active),
                    range_m: None,
                    spool: None,
                    mutation: None,
                }],
            ));
            let token = CancellationToken::new();
            let run = |weights| {
                let mut scenario = PilotPreset::All5.known_scenario(LOCAL_SETTINGS).unwrap();
                if let Some(weights) = weights {
                    scenario.damage_pattern = weights;
                }
                let pilot = ScheduledPilot::local(
                    &fit,
                    scenario,
                    LocalFitMetrics::ShieldRepair,
                    Default::default(),
                )
                .unwrap();
                scheduler.evaluate(
                    fit.clone(),
                    [1; 32],
                    pilot,
                    ComparisonRequest::Fitting,
                    &token,
                )
            };

            let uniform = run(None).await.unwrap();
            let explicit_uniform = run(Some([25.0; 4])).await.unwrap();
            let unit_uniform = run(Some([1.0; 4])).await.unwrap();
            assert!(Arc::ptr_eq(&uniform, &explicit_uniform));
            assert!(Arc::ptr_eq(&uniform, &unit_uniform));

            let em = run(Some([100.0, 0.0, 0.0, 0.0])).await.unwrap();
            let em_unit = run(Some([1.0, -0.0, 0.0, 0.0])).await.unwrap();
            assert!(Arc::ptr_eq(&em, &em_unit));
            assert!(!Arc::ptr_eq(&uniform, &em));

            let mixed = run(Some([2.0, 1.0, 0.0, 0.0])).await.unwrap();
            let proportional = run(Some([4.0, 2.0, 0.0, 0.0])).await.unwrap();
            let next_thermal = f64::from_bits(1.0_f64.to_bits() + 1);
            let distinct = run(Some([2.0, next_thermal, 0.0, 0.0])).await.unwrap();
            assert!(Arc::ptr_eq(&mixed, &proportional));
            assert!(!Arc::ptr_eq(&mixed, &distinct));
            assert_eq!(calls.load(Ordering::Relaxed), 4);
        });
    }

    #[test]
    fn mobility_omitted_and_explicit_defaults_share_cached_work() {
        runtime().block_on(async {
            for series in [
                crate::MobilitySeries::BumpSpeed,
                crate::MobilitySeries::BumpDistance,
            ] {
                let count = Arc::new(AtomicUsize::new(0));
                let work_count = count.clone();
                let scheduler = Scheduler::with_work_and_graphs(
                    TEST_WORKERS,
                    |_, _, _, _, _| panic!("expected fitted mobility inputs"),
                    move |_, _, _, _| {
                        work_count.fetch_add(1, Ordering::SeqCst);
                        Ok(graphs::Prepared::Navigation(
                            crate::refine_graph::Navigation::Mobility(
                                crate::refine_graph::FittedMobility {
                                    speed: 300.,
                                    mass: 1_000_000.,
                                    inertia: 3.,
                                },
                            ),
                        ))
                    },
                );
                let omitted = crate::MobilityGraphRequest {
                    series,
                    samples_s: vec![0.0, 1.0],
                    target_mass_kg: None,
                    target_inertia: None,
                };
                let explicit = omitted.resolved_targets();
                let token = CancellationToken::new();
                let run = |graph| {
                    scheduler.evaluate(
                        fit(),
                        [1; 32],
                        ScheduledPilot::Preset(PilotPreset::All5),
                        ComparisonRequest::MobilityGraph(Box::new(graph)),
                        &token,
                    )
                };
                let first = run(omitted).await.unwrap();
                let second = run(explicit).await.unwrap();
                assert!(Arc::ptr_eq(&first, &second));
                assert_eq!(count.load(Ordering::SeqCst), 1);
            }
        });
    }

    fn capacitor_request(start: f64, cutoff: Option<f64>) -> ComparisonRequest {
        ComparisonRequest::Capacitor {
            factor_reload: false,
            spool: None,
            projected_modules: Vec::new(),
            trace: cutoff.map(|through_s| CapacitorTrace {
                starting_cap_gj: start,
                through_s,
            }),
        }
    }

    fn trace_result(request: ComparisonRequest) -> Outcome {
        let ComparisonRequest::Capacitor { trace, .. } = request else {
            unreachable!()
        };
        if trace.is_some_and(|trace| !(0.0..=600.0).contains(&trace.through_s)) {
            return Err(EvaluationError::new(
                "resource_limit",
                "metrics.trace.through_s",
                "invalid cutoff",
            ));
        }
        Ok(Arc::new(ComparisonMetrics::Capacitor(
            crate::CapacitorEvaluation {
                outcome: crate::CapacitorOutcome::Depletes { duration_s: 42.0 },
                events: trace.map(|trace| {
                    (0..=600)
                        .map(f64::from)
                        .take_while(|t| *t <= trace.through_s)
                        .map(|t| (t, trace.starting_cap_gj + t))
                        .collect()
                }),
                nosferatu: None,
            },
        )))
    }

    #[test]
    fn oversized_fleet_buffers_are_returned_once_without_displacing_a_hot_fleet() {
        runtime().block_on(async {
            let scheduler = Scheduler::with_work(|_, _, _, _| Ok(result()));
            let cancel = CancellationToken::new();
            let measure = |key, capacity| {
                scheduler.evaluate_fleet(
                    [key; 32],
                    move |_| Ok(Vec::with_capacity(capacity)),
                    &cancel,
                )
            };
            let control = measure(0, 8).await.unwrap();
            let oversized = 1024 * 1024 / size_of::<FleetMetrics>() + 1;
            for key in 1..=4 {
                let first = measure(key, oversized * key as usize).await.unwrap();
                assert!(first.capacity() >= oversized);
                assert!(!Arc::ptr_eq(
                    &first,
                    &measure(key, oversized).await.unwrap()
                ));
                assert!(Arc::ptr_eq(&control, &measure(0, 8).await.unwrap()));
            }
        });
    }

    #[test]
    fn revisited_fits_share_the_byte_and_count_limits_with_new_fits() {
        // Exercise the entry limit with small fits, then make bytes the
        // limiting factor. A newer set of controls replaces the older set.
        const MIB: usize = 1024 * 1024;
        let fitting = |id: u32| {
            let mut hash = [0; 32];
            hash[..4].copy_from_slice(&id.to_le_bytes());
            Key::Fit(
                hash,
                ScenarioKey::Preset(PilotPreset::All5),
                MetricKey::Fitting,
            )
        };
        for cost in [1024, 2048, 4096, 32768, 131072, 262144] {
            let mut cache = cache::Results::default();
            let capacity = (MIB / cost).min(512) as u32;
            let protected = capacity / 4;
            let mut next = 0;
            for _ in 0..3 {
                let controls = next..next + protected;
                for id in controls.clone() {
                    cache.remember(fitting(id), Product::Fit(result()), cost);
                    assert!(cache.get(fitting(id)).is_some());
                }
                next += protected;
                // Once the budget is full, each ordinary insertion must
                // replace one ordinary result, including demoted controls.
                for id in next..next + 2 * capacity {
                    cache.remember(fitting(id), Product::Fit(result()), cost);
                    assert!(cache.values().count() <= capacity as usize);
                }
                next += 2 * capacity;
                assert_eq!(cache.values().count(), capacity as usize);
                cache.remember(fitting(next), Product::Fit(result()), MIB);
                assert!(cache.get(fitting(next)).is_none());
                if controls.start != 0 {
                    assert!(cache.get(fitting(0)).is_none());
                }
                for id in controls.rev() {
                    assert!(cache.get(fitting(id)).is_some());
                }
            }
        }
    }

    #[test]
    fn plot_memory_pressure_evicts_old_samples_without_discarding_fits() {
        runtime().block_on(async {
            let scheduler = Scheduler::with_work(|_, _, request, _| {
                let ComparisonRequest::Capacitor { trace, .. } = request else {
                    return Ok(result());
                };
                let trace = trace.unwrap();
                let start = trace.starting_cap_gj;
                // Spare allocation is retained even if only one event occurred.
                let large = start == 9.0 || trace.through_s > 1.0;
                let mut events = Vec::with_capacity(if large { 65537 } else { 8000 });
                events.push((0.0, start));
                Ok(Arc::new(ComparisonMetrics::Capacitor(
                    crate::CapacitorEvaluation {
                        outcome: crate::CapacitorOutcome::Depletes { duration_s: 42.0 },
                        events: Some(events),
                        nosferatu: None,
                    },
                )))
            });
            let cancel = CancellationToken::new();
            let run = |metrics| {
                scheduler.evaluate(
                    fit(),
                    [1; 32],
                    ScheduledPilot::Preset(PilotPreset::All5),
                    metrics,
                    &cancel,
                )
            };
            let trace = |i| run(capacitor_request(f64::from(i), Some(1.0)));
            let control = run(ComparisonRequest::Fitting).await.unwrap();
            let hot = trace(0).await.unwrap();
            let old = trace(1).await.unwrap();
            for i in 2..8 {
                trace(i).await.unwrap();
            }
            assert!(Arc::ptr_eq(&hot, &trace(0).await.unwrap()));
            trace(8).await.unwrap();
            assert!(!Arc::ptr_eq(&old, &trace(1).await.unwrap()));
            assert!(!Arc::ptr_eq(
                &trace(9).await.unwrap(),
                &trace(9).await.unwrap()
            ));
            // An uncacheable superset must leave the usable shorter trace in place.
            run(capacitor_request(0.0, Some(2.0))).await.unwrap();
            assert!(Arc::ptr_eq(&hot, &trace(0).await.unwrap()));
            assert!(Arc::ptr_eq(
                &control,
                &run(ComparisonRequest::Fitting).await.unwrap()
            ));
        });
    }

    #[test]
    fn shorter_capacitor_traces_are_inclusive_and_retain_only_the_longest_success_per_start() {
        runtime().block_on(async {
            let calls = Arc::new(AtomicUsize::new(0));
            let counter = calls.clone();
            let scheduler = Scheduler::with_work(move |_, _, metrics, _| {
                counter.fetch_add(1, Ordering::SeqCst);
                trace_result(metrics)
            });
            let token = CancellationToken::new();
            let run = |metrics| {
                scheduler.evaluate(
                    fit(),
                    [1; 32],
                    ScheduledPilot::Preset(PilotPreset::All5),
                    metrics,
                    &token,
                )
            };
            for start in [0., 99., 412.5] {
                for end in [30., 90., 600.]
                    .into_iter()
                    .chain((0..600).rev().map(|i| f64::from(i) / 2.))
                {
                    let request = capacitor_request(start, Some(end));
                    let expected = trace_result(request.clone()).unwrap();
                    let actual = run(request).await.unwrap();
                    let ComparisonMetrics::Capacitor(want) = expected.as_ref() else {
                        unreachable!()
                    };
                    let ComparisonMetrics::Capacitor(got) = actual.as_ref() else {
                        unreachable!()
                    };
                    assert_eq!(got.events, want.events);
                }
            }
            let summary = run(capacitor_request(0., None)).await.unwrap();
            assert!(
                matches!(summary.as_ref(), ComparisonMetrics::Capacitor(c) if c.events.is_none())
            );
            assert_eq!(calls.load(Ordering::SeqCst), 9);
            assert_eq!(
                scheduler
                    .shared
                    .state
                    .lock()
                    .unwrap()
                    .cache
                    .values()
                    .count(),
                3
            );
            for end in [-0.5, 600.0001] {
                assert_eq!(
                    run(capacitor_request(0., Some(end)))
                        .await
                        .unwrap_err()
                        .code,
                    "resource_limit"
                );
            }
        });
    }

    #[test]
    fn shorter_capacitor_trace_joins_running_work_and_retries_if_only_the_longer_one_fails() {
        for fail in [false, true] {
            runtime().block_on(async {
                let gate = TestGate(Arc::new((Mutex::new(false), Condvar::new())));
                let barrier = gate.0.clone();
                let calls = Arc::new(AtomicUsize::new(0));
                let counter = calls.clone();
                let scheduler = Arc::new(Scheduler::with_work(move |_, _, metrics, cancel| {
                    if counter.fetch_add(1, Ordering::SeqCst) == 0 {
                        let _ready = barrier
                            .1
                            .wait_while(barrier.0.lock().unwrap(), |open| !*open)
                            .unwrap();
                        assert!(!cancel.is_cancelled());
                        if fail {
                            return Err(EvaluationError::new(
                                "resource_limit",
                                "metrics.trace",
                                "too many events",
                            ));
                        }
                    }
                    trace_result(metrics)
                }));
                let spawn = |end, token| {
                    let scheduler = scheduler.clone();
                    tokio::spawn(async move {
                        scheduler
                            .evaluate(
                                fit(),
                                [1; 32],
                                ScheduledPilot::Preset(PilotPreset::All5),
                                capacitor_request(100., Some(end)),
                                &token,
                            )
                            .await
                    })
                };
                let cancel = CancellationToken::new();
                let long = spawn(600., cancel.clone());
                until(|| calls.load(Ordering::SeqCst) == 1).await;
                let short = spawn(15., CancellationToken::new());
                until(|| {
                    scheduler
                        .shared
                        .state
                        .lock()
                        .unwrap()
                        .entries
                        .values()
                        .any(|job| job.listeners.len() == 2)
                        || calls.load(Ordering::SeqCst) > 1
                })
                .await;
                assert_eq!(calls.load(Ordering::SeqCst), 1);
                if !fail {
                    cancel.cancel();
                    until(|| long.is_finished()).await;
                }
                gate.open();
                assert_eq!(
                    long.await.unwrap().unwrap_err().code,
                    if fail { "resource_limit" } else { "cancelled" }
                );
                let value = short.await.unwrap().unwrap();
                let ComparisonMetrics::Capacitor(result) = value.as_ref() else {
                    unreachable!()
                };
                assert_eq!(result.events.as_ref().unwrap().last(), Some(&(15., 115.)));
                assert_eq!(calls.load(Ordering::SeqCst), 1 + usize::from(fail));
            });
        }
    }

    #[test]
    fn cache_distinguishes_metric_and_both_trace_inputs() {
        runtime().block_on(async {
            let scheduler = Scheduler::with_work(|_, _, _, _| Ok(result()));
            let token = CancellationToken::new();
            let run = |metrics| {
                scheduler.evaluate(
                    fit(),
                    [1; 32],
                    ScheduledPilot::Preset(PilotPreset::All5),
                    metrics,
                    &token,
                )
            };
            let trace = |starting_cap_gj, through_s, factor_reload| ComparisonRequest::Capacitor {
                factor_reload,
                spool: None,
                projected_modules: Vec::new(),
                trace: Some(CapacitorTrace {
                    starting_cap_gj,
                    through_s,
                }),
            };
            let cases = [
                ComparisonRequest::Fitting,
                ComparisonRequest::Capacitor {
                    trace: None,
                    factor_reload: false,
                    spool: None,
                    projected_modules: Vec::new(),
                },
                ComparisonRequest::Capacitor {
                    trace: None,
                    factor_reload: true,
                    spool: None,
                    projected_modules: Vec::new(),
                },
                trace(100.0, 30.0, false),
                trace(100.0, 30.0, true),
                trace(100.0, 31.0, false),
                trace(99.0, 30.0, false),
            ];
            let mut distinct = Vec::new();
            for metrics in cases {
                let calculated = run(metrics.clone()).await.unwrap();
                assert!(
                    distinct
                        .iter()
                        .all(|value| !Arc::ptr_eq(value, &calculated))
                );
                assert!(Arc::ptr_eq(&calculated, &run(metrics).await.unwrap()));
                distinct.push(calculated);
            }
        });
    }

    fn booster_turret_result(metrics: ComparisonRequest) -> Arc<ComparisonMetrics> {
        let metrics_result = crate::BoosterTurretEvaluation {
            turret_optimal_m: 12_000.0,
        };
        Arc::new(match metrics {
            ComparisonRequest::BoosterEffects => ComparisonMetrics::BoosterTurret(metrics_result),
            ComparisonRequest::FittedBoosterEffects => {
                ComparisonMetrics::FittedBoosterTurret(crate::FittedBoosterEvaluation {
                    metrics: metrics_result,
                    fitted_boosters: Vec::new(),
                })
            }
            _ => unreachable!("test requests only booster comparisons"),
        })
    }

    #[test]
    fn ordinary_booster_comparison_reuses_fitted_cache_and_prefers_its_exact_cache() {
        runtime().block_on(async {
            let calls = Arc::new(AtomicUsize::new(0));
            let work_calls = calls.clone();
            let scheduler = Scheduler::with_work(move |_, _, metrics, _| {
                work_calls.fetch_add(1, Ordering::SeqCst);
                Ok(booster_turret_result(metrics))
            });
            let token = CancellationToken::new();
            let run = |key, metrics| {
                scheduler.evaluate(
                    fit(),
                    [key; 32],
                    ScheduledPilot::Preset(PilotPreset::All5),
                    metrics,
                    &token,
                )
            };
            let fitted = run(1, ComparisonRequest::FittedBoosterEffects)
                .await
                .unwrap();
            let ordinary = run(1, ComparisonRequest::BoosterEffects).await.unwrap();
            assert!(matches!(
                fitted.as_ref(),
                ComparisonMetrics::FittedBoosterTurret(_)
            ));
            assert!(
                matches!(ordinary.as_ref(), ComparisonMetrics::BoosterTurret(value)
                if value.turret_optimal_m == 12_000.0)
            );
            assert_eq!(calls.load(Ordering::SeqCst), 1);

            let ordinary = run(2, ComparisonRequest::BoosterEffects).await.unwrap();
            let fitted = run(2, ComparisonRequest::FittedBoosterEffects)
                .await
                .unwrap();
            assert!(matches!(
                fitted.as_ref(),
                ComparisonMetrics::FittedBoosterTurret(_)
            ));
            assert_eq!(calls.load(Ordering::SeqCst), 3);
            assert!(Arc::ptr_eq(
                &ordinary,
                &run(2, ComparisonRequest::BoosterEffects).await.unwrap()
            ));
        });
    }

    #[test]
    fn ordinary_booster_waiter_survives_fitted_waiter_cancellation_or_optional_failure() {
        for fail_after_join in [false, true] {
            runtime().block_on(async {
                let calls = Arc::new(AtomicUsize::new(0));
                let work_calls = calls.clone();
                let gate = Arc::new((Mutex::new(false), Condvar::new()));
                let work_gate = gate.clone();
                let gate = TestGate(gate);
                let scheduler =
                    Arc::new(Scheduler::with_work(move |_, _, metrics, cancellation| {
                        let first = work_calls.fetch_add(1, Ordering::SeqCst) == 0;
                        if first {
                            let mut open = work_gate.0.lock().unwrap();
                            while !*open {
                                open = work_gate.1.wait(open).unwrap();
                            }
                            assert!(!cancellation.is_cancelled());
                            if fail_after_join {
                                return Err(EvaluationError::new(
                                    "refine_engine_error",
                                    "metrics.fitted_booster_effects",
                                    "test fitted attribute failure",
                                ));
                            }
                        }
                        Ok(booster_turret_result(metrics))
                    }));
                let spawn = |metrics, token| {
                    let scheduler = scheduler.clone();
                    tokio::spawn(async move {
                        scheduler
                            .evaluate(
                                fit(),
                                [1; 32],
                                ScheduledPilot::Preset(PilotPreset::All5),
                                metrics,
                                &token,
                            )
                            .await
                    })
                };
                let token = CancellationToken::new();
                let fitted = spawn(ComparisonRequest::FittedBoosterEffects, token.clone());
                until(|| calls.load(Ordering::SeqCst) == 1).await;
                let ordinary = spawn(ComparisonRequest::BoosterEffects, CancellationToken::new());
                until(|| {
                    scheduler
                        .shared
                        .state
                        .lock()
                        .unwrap()
                        .entries
                        .values()
                        .any(|job| job.listeners.len() == 2)
                })
                .await;
                if !fail_after_join {
                    token.cancel();
                    assert_eq!(fitted.await.unwrap().unwrap_err().code, "cancelled");
                    gate.open();
                    assert_eq!(calls.load(Ordering::SeqCst), 1);
                } else {
                    gate.open();
                    assert_eq!(
                        fitted.await.unwrap().unwrap_err().field,
                        "metrics.fitted_booster_effects"
                    );
                }
                assert!(matches!(
                    ordinary.await.unwrap().unwrap().as_ref(),
                    ComparisonMetrics::BoosterTurret(_)
                ));
                assert_eq!(
                    calls.load(Ordering::SeqCst),
                    if fail_after_join { 2 } else { 1 }
                );
                let retry = spawn(
                    ComparisonRequest::FittedBoosterEffects,
                    CancellationToken::new(),
                )
                .await
                .unwrap()
                .unwrap();
                assert!(matches!(
                    retry.as_ref(),
                    ComparisonMetrics::FittedBoosterTurret(_)
                ));
                assert_eq!(
                    calls.load(Ordering::SeqCst),
                    if fail_after_join { 3 } else { 1 }
                );
            });
        }
    }
}
