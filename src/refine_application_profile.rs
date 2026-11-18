// Draft MCP application-profile slice; the wider ammunition family remains open.
use refine_core::pyfa_application_profile::{self, Candidate, LoadedModifiers};
use rusqlite::OptionalExtension;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ApplicationTier {
    T1,
    Navy,
    All,
}
#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ApplicationProfileRequest {
    pub tier: ApplicationTier,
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
    pub dps_unit: &'static str,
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

pub(crate) fn prepare_application_candidates(
    db: &rusqlite::Connection,
) -> Result<[Vec<Candidate>; 3], CatalogError> {
    let mut aq =
        db.prepare("SELECT value FROM dgmtypeattribs WHERE typeID=?1 AND attributeID=?2")?;
    let attr = |q: &mut rusqlite::Statement<'_>, id: i64, attr: i64| {
        q.query_row(rusqlite::params![id, attr], |r| r.get::<_, f64>(0))
            .optional()
    };
    let mut groups = Vec::new();
    for a in [604, 605, 606, 609, 610] {
        if let Some(v) = attr(&mut aq, 499, a)?
            && v > 0.0
        {
            groups.push(v as i64);
        }
    }
    if groups != [384, 394] {
        return Err(rusqlite::Error::InvalidQuery.into());
    }
    let cap = attr(&mut aq, 499, 38)?.ok_or(rusqlite::Error::InvalidQuery)?;
    let size = attr(&mut aq, 499, 128)?.unwrap_or(0.0);
    let mut stmt=db.prepare("SELECT typeID,typeName,metaGroupID,groupID FROM invtypes WHERE published=1 AND groupID IN (?1,?2) ORDER BY typeName")?;
    let rows = stmt.query_map(rusqlite::params![groups[0], groups[1]], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, Option<i64>>(2)?,
        ))
    })?;
    let mut tiers: [Vec<Candidate>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    for row in rows {
        let (id, name, meta) = row?;
        if attr(&mut aq, id, 161)?.is_some_and(|v| v > cap)
            || (size > 0.0 && attr(&mut aq, id, 128)?.unwrap_or(0.0) != size)
        {
            continue;
        }
        let mut attrs = [0.0; 11];
        for (i, a) in [37, 281, 4, 70, 654, 653, 1353, 114, 118, 117, 116]
            .into_iter()
            .enumerate()
        {
            attrs[i] = attr(&mut aq, id, a)?.unwrap_or(0.0);
        }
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
                .any(|p| name.starts_with(p)));
        let candidate = Candidate { name, attrs };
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
            let current = LoadedModifiers {
                damage: [values[0], values[1], values[2], values[3]],
                flight: [values[4], values[5]],
                application: [values[6], values[7], values[8]],
                launcher_damage,
                cycle_ms,
                ship_radius: radius,
            };
            if let Some(previous) = &loaded {
                let p: &LoadedModifiers = previous;
                if p.damage != current.damage
                    || p.flight != current.flight
                    || p.application != current.application
                    || p.cycle_ms != current.cycle_ms
                    || p.launcher_damage != current.launcher_damage
                {
                    return Err(EvaluationError::new(
                        "unsupported_graph_fit",
                        "fit.modules",
                        "The four launcher modifiers must match.",
                    ));
                }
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
        let result = pyfa_application_profile::kestrel_profile(
            &application_candidates[tier],
            loaded.as_ref().expect("four launchers"),
            (request.target.speed_m_per_s, request.target.signature_m),
            request.target_resistances,
            &request.distances_m,
            request.include_plot,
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
            .zip(result.marker_dps)
            .collect();
        Ok(ApplicationProfileEvaluation {
            x_unit: "m",
            dps_unit: "HP/s",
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
            segment: request.include_plot.then(|| {
                result
                    .segment
                    .into_iter()
                    .map(|(x, y)| (x * 1000.0, y))
                    .collect()
            }),
        })
    }
}
