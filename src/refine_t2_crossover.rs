// Isolated draft: only the observed large-target T2 crossover.
#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct CrossoverSegment {
    pub ammo: String,
    pub index: usize,
    pub points: Vec<(f64, f64)>,
}
#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct CrossoverTransition {
    pub distance_m: f64,
    pub ammo: String,
    pub single_launcher_volley: f64,
}

pub(crate) struct PreparedT2Crossover {
    charges: Vec<PreparedAmmunition>,
    changes: [(f64, usize, f64); 2],
    cycle_ms: f64,
}

fn prepare_t2_crossover(
    candidates: &[Candidate],
    loaded: &ApplicationLauncher,
    is_cancelled: &dyn Fn() -> bool,
) -> Result<PreparedT2Crossover, &'static str> {
    if candidates.is_empty() || candidates.len() > 33 {
        return Err("outside qualified T2 crossover scope");
    }
    if is_cancelled() {
        return Err("cancelled");
    }
    let mut charges = prepare_ammunition(candidates, loaded, (60.0, 400.0), [0.0; 4])?;
    // Pyfa sorts by descending higher range and then descending unresisted DPS.
    let cycle_s = loaded.cycle_ms / 1000.0;
    charges.sort_by(|a, b| {
        b.charge.geometry().upper_range_m.total_cmp(&a.charge.geometry().upper_range_m)
            .then_with(|| (b.charge.volley_after_resists() / cycle_s).total_cmp(&(a.charge.volley_after_resists() / cycle_s)))
    });
    let scan_max = charges[0].charge.geometry().upper_range_m.floor();
    if !(1.0..=300000.0).contains(&scan_max) {
        return Err("unqualified scan range");
    }
    let scan_step = if scan_max / 300.0 <= 100.0 {
        100.0
    } else {
        (scan_max / 30000.0).ceil() * 100.0
    };
    let best = |distance| best_ammunition(&charges, distance);
    let (initial, first) = best(0.0);
    let first = first.ok_or("no positive ammunition")?;
    let mut transition = None;
    let mut current = first;
    let mut distance = scan_step;
    while distance <= scan_max {
        if is_cancelled() {
            return Err("cancelled");
        }
        let (mut value, next) = best(distance);
        let next = next.ok_or("unqualified terminal transition")?;
        if charges[next].name != charges[current].name {
            let mut low = distance - scan_step;
            let mut high = distance;
            while high - low > 10.0 {
                if is_cancelled() {
                    return Err("cancelled");
                }
                let mid = ((low + high) / 2.0).floor();
                let (_, chosen) = best(mid);
                if chosen.is_some_and(|index| charges[index].name == charges[current].name) {
                    low = mid;
                } else {
                    high = mid;
                }
            }
            value = best(high).0;
            if transition.replace((high, next, value)).is_some() {
                return Err("outside qualified T2 crossover configuration");
            }
            current = next;
        }
        if value < 0.01 {
            return Err("unqualified terminal transition");
        }
        distance += scan_step;
    }
    let transition = transition.ok_or("outside qualified T2 crossover configuration")?;
    if charges[first].name != "Mjolnir Fury Light Missile"
        || charges[transition.1].name != "Dread Guristas Mjolnir Light Missile"
    {
        return Err("outside qualified T2 crossover configuration");
    }
    Ok(PreparedT2Crossover {
        charges,
        changes: [(0.0, first, initial), transition],
        cycle_ms: loaded.cycle_ms,
    })
}

