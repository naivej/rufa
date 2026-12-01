//! Application Profile for the qualified Kestrel launchers.
mod crossover;

use super::{MissileGraphEvaluator, MissileTarget};
use crate::{
    CatalogError, EvaluationError, Fit, ModuleState, Scenario, Slot, refine_data,
    refine_evaluation::add_module,
};
use refine_core::pyfa_application_profile::{
    ChargeAttributes, ChargePreparation, LoadedModifiers, PreparedCharge,
};
use refine_core::{ItemCommon, SecZone, SecZoneCorruption, SkillLevel, SolOwned};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

use crossover::{CrossoverSegment, CrossoverTransition};
pub(crate) use crossover::{
    prepare_crossover_candidates, sample_crossover, validate_crossover_scope,
};

#[derive(Clone)]
pub(crate) struct Candidate {
    name: String,
    attrs: ChargeAttributes,
}

#[derive(PartialEq)]
struct ApplicationLauncher {
    charge_modifiers: LoadedModifiers,
    cycle_ms: f64,
}

struct PreparedAmmunition {
    name: String,
    priority: u8,
    charge: PreparedCharge,
}

fn optional_charge_attribute(
    q: &mut rusqlite::Statement<'_>,
    id: i64,
    attribute: i64,
) -> rusqlite::Result<Option<f64>> {
    q.query_row(rusqlite::params![id, attribute], |row| row.get(0))
        .optional()
}

fn load_charge_attributes(
    q: &mut rusqlite::Statement<'_>,
    id: i64,
) -> rusqlite::Result<ChargeAttributes> {
    let mut values = [0.0; 11];
    for (value, attribute) in values
        .iter_mut()
        .zip([37, 281, 4, 70, 654, 653, 1353, 114, 118, 117, 116])
    {
        *value = optional_charge_attribute(q, id, attribute)?.unwrap_or_default();
    }
    let [
        velocity,
        flight_time_ms,
        mass,
        agility,
        explosion_radius,
        explosion_velocity,
        damage_reduction_factor,
        em,
        thermal,
        kinetic,
        explosive,
    ] = values;
    Ok(ChargeAttributes {
        velocity,
        flight_time_ms,
        mass,
        agility,
        explosion_radius,
        explosion_velocity,
        damage_reduction_factor,
        damage: [em, thermal, kinetic, explosive],
    })
}

fn prepare_ammunition(
    candidates: &[Candidate],
    loaded: &ApplicationLauncher,
    target: (f64, f64),
    resistances: [f64; 4],
) -> Result<Vec<PreparedAmmunition>, &'static str> {
    if !loaded.cycle_ms.is_finite() || loaded.cycle_ms <= 0.0 {
        return Err("invalid loaded modifiers");
    }
    let preparation =
        ChargePreparation::new(&loaded.charge_modifiers, target.0, target.1, resistances)?;
    candidates
        .iter()
        .map(|candidate| {
            let priority = ["Mjolnir", "Inferno", "Scourge", "Nova"]
                .iter()
                .position(|damage_name| candidate.name.contains(*damage_name))
                .ok_or("unknown candidate damage type")? as u8;
            Ok(PreparedAmmunition {
                name: candidate.name.clone(),
                priority,
                charge: preparation.prepare(&candidate.attrs)?,
            })
        })
        .collect()
}

fn best_ammunition(charges: &[PreparedAmmunition], distance: f64) -> (f64, Option<usize>) {
    let mut maximum = 0.0;
    let mut winner = None;
    let mut priority = u8::MAX;
    for (index, ammo) in charges.iter().enumerate() {
        let value = ammo.charge.applied_volley(distance);
        if value > maximum || (value == maximum && value > 0.0 && ammo.priority < priority) {
            maximum = value;
            winner = Some(index);
            priority = ammo.priority;
        }
    }
    (maximum, winner)
}

#[derive(Debug)]
struct SingleWinnerProfile {
    ammo: String,
    marker_values: Vec<f64>,
    segment: Option<Vec<(f64, f64)>>,
}

