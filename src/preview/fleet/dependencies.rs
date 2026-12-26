//! Schedule together the ships affected by the same swaps. Keep every
//! upstream projector in the native system, even if its own result is shared.

use super::{
    Arc, Fit, FleetMetrics, FleetScenario, Issue, Link, MAX_SHIPS, Preview, calculate,
    content_hash, ranges,
};
use serde::Serialize;
use tokio_util::sync::CancellationToken;

type ShipMask = u8;
const _: () = assert!(MAX_SHIPS <= ShipMask::BITS as usize);

fn contains(ships: ShipMask, index: usize) -> bool {
    ships & (1 << index) != 0
}

impl FleetScenario {
    pub(super) fn swap_targets(&self) -> ShipMask {
        self.ships
            .iter()
            .enumerate()
            .fold(0, |mask, (index, ship)| {
                if self.swaps.iter().any(|swap| swap.ship_id == ship.id) {
                    mask | (1 << index)
                } else {
                    mask
                }
            })
    }
}

impl Link {
    pub(super) fn endpoints(&self) -> (Option<usize>, usize) {
        match *self {
            Self::Web {
                source, recipient, ..
            }
            | Self::Repair {
                source, recipient, ..
            }
            | Self::Transfer {
                source, recipient, ..
            }
            | Self::Neutralizer {
                source, recipient, ..
            }
            | Self::Boost { source, recipient } => (Some(source), recipient),
            Self::GenericBoost { recipient, .. } => (None, recipient),
        }
    }

    fn applies_to(&self, inputs: ShipMask) -> bool {
        contains(inputs, self.endpoints().1)
            // An emitter also boosts itself, even when the explicit
            // recipient is measured by another job.
            || matches!(*self, Self::Boost{source,..} if contains(inputs,source))
    }
}

#[derive(Clone, Copy, Default, Serialize)]
pub(super) struct Group {
    inputs: ShipMask,
    outputs: ShipMask,
}

impl Group {
    pub(super) fn includes(self, index: usize) -> bool {
        contains(self.inputs, index)
    }

    pub(super) fn measures(self, index: usize) -> bool {
        contains(self.outputs, index)
    }
}

pub(super) fn groups(count: usize, links: &[Link], swaps: ShipMask) -> Vec<Group> {
    if swaps == 0 {
        let all = ((1u16 << count) - 1) as ShipMask;
        return vec![Group {
            inputs: all,
            outputs: all,
        }];
    }
    // Each ship starts with itself and inherits its sources' dependencies.
    // Transitive closure over the six participants also handles cycles.
    let mut inputs: [ShipMask; MAX_SHIPS] = std::array::from_fn(|i| 1 << i);
    for link in links {
        if let (Some(from), to) = link.endpoints() {
            inputs[to] |= 1 << from;
        }
    }
    for via in 0..count {
        for i in 0..count {
            if contains(inputs[i], via) {
                inputs[i] |= inputs[via];
            }
        }
    }
    let mut groups = std::collections::BTreeMap::<ShipMask, Group>::new();
    for (index, &dependencies) in inputs[..count].iter().enumerate() {
        let group = groups.entry(dependencies & swaps).or_default();
        group.inputs |= dependencies;
        group.outputs |= 1 << index;
    }
    // Start the independent work first. The common group is shared by
    // every variant through the same bounded scheduler as a full fleet.
    groups.into_values().rev().collect()
}

#[derive(Clone, Copy, Serialize, Default)]
pub(super) struct Options {
    pub(super) web_speed: bool,
    pub(super) capacitor_drain: bool,
    pub(super) pyfa_repairs: bool,
}

pub(super) struct Projections {
    pub(super) fits: Vec<Arc<Fit>>,
    pub(super) keys: Vec<[u8; 32]>,
    pub(super) levels: Vec<u8>,
    pub(super) links: Vec<Link>,
    pub(super) options: Options,
    pub(super) sweep: Option<super::sweep::Sweep>,
}

pub(super) struct Measurements {
    pub(super) group: Group,
    pub(super) options: Options,
    pub(super) sweep: Option<super::sweep::Sweep>,
}

impl Projections {
    pub(super) async fn evaluate(
        self,
        preview: &Preview,
        swaps: ShipMask,
        cancel: &CancellationToken,
    ) -> Result<Arc<Vec<FleetMetrics>>, Issue> {
        let count = self.fits.len();
        let options = self.options;
        let mut result = vec![None; count];
        for group in groups(count, &self.links, swaps) {
            let members: Vec<_> = (0..count)
                .filter(|&i| group.includes(i))
                .map(|i| (self.keys[i], self.levels[i]))
                .collect();
            let mut links: Vec<_> = self
                .links
                .iter()
                .copied()
                .filter(|l| l.applies_to(group.inputs))
                .collect();
            let distances = ranges::separate(&mut links);
            let sweep = self
                .sweep
                .as_ref()
                .filter(|s| group.measures(s.recipient))
                .cloned();
            let layout = (group, members, &links, options);
            let engine = Arc::clone(&preview.engine);
            let fits = self.fits.clone();
            let levels = self.levels.clone();
            let metrics = if let Some(distances) = distances {
                let key = content_hash(&layout, "fleet")?.into();
                preview
                    .scheduler
                    .evaluate_ranges(
                        key,
                        distances,
                        sweep,
                        move |token| {
                            ranges::Formation::prepare(
                                &engine, &fits, &levels, links, group, options, token,
                            )
                        },
                        cancel,
                    )
                    .await?
            } else {
                let key = content_hash(&(layout, &sweep), "fleet")?.into();
                let measurements = Measurements {
                    group,
                    options,
                    sweep,
                };
                preview
                    .scheduler
                    .evaluate_fleet(
                        key,
                        move |token| calculate(&engine, fits, levels, links, measurements, token),
                        cancel,
                    )
                    .await?
            };
            if metrics.len() == count {
                return Ok(metrics);
            }
            let indices = (0..count).filter(|&i| group.measures(i));
            for (index, row) in indices.zip(metrics.iter()) {
                result[index] = Some(row.clone());
            }
        }
        Ok(Arc::new(
            result
                .into_iter()
                .map(|row| row.expect("measured fleet member"))
                .collect(),
        ))
    }
}
