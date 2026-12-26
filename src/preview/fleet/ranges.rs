//! Keep the fitted ships and projection endpoints fixed for a distance sweep.
//! Command bursts change native fleet membership. Replicated repairers add
//! extra ships. Both stay on the one-shot path.

use super::{
    Arc, CancellationToken, EvaluationError, Fit, FitId, FleetMetrics, ItemId, Link, PValue,
    ShipMeasurements, SolOwned, attach, check_cancel,
    dependencies::{Group, Options},
    install_group, measure_ship,
};
use std::sync::Mutex;

/// Separate distances only after resolving active, qualified links. The
/// remaining ordered links identify both the system and the order of updates.
pub(super) fn separate(links: &mut [Link]) -> Option<Vec<f64>> {
    if links.is_empty()
        || links.iter().any(|link| {
            matches!(
                link,
                Link::Boost { .. } | Link::GenericBoost { .. } | Link::Repair { amount: 2.., .. }
            )
        })
    {
        return None;
    }
    Some(
        links
            .iter_mut()
            .map(|link| {
                let (Link::Web { range_m, .. }
                | Link::Repair { range_m, .. }
                | Link::Transfer { range_m, .. }
                | Link::Neutralizer { range_m, .. }) = link
                else {
                    unreachable!("only ranged links remain")
                };
                std::mem::take(range_m)
            })
            .collect(),
    )
}

type Recipient = (usize, FitId, ShipMeasurements);
type Binding = (ItemId, ItemId);

pub(in crate::preview) struct Formation {
    system: Mutex<SolOwned>,
    bindings: Vec<Binding>,
    recipients: Vec<Recipient>,
    participants: usize,
}

impl Formation {
    pub(super) fn prepare(
        engine: &crate::RefineEvaluator,
        fits: &[Arc<Fit>],
        levels: &[u8],
        links: Vec<Link>,
        group: Group,
        options: Options,
        cancellation: &CancellationToken,
    ) -> Result<Self, EvaluationError> {
        let (mut sol, ships) =
            install_group(engine, fits, levels, fits.len(), group, cancellation)?;
        let bindings = links
            .into_iter()
            .map(|link| attach(&mut sol, link, &ships))
            .collect::<Result<_, _>>()?;
        let recipients = ships
            .iter()
            .enumerate()
            .filter(|(index, _)| group.measures(*index))
            .map(|(index, ship)| {
                let fit = ship.as_ref().expect("measured member").fit;
                (index, fit, ShipMeasurements::for_fit(&fits[index], options))
            })
            .collect();
        Ok(Self {
            system: Mutex::new(sol),
            bindings,
            recipients,
            participants: ships.iter().flatten().count(),
        })
    }

    pub(in crate::preview) fn measure(
        &self,
        distances: &[f64],
        cancel: &CancellationToken,
    ) -> Result<Vec<FleetMetrics>, EvaluationError> {
        check_cancel(cancel)?;
        let mut sol = self.system.lock().map_err(|_| {
            EvaluationError::new(
                "refine_engine_error",
                "fleet",
                "The fitted fleet was interrupted. Retry the request.",
            )
        })?;
        // Reapply every distance, including after an interrupted evaluation.
        assert_eq!(distances.len(), self.bindings.len());
        for ((source, target), &range_m) in self.bindings.iter().zip(distances) {
            check_cancel(cancel)?;
            sol.get_module(source)
                .expect("installed projector")
                .get_proj(target)
                .expect("installed projection")
                .set_range(PValue::from_f64_checked(range_m).expect("qualified distance"));
        }
        self.recipients
            .iter()
            .map(|&(index, fit, options)| {
                check_cancel(cancel)?;
                measure_ship(&mut sol, fit, index, options)
            })
            .collect()
    }

    pub(in crate::preview) fn failed(&self) -> bool {
        self.system.is_poisoned()
    }

    pub(in crate::preview) fn participants(&self) -> usize {
        self.participants
    }

    pub(in crate::preview) fn heap_bytes(&self) -> usize {
        self.bindings.capacity() * size_of::<Binding>()
            + self.recipients.capacity() * size_of::<Recipient>()
    }
}
