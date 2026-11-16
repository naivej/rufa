//! Native fitting evaluation for agents working with Pyfa.

mod catalog;
mod evaluation;
mod fit;

pub use catalog::{Build, Catalog, CatalogError, PYFA_BUILD};
pub use evaluation::{
    Damage, Evaluation, EvaluationEngine, EvaluationError, Evaluator, ResolvedModule, Resource,
};
pub use fit::{
    CapacitorTrace, Fit, ImplantSource, Module, ModuleState, Mutation, Pilot, Scenario, Slot,
    Spool, SpoolKind, SystemSecurity, TypeId,
};

/// Rufa's Cargo package version.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
