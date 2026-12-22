//! Time and distance plots use the same pair. Only the projection's distance
//! changes during sampling. Locking, reload choices and plot bounds belong
//! to the request, never to the shared Refine state.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use refine_core::{
    FitId, ItemId, PValue, SolOwned,
    pyfa_graph::{RemoteRepairCycle, RemoteRepairSchedule},
    stats::StatOutRepItemKinds,
};
use tokio_util::sync::CancellationToken;

use super::{
    ANCILLARY_REMOTE_SHIELD_BOOSTER, KESTREL, REMOTE_SHIELD_BOOSTER, RemoteRepairGraphRequest,
    RemoteRepairGraphValues, RemoteRepairTimeRequest, RemoteRepairTimeSeries,
    RemoteRepairTimeValues, example_fit, has_ancillary_repair, install_fleet, normalize_fit,
};
use crate::{EvaluationError, Fit, ModuleState, RefineEvaluator};

const RANGE: &str = "remote_repair_graph";
const TIME: &str = "remote_repair_time_graph";

pub(in crate::preview) struct Pair {
    lock: f64,
    ancillary: bool,
    schedule: Option<RemoteRepairSchedule>,
    projection: Option<Mutex<Projection>>,
}

struct Projection {
    sol: SolOwned,
    source: FitId,
    target: ItemId,
    repair: ItemId,
    rates: HashMap<u64, f64>,
}

fn error(field: &str, detail: impl ToString) -> EvaluationError {
    EvaluationError::new("refine_engine_error", field, detail.to_string())
}

impl Pair {
    pub(in crate::preview) fn fit(
        engine: &RefineEvaluator,
        fit: Arc<Fit>,
        level: u8,
        cancellation: &CancellationToken,
    ) -> Result<Box<Self>, EvaluationError> {
        let ancillary = has_ancillary_repair(&fit);
        let active = fit.modules.iter().any(|m| {
            matches!(
                m.type_id,
                REMOTE_SHIELD_BOOSTER | ANCILLARY_REMOTE_SHIELD_BOOSTER
            ) && m.state == Some(ModuleState::Active)
        });
        let recipient = Arc::new(
            normalize_fit(example_fit("Kestrel", KESTREL).fit).expect("qualified example"),
        );
        let (mut sol, ships) = install_fleet(engine, &[fit, recipient], &[level, 5], cancellation)?;
        let source = ships[0].fit;
        let lock = sol
            .get_fit(&source)
            .expect("installed source")
            .stats()
            .get_stat_lock_range()
            .map_err(|e| error(RANGE, e))?
            .into_f64();
        let repair = ships[0].repair.expect("qualified repair");
        let target = ships[1].ship;
        // A range request does not require a supported time schedule.
        let schedule = if active {
            let mut module = sol.get_module(&repair).expect("installed repair");
            if ancillary {
                module.get_pyfa_ancillary_shield_schedule()
            } else {
                module
                    .get_pyfa_simple_shield_cycle()
                    .map(|(duration_s, amount_hp)| RemoteRepairSchedule {
                        cycle: RemoteRepairCycle {
                            duration_s,
                            amount_hp,
                        },
                        reload: None,
                    })
            }
        } else {
            None
        };
        let projection = active.then(|| {
            Mutex::new(Projection {
                sol,
                source,
                target,
                repair,
                rates: HashMap::new(),
            })
        });
        Ok(Box::new(Self {
            lock,
            ancillary,
            schedule,
            projection,
        }))
    }

    pub(in crate::preview) fn failed(&self) -> bool {
        self.projection.as_ref().is_some_and(Mutex::is_poisoned)
    }

    fn rate(&self, distance: f64, ignore_lock: bool, field: &str) -> Result<f64, EvaluationError> {
        // Pyfa converts graph distances to kilometres and back before
        // testing the lock boundary. Cache only Refine's applied result.
        let range = distance / 1000.0 * 1000.0;
        let Some(projection) = &self.projection else {
            return Ok(0.0);
        };
        if !ignore_lock && range > self.lock {
            return Ok(0.0);
        }
        let mut projection = projection.lock().map_err(|_| {
            error(
                field,
                "The remote repair calculation stopped. Retry the graph.",
            )
        })?;
        projection.applied(range, field)
    }

