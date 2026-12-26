//! Estimate retained result sizes before competing for the scheduler lock.
//! Keep the matches exhaustive so new result families get a retention policy.

use super::{ComparisonMetrics as Metrics, Key, Product, graphs::Prepared};

// Count allocated vector capacity, including spare space, without encoding a
// second copy of the result.
fn bytes<T>(rows: &Vec<T>) -> usize {
    rows.capacity() * size_of::<T>()
}

fn optional<T>(rows: &Option<Vec<T>>) -> usize {
    rows.as_ref().map_or(0, bytes)
}

impl crate::Damage<Vec<f64>> {
    fn heap_bytes(&self) -> usize {
        let Self {
            em,
            thermal,
            kinetic,
            explosive,
            pure,
            total,
        } = self;
        bytes(em) + bytes(thermal) + bytes(kinetic) + bytes(explosive) + bytes(pure) + bytes(total)
    }
}

impl Product {
    pub(super) fn retained_bytes(&self) -> usize {
        // Allow for the index, list links and Arc alongside the key. The
        // native systems behind Prepared are opaque and limited by count.
        let data = match self {
            Self::Fit(v) => size_of_val(v.as_ref()) + v.heap_bytes(),
            Self::Fleet(v) => {
                size_of_val(v.as_ref())
                    + bytes(v)
                    + v.iter()
                        .filter_map(|m| m.by_range.as_ref())
                        .map(|v| v.retained_bytes())
                        .sum::<usize>()
            }
            Self::Formation(v) => size_of_val(v.as_ref()) + v.heap_bytes(),
            Self::Bombing(v) => size_of_val(v.as_ref()),
            Self::Profiles(v) => size_of_val(v.as_ref()),
            Self::Report(v) => size_of_val(v.as_ref()) + v.heap_bytes(),
            Self::RemoteGraph(v) => size_of_val(v.as_ref()) + bytes(&v.points),
            Self::RemoteTimeGraph(v) => {
                size_of_val(v.as_ref()) + bytes(&v.markers) + optional(&v.plot)
            }
            Self::Prepared(v) => size_of_val(v.as_ref()) + v.heap_bytes(),
        };
        size_of::<Key>() + size_of::<Self>() + 64 + data
    }
}

impl Prepared {
    fn heap_bytes(&self) -> usize {
        match self {
            Self::Simulated(v) => bytes(&v.events),
            Self::Missile(v) => v.heap_bytes(),
            Self::Target(v) => v.heap_bytes(),
            Self::Remote(v) => size_of_val(v.as_ref()),
            Self::Fighters(v) => size_of_val(v.as_ref()),
            Self::Passive(v) => size_of_val(v.as_ref()),
            Self::Burst(_) | Self::Ewar(_) | Self::Navigation(_) => 0,
        }
    }
}

impl crate::Evaluation {
    fn heap_bytes(&self) -> usize {
        // Estimate tree node overhead. The optional readouts and variable
        // length fields are charged by their allocation sizes.
        (self.resources.len() + self.missing_skills.len()) * 48
            + self.shield_recharge.as_deref().map_or(0, size_of_val)
            + self.armor_resonance.as_deref().map_or(0, size_of_val)
            + self.subsystem_attributes.as_deref().map_or(0, size_of_val)
            + self.tactical_mode.as_deref().map_or(0, size_of_val)
            + self.travel.as_deref().map_or(0, size_of_val)
            + bytes(&self.modules)
            + bytes(&self.fitting_issues)
            + self
                .fitting_issues
                .iter()
                .map(String::capacity)
                .sum::<usize>()
            + bytes(&self.warp_scramblers)
            + self
                .propulsion
                .as_deref()
                .map_or(0, |p| size_of_val(p) + bytes(&p.modules))
            + bytes(&self.fighter_squadrons)
            + self
                .fighter_squadrons
                .iter()
                .map(|s| bytes(&s.active_effect_ids) + bytes(&s.effective_active_effect_ids))
                .sum::<usize>()
    }
}

fn boosters<T>(fit: &crate::FittedBoosterEvaluation<T>) -> usize {
    bytes(&fit.fitted_boosters)
        + fit
            .fitted_boosters
            .iter()
            .map(|b| bytes(&b.side_effects))
            .sum::<usize>()
}

