use std::{collections::BTreeMap, sync::OnceLock};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{Fit, ModuleState, TargetProfile};

use super::Issue;

pub(super) const UNIFORM_DAMAGE: [f64; 4] = [25.0; 4];

/// An omitted choice inherits from the captured revision, then uses the Pyfa default.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CombatProfileRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub incoming_damage_weights: Option<[f64; 4]>,
    /// Supply an empty object to select the ideal target.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<TargetProfile>,
}

#[derive(Clone, Copy, Debug, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProfileOrigin {
    PyfaDefault,
    Captured,
    Request,
}

#[derive(Clone, Copy, Debug, Serialize, JsonSchema)]
pub struct ResolvedCombatProfiles {
    pub incoming_damage_weights: [f64; 4],
    pub incoming_damage_origin: ProfileOrigin,
    pub target: TargetProfile,
    pub target_origin: ProfileOrigin,
}

#[derive(Clone, Copy, Debug, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum ResolvedProfiles {
    Combat(ResolvedCombatProfiles),
    Missile {
        target: crate::MissileTarget,
        /// Origin of the physical dimensions and speed. Captured targets use the fixed 90-degree graph angle.
        target_origin: ProfileOrigin,
        target_resistances: [f64; 4],
        target_resistances_origin: ProfileOrigin,
    },
}

pub(super) fn resolve_missile(
    graph: &mut crate::MissileGraphRequest,
    saved: Option<TargetProfile>,
) -> Result<ResolvedProfiles, Issue> {
    let (target, target_origin) = match (graph.target, saved) {
        (Some(target), _) => (target, ProfileOrigin::Request),
        (None, Some(profile)) => {
            let signature_m = profile.signature_radius_m.ok_or_else(|| Issue::new(
                "unsupported_graph_target", "metrics.missile_graph.target",
                "The captured target has no finite signature radius. Supply an explicit qualified target.", false))?;
            (
                crate::MissileTarget {
                    radius_m: profile.radius_m,
                    signature_m,
                    speed_m_per_s: profile.speed_m_per_s,
                    angle_deg: 90.0,
                },
                ProfileOrigin::Captured,
            )
        }
        (None, None) => {
            return Err(Issue::new(
                "missing_graph_target",
                "metrics.missile_graph.target",
                "Supply a target or capture a saved target using combat_profiles=true.",
                false,
            ));
        }
    };
    let (resistances, origin) = match (graph.target_resistances, saved) {
        (Some(values), _) => (values, ProfileOrigin::Request),
        (None, Some(profile)) => (profile.resistances, ProfileOrigin::Captured),
        (None, None) => {
            return Err(Issue::new(
                "missing_graph_resistances",
                "metrics.missile_graph.target_resistances",
                "Supply four target resistance fractions or capture a saved target using combat_profiles=true.",
                false,
            ));
        }
    };
    graph.target = Some(target);
    graph.target_resistances = Some(resistances);
    graph.validate().map_err(Issue::from)?;
    Ok(ResolvedProfiles::Missile {
        target,
        target_origin,
        target_resistances: resistances,
        target_resistances_origin: origin,
    })
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, JsonSchema)]
pub struct SavedCombatProfiles {
    pub incoming_damage_weights: Option<[f64; 4]>,
    pub target: Option<TargetProfile>,
    pub global_incoming_damage: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(tag = "source", content = "id", rename_all = "snake_case")]
pub enum CombatProfileRef {
    BuiltIn(i64),
    Persisted(i64),
}

