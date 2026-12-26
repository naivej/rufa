//! Refine measurements for the bounded Pyfa fit reports.
use refine_core::{
    Fit, ItemCommon, Lender, ModuleRack, ModuleState,
    stats::{StatCapDeltaSrcKinds, StatCritOptions},
};
use serde_json::{Value, json};

use crate::{
    CapacitorOutcome, EvaluationError, TankEvaluation,
    refine_tank::{self, Resonance},
};

#[derive(Clone, Copy)]
pub(crate) struct ReportOptions {
    pub efs: bool,
    pub incoming_damage_weights: [f64; 4],
    pub target_resists: refine_core::stats::StatResistsLayer,
}

pub(crate) struct FitReport {
    pub tank: TankEvaluation,
    pub dps: f64,
    pub volley: f64,
    pub speed: f64,
    pub signature: f64,
    pub targeting_range: f64,
    pub scan_resolution: f64,
    pub sensor_strength: f64,
    pub capacity: f64,
    pub capacitor: Option<CapacitorOutcome>,
    pub shield_repair: f64,
    pub sustained_shield_repair: f64,
    pub efs: Option<Value>,
}

impl FitReport {
    pub(crate) fn heap_bytes(&self) -> usize {
        // The report builds a shallow EFS tree from fitted data. Include
        // nested weapons and an estimate for each JSON map entry.
        fn tree(value: &Value) -> usize {
            match value {
                Value::String(s) => s.capacity(),
                Value::Array(rows) => {
                    rows.capacity() * size_of::<Value>() + rows.iter().map(tree).sum::<usize>()
                }
                Value::Object(map) => map
                    .iter()
                    .map(|(key, v)| size_of::<(String, Value)>() + 32 + key.capacity() + tree(v))
                    .sum(),
                Value::Null | Value::Bool(_) | Value::Number(_) => 0,
            }
        }
        self.efs.as_ref().map_or(0, tree)
    }
}

