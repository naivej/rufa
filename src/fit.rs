use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

pub type TypeId = u32;

/// A hull and its ordered fitted modules.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Fit {
    pub ship_type_id: TypeId,
    #[serde(default)]
    pub modules: Vec<Module>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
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
#[serde(deny_unknown_fields)]
pub struct Spool {
    pub kind: SpoolKind,
    pub amount: f64,
    #[serde(default)]
    pub force: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SpoolKind {
    SpoolScale,
    CycleScale,
    Cycles,
    Time,
}
