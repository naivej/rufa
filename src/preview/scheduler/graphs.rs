//! Separate the work that needs a fitted ship from the work that needs a plot.
//! Both stages use the scheduler's worker, waiter, cancellation and retention limits.

use std::sync::Arc;

use serde::Serialize;
use tokio_util::sync::CancellationToken;

use super::{
    ComparisonMetrics, ComparisonRequest, EvaluationError, Fit, LOCAL_SETTINGS, PilotPreset,
    RefineEvaluator, RetryInit, Scenario, ScheduledPilot,
};
use crate::preview::fleet::{FleetFit, FleetPilot, fighters, remote};
use crate::{
    refine_data::{LocalProfile, Snapshot},
    refine_graph::{self, Navigation, NavigationKind, SimulatedTimeline},
    refine_missile_graph::{
        MissileGraphEvaluator, MissileInputs, MissileSetup, TargetInputs, TargetSetup,
    },
};

/// This is both the full set of inputs to preparation (besides fit and pilot)
/// and the portion of the scheduler key that describes this work.
#[derive(Serialize)]
pub(super) enum Setup {
    Remote,
    Fighters {
        // The pair's content hash already includes the recipient, while
        // its skill level is part of this setup.
        #[serde(skip)]
        target: Option<Arc<Fit>>,
        pilot: FleetPilot,
        active: bool,
    },
    Burst,
    Ewar(refine_graph::EwarGraphSeries),
    Passive {
        offline_cap_recharger: bool,
    },
    Simulated {
        start_pct: f64,
    },
    Navigation(NavigationKind),
    Missile(MissileSetup),
    Target(TargetSetup),
}

pub(super) enum Prepared {
    Remote(Box<remote::Pair>),
    Fighters(Box<fighters::Pair>),
    Burst(refine_graph::FittedBurst),
    Ewar(refine_graph::FittedEwar),
    Passive(Box<refine_graph::FittedCharge>),
    Simulated(SimulatedTimeline),
    Navigation(Navigation),
    Missile(MissileInputs),
    Target(TargetInputs),
}

pub(super) struct Source {
    pub fit: Arc<Fit>,
    pub key: [u8; 32],
    pub pilot: ScheduledPilot,
    pub setup: Setup,
}

impl Source {
    pub(super) fn fighters(
        attacker: FleetFit,
        recipient: Option<FleetFit>,
        pilot: FleetPilot,
        active: bool,
    ) -> Result<Self, super::Issue> {
        // Use role order even if the caller listed the recipient first.
        let pair = (attacker.key, recipient.as_ref().map(|r| r.key));
        Ok(Self {
            key: super::content_hash(&pair, "metrics.fighter_range_graph")?.into(),
            fit: attacker.fit,
            pilot: ScheduledPilot::Preset(PilotPreset::All5),
            setup: Setup::Fighters {
                target: recipient.map(|r| r.fit),
                pilot,
                active,
            },
        })
    }

    pub(super) fn remote(fit: Arc<Fit>, key: [u8; 32], pilot: FleetPilot) -> Self {
        let preset = match pilot {
            FleetPilot::All0 => PilotPreset::All0,
            FleetPilot::All5 => PilotPreset::All5,
        };
        Self {
            fit,
            key,
            pilot: ScheduledPilot::Preset(preset),
            setup: Setup::Remote,
        }
    }
}

impl Setup {
    pub(super) fn for_request(
        fit: &Fit,
        metrics: &ComparisonRequest,
    ) -> Result<Option<Self>, EvaluationError> {
        use ComparisonRequest as Request;
        Ok(Some(match metrics {
            Request::EcmBurstGraph { ecm_burst_graph } => {
                ecm_burst_graph.validate()?;
                Self::Burst
            }
            Request::EwarGraph { ewar_graph } => {
                ewar_graph.validate()?;
                // The axis selects the module and, where applicable, its script.
                Self::Ewar(ewar_graph.series)
            }
            Request::Graph { graph, .. } if graph.simulated => {
                graph.validate()?;
                let pct = graph.starting_pct.unwrap_or(100.0);
                Self::Simulated {
                    start_pct: if pct == 0.0 { 0.0 } else { pct },
                }
            }
            Request::Graph { graph, .. } => {
                graph.validate()?;
                // Only one graph admits the offline Cap Recharger. Keep that
                // permission in the key only when the ship actually needs it.
                let offline_cap_recharger = graph.allows_offline_cap_recharger()
                    && fit
                        .modules
                        .iter()
                        .any(|m| m.type_id == 1195 && m.state == Some(crate::ModuleState::Offline));
                Self::Passive {
                    offline_cap_recharger,
                }
            }
            Request::MissileGraph { missile_graph } => Self::Missile(missile_graph.setup(None)?),
            Request::MissileTargetGraph {
                missile_target_graph,
            } => Self::Target(missile_target_graph.setup()?),
            Request::MissileTimeGraph {
                missile_time_graph: graph,
            } => {
                graph.validate()?;
                Self::Missile(graph.range_request().setup(Some(graph.apply_projected))?)
            }
            Request::LockGraph { lock_graph } => {
                lock_graph.validate()?;
                Self::Navigation(NavigationKind::Lock)
            }
            Request::MobilityGraph { mobility_graph } => {
                mobility_graph.validate()?;
                Self::Navigation(NavigationKind::Mobility)
            }
            Request::WarpGraph { warp_graph } => {
                warp_graph.validate()?;
                Self::Navigation(NavigationKind::Warp)
            }
            _ => return Ok(None),
        }))
    }
}