pub(crate) fn measure(
    fit: &mut Fit<'_>,
    options: ReportOptions,
) -> Result<FitReport, EvaluationError> {
    let efs = options.efs;
    let tank = refine_tank::measure(fit, options.incoming_damage_weights)?;
    let mut stats = fit.stats();
    let damage = stats.get_stat_dmg(
        Default::default(),
        Default::default(),
        StatCritOptions::Exclude,
    );
    // Port applies target resists to the ship totals. Its EFS weapon entries use paper damage.
    let resisted = damage.after_target_resists(options.target_resists);
    let dps = resisted.dps.em.into_f64()
        + resisted.dps.thermal.into_f64()
        + resisted.dps.kinetic.into_f64()
        + resisted.dps.explosive.into_f64();
    let volley = resisted.volley.em.into_f64()
        + resisted.volley.thermal.into_f64()
        + resisted.volley.kinetic.into_f64()
        + resisted.volley.explosive.into_f64();
    let speed = stats.get_stat_speed().map_err(error)?.into_f64();
    let mut ship = fit.get_ship().ok_or_else(|| error("Missing ship"))?;
    let signature = attr(&mut ship, 552)?;
    let targeting_range = attr(&mut ship, 76)?;
    let scan_resolution = attr(&mut ship, 564)?;
    let sensor_strength = attr(&mut ship, 211)?;
    let capacity = attr(&mut ship, 482)?;
    let recharge = attr(&mut ship, 55)?;
    let cap_recharge = 2500.0 * capacity / recharge;
    let cap_used = -fit
        .stats()
        .get_stat_cap_delta(
            StatCapDeltaSrcKinds::new(false).with_consumers(true),
            Default::default(),
            &[],
        )
        .map_err(error)?
        .into_f64();

    let mut repairs = Vec::new();
    let mut mwd = false;
    let mut shield_repair = 0.0;
    let mut repair_cap_use = 0.0;
    // Pyfa applies the same damage pattern to both buffer and repair.
    let shield_ehp_per_hp = tank.ehp.shield.unwrap_or(tank.hp.shield) / tank.hp.shield;
    let mut mid = fit.iter_modules(ModuleRack::Mid);
    while let Some(mut module) = mid.next() {
        if module.get_type_id() == crate::refine_data::item_id(crate::refine_data::REPORT_MWD) {
            mwd = true;
        }
        if module.get_type_id() != crate::refine_data::item_id(399) {
            continue;
        }
        let duration = attr(&mut module, 73)?;
        let cap = attr(&mut module, 6)?;
        let amount = attr(&mut module, 68)?;
        if module.get_state() == ModuleState::Active {
            shield_repair = amount * 1000.0 / duration * shield_ehp_per_hp;
            repair_cap_use = cap * 1000.0 / duration;
        }
        if efs {
            repairs.push(json!({
                "duration": rounded(duration), "capacitorNeed": rounded(cap),
                "type": "Shield Booster", "shieldBonus": rounded(amount),
            }));
        }
    }

    let capacitor = if efs {
        None
    } else {
        Some(crate::refine_scenario::measure(fit, false, None)?.outcome)
    };
    let sustained_shield_repair = match capacitor {
        Some(CapacitorOutcome::Depletes { .. }) if repair_cap_use > 0.0 => {
            let available = cap_recharge - (cap_used - repair_cap_use);
            shield_repair * (available / repair_cap_use).clamp(0.0, 1.0)
        }
        _ => shield_repair,
    };
    let efs = if efs {
        let (unproped_speed, unproped_signature) = if mwd {
            {
                // This Refine fit is private to the report. Pyfa temporarily
                // disables the bloom-producing prop module for these fields.
                let mut mid = fit.iter_modules(ModuleRack::Mid);
                let mut first = mid
                    .next()
                    .ok_or_else(|| error("Missing propulsion module"))?;
                first.set_state(ModuleState::Online);
            }
            let speed = fit.stats().get_stat_speed().map_err(error)?.into_f64();
            let signature = attr(
                &mut fit.get_ship().ok_or_else(|| error("Missing ship"))?,
                552,
            )?;
            {
                let mut mid = fit.iter_modules(ModuleRack::Mid);
                let mut first = mid
                    .next()
                    .ok_or_else(|| error("Missing propulsion module"))?;
                first.set_state(ModuleState::Active);
            }
            (speed, signature)
        } else {
            (speed, signature)
        };
        let max_targets = fit.stats().get_stat_locks().map_err(error)?.into_u32();
        let control_range = fit
            .stats()
            .get_stat_drone_control_range()
            .map_err(error)?
            .into_f64();
        let mut ship = fit.get_ship().ok_or_else(|| error("Missing ship"))?;
        let mass = attr(&mut ship, 4)?;
        let inertia = attr(&mut ship, 70)?;
        let hull_radius = attr(&mut ship, 162)?;
        let launcher_slots = attr(&mut ship, 101)?;
        let hull = ship.get_type_id().into_i32() as crate::TypeId;
        // EFS tests a separate set of weapons. The Caracal's best launcher
        // benefits from its cycle bonus even though fitted rockets do not.
        let (group, size, launcher_bonus, bandwidth) = if hull == crate::refine_data::CARACAL {
            (
                26,
                "Cruiser",
                1.0 / (1.0 + attr(&mut ship, 487)? / 100.0),
                json!(rounded(attr(&mut ship, 1271)?)),
            )
        } else {
            (25, "Frigate", 1.0 + attr(&mut ship, 588)? / 100.0, json!(0))
        };
        let effective_launchers =
            (launcher_slots * rounded(launcher_bonus) * 100.0).round_ties_even() / 100.0;
        let mut efs = json!({
            "ehp": {
                "shield": tank.ehp.shield.map(rounded),
                "armor": tank.ehp.armor.map(rounded),
                "hull": tank.ehp.hull.map(rounded),
            },
            "hp": {
                "shield": rounded(tank.hp.shield),
                "armor": rounded(tank.hp.armor),
                "hull": rounded(tank.hp.hull),
            },
            "droneDPS": 0, "droneVolley": 0,
            "maxTargets": max_targets,
            "maxSpeed": rounded(speed), "weaponVolley": rounded(volley), "totalVolley": rounded(volley),
            "maxTargetRange": rounded(targeting_range), "scanStrength": rounded(sensor_strength),
            "weaponDPS": rounded(dps),
            "alignTime": rounded(-0.25_f64.ln() * inertia * mass / 1e6),
            "signatureRadius": rounded(signature), "scanRes": rounded(scan_resolution),
        });
        let resources = json!({
            "capUsed": rounded(cap_used), "capRecharge": rounded(cap_recharge),
            "capacitorCapacity": rounded(capacity), "rechargeRate": rounded(recharge),
            "rigSlots": rounded(attr(&mut ship, 1137)?), "lowSlots": rounded(attr(&mut ship, 12)?),
            "midSlots": rounded(attr(&mut ship, 13)?), "highSlots": rounded(attr(&mut ship, 14)?),
            "turretSlots": rounded(attr(&mut ship, 102)?), "launcherSlots": rounded(launcher_slots),
            "powerOutput": rounded(attr(&mut ship, 11)?), "cpuOutput": rounded(attr(&mut ship, 48)?),
            "rigSize": rounded(attr(&mut ship, 1547)?), "effectiveTurrets": 0,
            "effectiveLaunchers": effective_launchers,
            "effectiveDroneBandwidth": bandwidth,
        });
        let handling = json!({
            "resonance": {
                "shield": resonance(&tank.resonance.shield),
                "armor": resonance(&tank.resonance.armor),
                "hull": resonance(&tank.resonance.hull),
            },
            "typeID": hull, "groupID": group, "shipSize": size,
            "droneControlRange": control_range,
            "mass": rounded(mass), "shieldrechargetime": rounded(attr(&mut ship, 479)?),
            "shipinertia": rounded(inertia), "energyWarfareResistance": rounded(attr(&mut ship, 2045)?),
            "unpropedSpeed": rounded(unproped_speed), "unpropedSig": rounded(unproped_signature),
            "usingMWD": u8::from(mwd), "mwdPropSpeed": rounded(speed), "projections": [], "repairs": repairs,
            "weapons": missiles(fit, hull_radius, &damage)?,
        });
        let output = efs.as_object_mut().expect("EFS metrics object");
        for metrics in [&resources, &handling] {
            output.extend(metrics.as_object().expect("EFS metrics object").clone());
        }
        Some(efs)
    } else {
        None
    };
    Ok(FitReport {
        tank,
        dps,
        volley,
        speed,
        signature,
        targeting_range,
        scan_resolution,
        sensor_strength,
        capacity,
        capacitor,
        shield_repair,
        sustained_shield_repair,
        efs,
    })
}

