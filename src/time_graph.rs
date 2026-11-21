//! Sample missile and repair activation schedules at Pyfa graph markers and plot jumps.
use crate::{preview::RemoteRepairTimeSeries, refine_missile_graph::MissileTimeSeries};
use refine_core::pyfa_graph::{MissileMagazine, RemoteRepairSchedule};

#[derive(Clone, Debug)]
pub struct TimeGraph {
    pub markers: Vec<(f64, f64)>,
    pub plot: Option<Vec<(f64, f64)>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimeGraphError {
    InvalidInput,
    PointLimit,
    Cancelled,
}

/// Plot an immediate shield repair with optional periodic magazine reloads.
pub fn remote_repair_schedule_graph(
    schedule: Option<RemoteRepairSchedule>,
    application: f64,
    series: RemoteRepairTimeSeries,
    times: &[f64],
    plot_range: Option<[f64; 2]>,
    is_cancelled: &dyn Fn() -> bool,
) -> Result<TimeGraph, TimeGraphError> {
    use TimeGraphError as Error;
    const MAX_TIME: f64 = 2500.0;
    const MAX_EVENTS: usize = 1024;
    if is_cancelled() {
        return Err(Error::Cancelled);
    }
    if !application.is_finite()
        || !(0.0..=1.0).contains(&application)
        || times.len() > 201
        || times
            .iter()
            .any(|t| !t.is_finite() || !(0.0..=MAX_TIME).contains(t))
        || times.windows(2).any(|pair| pair[0] >= pair[1])
        || plot_range.is_some_and(|[a, b]| {
            !a.is_finite() || !b.is_finite() || a < 0.0 || a > b || b > MAX_TIME
        })
    {
        return Err(Error::InvalidInput);
    }
    let horizon = times
        .last()
        .copied()
        .unwrap_or(0.0)
        .max(plot_range.map(|range| range[1]).unwrap_or(0.0));
    let mut events = Vec::new();
    let mut plot_event_limit = None;
    if let Some(RemoteRepairSchedule { cycle, reload }) = schedule {
        if !cycle.duration_s.is_finite()
            || cycle.duration_s <= 0.0
            || !cycle.amount_hp.is_finite()
            || cycle.amount_hp <= 0.0
        {
            return Err(Error::InvalidInput);
        }
        if reload.is_some_and(|reload| {
            reload.magazine_cycles == 0
                || !reload.duration_s.is_finite()
                || reload.duration_s <= 0.0
        }) {
            return Err(Error::InvalidInput);
        }
        if matches!(series, RemoteRepairTimeSeries::Rps) {
            let rate = (cycle.amount_hp / cycle.duration_s) * application;
            if !rate.is_finite() {
                return Err(Error::InvalidInput);
            }
            events.push((0.0, rate));
            if let Some(reload) = reload {
                plot_event_limit = plot_range.map(|_| 1);
                let mut start = 0.0;
                let last_cycle_offset = f64::from(reload.magazine_cycles - 1) * cycle.duration_s;
                let magazine_duration = f64::from(reload.magazine_cycles) * cycle.duration_s;
                // The time cache includes one activation after the horizon. A gap
                // becomes visible when that or an earlier activation follows a reload.
                while start + last_cycle_offset <= horizon {
                    if is_cancelled() {
                        return Err(Error::Cancelled);
                    }
                    if events.len() + 2 > MAX_EVENTS {
                        return Err(Error::PointLimit);
                    }
                    let reload_start = start + magazine_duration;
                    let next_start = reload_start + reload.duration_s;
                    if !next_start.is_finite()
                        || reload_start <= start
                        || next_start <= reload_start
                    {
                        return Err(Error::InvalidInput);
                    }
                    events.extend([(reload_start, 0.0), (next_start, rate)]);
                    if plot_range.is_some_and(|[_, end]| start + last_cycle_offset <= end) {
                        plot_event_limit = Some(events.len());
                    }
                    start = next_start;
                }
            }
        } else {
            let mut time = 0.0;
            let mut cumulative = 0.0;
            let mut cycles_since_reload = 0;
            loop {
                if is_cancelled() {
                    return Err(Error::Cancelled);
                }
                if events.len() >= MAX_EVENTS {
                    return Err(Error::PointLimit);
                }
                cumulative += cycle.amount_hp;
                if !cumulative.is_finite() {
                    return Err(Error::InvalidInput);
                }
                events.push((time, cumulative * application));
                if time > horizon {
                    break;
                }
                let mut next = time + cycle.duration_s;
                if let Some(reload) = reload {
                    cycles_since_reload += 1;
                    if cycles_since_reload == reload.magazine_cycles {
                        next += reload.duration_s;
                        cycles_since_reload = 0;
                    }
                }
                if !next.is_finite() || next <= time {
                    return Err(Error::InvalidInput);
                }
                time = next;
            }
        }
    }
    sample_step_events(&events, times, plot_range, plot_event_limit, is_cancelled)
}

/// Apply a single fully charged magazine schedule shared by identical launchers.
/// Time in the Pyfa graph tracks activation rather than missile travel.
pub fn missile_damage_time_graph(
    magazine: MissileMagazine,
    applied_volley_hp: f64,
    series: MissileTimeSeries,
    times: &[f64],
    plot_range: Option<[f64; 2]>,
    is_cancelled: &dyn Fn() -> bool,
) -> Result<TimeGraph, TimeGraphError> {
    use TimeGraphError as Error;
    const MAX_CYCLES: usize = 1024;
    let MissileMagazine {
        cycle_s,
        cycles,
        reload_s,
    } = magazine;
    if !cycle_s.is_finite()
        || cycle_s <= 0.0
        || !reload_s.is_finite()
        || reload_s <= 0.0
        || cycles == 0
        || !applied_volley_hp.is_finite()
        || applied_volley_hp < 0.0
        || times.len() > 201
        || times.iter().any(|t| !(0.0..=2500.0).contains(t))
        || times.windows(2).any(|pair| pair[0] >= pair[1])
        || plot_range
            .is_some_and(|[a, b]| !(0.0..=2500.0).contains(&a) || !(a..=2500.0).contains(&b))
    {
        return Err(Error::InvalidInput);
    }
    let plot_end = plot_range.map(|[_, end]| end);
    let horizon = times
        .last()
        .copied()
        .unwrap_or_default()
        .max(plot_end.unwrap_or_default());
    let unit = match series {
        MissileTimeSeries::Dps => applied_volley_hp / cycle_s,
        MissileTimeSeries::Volley | MissileTimeSeries::Damage => applied_volley_hp,
    };
    if !unit.is_finite() {
        return Err(Error::InvalidInput);
    }
    let cumulative = matches!(series, MissileTimeSeries::Damage);
    let mut time = 0.0;
    let mut total = 0.0;
    let mut events = if cumulative {
        Vec::new()
    } else {
        vec![(0.0, unit)]
    };
    let mut plot_event_limit = if cumulative {
        None
    } else {
        plot_end.map(|_| 1)
    };
    for index in 1..=MAX_CYCLES {
        if is_cancelled() {
            return Err(Error::Cancelled);
        }
        if cumulative {
            total += unit;
            if !total.is_finite() {
                return Err(Error::InvalidInput);
            }
            events.push((time, total));
        }
        if time > horizon {
            return sample_step_events(&events, times, plot_range, plot_event_limit, is_cancelled);
        }
        let end = time + cycle_s;
        let reloading = (index as u32).is_multiple_of(cycles);
        let next = if reloading {
            time + (cycle_s + reload_s)
        } else {
            end
        };
        if !next.is_finite() || next <= time {
            return Err(Error::InvalidInput);
        }
        if reloading && !cumulative {
            events.extend([(end, 0.0), (next, unit)]);
            if plot_end.is_some_and(|through| time <= through) {
                plot_event_limit = Some(events.len());
            }
        }
        time = next;
    }
    Err(Error::PointLimit)
}

fn sample_step_events(
    events: &[(f64, f64)],
    times: &[f64],
    plot_range: Option<[f64; 2]>,
    plot_event_limit: Option<usize>,
    is_cancelled: &dyn Fn() -> bool,
) -> Result<TimeGraph, TimeGraphError> {
    use TimeGraphError as Error;
    // eos.utils.float.floatUnerr compares seven significant decimal digits.
    let unerr = |value: f64| -> f64 {
        if value == 0.0 || (value.abs() < 1_000_000.0 && value.fract() == 0.0) {
            value
        } else {
            format!("{value:.6e}").parse().expect("finite time")
        }
    };
    let rounded_times: Vec<_> = events.iter().map(|(time, _)| unerr(*time)).collect();
    let mut markers = Vec::with_capacity(times.len());
    for &time in times {
        if is_cancelled() {
            return Err(Error::Cancelled);
        }
        let rounded_time = unerr(time);
        let index = rounded_times.partition_point(|event| *event <= rounded_time);
        markers.push((time, if index == 0 { 0.0 } else { events[index - 1].1 }));
    }
    let plot = if let Some([min_time, max_time]) = plot_range {
        let mut points = Vec::new();
        let mut current_value = None;
        let mut current_time = None;
        for &(time, value) in &events[..plot_event_limit.unwrap_or(events.len())] {
            if is_cancelled() {
                return Err(Error::Cancelled);
            }
            let previous_value = current_value;
            current_value = Some(value);
            current_time = Some(time);
            if time < min_time {
                continue;
            }
            if points.is_empty() {
                let initial = previous_value.unwrap_or(0.0);
                points.push((min_time, initial));
                if time > min_time {
                    points.push((time, initial));
                }
                if previous_value != Some(value) {
                    points.push((time, value));
                }
                // Total repair has one activation beyond the plot end. A rate
                // gap can have two visible boundaries from that activation.
                if time > max_time && plot_event_limit.is_none() {
                    break;
                }
                continue;
            }
            if time >= max_time {
                points.push((max_time, previous_value.unwrap_or(0.0)));
                break;
            }
            if previous_value != Some(value) {
                if let Some(previous) = previous_value {
                    points.push((time, previous));
                }
                points.push((time, value));
            }
        }
        if current_time.is_none() {
            points.push((min_time, 0.0));
        }
        if max_time > current_time.unwrap_or(0.0) {
            points.push((max_time, current_value.unwrap_or(0.0)));
        }
        Some(points)
    } else {
        None
    };
    Ok(TimeGraph { markers, plot })
}

#[cfg(test)]
mod remote_repair_time_tests {
    use std::cell::Cell;