fn single_winner_profile(
    candidates: &[Candidate],
    loaded: &ApplicationLauncher,
    request: &ApplicationProfileRequest,
    is_cancelled: &dyn Fn() -> bool,
) -> Result<SingleWinnerProfile, &'static str> {
    if candidates.is_empty() || candidates.len() > 25 {
        return Err("outside qualified Kestrel profile scope");
    }
    let charges = prepare_ammunition(
        candidates,
        loaded,
        (request.target.speed_m_per_s, request.target.signature_m),
        request.target_resistances,
    )?;
    let geometry = charges[0].charge.geometry();
    if charges
        .iter()
        .any(|ammo| ammo.charge.geometry() != geometry)
    {
        return Err("unqualified candidate geometry or crossover");
    }
    let (_, winner) = best_ammunition(&charges, 0.0);
    let ammo = &charges[winner.ok_or("no positive ammunition")?];
    let series = request.series.unwrap_or_default();
    let value = |volley| series.group_value(volley, loaded.cycle_ms);
    let segment = if request.include_plot {
        let mut points = Vec::with_capacity(251);
        for index in 0..251 {
            if is_cancelled() {
                return Err("cancelled");
            }
            let distance = f64::from(index) * 400.0;
            let winner = ammo.charge.applied_volley(distance);
            if charges
                .iter()
                .any(|other| other.charge.applied_volley(distance) > winner + 1e-10)
            {
                return Err("unqualified ammunition crossover");
            }
            // Preserve the public coordinate after the Pyfa plot's km conversion.
            points.push((distance / 1000.0 * 1000.0, value(winner)));
        }
        Some(points)
    } else {
        None
    };
    let mut marker_values = Vec::with_capacity(request.distances_m.len());
    for distance in &request.distances_m {
        if is_cancelled() {
            return Err("cancelled");
        }
        marker_values.push(value(
            ammo.charge.applied_volley(distance / 1000.0 * 1000.0),
        ));
    }
    if segment
        .iter()
        .flatten()
        .any(|(_, value)| !value.is_finite())
        || marker_values.iter().any(|value| !value.is_finite())
    {
        return Err("profile arithmetic overflow");
    }
    Ok(SingleWinnerProfile {
        ammo: ammo.name.clone(),
        marker_values,
        segment,
    })
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ApplicationTier {
    T1,
    Navy,
    All,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ApplicationProfileSeries {
    #[default]
    Dps,
    Volley,
}

impl ApplicationProfileSeries {
    fn group_value(self, single_launcher_volley: f64, cycle_ms: f64) -> f64 {
        match self {
            Self::Dps => single_launcher_volley / (cycle_ms / 1000.0) * 4.0,
            Self::Volley => single_launcher_volley * 4.0,
        }
    }

    fn dps_unit(self) -> Option<&'static str> {
        matches!(self, Self::Dps).then_some("HP/s")
    }

    fn volley_unit(self) -> Option<&'static str> {
        matches!(self, Self::Volley).then_some("HP")
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ApplicationProfileRequest {
    pub tier: ApplicationTier,
    /// Select DPS or applied volley for markers and plot points. Defaults to DPS.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub series: Option<ApplicationProfileSeries>,
    pub target: MissileTarget,
    pub target_resistances: [f64; 4],
    pub distances_m: Vec<f64>,
    #[serde(default)]
    pub include_plot: bool,
}
impl ApplicationProfileRequest {
    pub fn validate(&self) -> Result<(), EvaluationError> {
        if self.distances_m.is_empty() || self.distances_m.len() > 201 {
            return Err(EvaluationError::new(
                "resource_limit",
                "metrics.application_profile.distances_m",
                "Supply 1 through 201 marker distances.",
            ));
        }
        if self
            .distances_m
            .iter()
            .any(|x| !x.is_finite() || !(0.0..=100000.0).contains(x))
            || self.distances_m.windows(2).any(|p| p[0] >= p[1])
        {
            return Err(EvaluationError::new(
                "invalid_graph_samples",
                "metrics.application_profile.distances_m",
                "Supply strictly increasing finite distances from 0 through 100000 m.",
            ));
        }
        let t = &self.target;
        if !matches!(
            (t.radius_m, t.signature_m, t.speed_m_per_s, t.angle_deg),
            (25.0, 38.0, 350.0, 90.0) | (250.0, 400.0, 60.0, 90.0)
        ) {
            return Err(EvaluationError::new(
                "unsupported_graph_target",
                "metrics.application_profile.target",
                "Use one of the two documented Kestrel targets.",
            ));
        }
        if !matches!(
            self.target_resistances,
            [0.0, 0.0, 0.0, 0.0] | [0.6, 0.1, 0.0, 0.9] | [0.0, 0.0, 1.0, 0.0]
        ) {
            return Err(EvaluationError::new(
                "unsupported_graph_target",
                "metrics.application_profile.target_resistances",
                "Use zero, mixed [0.6,0.1,0,0.9], or full kinetic [0,0,1,0] resistance.",
            ));
        }
        Ok(())
    }
}
/// Fixed graph settings applied to this qualified slice.
#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct ApplicationProfileSettings {
    /// The admitted graph imposes no source lock-range cutoff.
    pub lock_range_cutoff_applied: bool,
    /// Target resistance fractions are applied.
    pub target_resistances_applied: bool,
    /// The pinned oracle fixture uses Ignore Lock Range.
    pub fixture_ignore_lock_range: bool,
    /// The pinned oracle fixture enables Apply Projected; projected fits are rejected.
    pub fixture_apply_projected: bool,
    /// Actual projected effects applied: always none in this slice.
    pub projected_effects: &'static str,
    /// Attacker speed in metres per second.
    pub attacker_speed_m_per_s: f64,
    /// Attacker movement angle in degrees.
    pub attacker_angle_deg: f64,
}
#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct ApplicationProfileEvaluation {
    pub x_unit: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dps_unit: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub volley_unit: Option<&'static str>,
    pub settings: ApplicationProfileSettings,
    /// Ammunition selected at zero distance. For the single-segment T1 slice it applies throughout.
    pub ammo: String,
    pub markers: Vec<(f64, f64)>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub segment: Option<Vec<(f64, f64)>>,
    /// T2 crossover only: ammunition for each marker, in marker order.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub marker_ammunition: Option<Vec<String>>,
    /// T2 crossover only: sampled Pyfa ammunition transitions.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transitions: Option<Vec<CrossoverTransition>>,
    /// T2 crossover only: chosen 0–100 km plot grouped by ammunition.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub segments: Option<Vec<CrossoverSegment>>,
}