fn missiles(
    fit: &mut Fit<'_>,
    hull_radius: f64,
    damage: &refine_core::stats::StatDmg,
) -> Result<Vec<Value>, EvaluationError> {
    let mut launchers = fit.iter_modules(ModuleRack::High);
    // Both qualified racks have only one launcher and charge combination.
    // An unloaded or inactive first slot does not represent the whole rack.
    while let Some(mut launcher) = launchers.next() {
        if launcher.get_state() == ModuleState::Active && launcher.get_charge().is_some() {
            return missile_group(launcher, hull_radius, damage).map(|group| vec![group]);
        }
    }
    Ok(Vec::new())
}

fn missile_group(
    mut launcher: refine_core::Module<'_>,
    hull_radius: f64,
    damage: &refine_core::stats::StatDmg,
) -> Result<Value, EvaluationError> {
    let name = if launcher.get_type_id()
        == crate::refine_data::item_id(crate::refine_data::ROCKET_LAUNCHER_I)
    {
        "Rocket Launcher I, Mjolnir Rocket"
    } else {
        "Light Missile Launcher I, Scourge Light Missile"
    };
    let magazine = launcher
        .get_pyfa_missile_magazine()
        .ok_or_else(|| error("Missing missile magazine"))?;
    let max_bonus = attr(&mut launcher, 2734)?;
    let cycle_bonus = attr(&mut launcher, 2733)?;
    let falloff = attr(&mut launcher, 158)?;
    let charges = launcher
        .get_charge_count()
        .ok_or_else(|| error("Missing charge capacity"))?;
    let mut charge = launcher
        .get_charge()
        .ok_or_else(|| error("Missing missile charge"))?;
    let velocity = attr(&mut charge, 37)?;
    // Refine adds the launch radius to effective flight time as a native
    // modifier. Port reports the original duration and uses that extra time
    // only for its centre-to-surface range across integral ticks.
    let effective_delay = attr(&mut charge, 281)?;
    let delay = effective_delay - 1000.0 * hull_radius / velocity;
    // The admitted flight times are between one and ten seconds. Pyfa's floatUnerr
    // keeps seven significant digits before weighting the two ticks.
    let flight = rounded(effective_delay / 1000.0);
    let acceleration = attr(&mut charge, 4)? * attr(&mut charge, 70)? / 1e6;
    let range_at =
        |tick: f64| (velocity * (tick - tick.min(acceleration) / 2.0) - hull_radius).max(0.0);
    let high_weight = flight.fract();
    let optimal =
        range_at(flight.floor()) * (1.0 - high_weight) + range_at(flight.ceil()) * high_weight;
    let spread = &damage.dps;
    let dps = spread.em.into_f64()
        + spread.thermal.into_f64()
        + spread.kinetic.into_f64()
        + spread.explosive.into_f64();
    let volley = &damage.volley;
    let volley = volley.em.into_f64()
        + volley.thermal.into_f64()
        + volley.kinetic.into_f64()
        + volley.explosive.into_f64();
    Ok(json!({
        "dps": rounded(dps), "capUse": 0, "falloff": rounded(falloff), "type": "Missile",
        "name": name, "optimal": rounded(optimal),
        "numCharges": charges.into_u32(), "numShots": magazine.cycles,
        "reloadTime": rounded(magazine.reload_s * 1000.0), "cycleTime": rounded(magazine.cycle_s * 1000.0),
        "volley": rounded(volley), "tracking": 0,
        "maxVelocity": rounded(velocity), "explosionDelay": rounded(delay),
        "damageReductionFactor": rounded(attr(&mut charge, 1353)?),
        "explosionRadius": rounded(attr(&mut charge, 654)?), "explosionVelocity": rounded(attr(&mut charge, 653)?),
        "aoeFieldRange": 0, "damageMultiplierBonusMax": rounded(max_bonus), "damageMultiplierBonusPerCycle": rounded(cycle_bonus),
        "dps_spread": { "em": rounded(spread.em.into_f64()), "therm": rounded(spread.thermal.into_f64()),
            "kin": rounded(spread.kinetic.into_f64()), "exp": rounded(spread.explosive.into_f64()), "pure": 0 },
        "optimalSigRadius": 0,
    }))
}

fn attr(item: &mut impl ItemCommon, id: i32) -> Result<f64, EvaluationError> {
    item.get_attr(&crate::refine_data::aid(id))
        .map(|values| values.modified.into_f64())
        .map_err(error)
}

fn resonance(layer: &Resonance) -> Value {
    json!({"exp": rounded(layer.explosive), "kin": rounded(layer.kinetic),
        "therm": rounded(layer.thermal), "em": rounded(layer.em)})
}

fn rounded(value: f64) -> f64 {
    (value * 1e6).round_ties_even() / 1e6
}

fn error(error: impl ToString) -> EvaluationError {
    EvaluationError::new("refine_engine_error", "fit", error.to_string())
}
