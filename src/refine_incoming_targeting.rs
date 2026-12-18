//! Incoming projected modules for the charged capacitor Kestrel.

use refine_core::{AddMode, FitId, ItemCommon, ModuleRack, ModuleState, PValue, SolOwned};
use schemars::JsonSchema;
use serde::Serialize;

use crate::{EvaluationError, Fit, Module, TypeId, refine_data, refine_scenario};

pub(crate) const PAINTER: TypeId = 19806;
pub(crate) const DAMPENER: TypeId = 1969;
pub(crate) const DAMPENERS: [TypeId; 6] = [1968, DAMPENER, 5299, 5301, 5302, 22945];
pub(crate) const PAINTERS: [TypeId; 10] = [
    12709, PAINTER, 19810, 19812, 19814, 21540, 31944, 32414, 84742, 98709,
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
pub(crate) struct ModuleProjection {
    pub(crate) type_id: TypeId,
    pub(crate) charge_type_id: Option<TypeId>,
    pub(crate) state: crate::ModuleState,
    pub(crate) range_m: Option<u32>,
    // The live adapter only captures targeting modules.
    #[cfg_attr(windows, serde(skip))]
    pub(crate) cycles: Option<u32>,
}

impl ModuleProjection {
    pub(crate) fn is_repair(&self) -> bool {
        self.type_id == refine_data::MUTADAPTIVE_ARMOR_REPAIRER
    }
}

pub(crate) type ModuleProjections = [Option<ModuleProjection>; MAX_PROJECTIONS];

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct IncomingTargetingEvaluation {
    pub range_m: u32,
    pub target_range_m: f64,
    pub scan_resolution_mm: f64,
    pub signature_radius_m: f64,
}

pub(crate) fn qualify_projections(
    modules: &[Module],
) -> Result<ModuleProjections, EvaluationError> {
    if modules.len() > MAX_PROJECTIONS {
        return Err(EvaluationError::new(
            "resource_limit",
            "metrics.projected_modules",
            "Supply up to three distinct projected modules.",
        ));
    }
    let mut projections: ModuleProjections = [None; MAX_PROJECTIONS];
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
        let projection = ModuleProjection {
            type_id: module.type_id,
            charge_type_id: module.charge_type_id,
            state: crate::ModuleState::Active,
            range_m: Some(RANGE_M),
            cycles: None,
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

pub(crate) struct IncomingRepair {
    pub(crate) effective_cycles: Vec<u32>,
    pub(crate) remote_incoming_per_s: crate::refine_tank::LayerValues<f64>,
    pub(crate) effective_armor_repair_hp_per_s: f64,
}

pub(crate) fn measure_repair(
    sol: &mut SolOwned,
    recipient: FitId,
    projections: ModuleProjections,
    spool_scale: f64,
) -> Result<IncomingRepair, EvaluationError> {
    use refine_core::{Count, Spool, UnitInterval};

    sol.set_default_spool(Spool::SpoolScale(UnitInterval::from_f64_clamped(
        spool_scale,
    )));
    let mut effective_cycles = Vec::new();
    let ship_id = recipient_ship(sol, recipient)?;
    for (index, projection) in projections.into_iter().flatten().enumerate() {
        let field = format!("projected_modules[{index}]");
        // Direct projection has no Zarmazd hull bonus or source pilot skills.
        let mut source = sol.add_fit();
        let mut module = source
            .add_module(
                ModuleRack::High,
                AddMode::Append,
                refine_data::item_id(projection.type_id),
                ModuleState::Active,
            )
            .map_err(|cause| error(&field, cause))?;
        if let Some(cycles) = projection.cycles {
            module.set_spool_override(Some(Spool::Cycles(Count::from_u32(cycles))));
        }
        let info = module
            .get_spool_info_effective()
            .and_then(crate::refine_scenario::single_spool_effect)
            .ok_or_else(|| error(&field, "The projected repairer has no spool data."))?;
        effective_cycles.push(info.current.into_u32());
        if projection.state == crate::ModuleState::Active {
            module
                .add_proj(&ship_id)
                .map_err(|cause| error(&field, cause))?
                .set_range(projection.distance());
        }
    }
    let mut target = sol
        .get_fit(&recipient)
        .map_err(|cause| error("repair", cause))?;
    let mut stats = target.stats();
    let threshold = UnitInterval::from_f64_clamped(0.25);
    let incoming = stats
        .get_stat_rps_pyfa(Default::default(), threshold)
        .map_err(|cause| error("remote_incoming_per_s", cause))?;
    // The standard ERPS getter runs native repair timing. Reuse the Pyfa
    // incoming rate above and Refine's fitted Uniform armor multiplier.
    let armor = stats
        .get_stat_ehp(Some(crate::refine_tank::damage_profile([25.0; 4])?))
        .map_err(|cause| error("effective_armor_repair_hp_per_s", cause))?
        .armor
        .ok_or_else(|| {
            error(
                "effective_armor_repair_hp_per_s",
                "The Kestrel has no armor layer.",
            )
        })?;
    Ok(IncomingRepair {
        effective_cycles,
        remote_incoming_per_s: crate::refine_tank::LayerValues {
            shield: incoming.shield.remote_penalized.into_f64(),
            armor: incoming.armor.remote_penalized.into_f64(),
            hull: incoming.hull.remote_penalized.into_f64(),
        },
        effective_armor_repair_hp_per_s: (incoming.armor.remote_penalized * armor.mult).into_f64(),
    })
}

fn recipient_ship(
    sol: &mut SolOwned,
    recipient: FitId,
) -> Result<refine_core::ItemId, EvaluationError> {
    let mut target = sol
        .get_fit(&recipient)
        .map_err(|cause| error("revision", cause))?;
    target
        .get_ship()
        .map(|ship| ship.get_item_id())
        .ok_or_else(|| error("revision", "Refine did not fit the Kestrel"))
}

impl ModuleProjection {
    fn distance(self) -> PValue {
        // An unset stock distance evaluates at zero meters.
        PValue::from_f64_checked(f64::from(self.range_m.unwrap_or(0)))
            .expect("qualified projection range")
    }
}

pub(crate) fn measure(
    sol: &mut SolOwned,
    recipient: FitId,
    projections: ModuleProjections,
) -> Result<IncomingTargetingEvaluation, EvaluationError> {
    apply_projections(sol, recipient, projections)?;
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

pub(crate) fn apply_projections(
    sol: &mut SolOwned,
    recipient: FitId,
    projections: ModuleProjections,
) -> Result<(), EvaluationError> {
    let ship_id = recipient_ship(sol, recipient)?;
    for (index, projection) in projections.into_iter().flatten().enumerate() {
        if projection.state == crate::ModuleState::Offline {
            continue;
        }
        let field = format!("projected_modules[{index}]");
        let mut source = sol.add_fit();
        source.set_ship(refine_data::item_id(refine_data::KESTREL), None, None);
        let mut module = source
            .add_module(
                ModuleRack::Mid,
                AddMode::Append,
                refine_data::item_id(projection.type_id),
                ModuleState::Active,
            )
            .map_err(|cause| error(&field, cause))?;
        if let Some(charge) = projection.charge_type_id {
            module.set_charge_type_id(refine_data::item_id(charge));
        }
        module
            .add_proj(&ship_id)
            .map_err(|cause| error(&field, cause))?
            .set_range(projection.distance());
    }
    Ok(())
}

fn error(field: &str, cause: impl std::fmt::Display) -> EvaluationError {
    EvaluationError::new(
        "refine_engine_error",
        format!("metrics.{field}"),
        cause.to_string(),
    )
}
