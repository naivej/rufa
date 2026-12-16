//! Incoming projected targeting effects for the charged capacitor Kestrel.

use refine_core::{AddMode, FitId, ItemCommon, ModRack, ModuleState, PValue, SolOwned};
use schemars::JsonSchema;
use serde::Serialize;

use crate::{EvaluationError, Fit, Module, TypeId, refine_data, refine_scenario};

pub(crate) const PAINTER: TypeId = 19806;
pub(crate) const DAMPENER: TypeId = 1969;
pub(crate) const DAMPENERS: [TypeId; 6] = [1968, DAMPENER, 5299, 5301, 5302, 22945];
pub(crate) const PAINTERS: [TypeId; 9] = [
    12709, PAINTER, 19810, 19812, 19814, 21540, 31944, 32414, 84742,
];

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Family {
    Dampener,
    Painter,
}

impl Family {
    pub(crate) fn of(id: TypeId) -> Option<Self> {
        if DAMPENERS.contains(&id) {
            Some(Self::Dampener)
        } else if PAINTERS.contains(&id) {
            Some(Self::Painter)
        } else {
            None
        }
    }
}

pub(crate) const RANGE_SCRIPT: TypeId = 29015;
pub(crate) const SCAN_RESOLUTION_SCRIPT: TypeId = 29013;
pub(crate) const RANGE_M: u32 = 10_000;
pub(crate) const MAX_PROJECTIONS: usize = 3;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[cfg_attr(windows, derive(serde::Deserialize, Serialize))]
#[cfg_attr(windows, serde(deny_unknown_fields))]
pub(crate) struct TargetingProjection {
    pub(crate) type_id: TypeId,
    pub(crate) charge_type_id: Option<TypeId>,
    pub(crate) state: crate::ModuleState,
    pub(crate) range_m: Option<u32>,
}

pub(crate) type TargetingProjections = [Option<TargetingProjection>; MAX_PROJECTIONS];

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct IncomingTargetingEvaluation {
    pub range_m: u32,
    pub target_range_m: f64,
    pub scan_resolution_mm: f64,
    pub signature_radius_m: f64,
}

pub(crate) fn qualify_projections(
    modules: &[Module],
) -> Result<TargetingProjections, EvaluationError> {
    if modules.len() > MAX_PROJECTIONS {
        return Err(EvaluationError::new(
            "resource_limit",
            "metrics.projected_modules",
            "Supply up to three distinct projected modules.",
        ));
    }
    let mut projections: TargetingProjections = [None; MAX_PROJECTIONS];
    for (index, module) in modules.iter().enumerate() {
        let unsupported = |field, detail| {
            EvaluationError::new(
                "unsupported_targeting_projection",
                format!("metrics.projected_modules[{index}].{field}"),
                detail,
            )
        };
        match (Family::of(module.type_id), module.charge_type_id) {
            (Some(Family::Dampener), Some(RANGE_SCRIPT | SCAN_RESOLUTION_SCRIPT))
            | (Some(Family::Painter), None) => (),
            (Some(Family::Dampener), _) => {
                return Err(unsupported(
                    "charge_type_id",
                    "Use a Targeting Range or Scan Resolution Dampening Script.",
                ));
            }
            (Some(Family::Painter), _) => {
                return Err(unsupported(
                    "charge_type_id",
                    "Omit charge_type_id for the target painter.",
                ));
            }
            _ => {
                return Err(unsupported(
                    "type_id",
                    "Use a Remote Sensor Dampener or Target Painter variation.",
                ));
            }
        }
        let projection = TargetingProjection {
            type_id: module.type_id,
            charge_type_id: module.charge_type_id,
            state: crate::ModuleState::Active,
            range_m: Some(RANGE_M),
        };
        if projections[..index]
            .iter()
            .flatten()
            .any(|prior| prior.charge_type_id == projection.charge_type_id)
        {
            return Err(unsupported(
                "type_id",
                "Use each dampening script and one target painter at most once.",
            ));
        }
        if let Some((field, detail)) = [
            (
                module.range_m != Some(f64::from(RANGE_M)),
                "range_m",
                "Set range_m to 10000.",
            ),
            (
                !matches!(module.state, None | Some(crate::ModuleState::Active)),
                "state",
                "Set the projected module to active.",
            ),
            (
                module.slot_index.is_some(),
                "slot_index",
                "Omit slot_index for projected modules.",
            ),
            (
                module.spool.is_some(),
                "spool",
                "Omit spool for projected modules.",
            ),
            (
                module.mutation.is_some(),
                "mutation",
                "Omit mutation for projected modules.",
            ),
        ]
        .into_iter()
        .find_map(|(invalid, field, detail)| invalid.then_some((field, detail)))
        {
            return Err(unsupported(field, detail));
        }
        projections[index] = Some(projection);
    }
    Ok(projections)
}

