//! Native fitting evaluation for agents working with Pyfa.

mod catalog;
mod evaluation;
mod fit;
#[cfg(feature = "mcp-preview")]
pub mod preview;
#[cfg(feature = "refine-engine")]
#[doc(hidden)]
pub mod refine_data;
#[cfg(feature = "refine-engine")]
mod refine_evaluation;

pub use catalog::{Build, Catalog, CatalogError, PYFA_BUILD};
pub use evaluation::{
    Damage, Evaluation, EvaluationEngine, EvaluationError, Evaluator, ResolvedModule, Resource,
};
pub use fit::{
    CapacitorTrace, Fit, ImplantSource, Module, ModuleState, Mutation, Pilot, Scenario, Slot,
    Spool, SpoolKind, SystemSecurity, TypeId,
};
#[cfg(feature = "refine-engine")]
pub use refine_evaluation::RefineEvaluator;

/// Rufa's Cargo package version.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
