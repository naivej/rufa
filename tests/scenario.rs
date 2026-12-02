use rufa::{ImplantSource, Pilot, Scenario, Spool, SpoolKind, SystemSecurity};
use serde_json::json;

#[test]
fn scenario_keeps_its_public_literal_and_wire_shape() {
    let scenario = Scenario {
        pilot: Pilot {
            default_skill_level: 5,
            skill_levels: Default::default(),
        },
        factor_reload: false,
        target_hp: None,
        damage_pattern: [25.0; 4],
        implant_source: ImplantSource::Fit,
        spool: Spool {
            kind: SpoolKind::SpoolScale,
            amount: 1.0,
            force: false,
        },
        system_security: SystemSecurity::Hisec,
        projected_modules: Vec::new(),
        capacitor_trace: None,
    };

    assert_eq!(
        serde_json::to_value(scenario).unwrap(),
        json!({
            "pilot": {"default_skill_level": 5, "skill_levels": {}},
            "factor_reload": false,
            "damage_pattern": [25.0, 25.0, 25.0, 25.0],
            "implant_source": "fit",
            "spool": {"kind": "spool_scale", "amount": 1.0, "force": false},
            "system_security": "hisec"
        })
    );
}
