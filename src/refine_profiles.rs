use serde::{Deserialize, Serialize};

use crate::{Damage, EvaluationError, TankEvaluation};

/// The target's resistance and physical properties. Null signature or HP
/// means unlimited, as for Pyfa's ideal target.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "mcp-preview", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct TargetProfile {
    /// Resistance fractions in EM, thermal, kinetic and explosive order.
    #[serde(default)]
    pub resistances: [f64; 4],
    #[serde(default)]
    pub speed_m_per_s: f64,
    pub signature_radius_m: Option<f64>,
    #[serde(default)]
    pub radius_m: f64,
    pub hp: Option<f64>,
}

impl TargetProfile {
    pub(crate) fn check(self) -> Result<Self, EvaluationError> {
        if !self
            .resistances
            .iter()
            .all(|&value| (0.0..=1.0).contains(&value))
        {
            return Err(EvaluationError::new(
                "invalid_target_profile",
                "metrics.profiles.target.resistances",
                "Supply four resistance fractions from 0 to 1 in EM, thermal, kinetic and explosive order.",
            ));
        }
        for (field, value) in [
            ("speed_m_per_s", Some(self.speed_m_per_s)),
            ("signature_radius_m", self.signature_radius_m),
            ("radius_m", Some(self.radius_m)),
            ("hp", self.hp),
        ] {
            if value.is_some_and(|value| !value.is_finite() || value < 0.0) {
                return Err(EvaluationError::new(
                    "invalid_target_profile",
                    format!("metrics.profiles.target.{field}"),
                    "Use a finite nonnegative value.",
                ));
            }
        }
        Ok(self)
    }

    #[cfg(feature = "mcp-preview")]
    pub(crate) fn refine_resists(
        self,
    ) -> Result<refine_core::stats::StatResistsLayer, EvaluationError> {
        let [em, thermal, kinetic, explosive] = self
            .check()?
            .resistances
            .map(refine_core::UnitInterval::from_f64_clamped);
        Ok(refine_core::stats::StatResistsLayer {
            em,
            thermal,
            kinetic,
            explosive,
        })
    }
}

#[derive(Clone, Debug, Serialize)]
#[cfg_attr(feature = "mcp-preview", derive(schemars::JsonSchema))]
pub struct ProfileEvaluation {
    pub tank: TankEvaluation,
    pub paper_dps: Damage,
    pub paper_volley_hp: Damage,
    pub dps_after_target_resists: Damage,
    pub volley_hp_after_target_resists: Damage,
}
