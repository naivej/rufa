use std::collections::BTreeMap;

use refine_core::{
    AttrId, EveAttrId, Fit, ItemCommon,
    stats::{StatCtlAffectors, StatResource, StatSlot},
};

use crate::{EvaluationError, Resource};

pub(crate) fn is_over_capacity([used, available]: [f64; 2]) -> bool {
    used > available + 1e-8
}

/// Refine supplies modified hold capacity. The caller measures the loose stacks.
pub(crate) fn cargo_capacity(fit: &mut Fit<'_>) -> Result<f64, EvaluationError> {
    Ok(fit
        .get_ship()
        .ok_or_else(|| {
            EvaluationError::new(
                "refine_engine_error",
                "resources.cargo_m3",
                "Refine supplied no ship.",
            )
        })?
        .get_attr(&AttrId::Eve(EveAttrId::from_i32(38)))
        .map_err(|error| {
            EvaluationError::new(
                "refine_engine_error",
                "resources.cargo_m3",
                error.to_string(),
            )
        })?
        .modified
        .into_f64())
}

/// Add the extra resource fields used by the native Kestrel comparison.
pub(crate) fn add_local_resources(
    fit: &mut Fit<'_>,
    resources: &mut BTreeMap<Resource, [f64; 2]>,
    cargo_used: f64,
) -> Result<(), EvaluationError> {
    let cargo_capacity = cargo_capacity(fit)?;
    let mut stats = fit.stats();
    resources.extend([
        (
            Resource::Calibration,
            resource(stats.get_stat_calibration()),
        ),
        (
            Resource::DroneBayM3,
            resource(stats.get_stat_drone_bay_volume()),
        ),
        (
            Resource::DroneBandwidthMbitPerS,
            resource(stats.get_stat_drone_bandwidth(StatCtlAffectors::Unmodified)),
        ),
        (
            Resource::DronesActive,
            slots(stats.get_stat_launched_drones()),
        ),
        (
            Resource::FighterTubes,
            slots(stats.get_stat_launched_fighters()),
        ),
        (Resource::CargoM3, [cargo_used, cargo_capacity]),
        (
            Resource::SubsystemSlots,
            slots(stats.get_stat_subsystem_slots()),
        ),
        (
            Resource::FLightSlots,
            slots(stats.get_stat_launched_light_fighters()),
        ),
        (
            Resource::FSupportSlots,
            slots(stats.get_stat_launched_support_fighters()),
        ),
        (
            Resource::FHeavySlots,
            slots(stats.get_stat_launched_heavy_fighters()),
        ),
    ]);
    // Pyfa counts every carried fighter, including those loaded into tubes.
    let fighter_bay = stats.get_stat_fighter_bay_volume();
    resources.insert(
        Resource::FighterBayM3,
        [
            fighter_bay.used_all.into_f64(),
            fighter_bay.output.map_or(0.0, |value| value.into_f64()),
        ],
    );
    Ok(())
}

fn resource(stat: StatResource) -> [f64; 2] {
    // Pyfa reports zero available when the hull has no corresponding capacity.
    [
        stat.used.into_f64(),
        stat.output.map_or(0.0, |value| value.into_f64()),
    ]
}

fn slots(stat: StatSlot) -> [f64; 2] {
    [
        f64::from(stat.used.into_u32()),
        stat.total.map_or(0.0, |value| f64::from(value.into_u32())),
    ]
}
