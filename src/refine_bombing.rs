//! Pyfa's Bombing table for a fitted EVE ship. Refine supplies the layer and signature measurements.

use crate::{
    CatalogError, EvaluationError, ModuleState, Resonance, TankEvaluation, TypeId, refine_data,
    refine_incoming_targeting::{self as targeting, ModuleProjections},
    refine_tank,
};
use refine_core::{FitId, SolOwned};
use rusqlite::Connection;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub(crate) const COVERAGE: &str = "Pyfa Bombing for the capacitor Kestrel, a bare or Small Shield Extender I Kestrel and a bare Dominix";
const GIANTS: [TypeId; 6] = [30848, 30870, 30871, 30872, 30873, 30874];
const CHANNELS: [(TypeId, &str, &str, &str); 4] = [
    (27920, "em", "Electron Bomb", "Purifier"),
    (27916, "thermal", "Scorch Bomb", "Nemesis"),
    (27912, "kinetic", "Concussion Bomb", "Manticore"),
    (27918, "explosive", "Shrapnel Bomb", "Hound"),
];

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, JsonSchema, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Space {
    #[default]
    Hisec,
    Wspace,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EnvironmentEffect {
    /// Red Giant class 1–6 (30848, 30870–30874) or Class 5 Pulsar (30868).
    pub type_id: TypeId,
    /// Online or offline. Only online rows affect the result.
    pub state: ModuleState,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Request {
    /// Use wspace for wormhole effects.
    #[serde(default)]
    pub security: Space,
    /// Ordered temporary effects. Supply up to two Red Giant rows or one Class 5 Pulsar.
    #[serde(default)]
    #[schemars(length(max = 2))]
    pub environment: Vec<EnvironmentEffect>,
    /// Optional comparison pattern for tank.ehp. Each Bombing column uses its own damage type.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub incoming_damage_weights: Option<[f64; 4]>,
}

impl Request {
    pub(crate) fn weights(&self) -> [f64; 4] {
        self.incoming_damage_weights.unwrap_or([25.; 4])
    }

    pub(crate) fn validate(&self) -> Result<(), EvaluationError> {
        let field = "metrics.environment";
        if self.environment.len() > 2 {
            return Err(EvaluationError::new(
                "resource_limit",
                field,
                "Supply at most two environment effects.",
            ));
        }
        if !self.environment.is_empty() && self.security != Space::Wspace {
            return Err(EvaluationError::new(
                "unsupported_bombing_environment",
                "metrics.security",
                "Use wspace with Red Giant or Class 5 Pulsar effects.",
            ));
        }
        for (index, effect) in self.environment.iter().enumerate() {
            if !matches!(effect.state, ModuleState::Online | ModuleState::Offline) {
                return Err(EvaluationError::new(
                    "unsupported_bombing_environment",
                    format!("{field}[{index}].state"),
                    "Use online or offline for a wormhole effect.",
                ));
            }
            if !(GIANTS.contains(&effect.type_id)
                || effect.type_id == refine_data::C5_PULSAR && self.environment.len() == 1)
            {
                return Err(EvaluationError::new(
                    "unsupported_bombing_environment",
                    format!("{field}[{index}].type_id"),
                    "Use Red Giant class 1–6 (30848 or 30870–30874) or one Class 5 Pulsar (30868) by itself.",
                ));
            }
        }
        let weights = self.weights();
        if !weights.iter().all(|w| w.is_finite() && *w >= 0.0) || !weights.iter().any(|w| *w > 0.0)
        {
            return Err(EvaluationError::new(
                "invalid_damage_pattern",
                "metrics.incoming_damage_weights",
                "Supply nonnegative finite EM, thermal, kinetic and explosive weights with at least one positive value.",
            ));
        }
        Ok(())
    }

    pub(crate) fn pulsar(&self) -> bool {
        self.environment.iter().any(|effect| {
            effect.type_id == refine_data::C5_PULSAR && effect.state == ModuleState::Online
        })
    }

    pub(crate) fn check_projections(
        &self,
        projections: &ModuleProjections,
    ) -> Result<(), EvaluationError> {
        if projections.iter().all(Option::is_none) {
            return Ok(());
        }
        if self.security == Space::Hisec
            && matches!(
                projections,
                [
                    Some(targeting::ModuleProjection {
                        type_id: targeting::PAINTER,
                        state: ModuleState::Active,
                        charge_type_id: None,
                        range_m: None | Some(targeting::RANGE_M),
                        cycles: None
                    }),
                    None,
                    None
                ]
            )
        {
            return Ok(());
        }
        Err(EvaluationError::new(
            "unsupported_bombing_projection",
            "revision",
            "Use the high-security capacitor Kestrel with one active Target Painter II at unset range or 10 km, or a revision without projections.",
        ))
    }
}

// Read these ten items once from the local evaluator's already verified database.
// They are UI inputs. No extra engine items, effects or scans are needed.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Catalog {
    columns: [(f64, f64); 4],
    multipliers: [f64; 6],
}

impl Catalog {
    pub(crate) fn load(db: &Connection) -> Result<Self, CatalogError> {
        let mut attrs = db.prepare(
            "SELECT sum(CASE WHEN attributeID IN (114,116,117,118) THEN value END),
                    max(CASE WHEN attributeID=552 THEN value END)
             FROM dgmtypeattribs WHERE typeID=?1 AND attributeID IN (114,116,117,118,552)",
        )?;
        let mut columns = [(0., 0.); 4];
        for ((type_id, ..), entry) in CHANNELS.into_iter().zip(&mut columns) {
            *entry = attrs.query_row([type_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        }
        let mut boost =
            db.prepare("SELECT value FROM dgmtypeattribs WHERE typeID=?1 AND attributeID=1488")?;
        let mut multipliers = [0.; 6];
        for (type_id, value) in GIANTS.into_iter().zip(&mut multipliers) {
            *value = boost.query_row([type_id], |r| r.get(0))?;
        }
        Ok(Self {
            columns,
            multipliers,
        })
    }
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct Evaluation {
    pub tank: TankEvaluation,
    pub signature_radius_m: f64,
    pub environment_damage_multiplier: f64,
    /// The ship's own projected Target Painter II, if any. An unset range applies at zero.
    pub painter: Option<Painter>,
    /// In Pyfa order, EM, thermal, kinetic and explosive.
    pub columns: [Column; 4],
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct Painter {
    pub type_id: TypeId,
    pub range_m: Option<u32>,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct Column {
    pub damage_type: &'static str,
    pub bomb_type_id: TypeId,
    pub bomb_name: &'static str,
    pub base_damage_hp: f64,
    pub signature_radius_m: f64,
    pub ship_ehp: f64,
    /// The ship in Pyfa's tooltip for Covert Ops I through V. Level zero names no ship.
    pub bomber: &'static str,
    pub levels: [Cell; 6],
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct Cell {
    pub covert_ops_level: u8,
    pub applied_damage_hp: f64,
    /// Unrounded EHP divided by applied damage.
    pub count: f64,
    /// Pyfa rounds up to the next tenth.
    pub display_count: f64,
}

#[derive(Clone, Debug)]
pub struct Fitted {
    catalog: Catalog,
    tank: TankEvaluation,
    signature_radius_m: f64,
    painter: Option<Painter>,
}

#[derive(Clone, Copy)]
pub(crate) struct Context {
    pub space: Space,
    pub pulsar: bool,
    pub projections: ModuleProjections,
    pub weights: [f64; 4],
}

pub(crate) fn measure(
    sol: &mut SolOwned,
    recipient: FitId,
    context: Context,
    catalog: Catalog,
) -> Result<Box<Fitted>, EvaluationError> {
    if context.projections[0].is_some() {
        targeting::apply_projections(sol, recipient, context.projections)?;
    }
    let error =
        |message: String| EvaluationError::new("refine_engine_error", "metrics.bombing", message);
    let mut ship = sol.get_fit(&recipient).map_err(|e| error(e.to_string()))?;
    if context.pulsar {
        crate::refine_environment::apply_pulsar(&mut ship)?;
    }
    let tank = refine_tank::measure(&mut ship, context.weights)?;
    let signature_radius_m = ship
        .stats()
        .get_stat_sig_radius()
        .map_err(|e| error(e.to_string()))?
        .into_f64();
    let painter = context.projections[0].map(|p| Painter {
        type_id: p.type_id,
        range_m: p.range_m,
    });
    Ok(Box::new(Fitted {
        catalog,
        tank,
        signature_radius_m,
        painter,
    }))
}

impl Fitted {
    pub(crate) fn table(&self, effects: &[EnvironmentEffect]) -> Evaluation {
        let mut multiplier = 1.0;
        for effect in effects {
            if effect.state == ModuleState::Online
                && let Some(i) = GIANTS.iter().position(|id| *id == effect.type_id)
            {
                multiplier *= self.catalog.multipliers[i];
            }
        }
        let hp = &self.tank.hp;
        let res = &self.tank.resonance;
        let columns = std::array::from_fn(|i| {
            let (bomb_type_id, damage_type, bomb_name, bomber) = CHANNELS[i];
            let (base_damage_hp, signature_radius_m) = self.catalog.columns[i];
            // BombingViewFull sums layers in this order, independently of the fit's damage pattern.
            let channel = |r: &Resonance| [r.em, r.thermal, r.kinetic, r.explosive][i];
            let ship_ehp = hp.hull / channel(&res.hull)
                + hp.armor / channel(&res.armor)
                + hp.shield / channel(&res.shield);
            let scale = signature_radius_m.min(self.signature_radius_m) / signature_radius_m;
            let levels = std::array::from_fn(|level| {
                let applied_damage_hp =
                    base_damage_hp * (1.0 + 0.05 * level as f64) * multiplier * scale;
                let count = ship_ehp / applied_damage_hp;
                Cell {
                    covert_ops_level: level as u8,
                    applied_damage_hp,
                    count,
                    display_count: (count * 10.).ceil() / 10.,
                }
            });
            Column {
                damage_type,
                bomb_type_id,
                bomb_name,
                base_damage_hp,
                signature_radius_m,
                ship_ehp,
                bomber,
                levels,
            }
        });
        Evaluation {
            tank: self.tank.clone(),
            signature_radius_m: self.signature_radius_m,
            environment_damage_multiplier: multiplier,
            painter: self.painter.clone(),
            columns,
        }
    }
}
