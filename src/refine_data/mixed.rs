//! Additional mixed-fit module families qualified against pinned Pyfa.
use super::{DRONE_DAMAGE_AMPLIFIER_II, ModuleRack, ModuleSupport};

pub(super) const MODULES: &[ModuleSupport] = &[
    ModuleSupport::new(1319, ModuleRack::Low, false, &[]), // Expanded Cargohold II
    ModuleSupport::new(1405, ModuleRack::Low, false, &[]), // Inertial Stabilizers II
    ModuleSupport::new(DRONE_DAMAGE_AMPLIFIER_II, ModuleRack::Low, false, &[]),
];
