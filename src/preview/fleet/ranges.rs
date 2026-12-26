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
            .map(|link| std::mem::take(distance(link)))
            .collect(),
    )
}

fn distance(link: &mut Link) -> &mut f64 {
    match link {
        Link::Web { range_m, .. }
        | Link::Repair { range_m, .. }
        | Link::Transfer { range_m, .. }
        | Link::Neutralizer { range_m, .. } => range_m,
        _ => unreachable!("only ranged links have bindings"),
    }
}

type Recipient = (usize, FitId, ShipMeasurements);
pub(super) struct Binding {
    pub(super) link: Link,
    pub(super) source: ItemId,
    pub(super) target: ItemId,
}

impl Binding {
    pub(super) fn restore(&self, sol: &mut SolOwned) {
        let mut link = self.link;
        self.set_range(sol, *distance(&mut link));
    }

    pub(super) fn set_range(&self, sol: &mut SolOwned, range_m: f64) {
        sol.get_module(&self.source)
            .expect("installed projector")
            .get_proj(&self.target)
            .expect("installed projection")
            .set_range(PValue::from_f64_checked(range_m).expect("qualified distance"));
    }
}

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
        sweep: Option<&super::sweep::Sweep>,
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
        for (binding, &range_m) in self.bindings.iter().zip(distances) {
            check_cancel(cancel)?;
            binding.set_range(&mut sol, range_m);
        }
        let mut metrics = Vec::with_capacity(self.recipients.len());
        for &(index, fit, options) in &self.recipients {
            check_cancel(cancel)?;
            metrics.push(measure_ship(&mut sol, fit, index, options)?);
        }
        if let Some(sweep) = sweep {
            let (position, &(_, fit, options)) = self
                .recipients
                .iter()
                .enumerate()
                .find(|(_, (i, _, _))| *i == sweep.recipient)
                .expect("measured recipient");
            metrics[position].by_range =
                Some(sweep.sample(&mut sol, &self.bindings, fit, options, cancel)?);
        }
        Ok(metrics)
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
