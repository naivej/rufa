//! The fleet table and the range graph observe the same two-ship projection.
//! Only movement and damage options affect application. Distance masks the
//! result at the carrier's lock range without changing either ship's fit.

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

use refine_core::{FitId, SolOwned};
use serde::Serialize;
use tokio_util::sync::CancellationToken;

use super::{
    FleetFighterDamage, FleetMetrics, FleetPilot, KESTREL, ShipMeasurements, install_fleet,
    measure_ship,
};
use crate::{
    EvaluationError, FighterRangeGraphEvaluation, FighterRangeGraphRequest, Fit, RefineEvaluator,
    refine_fighter_damage::{self, FighterApplication, FighterTarget, Following},
};

#[derive(Clone, Copy, Serialize)]
pub(in crate::preview) struct Attack {
    pub source: usize,
    pub recipient: usize,
    pub range_m: f64,
    pub target_speed_percent: f64,
    pub apply_target_resists: bool,
    pub factor_reload: bool,
    pub active: bool,
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct ApplicationKey {
    speed: u64,
    apply_resists: bool,
    factor_reload: bool,
}

struct Projection {
    sol: SolOwned,
    following: Following,
    carrier: FitId,
    recipient: FitId,
    recent: VecDeque<(ApplicationKey, FighterApplication)>,
    // Read these only for the fleet view. Paper DPS depends on Factor Reload.
    ships: [Option<[FleetMetrics; 2]>; 2],
}

pub(in crate::preview) struct Pair(Mutex<Projection>);

impl Pair {
    pub(in crate::preview) fn fit(
        engine: &RefineEvaluator,
        source: Arc<Fit>,
        target: Option<Arc<Fit>>,
        target_pilot: FleetPilot,
        active: bool,
        cancel: &CancellationToken,
    ) -> Result<Box<Self>, EvaluationError> {
        let recipient = target.unwrap_or_else(|| Arc::new(Fit::from_modules(KESTREL, Vec::new())));
        let fits = [source, recipient];
        let (mut sol, installed) =
            install_fleet(engine, &fits, &[5, target_pilot.level()], cancel)?;
        let following = refine_fighter_damage::follow(
            &mut sol,
            &installed[0].fit,
            &fits[0].fighters,
            &installed[0].fighters,
            FighterTarget {
                ship: installed[1].ship,
                fit: installed[1].fit,
            },
            active,
        )
        .map_err(|detail| EvaluationError::new("refine_engine_error", "metrics", detail))?;
        Ok(Box::new(Self(Mutex::new(Projection {
            sol,
            following,
            carrier: installed[0].fit,
            recipient: installed[1].fit,
            recent: VecDeque::new(),
            ships: [None, None],
        }))))
    }

    pub(in crate::preview) fn failed(&self) -> bool {
        self.0.is_poisoned()
    }

    fn lock(&self, field: &str) -> Result<std::sync::MutexGuard<'_, Projection>, EvaluationError> {
        self.0.lock().map_err(|_| {
            EvaluationError::new(
                "refine_engine_error",
                field,
                "The fighter projection stopped.",
            )
        })
    }

    pub(in crate::preview) fn render(
        &self,
        request: &FighterRangeGraphRequest,
        cancel: &CancellationToken,
    ) -> Result<FighterRangeGraphEvaluation, EvaluationError> {
        let field = "metrics";
        let application = self.lock(field)?.application(
            request.target_speed_percent,
            request.apply_target_resists,
            request.factor_reload,
            field,
            cancel,
        )?;
        application.range_graph(request, &|| cancel.is_cancelled())
    }

    pub(in crate::preview) fn fleet(
        &self,
        attack: Attack,
        sweep: Option<&super::sweep::Sweep>,
        cancel: &CancellationToken,
    ) -> Result<Vec<FleetMetrics>, EvaluationError> {
        let mut state = self.lock("fleet.links")?;
        let application = state.application(
            attack.target_speed_percent,
            attack.apply_target_resists,
            attack.factor_reload,
            "fleet.links",
            cancel,
        )?;
        let slot = usize::from(attack.factor_reload);
        if state.ships[slot].is_none() {
            let options = ShipMeasurements {
                factor_reload: attack.factor_reload,
                ..Default::default()
            };
            let Projection {
                sol,
                carrier,
                recipient,
                ..
            } = &mut *state;
            state.ships[slot] = Some([
                measure_ship(sol, *carrier, attack.source, options)?,
                measure_ship(
                    sol,
                    *recipient,
                    attack.recipient,
                    ShipMeasurements::default(),
                )?,
            ]);
        }
        let mut ships = state.ships[slot]
            .as_ref()
            .expect("measured both ships")
            .to_vec();
        if let Some(plan) = sweep {
            let mut values = Box::<super::FleetRangeValues>::default();
            for (distance, speed) in plan.motion(attack.target_speed_percent) {
                let sample = state.application(
                    speed,
                    attack.apply_target_resists,
                    attack.factor_reload,
                    "fleet.links",
                    cancel,
                )?;
                let (dps, volley) = sample.at(distance, false);
                values
                    .target_speed_m_per_s
                    .push(sample.target_speed_m_per_s);
                values.applied_dps.push(dps);
                values.applied_volley_hp.push(volley);
            }
            // The pair stores carrier then recipient, before restoring request order.
            ships[1].by_range = Some(values);
        }
        drop(state);
        let (applied_dps, applied_volley_hp) = application.at(attack.range_m, false);
        ships[0].outgoing_fighter_damage = Some(FleetFighterDamage {
            recipient_index: attack.recipient,
            source_lock_range_m: application.lock_range_m,
            target_signature_m: application.target_signature_m,
            target_speed_m_per_s: application.target_speed_m_per_s,
            applied_dps,
            applied_volley_hp,
            factor_reload: attack.factor_reload,
        });
        ships.swap(0, attack.source);
        Ok(ships)
    }
}

impl Projection {
    fn application(
        &mut self,
        speed_percent: f64,
        apply_resists: bool,
        factor_reload: bool,
        field: &str,
        cancel: &CancellationToken,
    ) -> Result<FighterApplication, EvaluationError> {
        if cancel.is_cancelled() {
            return Err(EvaluationError::new(
                "cancelled",
                field,
                "Fighter evaluation was cancelled.",
            ));
        }
        let key = ApplicationKey {
            speed: speed_percent.to_bits(),
            apply_resists,
            factor_reload,
        };
        if let Some((_, application)) = self.recent.iter().find(|(cached, _)| *cached == key) {
            return Ok(*application);
        }
        let application = self
            .following
            .application(&mut self.sol, speed_percent, apply_resists, factor_reload)
            .map_err(|detail| EvaluationError::new("refine_engine_error", field, detail))?;
        // Keep both reload choices and shield settings at two recent speeds.
        self.recent.push_front((key, application));
        self.recent.truncate(8);
        Ok(application)
    }
}