impl Metrics {
    fn heap_bytes(&self) -> usize {
        use crate::refine_bay_survival::BaySurvivalRow;
        match self {
            Self::Fitting(fit) => fit.heap_bytes(),
            Self::BaySurvival(v) => {
                bytes(&v.bay_survival)
                    + v.bay_survival
                        .iter()
                        .map(|row| match row {
                            BaySurvivalRow::Drone { .. } => 0,
                            BaySurvivalRow::Fighter {
                                active_effect_ids,
                                effective_active_effect_ids,
                                ..
                            } => bytes(active_effect_ids) + bytes(effective_active_effect_ids),
                        })
                        .sum::<usize>()
            }
            Self::FittedAmmunition(v) => v.high_slots.heap_bytes(),
            Self::FittedBoosterEffects(v) => size_of_val(v.as_ref()) + boosters(v),
            Self::FittedBoosterTurret(v) => boosters(v),
            Self::BoosterEffects(v) => size_of_val(v.as_ref()),
            Self::C5Pulsar(v) => size_of_val(v.as_ref()),
            Self::Bombing(v) => size_of_val(v.as_ref()),
            Self::Profiles(v) => {
                size_of_val(v.as_ref())
                    + v.by_resistance.as_deref().map_or(0, |sweep| {
                        size_of_val(sweep) + sweep.dps.heap_bytes() + sweep.volley_hp.heap_bytes()
                    })
            }
            Self::IncomingEcm(v) => {
                bytes(&v.projected_fighters)
                    + v.projected_fighters
                        .iter()
                        .map(|f| bytes(&f.stack.active_effect_ids) + bytes(&f.projected_effect_ids))
                        .sum::<usize>()
            }
            Self::RackHeat(v) => bytes(&v.modules),
            Self::OwnedIncomingRepair {
                projected_modules,
                effective_cycles,
                ..
            } => bytes(projected_modules) + bytes(effective_cycles),
            Self::OwnedIncomingTargeting {
                projected_modules, ..
            } => bytes(projected_modules),
            Self::Mining(_)
            | Self::Activation(_)
            | Self::StructureTargeting(_)
            | Self::StructureService(_)
            | Self::OutgoingRepairs(_)
            | Self::BoosterTurret(_)
            | Self::IncomingTargeting(_) => 0,
            Self::Capacitor(v) => optional(&v.events),
            Self::Graph(v) => bytes(&v.points) + optional(&v.markers) + optional(&v.plot),
            Self::LockGraph(v) => bytes(&v.points),
            Self::EcmBurstGraph(v) => bytes(&v.points),
            Self::MobilityGraph(v) => bytes(&v.points),
            Self::EwarGraph(v) => bytes(&v.points),
            Self::MissileGraph(v) => {
                bytes(&v.points)
                    + bytes(&v.by_resistance)
                    + v.by_resistance.iter().map(bytes).sum::<usize>()
            }
            Self::TargetDamageGraph(v) => bytes(&v.points),
            Self::SpoolTimeGraph(v) => bytes(&v.points),
            Self::FighterRangeGraph(v) => bytes(&v.points) + optional(&v.plot_points),
            Self::MissileTargetGraph(v) => {
                bytes(&v.markers)
                    + optional(&v.plot)
                    + bytes(&v.by_resistance)
                    + v.by_resistance
                        .iter()
                        .map(|curve| bytes(&curve.markers) + optional(&curve.plot))
                        .sum::<usize>()
            }
            Self::MissileTimeGraph(v) => bytes(&v.markers) + optional(&v.plot),
            Self::WarpGraph(v) => bytes(&v.markers) + optional(&v.plot),
            Self::ApplicationProfile(v) => {
                v.ammo.capacity()
                    + bytes(&v.markers)
                    + optional(&v.segment)
                    + optional(&v.marker_ammunition)
                    + v.marker_ammunition
                        .iter()
                        .flatten()
                        .map(String::capacity)
                        .sum::<usize>()
                    + optional(&v.transitions)
                    + v.transitions
                        .iter()
                        .flatten()
                        .map(|t| t.ammo.capacity())
                        .sum::<usize>()
                    + optional(&v.segments)
                    + v.segments
                        .iter()
                        .flatten()
                        .map(|s| s.ammo.capacity() + bytes(&s.points))
                        .sum::<usize>()
            }
        }
    }
}