    pub(in crate::preview) fn range(
        &self,
        request: &RemoteRepairGraphRequest,
        cancellation: &CancellationToken,
    ) -> Result<RemoteRepairGraphValues, EvaluationError> {
        let mut points = Vec::with_capacity(request.ranges_m.len());
        for &distance in &request.ranges_m {
            if cancellation.is_cancelled() {
                return Err(EvaluationError::new(
                    "cancelled",
                    RANGE,
                    "Graph evaluation cancelled.",
                ));
            }
            points.push((
                distance,
                self.rate(distance, request.ignore_lock_range, RANGE)?,
            ));
        }
        Ok(RemoteRepairGraphValues {
            source_lock_range_m: self.lock,
            x_unit: "m",
            y_unit: "HP/s",
            points,
        })
    }

    pub(in crate::preview) fn time(
        &self,
        request: &RemoteRepairTimeRequest,
        cancellation: &CancellationToken,
    ) -> Result<RemoteRepairTimeValues, EvaluationError> {
        use crate::time_graph::{TimeGraphError, remote_repair_schedule_graph};
        let ancillary_reload = self
            .ancillary
            .then_some(request.ancillary_reload.unwrap_or(true));
        let mut schedule = self.schedule;
        let application = if let Some(schedule) = &mut schedule {
            if ancillary_reload == Some(false) {
                schedule.reload = None;
            }
            if let Some(distance) = request.distance_m {
                let applied = self.rate(distance, request.ignore_lock_range, TIME)?;
                let raw = schedule.cycle;
                (applied / (raw.amount_hp / raw.duration_s)).clamp(0.0, 1.0)
            } else {
                1.0
            }
        } else if self.projection.is_some() {
            return Err(EvaluationError::new(
                "unsupported_graph_fit",
                TIME,
                "The repair module does not have a supported immediate shield repair schedule.",
            ));
        } else {
            0.0
        };
        let result = remote_repair_schedule_graph(
            schedule,
            application,
            request.series,
            &request.samples_s,
            request.plot_range_s,
            &|| cancellation.is_cancelled(),
        )
        .map_err(|failure| match failure {
            TimeGraphError::Cancelled => {
                EvaluationError::new("cancelled", TIME, "Graph evaluation cancelled.")
            }
            TimeGraphError::PointLimit => EvaluationError::new(
                "resource_limit",
                TIME,
                "The repair cycle produces too many events.",
            ),
            TimeGraphError::InvalidInput => error(TIME, "Invalid native repair-time graph inputs"),
        })?;
        Ok(RemoteRepairTimeValues {
            source_lock_range_m: self.lock,
            x_unit: "s",
            y_unit: if matches!(request.series, RemoteRepairTimeSeries::Rps) {
                "HP/s"
            } else {
                "HP"
            },
            markers: result.markers,
            ancillary_reload,
            plot: result.plot,
        })
    }
}

impl Projection {
    fn applied(&mut self, range: f64, field: &str) -> Result<f64, EvaluationError> {
        let key = range.to_bits();
        if let Some(&rate) = self.rates.get(&key) {
            return Ok(rate);
        }
        let mut module = self.sol.get_module(&self.repair).expect("installed repair");
        if module.get_proj(&self.target).is_err() {
            module.add_proj(&self.target).map_err(|e| error(field, e))?;
        }
        module
            .get_proj(&self.target)
            .expect("installed projection")
            .set_range(PValue::from_f64_checked(range).expect("checked distance"));
        let rate = self
            .sol
            .get_fit(&self.source)
            .expect("installed source")
            .stats()
            .get_stat_outgoing_rps_applied(
                StatOutRepItemKinds::default().with_pyfa_graph_range_rounding(true),
                Default::default(),
                &self.target,
            )
            .map_err(|e| error(field, e))?
            .shield
            .into_f64();
        // Two full grids cover a pan or a resample, even across lock settings.
        if self.rates.len() >= 2 * 201 {
            self.rates.clear();
        }
        self.rates.insert(key, rate);
        Ok(rate)
    }
}