impl Prepared {
    pub(super) fn render(
        &self,
        metrics: &ComparisonRequest,
        cancel: &CancellationToken,
    ) -> Result<ComparisonMetrics, EvaluationError> {
        use ComparisonRequest as Request;
        let cancelled = || cancel.is_cancelled();
        match (self, metrics) {
            (
                Self::Fighters(fitted),
                Request::FighterRangeGraph {
                    fighter_range_graph,
                },
            ) => fitted
                .render(fighter_range_graph, cancel)
                .map(ComparisonMetrics::FighterRangeGraph),
            (Self::Burst(fitted), Request::EcmBurstGraph { ecm_burst_graph }) => fitted
                .sample(ecm_burst_graph, &cancelled)
                .map(ComparisonMetrics::EcmBurstGraph),
            (Self::Ewar(fitted), Request::EwarGraph { ewar_graph }) => fitted
                .sample(ewar_graph, &cancelled)
                .map(ComparisonMetrics::EwarGraph),
            (
                Self::Passive(fitted),
                Request::Graph {
                    graph,
                    incoming_damage_weights,
                },
            ) => fitted
                .sample(
                    graph,
                    incoming_damage_weights
                        .unwrap_or(super::super::combat_profiles::UNIFORM_DAMAGE),
                    &cancelled,
                )
                .map(ComparisonMetrics::Graph),
            (Self::Simulated(timeline), Request::Graph { graph, .. }) => {
                refine_graph::render_simulated_time(timeline, graph, &cancelled)
                    .map(ComparisonMetrics::Graph)
            }
            (
                Self::Target(fitted),
                Request::MissileTargetGraph {
                    missile_target_graph,
                },
            ) => fitted
                .render(missile_target_graph, &cancelled)
                .map(ComparisonMetrics::MissileTargetGraph),
            (Self::Missile(fitted), Request::MissileGraph { missile_graph }) => fitted
                .render_range(missile_graph, &cancelled)
                .map(ComparisonMetrics::MissileGraph),
            (Self::Missile(fitted), Request::MissileTimeGraph { missile_time_graph }) => fitted
                .render_time(missile_time_graph, &cancelled)
                .map(ComparisonMetrics::MissileTimeGraph),
            (Self::Navigation(Navigation::Lock { scan }), Request::LockGraph { lock_graph }) => {
                refine_graph::render_lock(*scan, lock_graph, &cancelled)
                    .map(ComparisonMetrics::LockGraph)
            }
            (
                Self::Navigation(Navigation::Mobility(fitted)),
                Request::MobilityGraph { mobility_graph },
            ) => refine_graph::render_mobility(fitted, mobility_graph, &cancelled)
                .map(ComparisonMetrics::MobilityGraph),
            (Self::Navigation(Navigation::Warp(fitted)), Request::WarpGraph { warp_graph }) => {
                refine_graph::render_warp(fitted, warp_graph, &cancelled)
                    .map(ComparisonMetrics::WarpGraph)
            }
            _ => unreachable!("graph setup and series must match"),
        }
    }
}

pub(super) struct Engines {
    fleet: Arc<RefineEvaluator>,
    db: Arc<Snapshot>,
    standard: RetryInit<RefineEvaluator>,
    advanced: RetryInit<RefineEvaluator>,
    missile: RetryInit<MissileGraphEvaluator>,
}

fn unavailable(error: String) -> EvaluationError {
    EvaluationError::new("local_engine_unavailable", "evaluation", error)
}

pub(super) fn missile_scenario(pilot: &ScheduledPilot) -> Result<Scenario, EvaluationError> {
    match pilot {
        ScheduledPilot::Preset(PilotPreset::All5) => {
            PilotPreset::All5.known_scenario(LOCAL_SETTINGS)
        }
        _ => None,
    }
    .ok_or_else(|| {
        EvaluationError::new(
            "unsupported_graph_pilot",
            "pilots",
            "Use All 5 for the qualified applied missile graph.",
        )
    })
}

impl Engines {
    pub(super) fn new(db: Arc<Snapshot>, fleet: Arc<RefineEvaluator>) -> Self {
        Self {
            fleet,
            db,
            standard: RetryInit::new(),
            advanced: RetryInit::new(),
            missile: RetryInit::new(),
        }
    }

    pub(super) fn local(&self, hull: crate::TypeId) -> Result<&RefineEvaluator, EvaluationError> {
        let profile = LocalProfile::for_hull(&self.db, hull);
        let engine = if profile == LocalProfile::Advanced {
            &self.advanced
        } else {
            &self.standard
        };
        engine
            .get_or_try_init(|| {
                RefineEvaluator::from_local_snapshot(&self.db, profile)
                    .map_err(|error| error.to_string())
            })
            .map_err(unavailable)
    }