fn load_launcher_candidates(
    db: &rusqlite::Connection,
    launcher: i64,
    expected_groups: &[i64],
) -> Result<Vec<(Candidate, Option<i64>)>, CatalogError> {
    let mut aq =
        db.prepare("SELECT value FROM dgmtypeattribs WHERE typeID=?1 AND attributeID=?2")?;
    let attr = optional_charge_attribute;
    let mut groups = Vec::new();
    for a in [604, 605, 606, 609, 610] {
        if let Some(v) = attr(&mut aq, launcher, a)?
            && v > 0.0
        {
            groups.push(v as i64);
        }
    }
    if groups != expected_groups {
        return Err(rusqlite::Error::InvalidQuery.into());
    }
    let capacity = attr(&mut aq, launcher, 38)?.ok_or(rusqlite::Error::InvalidQuery)?;
    let size = attr(&mut aq, launcher, 128)?.unwrap_or(0.0);
    let mut stmt = db.prepare(
        "SELECT typeID, typeName, metaGroupID FROM invtypes
         WHERE published=1 AND groupID IN (?1,?2,?3) ORDER BY typeName",
    )?;
    let rows = stmt.query_map([groups.first(), groups.get(1), groups.get(2)], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, Option<i64>>(2)?,
        ))
    })?;
    let mut candidates = Vec::new();
    for row in rows {
        let (id, name, meta) = row?;
        if attr(&mut aq, id, 161)?.is_some_and(|v| v > capacity)
            || (size > 0.0 && attr(&mut aq, id, 128)?.unwrap_or(0.0) != size)
        {
            continue;
        }
        let attrs = load_charge_attributes(&mut aq, id)?;
        candidates.push((Candidate { name, attrs }, meta));
    }
    Ok(candidates)
}