    use super::{
        RemoteRepairSchedule, RemoteRepairTimeSeries, TimeGraphError, remote_repair_schedule_graph,
    };

    use refine_core::pyfa_graph::{RemoteRepairCycle, RemoteRepairReload};

    fn cycle() -> Option<RemoteRepairSchedule> {
        Some(RemoteRepairSchedule {
            cycle: RemoteRepairCycle {
                duration_s: 8.0,
                amount_hp: 680.0,
            },
            reload: None,
        })
    }

    #[test]
    fn cumulative_marker_rounding_and_singleton_plot_follow_pyfa() {
        let graph = remote_repair_schedule_graph(
            cycle(),
            1.0,
            RemoteRepairTimeSeries::Total,
            &[7.9999994, 7.9999995],
            Some([5.0, 5.0]),
            &|| false,
        )
        .unwrap();
        assert_eq!(graph.markers, [(7.9999994, 680.0), (7.9999995, 1360.0)]);
        assert_eq!(
            graph.plot.unwrap(),
            [(5.0, 680.0), (8.0, 680.0), (8.0, 1360.0)]
        );
    }

    #[test]
    fn rps_and_offline_plots_preserve_pyfa_empty_and_post_horizon_shapes() {
        let rps = remote_repair_schedule_graph(
            cycle(),
            1.0,
            RemoteRepairTimeSeries::Rps,
            &[5.0],
            Some([5.0, 10.0]),
            &|| false,
        )
        .unwrap();
        assert_eq!(rps.markers, [(5.0, 85.0)]);
        assert_eq!(rps.plot.unwrap(), [(10.0, 85.0)]);
        let offline = remote_repair_schedule_graph(
            None,
            0.0,
            RemoteRepairTimeSeries::Total,
            &[0.0],
            Some([0.0, 0.0]),
            &|| false,
        )
        .unwrap();
        assert_eq!(offline.markers, [(0.0, 0.0)]);
        assert_eq!(offline.plot.unwrap(), [(0.0, 0.0)]);
    }

