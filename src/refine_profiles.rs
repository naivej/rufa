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

// Refine computes the ship's tank for the chosen incoming pattern. The
// target layer affects only outgoing damage and can vary for every reader.
#[cfg(feature = "mcp-preview")]
pub(crate) struct Fitted {
    pub damage: refine_core::stats::StatDmg,
    pub tank: TankEvaluation,
    pub ship_geometry: Option<ShipGeometry>,
}

#[cfg(feature = "mcp-preview")]
impl Fitted {
    pub(crate) fn against(
        &self,
        target: refine_core::stats::StatResistsLayer,
    ) -> ProfileEvaluation {
        use crate::refine_evaluation::paper_damage;

        let resisted = self.damage.after_target_resists(target);
        ProfileEvaluation {
            tank: self.tank.clone(),
            paper_dps: paper_damage(&self.damage.dps),
            paper_volley_hp: paper_damage(&self.damage.volley),
            dps_after_target_resists: paper_damage(&resisted.dps),
            volley_hp_after_target_resists: paper_damage(&resisted.volley),
            ship_geometry: self.ship_geometry.clone(),
        }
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
    /// Physical values of the evaluated fit, independently of the selected target profile.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ship_geometry: Option<ShipGeometry>,
}

#[derive(Clone, Debug, Serialize)]
#[cfg_attr(feature = "mcp-preview", derive(schemars::JsonSchema))]
pub struct ShipGeometry {
    /// The fitted ship's maximum speed without a graph speed percentage.
    pub max_speed_m_per_s: f64,
    pub radius_m: f64,
    pub signature_radius_m: f64,
}

#[cfg(feature = "mcp-preview")]
impl ShipGeometry {
    pub(crate) fn measure(fit: &mut refine_core::Fit<'_>) -> Result<Self, EvaluationError> {
        use refine_core::ItemCommon;

        let error = |field, detail: String| {
            EvaluationError::new("ship_geometry_unavailable", field, detail)
        };
        let radius = fit
            .get_ship()
            .ok_or_else(|| error("fit.ship_type_id", "The evaluated fit has no ship.".into()))?
            .get_attr(&crate::refine_data::aid(162))
            .map_err(|cause| error("ship_geometry.radius_m", cause.to_string()))?;
        let mut stats = fit.stats();
        let max_speed = stats
            .get_stat_speed()
            .map_err(|cause| error("ship_geometry.max_speed_m_per_s", cause.to_string()))?;
        let signature = stats
            .get_stat_sig_radius()
            .map_err(|cause| error("ship_geometry.signature_radius_m", cause.to_string()))?;
        Ok(Self {
            max_speed_m_per_s: max_speed.into_f64(),
            radius_m: radius.modified.into_f64(),
            signature_radius_m: signature.into_f64(),
        })
    }
}