pub(crate) fn prepare_application_candidates(
    db: &rusqlite::Connection,
) -> Result<[Vec<Candidate>; 3], CatalogError> {
    let mut tiers: [Vec<Candidate>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    for (candidate, meta) in load_launcher_candidates(db, 499, &[384, 394])? {
        let t1 = meta.is_none() || meta == Some(1);
        let navy = t1
            || meta == Some(2)
            || (meta == Some(4)
                && [
                    "Imperial Navy ",
                    "Republic Fleet ",
                    "Caldari Navy ",
                    "Federation Navy ",
                ]
                .iter()
                .any(|p| candidate.name.starts_with(p)));
        if t1 {
            tiers[0].push(candidate.clone());
        }
        if navy {
            tiers[1].push(candidate.clone());
        }
        tiers[2].push(candidate);
    }
    if [tiers[0].len(), tiers[1].len(), tiers[2].len()] != [9, 13, 25] {
        return Err(rusqlite::Error::InvalidQuery.into());
    }
    Ok(tiers)
}
impl MissileGraphEvaluator {
    pub(crate) fn evaluate_application(
        &self,
        fit: &Fit,
        scenario: &Scenario,
        request: &ApplicationProfileRequest,
        application_candidates: &[Vec<Candidate>; 3],
        cancelled: &dyn Fn() -> bool,
    ) -> Result<ApplicationProfileEvaluation, EvaluationError> {
        request.validate()?;
        if scenario.pilot.default_skill_level != 5 {
            return Err(EvaluationError::new(
                "unsupported_graph_pilot",
                "pilots",
                "Use All 5 for the qualified Application Profile.",
            ));
        }
        for (index, m) in fit.modules.iter().enumerate() {
            if m.type_id == 499 && m.charge_type_id != Some(210) {
                return Err(EvaluationError::new(
                    "unsupported_graph_fit",
                    format!("fit.modules[{index}].charge_type_id"),
                    "Load Scourge Light Missile (type 210) in each launcher.",
                ));
            }
            if matches!(m.type_id, 439 | 399) && m.state == Some(ModuleState::Online) {
                return Err(EvaluationError::new(
                    "unsupported_graph_fit",
                    format!("fit.modules[{index}].state"),
                    "The afterburner and shield booster must be active.",
                ));
            }
        }
        crate::refine_scenario::check_scope(fit,scenario,true).map_err(|e|EvaluationError::new("unsupported_graph_fit",e.field,"Use the original Kestrel fit, active launchers and modules, All 5, hisec, fit implants, reload off, and no projected effects."))?;
        let err = |e: &dyn std::fmt::Display| {
            EvaluationError::new(
                "refine_engine_error",
                "metrics.application_profile",
                e.to_string(),
            )
        };
        if cancelled() {
            return Err(EvaluationError::new(
                "cancelled",
                "evaluation",
                "Application Profile was cancelled.",
            ));
        }
        let mut sol = SolOwned::new_with_pyfa_compatibility(&self.source);
        sol.set_sec_zone(SecZone::HiSec(SecZoneCorruption::None));
        let mut src = sol.add_fit();
        let ship = src
            .set_ship(refine_data::item_id(fit.ship_type_id), None, None)
            .get_item_id();
        for &skill in &self.skills {
            src.add_skill(
                refine_data::item_id(skill),
                SkillLevel::from_i32_checked(5).unwrap(),
            )
            .map_err(|e| err(&e))?;
        }
        let mut occupied = BTreeSet::<(Slot, u32)>::new();
        let mut launchers = Vec::new();
        for (index, module) in fit.modules.iter().enumerate() {
            let (_, id) = add_module(&mut src, index, module, &mut occupied, false, false, None)?;
            if module.type_id == 499 {
                launchers.push(id);
            }
        }
        if launchers.len() != 4 {
            return Err(EvaluationError::new(
                "unsupported_graph_fit",
                "fit.modules",
                "Exactly four active launchers are required.",
            ));
        }
        let attr = |id| refine_core::AttrId::Eve(refine_core::EveAttrId::from_i32(id));
        let radius = sol
            .get_ship(&ship)
            .map_err(|e| err(&e))?
            .get_attr(&attr(162))
            .map_err(|e| err(&e))?
            .modified
            .into_f64();
        let mut loaded = None;
        for id in launchers {
            let mut module = sol.get_module(&id).map_err(|e| err(&e))?;
            let module_attr = |m: &mut refine_core::Module<'_>, id| {
                m.get_attr(&attr(id)).map(|x| x.modified.into_f64())
            };
            if module_attr(&mut module, 604).map_err(|e| err(&e))? != 384.0
                || module_attr(&mut module, 605).map_err(|e| err(&e))? != 394.0
                || module_attr(&mut module, 128).map_err(|e| err(&e))? != 0.0
                || module_attr(&mut module, 38).map_err(|e| err(&e))? != 0.6
            {
                return Err(EvaluationError::new(
                    "unsupported_graph_fit",
                    "fit.modules",
                    "Launcher charge compatibility differs from the qualified class.",
                ));
            }
            let cycle_ms = module_attr(&mut module, 51).map_err(|e| err(&e))?;
            let launcher_damage = module_attr(&mut module, 64).map_err(|e| err(&e))?;
            let mut charge = module.get_charge().ok_or_else(|| {
                EvaluationError::new(
                    "unsupported_graph_fit",
                    "fit.modules",
                    "Every launcher must have a loaded Scourge missile.",
                )
            })?;
            let mut values = [0.0; 9];
            for (i, a) in [114, 118, 117, 116, 37, 281, 654, 653, 1353]
                .into_iter()
                .enumerate()
            {
                values[i] = charge
                    .pyfa_ammo_coefficient(&attr(a))
                    .map_err(|e| err(&e))?
                    .into_f64();
            }
            let current = ApplicationLauncher {
                charge_modifiers: LoadedModifiers {
                    damage: [values[0], values[1], values[2], values[3]],
                    flight: [values[4], values[5]],
                    application: [values[6], values[7], values[8]],
                    launcher_damage,
                    ship_radius: radius,
                },
                cycle_ms,
            };
            if loaded.as_ref().is_some_and(|previous| previous != &current) {
                return Err(EvaluationError::new(
                    "unsupported_graph_fit",
                    "fit.modules",
                    "The four launcher modifiers must match.",
                ));
            }
            loaded = Some(current);
        }
        if cancelled() {
            return Err(EvaluationError::new(
                "cancelled",
                "evaluation",
                "Application Profile was cancelled.",
            ));
        }
        let tier = match request.tier {
            ApplicationTier::T1 => 0,
            ApplicationTier::Navy => 1,
            ApplicationTier::All => 2,
        };
        let result = single_winner_profile(
            &application_candidates[tier],
            loaded.as_ref().expect("four launchers"),
            request,
            cancelled,
        )
        .map_err(|e| {
            if e == "cancelled" {
                EvaluationError::new(
                    "cancelled",
                    "evaluation",
                    "Application Profile was cancelled.",
                )
            } else {
                EvaluationError::new(
                    "unsupported_application_profile",
                    "metrics.application_profile",
                    e,
                )
            }
        })?;
        let markers = request
            .distances_m
            .iter()
            .copied()
            .zip(result.marker_values)
            .collect();
        let series = request.series.unwrap_or_default();
        Ok(ApplicationProfileEvaluation {
            x_unit: "m",
            dps_unit: series.dps_unit(),
            volley_unit: series.volley_unit(),
            settings: ApplicationProfileSettings {
                lock_range_cutoff_applied: false,
                target_resistances_applied: true,
                fixture_ignore_lock_range: true,
                fixture_apply_projected: true,
                projected_effects: "none",
                attacker_speed_m_per_s: 120.0,
                attacker_angle_deg: 25.0,
            },
            ammo: result.ammo,
            markers,
            marker_ammunition: None,
            transitions: None,
            segments: None,
            segment: result.segment,
        })
    }
}

