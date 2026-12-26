//! Sample the directed effects between two named ships. Every other link
//! stays at its supplied range, including links in the opposite direction.

use super::{
    Arc, CancellationToken, EvaluationError, Fit, FitId, FleetLink, FleetScenario, Issue, Link,
    MAX_RANGE_M, MOROS, ShipMeasurements, SolOwned, check_cancel, incoming, ranges::Binding,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

const MAX_POINTS: usize = 201;

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FleetRangeSweep {
    pub source: String,
    pub recipient: String,
    /// Sample all active web, neutralizer, shield repair and capacitor transfer
    /// links from source to recipient together. Use 0 to 300000 metres.
    #[schemars(length(min = 1, max = MAX_POINTS), inner(range(min = 0, max = MAX_RANGE_M)))]
    pub ranges_m: Vec<f64>,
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
}

impl FleetRangeValues {
    pub(in crate::preview) fn retained_bytes(&self) -> usize {
        size_of_val(self)
            + size_of::<f64>()
                * (self.shield_hp_per_s.capacity()
                    + self.remote_incoming_capacitor_gj_per_s.capacity()
                    + self.remote_capacitor_drain_gj_per_s.capacity()
                    + self.max_speed_m_per_s.capacity())
    }
}

#[derive(Clone, Serialize)]
pub(in crate::preview) struct Sweep {
    source: usize,
    pub(super) recipient: usize,
    ranges_m: Arc<[f64]>,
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
        if request
            .ranges_m
            .iter()
            .any(|x| !(0.0..=MAX_RANGE_M).contains(x))
        {
            return Err(Issue::new(
                "invalid_range",
                field,
                "Use distances from 0 to 300000 metres.",
                false,
            ));
        }
        let link = self.links.iter().zip(endpoints).find(|(link, _)| {
            link.endpoints() == (Some(request.source.as_str()), request.recipient.as_str())
                && matches!(
                    link,
                    FleetLink::StasisWeb { active: true, .. }
                        | FleetLink::EnergyNeutralizer { active: true, .. }
                        | FleetLink::ShieldRepair { active: true, .. }
                        | FleetLink::CapacitorTransfer { active: true, .. }
                )
        });
        let Some((_, &(Some(source), recipient))) = link else {
            return Err(Issue::new(
                "unsupported_fleet_link",
                "fleet.range_sweep",
                "Choose the source and recipient of an active web, neutralizer, shield repair or capacitor transfer link.",
                false,
            ));
        };
        Ok(Some(Sweep {
            source,
            recipient,
            ranges_m: Arc::from(request.ranges_m.as_slice()),
        }))
    }
}

impl Sweep {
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
