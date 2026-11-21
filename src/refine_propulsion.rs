use refine_core::{Fit as RefineFit, ItemCommon, Lender, ModRack};

use crate::{EvaluationError, Fit, ModuleState, PropulsionMetrics, PropulsionModule, TypeId};

const AFTERBURNER: TypeId = 439;
pub(crate) const IMPROVED_CLOAK: TypeId = 11577;
// Kestrel and afterburner requirements are already part of the compact skill set.
pub(crate) const SKILLS: [TypeId; 3] = [3449, 3452, 11579];

pub(crate) fn supports(fit: &Fit) -> bool {
    if fit.ship_type_id != crate::refine_data::KESTREL
        || fit.modules.len() != 2
        || fit.unsupported_equipment(false).is_some()
    {
        return false;
    }
    let mut afterburner = false;
    let mut cloak = false;
    for module in &fit.modules {
        if module.slot_index.unwrap_or(0) != 0
            || module.charge_type_id.is_some()
            || module.mutation.is_some()
            || module.range_m.is_some()
            || module.spool.is_some()
        {
            return false;
        }
        match (module.type_id, module.state) {
            (AFTERBURNER, None | Some(ModuleState::Active)) => afterburner = true,
            (IMPROVED_CLOAK, Some(ModuleState::Online)) => cloak = true,
            _ => return false,
        }
    }
    afterburner && cloak
}

pub(crate) fn measure(fit: &mut RefineFit<'_>) -> Result<PropulsionMetrics, EvaluationError> {
    let error =
        |detail: &str| EvaluationError::new("refine_engine_error", "metrics.propulsion", detail);
    let max_speed_m_per_s = fit
        .stats()
        .get_stat_speed()
        .map_err(|failure| error(&failure.to_string()))?
        .into_f64();
    let mut modules = fit.iter_modules(ModRack::Mid);
    let mut afterburner = modules
        .next()
        .ok_or_else(|| error("The fitted afterburner is absent."))?;
    let cycle_ms = afterburner
        .get_attr(&crate::refine_data::aid(73))
        .map_err(|failure| error(&failure.to_string()))?
        .modified
        .into_f64();
    Ok(PropulsionMetrics {
        max_speed_m_per_s,
        modules: vec![PropulsionModule {
            type_id: AFTERBURNER,
            slot_index: afterburner.get_pos().into_usize() as u32,
            cycle_ms,
        }],
    })
}
