//! Sample the directed effects between two named ships. Every other link
//! stays at its supplied range, including links in the opposite direction.

use super::{
    Arc, CancellationToken, EvaluationError, Fit, FitId, FleetLink, FleetScenario, Issue, Link,
    MAX_RANGE_M, MOROS, ShipMeasurements, SolOwned, check_cancel, incoming, ranges::Binding,
};
use crate::refine_fighter_damage::MAX_RANGE_M as FIGHTER_RANGE_M;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

const MAX_POINTS: usize = 201;

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FleetRangeSweep {
    pub source: String,
    pub recipient: String,
    /// Move active web, neutralizer, shield repair and capacitor transfer links
    /// together up to 300000 m, or one active fighter attack up to 500000 m.
    #[schemars(length(min = 1, max = MAX_POINTS), inner(range(min = 0, max = FIGHTER_RANGE_M)))]
    pub ranges_m: Vec<f64>,
    /// Fighter attacks only. One target speed per distance, as a percentage
    /// of maximum speed. Omit to use the link's speed at every distance.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = MAX_POINTS), inner(range(min = 0, max = 100)))]
    pub target_speeds_percent: Option<Vec<f64>>,
}

/// Recipient totals in ranges_m order, including other fixed projectors.
/// Only measurements affected by the selected links are included.
#[derive(Clone, Debug, Default, Serialize, JsonSchema)]
pub struct FleetRangeValues {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub shield_hp_per_s: Vec<f64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub remote_incoming_capacitor_gj_per_s: Vec<f64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub remote_capacitor_drain_gj_per_s: Vec<f64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub max_speed_m_per_s: Vec<f64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub target_speed_m_per_s: Vec<f64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub applied_dps: Vec<f64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub applied_volley_hp: Vec<f64>,
}

impl FleetRangeValues {
    pub(in crate::preview) fn retained_bytes(&self) -> usize {
        size_of_val(self)
            + size_of::<f64>()
                * (self.shield_hp_per_s.capacity()
                    + self.remote_incoming_capacitor_gj_per_s.capacity()
                    + self.remote_capacitor_drain_gj_per_s.capacity()
                    + self.max_speed_m_per_s.capacity()
                    + self.target_speed_m_per_s.capacity()
                    + self.applied_dps.capacity()
                    + self.applied_volley_hp.capacity())
    }
}

#[derive(Clone, Serialize)]
pub(in crate::preview) struct Sweep {
    source: usize,
    pub(super) recipient: usize,
    ranges_m: Arc<[f64]>,
    target_speeds_percent: Option<Arc<[f64]>>,
}

impl FleetScenario {
    pub(super) fn sweep(
        &self,
        endpoints: &[(Option<usize>, usize)],
    ) -> Result<Option<Sweep>, Issue> {
        let Some(request) = &self.range_sweep else {
            return Ok(None);
        };
        let field = "fleet.range_sweep.ranges_m";
        super::super::check_length(field, request.ranges_m.len(), MAX_POINTS)?;
        let link = self.links.iter().zip(endpoints).find(|(link, _)| {
            link.endpoints() == (Some(request.source.as_str()), request.recipient.as_str())
                && matches!(
                    link,
                    FleetLink::StasisWeb { active: true, .. }
                        | FleetLink::EnergyNeutralizer { active: true, .. }
                        | FleetLink::ShieldRepair { active: true, .. }
                        | FleetLink::CapacitorTransfer { active: true, .. }
                        | FleetLink::FighterAttack { active: true, .. }
                )
        });
        let Some((link, &(Some(source), recipient))) = link else {
            return Err(Issue::new(
                "unsupported_fleet_link",
                "fleet.range_sweep",
                "Choose the source and recipient of an active web, neutralizer, shield repair, capacitor transfer or fighter attack.",
                false,
            ));
        };
        let fighter = matches!(link, FleetLink::FighterAttack { .. });
        let max = if fighter {
            FIGHTER_RANGE_M
        } else {
            MAX_RANGE_M
        };
        if request.ranges_m.iter().any(|x| !(0.0..=max).contains(x)) {
            return Err(Issue::new(
                "invalid_range",
                field,
                format!("Use distances from 0 to {max} metres."),
                false,
            ));
        }
        if let Some(speeds) = &request.target_speeds_percent {
            let field = "fleet.range_sweep.target_speeds_percent";
            if !fighter {
                return Err(Issue::new(
                    "unsupported_fleet_link",
                    field,
                    "Only a fighter attack can sample target speeds.",
                    false,
                ));
            }
            if speeds.len() != request.ranges_m.len()
                || speeds.iter().any(|x| !(0.0..=100.0).contains(x))
            {
                return Err(Issue::new(
                    "invalid_target_speed",
                    field,
                    "Supply one speed from 0 through 100 percent for each distance.",
                    false,
                ));
            }
        }
        Ok(Some(Sweep {
            source,
            recipient,
            ranges_m: Arc::from(request.ranges_m.as_slice()),
            target_speeds_percent: request.target_speeds_percent.as_deref().map(Arc::from),
        }))
    }
}

impl Sweep {
    pub(super) fn motion(&self, speed: f64) -> impl Iterator<Item = (f64, f64)> + '_ {
        self.ranges_m.iter().enumerate().map(move |(i, &range)| {
            (
                range,
                self.target_speeds_percent
                    .as_ref()
                    .map_or(speed, |speeds| speeds[i]),
            )
        })
    }

    pub(super) fn check_recipient(&self, fits: &[Arc<Fit>]) -> Result<(), Issue> {
        if fits[self.recipient].ship_type_id == MOROS && self.ranges_m.iter().any(|d| *d != 5000.) {
            return Err(Issue::new(
                "unsupported_fleet_link",
                "fleet.range_sweep.ranges_m",
                "Shield repair and capacitor transfer to a Moros require 5000 metres.",
                false,
            ));
        }
        Ok(())
    }

    pub(super) fn sample(
        &self,
        sol: &mut SolOwned,
        bindings: &[Binding],
        fit: FitId,
        options: ShipMeasurements,
        cancel: &CancellationToken,
    ) -> Result<Box<FleetRangeValues>, EvaluationError> {
        let selected: Vec<_> = bindings
            .iter()
            .filter(|b| b.link.endpoints() == (Some(self.source), self.recipient))
            .collect();
        assert!(
            !selected.is_empty(),
            "qualified link belongs to the measured group"
        );
        let mut values = Box::<FleetRangeValues>::default();
        for &distance in self.ranges_m.iter() {
            check_cancel(cancel)?;
            for binding in &selected {
                binding.set_range(sol, distance);
            }
            let index = self.recipient;
            let mut recipient = sol.get_fit(&fit).expect("installed recipient");
            let mut stats = recipient.stats();
            for binding in &selected {
                match binding.link {
                    Link::Repair { .. } => values
                        .shield_hp_per_s
                        .push(incoming::repairs(&mut stats, index, options.pyfa_repairs)?.shield),
                    Link::Transfer { .. } => values
                        .remote_incoming_capacitor_gj_per_s
                        .push(incoming::transfer(&mut stats, index, options.moros)?),
                    Link::Neutralizer { .. } => values
                        .remote_capacitor_drain_gj_per_s
                        .push(incoming::drain(&mut stats, index)?),
                    Link::Web { .. } => values
                        .max_speed_m_per_s
                        .push(incoming::speed(&mut stats, index)?),
                    _ => unreachable!("only ranged links can be sampled"),
                }
            }
        }
        Ok(values)
    }
}
