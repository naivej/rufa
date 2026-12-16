use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use refine_core::{
    AddMode, FitId, ItemCommon, ItemId, ModuleState as RefineState, PValue, SecZone,
    SecZoneCorruption, SkillLevel, SolOwned, Spool, UnitInterval,
    stats::{StatCapBlcSrcKinds, StatCritOptions, StatOutRepItemKinds},
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use super::{
    Issue, Preview, Revision, content_hash, implementation,
    model::{ComparisonMetrics, Implementation, LOCAL_SETTINGS, PilotPreset, Settings},
    scheduler::ScheduledPilot,
};
use crate::{
    Damage, EvaluationError, FighterRangeGraphRequest, Fit, FitImplant, LayerValues, Module,
    ModuleState, ResonanceLayers, Slot, TypeId,
    refine_data::{
        ANCILLARY_REMOTE_SHIELD_BOOSTER, APPLICATION_T2_MODULES, BASILISK,
        CAPITAL_ARMOR_REPAIRER_I, EWAR_MODULES, FLEET_MODULES, KESTREL, MODULES, MOROS,
        MUTADAPTIVE_ARMOR_REPAIRER, ModuleSupport, NAVY_CAP_BOOSTER_200, NEUTRALIZER_II,
        REMOTE_CAPACITOR_TRANSMITTER, REMOTE_SHIELD_BOOSTER, SHIELD_COMMAND_BURST, SHIELD_MINDLINK,
        SIEGE_MODULE_I, SMALL_REMOTE_HULL_REPAIRER_I, SMALL_SHIELD_EXTENDER_I, VULTURE,
        WEBIFIER_II, ZARMAZD, aid,
        fleet_bursts::{generic_harmonizing_charge, harmonizing_score},
        item_id,
    },
    refine_evaluation::paper_damage,
    refine_fighter_damage::{self, FighterTarget},
    refine_fighters,
    refine_tank::{RepairLayer, effective_repair, hp_and_resonance},
};

pub(super) const MAX_SHIPS: usize = 6;
pub(super) const MAX_LINKS: usize = 8;
const MAX_SWAPS: usize = 4;
const MAX_PROJECTED_FITS: u32 = 20;
const MAX_RANGE_M: f64 = 300_000.0;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EvaluateFleet {
    pub workspace: u64,
    pub fleet: FleetScenario,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FleetScenario {
    pub ships: Vec<FleetShip>,
    #[serde(default)]
    pub links: Vec<FleetLink>,
    /// Each swap changes one fit revision in the base scenario.
    #[serde(default)]
    pub swaps: Vec<FleetSwap>,
}

/// A pinned Pyfa Remote Repairs average range curve for one Basilisk.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RemoteRepairGraphRequest {
    pub revision: u64,
    pub pilot: FleetPilot,
    /// One to 201 finite, strictly increasing surface distances, in metres, from 0 to 300000.
    pub ranges_m: Vec<f64>,
    /// Set true to ignore the source ship's lock range, or false to enforce it.
    pub ignore_lock_range: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EvaluateRemoteRepairGraph {
    pub workspace: u64,
    pub remote_repair_graph: RemoteRepairGraphRequest,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct RemoteRepairGraphValues {
    pub source_lock_range_m: f64,
    pub x_unit: &'static str,
    pub y_unit: &'static str,
    /// Ordered pairs of surface distance in metres and average shield HP/s.
    pub points: Vec<(f64, f64)>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct RemoteRepairGraphEvaluation {
    pub workspace: u64,
    pub implementation: Implementation,
    pub settings: Settings,
    pub request: RemoteRepairGraphRequest,
    pub graph: RemoteRepairGraphValues,
}

/// Shield repair graph sampled over time.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RemoteRepairTimeRequest {
    pub revision: u64,
    pub pilot: FleetPilot,
    pub series: RemoteRepairTimeSeries,
    /// Omit distance for full application; otherwise use 0 through 300000 metres.
    pub distance_m: Option<f64>,
    pub ignore_lock_range: bool,
    /// Ancillary modules reload when empty by default. Ordinary repairers ignore this control.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ancillary_reload: Option<bool>,
    /// Up to 201 strictly increasing marker times from 0 through 2500 seconds.
    #[serde(default)]
    pub samples_s: Vec<f64>,
    /// Optional ordered plot endpoints from 0 through 2500 seconds.
    pub plot_range_s: Option<[f64; 2]>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RemoteRepairTimeSeries {
    Rps,
    Total,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EvaluateRemoteRepairTimeGraph {
    pub workspace: u64,
    pub remote_repair_time_graph: RemoteRepairTimeRequest,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct RemoteRepairTimeValues {
    pub source_lock_range_m: f64,
    pub x_unit: &'static str,
    pub y_unit: &'static str,
    pub markers: Vec<(f64, f64)>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ancillary_reload: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plot: Option<Vec<(f64, f64)>>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct RemoteRepairTimeEvaluation {
    pub workspace: u64,
    pub implementation: Implementation,
    pub settings: Settings,
    pub request: RemoteRepairTimeRequest,
    pub graph: RemoteRepairTimeValues,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FleetShip {
    pub id: String,
    pub revision: u64,
    pub pilot: FleetPilot,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, JsonSchema)]
pub enum FleetPilot {
    #[serde(rename = "all_0")]
    All0,
    #[serde(rename = "all_5")]
    All5,
}

impl FleetPilot {
    fn level(self) -> u8 {
        match self {
            Self::All0 => 0,
            Self::All5 => 5,
        }
    }
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum FleetLink {
    /// Apply Firbolg attacks from a qualified Thanatos to a qualified Kestrel.
    FighterAttack {
        source: String,
        recipient: String,
        range_m: f64,
        target_speed_percent: f64,
        #[serde(default)]
        apply_target_resists: bool,
        /// Use Pyfa Factor Reload for the attacking Thanatos.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        factor_reload: bool,
        active: bool,
    },
    /// Apply a single Kestrel Stasis Webifier II to the named fitted Kestrel.
    StasisWeb {
        source: String,
        recipient: String,
        range_m: f64,
        active: bool,
    },
    /// Project stock Mutadaptive armor repair from a Zarmazd to the fitted Kestrel at 7,500 m.
    ArmorRepair {
        source: String,
        recipient: String,
        range_m: f64,
        active: bool,
        /// Total projected Zarmazds. Omit for one. Zero removes the projection and Pyfa caps it at 20.
        #[serde(
            default,
            deserialize_with = "supplied_amount",
            skip_serializing_if = "Option::is_none"
        )]
        #[schemars(with = "u32")]
        amount: Option<u32>,
    },
    /// Project one Small Remote Hull Repairer I between qualified All 5 Kestrels at 5,000 or 12,000 m.
    HullRepair {
        source: String,
        recipient: String,
        range_m: f64,
        active: bool,
    },
    ShieldRepair {
        source: String,
        recipient: String,
        /// Source-to-recipient distance in metres, inclusive range 0 to 300000.
        range_m: f64,
        active: bool,
    },
    /// Project only the Basilisk capacitor transmitter, in GJ/s.
    CapacitorTransfer {
        source: String,
        recipient: String,
        /// Source-to-recipient distance in metres, inclusive range 0 to 300000.
        range_m: f64,
        active: bool,
    },
    /// Apply one Medium Energy Neutralizer II from a Kestrel to the fitted Kestrel.
    EnergyNeutralizer {
        source: String,
        recipient: String,
        range_m: f64,
        active: bool,
    },
    /// Apply the Pyfa Shield Harmonizing preset to the fitted Kestrel recipient without a source ship.
    GenericCommandBoost {
        recipient: String,
        /// Pyfa Shield Harmonizing ship bonus per level, from 0 through 5.
        strength: u8,
        /// Include the preset's mindlink bonus. Defaults to false.
        #[serde(default)]
        mindlink: bool,
        /// Whether the preset applies to the recipient.
        active: bool,
    },
    CommandBoost {
        source: String,
        recipient: String,
        active: bool,
    },
}

fn supplied_amount<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<u32>, D::Error> {
    u32::deserialize(d).map(Some)
}

fn projected_fit_amount(amount: Option<u32>) -> u32 {
    amount.unwrap_or(1).min(MAX_PROJECTED_FITS)
}

impl FleetLink {
    fn endpoints(&self) -> (Option<&str>, &str) {
        match self {
            Self::FighterAttack {
                source, recipient, ..
            }
            | Self::ArmorRepair {
                source, recipient, ..
            }
            | Self::HullRepair {
                source, recipient, ..
            }
            | Self::ShieldRepair {
                source, recipient, ..
            }
            | Self::StasisWeb {
                source, recipient, ..
            }
            | Self::CapacitorTransfer {
                source, recipient, ..
            }
            | Self::EnergyNeutralizer {
                source, recipient, ..
            }
            | Self::CommandBoost {
                source, recipient, ..
            } => (Some(source), recipient),
            Self::GenericCommandBoost { recipient, .. } => (None, recipient),
        }
    }
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FleetSwap {
    pub ship_id: String,
    pub revision: u64,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct FleetEvaluation {
    pub workspace: u64,
    pub implementation: Implementation,
    pub settings: Settings,
    pub links: Vec<FleetLink>,
    /// Requested amounts that Pyfa removes or caps, indexed into links.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub projection_adjustments: Vec<ProjectionAdjustment>,
    pub variants: Vec<FleetVariant>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct ProjectionAdjustment {
    pub link_index: usize,
    pub requested_amount: u32,
    pub effective_amount: u32,
    pub reason: ProjectionAdjustmentReason,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProjectionAdjustmentReason {
    Removed,
    Capped,
}

fn projection_adjustments(links: &[FleetLink]) -> Vec<ProjectionAdjustment> {
    links
        .iter()
        .enumerate()
        .filter_map(|(link_index, link)| {
            let FleetLink::ArmorRepair {
                amount: Some(requested_amount),
                ..
            } = *link
            else {
                return None;
            };
            let reason = match requested_amount {
                0 => ProjectionAdjustmentReason::Removed,
                1..=MAX_PROJECTED_FITS => return None,
                _ => ProjectionAdjustmentReason::Capped,
            };
            Some(ProjectionAdjustment {
                link_index,
                requested_amount,
                effective_amount: projected_fit_amount(Some(requested_amount)),
                reason,
            })
        })
        .collect()
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum FleetVariant {
    Complete {
        swap: Option<FleetSwap>,
        ships: Vec<FleetShipResult>,
    },
    Failed {
        swap: Option<FleetSwap>,
        issue: Issue,
    },
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct FleetShipResult {
    #[serde(flatten)]
    pub ship: FleetShip,
    pub metrics: FleetMetrics,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct FleetMetrics {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outgoing_fighter_damage: Option<FleetFighterDamage>,
    /// Effective ship maximum speed after incoming webs, for the directed web workflow.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_speed_m_per_s: Option<f64>,
    pub hp: LayerValues<f64>,
    pub resonance: ResonanceLayers,
    pub paper_dps: Damage,
    /// Incoming repair in HP/s. The Zarmazd, Moros and Kestrel hull repair comparisons report
    /// Pyfa's displayed rate before recipient HP capacity and repair impedance.
    /// Range, spool, diminishing returns and recipient assistance blocks apply.
    pub remote_incoming_per_s: LayerValues<f64>,
    /// Incoming capacitor transfer in GJ/s. For the Moros, this includes the
    /// exact fitted capacitor impedance, including a tiny nonzero multiplier.
    pub remote_incoming_capacitor_gj_per_s: f64,
    /// Capacitor removed by incoming neutralizers, expressed as a nonnegative rate.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remote_capacitor_drain_gj_per_s: Option<f64>,
    pub remote_outgoing_per_s: RemoteOutgoing,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub siege: Option<SiegeAssistance>,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct SiegeAssistance {
    /// Fitted repair impedance. Pyfa's displayed incoming HP/s omits it.
    pub remote_repair_impedance: f64,
    /// Fitted assistance impedance. Capacitor transfer uses its own impedance.
    pub remote_assistance_impedance: f64,
    /// Fitted capacitor impedance applied to incoming capacitor transfer.
    pub remote_capacitor_impedance: f64,
    pub effective_local_armor_repair_hp_per_s: f64,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct FleetFighterDamage {
    /// Zero-based index of the recipient in this variant's ships.
    pub recipient_index: usize,
    pub source_lock_range_m: f64,
    pub target_signature_m: f64,
    pub target_speed_m_per_s: f64,
    pub applied_dps: f64,
    pub applied_volley_hp: f64,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub factor_reload: bool,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct RemoteOutgoing {
    #[serde(flatten)]
    pub repair: LayerValues<f64>,
    pub capacitor: f64,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct FleetEnvironment {
    pub coverage: &'static str,
    pub stasis_web_coverage: &'static str,
    pub energy_neutralizer_coverage: &'static str,
    pub fighter_attack_coverage: &'static str,
    pub settings: Settings,
    pub max_ships: usize,
    pub max_links: usize,
    pub max_swaps: usize,
    pub shield_repair_range_m_max: f64,
    pub incoming_repair_coverage: &'static str,
    pub remote_repair_graph_coverage: &'static str,
    pub remote_repair_graph_max_samples: usize,
    pub remote_repair_time_graph_coverage: &'static str,
    pub ancillary_repair_fit: ExampleFit,
    pub example_fits: [ExampleFit; 3],
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct ExampleFit {
    pub title: &'static str,
    pub fit: Fit,
}

pub(super) fn environment() -> FleetEnvironment {
    FleetEnvironment {
        coverage: "Basilisks can repair and transfer capacitor to Kestrels and other Basilisks. Each repair or transfer link applies one effect. To match a Pyfa fit projection with both Basilisk modules active, supply both links with the same active state and range. Vultures can boost qualified recipients and themselves. Use All 0 or All 5. For a fitted Kestrel, generic_command_boost applies the Pyfa Shield Harmonizing preset to that recipient without a source ship. Supply strength 0 through 5 and active. Mindlink defaults to false. The strongest Harmonizing effect applies when presets and fitted Vulture links overlap. The Vulture's Shield Extension remains independent.",
        settings: LOCAL_SETTINGS,
        stasis_web_coverage: "Register a typed Kestrel (602) with only one active or online Stasis Webifier II (527). Use a typed or EFT revision of the fitted Kestrel from fleet.example_fits as recipient. Use All 0 or All 5. A stasis_web link specifies source, recipient, active and range_m from 0 through 300000. Named ships in each qualified Kestrel variant report max_speed_m_per_s. Separate sources may web the same recipient.",
        energy_neutralizer_coverage: "Register a typed Kestrel (602) with only one active or online Medium Energy Neutralizer II (12267). Use the fitted Kestrel from fleet.example_fits as recipient. An energy_neutralizer link specifies source, recipient, active and range_m from 0 through 300000. Separate sources can target the same ship. Capacitor drain is reported independently of incoming capacitor transfer.",
        fighter_attack_coverage: "Use one fighter_attack link in a two-ship fleet. Register a typed Thanatos with Firbolg I, Firbolg II or Federation Navy Firbolg squadrons and All 5 as source. Use a bare Kestrel or one with a single online or offline Small Shield Extender I as recipient. Set the Kestrel pilot to All 0 or All 5. Set range_m from 0 through 500000, target_speed_percent from 0 through 100, and active. Optional apply_target_resists uses the target's shield resistances. Set factor_reload to true to include the attacker's reload in paper and applied DPS. The source's outgoing_fighter_damage shows applied DPS and volley.",
        max_ships: MAX_SHIPS,
        max_links: MAX_LINKS,
        max_swaps: MAX_SWAPS,
        shield_repair_range_m_max: MAX_RANGE_M,
        incoming_repair_coverage: "At All 5, register a Zarmazd (49713) with only a Heavy Mutadaptive Remote Armor Repairer I (49770) and use the fitted Kestrel example. Set the repairer's spool to kind spool_scale, amount 0 or 1. Use one armor_repair link at 7500 m. For the fitted Basilisk example and a Moros (19724) with Siege Module I (20280) online or active, optionally fit one active Capital Armor Repairer I (20701) on the Moros. Use shield_repair and capacitor_transfer links at 5000 m. For hull repair, register a Kestrel (602) with only one active or online Small Remote Hull Repairer I (27932) in the first high slot. Use All 5 for the source and one or two fitted Kestrel examples. Supply at most one hull_repair link at 5000 or 12000 m. For these comparisons, remote_incoming_per_s shows Pyfa's displayed HP/s before recipient HP capacity and repair impedance. The Moros capacitor result includes its exact capacitor impedance. The siege result exposes all three fitted impedance values. Set armor_repair.amount to the total projected fit count. Omit for one. Set active=false to disable the projection, or amount=0 to remove it. The maximum is 20. See projection_adjustments for removals and capped amounts.",
        remote_repair_graph_coverage: "Active Basilisk example with All 0 or All 5. Average shield HP/s from 0 to 300000 m with an explicit lock range option.",
        remote_repair_graph_max_samples: 201,
        remote_repair_time_graph_coverage: "Use the ordinary Basilisk example or register fleet.ancillary_repair_fit. Use All 0 or All 5 and set the repairer active or online. Supply up to 201 marker times, a step plot, or both, from 0 through 2500 seconds. Optional distance is 0 through 300000 metres. Ancillary reload defaults on.",
        ancillary_repair_fit: ExampleFit {
            title: "Basilisk ancillary repair",
            fit: Fit::from_modules(
                BASILISK,
                vec![Module {
                    type_id: ANCILLARY_REMOTE_SHIELD_BOOSTER,
                    charge_type_id: Some(NAVY_CAP_BOOSTER_200),
                    slot_index: Some(0),
                    state: Some(ModuleState::Active),
                    range_m: None,
                    spool: None,
                    mutation: None,
                }],
            ),
        },
        example_fits: [
            example_fit("Kestrel", KESTREL),
            example_fit("Basilisk", BASILISK),
            example_fit("Vulture", VULTURE),
        ],
    }
}

fn example_fit(title: &'static str, hull: TypeId) -> ExampleFit {
    let mut fit = Fit::from_modules(
        hull,
        equipment(hull)
            .iter()
            .map(|&(type_id, charge_type_id)| Module {
                type_id,
                charge_type_id,
                slot_index: None,
                state: None,
                range_m: None,
                spool: None,
                mutation: None,
            })
            .collect(),
    );
    if hull == VULTURE {
        fit.implants.push(FitImplant {
            type_id: SHIELD_MINDLINK,
            active: Some(true),
        });
    }
    ExampleFit { title, fit }
}

fn equipment(hull: TypeId) -> &'static [(TypeId, Option<TypeId>)] {
    match hull {
        KESTREL => &[
            (499, Some(210)),
            (499, Some(210)),
            (499, Some(210)),
            (499, Some(210)),
            (439, None),
            (399, None),
            (1195, None),
            (377, None),
            (12274, None),
            (2046, None),
        ],
        BASILISK => &[
            (REMOTE_SHIELD_BOOSTER, None),
            (REMOTE_CAPACITOR_TRANSMITTER, None),
        ],
        ZARMAZD => &[(MUTADAPTIVE_ARMOR_REPAIRER, None)],
        MOROS => &[(SIEGE_MODULE_I, None)],
        VULTURE => &[
            (SHIELD_COMMAND_BURST, Some(42695)),
            (SHIELD_COMMAND_BURST, Some(42696)),
        ],
        _ => &[],
    }
}

pub(super) fn module_support(id: TypeId) -> Option<&'static ModuleSupport> {
    MODULES
        .iter()
        .chain(FLEET_MODULES)
        .chain(APPLICATION_T2_MODULES)
        .chain(EWAR_MODULES)
        .chain(crate::refine_data::CAPACITOR_SCHEDULE_MODULES)
        .find(|module| module.id == id)
}

pub(super) fn normalize_fit(mut fit: Fit) -> Result<Fit, Issue> {
    let expected = if fit.ship_type_id == MOROS && fit.modules.len() == 2 {
        &[(SIEGE_MODULE_I, None), (CAPITAL_ARMOR_REPAIRER_I, None)]
    } else if is_hull_repair_source(&fit) {
        &[(SMALL_REMOTE_HULL_REPAIRER_I, None)]
    } else {
        equipment(fit.ship_type_id)
    };
    let invalid = |field| {
        Issue::new(
            "unsupported_fleet_fit",
            field,
            "Use a qualified fleet fit from describe_environment.",
            false,
        )
    };
    if expected.is_empty() {
        return Err(invalid("fit.ship_type_id"));
    }
    if fit.mode_type_id.is_some()
        || !fit.cargo.is_empty()
        || !fit.drones.is_empty()
        || !fit.fighters.is_empty()
        || !fit.boosters.is_empty()
    {
        return Err(invalid("fit"));
    }
    match fit.implants.as_mut_slice() {
        [implant] if fit.ship_type_id == VULTURE && implant.type_id == SHIELD_MINDLINK => {
            implant.active.get_or_insert(true);
        }
        [] => {}
        _ => return Err(invalid("fit.implants")),
    }
    if fit.modules.len() != expected.len() {
        return Err(invalid("fit.modules"));
    }
    let mut next = [0; 3];
    for module in &mut fit.modules {
        let support = module_support(module.type_id).ok_or_else(|| invalid("fit.modules"))?;
        let rack = support.slot() as usize;
        let index = module.slot_index.unwrap_or(next[rack]);
        if index >= 10 {
            return Err(invalid("fit.modules"));
        }
        module.slot_index = Some(index);
        next[rack] = next[rack].max(index + 1);
        let default = support.default_state();
        let state = *module.state.get_or_insert(default);
        let inactive_repair = matches!(
            module.type_id,
            REMOTE_SHIELD_BOOSTER
                | SMALL_REMOTE_HULL_REPAIRER_I
                | REMOTE_CAPACITOR_TRANSMITTER
                | SHIELD_COMMAND_BURST
                | SIEGE_MODULE_I
        ) && state == ModuleState::Online;
        if (!inactive_repair && state != default)
            || module.range_m.is_some()
            || module.spool.is_some_and(|spool| {
                fit.ship_type_id != ZARMAZD
                    || spool.kind != crate::SpoolKind::SpoolScale
                    || !matches!(spool.amount, 0.0 | 1.0)
                    || spool.force
            })
            || module.mutation.is_some()
        {
            return Err(invalid("fit.modules"));
        }
    }
    fit.modules.sort_by_key(|module| {
        (
            module_support(module.type_id).unwrap().slot(),
            module.slot_index,
        )
    });
    let mut next = [0; 3];
    for (module, &(type_id, charge)) in fit.modules.iter().zip(expected) {
        let rack = module_support(type_id).unwrap().slot() as usize;
        if module.type_id != type_id
            || module.charge_type_id != charge
            || module.slot_index != Some(next[rack])
        {
            return Err(invalid("fit.modules"));
        }
        next[rack] += 1;
    }
    Ok(fit)
}

pub(super) fn normalize_ecm_damps(fit: Fit) -> Result<Fit, Issue> {
    let mut shape = fit.clone();
    let mut damps = Vec::new();
    let mut online_tank = Vec::new();
    for (index, m) in shape.modules.iter_mut().enumerate() {
        if matches!(m.type_id, 439 | 399) && m.state == Some(ModuleState::Online) {
            online_tank.push(m.type_id);
            m.state = Some(ModuleState::Active);
        }
        if m.type_id != 1969 {
            continue;
        }
        let slot = m.slot_index.ok_or_else(|| {
            Issue::new(
                "unsupported_graph_fit",
                format!("fit.modules[{index}].slot_index"),
                "Set the dampener mid slot to 2 or 3.",
                false,
            )
        })?;
        if m.charge_type_id != Some(29013)
            || !matches!(
                m.state.unwrap_or(ModuleState::Active),
                ModuleState::Active | ModuleState::Online
            )
            || !matches!(slot, 2 | 3)
        {
            return Err(Issue::new(
                "unsupported_graph_fit",
                format!("fit.modules[{index}]"),
                "Use an active or online dampener with scan resolution script 29013 in mid slot 2 or 3.",
                false,
            ));
        }
        let original = m.clone();
        damps.push((slot, original));
        m.type_id = if slot == 2 { 1195 } else { 377 };
        m.charge_type_id = None;
        m.state = Some(ModuleState::Online);
    }
    let mut normalized = normalize_fit(shape)?;
    for m in &mut normalized.modules {
        if online_tank.contains(&m.type_id) {
            m.state = Some(ModuleState::Online);
        }
        if let Some((_, original)) = damps
            .iter()
            .find(|(slot, _)| m.slot_index == Some(*slot) && matches!(m.type_id, 1195 | 377))
        {
            *m = original.clone();
            m.state = Some(m.state.unwrap_or(ModuleState::Active));
        }
    }
    Ok(normalized)
}

pub(super) fn has_ancillary_repair(fit: &Fit) -> bool {
    fit.modules
        .iter()
        .any(|module| module.type_id == ANCILLARY_REMOTE_SHIELD_BOOSTER)
}

pub(super) fn normalize_missile_web(fit: Fit) -> Result<Fit, Issue> {
    let (baseline, _) = crate::refine_missile_graph::missile_web_baseline(&fit)
        .map_err(Issue::from)?
        .expect("called for a web fit");
    let mut normalized = normalize_fit(baseline)?;
    let module = normalized
        .modules
        .iter_mut()
        .find(|module| module.type_id == 1195 && module.slot_index == Some(2))
        .expect("qualified Kestrel capacitor recharger");
    module.type_id = WEBIFIER_II;
    module.state = Some(ModuleState::Active);
    Ok(normalized)
}

pub(super) fn normalize_ancillary_repair(mut fit: Fit) -> Result<Fit, Issue> {
    let invalid = |field: &str, detail| Issue::new("unsupported_graph_fit", field, detail, false);
    if fit.ship_type_id != BASILISK || fit.modules.len() != 1 || !has_ancillary_repair(&fit) {
        return Err(invalid(
            "fit.modules",
            "Use a Basilisk with only one Large Ancillary Remote Shield Booster.",
        ));
    }
    if let Some(field) = fit.unsupported_equipment(false) {
        return Err(invalid(
            &format!("fit.{field}"),
            "Remove extra equipment from the ancillary repair graph fit.",
        ));
    }
    let module = &mut fit.modules[0];
    if module.charge_type_id != Some(NAVY_CAP_BOOSTER_200) {
        return Err(invalid(
            "fit.modules[0].charge_type_id",
            "Load Navy Cap Booster 200 (31998).",
        ));
    }
    let state = module.state.unwrap_or(ModuleState::Active);
    if !matches!(state, ModuleState::Active | ModuleState::Online) {
        return Err(invalid(
            "fit.modules[0].state",
            "Set the ancillary repairer to active or online.",
        ));
    }
    if module.slot_index.is_some_and(|index| index != 0)
        || module.range_m.is_some()
        || module.spool.is_some()
        || module.mutation.is_some()
    {
        return Err(invalid(
            "fit.modules[0]",
            "Use the first high slot without a range, spool, or mutation. Supply distance on the graph request.",
        ));
    }
    module.slot_index = Some(0);
    module.state = Some(state);
    Ok(fit)
}

#[derive(Clone, Copy, Serialize)]
enum Link {
    Fighter {
        source: usize,
        recipient: usize,
        range_m: f64,
        target_speed_percent: f64,
        apply_target_resists: bool,
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        factor_reload: bool,
        active: bool,
    },
    Web {
        source: usize,
        recipient: usize,
        range_m: f64,
    },
    Repair {
        source: usize,
        recipient: usize,
        range_m: f64,
        amount: u32,
    },
    Transfer {
        source: usize,
        recipient: usize,
        range_m: f64,
    },
    Neutralizer {
        source: usize,
        recipient: usize,
        range_m: f64,
    },
    GenericBoost {
        recipient: usize,
        score: u8,
    },
    Boost {
        source: usize,
        recipient: usize,
    },
}

fn link_issue(index: usize, detail: &str) -> Issue {
    Issue::new(
        "unsupported_fleet_link",
        format!("fleet.links[{index}]"),
        detail,
        false,
    )
}

impl FleetScenario {
    fn check_request(&self) -> Result<Vec<(Option<usize>, usize)>, Issue> {
        super::check_length("fleet.ships", self.ships.len(), MAX_SHIPS)?;
        for (field, actual, limit) in [
            ("fleet.links", self.links.len(), MAX_LINKS),
            ("fleet.swaps", self.swaps.len(), MAX_SWAPS),
        ] {
            if actual > limit {
                super::check_length(field, actual, limit)?;
            }
        }
        let mut ids = BTreeSet::new();
        for (index, ship) in self.ships.iter().enumerate() {
            if ship.id.is_empty()
                || ship.id.len() > 48
                || !ship
                    .id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
                || !ids.insert(ship.id.as_str())
            {
                return Err(Issue::new(
                    "invalid_ship_id",
                    format!("fleet.ships[{index}].id"),
                    "Use a unique ship ID of 1 to 48 letters, numbers, underscores or hyphens.",
                    false,
                ));
            }
        }
        let index_of = |name: &str| self.ships.iter().position(|ship| ship.id == name);
        for (index, swap) in self.swaps.iter().enumerate() {
            if index_of(&swap.ship_id).is_none() {
                return Err(Issue::new(
                    "unknown_ship",
                    format!("fleet.swaps[{index}].ship_id"),
                    "Choose a ship ID from the base scenario.",
                    false,
                ));
            }
        }
        self.links
            .iter()
            .enumerate()
            .map(|(index, link)| {
                let (source, recipient) = link.endpoints();
                let (source, recipient) = (source.map(index_of), index_of(recipient));
                match (source, recipient) {
                    (None, Some(to)) => Ok((None, to)),
                    (Some(Some(from)), Some(to)) if from != to => Ok((Some(from), to)),
                    (None, None) => {
                        Err(link_issue(index, "Choose a recipient ID from fleet.ships."))
                    }
                    _ => Err(link_issue(
                        index,
                        "Choose two distinct ship IDs from fleet.ships.",
                    )),
                }
            })
            .collect()
    }
}

fn resolve_links(
    links: &[FleetLink],
    endpoints: &[(Option<usize>, usize)],
    fits: &[Arc<Fit>],
    levels: &[u8],
) -> Result<Vec<Link>, Issue> {
    let hull_repair_sources = fits.iter().filter(|fit| is_hull_repair_source(fit)).count();
    if hull_repair_sources > 0
        && (hull_repair_sources != 1
            || !matches!(fits.len(), 2 | 3)
            || levels.iter().any(|&level| level != 5)
            || fits
                .iter()
                .any(|fit| !is_hull_repair_source(fit) && !is_fitted_kestrel(fit)))
    {
        return Err(Issue::new(
            "unsupported_fleet_fit",
            "fleet.ships",
            "Use one Kestrel with a Small Remote Hull Repairer I and one or two fitted Kestrels, all at All 5.",
            false,
        ));
    }
    if fits
        .iter()
        .any(|fit| matches!(fit.ship_type_id, MOROS | ZARMAZD))
    {
        let qualified_pair = fits.len() == 2
            && levels == [5, 5]
            && (fits.iter().any(|fit| fit.ship_type_id == MOROS)
                && fits.iter().any(|fit| fit.ship_type_id == BASILISK)
                || fits.iter().any(|fit| fit.ship_type_id == ZARMAZD)
                    && fits.iter().any(|fit| is_fitted_kestrel(fit)));
        if !qualified_pair {
            return Err(Issue::new(
                "unsupported_fleet_fit",
                "fleet.ships",
                "Use the fitted Kestrel and Zarmazd or the Basilisk and Moros comparison pair with both pilots at All 5.",
                false,
            ));
        }
    }
    let mut repair_pairs = BTreeSet::new();
    let mut boost_pairs = BTreeSet::new();
    let mut transfer_pairs = BTreeSet::new();
    let mut web_pairs = BTreeSet::new();
    let mut neutralizer_pairs = BTreeSet::new();
    let mut resolved = Vec::new();
    let mut generic_boosts = BTreeMap::<usize, u8>::new();
    for (index, (link, &(source, recipient))) in links.iter().zip(endpoints).enumerate() {
        if hull_repair_sources > 0 && !matches!(link, FleetLink::HullRepair { .. }) {
            return Err(link_issue(
                index,
                "Use only a hull_repair link in this comparison.",
            ));
        }
        if let FleetLink::GenericCommandBoost {
            strength,
            mindlink,
            active,
            ..
        } = *link
        {
            if strength > 5 || !is_fitted_kestrel(&fits[recipient]) {
                return Err(link_issue(
                    index,
                    "Use a fitted Kestrel recipient and a Shield Harmonizing strength from 0 through 5.",
                ));
            }
            if active {
                let score = harmonizing_score(strength, mindlink);
                let strongest = generic_boosts.entry(recipient).or_insert(score);
                *strongest = (*strongest).max(score);
            }
            continue;
        }
        let source = source.expect("directed link has a source");
        let (from, to) = (fits[source].ship_type_id, fits[recipient].ship_type_id);
        match *link {
            FleetLink::FighterAttack {
                range_m,
                target_speed_percent,
                apply_target_resists,
                factor_reload,
                active,
                ..
            } => {
                if links.len() != 1
                    || fits.len() != 2
                    || from != refine_fighters::THANATOS
                    || !is_fighter_recipient(&fits[recipient])
                {
                    return Err(link_issue(
                        index,
                        "Use one fighter attack link from a Thanatos to a qualified Kestrel in a two-ship fleet.",
                    ));
                }
                if levels[source] != 5 {
                    return Err(link_issue(
                        index,
                        "Use All 5 for the Thanatos fighter attack source.",
                    ));
                }
                if !(0.0..=refine_fighter_damage::MAX_RANGE_M).contains(&range_m) {
                    return Err(link_issue(index, "Use a range from 0 to 500000 metres."));
                }
                if !(0.0..=100.0).contains(&target_speed_percent) {
                    return Err(link_issue(
                        index,
                        "Use a target speed percentage from 0 through 100.",
                    ));
                }
                resolved.push(Link::Fighter {
                    source,
                    recipient,
                    range_m,
                    target_speed_percent,
                    apply_target_resists,
                    factor_reload,
                    active,
                });
            }
            FleetLink::StasisWeb {
                range_m, active, ..
            } => {
                if !is_web_source(&fits[source]) || !is_fitted_kestrel(&fits[recipient]) {
                    return Err(link_issue(
                        index,
                        "Choose a one-web Kestrel as source and the fitted Kestrel as recipient.",
                    ));
                }
                if !web_pairs.insert((source, recipient)) {
                    return Err(link_issue(index, "Use one web link per ordered ship pair."));
                }
                if !range_m.is_finite() || !(0.0..=MAX_RANGE_M).contains(&range_m) {
                    return Err(link_issue(index, "Use a range from 0 to 300000 metres."));
                }
                if active {
                    resolved.push(Link::Web {
                        source,
                        recipient,
                        range_m,
                    });
                }
            }
            FleetLink::ArmorRepair {
                range_m,
                active,
                amount,
                ..
            } => {
                if from != ZARMAZD
                    || !is_fitted_kestrel(&fits[recipient])
                    || range_m != 7500.0
                    || !repair_pairs.insert((source, recipient))
                {
                    return Err(link_issue(
                        index,
                        "Use one Zarmazd-to-Kestrel armor repair link at 7500 metres.",
                    ));
                }
                let amount = projected_fit_amount(amount);
                if active && amount > 0 {
                    resolved.push(Link::Repair {
                        source,
                        recipient,
                        range_m,
                        amount,
                    });
                }
            }
            FleetLink::HullRepair {
                range_m, active, ..
            } => {
                if !is_hull_repair_source(&fits[source])
                    || !is_fitted_kestrel(&fits[recipient])
                    || !matches!(range_m, 5000.0 | 12000.0)
                    || index != 0
                {
                    return Err(link_issue(
                        index,
                        "Use one hull repair link from the repairer Kestrel to a fitted Kestrel at 5000 or 12000 metres.",
                    ));
                }
                if active {
                    resolved.push(Link::Repair {
                        source,
                        recipient,
                        range_m,
                        amount: 1,
                    });
                }
            }
            FleetLink::ShieldRepair {
                range_m, active, ..
            } => {
                if from != BASILISK
                    || !matches!(to, KESTREL | BASILISK | MOROS)
                    || to == MOROS && range_m != 5000.0
                    || is_neutralizer_source(&fits[recipient])
                    || !repair_pairs.insert((source, recipient))
                {
                    return Err(link_issue(
                        index,
                        "Use one Basilisk shield repair link per Kestrel or Basilisk recipient, or one to a Moros at 5000 metres.",
                    ));
                }
                if !range_m.is_finite() || !(0.0..=MAX_RANGE_M).contains(&range_m) {
                    return Err(link_issue(index, "Use a range from 0 to 300000 metres."));
                }
                if active {
                    resolved.push(Link::Repair {
                        source,
                        recipient,
                        range_m,
                        amount: 1,
                    });
                }
            }
            FleetLink::CapacitorTransfer {
                range_m, active, ..
            } => {
                if from != BASILISK
                    || !matches!(to, KESTREL | BASILISK | MOROS)
                    || to == MOROS && range_m != 5000.0
                    || is_neutralizer_source(&fits[recipient])
                    || !transfer_pairs.insert((source, recipient))
                {
                    return Err(link_issue(
                        index,
                        "Use one capacitor transfer link per Basilisk-to-Kestrel or Basilisk-to-Basilisk pair.",
                    ));
                }
                if !range_m.is_finite() || !(0.0..=MAX_RANGE_M).contains(&range_m) {
                    return Err(link_issue(index, "Use a range from 0 to 300000 metres."));
                }
                if active {
                    resolved.push(Link::Transfer {
                        source,
                        recipient,
                        range_m,
                    });
                }
            }
            FleetLink::EnergyNeutralizer {
                range_m, active, ..
            } => {
                if !is_neutralizer_source(&fits[source]) || !is_fitted_kestrel(&fits[recipient]) {
                    return Err(link_issue(
                        index,
                        "Choose a one-neutralizer Kestrel as source and the fitted Kestrel as recipient.",
                    ));
                }
                if !neutralizer_pairs.insert((source, recipient)) {
                    return Err(link_issue(
                        index,
                        "Use one neutralizer link per ordered ship pair.",
                    ));
                }
                if !range_m.is_finite() || !(0.0..=MAX_RANGE_M).contains(&range_m) {
                    return Err(link_issue(index, "Use a range from 0 to 300000 metres."));
                }
                if active {
                    resolved.push(Link::Neutralizer {
                        source,
                        recipient,
                        range_m,
                    });
                }
            }
            FleetLink::GenericCommandBoost { .. } => unreachable!("handled above"),
            FleetLink::CommandBoost { active, .. } => {
                if from != VULTURE
                    || is_neutralizer_source(&fits[recipient])
                    || !boost_pairs.insert((source, recipient))
                {
                    return Err(link_issue(
                        index,
                        "Use one command link per Vulture and recipient pair.",
                    ));
                }
                if active {
                    resolved.push(Link::Boost { source, recipient });
                }
            }
        }
    }
    resolved.extend(
        generic_boosts
            .into_iter()
            .map(|(recipient, score)| Link::GenericBoost { recipient, score }),
    );
    Ok(resolved)
}

struct FleetFit {
    fit: Arc<Fit>,
    key: [u8; 32],
}

fn is_web_source(fit: &Fit) -> bool {
    fit.ship_type_id == KESTREL
        && matches!(fit.modules.as_slice(), [module] if module.type_id == WEBIFIER_II)
}

fn is_neutralizer_source(fit: &Fit) -> bool {
    fit.ship_type_id == KESTREL
        && matches!(fit.modules.as_slice(), [module] if module.type_id == NEUTRALIZER_II)
}

fn is_hull_repair_source(fit: &Fit) -> bool {
    fit.ship_type_id == KESTREL
        && matches!(fit.modules.as_slice(), [module] if module.type_id == SMALL_REMOTE_HULL_REPAIRER_I)
}

pub(super) fn is_fitted_kestrel(fit: &Fit) -> bool {
    fit.ship_type_id == KESTREL && fit.modules.len() == equipment(KESTREL).len()
}

fn is_fighter_recipient(fit: &Fit) -> bool {
    fit.ship_type_id == KESTREL
        && fit.unsupported_equipment(false).is_none()
        && match fit.modules.as_slice() {
            [] => true,
            [module] => {
                module.type_id == SMALL_SHIELD_EXTENDER_I
                    && matches!(
                        module.state,
                        Some(ModuleState::Online | ModuleState::Offline)
                    )
                    && module
                        .slot_index
                        .is_none_or(|index| (index as usize) < racks(KESTREL)[Slot::Med as usize].1)
                    && module.charge_type_id.is_none()
                    && module.range_m.is_none()
                    && module.spool.is_none()
                    && module.mutation.is_none()
            }
            _ => false,
        }
}

pub(super) fn supports_fighter_recipient(revision: &Revision) -> bool {
    !revision.has_captured_context() && is_fighter_recipient(&revision.fit)
}

fn normalize_projection_source(
    mut fit: Fit,
    equipment_issue: &str,
    module_issue: &str,
) -> Result<Fit, Issue> {
    let invalid = |field, detail| Issue::new("unsupported_fleet_fit", field, detail, false);
    if let Some(field) = fit.unsupported_equipment(false) {
        return Err(invalid(format!("fit.{field}"), equipment_issue));
    }
    let module = &mut fit.modules[0];
    let state = module.state.unwrap_or(ModuleState::Active);
    let unsupported = [
        (
            "state",
            !matches!(state, ModuleState::Active | ModuleState::Online),
        ),
        (
            "slot_index",
            module.slot_index.is_some_and(|slot| slot != 0),
        ),
        ("charge_type_id", module.charge_type_id.is_some()),
        ("range_m", module.range_m.is_some()),
        ("spool", module.spool.is_some()),
        ("mutation", module.mutation.is_some()),
    ];
    if let Some((field, _)) = unsupported.into_iter().find(|(_, present)| *present) {
        return Err(invalid(format!("fit.modules[0].{field}"), module_issue));
    }
    module.slot_index = Some(0);
    module.state = Some(state);
    Ok(fit)
}

impl FleetFit {
    fn resolve_fighter_damage(revision: &super::Revision) -> Result<Self, Issue> {
        let fit = &revision.fit;
        if supports_fighter_recipient(revision) {
            return Ok(Self {
                key: revision.content_hash,
                fit: Arc::clone(fit),
            });
        }
        if !matches!(&revision.source, super::RevisionSource::Typed) {
            return Err(Issue::new(
                "unsupported_fleet_fit",
                "revision",
                "Use a typed Thanatos source and a local Kestrel recipient with no modules or one Small Shield Extender I. Captured profiles are outside this scope.",
                false,
            ));
        }
        if let Some((field, detail)) = refine_fighters::fit_shape_issue(fit) {
            return Err(Issue::new("unsupported_fleet_fit", field, detail, false));
        }
        Ok(Self {
            key: revision.content_hash,
            fit: Arc::clone(fit),
        })
    }

    fn resolve(fit: &Fit, allow_projection_source: bool) -> Result<Self, Issue> {
        let fit = if allow_projection_source && is_web_source(fit) {
            normalize_projection_source(
                fit.clone(),
                "Use only one Stasis Webifier II on the source Kestrel.",
                "Use the first medium slot with an active or online web. Set the range on the link.",
            )?
        } else if allow_projection_source && is_neutralizer_source(fit) {
            normalize_projection_source(
                fit.clone(),
                "Use only one Medium Energy Neutralizer II on the source Kestrel.",
                "Use the first high slot with an active or online neutralizer. Set the range on the link.",
            )?
        } else {
            normalize_fit(fit.clone())?
        };
        Ok(Self {
            key: content_hash(&fit, "fit")?.into(),
            fit: Arc::new(fit),
        })
    }
}

impl Preview {
    pub(super) async fn evaluate_registered_fighter_graph(
        &self,
        source: &Revision,
        target: &Revision,
        pilot: ScheduledPilot,
        request: &FighterRangeGraphRequest,
        cancellation: &CancellationToken,
    ) -> Result<Arc<ComparisonMetrics>, Issue> {
        if !matches!(pilot, ScheduledPilot::Preset(PilotPreset::All5)) {
            return Err(Issue::new(
                "unsupported_graph_pilot",
                "pilots",
                "Use All 5 for the attacking Thanatos.",
                false,
            ));
        }
        if let Some((field, detail)) = refine_fighters::fit_shape_issue(&source.fit) {
            return Err(Issue::new("unsupported_graph_fit", field, detail, false));
        }
        let mut request = request.clone();
        let target_pilot = request.target_pilot.unwrap_or(FleetPilot::All5);
        request.target_pilot = Some(target_pilot);
        let key = content_hash(
            &(source.content_hash, target.content_hash, &request),
            "metrics.fighter_range_graph",
        )?;
        let fits = [Arc::clone(&source.fit), Arc::clone(&target.fit)];
        let engine = Arc::clone(&self.engine);
        self.scheduler
            .evaluate_registered_fighter_graph(
                key.into(),
                move |cancel| {
                    let (mut sol, installed) =
                        install_fleet(&engine, &fits, &[5, target_pilot.level()], cancel)?;
                    let target = FighterTarget {
                        ship: installed[1].ship,
                        fit: installed[1].fit,
                        speed_percent: request.target_speed_percent,
                        apply_resists: request.apply_target_resists,
                    };
                    let application = refine_fighter_damage::measure_following(
                        &mut sol,
                        &installed[0].fit,
                        &fits[0].fighters,
                        &installed[0].fighters,
                        target,
                        true,
                        request.factor_reload,
                    )
                    .map_err(|failure| {
                        EvaluationError::new(
                            "refine_engine_error",
                            "metrics.fighter_range_graph",
                            failure,
                        )
                    })?;
                    application.range_graph(&request, &|| cancel.is_cancelled())
                },
                cancellation,
            )
            .await
    }

    pub async fn evaluate_fleet(
        &self,
        request: EvaluateFleet,
        cancellation: &CancellationToken,
    ) -> Result<FleetEvaluation, Issue> {
        let mut fleet = request.fleet;
        let endpoints = fleet.check_request()?;
        let fighter_reload = fleet.links.iter().find_map(|link| match link {
            FleetLink::FighterAttack { factor_reload, .. } => Some(*factor_reload),
            _ => None,
        });
        let fighter_damage_requested = fighter_reload.is_some();
        let _permit = self.comparisons.try_acquire().map_err(|_| {
            Issue::new(
                "resource_limit",
                "fleet",
                "Wait for an active comparison to finish.",
                true,
            )
        })?;
        let revisions = {
            let workspaces = self.lock()?;
            let workspace = workspaces.get(request.workspace)?;
            fleet
                .ships
                .iter()
                .map(|ship| ship.revision)
                .chain(fleet.swaps.iter().map(|swap| swap.revision))
                .filter_map(|id| workspace.get(&id).map(|revision| (id, revision.clone())))
                .collect::<BTreeMap<_, _>>()
        };
        let revisions: BTreeMap<_, _> = revisions
            .into_iter()
            .map(|(id, revision)| {
                let saved = matches!(&revision.source, super::RevisionSource::Saved(_));
                #[cfg(windows)]
                if matches!(&revision.source, super::RevisionSource::Live(_)) {
                    return (id, (Err(Issue::new(
                        "unsupported_capture_scope", "revision",
                        "Use the fitting comparison for a live capture.", false,
                    )), saved));
                }
                let resolved = revision.require_saved_reload_off().and_then(|()| {
                    revision.check_calculation_origin()?;
                    if revision.has_saved_hisec_fit_implants() {
                        Err(Issue::new("unsupported_capture_scope", "fit.settings",
                            "This saved hisec Kestrel with fit implants is qualified for the applied missile graph.", false))
                    } else if fighter_damage_requested {
                        FleetFit::resolve_fighter_damage(&revision)
                    } else {
                        FleetFit::resolve(&revision.fit, true)
                    }
                });
                (id, (resolved, saved))
            })
            .collect();
        let web_link_requested = fleet
            .links
            .iter()
            .any(|link| matches!(link, FleetLink::StasisWeb { .. }));
        let measure_capacitor_drain = fleet
            .links
            .iter()
            .any(|link| matches!(link, FleetLink::EnergyNeutralizer { .. }));
        let web_comparison = web_link_requested
            || revisions
                .values()
                .any(|(fit, _)| fit.as_ref().is_ok_and(|f| is_web_source(&f.fit)));
        let mut reports_web_speed = false;
        let swaps = std::mem::take(&mut fleet.swaps);
        let mut variants = Vec::with_capacity(swaps.len() + 1);
        for swap in std::iter::once(None).chain(swaps.into_iter().map(Some)) {
            if cancellation.is_cancelled() {
                return Err(Issue::new(
                    "cancelled",
                    "fleet",
                    "Fleet evaluation cancelled.",
                    true,
                ));
            }
            let mut ships = fleet.ships.clone();
            if let Some(swap) = &swap {
                let ship = ships
                    .iter_mut()
                    .find(|ship| ship.id == swap.ship_id)
                    .expect("checked swap ship ID");
                ship.revision = swap.revision;
            }
            let variant = async {
                let web_requested = web_link_requested || ships.iter().any(|ship| {
                    revisions.get(&ship.revision).is_some_and(|(fit, _)| {
                        fit.as_ref().is_ok_and(|f| is_web_source(&f.fit))
                    })
                });
                let mut fits = Vec::with_capacity(ships.len());
                let mut keys = Vec::with_capacity(ships.len());
                let mut levels = Vec::with_capacity(ships.len());
                let mut measure_web_speed = web_comparison;
                for (index, ship) in ships.iter().enumerate() {
                    let field = || format!("fleet.ships[{index}]");
                    let (fit, saved) = revisions.get(&ship.revision).ok_or_else(|| {
                        super::unknown_revision(format!("{}.revision", field()), ship.revision)
                    })?;
                    let fit = fit.as_ref().map_err(|issue| {
                        let mut issue = issue.clone();
                        issue.field = format!("{}.{}", field(), issue.field);
                        issue
                    })?;
                    if *saved || fit.fit.ship_type_id != KESTREL {
                        if web_requested {
                            return Err(Issue::new(
                                "unsupported_fleet_fit",
                                field(),
                                "Use typed Kestrel web sources and typed or EFT Kestrel recipients. This workflow cannot apply to saved revisions or other hulls.",
                                false,
                            ));
                        }
                        measure_web_speed = false;
                    }
                    let level = ship.pilot.level();
                    levels.push(level);
                    keys.push(fit.key);
                    fits.push(Arc::clone(&fit.fit));
                }
                let links = resolve_links(&fleet.links, &endpoints, &fits, &levels)?;
                let key = content_hash(&(&keys, &levels, &links, measure_web_speed, measure_capacitor_drain), "fleet")?.into();
                let engine = Arc::clone(&self.engine);
                self.scheduler
                    .evaluate_fleet(
                        key,
                        move |cancel| calculate(&engine, fits, levels, links, measure_web_speed, measure_capacitor_drain, cancel),
                        cancellation,
                    )
                    .await
            }
            .await;
            if cancellation.is_cancelled() {
                return Err(Issue::new(
                    "cancelled",
                    "fleet",
                    "Fleet evaluation cancelled.",
                    true,
                ));
            }
            variants.push(match variant {
                Ok(metrics) => {
                    reports_web_speed |= metrics.iter().any(|m| m.max_speed_m_per_s.is_some());
                    FleetVariant::Complete {
                        swap,
                        ships: ships
                            .into_iter()
                            .zip(metrics.iter().cloned())
                            .map(|(ship, metrics)| FleetShipResult { ship, metrics })
                            .collect(),
                    }
                }
                Err(issue) => FleetVariant::Failed { swap, issue },
            });
        }
        Ok(FleetEvaluation {
            workspace: request.workspace,
            implementation: if fighter_damage_requested {
                Implementation {
                    coverage: "Directed Thanatos Firbolg damage against a bare or qualified fitted Kestrel",
                    ..implementation()
                }
            } else if fleet
                .links
                .iter()
                .any(|link| matches!(link, FleetLink::ArmorRepair { .. }))
            {
                Implementation {
                    coverage: "Projected Zarmazd armor repair on the fitted Kestrel, including the projected fit count",
                    ..implementation()
                }
            } else if measure_capacitor_drain {
                Implementation {
                    coverage: "Directed Kestrel energy neutralization and qualified fleet projections",
                    ..implementation()
                }
            } else if reports_web_speed {
                Implementation {
                    coverage: "Directed Kestrel Stasis Webifier II maximum speeds",
                    ..implementation()
                }
            } else {
                Implementation {
                    coverage: "Directed shield repair, capacitor transfer and Vulture shield boosts for the qualified fleet fits",
                    ..implementation()
                }
            },
            settings: Settings {
                factor_reload: fighter_reload.unwrap_or_default(),
                ..LOCAL_SETTINGS
            },
            projection_adjustments: projection_adjustments(&fleet.links),
            links: fleet.links,
            variants,
        })
    }
    pub async fn evaluate_remote_repair_graph(
        &self,
        request: EvaluateRemoteRepairGraph,
        cancellation: &CancellationToken,
    ) -> Result<RemoteRepairGraphEvaluation, Issue> {
        let graph = request.remote_repair_graph;
        if graph.ranges_m.is_empty() || graph.ranges_m.len() > 201 {
            return Err(Issue::new(
                "resource_limit",
                "remote_repair_graph.ranges_m",
                "Supply 1 to 201 distances.",
                false,
            ));
        }
        if graph
            .ranges_m
            .iter()
            .any(|x| !x.is_finite() || !(0.0..=MAX_RANGE_M).contains(x))
            || graph.ranges_m.windows(2).any(|pair| pair[0] >= pair[1])
        {
            return Err(Issue::new(
                "invalid_graph_samples",
                "remote_repair_graph.ranges_m",
                "Supply finite, strictly increasing distances from 0 to 300000 metres.",
                false,
            ));
        }
        let _permit = self.comparisons.try_acquire().map_err(|_| {
            Issue::new(
                "resource_limit",
                "remote_repair_graph",
                "Wait for an active comparison to finish.",
                true,
            )
        })?;
        let revision = self.lock()?.revision(
            request.workspace,
            graph.revision,
            "remote_repair_graph.revision",
        )?;
        revision.check_calculation_origin()?;
        revision.require_saved_reload_off()?;
        let fit = FleetFit::resolve(&revision.fit, false)?;
        if fit.fit.ship_type_id != BASILISK
            || fit
                .fit
                .modules
                .iter()
                .any(|module| module.state != Some(ModuleState::Active))
        {
            return Err(Issue::new(
                "unsupported_graph_fit",
                "remote_repair_graph.revision",
                "Use the Basilisk example with both modules active.",
                false,
            ));
        }
        let key = content_hash(
            &(
                fit.key,
                graph.pilot,
                &graph.ranges_m,
                graph.ignore_lock_range,
            ),
            "remote_repair_graph",
        )?
        .into();
        let engine = Arc::clone(&self.engine);
        let fit = fit.fit;
        let samples = graph.ranges_m.clone();
        let level = graph.pilot.level();
        let ignore = graph.ignore_lock_range;
        let values = self
            .scheduler
            .evaluate_remote_graph(
                key,
                move |cancel| calculate_remote_graph(&engine, fit, level, &samples, ignore, cancel),
                cancellation,
            )
            .await?;
        Ok(RemoteRepairGraphEvaluation {
            workspace: request.workspace,
            implementation: Implementation {
                coverage: "Basilisk Remote Repairs average shield HP/s versus range",
                ..implementation()
            },
            settings: LOCAL_SETTINGS,
            request: graph,
            graph: (*values).clone(),
        })
    }
    pub async fn evaluate_remote_repair_time_graph(
        &self,
        request: EvaluateRemoteRepairTimeGraph,
        cancellation: &CancellationToken,
    ) -> Result<RemoteRepairTimeEvaluation, Issue> {
        let graph = request.remote_repair_time_graph;
        if graph.samples_s.len() > 201
            || (graph.samples_s.is_empty() && graph.plot_range_s.is_none())
        {
            return Err(Issue::new(
                "resource_limit",
                "remote_repair_time_graph.samples_s",
                "Supply up to 201 times, a plot range, or both.",
                false,
            ));
        }
        if graph
            .distance_m
            .is_some_and(|x| !x.is_finite() || !(0.0..=MAX_RANGE_M).contains(&x))
            || graph
                .samples_s
                .iter()
                .any(|t| !t.is_finite() || !(0.0..=2500.0).contains(t))
            || graph.samples_s.windows(2).any(|p| p[0] >= p[1])
            || graph.plot_range_s.is_some_and(|[a, b]| {
                !a.is_finite() || !b.is_finite() || a < 0.0 || a > b || b > 2500.0
            })
        {
            return Err(Issue::new(
                "invalid_graph_samples",
                "remote_repair_time_graph",
                "Use ordered times from 0 through 2500 seconds and a finite distance from 0 through 300000 metres.",
                false,
            ));
        }
        let _permit = self.comparisons.try_acquire().map_err(|_| {
            Issue::new(
                "resource_limit",
                "remote_repair_time_graph",
                "Wait for an active comparison to finish.",
                true,
            )
        })?;
        let revision = self.lock()?.revision(
            request.workspace,
            graph.revision,
            "remote_repair_time_graph.revision",
        )?;
        revision.check_calculation_origin()?;
        revision.require_saved_reload_off()?;
        let ancillary = has_ancillary_repair(&revision.fit);
        let (fit, fit_key) = if ancillary {
            let fit = normalize_ancillary_repair((*revision.fit).clone())?;
            let key = content_hash(&fit, "fit")?.into();
            (Arc::new(fit), key)
        } else {
            let fit = FleetFit::resolve(&revision.fit, false)?;
            (fit.fit, fit.key)
        };
        if !ancillary
            && (fit.ship_type_id != BASILISK
                || fit.modules.iter().any(|module| {
                    if module.type_id == REMOTE_SHIELD_BOOSTER {
                        !matches!(
                            module.state,
                            Some(ModuleState::Active | ModuleState::Online)
                        )
                    } else {
                        module.state != Some(ModuleState::Active)
                    }
                }))
        {
            return Err(Issue::new(
                "unsupported_graph_fit",
                "remote_repair_time_graph.revision",
                "Use the Basilisk example with its shield repairer active or online and its other module active.",
                false,
            ));
        }
        let key = content_hash(
            &(
                fit_key,
                graph.pilot,
                graph.series,
                graph.distance_m,
                graph.ignore_lock_range,
                ancillary.then_some(graph.ancillary_reload.unwrap_or(true)),
                &graph.samples_s,
                graph.plot_range_s,
            ),
            "remote_repair_time_graph",
        )?
        .into();
        let engine = Arc::clone(&self.engine);
        let calculation = graph.clone();
        let values = self
            .scheduler
            .evaluate_remote_time_graph(
                key,
                move |cancel| calculate_remote_time_graph(&engine, fit, &calculation, cancel),
                cancellation,
            )
            .await?;
        Ok(RemoteRepairTimeEvaluation {
            workspace: request.workspace,
            implementation: Implementation {
                coverage: "Basilisk ordinary and ancillary Remote Repairs time graph",
                ..implementation()
            },
            settings: LOCAL_SETTINGS,
            request: graph,
            graph: (*values).clone(),
        })
    }
}

struct InstalledFleetShip {
    fit: FitId,
    ship: ItemId,
    repair: Option<ItemId>,
    transfer: Option<ItemId>,
    web: Option<ItemId>,
    neutralizer: Option<ItemId>,
    fighters: Vec<ItemId>,
}

fn install_fleet(
    engine: &crate::RefineEvaluator,
    fits: &[Arc<Fit>],
    levels: &[u8],
    cancellation: &CancellationToken,
) -> Result<(SolOwned, Vec<InstalledFleetShip>), EvaluationError> {
    let error =
        |field: String, detail: String| EvaluationError::new("refine_engine_error", field, detail);
    let check_cancel = || {
        if cancellation.is_cancelled() {
            Err(EvaluationError::new(
                "cancelled",
                "fleet",
                "Fleet evaluation cancelled.",
            ))
        } else {
            Ok(())
        }
    };
    let (mut sol, skills, fighter_skills) = engine.fleet_engine();
    sol.set_sec_zone(SecZone::HiSec(SecZoneCorruption::None));
    let mut ships = Vec::with_capacity(fits.len());
    for (index, (fit, &level)) in fits.iter().zip(levels).enumerate() {
        check_cancel()?;
        let field = || format!("fleet.ships[{index}]");
        let mut calc = sol.add_fit();
        let ship = calc
            .set_ship(item_id(fit.ship_type_id), None, None)
            .get_item_id();
        let skill_level =
            SkillLevel::from_i32_checked(i32::from(level)).expect("qualified pilot level");
        let fighter_skills = if fit.ship_type_id == refine_fighters::THANATOS {
            fighter_skills
        } else {
            &[]
        };
        for &skill in skills.iter().chain(fighter_skills) {
            calc.add_skill(item_id(skill), skill_level)
                .map_err(|failure| error(field(), failure.to_string()))?;
        }
        for implant in &fit.implants {
            calc.add_implant(item_id(implant.type_id))
                .set_state(implant.active.unwrap_or(true));
        }
        let mut repair = None;
        let mut transfer = None;
        let mut web = None;
        let mut neutralizer = None;
        for module in &fit.modules {
            let support = if module.type_id == crate::refine_data::DRONE_DAMAGE_AMPLIFIER_II {
                crate::refine_data::find_module(module.type_id, true)
            } else {
                module_support(module.type_id)
            }
            .expect("qualified fleet module");
            let state = match module.state {
                Some(ModuleState::Active) => RefineState::Active,
                Some(ModuleState::Offline) => RefineState::Offline,
                _ => RefineState::Online,
            };
            let mut fitted = calc
                .add_module(
                    support.rack,
                    AddMode::Append,
                    item_id(module.type_id),
                    state,
                )
                .map_err(|failure| error(field(), failure.to_string()))?;
            if let Some(charge) = module.charge_type_id {
                fitted.set_charge_type_id(item_id(charge));
            }
            if let Some(spool) = module.spool {
                fitted.set_spool_override(Some(Spool::SpoolScale(UnitInterval::from_f64_clamped(
                    spool.amount,
                ))));
            }
            if matches!(
                module.type_id,
                REMOTE_SHIELD_BOOSTER
                    | SMALL_REMOTE_HULL_REPAIRER_I
                    | ANCILLARY_REMOTE_SHIELD_BOOSTER
                    | MUTADAPTIVE_ARMOR_REPAIRER
            ) {
                repair = Some(fitted.get_item_id());
            }
            if module.type_id == REMOTE_CAPACITOR_TRANSMITTER {
                transfer = Some(fitted.get_item_id());
            }
            if module.type_id == WEBIFIER_II {
                web = Some(fitted.get_item_id());
            }
            if module.type_id == NEUTRALIZER_II {
                neutralizer = Some(fitted.get_item_id());
            }
        }
        let fighters = fit
            .fighters
            .iter()
            .map(|stack| refine_fighters::add(&mut calc, stack))
            .collect();
        ships.push(InstalledFleetShip {
            fit: calc.get_fit_id(),
            ship,
            repair,
            transfer,
            web,
            neutralizer,
            fighters,
        });
    }
    Ok((sol, ships))
}

fn calculate(
    engine: &crate::RefineEvaluator,
    mut fits: Vec<Arc<Fit>>,
    mut levels: Vec<u8>,
    mut links: Vec<Link>,
    measure_web_speed: bool,
    measure_capacitor_drain: bool,
    cancellation: &CancellationToken,
) -> Result<Vec<FleetMetrics>, EvaluationError> {
    let error =
        |field: String, detail: String| EvaluationError::new("refine_engine_error", field, detail);
    let check_cancel = || {
        if cancellation.is_cancelled() {
            Err(EvaluationError::new(
                "cancelled",
                "fleet",
                "Fleet evaluation cancelled.",
            ))
        } else {
            Ok(())
        }
    };
    // Each copy needs a distinct native projector for diminishing returns.
    // Expand only on a cache miss. Public metrics still describe one source ship.
    let participants = fits.len();
    for index in 0..links.len() {
        if let Link::Repair {
            source,
            recipient,
            range_m,
            amount,
        } = links[index]
        {
            for _ in 1..amount {
                check_cancel()?;
                let copy = fits.len();
                fits.push(Arc::clone(&fits[source]));
                levels.push(levels[source]);
                links.push(Link::Repair {
                    source: copy,
                    recipient,
                    range_m,
                    amount: 1,
                });
            }
        }
    }
    let (mut sol, ships) = install_fleet(engine, &fits, &levels, cancellation)?;
    let fits = &fits[..participants];
    let mut boost_sources = vec![BTreeSet::new(); fits.len()];
    let mut generic_boosts = vec![None; fits.len()];
    let mut fighter_damage = None;
    let pyfa_repairs = fits
        .iter()
        .any(|fit| matches!(fit.ship_type_id, ZARMAZD | MOROS) || is_hull_repair_source(fit));
    for link in links {
        let (projector, recipient, range_m) = match link {
            Link::Fighter {
                source,
                recipient,
                range_m,
                target_speed_percent,
                apply_target_resists,
                factor_reload,
                active,
            } => {
                check_cancel()?;
                let from = &ships[source];
                let to = &ships[recipient];
                let target = FighterTarget {
                    ship: to.ship,
                    fit: to.fit,
                    speed_percent: target_speed_percent,
                    apply_resists: apply_target_resists,
                };
                let application = refine_fighter_damage::measure_following(
                    &mut sol,
                    &from.fit,
                    &fits[source].fighters,
                    &from.fighters,
                    target,
                    active,
                    factor_reload,
                )
                .map_err(|failure| error("fleet.links".into(), failure))?;
                let (applied_dps, applied_volley_hp) = application.at(range_m, false);
                fighter_damage = Some((
                    source,
                    FleetFighterDamage {
                        recipient_index: recipient,
                        source_lock_range_m: application.lock_range_m,
                        target_signature_m: application.target_signature_m,
                        target_speed_m_per_s: application.target_speed_m_per_s,
                        applied_dps,
                        applied_volley_hp,
                        factor_reload,
                    },
                ));
                continue;
            }
            Link::Repair {
                source,
                recipient,
                range_m,
                ..
            } => (ships[source].repair, recipient, range_m),
            Link::Transfer {
                source,
                recipient,
                range_m,
            } => (ships[source].transfer, recipient, range_m),
            Link::Web {
                source,
                recipient,
                range_m,
            } => (ships[source].web, recipient, range_m),
            Link::Neutralizer {
                source,
                recipient,
                range_m,
            } => (ships[source].neutralizer, recipient, range_m),
            Link::GenericBoost { recipient, score } => {
                generic_boosts[recipient] = Some(score);
                continue;
            }
            Link::Boost { source, recipient } => {
                boost_sources[source].insert(source);
                boost_sources[recipient].insert(source);
                continue;
            }
        };
        let mut module = sol
            .get_module(&projector.expect("qualified projection source"))
            .expect("installed fleet module");
        let mut projection = module
            .add_proj(&ships[recipient].ship)
            .map_err(|failure| error("fleet.links".into(), failure.to_string()))?;
        projection.set_range(PValue::from_f64_checked(range_m).expect("checked range"));
    }
    // The qualified shield bursts do not modify repair strength or other
    // command burst strength. A Vulture recipient that is not an explicit
    // source can still emit its own bursts within a native fleet. Measure it
    // alone so those bursts cannot reach other recipients in the group.
    let mut groups = BTreeMap::<_, Vec<usize>>::new();
    for (index, (sources, generic)) in boost_sources.into_iter().zip(generic_boosts).enumerate() {
        let isolated = (fits[index].ship_type_id == VULTURE
            && !sources.is_empty()
            && !sources.contains(&index))
        .then_some(index);
        groups
            .entry((sources, isolated, generic))
            .or_default()
            .push(index);
    }
    let mut results = vec![None; participants];
    let mut generic_sources = BTreeMap::new();
    for ((sources, _, generic), recipients) in groups {
        check_cancel()?;
        let generic_source = if let Some(score) = generic {
            let fit_id = if let Some(&fit_id) = generic_sources.get(&score) {
                fit_id
            } else {
                // A skill-free native source emits the stock preset's calibrated
                // charge through the same buff as a fitted Vulture.
                let mut fit = sol.add_fit();
                fit.set_ship(item_id(KESTREL), None, None);
                fit.add_module(
                    module_support(SHIELD_COMMAND_BURST)
                        .expect("fleet burst")
                        .rack,
                    AddMode::Append,
                    item_id(SHIELD_COMMAND_BURST),
                    RefineState::Active,
                )
                .map_err(|failure| error("fleet.links".into(), failure.to_string()))?
                .set_charge_type_id(generic_harmonizing_charge(score));
                let fit_id = fit.get_fit_id();
                generic_sources.insert(score, fit_id);
                fit_id
            };
            Some(fit_id)
        } else {
            None
        };
        let group_id = if sources.is_empty() && generic_source.is_none() {
            None
        } else {
            let mut group = sol.add_fleet();
            let members: BTreeSet<_> = sources
                .iter()
                .copied()
                .chain(recipients.iter().copied())
                .collect();
            for index in members {
                group
                    .add_fit(&ships[index].fit)
                    .map_err(|failure| error("fleet.links".into(), failure.to_string()))?;
            }
            if let Some(fit_id) = generic_source {
                group
                    .add_fit(&fit_id)
                    .map_err(|failure| error("fleet.links".into(), failure.to_string()))?;
            }
            Some(group.get_fleet_id())
        };
        for index in recipients {
            check_cancel()?;
            let fit_id = ships[index].fit;
            let mut fit = sol.get_fit(&fit_id).expect("installed fleet fit");
            let moros = fits[index].ship_type_id == MOROS;
            let impedance = if moros {
                let mut ship = fit.get_ship().expect("installed fleet ship");
                let [repair, assistance, capacitor] = [2116, 2135, 6463].map(|attribute| {
                    ship.get_attr(&aid(attribute))
                        .map(|entry| entry.modified.into_f64())
                        .map_err(|failure| {
                            error(format!("fleet.ships[{index}].siege"), failure.to_string())
                        })
                });
                Some((repair?, assistance?, capacitor?))
            } else {
                None
            };
            let mut stats = fit.stats();
            let (hp, resonance) = hp_and_resonance(&mut stats)?;
            let factor_reload = fighter_damage
                .as_ref()
                .is_some_and(|(source, damage)| *source == index && damage.factor_reload);
            let paper_dps = paper_damage(
                stats
                    .get_stat_dmg(
                        Default::default(),
                        refine_fighter_damage::time_options(factor_reload),
                        StatCritOptions::Exclude,
                    )
                    .dps,
                "paper_dps",
            )?;
            let threshold = UnitInterval::from_f64_clamped(0.25);
            let incoming = if pyfa_repairs {
                stats.get_stat_rps_pyfa(Default::default(), threshold)
            } else {
                stats.get_stat_rps(Default::default(), threshold)
            }
            .map_err(|failure| error(format!("fleet.ships[{index}]"), failure.to_string()))?;
            let outgoing = stats.get_stat_outgoing_rps(Default::default(), Default::default());
            let result = FleetMetrics {
                outgoing_fighter_damage: fighter_damage
                    .as_ref()
                    .filter(|(source, _)| *source == index)
                    .map(|(_, damage)| damage.clone()),
                max_speed_m_per_s: if measure_web_speed {
                    Some(
                        stats
                            .get_stat_speed()
                            .map_err(|failure| {
                                error(format!("fleet.ships[{index}]"), failure.to_string())
                            })?
                            .into_f64(),
                    )
                } else {
                    None
                },
                hp,
                resonance,
                paper_dps,
                remote_incoming_capacitor_gj_per_s: stats
                    .get_stat_cap_balance(
                        StatCapBlcSrcKinds::new(false)
                            .with_incoming_transfers(true)
                            .with_uncapped_incoming_transfers(true)
                            .with_exact_incoming_transfer_resistance(moros),
                        Default::default(),
                    )
                    .map_err(|failure| error(format!("fleet.ships[{index}]"), failure.to_string()))?
                    .into_f64(),
                remote_capacitor_drain_gj_per_s: if measure_capacitor_drain {
                    let debit = stats
                        .get_stat_cap_balance(
                            StatCapBlcSrcKinds::new(false).with_incoming_neuts(true),
                            Default::default(),
                        )
                        .map_err(|failure| {
                            error(format!("fleet.ships[{index}]"), failure.to_string())
                        })?;
                    Some((-debit.into_f64()).max(0.0))
                } else {
                    None
                },
                remote_incoming_per_s: LayerValues {
                    shield: incoming.shield.remote_penalized.into_f64(),
                    armor: incoming.armor.remote_penalized.into_f64(),
                    hull: incoming.hull.remote_penalized.into_f64(),
                },
                siege: if let Some((repair, assistance, capacitor)) = impedance {
                    Some(SiegeAssistance {
                        remote_repair_impedance: repair,
                        remote_assistance_impedance: assistance,
                        remote_capacitor_impedance: capacitor,
                        effective_local_armor_repair_hp_per_s: effective_repair(
                            &mut stats,
                            [25.0; 4],
                            RepairLayer::Armor,
                        )?,
                    })
                } else {
                    None
                },
                remote_outgoing_per_s: RemoteOutgoing {
                    repair: LayerValues {
                        shield: outgoing.shield.into_f64(),
                        armor: outgoing.armor.into_f64(),
                        hull: outgoing.hull.into_f64(),
                    },
                    capacitor: stats.get_stat_outgoing_cps(Default::default()).into_f64(),
                },
            };
            results[index] = Some(result);
        }
        if let Some(group_id) = group_id {
            sol.get_fleet(&group_id).expect("installed fleet").remove();
        }
    }
    Ok(results
        .into_iter()
        .map(|result| result.expect("measured fleet ship"))
        .collect())
}

fn calculate_remote_graph(
    engine: &crate::RefineEvaluator,
    fit: Arc<Fit>,
    level: u8,
    ranges: &[f64],
    ignore_lock_range: bool,
    cancellation: &CancellationToken,
) -> Result<RemoteRepairGraphValues, EvaluationError> {
    let recipient =
        Arc::new(normalize_fit(example_fit("Kestrel", KESTREL).fit).expect("qualified example"));
    let (mut sol, ships) = install_fleet(engine, &[fit, recipient], &[level, 5], cancellation)?;
    let error =
        |detail: String| EvaluationError::new("refine_engine_error", "remote_repair_graph", detail);
    let (source, target, repair) = (
        ships[0].fit,
        ships[1].ship,
        ships[0].repair.expect("qualified repair"),
    );
    sol.get_module(&repair)
        .expect("installed repair")
        .add_proj(&target)
        .map_err(|e| error(e.to_string()))?;
    let mut fit = sol.get_fit(&source).expect("installed source");
    let mut stats = fit.stats();
    let lock = stats
        .get_stat_lock_range()
        .map_err(|e| error(e.to_string()))?
        .into_f64();
    let mut points = Vec::with_capacity(ranges.len());
    for &range in ranges {
        if cancellation.is_cancelled() {
            return Err(EvaluationError::new(
                "cancelled",
                "remote_repair_graph",
                "Graph evaluation cancelled.",
            ));
        }
        // Pyfa's graph accepts kilometres and converts them back to metres for projection.
        let graph_range_m = range / 1000.0 * 1000.0;
        sol.get_module(&repair)
            .expect("installed repair")
            .get_proj(&target)
            .expect("installed projection")
            .set_range(PValue::from_f64_checked(graph_range_m).expect("checked distance"));
        let rps = if !ignore_lock_range && graph_range_m > lock {
            0.0
        } else {
            sol.get_fit(&source)
                .expect("installed source")
                .stats()
                .get_stat_outgoing_rps_applied(
                    StatOutRepItemKinds::default().with_pyfa_graph_range_rounding(true),
                    Default::default(),
                    &target,
                )
                .map_err(|e| error(e.to_string()))?
                .shield
                .into_f64()
        };
        points.push((range, rps));
    }
    Ok(RemoteRepairGraphValues {
        source_lock_range_m: lock,
        x_unit: "m",
        y_unit: "HP/s",
        points,
    })
}

fn calculate_remote_time_graph(
    engine: &crate::RefineEvaluator,
    fit: Arc<Fit>,
    request: &RemoteRepairTimeRequest,
    cancellation: &CancellationToken,
) -> Result<RemoteRepairTimeValues, EvaluationError> {
    use crate::time_graph::{TimeGraphError, remote_repair_schedule_graph};
    use refine_core::pyfa_graph::{RemoteRepairCycle, RemoteRepairSchedule};
    let ancillary = has_ancillary_repair(&fit);
    let ancillary_reload = ancillary.then_some(request.ancillary_reload.unwrap_or(true));
    let active = fit.modules.iter().any(|m| {
        matches!(
            m.type_id,
            REMOTE_SHIELD_BOOSTER | ANCILLARY_REMOTE_SHIELD_BOOSTER
        ) && m.state == Some(ModuleState::Active)
    });
    let recipient =
        Arc::new(normalize_fit(example_fit("Kestrel", KESTREL).fit).expect("qualified example"));
    let (mut sol, ships) = install_fleet(
        engine,
        &[fit, recipient],
        &[request.pilot.level(), 5],
        cancellation,
    )?;
    let (source, target, repair) = (
        ships[0].fit,
        ships[1].ship,
        ships[0].repair.expect("qualified repair"),
    );
    let error = |detail: String| {
        EvaluationError::new("refine_engine_error", "remote_repair_time_graph", detail)
    };
    let lock = sol
        .get_fit(&source)
        .expect("installed source")
        .stats()
        .get_stat_lock_range()
        .map_err(|e| error(e.to_string()))?
        .into_f64();
    let schedule = if active {
        let mut module = sol.get_module(&repair).expect("installed repair");
        let schedule = if ancillary {
            module
                .get_pyfa_ancillary_shield_schedule()
                .map(|mut schedule| {
                    if ancillary_reload == Some(false) {
                        schedule.reload = None;
                    }
                    schedule
                })
        } else {
            module
                .get_pyfa_simple_shield_cycle()
                .map(|(duration_s, amount_hp)| RemoteRepairSchedule {
                    cycle: RemoteRepairCycle {
                        duration_s,
                        amount_hp,
                    },
                    reload: None,
                })
        };
        Some(schedule.ok_or_else(|| {
            EvaluationError::new(
                "unsupported_graph_fit",
                "remote_repair_time_graph",
                "The repair module does not have a supported immediate shield repair schedule.",
            )
        })?)
    } else {
        None
    };
    let application = if !active {
        0.0
    } else if let Some(distance) = request.distance_m {
        let range = distance / 1000.0 * 1000.0;
        if !request.ignore_lock_range && range > lock {
            0.0
        } else {
            let mut module = sol.get_module(&repair).expect("installed repair");
            module
                .add_proj(&target)
                .map_err(|e| error(e.to_string()))?
                .set_range(PValue::from_f64_checked(range).expect("checked distance"));
            let applied = sol
                .get_fit(&source)
                .expect("installed source")
                .stats()
                .get_stat_outgoing_rps_applied(
                    StatOutRepItemKinds::default().with_pyfa_graph_range_rounding(true),
                    Default::default(),
                    &target,
                )
                .map_err(|e| error(e.to_string()))?
                .shield
                .into_f64();
            let raw = schedule.expect("active schedule").cycle;
            (applied / (raw.amount_hp / raw.duration_s)).clamp(0.0, 1.0)
        }
    } else {
        1.0
    };
    let result = remote_repair_schedule_graph(
        schedule,
        application,
        request.series,
        &request.samples_s,
        request.plot_range_s,
        &|| cancellation.is_cancelled(),
    )
    .map_err(|failure| match failure {
        TimeGraphError::Cancelled => EvaluationError::new(
            "cancelled",
            "remote_repair_time_graph",
            "Graph evaluation cancelled.",
        ),
        TimeGraphError::PointLimit => EvaluationError::new(
            "resource_limit",
            "remote_repair_time_graph",
            "The repair cycle produces too many events.",
        ),
        TimeGraphError::InvalidInput => error("Invalid native repair-time graph inputs".into()),
    })?;
    Ok(RemoteRepairTimeValues {
        source_lock_range_m: lock,
        x_unit: "s",
        y_unit: if matches!(request.series, RemoteRepairTimeSeries::Rps) {
            "HP/s"
        } else {
            "HP"
        },
        markers: result.markers,
        ancillary_reload,
        plot: result.plot,
    })
}

pub(super) fn racks(hull: TypeId) -> &'static [(Slot, usize)] {
    match hull {
        crate::refine_data::PACIFIER => &[
            (Slot::High, 5),
            (Slot::Med, 4),
            (Slot::Low, 4),
            (Slot::Rig, 2),
        ],
        crate::refine_structure_targeting::ASTRAHUS => &[
            (Slot::High, 4),
            (Slot::Med, 4),
            (Slot::Low, 3),
            (Slot::Rig, 3),
        ],
        crate::refine_activation::BIFROST => &[
            (Slot::High, 6),
            (Slot::Med, 5),
            (Slot::Low, 3),
            (Slot::Rig, 2),
        ],
        crate::refine_activation::ORCA => &[
            (Slot::High, 6),
            (Slot::Med, 5),
            (Slot::Low, 2),
            (Slot::Rig, 3),
        ],
        ZARMAZD => &[
            (Slot::High, 4),
            (Slot::Med, 4),
            (Slot::Low, 6),
            (Slot::Rig, 2),
        ],
        MOROS => &[
            (Slot::High, 5),
            (Slot::Med, 4),
            (Slot::Low, 8),
            (Slot::Rig, 3),
        ],
        crate::refine_data::VEXOR => &crate::refine_data::VEXOR_RACKS,
        crate::refine_data::DRAKE => &[
            (Slot::High, 7),
            (Slot::Med, 6),
            (Slot::Low, 4),
            (Slot::Rig, 3),
        ],
        crate::refine_data::MAGNATE => &[
            (Slot::High, 3),
            (Slot::Med, 3),
            (Slot::Low, 4),
            (Slot::Rig, 3),
        ],
        crate::refine_data::TEMPEST => &[
            (Slot::High, 8),
            (Slot::Med, 5),
            (Slot::Low, 6),
            (Slot::Rig, 3),
        ],
        crate::refine_data::rupture::RUPTURE => &[
            (Slot::High, 5),
            (Slot::Med, 4),
            (Slot::Low, 5),
            (Slot::Rig, 3),
        ],
        crate::refine_procurer::PROCURER => &[
            (Slot::High, 2),
            (Slot::Med, 3),
            (Slot::Low, 3),
            (Slot::Rig, 3),
        ],
        crate::refine_data::CARACAL => &[
            (Slot::High, crate::refine_data::CARACAL_HIGH_SLOTS as usize),
            (Slot::Med, 5),
            (Slot::Low, 4),
            (Slot::Rig, 3),
        ],
        crate::refine_data::RIFTER => &[
            (Slot::High, crate::refine_data::RIFTER_HIGH_SLOTS as usize),
            (Slot::Med, 3),
            (Slot::Low, 4),
            (Slot::Rig, 3),
        ],
        super::drone_stacks::DOMINIX => &[
            (Slot::High, 6),
            (Slot::Med, 5),
            (Slot::Low, 7),
            (Slot::Rig, 3),
        ],
        crate::refine_target_damage_graph::ISHTAR => &[
            (Slot::High, 4),
            (Slot::Med, 4),
            (Slot::Low, 6),
            (Slot::Rig, 2),
        ],
        crate::refine_data::STORMBRINGER => &[
            (Slot::High, 2),
            (Slot::Med, 6),
            (Slot::Low, 3),
            (Slot::Rig, 3),
        ],
        crate::refine_drones::HELIOS => &[
            (Slot::High, crate::refine_drones::HELIOS_HIGH_SLOTS),
            (Slot::Med, 5),
            (Slot::Low, crate::refine_drones::HELIOS_LOW_SLOTS),
            (Slot::Rig, 2),
        ],
        crate::refine_fighters::THANATOS => &[
            (Slot::High, 5),
            (Slot::Med, 5),
            (
                Slot::Low,
                crate::refine_fighters::THANATOS_LOW_SLOTS as usize,
            ),
            (Slot::Rig, 3),
        ],
        crate::refine_scenario::MERLIN => &[
            (Slot::High, 3),
            (Slot::Med, 4),
            (Slot::Low, 3),
            (Slot::Rig, 3),
        ],
        crate::refine_scenario::VEDMAK => &[
            (Slot::High, 4),
            (Slot::Med, 4),
            (Slot::Low, 6),
            (Slot::Rig, 3),
        ],
        crate::refine_scenario::RAVEN => &[
            (Slot::High, 7),
            (Slot::Med, 7),
            (Slot::Low, 5),
            (Slot::Rig, 3),
        ],
        BASILISK => &[
            (Slot::High, 6),
            (Slot::Med, 5),
            (Slot::Low, 2),
            (Slot::Rig, 2),
        ],
        VULTURE => &[
            (Slot::High, 7),
            (Slot::Med, 6),
            (Slot::Low, 4),
            (Slot::Rig, 2),
        ],
        _ => &super::KESTREL_RACKS,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires the pinned Pyfa eve.db via RUFA_EVE_DB"]
    fn shield_harmonizing_competes_with_vulture_bursts_in_the_native_fleet() {
        let db = std::env::var_os("RUFA_EVE_DB").expect("set RUFA_EVE_DB");
        let refine = crate::RefineEvaluator::open(db).unwrap();
        let kestrel = Arc::new(normalize_fit(example_fit("Kestrel", KESTREL).fit).unwrap());
        let vulture = Arc::new(normalize_fit(example_fit("Vulture", VULTURE).fit).unwrap());
        let fits = [Arc::clone(&kestrel), kestrel, vulture];
        let cancel = CancellationToken::new();
        let fitted = Link::Boost {
            source: 2,
            recipient: 0,
        };
        let weak = Link::GenericBoost {
            recipient: 0,
            score: harmonizing_score(0, false),
        };
        let strong = Link::GenericBoost {
            recipient: 0,
            score: harmonizing_score(5, true),
        };
        for (links, kinetic, hp) in [
            (&[][..], 0.555, 1125.0),
            (&[weak][..], 0.47175, 1125.0),
            (&[fitted][..], 0.435328125, 1367.578125),
            (&[fitted, weak][..], 0.435328125, 1367.578125),
            (&[fitted, strong][..], 0.424921875, 1367.578125),
        ] {
            let metrics = calculate(
                &refine,
                fits.to_vec(),
                vec![5, 5, 5],
                links.to_vec(),
                false,
                false,
                &cancel,
            )
            .unwrap();
            assert!((metrics[0].resonance.shield.kinetic - kinetic).abs() < 1e-8);
            assert!((metrics[0].hp.shield - hp).abs() < 1e-8);
            assert!((metrics[1].resonance.shield.kinetic - 0.555).abs() < 1e-8);
            assert!((metrics[1].hp.shield - 1125.0).abs() < 1e-8);
        }
    }
}