    #[test]
    fn tiny_cycles_are_bounded_and_cancellation_stops_generation() {
        let tiny = Some(RemoteRepairSchedule {
            cycle: RemoteRepairCycle {
                duration_s: 1e-10,
                amount_hp: 1.0,
            },
            reload: None,
        });
        assert!(matches!(
            remote_repair_schedule_graph(
                tiny,
                1.0,
                RemoteRepairTimeSeries::Total,
                &[2500.0],
                None,
                &|| false
            ),
            Err(TimeGraphError::PointLimit)
        ));
        let calls = Cell::new(0);
        let result = remote_repair_schedule_graph(
            cycle(),
            1.0,
            RemoteRepairTimeSeries::Total,
            &[],
            None,
            &|| {
                calls.set(calls.get() + 1);
                calls.get() == 3
            },
        );
        assert!(matches!(result, Err(TimeGraphError::Cancelled)));
        assert_eq!(calls.get(), 3);
    }

    #[test]
    fn distant_marker_does_not_extend_the_ancillary_rate_plot_past_its_horizon() {
        let schedule = RemoteRepairSchedule {
            cycle: RemoteRepairCycle {
                duration_s: 8.0,
                amount_hp: 950.0,
            },
            reload: Some(RemoteRepairReload {
                magazine_cycles: 7,
                duration_s: 60.0,
            }),
        };
        let graph = remote_repair_schedule_graph(
            Some(schedule),
            1.0,
            RemoteRepairTimeSeries::Rps,
            &[48.0, 56.0, 64.0, 116.0, 180.0],
            Some([7.999999, 8.000001]),
            &|| false,
        )
        .unwrap();
        assert_eq!(
            graph.markers,
            [
                (48.0, 118.75),
                (56.0, 0.0),
                (64.0, 0.0),
                (116.0, 118.75),
                (180.0, 0.0)
            ]
        );
        assert_eq!(graph.plot.unwrap(), [(8.000001, 118.75)]);
        let before_gap = remote_repair_schedule_graph(
            Some(schedule),
            1.0,
            RemoteRepairTimeSeries::Rps,
            &[2500.0],
            Some([48.1, 50.0]),
            &|| false,
        )
        .unwrap();
        assert_eq!(
            before_gap.plot.unwrap(),
            [(48.1, 118.75), (56.0, 118.75), (56.0, 0.0), (50.0, 0.0)]
        );
    }
}
