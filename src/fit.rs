use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

pub type TypeId = u32;

/// A hull with its ordered fitting and carried equipment.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "mcp-preview", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Fit {
    pub ship_type_id: TypeId,
    #[serde(default)]
    pub modules: Vec<Module>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode_type_id: Option<TypeId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cargo: Vec<CargoStack>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub drones: Vec<DroneStack>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fighters: Vec<FighterStack>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub implants: Vec<FitImplant>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub boosters: Vec<FitBooster>,
}

impl Fit {
    #[cfg(feature = "mcp-preview")]
    pub(crate) fn from_modules(ship_type_id: TypeId, modules: Vec<Module>) -> Self {
        Self {
            ship_type_id,
            modules,
            mode_type_id: None,
            cargo: Vec::new(),
            drones: Vec::new(),
            fighters: Vec::new(),
            implants: Vec::new(),
            boosters: Vec::new(),
        }
    }

    pub(crate) fn unsupported_equipment(
        &self,
        allow_local_equipment: bool,
    ) -> Option<&'static str> {
        [
            (
                "mode_type_id",
                !allow_local_equipment && self.mode_type_id.is_some(),
            ),
            ("drones", !allow_local_equipment && !self.drones.is_empty()),
            ("fighters", !self.fighters.is_empty()),
            ("implants", !self.implants.is_empty()),
            ("boosters", !self.boosters.is_empty()),
            ("cargo", !allow_local_equipment && !self.cargo.is_empty()),
        ]
        .into_iter()
        .find_map(|(name, present)| present.then_some(name))
    }

    #[cfg(feature = "refine-engine")]
    pub(crate) fn unsupported_catalog_equipment(
        &self,
        allow_local_equipment: bool,
    ) -> Option<&'static str> {
        [
            (
                "mode_type_id",
                !allow_local_equipment && self.mode_type_id.is_some(),
            ),
            ("drones", !allow_local_equipment && !self.drones.is_empty()),
            (
                "fighters",
                !allow_local_equipment && !self.fighters.is_empty(),
            ),
            (
                "implants",
                !allow_local_equipment && !self.implants.is_empty(),
            ),
            ("boosters", !self.boosters.is_empty()),
            ("cargo", !allow_local_equipment && !self.cargo.is_empty()),
        ]
        .into_iter()
        .find_map(|(name, present)| present.then_some(name))
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "mcp-preview", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct CargoStack {
    pub type_id: TypeId,
    pub quantity: u32,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "mcp-preview", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct DroneStack {
    pub type_id: TypeId,
    pub quantity: u32,
    #[serde(default)]
    pub active_quantity: u32,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "mcp-preview", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct FighterStack {
    pub type_id: TypeId,
    pub quantity: u32,
    pub active: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "mcp-preview", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct FitImplant {
    pub type_id: TypeId,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active: Option<bool>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "mcp-preview", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct FitBooster {
    pub type_id: TypeId,
    pub active: bool,
    #[serde(default)]
    pub active_side_effect_ids: Vec<u32>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "mcp-preview", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Module {
    pub type_id: TypeId,
    pub charge_type_id: Option<TypeId>,
    /// Zero-based position within the rack. Omit to append.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slot_index: Option<u32>,
    /// Omit to use the highest supported state up to Active.
    pub state: Option<ModuleState>,
    /// Distance from source to recipient for a projected module.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub range_m: Option<f64>,
    /// Override the scenario spool option for this module.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spool: Option<Spool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mutation: Option<Mutation>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "mcp-preview", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Mutation {
    pub base_type_id: TypeId,
    pub mutaplasmid_type_id: TypeId,
    /// Absolute values indexed by dogma attribute ID.
    pub attribute_values: BTreeMap<u32, f64>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[cfg_attr(feature = "mcp-preview", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ModuleState {
    Offline,
    Online,
    Active,
    Overheated,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[cfg_attr(feature = "mcp-preview", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Slot {
    High,
    Med,
    Low,
    Rig,
    Subsystem,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "mcp-preview", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Pilot {
    pub default_skill_level: u8,
    pub skill_levels: BTreeMap<TypeId, u8>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Scenario {
    pub pilot: Pilot,
    pub factor_reload: bool,
    /// Incoming EM, thermal, kinetic and explosive damage weights.
    pub damage_pattern: [f64; 4],
    pub implant_source: ImplantSource,
    pub spool: Spool,
    pub system_security: SystemSecurity,
    /// Modules that apply an effect to this fit from an external source.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub projected_modules: Vec<Module>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capacitor_trace: Option<CapacitorTrace>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "mcp-preview", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct CapacitorTrace {
    pub starting_cap_gj: f64,
    pub through_s: f64,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ImplantSource {
    Fit,
    Character,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SystemSecurity {
    Hisec,
    Lowsec,
    Nullsec,
    Wspace,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "mcp-preview", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Spool {
    pub kind: SpoolKind,
    pub amount: f64,
    #[serde(default)]
    pub force: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "mcp-preview", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum SpoolKind {
    SpoolScale,
    CycleScale,
    Cycles,
    Time,
}
