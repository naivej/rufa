//! Additional mixed-fit module families qualified against pinned Pyfa.
use super::{DRONE_DAMAGE_AMPLIFIER_II, ModRack, ModuleSupport};

pub(super) const MODULES: &[ModuleSupport] = &[
    ModuleSupport::new(1319, ModRack::Low, false, &[]), // Expanded Cargohold II
    ModuleSupport::new(1405, ModRack::Low, false, &[]), // Inertial Stabilizers II
    ModuleSupport::new(DRONE_DAMAGE_AMPLIFIER_II, ModRack::Low, false, &[]),
];