pub(crate) fn check_kestrel(fit: &Fit) -> Result<(), EvaluationError> {
    let scope = |field: &str| {
        EvaluationError::new(
            "unsupported_incoming_targeting_fit",
            field,
            "Use the charged capacitor example Kestrel from describe_environment.",
        )
    };
    if fit.ship_type_id != refine_data::KESTREL {
        return Err(scope("fit.ship_type_id"));
    }
    if let Some(field) = fit.unsupported_equipment(false) {
        return Err(scope(&format!("fit.{field}")));
    }
    if !refine_scenario::check_kestrel_module_layout(fit, false)
        .map_err(|error| scope(&error.field))?
    {
        return Err(scope("fit.modules"));
    }
    Ok(())
}

pub(crate) fn measure(
    sol: &mut SolOwned,
    recipient: FitId,
    projections: TargetingProjections,
) -> Result<IncomingTargetingEvaluation, EvaluationError> {
    let mut target = sol
        .get_fit(&recipient)
        .map_err(|cause| error("target_range_m", cause))?;
    let ship_id = target
        .get_ship()
        .ok_or_else(|| error("target_range_m", "Refine did not fit the Kestrel"))?
        .get_item_id();
    for (index, projection) in projections.into_iter().flatten().enumerate() {
        if projection.state == crate::ModuleState::Offline {
            continue;
        }
        let field = format!("projected_modules[{index}]");
        let mut source = sol.add_fit();
        source.set_ship(refine_data::item_id(refine_data::KESTREL), None, None);
        let mut module = source
            .add_module(
                ModRack::Mid,
                AddMode::Append,
                refine_data::item_id(projection.type_id),
                ModuleState::Active,
            )
            .map_err(|cause| error(&field, cause))?;
        if let Some(charge) = projection.charge_type_id {
            module.set_charge_type_id(refine_data::item_id(charge));
        }
        // An unset stock distance evaluates at zero meters.
        let range = PValue::from_f64_checked(f64::from(projection.range_m.unwrap_or(0)))
            .expect("qualified projection range");
        module
            .add_proj(&ship_id)
            .map_err(|cause| error(&field, cause))?
            .set_range(range);
    }
    let mut target = sol
        .get_fit(&recipient)
        .map_err(|cause| error("target_range_m", cause))?;
    let mut stats = target.stats();
    Ok(IncomingTargetingEvaluation {
        range_m: RANGE_M,
        target_range_m: stats
            .get_stat_lock_range()
            .map_err(|cause| error("target_range_m", cause))?
            .into_f64(),
        scan_resolution_mm: stats
            .get_stat_scan_res()
            .map_err(|cause| error("scan_resolution_mm", cause))?
            .into_f64(),
        signature_radius_m: stats
            .get_stat_sig_radius()
            .map_err(|cause| error("signature_radius_m", cause))?
            .into_f64(),
    })
}

fn error(field: &str, cause: impl std::fmt::Display) -> EvaluationError {
    EvaluationError::new(
        "refine_engine_error",
        format!("metrics.{field}"),
        cause.to_string(),
    )
}