    pub(super) fn missile(&self) -> Result<&MissileGraphEvaluator, EvaluationError> {
        self.missile
            .get_or_try_init(|| {
                MissileGraphEvaluator::from_verified(&self.db).map_err(|e| e.to_string())
            })
            .map_err(unavailable)
    }

    pub(super) fn prepare(
        &self,
        source: Arc<Fit>,
        pilot: ScheduledPilot,
        setup: Setup,
        cancel: &CancellationToken,
    ) -> Result<Prepared, EvaluationError> {
        let check = || {
            if cancel.is_cancelled() {
                Err(EvaluationError::new(
                    "cancelled",
                    "evaluation",
                    "The evaluation request was cancelled.",
                ))
            } else {
                Ok(())
            }
        };
        let cancelled = || cancel.is_cancelled();
        let fit = &*source;
        let guidance = match setup {
            Setup::Fighters {
                target,
                pilot,
                active,
            } => {
                return fighters::Pair::fit(&self.fleet, source, target, pilot, active, cancel)
                    .map(Prepared::Fighters);
            }
            Setup::Remote => {
                let level = match pilot {
                    ScheduledPilot::Preset(PilotPreset::All0) => 0,
                    ScheduledPilot::Preset(PilotPreset::All5) => 5,
                    _ => unreachable!("fleet pilots use All 0 or All 5"),
                };
                return remote::Pair::fit(&self.fleet, source, level, cancel).map(Prepared::Remote);
            }
            Setup::Burst => "Use All 0 or All 5 for ECM Burst graphs.",
            Setup::Ewar(_) => "Use All 0 or All 5 for EWAR graphs.",
            Setup::Missile(setup) => {
                let scenario = missile_scenario(&pilot)?;
                let engine = self.missile()?;
                check()?;
                return engine
                    .prepare(fit, &scenario, setup, &cancelled)
                    .map(Prepared::Missile);
            }
            Setup::Target(setup) => {
                let scenario = missile_scenario(&pilot)?;
                let engine = self.missile()?;
                check()?;
                return engine
                    .prepare_target(fit, &scenario, setup, &cancelled)
                    .map(Prepared::Target);
            }
            Setup::Simulated { .. } | Setup::Passive { .. } => {
                "Use All 0 or All 5 for charge graphs."
            }
            Setup::Navigation(NavigationKind::Lock) => "Use All 0 or All 5 for Lock Time graphs.",
            Setup::Navigation(NavigationKind::Warp) => "Use All 0 or All 5 for Warp Time.",
            Setup::Navigation(NavigationKind::Mobility) => {
                "Use All 0 or All 5 for Mobility graphs."
            }
        };
        let scenario = match pilot {
            ScheduledPilot::Preset(pilot) => pilot.known_scenario(LOCAL_SETTINGS),
            _ => None,
        }
        .ok_or_else(|| EvaluationError::new("unsupported_graph_pilot", "pilots", guidance))?;
        let engine = self.local(fit.ship_type_id)?;
        check()?;
        match setup {
            Setup::Burst => engine.prepare_burst(fit, &scenario).map(Prepared::Burst),
            Setup::Ewar(series) => engine
                .prepare_ewar(fit, &scenario, series)
                .map(Prepared::Ewar),
            Setup::Passive {
                offline_cap_recharger,
            } => engine
                .prepare_passive_charge(fit, &scenario, offline_cap_recharger)
                .map(Prepared::Passive),
            Setup::Simulated { start_pct } => engine
                .evaluate_simulated_timeline_cancellable(fit, &scenario, start_pct, &cancelled)
                .map(Prepared::Simulated),
            Setup::Navigation(kind) => engine
                .navigation(fit, &scenario, kind, &cancelled)
                .map(Prepared::Navigation),
            Setup::Remote | Setup::Fighters { .. } | Setup::Missile(_) | Setup::Target(_) => {
                unreachable!("this plot uses a different evaluator")
            }
        }
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires the pinned Pyfa eve.db"]
fn local_hulls_share_one_source_per_tech_family() {
    let path = std::env::var_os("RUFA_EVE_DB").unwrap();
    let connection = crate::catalog::open_verified(std::path::Path::new(&path)).unwrap();
    let db = Arc::new(Snapshot::load(&connection).unwrap());
    let fleet = RefineEvaluator::from_prepared(crate::refine_data::prepare(&db).unwrap());
    let engines = Engines::new(db.clone(), Arc::new(fleet));
    let standard = engines.local(crate::refine_data::KESTREL).unwrap();
    for (hull, _) in db.types.hulls() {
        let matching = db.attributes.value(hull, 422).unwrap_or(1.0) == 1.0;
        assert_eq!(
            matching,
            std::ptr::eq(standard, engines.local(hull).unwrap()),
            "hull {hull}"
        );
    }
}
