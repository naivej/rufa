use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::Path,
};

use refine_core::{
    AddMode, CountNz, Fit as RefineFit, FitSecStatus, ItemCommon, ItemTypeId, ModuleRack,
    ModuleState as RefineState,
    OptionExt::Enabled,
    RackPos, RearmMinion, SecZone, SecZoneCorruption, SkillLevel, SolOwned, Src,
    stats::{
        StatCritOptions, StatDmgEntry, StatResource, StatSlot, StatTimeOptions, StatTimeOptionsSim,
    },
    val::{ValKind, ValOptions, ValResult},
};

use crate::{
    CatalogError, Damage, Evaluation, EvaluationEngine, EvaluationError, Fit, ImplantSource,
    Module, ModuleState, ResolvedModule, Resource, Scenario, Slot, SystemSecurity, TypeId, catalog,
    evaluation::unknown_type,
    refine_breacher,
    refine_cargo::LocalTypeCatalog,
    refine_data::{self, item_id},
    refine_drones, refine_fighters,
    refine_scenario::{self, CapacitorSchedule},
    refine_scrambler,
};

#[derive(Clone, Copy)]
enum CalculationRequest<'a> {
    Fitting(Option<refine_core::DpsProfile>),
    WarpScramblers,
    TacticalMode,
    #[cfg(feature = "mcp-preview")]
    Propulsion {
        saved_implants: bool,
    },
    #[cfg(feature = "mcp-preview")]
    BaySurvival(&'a dyn Fn() -> bool),
    Tank,
    ShieldRepair {
        include_tank: bool,
        pacifier_security: Option<FitSecStatus>,
    },
    #[cfg(feature = "mcp-preview")]
    Report(crate::refine_report::ReportOptions),
    #[cfg(feature = "mcp-preview")]
    RackHeat,
    #[cfg(feature = "mcp-preview")]
    FittedAmmunition {
        include_modifiers: bool,
    },
    #[cfg(feature = "mcp-preview")]
    BoosterEffects {
        include_fitted_boosters: bool,
    },
    #[cfg(feature = "mcp-preview")]
    C5Pulsar,
    #[cfg(feature = "mcp-preview")]
    Bombing(crate::refine_bombing::Context),
    #[cfg(feature = "mcp-preview")]
    IncomingEcm(&'a crate::refine_incoming_ecm::Sources),
    #[cfg(feature = "mcp-preview")]
    IncomingTargeting(crate::refine_incoming_targeting::ModuleProjections),
    #[cfg(feature = "mcp-preview")]
    IncomingRepair(crate::refine_incoming_targeting::ModuleProjections, f64),
    #[cfg(feature = "mcp-preview")]
    Profiles {
        target: refine_core::stats::StatResistsLayer,
        include_ship_geometry: bool,
    },
    Capacitor(Option<crate::CapacitorTrace>),
    Graph {
        request: &'a crate::GraphRequest,
        is_cancelled: &'a dyn Fn() -> bool,
    },
    #[cfg(feature = "mcp-preview")]
    FighterRangeGraph {
        request: &'a crate::FighterRangeGraphRequest,
        is_cancelled: &'a dyn Fn() -> bool,
    },
    #[cfg(feature = "mcp-preview")]
    WarpGraph {
        request: &'a crate::WarpGraphRequest,
        is_cancelled: &'a dyn Fn() -> bool,
    },
    #[cfg(feature = "mcp-preview")]
    LockGraph {
        request: &'a crate::LockGraphRequest,
        is_cancelled: &'a dyn Fn() -> bool,
    },
    #[cfg(feature = "mcp-preview")]
    EcmBurstGraph {
        request: &'a crate::EcmBurstGraphRequest,
        is_cancelled: &'a dyn Fn() -> bool,
    },
    #[cfg(feature = "mcp-preview")]
    SimulatedTimeline {
        start_pct: f64,
        is_cancelled: &'a dyn Fn() -> bool,
    },
    #[cfg(feature = "mcp-preview")]
    MobilityGraph {
        request: &'a crate::MobilityGraphRequest,
        is_cancelled: &'a dyn Fn() -> bool,
    },
    #[cfg(feature = "mcp-preview")]
    EwarGraph {
        request: &'a crate::EwarGraphRequest,
        is_cancelled: &'a dyn Fn() -> bool,
    },
}

enum CalculatedResults {
    Fitting(Box<Evaluation>, Option<Box<crate::TankEvaluation>>),
    #[cfg(feature = "mcp-preview")]
    BaySurvival(crate::refine_bay_survival::BaySurvivalMetrics),
    #[cfg(feature = "mcp-preview")]
    Report(Box<crate::refine_report::FitReport>),
    #[cfg(feature = "mcp-preview")]
    RackHeat(crate::refine_rack_heat::RackHeatEvaluation),
    #[cfg(feature = "mcp-preview")]
    FittedAmmunition(crate::refine_fitted_ammunition::FittedAmmunitionEvaluation),
    #[cfg(feature = "mcp-preview")]
    BoosterEffects(crate::FittedBoosterEvaluation<crate::BoosterEffectsEvaluation>),
    #[cfg(feature = "mcp-preview")]
    C5Pulsar(Box<crate::C5PulsarEvaluation>),
    #[cfg(feature = "mcp-preview")]
    Bombing(Box<crate::refine_bombing::Fitted>),
    #[cfg(feature = "mcp-preview")]
    IncomingEcm(crate::IncomingEcmEvaluation),
    #[cfg(feature = "mcp-preview")]
    IncomingTargeting(crate::IncomingTargetingEvaluation),
    #[cfg(feature = "mcp-preview")]
    IncomingRepair(crate::refine_incoming_targeting::IncomingRepair),
    #[cfg(feature = "mcp-preview")]
    Profiles(Box<crate::ProfileEvaluation>),
    Capacitor(crate::CapacitorEvaluation),
    Graph(crate::GraphEvaluation),
    #[cfg(feature = "mcp-preview")]
    FighterRangeGraph(crate::FighterRangeGraphEvaluation),
    #[cfg(feature = "mcp-preview")]
    LockGraph(crate::LockGraphEvaluation),
    #[cfg(feature = "mcp-preview")]
    EcmBurstGraph(crate::EcmBurstGraphEvaluation),
    #[cfg(feature = "mcp-preview")]
    SimulatedTimeline(crate::refine_graph::SimulatedTimeline),
    #[cfg(feature = "mcp-preview")]
    MobilityGraph(crate::MobilityGraphEvaluation),
    #[cfg(feature = "mcp-preview")]
    WarpGraph(crate::WarpGraphEvaluation),
    #[cfg(feature = "mcp-preview")]
    EwarGraph(crate::EwarGraphEvaluation),
}

impl CalculatedResults {
    fn fitting(self) -> (Evaluation, Option<crate::TankEvaluation>) {
        match self {
            Self::Fitting(fit, tank) => (*fit, tank.map(|tank| *tank)),
            _ => unreachable!("requested fitting results"),
        }
    }
}

/// The Refine evaluator for preview and development fitting workflows.
///
/// Open once for a verified game database. Each evaluation uses independent fit and pilot state.
pub struct RefineEvaluator {
    source: Src,
    #[cfg(feature = "mcp-preview")]
    override_sources: Option<refine_data::OverrideSources>,
    skills: Vec<TypeId>,
    #[cfg(feature = "mcp-preview")]
    fleet_skills: Vec<TypeId>,
    #[cfg(feature = "mcp-preview")]
    dna_charges: HashMap<(TypeId, TypeId), u32>,
    #[cfg(feature = "mcp-preview")]
    saved_missile_volumes: HashMap<TypeId, f64>,
    #[cfg(feature = "mcp-preview")]
    bombing_catalog: Option<crate::refine_bombing::Catalog>,
    local: bool,
    catalog_profile: bool,
    bare_skills: HashMap<TypeId, Vec<TypeId>>,
    drone_skills: HashMap<TypeId, Vec<TypeId>>,
    fighter_skills: Vec<TypeId>,
    ordinary_drone_hulls: HashSet<TypeId>,
    mixed_skills: Vec<TypeId>,
    local_types: Option<LocalTypeCatalog>,
    catalog_modules: HashMap<TypeId, refine_data::CatalogModule>,
    scrambler_bounds: Option<refine_scrambler::OptimalBounds>,
}

impl RefineEvaluator {
    #[cfg(feature = "mcp-preview")]
    pub(crate) fn evaluate_activation(
        &self,
        fit: &Fit,
        scenario: &Scenario,
    ) -> Result<crate::refine_activation::ActivationMetrics, EvaluationError> {
        crate::refine_activation::evaluate(&self.source, fit, scenario)
    }

    #[cfg(feature = "mcp-preview")]
    pub(crate) fn evaluate_structure_targeting(
        &self,
        fit: &Fit,
        scenario: &Scenario,
    ) -> Result<crate::refine_structure_targeting::TargetingStats, EvaluationError> {
        crate::refine_structure_targeting::evaluate(&self.source, fit, scenario)
    }

    #[cfg(feature = "mcp-preview")]
    pub(crate) fn evaluate_structure_service(
        &self,
        fit: &Fit,
        scenario: &Scenario,
    ) -> Result<crate::refine_structure_service::ServiceMetrics, EvaluationError> {
        crate::refine_structure_service::evaluate(&self.source, fit, scenario)
    }

    #[cfg(feature = "mcp-preview")]
    pub(crate) fn evaluate_mining(
        &self,
        fit: &Fit,
    ) -> Result<crate::refine_procurer::MiningMetrics, EvaluationError> {
        crate::refine_procurer::evaluate(&self.source, fit)
    }

    #[cfg(feature = "mcp-preview")]
    pub(crate) fn evaluate_bay_survival(
        &self,
        fit: &Fit,
        scenario: &Scenario,
        is_cancelled: &dyn Fn() -> bool,
    ) -> Result<crate::refine_bay_survival::BaySurvivalMetrics, EvaluationError> {
        match self.evaluate_with_pilot(
            fit,
            scenario,
            false,
            CalculationRequest::BaySurvival(is_cancelled),
        )? {
            CalculatedResults::BaySurvival(result) => Ok(result),
            _ => unreachable!("requested bay survival results"),
        }
    }

    #[cfg(feature = "mcp-preview")]
    pub(crate) fn evaluate_report(
        &self,
        fit: &Fit,
        scenario: &Scenario,
        captured: bool,
        options: crate::refine_report::ReportOptions,
    ) -> Result<Box<crate::refine_report::FitReport>, EvaluationError> {
        let report_skills = self
            .skills
            .iter()
            .copied()
            .chain(refine_data::extra_report_skills())
            .filter(|skill| !refine_data::EFS_CHARACTER_SKILLS.contains(skill));
        if fit.ship_type_id == refine_data::CARACAL {
            // Capture retains the effective All 5 levels as the default. Presets
            // use the same compact representation, including an All 0 control.
            if !(scenario.pilot.default_skill_level == 5
                || !captured && scenario.pilot.default_skill_level == 0)
                || !scenario.pilot.skill_levels.is_empty()
            {
                return Err(EvaluationError::new(
                    "unsupported_captured_pilot",
                    "pilot",
                    "Use all_0, all_5 or the captured All 5 Caracal pilot.",
                ));
            }
        } else if captured && !supported_captured_pilot(&scenario.pilot, report_skills, &[4, 5]) {
            return Err(EvaluationError::new(
                "unsupported_captured_pilot",
                "pilot",
                "Captured reports cover default level 3 and Missile Launcher Operation at level 4 or 5. Target management and drone control range skills use their captured levels. Set the remaining Kestrel report skills to level 3, or select all_0 or all_5.",
            ));
        }
        match self.evaluate_with_pilot(
            fit,
            scenario,
            captured,
            CalculationRequest::Report(options),
        )? {
            CalculatedResults::Report(report) => Ok(report),
            _ => unreachable!("requested report"),
        }
    }

    pub const RESOURCE_FIELDS: &[&str] = &[
        Resource::CpuTf.issue(),
        Resource::PowergridMw.issue(),
        Resource::HighSlots.issue(),
        Resource::MedSlots.issue(),
        Resource::LowSlots.issue(),
        Resource::RigSlots.issue(),
        Resource::TurretHardpoints.issue(),
        Resource::LauncherHardpoints.issue(),
    ];
    pub const METRIC_FIELDS: &[&str] = &[
        "resources",
        "modules",
        "fitting_issues",
        "missing_skills",
        "paper_dps",
        "paper_volley_hp",
    ];
    pub const FIGHTER_SQUADRONS_METRIC: &str = "fighter_squadrons";
    pub const SUSTAINED_SHIELD_REPAIR_METRIC: &str = "effective_sustained_shield_repair_hp_per_s";
    pub const SHIELD_REPAIR_METRIC: &str = "effective_shield_repair_hp_per_s";
    pub const ARMOR_REPAIR_METRIC: &str = "effective_armor_repair_hp_per_s";
    pub const SUBSYSTEM_ATTRIBUTES_METRIC: &str = "subsystem_attributes";
    pub const WARP_SCRAMBLERS_METRIC: &str = "warp_scramblers";

    pub fn open(eve_db: impl AsRef<Path>) -> Result<Self, CatalogError> {
        let db = catalog::open_verified(eve_db.as_ref())?;
        Self::from_verified(&db)
    }

    pub(crate) fn from_verified(db: &rusqlite::Connection) -> Result<Self, CatalogError> {
        let prepared = refine_data::prepare(db)?;
        Ok(Self {
            source: prepared.source,
            #[cfg(feature = "mcp-preview")]
            override_sources: prepared.override_sources,
            skills: prepared.skills,
            #[cfg(feature = "mcp-preview")]
            fleet_skills: prepared.fleet_skills,
            #[cfg(feature = "mcp-preview")]
            dna_charges: prepared.dna_charges,
            #[cfg(feature = "mcp-preview")]
            saved_missile_volumes: prepared.saved_missile_volumes,
            #[cfg(feature = "mcp-preview")]
            bombing_catalog: None,
            local: false,
            catalog_profile: false,
            bare_skills: HashMap::new(),
            drone_skills: HashMap::new(),
            fighter_skills: prepared.fighter_skills,
            ordinary_drone_hulls: HashSet::new(),
            mixed_skills: Vec::new(),
            local_types: None,
            catalog_modules: HashMap::new(),
            scrambler_bounds: None,
        })
    }

    #[cfg(feature = "mcp-preview")]
    pub(crate) fn dna_charges(&self) -> &HashMap<(TypeId, TypeId), u32> {
        &self.dna_charges
    }

    #[cfg(feature = "mcp-preview")]
    pub(crate) fn fleet_engine(&self) -> (SolOwned, &[TypeId], &[TypeId]) {
        (
            SolOwned::new_with_pyfa_compatibility(&self.source),
            &self.fleet_skills,
            &self.fighter_skills,
        )
    }

    /// Open the development evaluator for qualified local fitting comparisons.
    pub fn open_local(eve_db: impl AsRef<Path>) -> Result<Self, CatalogError> {
        Self::open_local_profile(eve_db, false)
    }

    /// Open the broader catalog profile used by differential replay.
    #[doc(hidden)]
    pub fn open_catalog(eve_db: impl AsRef<Path>) -> Result<Self, CatalogError> {
        Self::open_local_profile(eve_db, true)
    }

    fn open_local_profile(
        eve_db: impl AsRef<Path>,
        catalog_profile: bool,
    ) -> Result<Self, CatalogError> {
        let db = catalog::open_verified(eve_db.as_ref())?;
        let local_types = LocalTypeCatalog::load(&db)?;
        let refine_data::PreparedLocal {
            source,
            #[cfg(feature = "mcp-preview")]
            override_sources,
            skills,
            #[cfg(feature = "mcp-preview")]
                fleet_skills: _,
            #[cfg(feature = "mcp-preview")]
                dna_charges: _,
            #[cfg(feature = "mcp-preview")]
                saved_missile_volumes: _,
            bare_skills,
            drone_skills,
            fighter_skills,
            ordinary_drone_hulls,
            mixed_skills,
            catalog_modules,
            scrambler_bounds,
        } = if catalog_profile {
            refine_data::prepare_catalog(&db, &local_types)?
        } else {
            refine_data::prepare_local(&db)?
        };
        Ok(Self {
            source,
            #[cfg(feature = "mcp-preview")]
            override_sources,
            skills,
            #[cfg(feature = "mcp-preview")]
            fleet_skills: Vec::new(),
            #[cfg(feature = "mcp-preview")]
            dna_charges: HashMap::new(),
            #[cfg(feature = "mcp-preview")]
            saved_missile_volumes: HashMap::new(),
            #[cfg(feature = "mcp-preview")]
            bombing_catalog: (!catalog_profile)
                .then(|| crate::refine_bombing::Catalog::load(&db))
                .transpose()?,
            local: true,
            catalog_profile,
            bare_skills,
            drone_skills,
            fighter_skills,
            ordinary_drone_hulls,
            mixed_skills,
            local_types: Some(local_types),
            catalog_modules,
            scrambler_bounds,
        })
    }

    pub fn check_metric(field: &str) -> Result<(), EvaluationError> {
        if Self::METRIC_FIELDS.contains(&field)
            || matches!(
                field,
                Self::FIGHTER_SQUADRONS_METRIC
                    | Self::SHIELD_REPAIR_METRIC
                    | Self::SUSTAINED_SHIELD_REPAIR_METRIC
                    | Self::ARMOR_REPAIR_METRIC
                    | Self::SUBSYSTEM_ATTRIBUTES_METRIC
                    | "tactical_mode"
                    | "hp"
                    | "resonance"
                    | "ehp"
            )
        {
            Ok(())
        } else {
            Err(EvaluationError::new(
                "unsupported_metric",
                format!("metrics.{field}"),
                "this metric is outside the qualified Refine comparison",
            ))
        }
    }
}

impl EvaluationEngine for RefineEvaluator {
    fn evaluate(&self, fit: &Fit, scenario: &Scenario) -> Result<Evaluation, EvaluationError> {
        self.evaluate_with_pilot(fit, scenario, false, CalculationRequest::Fitting(None))
            .map(|result| result.fitting().0)
    }
}

impl RefineEvaluator {
    #[cfg(feature = "mcp-preview")]
    pub(crate) fn evaluate_with_rah_incoming_damage(
        &self,
        fit: &Fit,
        scenario: &Scenario,
        weights: [f64; 4],
    ) -> Result<Evaluation, EvaluationError> {
        let profile = crate::refine_tank::damage_profile(weights)?;
        self.evaluate_with_pilot(
            fit,
            scenario,
            false,
            CalculationRequest::Fitting(Some(profile)),
        )
        .map(|result| result.fitting().0)
    }

    pub fn evaluate_warp_scramblers(
        &self,
        fit: &Fit,
        scenario: &Scenario,
    ) -> Result<Evaluation, EvaluationError> {
        self.evaluate_with_pilot(fit, scenario, false, CalculationRequest::WarpScramblers)
            .map(|result| result.fitting().0)
    }

    /// Read the effective tactical mode of a bare Confessor.
    pub fn evaluate_tactical_mode(
        &self,
        fit: &Fit,
        scenario: &Scenario,
    ) -> Result<Evaluation, EvaluationError> {
        if !self.local || !refine_data::bare_confessor(fit) {
            return Err(EvaluationError::new(
                "unsupported_mode_fit",
                "fit",
                "Use a bare Confessor (34317) for tactical mode metrics.",
            ));
        }
        self.evaluate_with_pilot(fit, scenario, false, CalculationRequest::TacticalMode)
            .map(|result| result.fitting().0)
    }

    /// Evaluate the bounded development tank comparison with the same fit state.
    pub fn evaluate_with_tank(
        &self,
        fit: &Fit,
        scenario: &Scenario,
    ) -> Result<(Evaluation, crate::TankEvaluation), EvaluationError> {
        if scenario.damage_pattern != [25.0; 4] {
            return Err(EvaluationError::new(
                "unsupported_tank_scope",
                "scenario.damage_pattern",
                "The tank comparison requires a uniform incoming damage pattern.",
            ));
        }
        Self::check_kestrel_tank_scope(fit, scenario, self.local)?;
        self.evaluate_with_pilot(fit, scenario, false, CalculationRequest::Tank)
            .map(|result| {
                let (evaluation, tank) = result.fitting();
                (evaluation, tank.expect("requested tank"))
            })
    }

    fn check_kestrel_tank_scope(
        fit: &Fit,
        scenario: &Scenario,
        allow_shield_extender_rig: bool,
    ) -> Result<(), EvaluationError> {
        if fit.ship_type_id != refine_data::KESTREL
            || fit.modules.iter().any(|module| {
                (refine_data::is_scoped_local_module(module.type_id)
                    && !(allow_shield_extender_rig
                        && module.type_id == refine_data::SMALL_CORE_DEFENSE_FIELD_EXTENDER_I))
                    || (refine_data::is_local_weapon(module.type_id) && module.type_id != 499)
            })
            || !scenario.pilot.skill_levels.is_empty()
            || !matches!(scenario.pilot.default_skill_level, 0 | 5)
            || fit
                .modules
                .iter()
                .filter(|module| module.type_id == 2046)
                .count()
                > 1
        {
            return Err(EvaluationError::new(
                "unsupported_tank_scope",
                "metrics",
                "Tank comparison supports Kestrel with at most one Damage Control and All 0 or All 5.",
            ));
        }
        Ok(())
    }

    /// Evaluate fitting and local shield recovery for qualified fits.
    /// Set `include_tank` to also return legacy HP, resonance and EHP metrics.
    pub fn evaluate_shield_repair(
        &self,
        fit: &Fit,
        scenario: &Scenario,
        include_tank: bool,
    ) -> Result<(Evaluation, Option<crate::TankEvaluation>), EvaluationError> {
        self.evaluate_shield_repair_with_security(fit, scenario, include_tank, None)
    }

    pub(crate) fn evaluate_shield_repair_with_security(
        &self,
        fit: &Fit,
        scenario: &Scenario,
        include_tank: bool,
        pilot_security: Option<FitSecStatus>,
    ) -> Result<(Evaluation, Option<crate::TankEvaluation>), EvaluationError> {
        if !self.local {
            return Err(EvaluationError::new(
                "unsupported_metric",
                "metrics.effective_shield_repair_hp_per_s",
                "Use the local or catalog evaluator for this shield repair metric.",
            ));
        }
        let pacifier_security =
            if fit.ship_type_id == refine_data::PACIFIER || pilot_security.is_some() {
                crate::refine_tank::check_pacifier_repair(fit)?;
                // Pyfa's built-in All 5 pilot has security status 5.0.
                Some(pilot_security.unwrap_or(FitSecStatus::MAX))
            } else {
                None
            };
        let cyclone = fit.ship_type_id == crate::refine_tank::CYCLONE;
        if scenario.pilot.default_skill_level != 5
            || !scenario.pilot.skill_levels.is_empty()
            || (scenario.factor_reload
                && !matches!(
                    fit.ship_type_id,
                    refine_data::golem::GOLEM | crate::refine_tank::CYCLONE
                ))
            || scenario.system_security != SystemSecurity::Hisec
            || scenario.implant_source != ImplantSource::Fit
            || (!cyclone && scenario.damage_pattern != [25.0; 4])
        {
            return Err(EvaluationError::new(
                "unsupported_shield_repair_scenario",
                "scenario",
                "Use All 5, high security and fit implants. Uniform incoming damage is required for the Kestrel, Pacifier and Golem. Reload factoring supports the qualified Golem and Cyclone.",
            ));
        }
        if cyclone && scenario.damage_pattern == [0.0; 4] {
            return Err(EvaluationError::new(
                "invalid_damage_pattern",
                "scenario.damage_pattern",
                "Use a positive weight for at least one damage type.",
            ));
        }
        self.evaluate_with_pilot(
            fit,
            scenario,
            false,
            CalculationRequest::ShieldRepair {
                include_tank,
                pacifier_security,
            },
        )
        .map(CalculatedResults::fitting)
    }

    #[cfg(feature = "mcp-preview")]
    pub(crate) fn evaluate_propulsion(
        &self,
        fit: &Fit,
        scenario: &Scenario,
        saved_implants: bool,
    ) -> Result<Evaluation, EvaluationError> {
        if !self.local {
            return Err(EvaluationError::new(
                "unsupported_propulsion_fit",
                "fit",
                "Use the local propulsion evaluator.",
            ));
        }
        crate::refine_propulsion::check_loadout(fit, saved_implants)?;
        self.evaluate_with_pilot(
            fit,
            scenario,
            false,
            CalculationRequest::Propulsion { saved_implants },
        )
        .map(|result| result.fitting().0)
    }

    #[cfg(feature = "mcp-preview")]
    pub(crate) fn evaluate_profiles(
        &self,
        fit: &Fit,
        scenario: &Scenario,
        target: crate::TargetProfile,
        captured: bool,
        include_ship_geometry: bool,
    ) -> Result<crate::ProfileEvaluation, EvaluationError> {
        let target = target.refine_resists()?;
        if captured {
            self.check_captured_scope(fit, scenario, &[4])?;
        } else {
            Self::check_kestrel_tank_scope(fit, scenario, false)?;
        }
        match self.evaluate_with_pilot(
            fit,
            scenario,
            captured,
            CalculationRequest::Profiles {
                target,
                include_ship_geometry,
            },
        )? {
            CalculatedResults::Profiles(result) => Ok(*result),
            _ => unreachable!("requested combat profiles"),
        }
    }
    #[cfg(feature = "mcp-preview")]
    pub(crate) fn evaluate_captured(
        &self,
        fit: &Fit,
        scenario: &Scenario,
    ) -> Result<Evaluation, EvaluationError> {
        if scenario.pilot.default_skill_level == 0 {
            check_saved_skill_comparison(fit, scenario)?;
        } else {
            self.check_captured_fitting(fit, scenario)?;
        }
        self.evaluate_with_pilot(fit, scenario, true, CalculationRequest::Fitting(None))
            .map(|result| result.fitting().0)
    }

    #[cfg(feature = "mcp-preview")]
    pub(crate) fn evaluate_with_overrides(
        &self,
        fit: &Fit,
        scenario: &Scenario,
        values: &[refine_data::AttributeValue],
        cancellation: &tokio_util::sync::CancellationToken,
    ) -> Result<Evaluation, EvaluationError> {
        self.check_captured_fitting(fit, scenario)?;
        let source = self
            .override_sources
            .as_ref()
            .expect("compact fitting source")
            .resolve(values)
            .map_err(|err| {
                EvaluationError::new("evaluation_failed", "attribute_overrides", err.to_string())
            })?;
        if cancellation.is_cancelled() {
            return Err(EvaluationError::new(
                "cancelled",
                "evaluation",
                "The Attribute Editor comparison was cancelled.",
            ));
        }
        self.evaluate_on_source(
            fit,
            scenario,
            true,
            CalculationRequest::Fitting(None),
            &source,
        )
        .map(|result| result.fitting().0)
    }

    #[cfg(feature = "mcp-preview")]
    pub(crate) fn check_captured_fitting(
        &self,
        fit: &Fit,
        scenario: &Scenario,
    ) -> Result<(), EvaluationError> {
        self.check_captured_scope(fit, scenario, &[4, 5])
    }

    #[cfg(feature = "mcp-preview")]
    fn check_captured_scope(
        &self,
        fit: &Fit,
        scenario: &Scenario,
        missile_levels: &[u8],
    ) -> Result<(), EvaluationError> {
        if !supported_captured_pilot(&scenario.pilot, self.skills.iter().copied(), missile_levels) {
            return Err(EvaluationError::new(
                "unsupported_captured_pilot",
                "scenario.pilot",
                format!(
                    "Use default skill level 3 and one of the supported Missile Launcher Operation levels {missile_levels:?}."
                ),
            ));
        }
        check_captured_fit(fit)
    }

    #[cfg(feature = "mcp-preview")]
    pub(crate) fn evaluate_rack_heat(
        &self,
        fit: &Fit,
        scenario: &Scenario,
    ) -> Result<crate::refine_rack_heat::RackHeatEvaluation, EvaluationError> {
        match self.evaluate_with_pilot(fit, scenario, false, CalculationRequest::RackHeat)? {
            CalculatedResults::RackHeat(result) => Ok(result),
            _ => unreachable!("requested rack heat"),
        }
    }

    #[cfg(feature = "mcp-preview")]
    pub(crate) fn evaluate_fitted_ammunition(
        &self,
        fit: &Fit,
        scenario: &Scenario,
        include_modifiers: bool,
    ) -> Result<crate::refine_fitted_ammunition::FittedAmmunitionEvaluation, EvaluationError> {
        match self.evaluate_with_pilot(
            fit,
            scenario,
            false,
            CalculationRequest::FittedAmmunition { include_modifiers },
        )? {
            CalculatedResults::FittedAmmunition(result) => Ok(result),
            _ => unreachable!("requested fitted ammunition"),
        }
    }

    #[cfg(feature = "mcp-preview")]
    pub(crate) fn evaluate_booster_effects(
        &self,
        fit: &Fit,
        scenario: &Scenario,
        include_fitted_boosters: bool,
    ) -> Result<crate::FittedBoosterEvaluation<crate::BoosterEffectsEvaluation>, EvaluationError>
    {
        if !self.local
            || scenario.pilot.default_skill_level != 5
            || !scenario.pilot.skill_levels.is_empty()
            || scenario.factor_reload
            || scenario.implant_source != ImplantSource::Fit
            || scenario.system_security != SystemSecurity::Hisec
            || scenario.damage_pattern != [25.0; 4]
        {
            return Err(EvaluationError::new(
                "unsupported_booster_scenario",
                "scenario",
                "Use All 5, high security, fitted implants, uniform damage and Factor Reload off.",
            ));
        }
        match self.evaluate_with_pilot(
            fit,
            scenario,
            false,
            CalculationRequest::BoosterEffects {
                include_fitted_boosters,
            },
        )? {
            CalculatedResults::BoosterEffects(result) => Ok(result),
            _ => unreachable!("requested booster effects"),
        }
    }

    #[cfg(feature = "mcp-preview")]
    pub(crate) fn evaluate_booster_turret(
        &self,
        fit: &Fit,
        pilot_level: u8,
        include_fitted_boosters: bool,
    ) -> Result<crate::FittedBoosterEvaluation<crate::BoosterTurretEvaluation>, EvaluationError>
    {
        crate::refine_booster::evaluate_merlin(
            &self.source,
            fit,
            pilot_level,
            include_fitted_boosters,
        )
    }

    #[cfg(feature = "mcp-preview")]
    pub(crate) fn evaluate_bombing(
        &self,
        fit: &Fit,
        scenario: &Scenario,
        context: crate::refine_bombing::Context,
    ) -> Result<Box<crate::refine_bombing::Fitted>, EvaluationError> {
        match self.evaluate_with_pilot(
            fit,
            scenario,
            false,
            CalculationRequest::Bombing(context),
        )? {
            CalculatedResults::Bombing(result) => Ok(result),
            _ => unreachable!("requested Bombing stats"),
        }
    }

    /// Compare the qualified Kestrel with and without the fit-wide environment effect.
    #[cfg(feature = "mcp-preview")]
    pub(crate) fn compare_c5_pulsar(
        &self,
        fit: &Fit,
        scenario: &Scenario,
    ) -> Result<Box<crate::C5PulsarEvaluation>, EvaluationError> {
        match self.evaluate_with_pilot(fit, scenario, false, CalculationRequest::C5Pulsar)? {
            CalculatedResults::C5Pulsar(result) => Ok(result),
            _ => unreachable!("requested Class 5 Pulsar comparison"),
        }
    }

    #[cfg(feature = "mcp-preview")]
    pub(crate) fn evaluate_incoming_ecm(
        &self,
        fit: &Fit,
        scenario: &Scenario,
        sources: &crate::refine_incoming_ecm::Sources,
    ) -> Result<crate::IncomingEcmEvaluation, EvaluationError> {
        match self.evaluate_with_pilot(
            fit,
            scenario,
            false,
            CalculationRequest::IncomingEcm(sources),
        )? {
            CalculatedResults::IncomingEcm(result) => Ok(result),
            _ => unreachable!("requested incoming ECM"),
        }
    }

    #[cfg(feature = "mcp-preview")]
    pub(crate) fn evaluate_incoming_repair(
        &self,
        fit: &Fit,
        scenario: &Scenario,
        projections: crate::refine_incoming_targeting::ModuleProjections,
        spool_scale: f64,
    ) -> Result<crate::refine_incoming_targeting::IncomingRepair, EvaluationError> {
        match self.evaluate_with_pilot(
            fit,
            scenario,
            false,
            CalculationRequest::IncomingRepair(projections, spool_scale),
        )? {
            CalculatedResults::IncomingRepair(result) => Ok(result),
            _ => unreachable!("requested projected repair"),
        }
    }

    #[cfg(feature = "mcp-preview")]
    pub(crate) fn evaluate_incoming_targeting(
        &self,
        fit: &Fit,
        scenario: &Scenario,
        projections: crate::refine_incoming_targeting::ModuleProjections,
    ) -> Result<crate::IncomingTargetingEvaluation, EvaluationError> {
        match self.evaluate_with_pilot(
            fit,
            scenario,
            false,
            CalculationRequest::IncomingTargeting(projections),
        )? {
            CalculatedResults::IncomingTargeting(result) => Ok(result),
            _ => unreachable!("requested incoming targeting comparison"),
        }
    }

    /// Evaluate a qualified capacitor schedule from full charge.
    pub fn evaluate_capacitor(
        &self,
        fit: &Fit,
        scenario: &Scenario,
        trace: Option<crate::CapacitorTrace>,
    ) -> Result<crate::CapacitorEvaluation, EvaluationError> {
        if self.local
            && let Some(schedule) =
                crate::refine_scenario::CapacitorSchedule::for_evaluation(fit, self.catalog_profile)
        {
            return schedule.evaluate(&self.source, fit, scenario, trace);
        }
        if scenario.factor_reload {
            return Err(EvaluationError::new(
                "unsupported_capacitor_scope",
                "metrics.factor_reload",
                "Set factor_reload to false outside the qualified Merlin railgun schedule.",
            ));
        }
        if !scenario.projected_modules.is_empty() {
            return Err(EvaluationError::new(
                "unsupported_capacitor_scope",
                "metrics.projected_modules",
                "Use projected modules only with the capacitor projection examples.",
            ));
        }
        if !crate::refine_scenario::is_default_spool(scenario.spool) {
            return Err(EvaluationError::new(
                "unsupported_capacitor_scope",
                "metrics.spool",
                "Use the default spool outside the qualified Vedmak schedule.",
            ));
        }
        crate::refine_scenario::check_scope(fit, scenario, self.local)?;
        match self.evaluate_with_pilot(
            fit,
            scenario,
            false,
            CalculationRequest::Capacitor(trace),
        )? {
            CalculatedResults::Capacitor(result) => Ok(result),
            _ => unreachable!("requested capacitor"),
        }
    }

    /// Evaluate charge series for the qualified Kestrel loadout.
    pub fn evaluate_graph(
        &self,
        fit: &Fit,
        scenario: &Scenario,
        graph: &crate::GraphRequest,
    ) -> Result<crate::GraphEvaluation, EvaluationError> {
        self.evaluate_graph_cancellable(fit, scenario, graph, &|| false)
    }

    pub(crate) fn evaluate_graph_cancellable(
        &self,
        fit: &Fit,
        scenario: &Scenario,
        request: &crate::GraphRequest,
        is_cancelled: &dyn Fn() -> bool,
    ) -> Result<crate::GraphEvaluation, EvaluationError> {
        request.validate()?;
        let allow_offline_cap_recharger = request.series
            == crate::GraphSeries::CapacitorRechargeGjPerS
            && request.x_axis == crate::GraphAxis::Percentage
            && scenario.pilot.default_skill_level == 5;
        self.check_graph_scope(fit, scenario, allow_offline_cap_recharger)?;
        let request = CalculationRequest::Graph {
            request,
            is_cancelled,
        };
        match self.evaluate_with_pilot(fit, scenario, false, request)? {
            CalculatedResults::Graph(result) => Ok(result),
            _ => unreachable!("requested graph"),
        }
    }

    fn check_graph_scope(
        &self,
        fit: &Fit,
        scenario: &Scenario,
        allow_offline_cap_recharger: bool,
    ) -> Result<(), EvaluationError> {
        let mut local_scope = scenario.clone();
        local_scope.damage_pattern = [25.0; 4];
        crate::refine_scenario::check_scope_with_cap_recharger(
            fit,
            &local_scope,
            self.local,
            allow_offline_cap_recharger,
        )
        .map_err(|issue| EvaluationError::new("unsupported_graph_fit", issue.field, issue.detail))
    }

    #[cfg(feature = "mcp-preview")]
    pub(crate) fn evaluate_simulated_timeline_cancellable(
        &self,
        fit: &Fit,
        scenario: &Scenario,
        start_pct: f64,
        is_cancelled: &dyn Fn() -> bool,
    ) -> Result<crate::refine_graph::SimulatedTimeline, EvaluationError> {
        self.check_graph_scope(fit, scenario, false)?;
        match self.evaluate_with_pilot(
            fit,
            scenario,
            false,
            CalculationRequest::SimulatedTimeline {
                start_pct,
                is_cancelled,
            },
        )? {
            CalculatedResults::SimulatedTimeline(result) => Ok(result),
            _ => unreachable!("requested simulated timeline"),
        }
    }

    #[cfg(feature = "mcp-preview")]
    pub(crate) fn evaluate_lock_graph_cancellable(
        &self,
        fit: &Fit,
        scenario: &Scenario,
        request: &crate::LockGraphRequest,
        is_cancelled: &dyn Fn() -> bool,
    ) -> Result<crate::LockGraphEvaluation, EvaluationError> {
        request.validate()?;
        crate::refine_scenario::check_scope(fit, scenario, self.local).map_err(|issue| {
            EvaluationError::new("unsupported_graph_fit", issue.field, issue.detail)
        })?;
        match self.evaluate_with_pilot(
            fit,
            scenario,
            false,
            CalculationRequest::LockGraph {
                request,
                is_cancelled,
            },
        )? {
            CalculatedResults::LockGraph(result) => Ok(result),
            _ => unreachable!("requested Lock Time graph"),
        }
    }

    #[cfg(feature = "mcp-preview")]
    pub(crate) fn evaluate_ecm_burst_graph_cancellable(
        &self,
        fit: &Fit,
        scenario: &Scenario,
        request: &crate::EcmBurstGraphRequest,
        is_cancelled: &dyn Fn() -> bool,
    ) -> Result<crate::EcmBurstGraphEvaluation, EvaluationError> {
        request.validate()?;
        if let Some(index) = fit
            .modules
            .iter()
            .position(|m| m.type_id == 499 && m.charge_type_id != Some(210))
        {
            return Err(EvaluationError::new(
                "unsupported_graph_fit",
                format!("fit.modules[{index}].charge_type_id"),
                "Load Scourge Light Missile (type 210) in each of the example Kestrel's four launchers.",
            ));
        }
        let mut shape = fit.clone();
        for (index, module) in shape.modules.iter_mut().enumerate() {
            if module.type_id == 1969 {
                if module.charge_type_id != Some(29013) {
                    return Err(EvaluationError::new(
                        "unsupported_graph_fit",
                        format!("fit.modules[{index}].charge_type_id"),
                        "Load Scan Resolution Dampening Script 29013.",
                    ));
                }
                if !matches!(
                    module.state.unwrap_or(ModuleState::Active),
                    ModuleState::Active | ModuleState::Online
                ) {
                    return Err(EvaluationError::new(
                        "unsupported_graph_fit",
                        format!("fit.modules[{index}].state"),
                        "Set the dampener active or online.",
                    ));
                }
                module.type_id = match module.slot_index {
                    Some(2) => 1195,
                    Some(3) => 377,
                    _ => {
                        return Err(EvaluationError::new(
                            "unsupported_graph_fit",
                            format!("fit.modules[{index}].slot_index"),
                            "Place dampeners in mid slots 2 or 3.",
                        ));
                    }
                };
                module.charge_type_id = None;
                module.state = Some(ModuleState::Online);
            }
        }
        crate::refine_scenario::check_scope(&shape, scenario, self.local).map_err(|issue| {
            let detail = match issue.field.as_str() {
                "fit" | "fit.modules" => "Use the example Kestrel from describe_environment with its original equipment, no projections and the reported hisec settings.".to_owned(),
                _ => issue.detail,
            };
            EvaluationError::new("unsupported_graph_fit", issue.field, detail)
        })?;
        match self.evaluate_with_pilot(
            fit,
            scenario,
            false,
            CalculationRequest::EcmBurstGraph {
                request,
                is_cancelled,
            },
        )? {
            CalculatedResults::EcmBurstGraph(result) => Ok(result),
            _ => unreachable!("requested ECM Burst graph"),
        }
    }

    #[cfg(feature = "mcp-preview")]
    pub(crate) fn evaluate_mobility_graph_cancellable(
        &self,
        fit: &Fit,
        scenario: &Scenario,
        request: &crate::MobilityGraphRequest,
        is_cancelled: &dyn Fn() -> bool,
    ) -> Result<crate::MobilityGraphEvaluation, EvaluationError> {
        request.validate()?;
        crate::refine_scenario::check_scope(fit, scenario, self.local).map_err(|issue| {
            EvaluationError::new("unsupported_graph_fit", issue.field, issue.detail)
        })?;
        match self.evaluate_with_pilot(
            fit,
            scenario,
            false,
            CalculationRequest::MobilityGraph {
                request,
                is_cancelled,
            },
        )? {
            CalculatedResults::MobilityGraph(result) => Ok(result),
            _ => unreachable!("requested Mobility graph"),
        }
    }

    #[cfg(feature = "mcp-preview")]
    pub(crate) fn evaluate_warp_graph_cancellable(
        &self,
        fit: &Fit,
        scenario: &Scenario,
        request: &crate::WarpGraphRequest,
        is_cancelled: &dyn Fn() -> bool,
    ) -> Result<crate::WarpGraphEvaluation, EvaluationError> {
        request.validate()?;
        crate::refine_scenario::check_scope(fit, scenario, self.local).map_err(|issue| {
            EvaluationError::new("unsupported_graph_fit", issue.field, issue.detail)
        })?;
        match self.evaluate_with_pilot(
            fit,
            scenario,
            false,
            CalculationRequest::WarpGraph {
                request,
                is_cancelled,
            },
        )? {
            CalculatedResults::WarpGraph(result) => Ok(result),
            _ => unreachable!("requested Warp Time graph"),
        }
    }

    #[cfg(feature = "mcp-preview")]
    pub(crate) fn evaluate_ewar_graph_cancellable(
        &self,
        fit: &Fit,
        scenario: &Scenario,
        request: &crate::EwarGraphRequest,
        is_cancelled: &dyn Fn() -> bool,
    ) -> Result<crate::EwarGraphEvaluation, EvaluationError> {
        request.validate()?;
        let expected = request.series.module_type_id();
        if let Some((index, _)) = fit
            .modules
            .iter()
            .enumerate()
            .find(|(_, module)| module.type_id != expected)
        {
            return Err(EvaluationError::new(
                "unsupported_graph_fit",
                format!("fit.modules[{index}].type_id"),
                format!(
                    "The requested {:?} series requires module type {expected}.",
                    request.series
                ),
            ));
        }
        if let Some((index, _)) = fit
            .modules
            .iter()
            .enumerate()
            .find(|(_, module)| module.charge_type_id != request.series.required_charge())
        {
            return Err(EvaluationError::new(
                "unsupported_graph_fit",
                format!("fit.modules[{index}].charge_type_id"),
                request.series.charge_requirement(),
            ));
        }
        if let Some((index, _)) = fit.modules.iter().enumerate().find(|(_, module)| {
            !matches!(
                module.state.unwrap_or(ModuleState::Active),
                ModuleState::Active | ModuleState::Online
            )
        }) {
            return Err(EvaluationError::new(
                "unsupported_graph_fit",
                format!("fit.modules[{index}].state"),
                "Use active or online for an EWAR graph module.",
            ));
        }
        if !self.local
            || fit.ship_type_id != 602
            || !(1..=2).contains(&fit.modules.len())
            || fit.mode_type_id.is_some()
            || !fit.cargo.is_empty()
            || !fit.drones.is_empty()
            || !fit.fighters.is_empty()
            || !fit.implants.is_empty()
            || !fit.boosters.is_empty()
            || !matches!(scenario.pilot.default_skill_level, 0 | 5)
            || !scenario.pilot.skill_levels.is_empty()
            || !scenario.projected_modules.is_empty()
            || scenario.factor_reload
            || fit.modules.iter().enumerate().any(|(i, m)| {
                m.range_m.is_some()
                    || m.spool.is_some()
                    || m.mutation.is_some()
                    || m.slot_index.is_some_and(|p| p != i as u32)
            })
        {
            return Err(EvaluationError::new(
                "unsupported_graph_fit",
                "fit",
                "Use a qualified one- or two-module Kestrel EWAR source with All 0 or All 5 and no projected effects.",
            ));
        }
        match self.evaluate_with_pilot(
            fit,
            scenario,
            false,
            CalculationRequest::EwarGraph {
                request,
                is_cancelled,
            },
        )? {
            CalculatedResults::EwarGraph(result) => Ok(result),
            _ => unreachable!("requested EWAR graph"),
        }
    }

    #[cfg(feature = "mcp-preview")]
    pub(crate) fn evaluate_fighter_range_graph(
        &self,
        fit: &Fit,
        scenario: &Scenario,
        request: &crate::FighterRangeGraphRequest,
        is_cancelled: &dyn Fn() -> bool,
    ) -> Result<crate::FighterRangeGraphEvaluation, EvaluationError> {
        request.validate()?;
        if request.target_revision.is_some() {
            return Err(EvaluationError::new(
                "unsupported_graph_target",
                "metrics.fighter_range_graph.target_revision",
                "Resolve a registered target in its workspace.",
            ));
        }
        match self.evaluate_with_pilot(
            fit,
            scenario,
            false,
            CalculationRequest::FighterRangeGraph {
                request,
                is_cancelled,
            },
        )? {
            CalculatedResults::FighterRangeGraph(result) => Ok(result),
            _ => unreachable!("requested Fighter Range graph"),
        }
    }

    fn evaluate_with_pilot(
        &self,
        fit: &Fit,
        scenario: &Scenario,
        captured: bool,
        request: CalculationRequest<'_>,
    ) -> Result<CalculatedResults, EvaluationError> {
        self.evaluate_on_source(fit, scenario, captured, request, &self.source)
    }

    fn evaluate_on_source(
        &self,
        fit: &Fit,
        scenario: &Scenario,
        captured: bool,
        request: CalculationRequest<'_>,
        source: &Src,
    ) -> Result<CalculatedResults, EvaluationError> {
        #[cfg(feature = "mcp-preview")]
        let ewar_series = match request {
            CalculationRequest::EwarGraph { request, .. } => Some(request.series),
            _ => None,
        };
        #[cfg(feature = "mcp-preview")]
        let ewar_catalog = ewar_series.map(crate::EwarGraphSeries::catalog_module);
        #[cfg(not(feature = "mcp-preview"))]
        let ewar_catalog = None;
        let ewar_request = ewar_catalog.is_some();
        #[cfg(feature = "mcp-preview")]
        let report_request = matches!(request, CalculationRequest::Report(_));
        #[cfg(not(feature = "mcp-preview"))]
        let report_request = false;
        let caracal_report = report_request && fit.ship_type_id == refine_data::CARACAL;
        #[cfg(feature = "mcp-preview")]
        let fitted_modifiers = matches!(
            request,
            CalculationRequest::FittedAmmunition {
                include_modifiers: true
            }
        );
        #[cfg(not(feature = "mcp-preview"))]
        let fitted_modifiers = false;
        #[cfg(feature = "mcp-preview")]
        let ecm_damps = matches!(request, CalculationRequest::EcmBurstGraph { .. })
            && fit.modules.iter().any(|m| m.type_id == 1969);
        #[cfg(not(feature = "mcp-preview"))]
        let ecm_damps = false;
        let fitting = matches!(request, CalculationRequest::Fitting(_));
        #[cfg(feature = "mcp-preview")]
        let compact_light_launcher = if self.local
            && !self.catalog_profile
            && (fitting || matches!(request, CalculationRequest::FittedAmmunition { .. }))
            && fit
                .modules
                .iter()
                .any(|module| module.type_id == refine_data::COMPACT_LIGHT_LAUNCHER.id)
        {
            use crate::refine_fitted_ammunition::{
                KESTREL_VARIATION_LAYOUT, is_kestrel_variation_layout,
            };
            if !is_kestrel_variation_layout(fit) {
                return Err(EvaluationError::new(
                    "unsupported_module_variation_fit",
                    "fit.modules",
                    KESTREL_VARIATION_LAYOUT,
                ));
            }
            if scenario.pilot.default_skill_level != 5
                || !scenario.pilot.skill_levels.is_empty()
                || scenario.factor_reload
                || scenario.system_security != SystemSecurity::Hisec
                || scenario.implant_source != ImplantSource::Fit
                || scenario.damage_pattern != [25.0; 4]
            {
                return Err(EvaluationError::new(
                    "unsupported_module_variation_scenario",
                    "scenario",
                    "Compare the qualified Kestrel variation with All 5, local default settings and Factor Reload off.",
                ));
            }
            Some(&refine_data::COMPACT_LIGHT_LAUNCHER)
        } else {
            None
        };
        #[cfg(feature = "mcp-preview")]
        let bay_survival = matches!(request, CalculationRequest::BaySurvival(_));
        #[cfg(not(feature = "mcp-preview"))]
        let bay_survival = false;
        let captured_fitting = captured && fitting;
        if scenario.factor_reload && !self.local && !captured_fitting {
            return Err(EvaluationError::new(
                "unsupported_reload",
                "scenario.factor_reload",
                "the qualified paper damage uses reload off",
            ));
        }
        #[cfg(feature = "mcp-preview")]
        let fighter_range_graph = matches!(request, CalculationRequest::FighterRangeGraph { .. });
        #[cfg(not(feature = "mcp-preview"))]
        let fighter_range_graph = false;
        #[cfg(feature = "mcp-preview")]
        let rack_heat = matches!(request, CalculationRequest::RackHeat);
        #[cfg(not(feature = "mcp-preview"))]
        let rack_heat = false;
        let allow_hisec = self.local
            || ((report_request || fitted_modifiers)
                && scenario.implant_source == ImplantSource::Fit);
        let vedmak_fitting = self.local
            && !self.catalog_profile
            && fitting
            && refine_scenario::has_vedmak_disintegrator(fit);
        if vedmak_fitting {
            CapacitorSchedule::Disintegrator.check_fit(fit)?;
        }
        let default_level =
            check_scenario(scenario, captured, self.local, allow_hisec, vedmak_fitting)?;
        let warp_scramblers = matches!(request, CalculationRequest::WarpScramblers);
        let scrambler_mutation = refine_scrambler::has_mutation(fit);
        let scrambler_bounds = if warp_scramblers
            || scrambler_mutation && self.scrambler_bounds.is_some()
        {
            if !fitting && !warp_scramblers {
                return Err(EvaluationError::new(
                    "unsupported_mutation",
                    "fit.modules",
                    "Use the default fitting or warp_scramblers comparison for the qualified mutation.",
                ));
            }
            let bounds = self.scrambler_bounds.ok_or_else(|| {
                EvaluationError::new(
                    "unsupported_scrambler_fit",
                    "fit.modules",
                    "Use the qualified local fitting evaluator.",
                )
            })?;
            refine_scrambler::check_fit(fit)?;
            refine_scrambler::check_scenario(scenario)?;
            Some(bounds)
        } else {
            None
        };
        let breacher =
            self.local && !self.catalog_profile && fitting && refine_breacher::has_launcher(fit);
        if breacher {
            refine_breacher::check_fit(fit)?;
            refine_breacher::check_scenario(scenario)?;
        } else if scenario.target_hp.is_some() {
            return Err(EvaluationError::new(
                "unsupported_target_hp",
                "target_hp",
                "Supply target HP for the qualified Tholos with a Small Breacher Pod Launcher.",
            ));
        }
        let thanatos_fitting = self.local
            && (fitting || fighter_range_graph || bay_survival)
            && fit.ship_type_id == refine_fighters::THANATOS;
        let local_fighter_fitting = thanatos_fitting
            && !captured
            && !self.catalog_profile
            && matches!(request, CalculationRequest::Fitting(None));
        let (fighter_shape_issue, fighter_scenario_issue) =
            if thanatos_fitting || fighter_range_graph {
                (
                    if local_fighter_fitting {
                        refine_fighters::local_fitting_shape_issue(fit)
                    } else {
                        refine_fighters::fit_shape_issue(fit)
                    },
                    refine_fighters::fitting_scenario_issue(scenario, bay_survival),
                )
            } else {
                (None, None)
            };
        if fighter_range_graph {
            if let Some((field, detail)) = &fighter_shape_issue {
                return Err(EvaluationError::new(
                    "unsupported_graph_fit",
                    field,
                    *detail,
                ));
            }
            if let Some((field, detail)) = fighter_scenario_issue {
                return Err(EvaluationError::new(
                    "unsupported_graph_pilot",
                    field,
                    detail,
                ));
            }
        }
        let qualified_thanatos =
            thanatos_fitting && fighter_shape_issue.is_none() && fighter_scenario_issue.is_none();
        let qualified_fighter = qualified_thanatos && !fit.fighters.is_empty();
        let fighter_reload = qualified_thanatos && scenario.factor_reload;
        if local_fighter_fitting
            && !fit.fighters.is_empty()
            && !fit.cargo.is_empty()
            && let Some((field, detail)) = fighter_shape_issue
                .as_ref()
                .map(|(field, detail)| (field.as_str(), *detail))
                .or(fighter_scenario_issue)
        {
            return Err(EvaluationError::new("unsupported_fighter", field, detail));
        }
        if thanatos_fitting && scenario.factor_reload {
            if let Some((field, detail)) = &fighter_shape_issue {
                return Err(EvaluationError::new("unsupported_fighter", field, *detail));
            }
            if let Some((field, detail)) = fighter_scenario_issue {
                return Err(EvaluationError::new("unsupported_reload", field, detail));
            }
        }
        let helios_slots =
            if self.local && !self.catalog_profile && fit.ship_type_id == refine_drones::HELIOS {
                match refine_drones::check_helios(fit) {
                    Ok(slots) => Some(slots),
                    Err(issue)
                        if fit
                            .modules
                            .iter()
                            .any(|module| refine_drones::is_travel_module(module.type_id)) =>
                    {
                        return Err(issue);
                    }
                    Err(_) => None,
                }
            } else {
                None
            };
        let helios_travel = helios_slots.is_some() && fitting;
        let hull_modes = match fit.ship_type_id {
            refine_data::CONFESSOR => refine_data::CONFESSOR_MODES,
            34562 => &[34564, 34566, 34570],
            34828 => &[35676, 35677, 35678],
            35683 => &[35686, 35687, 35688],
            89807 => &[90061, 90063, 90065],
            89808 => &[90060, 90062, 90064],
            _ => &[],
        };
        if self.local
            && fit
                .mode_type_id
                .is_some_and(|mode| !hull_modes.contains(&mode))
        {
            return Err(EvaluationError::new(
                "invalid_ship_mode",
                "fit.mode_type_id",
                "The mode is not valid for this hull",
            ));
        }
        if !self.local && fit.modules.len() > 10 {
            return Err(EvaluationError::new(
                "unsupported_fit_shape",
                "fit.modules",
                "the supported Kestrel has ten high, medium and low slots in total",
            ));
        }
        if self.local && fit.modules.len() > 64 {
            return Err(EvaluationError::new(
                "unsupported_fit_shape",
                "fit.modules",
                "The local comparison supports up to 64 modules",
            ));
        }
        let shield_repair = matches!(request, CalculationRequest::ShieldRepair { .. });
        let pacifier_security = match request {
            CalculationRequest::ShieldRepair {
                pacifier_security, ..
            } => pacifier_security,
            _ => None,
        };
        let cyclone_repair = shield_repair && fit.ship_type_id == crate::refine_tank::CYCLONE;
        #[cfg(feature = "mcp-preview")]
        let propulsion = matches!(request, CalculationRequest::Propulsion { .. });
        #[cfg(not(feature = "mcp-preview"))]
        let propulsion = false;
        #[cfg(feature = "mcp-preview")]
        let propulsion_implants = matches!(
            request,
            CalculationRequest::Propulsion {
                saved_implants: true
            }
        );
        #[cfg(not(feature = "mcp-preview"))]
        let propulsion_implants = false;
        #[cfg(feature = "mcp-preview")]
        let booster_effects = matches!(request, CalculationRequest::BoosterEffects { .. });
        #[cfg(not(feature = "mcp-preview"))]
        let booster_effects = false;
        let tempest_fitting =
            self.local && fitting && refine_data::supports_tempest_artillery_fit(fit);
        let rupture_armor =
            self.local && !self.catalog_profile && fitting && refine_data::rupture::applies(fit);
        if rupture_armor {
            refine_data::rupture::check_fit(fit)?;
            refine_data::rupture::check_scenario(scenario)?;
        } else if matches!(request, CalculationRequest::Fitting(Some(_))) {
            return Err(EvaluationError::new(
                "unsupported_reactive_armor_pattern",
                "reactive_armor_pattern",
                "Use the Reactive Armor Hardener pattern with the qualified Rupture fitting comparison.",
            ));
        }
        if self.local
            && !self.catalog_profile
            && !tempest_fitting
            && fit
                .modules
                .iter()
                .any(|module| refine_data::TEMPEST_EFT_MODULES.contains(&module.type_id))
        {
            return Err(EvaluationError::new(
                "unsupported_fit_shape",
                "fit.modules",
                "Use a Tempest with unheated Large Armor Repairer II or 1400mm Howitzer Artillery II and optional EMP L.",
            ));
        }
        let golem = self.local
            && !self.catalog_profile
            && fit.ship_type_id == refine_data::golem::GOLEM
            && (shield_repair || fitting && refine_data::golem::applies(fit));
        if golem {
            refine_data::golem::check_fit(fit)?;
        } else if cyclone_repair {
            crate::refine_tank::check_cyclone_repair(fit)?;
        } else if shield_repair && pacifier_security.is_none() {
            crate::refine_tank::check_crystal_repair(fit)?;
        }
        if self.local && !qualified_fighter && !fit.fighters.is_empty() {
            let explicit_abilities = refine_fighters::has_explicit_abilities(fit);
            if !self.catalog_profile
                || explicit_abilities
                || fit
                    .fighters
                    .iter()
                    .any(|stack| stack.active || stack.quantity > 64)
            {
                let (field, detail) = explicit_abilities
                    .then(|| {
                        if thanatos_fitting {
                            fighter_shape_issue
                        } else {
                            refine_fighters::fit_shape_issue(fit)
                        }
                    })
                    .flatten()
                    .unwrap_or_else(|| (
                        "fit.fighters".into(),
                        "Use up to four Firbolg squadrons of one to six on a Thanatos with an All 5 pilot, default local settings and at most one online Drone Damage Amplifier II.",
                    ));
                return Err(EvaluationError::new("unsupported_fighter", field, detail));
            }
            LocalTypeCatalog::check_stack_count(fit.fighters.len())?;
        }
        // The compact saved-fit evaluator already checked the exact loadout
        // and pilot. Reuse the charge volumes read for its magazine counts.
        #[cfg(feature = "mcp-preview")]
        let saved_cargo = if captured_fitting
            && !self.local
            && !fit.cargo.is_empty()
            && fit.ship_type_id == refine_data::KESTREL
        {
            Some(crate::refine_cargo::ordered_volume(
                &fit.cargo,
                |index, id| {
                    self.saved_missile_volumes.get(&id).copied().ok_or_else(|| {
                    EvaluationError::new(
                        "unsupported_cargo",
                        format!("fit.cargo[{index}].type_id"),
                        "Captured Kestrel fitting supports loose Scourge and Inferno Light Missiles.",
                    )
                })
                },
            )?)
        } else {
            None
        };
        #[cfg(not(feature = "mcp-preview"))]
        let saved_cargo: Option<f64> = None;
        if !booster_effects
            && let Some(field) =
                if self.catalog_profile || qualified_fighter || shield_repair || propulsion_implants
                {
                    fit.unsupported_catalog_equipment(self.local)
                } else {
                    fit.unsupported_equipment(self.local)
                }
            && !(field == "cargo" && (saved_cargo.is_some() || caracal_report))
        {
            return Err(EvaluationError::new(
                "unsupported_equipment",
                format!("fit.{field}"),
                "This equipment is outside the qualified Refine workflow",
            ));
        }
        if self.local && !self.catalog_profile {
            // These equipment types do not receive a mode modifier in the
            // six compared groups. Other combinations stay guarded.
            let mut mode_modules = BTreeSet::new();
            if !hull_modes.is_empty()
                && (!fit.drones.is_empty()
                    || !fit.cargo.is_empty()
                    || fit.modules.iter().any(|module| {
                        !matches!(module.type_id, 377 | 439 | 1195 | 2046)
                            || !mode_modules.insert(module.type_id)
                    }))
            {
                return Err(EvaluationError::new(
                    "unsupported_mode_fit",
                    "fit",
                    "This mode hull equipment is outside the qualified comparison",
                ));
            }
        }
        let bare_skills = self
            .local
            .then(|| self.bare_skills.get(&fit.ship_type_id))
            .flatten();
        if fit.ship_type_id != refine_data::KESTREL && !caracal_report && bare_skills.is_none() {
            if let Some(types) = &self.local_types {
                match types.category(fit.ship_type_id) {
                    None => return Err(unknown_type("fit.ship_type_id", fit.ship_type_id)),
                    Some(6) => (),
                    Some(_) => {
                        return Err(EvaluationError::new(
                            "expected_ship",
                            "fit.ship_type_id",
                            format!("Type {} does not identify a ship.", fit.ship_type_id),
                        ));
                    }
                }
            }
            return Err(EvaluationError::new(
                "unsupported_ship",
                "fit.ship_type_id",
                format!(
                    "type {} is outside this evaluation workflow",
                    fit.ship_type_id
                ),
            ));
        }
        let rocket_family =
            caracal_report || (self.local && supports_local_rocket_fit(fit, fitting));
        #[cfg(feature = "mcp-preview")]
        let rocket_family = rocket_family
            || (self.local
                && fit.ship_type_id == refine_data::CARACAL
                && matches!(request, CalculationRequest::FittedAmmunition { .. }));
        let kestrel = fit.ship_type_id == refine_data::KESTREL;
        let charged_tengu_shape =
            self.local && fitting && crate::refine_tengu::supports_charged_assembly(fit);
        let charged_tengu = charged_tengu_shape
            && scenario.pilot.default_skill_level == 5
            && scenario.pilot.skill_levels.is_empty();
        if charged_tengu_shape && !charged_tengu && !self.catalog_profile {
            return Err(EvaluationError::new(
                "unsupported_pilot",
                "scenario.pilot",
                "Use All 5 for the qualified charged Tengu.",
            ));
        }
        let tengu_assembly =
            self.local && (charged_tengu || crate::refine_tengu::supports_assembly(fit));
        if !kestrel
            && !self.catalog_profile
            && !tengu_assembly
            && !golem
            && !cyclone_repair
            && pacifier_security.is_none()
            && !breacher
            && !vedmak_fitting
            && fit.modules.iter().any(|module| {
                !(refine_data::is_mixed_module(fit.ship_type_id, module.type_id)
                    || rocket_family && module.type_id == refine_data::ROCKET_LAUNCHER_I)
            })
        {
            return Err(EvaluationError::new(
                "unsupported_fit_shape",
                "fit.modules",
                "This hull supports the qualified local module families",
            ));
        }
        if self.local
            && !self.catalog_profile
            && let Some(detail) = refine_data::rifter_extender_scope_issue(fit, false)
        {
            return Err(EvaluationError::new(
                "unsupported_fit_shape",
                "fit.modules",
                detail,
            ));
        }
        if self.local
            && !self.catalog_profile
            && fit.ship_type_id == refine_data::VEXOR
            && fit
                .modules
                .iter()
                .any(|module| matches!(module.type_id, 12056 | refine_data::DUAL_150MM_RAILGUN_I))
            && let Some((field, detail)) = refine_data::vexor_eft_scope_issue(fit)
        {
            return Err(EvaluationError::new("unsupported_fit_shape", field, detail));
        }
        if self.local
            && !self.catalog_profile
            && !ewar_request
            && !ecm_damps
            && !propulsion
            && let Some((index, module)) = fit.modules.iter().enumerate().find(|(_, module)| {
                refine_data::is_scoped_local_module(module.type_id)
                    && !refine_data::supports_local_module(fit.ship_type_id, module.type_id)
            })
        {
            return Err(EvaluationError::new(
                "unsupported_module_hull",
                format!("fit.modules[{index}].type_id"),
                format!(
                    "Module {} on hull {} is outside the qualified local scope",
                    module.type_id, fit.ship_type_id
                ),
            ));
        }
        if self.local
            && !self.catalog_profile
            && !charged_tengu
            && fit.modules.iter().any(|module| {
                refine_data::is_local_weapon(module.type_id)
                    && !refine_data::supports_weapon(fit.ship_type_id, module.type_id)
            })
        {
            return Err(EvaluationError::new(
                "unsupported_weapon_hull",
                "fit.modules",
                "The weapon and hull combination is outside the qualified local scope",
            ));
        }
        let mixed = !ewar_request
            && !ecm_damps
            && !propulsion
            && self.local
            && (scrambler_bounds.is_some()
                || fit.modules.iter().any(|module| {
                    refine_data::is_mixed_module(fit.ship_type_id, module.type_id)
                        && (!kestrel || refine_data::find_module(module.type_id, false).is_none())
                }));
        let qualified_local_settings = scenario.system_security == SystemSecurity::Hisec
            && scenario.implant_source == ImplantSource::Fit;
        #[cfg(feature = "mcp-preview")]
        let qualified_local_settings = qualified_local_settings
            || (self.local
                && fit.ship_type_id == refine_data::CARACAL
                && scenario.system_security == SystemSecurity::Nullsec
                && scenario.implant_source == ImplantSource::Character
                && scenario.pilot.default_skill_level == 5
                && scenario.pilot.skill_levels.is_empty()
                && (matches!(
                    request,
                    CalculationRequest::FittedAmmunition {
                        include_modifiers: false
                    }
                ) || (fitting && !fit.modules.is_empty()))
                && crate::refine_fitted_ammunition::check_caracal(fit, false).is_ok());
        if !caracal_report
            && (!kestrel
                || mixed
                || !fit.drones.is_empty()
                || (!fit.cargo.is_empty() && saved_cargo.is_none()))
            && (!(self.catalog_profile && matches!(scenario.pilot.default_skill_level, 0 | 3 | 5)
                || accepts_local_fit_pilot(self.local, fit, &scenario.pilot))
                || (scenario.factor_reload && !fighter_reload && !golem && !cyclone_repair)
                || !qualified_local_settings
                || (scenario.damage_pattern != [25.0; 4]
                    && !rupture_armor
                    && !bay_survival
                    && !cyclone_repair))
        {
            return Err(EvaluationError::new(
                "unsupported_scenario",
                "scenario",
                "The local hull comparison requires the qualified pilot and fitting settings",
            ));
        }
        let selected_skills = if kestrel || caracal_report || self.catalog_profile {
            &self.skills
        } else {
            bare_skills.unwrap()
        };
        let mut extra_skills = BTreeSet::new();
        if helios_travel {
            extra_skills.extend(refine_drones::HELIOS_TRAVEL_SKILLS);
        }
        if golem {
            extra_skills.extend(refine_data::golem::SKILLS);
        }
        if breacher {
            extra_skills.extend(refine_breacher::SKILLS);
        }
        #[cfg(feature = "mcp-preview")]
        if propulsion {
            extra_skills.insert(crate::refine_propulsion::CLOAKING);
        }
        if cyclone_repair || pacifier_security.is_some() {
            extra_skills.insert(crate::refine_tank::SHIELD_OPERATION);
        }
        if rack_heat || fitted_modifiers {
            extra_skills.insert(refine_data::THERMODYNAMICS);
        }
        if fitted_modifiers {
            // Missile Bombardment, Missile Projection, Guided Missile Precision and Target Navigation Prediction.
            extra_skills.extend([12441, 12442, 20312, 20314]);
        }
        if (shield_repair || propulsion_implants) && !fit.implants.is_empty() {
            extra_skills.extend(refine_data::CRYSTAL_PREREQUISITES);
        }
        if caracal_report {
            extra_skills.extend(refine_data::CARACAL_REPORT_SKILLS);
        } else if rocket_family {
            extra_skills.extend(&self.skills);
        }
        if mixed {
            extra_skills.extend(&self.mixed_skills);
        }
        if vedmak_fitting {
            extra_skills.extend(refine_scenario::DISINTEGRATOR_SKILLS);
        }
        if tempest_fitting && !self.catalog_profile {
            extra_skills.extend(refine_data::tempest::EFFECT_SKILLS);
        }
        if rupture_armor {
            extra_skills.extend(refine_data::rupture::SKILLS);
        }
        if qualified_fighter {
            extra_skills.extend(&self.fighter_skills);
        }
        if bay_survival && (!fit.drones.is_empty() || qualified_fighter) {
            extra_skills.extend([
                refine_data::DRONE_DURABILITY_SKILL,
                refine_data::DRONE_NAVIGATION_SKILL,
            ]);
            if !fit.drones.is_empty() {
                extra_skills.insert(refine_data::DRONE_SHARPSHOOTING);
            }
        }
        if fighter_range_graph {
            extra_skills.insert(3428);
        }
        let need_capacitor_skills = matches!(
            request,
            CalculationRequest::Capacitor(_) | CalculationRequest::Graph { .. }
        );
        #[cfg(feature = "mcp-preview")]
        let need_capacitor_skills = need_capacitor_skills
            || matches!(
                request,
                CalculationRequest::SimulatedTimeline { .. } | CalculationRequest::C5Pulsar
            );
        if need_capacitor_skills || booster_effects {
            extra_skills.extend(refine_data::CAPACITOR_SKILLS);
        }
        #[cfg(feature = "mcp-preview")]
        if matches!(request, CalculationRequest::Report(_)) {
            extra_skills.extend(refine_data::extra_report_skills());
        }
        #[cfg(feature = "mcp-preview")]
        if matches!(request, CalculationRequest::Report(options) if options.efs) {
            extra_skills.extend(refine_data::EFS_CHARACTER_SKILLS);
        }
        #[cfg(feature = "mcp-preview")]
        if matches!(request, CalculationRequest::IncomingTargeting(_)) {
            extra_skills.extend([3428, 3431]);
        }
        #[cfg(feature = "mcp-preview")]
        if matches!(request, CalculationRequest::LockGraph { .. }) {
            extra_skills.insert(3431);
        }
        #[cfg(feature = "mcp-preview")]
        if propulsion
            || matches!(
                request,
                CalculationRequest::MobilityGraph { .. }
                    | CalculationRequest::Profiles {
                        include_ship_geometry: true,
                        ..
                    }
            )
        {
            extra_skills.extend(refine_data::PROPULSION_SPEED_SKILLS);
        }
        #[cfg(feature = "mcp-preview")]
        if matches!(request, CalculationRequest::MobilityGraph { .. }) {
            extra_skills.extend([3327, 3453]);
        }
        #[cfg(feature = "mcp-preview")]
        if matches!(request, CalculationRequest::WarpGraph { .. }) {
            extra_skills.extend(refine_data::CAPACITOR_SKILLS);
            extra_skills.extend(refine_data::WARP_GRAPH_SKILLS);
        }
        #[cfg(feature = "mcp-preview")]
        if matches!(request, CalculationRequest::EwarGraph { .. }) || ecm_damps {
            extra_skills.extend([3428, 19759, 19760, 19766]);
        }
        #[cfg(feature = "mcp-preview")]
        if let Some(skill) = ewar_series.and_then(crate::EwarGraphSeries::bonus_skill) {
            extra_skills.insert(skill);
        }
        #[cfg(feature = "mcp-preview")]
        if matches!(request, CalculationRequest::IncomingEcm(_)) {
            extra_skills.insert(crate::refine_incoming_ecm::GRAVIMETRIC_COMPENSATION);
        }
        let tank_skills = match request {
            CalculationRequest::Tank | CalculationRequest::Graph { .. } => true,
            #[cfg(feature = "mcp-preview")]
            CalculationRequest::Profiles { .. }
            | CalculationRequest::SimulatedTimeline { .. }
            | CalculationRequest::C5Pulsar
            | CalculationRequest::Bombing(_)
            | CalculationRequest::EcmBurstGraph { .. } => true,
            _ => false,
        };
        if tank_skills || shield_repair || booster_effects {
            extra_skills.extend(refine_data::TANK_SKILLS);
        }
        if charged_tengu {
            extra_skills.insert(refine_data::SHIELD_MANAGEMENT);
        }
        if booster_effects {
            extra_skills.extend(refine_data::BLUE_PILL_SKILLS);
        }
        #[cfg(feature = "mcp-preview")]
        if matches!(
            request,
            CalculationRequest::BoosterEffects {
                include_fitted_boosters: true
            }
        ) && !fit.boosters.is_empty()
        {
            extra_skills.insert(refine_data::BIOLOGY);
        }
        let active_drones = refine_drones::collect_skills(
            fit,
            &scenario.pilot,
            &self.drone_skills,
            &self.ordinary_drone_hulls,
            self.catalog_profile,
            &mut extra_skills,
        )?;
        // The ninth amplifier still changes Pyfa damage. Refine keeps at most
        // eight stacking-penalized modifiers for an attribute.
        if active_drones
            && fit
                .modules
                .iter()
                .filter(|module| {
                    module.type_id == refine_data::DRONE_DAMAGE_AMPLIFIER_II
                        && module.state != Some(ModuleState::Offline)
                })
                .count()
                > 8
        {
            return Err(EvaluationError::new(
                "unsupported_drone_damage_stacking",
                "fit.modules",
                "Drone damage comparison supports up to eight online Drone Damage Amplifier II modules",
            ));
        }
        // Propulsion accepts a validated full saved pilot. Only skills in the
        // prepared source can affect this assembly and its fitting requirements.
        if self.local && !propulsion {
            for id in scenario.pilot.skill_levels.keys() {
                if selected_skills.binary_search(id).is_err() && !extra_skills.contains(id) {
                    return Err(EvaluationError::new(
                        "unsupported_skill",
                        format!("scenario.pilot.skill_levels.{id}"),
                        format!("Skill {id} is outside the local comparison"),
                    ));
                }
            }
        }

        let cargo_used = match &self.local_types {
            Some(types) => types.cargo_used(&fit.cargo)?,
            None => 0.0,
        };
        let mut sol = if self.catalog_profile || fighter_reload || fighter_range_graph || rack_heat
        {
            SolOwned::new_with_pyfa_compatibility(source)
        } else {
            SolOwned::new_with_pyfa_fitting(source)
        };
        sol.set_sec_zone(match (request, scenario.system_security) {
            #[cfg(feature = "mcp-preview")]
            (CalculationRequest::C5Pulsar, _) => SecZone::WSpace,
            #[cfg(feature = "mcp-preview")]
            (CalculationRequest::Bombing(context), _)
                if context.space == crate::refine_bombing::Space::Wspace =>
            {
                SecZone::WSpace
            }
            (_, SystemSecurity::Hisec) if allow_hisec => SecZone::HiSec(SecZoneCorruption::None),
            _ => SecZone::NullSec,
        });
        if vedmak_fitting {
            sol.set_default_spool(refine_scenario::native_spool(scenario.spool));
        }
        if rupture_armor
            || matches!(request, CalculationRequest::Graph { request, .. } if request.series.uses_incoming_damage())
        {
            sol.set_default_incoming_dps(crate::refine_tank::damage_profile(
                scenario.damage_pattern,
            )?);
        }
        let tactical_mode = matches!(request, CalculationRequest::TacticalMode);
        let breacher_target = scenario
            .target_hp
            .map(|hp| refine_breacher::add_target(&mut sol, hp))
            .transpose()?;
        let mut calculation = sol.add_fit();
        if let Some(security) = pacifier_security {
            calculation.set_sec_status(security);
        }
        calculation.set_ship(item_id(fit.ship_type_id), None, None);
        if let CalculationRequest::Fitting(Some(profile)) = request {
            calculation.set_reactive_incoming_dps(Some(profile));
        }
        #[cfg(feature = "mcp-preview")]
        if !self.local && matches!(request, CalculationRequest::Report(options) if options.efs) {
            calculation.set_character(item_id(refine_data::LOCAL_CHARACTER));
        }
        let mut fighter_ids = Vec::new();
        let mut missing_stowed_fighter = false;
        let mut empty_fighter_error = None;
        if self.local {
            calculation.set_character(item_id(refine_data::LOCAL_CHARACTER));
            if (self.catalog_profile || tactical_mode)
                && let Some(mode) = fit.mode_type_id.or_else(|| hull_modes.first().copied())
            {
                calculation.set_stance(item_id(mode));
            }
            for implant in &fit.implants {
                calculation
                    .add_implant(item_id(implant.type_id))
                    .set_state(implant.active.unwrap_or(true));
            }
            for (index, stack) in fit.fighters.iter().enumerate() {
                if qualified_fighter {
                    fighter_ids.push(refine_fighters::add(&mut calculation, stack));
                    continue;
                }
                let count = CountNz::from_u32_checked(stack.quantity).ok();
                if let Some(types) = &self.local_types
                    && let Err(error) = types.stack_volume(index, stack.type_id)
                {
                    if count.is_some() {
                        missing_stowed_fighter = true;
                    } else {
                        empty_fighter_error.get_or_insert(error);
                    }
                    continue;
                }
                let Some(count) = count else { continue };
                let Ok(type_id) = i32::try_from(stack.type_id) else {
                    missing_stowed_fighter = true;
                    continue;
                };
                calculation
                    .add_fighter(
                        ItemTypeId::from_i32(type_id),
                        refine_core::MinionState::InBay,
                        None,
                        None,
                    )
                    .set_count_override(Some(count));
            }
        }
        let skills = selected_skills
            .iter()
            .copied()
            .chain(
                extra_skills
                    .into_iter()
                    .filter(|id| selected_skills.binary_search(id).is_err()),
            )
            .map(|id| {
                let level = match scenario.pilot.skill_levels.get(&id) {
                    Some(&level) => {
                        SkillLevel::from_i32_checked(i32::from(level)).map_err(|error| {
                            EvaluationError::new(
                                "invalid_skill_level",
                                format!("scenario.pilot.skill_levels.{id}"),
                                error.to_string(),
                            )
                        })?
                    }
                    None => default_level,
                };
                calculation
                    .add_skill(item_id(id), level)
                    .map(|skill| skill.get_item_id())
                    .map_err(|error| engine_error("scenario.pilot", error))
            })
            .collect::<Result<HashSet<_>, _>>()?;

        let mut occupied = BTreeSet::new();
        let mut modules = Vec::with_capacity(fit.modules.len());
        let mut module_ids = Vec::with_capacity(fit.modules.len());
        let mut fitted_per_rack = [0.0; Slot::Subsystem as usize + 1];
        for (index, module) in fit.modules.iter().enumerate() {
            if vedmak_fitting {
                let fitted = CapacitorSchedule::Disintegrator
                    .add_module(&mut calculation, module.spool)?
                    .expect("the qualified disintegrator schedule has one module");
                module_ids.push(fitted.get_item_id());
                fitted_per_rack[Slot::High as usize] += 1.0;
                modules.push(ResolvedModule {
                    type_id: module.type_id,
                    charge_type_id: module.charge_type_id,
                    slot: Slot::High,
                    slot_index: Some(0),
                    state: ModuleState::Active,
                });
                continue;
            }
            let slotted;
            let module = if let Some(slots) = helios_slots
                && module.slot_index.is_none()
            {
                slotted = Module {
                    slot_index: Some(slots[index]),
                    ..module.clone()
                };
                &slotted
            } else {
                module
            };
            #[cfg(feature = "mcp-preview")]
            let report_module = report_request && module.type_id == refine_data::REPORT_MWD;
            #[cfg(not(feature = "mcp-preview"))]
            let report_module = false;
            let catalog = if report_module
                || (cyclone_repair
                    && module.type_id == crate::refine_tank::ANCILLARY_SHIELD_BOOSTER)
            {
                Some(refine_data::CatalogModule {
                    rack: 13,
                    active: true,
                })
            } else if let Some(catalog) = ewar_catalog {
                Some(catalog)
            } else if ecm_damps && module.type_id == 1969 {
                Some(refine_data::CatalogModule {
                    rack: 13,
                    active: true,
                })
            } else if tengu_assembly
                && crate::refine_tengu::subsystem_kind(module.type_id).is_some()
            {
                Some(refine_data::CatalogModule {
                    rack: 3772,
                    active: false,
                })
            } else if charged_tengu && module.type_id == refine_data::HEAVY_MISSILE_LAUNCHER_II {
                Some(refine_data::CatalogModule {
                    rack: 12,
                    active: true,
                })
            } else if golem {
                refine_data::golem::catalog_module(module.type_id)
            } else if breacher {
                Some(refine_data::CatalogModule {
                    rack: 12,
                    active: true,
                })
            } else {
                self.catalog_modules.get(&module.type_id).copied()
            };
            let admission = match scrambler_bounds.filter(|_| module.mutation.is_some()) {
                Some(bounds) => ModuleAdmission::ScramblerMutation(bounds),
                None => {
                    #[cfg(feature = "mcp-preview")]
                    if let Some(support) = compact_light_launcher.filter(|s| s.id == module.type_id)
                    {
                        ModuleAdmission::Qualified(support)
                    } else {
                        ModuleAdmission::Ordinary(catalog)
                    }
                    #[cfg(not(feature = "mcp-preview"))]
                    ModuleAdmission::Ordinary(catalog)
                }
            };
            let (resolved, id) = add_module_admitted(
                &mut calculation,
                index,
                module,
                &mut occupied,
                self.local,
                rocket_family,
                admission,
            )
            .map_err(|error| {
                if error.code == "unsupported_module"
                    && self
                        .local_types
                        .as_ref()
                        .is_some_and(|types| types.category(module.type_id).is_none())
                {
                    return unknown_type(error.field, module.type_id);
                }
                error
            })?;
            module_ids.push(id);
            fitted_per_rack[resolved.slot as usize] += 1.0;
            modules.push(resolved);
        }
        let mut drone_row_ids = Vec::new();
        refine_drones::add(
            &mut calculation,
            &fit.drones,
            bay_survival.then_some(&mut drone_row_ids),
        )?;

        #[cfg(feature = "mcp-preview")]
        if let CalculationRequest::BaySurvival(is_cancelled) = request {
            return crate::refine_bay_survival::measure(
                &mut sol,
                fit,
                &drone_row_ids,
                &fighter_ids,
                crate::refine_tank::damage_profile(scenario.damage_pattern)?,
                is_cancelled,
            )
            .map(CalculatedResults::BaySurvival);
        }

        let validation = calculation.validate_verbose(
            &ValOptions::with_override_capacity(false, 16)
                .with_override(ValKind::NotLoadedItem, Enabled)
                .with_override(ValKind::SkillReqs, Enabled)
                .with_override(ValKind::Cpu, Enabled)
                .with_override(ValKind::Powergrid, Enabled)
                .with_override(ValKind::MaxGroupFitted, Enabled)
                .with_override(ValKind::MaxGroupOnline, Enabled)
                .with_override(ValKind::MaxGroupActive, Enabled)
                .with_override(ValKind::MaxTypeFitted, Enabled)
                .with_override(ValKind::HighSlotCount, Enabled)
                .with_override(ValKind::MidSlotCount, Enabled)
                .with_override(ValKind::LowSlotCount, Enabled)
                .with_override(ValKind::RigSize, Enabled)
                .with_override(ValKind::ShipLimit, Enabled)
                .with_override(ValKind::LauncherSlotCount, Enabled)
                .with_override(ValKind::TurretSlotCount, Enabled)
                .with_override(ValKind::ChargeGroup, Enabled)
                .with_override(ValKind::ChargeVolume, Enabled)
                .with_override(ValKind::ModuleState, Enabled),
        );
        if missing_stowed_fighter || validation.not_loaded_item.is_failed() {
            return Err(engine_error(
                "fit",
                "Refine could not load a supported type",
            ));
        }
        if self.catalog_profile
            && (validation.charge_group.is_failed() || validation.charge_volume.is_failed())
        {
            return Err(EvaluationError::new(
                "incompatible_charge",
                "fit.modules",
                "A charge does not fit its module",
            ));
        }
        if validation.module_state.is_failed() {
            if self.local
                && let ValResult::Failed(ref failure) = validation.module_state
            {
                let index = failure
                    .modules
                    .iter()
                    .filter_map(|item| module_ids.iter().position(|id| *id == item.module_id))
                    .min()
                    .unwrap_or(0);
                return Err(EvaluationError::new(
                    "invalid_module_state",
                    format!("fit.modules[{index}].state"),
                    "This module does not support the requested state",
                ));
            }
            return Err(engine_error(
                "fit.modules",
                "Refine could not apply a supported state",
            ));
        }
        if !self.local
            && (validation.max_group_fitted.is_failed()
                || validation.max_group_online.is_failed()
                || validation.max_group_active.is_failed()
                || validation.max_type_fitted.is_failed()
                || validation.high_slot_count.is_failed()
                || validation.mid_slot_count.is_failed()
                || validation.low_slot_count.is_failed())
        {
            return Err(EvaluationError::new(
                "unsupported_fitting_restriction",
                "fit.modules",
                "the fit exceeds a slot or group limit outside the qualified workflow",
            ));
        }
        #[cfg(feature = "mcp-preview")]
        if let CalculationRequest::Report(options) = request {
            return crate::refine_report::measure(&mut calculation, options)
                .map(Box::new)
                .map(CalculatedResults::Report);
        }
        #[cfg(feature = "mcp-preview")]
        if rack_heat {
            return crate::refine_rack_heat::measure(&mut sol, modules, module_ids)
                .map(CalculatedResults::RackHeat);
        }
        #[cfg(feature = "mcp-preview")]
        if let CalculationRequest::FittedAmmunition { include_modifiers } = request {
            return crate::refine_fitted_ammunition::measure(
                &mut sol,
                fit.ship_type_id,
                modules,
                module_ids,
                include_modifiers,
            )
            .map(CalculatedResults::FittedAmmunition);
        }
        #[cfg(feature = "mcp-preview")]
        if let CalculationRequest::BoosterEffects {
            include_fitted_boosters,
        } = request
        {
            if let Some(booster) = fit.boosters.first() {
                crate::refine_booster::install(&mut calculation, booster)?;
            }
            return crate::refine_booster::measure(
                &mut calculation,
                scenario.damage_pattern,
                include_fitted_boosters,
            )
            .map(CalculatedResults::BoosterEffects);
        }
        #[cfg(feature = "mcp-preview")]
        if let CalculationRequest::Bombing(context) = request {
            let recipient = calculation.get_fit_id();
            let catalog = self.bombing_catalog.ok_or_else(|| {
                EvaluationError::new(
                    "unsupported_bombing_fit",
                    "fit",
                    "The Bombing comparison needs the local game catalog.",
                )
            })?;
            return crate::refine_bombing::measure(&mut sol, recipient, context, catalog)
                .map(CalculatedResults::Bombing);
        }
        #[cfg(feature = "mcp-preview")]
        if matches!(request, CalculationRequest::C5Pulsar) {
            return crate::refine_environment::compare(&mut calculation)
                .map(Box::new)
                .map(CalculatedResults::C5Pulsar);
        }
        #[cfg(feature = "mcp-preview")]
        if let CalculationRequest::IncomingEcm(sources) = request {
            let recipient = calculation.get_fit_id();
            return crate::refine_incoming_ecm::measure(&mut sol, recipient, sources)
                .map(CalculatedResults::IncomingEcm);
        }
        #[cfg(feature = "mcp-preview")]
        if let CalculationRequest::IncomingRepair(projections, scale) = request {
            let recipient = calculation.get_fit_id();
            return crate::refine_incoming_targeting::measure_repair(
                &mut sol,
                recipient,
                projections,
                scale,
            )
            .map(CalculatedResults::IncomingRepair);
        }
        #[cfg(feature = "mcp-preview")]
        if let CalculationRequest::IncomingTargeting(projections) = request {
            let recipient = calculation.get_fit_id();
            return crate::refine_incoming_targeting::measure(&mut sol, recipient, projections)
                .map(CalculatedResults::IncomingTargeting);
        }
        if let CalculationRequest::Capacitor(trace) = request {
            let capacitor =
                crate::refine_scenario::measure(&mut calculation, scenario.factor_reload, trace)?;
            return Ok(CalculatedResults::Capacitor(capacitor));
        }
        #[cfg(feature = "mcp-preview")]
        if let CalculationRequest::FighterRangeGraph {
            request,
            is_cancelled,
        } = request
        {
            let source = calculation.get_fit_id();
            return crate::refine_fighter_damage::measure_range(
                &mut sol,
                fit,
                &source,
                &fighter_ids,
                request,
                is_cancelled,
            )
            .map(CalculatedResults::FighterRangeGraph);
        }
        #[cfg(feature = "mcp-preview")]
        if let CalculationRequest::SimulatedTimeline {
            start_pct,
            is_cancelled,
        } = request
        {
            return crate::refine_graph::measure_simulated_timeline(
                &mut calculation,
                start_pct,
                is_cancelled,
            )
            .map(CalculatedResults::SimulatedTimeline);
        }
        if let CalculationRequest::Graph {
            request,
            is_cancelled,
        } = request
        {
            return crate::refine_graph::measure(&mut calculation, request, is_cancelled)
                .map(CalculatedResults::Graph);
        }
        #[cfg(feature = "mcp-preview")]
        if let CalculationRequest::WarpGraph {
            request,
            is_cancelled,
        } = request
        {
            return crate::refine_graph::measure_warp(&mut calculation, request, is_cancelled)
                .map(CalculatedResults::WarpGraph);
        }
        #[cfg(feature = "mcp-preview")]
        if let CalculationRequest::LockGraph {
            request,
            is_cancelled,
        } = request
        {
            return crate::refine_graph::measure_lock(&mut calculation, request, is_cancelled)
                .map(CalculatedResults::LockGraph);
        }
        #[cfg(feature = "mcp-preview")]
        if let CalculationRequest::EcmBurstGraph {
            request,
            is_cancelled,
        } = request
        {
            return crate::refine_graph::measure_ecm_burst(&mut calculation, request, is_cancelled)
                .map(CalculatedResults::EcmBurstGraph);
        }
        #[cfg(feature = "mcp-preview")]
        if let CalculationRequest::MobilityGraph {
            request,
            is_cancelled,
        } = request
        {
            return crate::refine_graph::measure_mobility(&mut calculation, request, is_cancelled)
                .map(CalculatedResults::MobilityGraph);
        }
        #[cfg(feature = "mcp-preview")]
        if let CalculationRequest::EwarGraph {
            request,
            is_cancelled,
        } = request
        {
            return crate::refine_graph::measure_ewar(&mut calculation, request, is_cancelled)
                .map(CalculatedResults::EwarGraph);
        }
        let mut missing_skills = BTreeMap::<TypeId, [u8; 2]>::new();
        if let ValResult::Failed(failure) = validation.skill_reqs {
            for item in failure.items {
                if skills.contains(&item.item_id) {
                    continue;
                }
                for skill in item.missing_skills {
                    let id = from_item_id(skill.skill_type_id)?;
                    let actual = skill.current_lvl.map_or(0, SkillLevel::into_u8);
                    let required = skill.required_lvl.into_u8();
                    let levels = missing_skills.entry(id).or_insert([actual, required]);
                    levels[1] = levels[1].max(required);
                }
            }
        }
        let mut fitting_issues: Vec<String> = [
            (Resource::CpuTf, validation.cpu.is_failed()),
            (Resource::PowergridMw, validation.powergrid.is_failed()),
        ]
        .into_iter()
        .filter(|&(_, failed)| failed)
        .map(|(resource, _)| resource.issue().to_owned())
        .collect();

        #[cfg(feature = "mcp-preview")]
        let propulsion = propulsion
            .then(|| crate::refine_propulsion::measure(&mut calculation))
            .transpose()?
            .map(Box::new);
        #[cfg(not(feature = "mcp-preview"))]
        let propulsion = None;
        let subsystem_attributes = if charged_tengu {
            let field = "metrics.subsystem_attributes";
            let hp = calculation
                .stats()
                .get_stat_hp()
                .map_err(|error| engine_error(field, error))?;
            let capacitor = calculation
                .get_ship()
                .ok_or_else(|| engine_error(field, "Refine supplied no fitted ship"))?
                .get_attr(&refine_data::aid(482))
                .map_err(|error| engine_error(field, error))?;
            Some(Box::new(crate::SubsystemAttributes {
                shield_hp: hp.shield.buffer.into_f64(),
                armor_hp: hp.armor.buffer.into_f64(),
                capacitor_gj: capacitor.modified.into_f64(),
            }))
        } else {
            None
        };
        let mut stats = calculation.stats();
        let (
            effective_shield_repair_hp_per_s,
            effective_sustained_shield_repair_hp_per_s,
            shield_recharge,
        ) = if cyclone_repair {
            let (recharge, reinforced, sustained) =
                crate::refine_tank::cyclone_shield_recharge(&mut stats, scenario)?;
            (Some(reinforced), Some(sustained), Some(Box::new(recharge)))
        } else if shield_repair {
            let effective = crate::refine_tank::effective_repair(
                &mut stats,
                scenario.damage_pattern,
                crate::refine_tank::RepairLayer::Shield,
            )?;
            (Some(effective), None, None)
        } else {
            (None, None, None)
        };
        let effective_armor_repair_hp_per_s = (tempest_fitting || rupture_armor)
            .then(|| {
                crate::refine_tank::effective_repair(
                    &mut stats,
                    scenario.damage_pattern,
                    crate::refine_tank::RepairLayer::Armor,
                )
            })
            .transpose()?;
        let armor_resonance = rupture_armor
            .then(|| {
                crate::refine_tank::hp_and_resonance(&mut stats)
                    .map(|(_, layers)| Box::new(layers.armor))
            })
            .transpose()?;
        let resource = |stat: StatResource| {
            stat.output
                .map(|output| [stat.used.into_f64(), output.into_f64()])
        };
        let slot = |stat: StatSlot| {
            stat.total
                .map(|total| [f64::from(stat.used.into_u32()), f64::from(total.into_u32())])
        };
        // Refine includes holes before the last module in rack usage. Pyfa counts
        // fitted modules, while still preserving their positions.
        let rack = |stat: StatSlot, kind: Slot| {
            stat.total
                .map(|total| [fitted_per_rack[kind as usize], f64::from(total.into_u32())])
        };
        let mut resources: BTreeMap<Resource, [f64; 2]> = [
            (Resource::CpuTf, resource(stats.get_stat_cpu())),
            (Resource::PowergridMw, resource(stats.get_stat_powergrid())),
            (
                Resource::HighSlots,
                rack(stats.get_stat_high_slots(), Slot::High),
            ),
            (
                Resource::MedSlots,
                rack(stats.get_stat_mid_slots(), Slot::Med),
            ),
            (
                Resource::LowSlots,
                rack(stats.get_stat_low_slots(), Slot::Low),
            ),
            (
                Resource::RigSlots,
                rack(stats.get_stat_rig_slots(), Slot::Rig),
            ),
            (
                Resource::TurretHardpoints,
                slot(stats.get_stat_turret_slots()),
            ),
            (
                Resource::LauncherHardpoints,
                slot(stats.get_stat_launcher_slots()),
            ),
        ]
        .into_iter()
        .map(|(kind, values)| {
            values.map(|pair| (kind, pair)).ok_or_else(|| {
                engine_error(
                    format!("resources.{}", kind.issue()),
                    "Refine supplied no total",
                )
            })
        })
        .collect::<Result<_, _>>()?;
        let damage = stats.get_stat_dmg(
            Default::default(),
            if (self.local || captured_fitting) && scenario.factor_reload && !cyclone_repair {
                StatTimeOptions::Sim(StatTimeOptionsSim {
                    rearm_minions: fighter_reload.then_some(RearmMinion::OnFirstEmpty),
                    ..Default::default()
                })
            } else {
                Default::default()
            },
            StatCritOptions::Exclude,
        );
        if let Some(used) = saved_cargo {
            let hold = [
                used,
                crate::refine_resources::cargo_capacity(&mut calculation)?,
            ];
            resources.insert(Resource::CargoM3, hold);
            if crate::refine_resources::is_over_capacity(hold) {
                fitting_issues.push(Resource::CargoM3.issue().to_owned());
            }
        }
        if self.local {
            crate::refine_resources::add_local_resources(
                &mut calculation,
                &mut resources,
                cargo_used,
            )?;
            // Empty rows reach the legacy catalog check because they have no native squadron.
            if let Some(error) = empty_fighter_error {
                return Err(error);
            }
            fitting_issues = resources
                .iter()
                .filter(|(_, values)| crate::refine_resources::is_over_capacity(**values))
                .map(|(resource, _)| resource.issue().to_owned())
                .collect();
            let mut fit_ids = HashSet::new();
            let mut state_ids = HashSet::new();
            if let ValResult::Failed(failure) = validation.max_group_fitted {
                for group in failure.groups {
                    fit_ids.extend(group.items.into_iter().map(|item| item.item_id));
                }
            }
            if let ValResult::Failed(failure) = validation.max_type_fitted {
                for group in failure.item_types {
                    fit_ids.extend(group.items.into_iter().map(|item| item.item_id));
                }
            }
            if let ValResult::Failed(failure) = validation.rig_size {
                fit_ids.extend(failure.rig_sizes.into_iter().map(|entry| entry.rig_id));
            }
            if let ValResult::Failed(failure) = validation.ship_limit {
                fit_ids.extend(failure.items.into_iter().map(|item| item.item_id));
            }
            for validation in [validation.launcher_slot_count, validation.turret_slot_count] {
                if let ValResult::Failed(failure) = validation {
                    fit_ids.extend(failure.users);
                }
            }
            for validation in [validation.max_group_online, validation.max_group_active] {
                if let ValResult::Failed(failure) = validation {
                    for group in failure.groups {
                        state_ids.extend(group.items.into_iter().map(|item| item.item_id));
                    }
                }
            }
            for (index, module) in modules.iter().enumerate() {
                let rack = module.slot.resource();
                let over = |resource| resources[&resource][0] > resources[&resource][1];
                if over(rack) || fit_ids.contains(&module_ids[index]) {
                    fitting_issues.push(format!("module:{index}:fitting_restriction"));
                }
                if state_ids.contains(&module_ids[index]) {
                    fitting_issues.push(format!("module:{index}:state_restriction"));
                }
            }
        }
        #[cfg(feature = "mcp-preview")]
        if let CalculationRequest::Profiles {
            target,
            include_ship_geometry,
        } = request
        {
            let resisted = damage.after_target_resists(target);
            return Ok(CalculatedResults::Profiles(Box::new(
                crate::ProfileEvaluation {
                    tank: crate::refine_tank::measure(&mut calculation, scenario.damage_pattern)?,
                    paper_dps: paper_damage(damage.dps, "paper_dps")?,
                    paper_volley_hp: paper_damage(damage.volley, "paper_volley_hp")?,
                    dps_after_target_resists: paper_damage(
                        resisted.dps,
                        "dps_after_target_resists",
                    )?,
                    volley_hp_after_target_resists: paper_damage(
                        resisted.volley,
                        "volley_hp_after_target_resists",
                    )?,
                    ship_geometry: if include_ship_geometry {
                        Some(crate::refine_profiles::ShipGeometry::measure(
                            &mut calculation,
                        )?)
                    } else {
                        None
                    },
                },
            )));
        }
        let breacher_metrics = breacher.then_some(crate::evaluation::BreacherMetrics {
            target_hp: scenario.target_hp,
            launcher_paper_dps: damage.dps.breacher.absolute_max.into_f64(),
        });
        let (paper_dps, paper_volley_hp) = if let Some(target) = breacher_target {
            let applied = calculation
                .stats()
                .get_stat_dmg_applied(
                    Default::default(),
                    Default::default(),
                    StatCritOptions::Exclude,
                    &target,
                )
                .map_err(|error| engine_error("target_hp", error))?;
            (applied_damage(applied.dps), applied_damage(applied.volley))
        } else {
            (
                paper_damage(damage.dps, "paper_dps")?,
                paper_damage(damage.volley, "paper_volley_hp")?,
            )
        };
        let tank = if matches!(
            request,
            CalculationRequest::Tank
                | CalculationRequest::ShieldRepair {
                    include_tank: true,
                    ..
                }
        ) {
            Some(Box::new(crate::refine_tank::measure(
                &mut calculation,
                scenario.damage_pattern,
            )?))
        } else {
            None
        };
        let tactical_mode = if tactical_mode {
            let mut stats = calculation.stats();
            let signature_radius_m = stats
                .get_stat_sig_radius()
                .map_err(|error| engine_error("metrics.tactical_mode.signature_radius_m", error))?
                .into_f64();
            let (_, resonance) = crate::refine_tank::hp_and_resonance(&mut stats)?;
            Some(Box::new(crate::TacticalModeMetrics {
                mode_type_id: refine_data::confessor_mode(fit),
                signature_radius_m,
                armor_resonance: resonance.armor,
            }))
        } else {
            None
        };
        let travel = helios_travel
            .then(|| {
                refine_drones::measure_travel(
                    &mut calculation,
                    resources[&Resource::DroneBandwidthMbitPerS][1],
                )
                .map(Box::new)
            })
            .transpose()?;
        let fighter_squadrons = fighter_ids
            .iter()
            .zip(&fit.fighters)
            .enumerate()
            .map(|(index, (id, stack))| refine_fighters::observe(&mut sol, id, index, stack))
            .collect::<Result<Vec<_>, _>>()?;
        let warp_scramblers = if warp_scramblers {
            refine_scrambler::measure(&mut sol, &modules, &module_ids)?
        } else {
            Vec::new()
        };
        Ok(CalculatedResults::Fitting(
            Box::new(Evaluation {
                resources,
                modules,
                missing_skills,
                fitting_issues,
                paper_dps,
                paper_volley_hp,
                breacher: breacher_metrics,
                fighter_squadrons,
                effective_shield_repair_hp_per_s,
                effective_sustained_shield_repair_hp_per_s,
                shield_recharge,
                effective_armor_repair_hp_per_s,
                armor_resonance,
                propulsion,
                subsystem_attributes,
                tactical_mode,
                travel,
                warp_scramblers,
            }),
            tank,
        ))
    }
}

fn supports_local_rocket_fit(fit: &Fit, allow_unloaded: bool) -> bool {
    let Some(high_slots) = refine_data::local_rocket_high_slots(fit.ship_type_id) else {
        return false;
    };
    let mut rockets = 0;
    let mut positioned = 0;
    let mut unloaded = false;
    for module in fit
        .modules
        .iter()
        .filter(|m| m.type_id == refine_data::ROCKET_LAUNCHER_I)
    {
        if !refine_data::supports_local_rocket_module(module, high_slots, allow_unloaded) {
            return false;
        }
        rockets += 1;
        positioned += usize::from(module.slot_index.is_some());
        unloaded |= module.charge_type_id.is_none();
    }
    if (fit.ship_type_id == refine_data::RIFTER || unloaded)
        && (rockets != fit.modules.len()
            || !fit.drones.is_empty()
            || fit.cargo.iter().any(|stack| {
                stack.type_id != refine_data::MJOLNIR_ROCKET
                    && !crate::refine_cargo::workspace_variation(fit.ship_type_id, stack.type_id)
            }))
    {
        return false;
    }
    if unloaded && fit.mode_type_id.is_some() {
        return false;
    }
    // Retain the compact six-launcher Caracal so its fitting overages remain visible after unloading.
    let compact_limit = high_slots as usize + usize::from(fit.ship_type_id == refine_data::CARACAL);
    (1..=compact_limit).contains(&rockets)
        && (positioned == 0
            || (positioned == fit.modules.len() && positioned <= high_slots as usize))
}

fn accepts_local_fit_pilot(local: bool, fit: &Fit, pilot: &crate::Pilot) -> bool {
    if pilot.default_skill_level == 5 && pilot.skill_levels.is_empty() {
        return true;
    }
    if !fit.drones.is_empty()
        && fit.modules.is_empty()
        && refine_drones::supports_active_drones(fit.ship_type_id)
    {
        return true;
    }
    if local
        && fit.ship_type_id == refine_data::VEXOR
        && pilot.default_skill_level == 0
        && pilot.skill_levels.is_empty()
        && refine_data::vexor_eft_scope_issue(fit).is_none()
    {
        return true;
    }
    if !local || !fit.drones.is_empty() || !fit.cargo.is_empty() {
        return false;
    }
    let common_all_zero = pilot.default_skill_level == 0
        && pilot.skill_levels.is_empty()
        && matches!(fit.ship_type_id, 602 | 621 | 24698 | 3514)
        && fit.modules.iter().all(|module| {
            refine_data::is_mixed_module(fit.ship_type_id, module.type_id)
                && !refine_data::is_local_weapon(module.type_id)
                && (!refine_data::is_scoped_local_module(module.type_id)
                    || refine_data::is_common_module(module.type_id))
        })
        && fit
            .modules
            .iter()
            .any(|module| refine_data::is_common_module(module.type_id));
    let archived_modules = refine_data::archived_eft_modules(fit.ship_type_id);
    let archived_all_zero = pilot.default_skill_level == 0
        && pilot.skill_levels.is_empty()
        && !archived_modules.is_empty()
        && fit
            .modules
            .iter()
            .all(|module| archived_modules.contains(&module.type_id));
    common_all_zero
        || archived_all_zero
        || pilot.default_skill_level == 0
            && pilot.skill_levels.is_empty()
            && crate::refine_tengu::supports_assembly(fit)
        || accepts_local_skill_overrides(fit, pilot)
        || refine_data::supports_loss_family_pilot(fit, pilot)
}

fn accepts_local_skill_overrides(fit: &Fit, pilot: &crate::Pilot) -> bool {
    if pilot.default_skill_level != 5 || pilot.skill_levels.is_empty() {
        return false;
    }
    let modules = &fit.modules;
    let rigging_fit = fit.ship_type_id == refine_data::CARACAL
        && modules
            .iter()
            .any(|module| refine_data::is_local_rig(module.type_id))
        && modules.iter().all(|module| {
            module.type_id == 3829
                || (refine_data::is_local_rig(module.type_id)
                    && refine_data::is_common_module(module.type_id))
        });
    let tackle_fit = matches!(fit.ship_type_id, 602 | 621)
        && modules
            .iter()
            .any(|module| matches!(module.type_id, 448 | 3244))
        && modules
            .iter()
            .any(|module| matches!(module.type_id, 5973 | 5975 | 12058))
        && modules
            .iter()
            .all(|module| matches!(module.type_id, 2048 | 448 | 3244 | 5973 | 5975 | 12058));
    (rigging_fit
        && pilot
            .skill_levels
            .keys()
            .all(|&skill| matches!(skill, 26254 | 26261)))
        || (tackle_fit
            && pilot
                .skill_levels
                .keys()
                .all(|&skill| matches!(skill, 3435 | 3454)))
}

#[cfg(feature = "mcp-preview")]
pub(crate) fn supported_captured_pilot(
    pilot: &crate::Pilot,
    mut checked_skills: impl Iterator<Item = TypeId>,
    missile_levels: &[u8],
) -> bool {
    const MISSILE_LAUNCHER_OPERATION: TypeId = 3319;
    pilot.default_skill_level == 3
        && pilot
            .skill_levels
            .get(&MISSILE_LAUNCHER_OPERATION)
            .is_some_and(|level| missile_levels.contains(level))
        && checked_skills.all(|id| {
            id == MISSILE_LAUNCHER_OPERATION
                || pilot.skill_levels.get(&id).is_none_or(|&level| level == 3)
        })
}

#[cfg(feature = "mcp-preview")]
pub(crate) fn check_saved_skill_comparison(
    fit: &Fit,
    scenario: &Scenario,
) -> Result<(), EvaluationError> {
    if scenario.pilot.default_skill_level != 0
        || scenario
            .pilot
            .skill_levels
            .iter()
            .any(|(&id, &level)| level != 0 && (level > 5 || !matches!(id, 3319 | 3321 | 3436)))
    {
        return Err(EvaluationError::new(
            "unsupported_captured_pilot",
            "scenario.pilot",
            "Use the qualified default-zero pilot with nonzero levels in Missile Launcher Operation, Light Missiles or Drones.",
        ));
    }
    check_saved_skill_fit(fit)?;
    if scenario.factor_reload
        || scenario.damage_pattern != [25.0; 4]
        || scenario.implant_source != ImplantSource::Character
        || scenario.system_security != SystemSecurity::Nullsec
    {
        return Err(EvaluationError::new(
            "unsupported_captured_settings",
            "scenario",
            "Use nullsec, the character implant source, uniform incoming damage and Factor Reload off for the default-zero pilot.",
        ));
    }
    Ok(())
}

#[cfg(feature = "mcp-preview")]
pub(crate) fn check_saved_skill_fit(fit: &Fit) -> Result<(), EvaluationError> {
    if check_captured_fit(fit).is_err()
        || fit
            .modules
            .iter()
            .any(|module| module.charge_type_id.is_some_and(|id| id != 210))
        || fit.unsupported_equipment(false).is_some()
    {
        return Err(EvaluationError::new(
            "unsupported_captured_fit",
            "fit.modules",
            "Use the qualified Kestrel with Scourge Light Missiles in all four launchers and no additional equipment.",
        ));
    }
    Ok(())
}

#[cfg(feature = "mcp-preview")]
pub(crate) fn check_captured_fit(fit: &Fit) -> Result<(), EvaluationError> {
    let modules = [
        (12274, 0, ModuleState::Online, None),
        (2046, 1, ModuleState::Online, None),
        (439, 0, ModuleState::Active, None),
        (399, 1, ModuleState::Active, None),
        (1195, 2, ModuleState::Online, None),
        (377, 3, ModuleState::Online, None),
        (499, 0, ModuleState::Active, Some(210)),
        (499, 1, ModuleState::Active, Some(210)),
        (499, 2, ModuleState::Active, Some(210)),
        (499, 3, ModuleState::Active, Some(210)),
    ];
    if fit.ship_type_id == refine_data::KESTREL
        && fit.modules.len() == modules.len()
        && fit.modules.iter().zip(modules).enumerate().all(
            |(index, (module, (type_id, slot_index, state, charge)))| {
                module.type_id == type_id
                    && module.slot_index == Some(slot_index)
                    && module.state == Some(state)
                    && (module.charge_type_id == charge
                        || (index == 6 && module.charge_type_id == Some(211)))
            },
        )
    {
        Ok(())
    } else {
        Err(EvaluationError::new(
            "unsupported_captured_fit",
            "fit.modules",
            "Captured comparison covers the qualified Kestrel loadout and its first launcher charge variant.",
        ))
    }
}

fn check_scenario(
    scenario: &Scenario,
    captured: bool,
    local: bool,
    allow_hisec: bool,
    vedmak_fitting: bool,
) -> Result<SkillLevel, EvaluationError> {
    if local {
        for (&id, &level) in &scenario.pilot.skill_levels {
            SkillLevel::from_i32_checked(i32::from(level)).map_err(|error| {
                EvaluationError::new(
                    "invalid_skill_level",
                    format!("scenario.pilot.skill_levels.{id}"),
                    error.to_string(),
                )
            })?;
        }
    }
    for (unsupported, code, field, detail) in [
        (
            !scenario.projected_modules.is_empty(),
            "unsupported_projection",
            "projected_modules",
            "the qualified comparison uses local fits",
        ),
        (
            scenario.capacitor_trace.is_some(),
            "unsupported_capacitor_trace",
            "capacitor_trace",
            "the qualified comparison covers fitting and paper damage",
        ),
        (
            !refine_scenario::is_default_spool(scenario.spool)
                && !(vedmak_fitting && refine_scenario::is_vedmak_fit_spool(scenario.spool)),
            "unsupported_spool",
            "spool",
            if vedmak_fitting {
                "Use unforced spool_scale 0, 0.5 or 1, or cycles 2 for the fit-wide Vedmak spool."
            } else {
                "the qualified comparison uses default spool"
            },
        ),
        (
            !local && !captured && !scenario.pilot.skill_levels.is_empty(),
            "unsupported_pilot",
            "pilot.skill_levels",
            "the qualified pilots are All 0 and All 5",
        ),
        (
            scenario.system_security != SystemSecurity::Nullsec
                && !(allow_hisec && scenario.system_security == SystemSecurity::Hisec),
            "unsupported_system_security",
            "system_security",
            if allow_hisec {
                "The qualified comparison supports hisec and nullsec"
            } else {
                "the qualified comparison uses nullsec"
            },
        ),
    ] {
        if unsupported {
            return Err(EvaluationError::new(
                code,
                format!("scenario.{field}"),
                detail,
            ));
        }
    }
    if !scenario
        .damage_pattern
        .iter()
        .all(|value| value.is_finite() && *value >= 0.0)
    {
        return Err(EvaluationError::new(
            "invalid_damage_pattern",
            "scenario.damage_pattern",
            "expected finite nonnegative weights",
        ));
    }
    let level = scenario.pilot.default_skill_level;
    if !local && !captured && (1..=4).contains(&level) {
        return Err(EvaluationError::new(
            "unsupported_pilot",
            "scenario.pilot.default_skill_level",
            "the qualified pilots are All 0 and All 5",
        ));
    }
    SkillLevel::from_i32_checked(i32::from(level)).map_err(|error| {
        EvaluationError::new(
            "invalid_skill_level",
            "scenario.pilot.default_skill_level",
            error.to_string(),
        )
    })
}

pub(crate) fn add_module(
    fit: &mut RefineFit<'_>,
    index: usize,
    module: &Module,
    occupied: &mut BTreeSet<(Slot, u32)>,
    local: bool,
    rocket_family: bool,
    catalog: Option<refine_data::CatalogModule>,
) -> Result<(ResolvedModule, refine_core::ItemId), EvaluationError> {
    add_module_admitted(
        fit,
        index,
        module,
        occupied,
        local,
        rocket_family,
        ModuleAdmission::Ordinary(catalog),
    )
}

enum ModuleAdmission {
    Ordinary(Option<refine_data::CatalogModule>),
    #[cfg(feature = "mcp-preview")]
    Qualified(&'static refine_data::ModuleSupport),
    ScramblerMutation(refine_scrambler::OptimalBounds),
}

fn add_module_admitted(
    fit: &mut RefineFit<'_>,
    index: usize,
    module: &Module,
    occupied: &mut BTreeSet<(Slot, u32)>,
    local: bool,
    rocket_family: bool,
    admission: ModuleAdmission,
) -> Result<(ResolvedModule, refine_core::ItemId), EvaluationError> {
    let (catalog, mutation, support) = match admission {
        ModuleAdmission::Ordinary(catalog) => (catalog, None, None),
        #[cfg(feature = "mcp-preview")]
        ModuleAdmission::Qualified(support) => (None, None, Some(support)),
        ModuleAdmission::ScramblerMutation(bounds) => {
            (None, module.mutation.as_ref().map(|m| (m, bounds)), None)
        }
    };
    let base_type = mutation.map_or(module.type_id, |(m, _)| m.base_type_id);
    let field = |name| format!("fit.modules[{index}].{name}");
    for (unsupported, code, name) in [
        (
            module.range_m.is_some(),
            "unsupported_module_range",
            "range_m",
        ),
        (module.spool.is_some(), "unsupported_module_spool", "spool"),
        (
            module.mutation.is_some() && mutation.is_none(),
            "unsupported_mutation",
            "mutation",
        ),
    ] {
        if unsupported {
            return Err(EvaluationError::new(
                code,
                field(name),
                "outside the qualified Kestrel workflow",
            ));
        }
    }
    if local
        && (refine_data::is_local_rig(module.type_id)
            || catalog.is_some_and(|spec| spec.rack == 2663))
    {
        if module.charge_type_id.is_some() {
            return Err(EvaluationError::new(
                "incompatible_charge",
                field("charge_type_id"),
                "This rig cannot load a charge",
            ));
        }
        let state = module.state.unwrap_or(ModuleState::Online);
        if matches!(state, ModuleState::Active | ModuleState::Overheated) {
            return Err(EvaluationError::new(
                "invalid_module_state",
                field("state"),
                "This rig supports offline and online states",
            ));
        }
        let slot_index = if let Some(position) = module.slot_index {
            let capacity = fit.stats().get_stat_rig_slots().total.ok_or_else(|| {
                engine_error(field("slot_index"), "Refine supplied no rig slot count")
            })?;
            if position >= capacity.into_u32() {
                return Err(EvaluationError::new(
                    "invalid_slot_index",
                    field("slot_index"),
                    "Select a physical rig position on this hull.",
                ));
            }
            if occupied.contains(&(Slot::Rig, position)) {
                return Err(EvaluationError::new(
                    "duplicate_slot",
                    field("slot_index"),
                    format!("Rig slot {position} already has a module"),
                ));
            }
            position
        } else {
            (0..=index as u32)
                .find(|&position| !occupied.contains(&(Slot::Rig, position)))
                .expect("at most index rig positions are occupied")
        };
        let pos = RackPos::from_usize_checked(slot_index as usize)
            .map_err(|error| engine_error(field("slot_index"), error))?;
        let mut rig = fit
            .add_rig(AddMode::Replace(pos), item_id(module.type_id))
            .map_err(|error| engine_error(field("slot_index"), error))?;
        rig.set_state(state == ModuleState::Online);
        occupied.insert((Slot::Rig, slot_index));
        return Ok((
            ResolvedModule {
                type_id: from_item_id(rig.get_type_id())?,
                charge_type_id: None,
                slot: Slot::Rig,
                slot_index: Some(slot_index),
                state,
            },
            rig.get_item_id(),
        ));
    }
    if catalog.is_some_and(|spec| spec.rack == 3772) {
        if module.charge_type_id.is_some() {
            return Err(EvaluationError::new(
                "incompatible_charge",
                field("charge_type_id"),
                "This subsystem cannot load a charge",
            ));
        }
        let slot_index = if let Some(position) = module.slot_index {
            if crate::refine_tengu::subsystem_kind(module.type_id).is_none()
                || fit.get_ship().map(|ship| ship.get_type_id())
                    != Some(item_id(crate::refine_tengu::TENGU))
            {
                return Err(EvaluationError::new(
                    "unsupported_subsystem_position",
                    field("slot_index"),
                    "Subsystems use their order in the fit",
                ));
            }
            if position >= crate::refine_tengu::MAX_SUBSYSTEM_POSITIONS {
                return Err(EvaluationError::new(
                    "invalid_slot_index",
                    field("slot_index"),
                    "Select a position in the qualified Tengu subsystem rack.",
                ));
            }
            if occupied.contains(&(Slot::Subsystem, position)) {
                return Err(EvaluationError::new(
                    "duplicate_slot",
                    field("slot_index"),
                    format!("Subsystem slot {position} already has a subsystem"),
                ));
            }
            position
        } else {
            (0..=index as u32)
                .find(|&position| !occupied.contains(&(Slot::Subsystem, position)))
                .expect("at most index subsystem positions are occupied")
        };
        let state = module.state.unwrap_or(ModuleState::Online);
        if matches!(state, ModuleState::Active | ModuleState::Overheated) {
            return Err(EvaluationError::new(
                "invalid_module_state",
                field("state"),
                "This subsystem supports offline and online states",
            ));
        }
        let mut subsystem = fit.add_subsystem(item_id(module.type_id));
        subsystem.set_state(state == ModuleState::Online);
        occupied.insert((Slot::Subsystem, slot_index));
        return Ok((
            ResolvedModule {
                type_id: from_item_id(subsystem.get_type_id())?,
                charge_type_id: None,
                slot: Slot::Subsystem,
                slot_index: Some(slot_index),
                state,
            },
            subsystem.get_item_id(),
        ));
    }
    let support = support.or_else(|| refine_data::find_module(base_type, local));
    let rack = support
        .map(|module| module.rack)
        .or_else(|| match catalog?.rack {
            11 => Some(ModuleRack::Low),
            12 => Some(ModuleRack::High),
            13 => Some(ModuleRack::Mid),
            _ => None,
        })
        .ok_or_else(|| {
            if !local
                && refine_data::PASSIVE_HULL_MODULES
                    .iter()
                    .any(|spec| spec.id == module.type_id)
            {
                return EvaluationError::new(
                    "unsupported_fit_shape",
                    "fit.modules",
                    "This fit uses an equipment family outside the qualified preview",
                );
            }
            EvaluationError::new(
                "unsupported_module",
                field("type_id"),
                format!(
                    "type {} is outside the qualified Kestrel workflow",
                    module.type_id
                ),
            )
        })?;
    let slot = refine_data::slot_for_rack(rack);
    let has_active = support
        .map(|spec| spec.has_active_state)
        .or_else(|| catalog.map(|spec| spec.active))
        .unwrap_or(false);
    if let Some(charge) = module.charge_type_id
        && catalog.is_none()
        && !(support.is_some_and(|spec| spec.charges.contains(&charge))
            || (local
                && module.type_id == 499
                && refine_data::LOCAL_LIGHT_CHARGES.contains(&charge))
            || (rocket_family
                && module.type_id == refine_data::ROCKET_LAUNCHER_I
                && charge == refine_data::MJOLNIR_ROCKET))
    {
        let incompatible = local
            && (charge == 222
                || module.type_id == 21096
                || (matches!(module.type_id, 2083 | 17938)
                    && refine_data::LOCAL_LIGHT_CHARGES.contains(&charge)));
        return Err(EvaluationError::new(
            if incompatible {
                "incompatible_charge"
            } else {
                "unsupported_charge"
            },
            field("charge_type_id"),
            if incompatible {
                format!(
                    "Charge {charge} is incompatible with module {}",
                    module.type_id
                )
            } else {
                format!(
                    "charge {charge} on module {} is outside the qualified workflow",
                    module.type_id
                )
            },
        ));
    }
    let state = match module.state.unwrap_or(if has_active {
        ModuleState::Active
    } else {
        ModuleState::Online
    }) {
        ModuleState::Offline => RefineState::Offline,
        ModuleState::Online => RefineState::Online,
        ModuleState::Active if !has_active => {
            return Err(EvaluationError::new(
                "invalid_module_state",
                field("state"),
                "this module has no active state",
            ));
        }
        ModuleState::Overheated if local && has_active => RefineState::Overload,
        ModuleState::Overheated => {
            return Err(EvaluationError::new(
                if local {
                    "invalid_module_state"
                } else {
                    "unsupported_module_state"
                },
                field("state"),
                if local {
                    "This module does not support heat"
                } else {
                    "the qualified comparison uses unheated modules"
                },
            ));
        }
        ModuleState::Active => RefineState::Active,
    };
    let mode = match module.slot_index {
        Some(pos) => {
            if occupied.contains(&(slot, pos)) {
                return Err(EvaluationError::new(
                    "duplicate_slot",
                    field("slot_index"),
                    format!("{slot:?} slot {pos} already has a module"),
                ));
            }
            let pos = RackPos::from_usize_checked(pos as usize).map_err(|error| {
                EvaluationError::new("invalid_slot_index", field("slot_index"), error.to_string())
            })?;
            AddMode::Replace(pos)
        }
        None => AddMode::Append,
    };
    let mut resolved = fit
        .add_module(rack, mode, item_id(base_type), state)
        .map_err(|error| engine_error(field("slot_index"), error))?;
    if let Some((mutation, bounds)) = mutation {
        refine_scrambler::apply(&mut resolved, mutation, bounds, &field("mutation"))?;
    }
    let slot_index = resolved.get_pos().into_usize() as u32;
    occupied.insert((slot, slot_index));
    let charge_type_id = if let Some(id) = module.charge_type_id {
        let charge_size = refine_data::aid(128);
        let required_size = resolved
            .get_attr(&charge_size)
            .map_or(0.0, |entry| entry.modified.into_f64());
        let mut charge = resolved.set_charge_type_id(item_id(id));
        if catalog.is_some()
            && required_size > 0.0
            && charge
                .get_attr(&charge_size)
                .map_or(0.0, |entry| entry.modified.into_f64())
                != required_size
        {
            return Err(EvaluationError::new(
                "incompatible_charge",
                field("charge_type_id"),
                "The loaded charge has the wrong size",
            ));
        }
        Some(from_item_id(charge.get_type_id())?)
    } else {
        None
    };
    let state = match resolved.get_state() {
        RefineState::Offline => ModuleState::Offline,
        RefineState::Online => ModuleState::Online,
        RefineState::Active => ModuleState::Active,
        RefineState::Overload if local => ModuleState::Overheated,
        RefineState::Overload | RefineState::Disabled => {
            return Err(engine_error(
                field("state"),
                "Refine returned an unexpected state",
            ));
        }
    };
    let id = resolved.get_item_id();
    Ok((
        ResolvedModule {
            type_id: from_item_id(resolved.get_type_id())?,
            charge_type_id,
            slot: refine_data::slot_for_rack(resolved.get_rack()),
            slot_index: Some(slot_index),
            state,
        },
        id,
    ))
}

fn from_item_id(id: ItemTypeId) -> Result<TypeId, EvaluationError> {
    TypeId::try_from(id.into_i32()).map_err(|error| engine_error("fit", error))
}

pub(crate) fn engine_error(field: impl Into<String>, detail: impl ToString) -> EvaluationError {
    EvaluationError::new("refine_engine_error", field, detail.to_string())
}

pub(crate) fn paper_damage(damage: StatDmgEntry, _field: &str) -> Result<Damage, EvaluationError> {
    let [em, thermal, kinetic, explosive] =
        [damage.em, damage.thermal, damage.kinetic, damage.explosive].map(|value| value.into_f64());
    Ok(Damage {
        em,
        thermal,
        kinetic,
        explosive,
        pure: damage.breacher.absolute_max.into_f64(),
        total: em + thermal + kinetic + explosive + damage.breacher.absolute_max.into_f64(),
    })
}

fn applied_damage(damage: refine_core::stats::StatDmgEntryApplied) -> Damage {
    let [em, thermal, kinetic, explosive, pure] = [
        damage.em,
        damage.thermal,
        damage.kinetic,
        damage.explosive,
        damage.breacher,
    ]
    .map(|value| value.into_f64());
    Damage {
        em,
        thermal,
        kinetic,
        explosive,
        pure,
        total: em + thermal + kinetic + explosive + pure,
    }
}

#[cfg(test)]
mod activation_mechanics_tests;

#[cfg(test)]
mod rack_heat_tests;

#[cfg(test)]
mod fighter_damage_tests;

#[cfg(test)]
mod helios_bandwidth_tests;

#[cfg(test)]
mod fitted_ship_tests;

#[cfg(test)]
mod module_validation_tests;

#[cfg(test)]
mod thanatos_fighter_tests;

#[cfg(test)]
mod passive_hull_mobility_tests {
    use super::*;

    // Pyfa pinned-source probe: fixtures/inputs/passive-hulls.jsonl and
    // the recorded passive-hulls results. Agility is the modified dogma attribute.
    #[test]
    #[ignore = "requires the pinned Pyfa eve.db"]
    fn passive_hull_speed_and_inertia_match_pinned_pyfa() {
        let db = std::env::var_os("RUFA_EVE_DB").expect("set RUFA_EVE_DB");
        let evaluator = RefineEvaluator::open_local(db).unwrap();
        let root = std::env::var_os("RUFA_FIXTURES").map_or_else(
            || std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../fixtures"),
            std::path::PathBuf::from,
        );
        let fixture = std::fs::read_to_string(
            root.join("expected")
                .join("passive-hulls/passive-hulls.jsonl"),
        )
        .unwrap();
        let rows: Vec<serde_json::Value> = fixture
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let cases = [
            (1317, ModuleState::Offline),
            (1317, ModuleState::Online),
            (2603, ModuleState::Offline),
            (2603, ModuleState::Online),
        ];
        for (module_type, state) in cases {
            let state_name = match state {
                ModuleState::Offline => "offline",
                ModuleState::Online => "online",
                _ => unreachable!(),
            };
            let case_id = format!("passive-602-{module_type}-{state_name}");
            let expected = &rows.iter().find(|row| row["id"] == case_id).unwrap()["expected"];
            let expected_speed = expected["speed_m_per_s"].as_f64().unwrap();
            let expected_agility = expected["agility"].as_f64().unwrap();
            let mut sol = SolOwned::new(&evaluator.source);
            sol.set_sec_zone(SecZone::HiSec(SecZoneCorruption::None));
            let mut fit = sol.add_fit();
            fit.set_ship(item_id(refine_data::KESTREL), None, None);
            fit.set_character(item_id(refine_data::LOCAL_CHARACTER));
            for id in evaluator.skills.iter().copied().chain(
                [3327, 3453, 3394]
                    .into_iter()
                    .filter(|id| evaluator.skills.binary_search(id).is_err()),
            ) {
                fit.add_skill(item_id(id), SkillLevel::from_i32_checked(5).unwrap())
                    .unwrap();
            }
            let module: Module =
                serde_json::from_value(serde_json::json!({"type_id":module_type,"state":state}))
                    .unwrap();
            add_module(
                &mut fit,
                0,
                &module,
                &mut BTreeSet::new(),
                true,
                false,
                None,
            )
            .unwrap();
            let speed = fit.stats().get_stat_speed().unwrap().into_f64();
            let agility = fit
                .get_ship()
                .unwrap()
                .get_attr(&refine_data::aid(70))
                .unwrap()
                .modified
                .into_f64();
            assert!(
                (speed - expected_speed).abs() < 1e-8,
                "type {module_type} {state:?}: speed {speed}"
            );
            assert!(
                (agility - expected_agility).abs() < 1e-8,
                "type {module_type} {state:?}: agility {agility}"
            );
        }
    }
}

#[cfg(all(test, feature = "mcp-preview"))]
mod vedmak_spool_proof {
    use crate::refine_data;
    use refine_core::{
        AddMode, Count, ItemCommon, ModuleRack, ModuleState, SecZone, SecZoneCorruption,
        SkillLevel, SolOwned, Spool,
        stats::{StatCritOptions, StatTimeOptions, StatTimeOptionsBurst},
    };
    #[test]
    #[ignore = "requires pinned game DB and Vedmak registered-graph fixture"]
    fn real_vedmak_native_cycle_spool_matches_pyfa_paper_volleys() {
        let path = std::env::var_os("RUFA_EVE_DB").unwrap();
        let fixtures =
            std::path::PathBuf::from(std::env::var_os("RUFA_FIXTURES").expect("set RUFA_FIXTURES"));
        let fixture = fixtures.join("expected").join("vedmak-spool-time.jsonl");
        let recorded = std::fs::read_to_string(fixture).expect("read the pinned Vedmak fixture");
        let row: serde_json::Value =
            serde_json::from_str(recorded.lines().next().unwrap()).unwrap();
        let expected = row["raw_volley_by_cycle"].as_array().unwrap();
        let db = crate::catalog::open_verified(std::path::Path::new(&path)).unwrap();
        let prepared_source = refine_data::prepare_vedmak_spool_graph(&db).unwrap();
        let mut sol = SolOwned::new_with_pyfa_compatibility(&prepared_source.source);
        sol.set_sec_zone(SecZone::HiSec(SecZoneCorruption::None));
        let mut fit = sol.add_fit();
        fit.set_ship(refine_data::item_id(47270), None, None);
        fit.set_character(refine_data::item_id(refine_data::LOCAL_CHARACTER));
        let mut skills = std::collections::BTreeSet::new();
        skills.extend(refine_data::CAPACITOR_SKILLS.iter().copied());
        skills.extend([3300, 3310, 3316, 47868, 47870, 47871]);
        skills.extend(prepared_source.skills.iter().copied());
        skills.extend(prepared_source.mixed_skills.iter().copied());
        if let Some(bare) = prepared_source.bare_skills.get(&47270) {
            skills.extend(bare.iter().copied());
        }
        for skill in skills {
            fit.add_skill(
                refine_data::item_id(skill),
                SkillLevel::from_i32_checked(5).unwrap(),
            )
            .unwrap();
        }
        let mut module = fit
            .add_module(
                ModuleRack::High,
                AddMode::Append,
                refine_data::item_id(47273),
                ModuleState::Active,
            )
            .unwrap();
        module.set_charge_type_id(refine_data::item_id(47886));
        let cycle_native = module
            .get_attr(&refine_data::aid(51))
            .unwrap()
            .modified
            .into_f64()
            / 1000.0;
        let optimal = module
            .get_attr(&refine_data::aid(54))
            .unwrap()
            .modified
            .into_f64();
        assert!(
            optimal >= 10000.0,
            "10 km target must be inside optimal: {optimal}"
        );
        let cap = module
            .get_spool_info_effective()
            .and_then(crate::refine_scenario::single_spool_effect)
            .unwrap()
            .max;
        assert_eq!(cap.into_u32(), 31);
        let mut raw = Vec::new();
        for (i, v) in expected.iter().enumerate() {
            let stats = fit.stats().get_stat_dmg(
                Default::default(),
                StatTimeOptions::Burst(StatTimeOptionsBurst {
                    spool: Some(Spool::Cycles(Count::from_u32(i as u32))),
                }),
                StatCritOptions::Exclude,
            );
            let x = stats.volley.em.into_f64()
                + stats.volley.thermal.into_f64()
                + stats.volley.kinetic.into_f64()
                + stats.volley.explosive.into_f64();
            raw.push(x);
            let y = v.as_f64().unwrap();
            assert!((x - y).abs() < 1e-7, "cycle {i}: native {x}, Pyfa {y}");
        }
        // Static target inside optimal has hit chance one; Pyfa includes 1% wrecking hits.
        let wreck = 0.01;
        let application = wreck * 3.0 + (1.0 - wreck) * ((wreck + 1.0) / 2.0 + 0.49);
        assert!((application - row["application"].as_f64().unwrap()).abs() < 1e-12);
        let cycle_s = cycle_native;
        assert!((cycle_s - row["duration_s"].as_f64().unwrap()).abs() < 1e-12);
        assert!(matches!(
            crate::refine_spool_graph::VedmakSpoolTimePrepared::from_fit(&mut fit, &|| true),
            Err(crate::refine_spool_graph::SpoolTimeError::Cancelled)
        ));
        let prepared =
            crate::refine_spool_graph::VedmakSpoolTimePrepared::from_fit(&mut fit, &|| false)
                .unwrap();
        assert_eq!(
            prepared.sample(&[601.0], &|| false).unwrap_err(),
            crate::refine_spool_graph::SpoolTimeError::InvalidInput
        );
        assert_eq!(
            prepared.sample(&[1.0, 1.0], &|| false).unwrap_err(),
            crate::refine_spool_graph::SpoolTimeError::InvalidInput
        );
        for line in recorded.lines() {
            let expected_row: serde_json::Value = serde_json::from_str(line).unwrap();
            let series = expected_row["series"].as_str().unwrap();
            let markers = expected_row["markers"].as_array().unwrap();
            let times: Vec<_> = markers.iter().map(|p| p[0].as_f64().unwrap()).collect();
            let actual = prepared.sample(&times, &|| false).unwrap();
            for (marker, expected) in actual.iter().zip(markers) {
                let x = match series {
                    "dps" => marker.dps,
                    "volley" => marker.volley,
                    "damage" => marker.damage,
                    _ => unreachable!(),
                };
                let y = expected[1].as_f64().unwrap();
                assert!(
                    (x - y).abs() < 1e-7,
                    "{series} at {}: native {x}, Pyfa {y}",
                    expected[0]
                );
            }
        }
        assert_eq!(
            crate::refine_spool_graph::spool_time_markers(
                &raw[..32],
                cycle_s,
                application,
                &[0.0],
                &|| true
            )
            .unwrap_err(),
            crate::refine_spool_graph::SpoolTimeError::Cancelled
        );
    }
}
