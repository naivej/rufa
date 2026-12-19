//! Native fitting evaluation for agents working with Pyfa.

/// Presentation and input defaults for one Rufa session. This never changes
/// the host's locale, the Pyfa profile or the identifiers used by the engine.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Locale {
    #[default]
    En,
    ZhCn,
}

impl Locale {
    pub fn text<'a>(self, english: &'a str, chinese: &'a str) -> &'a str {
        match self {
            Self::En => english,
            Self::ZhCn => chinese,
        }
    }
}

#[cfg(feature = "refine-engine")]
mod capacitor_plot;
mod catalog;
mod evaluation;
mod fit;
#[cfg(feature = "mcp-preview")]
pub mod preview;
#[cfg(feature = "mcp-preview")]
mod refine_activation;
#[cfg(feature = "mcp-preview")]
mod refine_bay_survival;
#[cfg(feature = "mcp-preview")]
mod refine_bombing;
#[cfg(feature = "mcp-preview")]
mod refine_booster;
#[cfg(feature = "refine-engine")]
mod refine_breacher;
#[cfg(feature = "refine-engine")]
mod refine_cargo;
#[cfg(feature = "refine-engine")]
#[doc(hidden)]
pub mod refine_data;
#[cfg(feature = "refine-engine")]
mod refine_drones;
#[cfg(feature = "mcp-preview")]
mod refine_environment;
#[cfg(feature = "refine-engine")]
mod refine_evaluation;
#[cfg(feature = "mcp-preview")]
mod refine_fighter_damage;
#[cfg(feature = "refine-engine")]
mod refine_fighters;
#[cfg(feature = "mcp-preview")]
mod refine_fitted_ammunition;
#[cfg(feature = "refine-engine")]
mod refine_graph;
#[cfg(feature = "mcp-preview")]
mod refine_incoming_ecm;
#[cfg(feature = "mcp-preview")]
mod refine_incoming_targeting;
#[cfg(feature = "mcp-preview")]
mod refine_missile_graph;
#[cfg(feature = "refine-engine")]
mod refine_procurer;
#[cfg(feature = "mcp-preview")]
mod refine_profiles;
#[cfg(feature = "mcp-preview")]
mod refine_propulsion;
#[cfg(feature = "mcp-preview")]
mod refine_rack_heat;
#[cfg(feature = "mcp-preview")]
mod refine_report;
#[cfg(feature = "refine-engine")]
mod refine_resources;
#[cfg(feature = "refine-engine")]
mod refine_scenario;
#[cfg(feature = "refine-engine")]
mod refine_scrambler;
#[cfg(feature = "mcp-preview")]
mod refine_spool_graph;
#[cfg(feature = "mcp-preview")]
mod refine_structure_service;
#[cfg(feature = "mcp-preview")]
mod refine_structure_targeting;
#[cfg(feature = "refine-engine")]
mod refine_tank;
#[cfg(feature = "mcp-preview")]
mod refine_target_damage_graph;
#[cfg(feature = "refine-engine")]
mod refine_tengu;
#[cfg(feature = "mcp-preview")]
mod time_graph;
#[cfg(all(feature = "mcp-preview", unix))]
mod unix_files;

#[doc(hidden)]
pub use catalog::PYFA_ORACLE_SOURCE_SHA256;
pub use catalog::{Build, Catalog, CatalogError, PYFA_BUILD};
#[cfg(feature = "refine-engine")]
pub use evaluation::TacticalModeMetrics;
pub use evaluation::{
    BreacherMetrics, Damage, Evaluation, EvaluationEngine, EvaluationError, Evaluator,
    FighterSquadron, PropulsionMetrics, PropulsionModule, ResolvedModule, Resource,
    ShieldRechargeMetrics, SubsystemAttributes, TravelMetrics, WarpScramblerMetrics,
};
pub use fit::{
    CapacitorTrace, CargoStack, DroneStack, FighterStack, Fit, FitBooster, FitImplant,
    ImplantSource, Module, ModuleState, Mutation, Pilot, Scenario, Slot, Spool, SpoolKind,
    SystemSecurity, TypeId,
};
#[cfg(feature = "mcp-preview")]
pub use refine_booster::{
    BoosterCapacitor, BoosterEffectsEvaluation, BoosterTurretEvaluation, FittedBooster,
    FittedBoosterEvaluation, FittedBoosterSideEffect,
};
#[cfg(feature = "mcp-preview")]
pub use refine_environment::{C5PulsarEvaluation, EnvironmentSnapshot};
#[cfg(feature = "refine-engine")]
pub use refine_evaluation::RefineEvaluator;
#[cfg(feature = "mcp-preview")]
pub use refine_fighter_damage::{FighterRangeGraphEvaluation, FighterRangeGraphRequest};
#[cfg(feature = "mcp-preview")]
pub use refine_graph::{
    EcmBurstGraphEvaluation, EcmBurstGraphRequest, EcmBurstGraphSeries, EwarGraphEvaluation,
    EwarGraphRequest, EwarGraphSeries, LockGraphEvaluation, LockGraphRequest,
    MobilityGraphEvaluation, MobilityGraphRequest, MobilitySeries, WarpGraphEvaluation,
    WarpGraphRequest,
};
#[cfg(feature = "refine-engine")]
pub use refine_graph::{GraphAxis, GraphEvaluation, GraphRequest, GraphSeries};
#[cfg(feature = "mcp-preview")]
pub use refine_incoming_ecm::{IncomingEcmEvaluation, SensorType};
#[cfg(feature = "mcp-preview")]
pub use refine_incoming_targeting::IncomingTargetingEvaluation;
#[cfg(feature = "mcp-preview")]
pub use refine_missile_graph::{
    ApplicationProfileEvaluation, ApplicationProfileRequest, ApplicationProfileSeries,
    ApplicationTier, MissileGraphEvaluation, MissileGraphRequest, MissileTarget, MissileTargetAxis,
    MissileTargetGraphEvaluation, MissileTargetGraphRequest, MissileTimeGraphEvaluation,
    MissileTimeGraphRequest,
};
#[cfg(feature = "mcp-preview")]
pub use refine_profiles::{ProfileEvaluation, ShipGeometry, TargetProfile};
#[cfg(feature = "refine-engine")]
pub use refine_scenario::{CapacitorEvaluation, CapacitorOutcome, NosferatuCapacitor};
#[cfg(feature = "mcp-preview")]
pub use refine_spool_graph::{
    SpoolTimeEvaluation, SpoolTimeRequest, SpoolTimeSeries, SpoolTimeTarget,
};
#[cfg(feature = "refine-engine")]
pub use refine_tank::{LayerValues, Resonance, ResonanceLayers, TankEvaluation};
#[cfg(feature = "mcp-preview")]
pub use refine_target_damage_graph::{
    AttackerVector, DroneGraphMode, DroneGraphOptions, TargetDamageGraphEvaluation,
    TargetDamageGraphRequest, TargetDamagePoint, TargetDamageTurret,
};

/// Rufa's Cargo package version.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg(feature = "mcp-preview")]
mod live_abi;
