use refine_core::{SecZone, SecZoneCorruption, SolOwned, Src};
use schemars::JsonSchema;
use serde::Serialize;

use crate::{
    EvaluationError, Fit, ModuleState, Scenario, SystemSecurity, TypeId, refine_data::item_id,
    refine_evaluation::engine_error,
};

pub(crate) const ASTRAHUS: TypeId = 35832;
pub(crate) const TARGETING_RIG: TypeId = 37234;
pub(crate) const CATALOG_TYPES: &[TypeId] = &[ASTRAHUS, TARGETING_RIG];

fn unsupported_fit(field: impl Into<String>) -> EvaluationError {
    EvaluationError::new(
        "unsupported_structure_targeting_fit",
        field,
        "Use an Astrahus (35832) with only one online Standup M-Set Enhanced Targeting System I (37234) in rig slot zero.",
    )
}

fn check_fit(fit: &Fit) -> Result<(), EvaluationError> {
    if fit.ship_type_id != ASTRAHUS {
        return Err(unsupported_fit("fit.ship_type_id"));
    }
    if let Some(field) = fit.unsupported_equipment(false) {
        return Err(unsupported_fit(format!("fit.{field}")));
    }
    let [rig] = fit.modules.as_slice() else {
        return Err(unsupported_fit("fit.modules"));
    };
    if let Some(field) = [
        ("type_id", rig.type_id != TARGETING_RIG),
        ("slot_index", rig.slot_index.is_some_and(|index| index != 0)),
        (
            "state",
            rig.state.is_some_and(|state| state != ModuleState::Online),
        ),
        ("charge_type_id", rig.charge_type_id.is_some()),
        ("mutation", rig.mutation.is_some()),
        ("range_m", rig.range_m.is_some()),
        ("spool", rig.spool.is_some()),
    ]
    .into_iter()
    .find_map(|(field, invalid)| invalid.then_some(field))
    {
        return Err(unsupported_fit(format!("fit.modules[0].{field}")));
    }
    Ok(())
}

pub(crate) fn normalize(mut fit: Fit) -> Result<Fit, EvaluationError> {
    check_fit(&fit)?;
    fit.modules[0].slot_index = Some(0);
    fit.modules[0].state = Some(ModuleState::Online);
    Ok(fit)
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct TargetingStats {
    /// Fitted maximum targeting range in meters.
    pub target_range_m: f64,
    /// Fitted scan resolution in millimeters.
    pub scan_resolution_mm: f64,
}

pub(crate) fn evaluate(
    source: &Src,
    fit: &Fit,
    scenario: &Scenario,
) -> Result<TargetingStats, EvaluationError> {
    check_fit(fit)?;
    if scenario.pilot.default_skill_level != 5 || !scenario.pilot.skill_levels.is_empty() {
        return Err(EvaluationError::new(
            "unsupported_pilot",
            "pilot",
            "Use All 5 for the qualified Astrahus targeting comparison.",
        ));
    }
    let zone = match scenario.system_security {
        SystemSecurity::Hisec => SecZone::HiSec(SecZoneCorruption::None),
        SystemSecurity::Lowsec => SecZone::LowSec(SecZoneCorruption::None),
        SystemSecurity::Nullsec => SecZone::NullSec,
        SystemSecurity::Wspace => SecZone::WSpace,
    };
    let mut sol = SolOwned::new_with_pyfa_compatibility(source);
    sol.set_sec_zone(zone);
    let mut native = sol.add_fit();
    native.set_ship(item_id(fit.ship_type_id), None, None);
    // Pyfa's pilot targeting skills do not apply to structures.
    native
        .add_rig(
            refine_core::AddMode::Append,
            item_id(fit.modules[0].type_id),
        )
        .map_err(|error| engine_error("fit.modules", error))?;
    let mut stats = native.stats();
    Ok(TargetingStats {
        target_range_m: stats
            .get_stat_lock_range()
            .map_err(|error| engine_error("metrics.target_range_m", error))?
            .into_f64(),
        scan_resolution_mm: stats
            .get_stat_scan_res()
            .map_err(|error| engine_error("metrics.scan_resolution_mm", error))?
            .into_f64(),
    })
}