#[cfg(test)]
mod application_profile_presentation_tests {
    use std::cell::Cell;

    use super::*;

    fn matching_candidates() -> (Vec<Candidate>, ApplicationLauncher) {
        let attrs = ChargeAttributes {
            velocity: 3750.0,
            flight_time_ms: 5000.0,
            mass: 700.0,
            agility: 0.000144498003785,
            explosion_radius: 40.0,
            explosion_velocity: 170.0,
            damage_reduction_factor: 0.604,
            damage: [83.0, 0.0, 0.0, 0.0],
        };
        let candidates = [
            "Scourge Light Missile",
            "Mjolnir Light Missile",
            "Inferno Light Missile",
        ]
        .map(|name| Candidate {
            name: name.into(),
            attrs,
        });
        let loaded = ApplicationLauncher {
            charge_modifiers: LoadedModifiers {
                damage: [1.8390625; 4],
                flight: [2.25, 1.5],
                application: [0.75, 1.5, 1.0],
                launcher_damage: 1.0,
                ship_radius: 45.98,
            },
            cycle_ms: 11260.8,
        };
        (candidates.into(), loaded)
    }

    fn request(distances_m: Vec<f64>, include_plot: bool) -> ApplicationProfileRequest {
        ApplicationProfileRequest {
            tier: ApplicationTier::All,
            series: None,
            target: MissileTarget {
                radius_m: 25.0,
                signature_m: 38.0,
                speed_m_per_s: 350.0,
                angle_deg: 90.0,
            },
            target_resistances: [0.0; 4],
            distances_m,
            include_plot,
        }
    }