pub(crate) fn prepare_crossover_candidates(
    db: &rusqlite::Connection,
) -> Result<Vec<Candidate>, CatalogError> {
    let mut aq =
        db.prepare("SELECT value FROM dgmtypeattribs WHERE typeID=?1 AND attributeID=?2")?;
    let attr = optional_charge_attribute;
    let mut groups = Vec::new();
    for a in [604, 605, 606, 609, 610] {
        if let Some(v) = attr(&mut aq, 2404, a)?
            && v > 0.0
        {
            groups.push(v as i64);
        }
    }
    if groups != [384, 394, 653] {
        return Err(rusqlite::Error::InvalidQuery.into());
    }
    let capacity = attr(&mut aq, 2404, 38)?.ok_or(rusqlite::Error::InvalidQuery)?;
    let size = attr(&mut aq, 2404, 128)?.unwrap_or(0.0);
    let mut q=db.prepare("SELECT typeID,typeName FROM invtypes WHERE published=1 AND groupID IN (?1,?2,?3) ORDER BY typeName")?;
    let rows = q.query_map(rusqlite::params![groups[0], groups[1], groups[2]], |r| {
        Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (id, name) = row?;
        if attr(&mut aq, id, 161)?.is_some_and(|v| v > capacity)
            || (size > 0.0 && attr(&mut aq, id, 128)?.unwrap_or(0.0) != size)
        {
            continue;
        }
        let attrs = load_charge_attributes(&mut aq, id)?;
        out.push(Candidate { name, attrs });
    }
    if out.len() != 33 {
        return Err(rusqlite::Error::InvalidQuery.into());
    }
    Ok(out)
}
pub(crate) fn validate_crossover_scope(
    fit: &Fit,
    scenario: &Scenario,
    request: &ApplicationProfileRequest,
) -> Result<(), EvaluationError> {
    request.validate()?;
    let target = &request.target;
    if !matches!(request.tier, ApplicationTier::All)
        || request.target_resistances != [0.0; 4]
        || (
            target.radius_m,
            target.signature_m,
            target.speed_m_per_s,
            target.angle_deg,
        ) != (250.0, 400.0, 60.0, 90.0)
    {
        return Err(EvaluationError::new(
            "unsupported_application_profile",
            "metrics.application_profile",
            "The T2 crossover supports only the large target, zero resistance and All ammunition tier.",
        ));
    }
    if scenario.pilot.default_skill_level != 5 {
        return Err(EvaluationError::new(
            "unsupported_graph_pilot",
            "pilots",
            "Use All 5 for the T2 crossover.",
        ));
    }
    let mut normalized = fit.clone();
    let mut count = 0;
    for (index, m) in normalized.modules.iter_mut().enumerate() {
        if m.type_id == 2404 {
            count += 1;
            if m.charge_type_id != Some(210) {
                return Err(EvaluationError::new(
                    "unsupported_graph_fit",
                    format!("fit.modules[{index}].charge_type_id"),
                    "Load Scourge Light Missile (210) in every T2 launcher.",
                ));
            }
            m.type_id = 499;
        } else if m.type_id == 499 {
            return Err(EvaluationError::new(
                "unsupported_graph_fit",
                format!("fit.modules[{index}].type_id"),
                "Use four Light Missile Launcher II (2404).",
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
    if count != 4 {
        return Err(EvaluationError::new(
            "unsupported_graph_fit",
            "fit.modules",
            "Use exactly four Light Missile Launcher II (2404).",
        ));
    }
    crate::refine_scenario::check_scope(&normalized,scenario,true).map_err(|e|EvaluationError::new("unsupported_graph_fit",e.field,"Use the example Kestrel with four active T2 launchers, All 5, hisec, fit implants, reload off and no projected effects."))?;
    Ok(())
}

impl MissileGraphEvaluator {
    pub(crate) fn prepare_crossover(
        &self,
        fit: &Fit,
        scenario: &Scenario,
        request: &ApplicationProfileRequest,
        candidates: &[Candidate],
        cancelled: &dyn Fn() -> bool,
    ) -> Result<PreparedT2Crossover, EvaluationError> {
        validate_crossover_scope(fit, scenario, request)?;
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
                "T2 crossover was cancelled.",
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
            let t2_support = (module.type_id == 2404).then_some(refine_data::CatalogModule {
                rack: 12,
                active: true,
            });
            let (_, id) = add_module(
                &mut src,
                index,
                module,
                &mut occupied,
                false,
                false,
                t2_support,
            )?;
            if module.type_id == 2404 {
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
                || module_attr(&mut module, 609).map_err(|e| err(&e))? != 653.0
                || module_attr(&mut module, 128).map_err(|e| err(&e))? != 0.0
                || module_attr(&mut module, 38).map_err(|e| err(&e))? != 0.795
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
                "T2 crossover was cancelled.",
            ));
        }
        prepare_t2_crossover(
            candidates,
            loaded.as_ref().expect("four launchers"),
            cancelled,
        )
        .map_err(crossover_error)
    }
}

fn crossover_error(e: &'static str) -> EvaluationError {
    if e == "cancelled" {
        EvaluationError::new("cancelled", "evaluation", "T2 crossover was cancelled.")
    } else {
        EvaluationError::new(
            "unsupported_application_profile",
            "metrics.application_profile",
            e,
        )
    }
}

pub(crate) fn sample_crossover(
    prepared: &PreparedT2Crossover,
    request: &ApplicationProfileRequest,
    cancelled: &dyn Fn() -> bool,
) -> Result<ApplicationProfileEvaluation, EvaluationError> {
    if cancelled() {
        return Err(crossover_error("cancelled"));
    }
    let charges = &prepared.charges;
    let [first, second] = prepared.changes;
    let query = |distance| {
        let selected = if distance >= second.0 { second.1 } else { first.1 };
        let volley = charges[selected].charge.applied_volley(distance);
        (volley / (prepared.cycle_ms / 1000.0) * 4.0, selected)
    };
    let mut markers = Vec::with_capacity(request.distances_m.len());
    let mut marker_ammunition = Vec::with_capacity(request.distances_m.len());
    for &distance in &request.distances_m {
        if cancelled() {
            return Err(crossover_error("cancelled"));
        }
        let (dps, chosen) = query(distance / 1000.0 * 1000.0);
        markers.push((distance, dps));
        marker_ammunition.push(charges[chosen].name.clone());
    }
    let segments = if request.include_plot {
        let mut segments = Vec::with_capacity(2);
        for (index, (start, end, ammo)) in [(first.0, second.0, first.1), (second.0, 100000.0, second.1)].into_iter().enumerate() {
            if start >= end {
                return Err(crossover_error("unqualified segment geometry"));
            }
            let mut points = Vec::new();
            let mut x = start;
            while x <= end {
                if cancelled() {
                    return Err(crossover_error("cancelled"));
                }
                points.push((x / 1000.0 * 1000.0, query(x).0));
                x += 400.0;
            }
            if points.last().is_none_or(|(x, _)| *x < end) {
                points.push((end / 1000.0 * 1000.0, query(end).0));
            }
            segments.push(CrossoverSegment {
                ammo: charges[ammo].name.clone(),
                index,
                points,
            });
        }
        Some(segments)
    } else {
        None
    };
    let transitions = prepared.changes.into_iter().map(|(distance_m, index, single_launcher_volley)| {
        CrossoverTransition { distance_m, ammo: charges[index].name.clone(), single_launcher_volley }
    }).collect();
    Ok(ApplicationProfileEvaluation {
        x_unit: "m",
        dps_unit: "HP/s",
        ammo: charges[first.1].name.clone(),
        segment: None,
        marker_ammunition: Some(marker_ammunition),

        settings: ApplicationProfileSettings {
            lock_range_cutoff_applied: false,
            target_resistances_applied: true,
            fixture_ignore_lock_range: true,
            fixture_apply_projected: true,
            projected_effects: "none",
            attacker_speed_m_per_s: 120.0,
            attacker_angle_deg: 25.0,
        },
        transitions: Some(transitions),
        markers,
        segments,
    })
}
