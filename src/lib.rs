//! Native fitting evaluation for agents working with Pyfa.

mod catalog;
mod evaluation;
mod fit;
#[cfg(feature = "mcp-preview")]
pub mod preview;
#[cfg(feature = "refine-engine")]
mod refine_cargo;
#[cfg(feature = "refine-engine")]
#[doc(hidden)]
pub mod refine_data;
#[cfg(feature = "refine-engine")]
mod refine_drones;
#[cfg(feature = "refine-engine")]
mod refine_evaluation;
#[cfg(feature = "refine-engine")]
mod refine_resources;
#[cfg(feature = "refine-engine")]
mod refine_tank;

pub use catalog::{Build, Catalog, CatalogError, PYFA_BUILD};
pub use evaluation::{
    Damage, Evaluation, EvaluationEngine, EvaluationError, Evaluator, ResolvedModule, Resource,
};
pub use fit::{
    CapacitorTrace, CargoStack, DroneStack, FighterStack, Fit, FitBooster, FitImplant,
    ImplantSource, Module, ModuleState, Mutation, Pilot, Scenario, Slot, Spool, SpoolKind,
    SystemSecurity, TypeId,
};
#[cfg(feature = "refine-engine")]
pub use refine_evaluation::RefineEvaluator;
#[cfg(feature = "refine-engine")]
pub use refine_tank::{LayerValues, Resonance, ResonanceLayers, TankEvaluation};

/// Rufa's Cargo package version.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