    #[test]
    fn marker_only_profile_uses_pyfa_tie_order_and_omits_plot() {
        let (candidates, loaded) = matching_candidates();
        let profile =
            single_winner_profile(&candidates, &loaded, &request(vec![0.0], false), &|| false)
                .unwrap();
        assert_eq!(profile.ammo, "Mjolnir Light Missile");
        assert_eq!(profile.marker_values.len(), 1);
        assert!(profile.segment.is_none());
    }

    #[test]
    fn single_winner_marker_and_plot_loops_check_cancellation() {
        let (candidates, loaded) = matching_candidates();
        for (include_plot, check_limit) in [(false, 2), (true, 3)] {
            let checks = Cell::new(0);
            let cancel = || {
                checks.set(checks.get() + 1);
                checks.get() == check_limit
            };
            let error = single_winner_profile(
                &candidates,
                &loaded,
                &request(vec![0.0, 1000.0], include_plot),
                &cancel,
            )
            .unwrap_err();
            assert_eq!(error, "cancelled");
            assert_eq!(checks.get(), check_limit);
        }
    }

    #[test]
    fn invalid_cycle_time_is_rejected_before_sampling() {
        let (candidates, mut loaded) = matching_candidates();
        loaded.cycle_ms = f64::NAN;
        assert_eq!(
            single_winner_profile(&candidates, &loaded, &request(vec![0.0], false), &|| false)
                .unwrap_err(),
            "invalid loaded modifiers",
        );
    }

    #[test]
    fn both_profile_views_reject_nonfinite_and_out_of_scope_markers() {
        for include_plot in [false, true] {
            let mut request = request(vec![0.0], include_plot);
            for marker in [-1.0, f64::NAN, f64::INFINITY, 100001.0] {
                request.distances_m[0] = marker;
                let error = request.validate().unwrap_err();
                assert_eq!(error.code, "invalid_graph_samples");
                assert_eq!(error.field, "metrics.application_profile.distances_m");
            }
        }
    }
}