#[derive(Clone, Copy, Debug, Serialize, JsonSchema)]
pub struct CapturedCombatProfiles {
    #[serde(flatten)]
    pub values: SavedCombatProfiles,
    /// The saved fit's damage pattern in browse_combat_profiles, including Pyfa's default.
    /// The desktop can separately apply its global incoming damage setting.
    pub fit_damage_pattern: CombatProfileRef,
    /// The saved fit's target in browse_combat_profiles. Null when Pyfa has no target selected.
    pub fit_target: Option<CombatProfileRef>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct CombatProfileEnvironment {
    pub coverage: &'static str,
    pub defaults: ResolvedCombatProfiles,
}

pub(super) fn environment() -> CombatProfileEnvironment {
    CombatProfileEnvironment {
        coverage: "Kestrel HP, resonance, effective HP, and paper damage before and after target resistances. Use All 0, All 5, or a qualified saved pilot. The captured All 5 comparison uses a saved custom local character and the four-Scourge-launcher Kestrel with combat_profiles=true, nullsec and character implants.",
        defaults: CombatProfileRequest::default()
            .resolve(
                SavedCombatProfiles::default(),
                "metrics.profiles.incoming_damage_weights",
            )
            .expect("valid Pyfa defaults"),
    }
}

pub(super) fn check_selection_fit(fit: &Fit) -> Result<(), Issue> {
    if fit.modules.len() != 10
        || super::report::has_mwd(fit)
        || fit.modules.iter().any(|module| match module.type_id {
            499 => module.charge_type_id != Some(210),
            439 | 399 => module.state != Some(ModuleState::Active),
            _ => false,
        })
        || super::report::validate_fit(fit).is_err()
    {
        return Err(Issue::new(
            "unsupported_captured_fit",
            "fit.modules",
            "Use the capacitor example Kestrel with four active Scourge launchers, active afterburner and active shield booster.",
            false,
        ));
    }
    Ok(())
}

impl CombatProfileRequest {
    pub(super) fn resolve(
        self,
        saved: SavedCombatProfiles,
        incoming_field: &'static str,
    ) -> Result<ResolvedCombatProfiles, Issue> {
        let (incoming_damage_weights, incoming_damage_origin) = match self.incoming_damage_weights {
            Some(weights) => (weights, ProfileOrigin::Request),
            None if saved.global_incoming_damage => {
                return Err(Issue::new(
                    "unresolved_global_damage_pattern",
                    incoming_field,
                    "Pyfa uses the desktop's global damage pattern. Supply its weights explicitly.",
                    false,
                ));
            }
            None => match saved.incoming_damage_weights {
                Some(weights) => (weights, ProfileOrigin::Captured),
                None => (UNIFORM_DAMAGE, ProfileOrigin::PyfaDefault),
            },
        };
        if !incoming_damage_weights
            .iter()
            .all(|weight| weight.is_finite() && *weight >= 0.0)
        {
            return Err(Issue::new(
                "invalid_damage_pattern",
                incoming_field,
                "Use finite nonnegative weights.",
                false,
            ));
        }
        let (target, target_origin) = match (self.target, saved.target) {
            (Some(target), _) => (target, ProfileOrigin::Request),
            (None, Some(target)) => (target, ProfileOrigin::Captured),
            (None, None) => (TargetProfile::default(), ProfileOrigin::PyfaDefault),
        };
        Ok(ResolvedCombatProfiles {
            incoming_damage_weights,
            incoming_damage_origin,
            target: target.check().map_err(Issue::from)?,
            target_origin,
        })
    }
}

#[derive(Deserialize)]
pub(super) struct Builtins {
    pub(super) damage: BTreeMap<i64, (String, [f64; 4])>,
    pub(super) targets: BTreeMap<i64, (String, TargetProfile)>,
}

pub(super) fn builtins() -> &'static Builtins {
    static DATA: OnceLock<Builtins> = OnceLock::new();
    // Generated by tools/pyfa/builtin_combat_profiles.py against the pinned release.
    DATA.get_or_init(|| {
        serde_json::from_str(include_str!("../pyfa_builtin_combat_profiles.json"))
            .expect("checked builtin Pyfa combat profiles")
    })
}

pub(super) fn builtin_incoming(id: i64) -> Option<[f64; 4]> {
    builtins().damage.get(&id).map(|(_, value)| *value)
}

pub(super) fn builtin_target(id: i64) -> Option<TargetProfile> {
    builtins().targets.get(&id).map(|(_, value)| *value)
}
