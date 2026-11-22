//! Shield Harmonizing and Shield Extension for the pinned Vulture fleet.
use super::{DRAKE, Mod, VULTURE, attr_id, db_item_id, effect_id, float, modifier};
use refine_core::ed;

pub(crate) const ITEMS: &[u32] = &[22446, 43555, 42695, 42696, 21888];
pub(crate) const SKILLS: &[u32] = &[3351, 23950, 33096];

const HARMONIZING_CHARGE: i32 = 42695;

// Score represents the ship and mindlink multipliers in units of 1/80.
// Equal scores share a native charge and a calculation group.
pub(crate) fn harmonizing_score(strength: u8, mindlink: bool) -> u8 {
    (20 + strength) * if mindlink { 5 } else { 4 }
}

#[cfg(feature = "mcp-preview")]
pub(crate) fn generic_harmonizing_charge(score: u8) -> refine_core::ItemTypeId {
    refine_core::ItemTypeId::from_i32(generic_charge_id(score))
}

fn generic_charge_id(score: u8) -> i32 {
    -1000 - i32::from(score)
}

fn add_generic_harmonizing_charges(data: &mut ed::EData) {
    let original_id = db_item_id(HARMONIZING_CHARGE);
    let original = data
        .items
        .data
        .iter()
        .find(|item| item.id == original_id)
        .expect("pinned Shield Harmonizing Charge");
    let group_id = original.group_id;
    let volume = original.volume;
    let attributes: Vec<_> = data
        .item_attrs
        .data
        .iter()
        .filter(|attribute| attribute.item_id == original_id)
        .map(|attribute| (attribute.attr_id, attribute.value))
        .collect();
    let scores = (0..=5)
        .map(|strength| harmonizing_score(strength, false))
        .chain((1..=5).map(|strength| harmonizing_score(strength, true)));
    for score in scores {
        let id = db_item_id(generic_charge_id(score));
        data.items.data.push(ed::EItem {
            id,
            group_id,
            is_dynamic: false,
            capacity: None,
            mass: None,
            radius: None,
            volume,
        });
        data.item_attrs
            .data
            .extend(attributes.iter().map(|&(attr_id, value)| ed::EItemAttr {
                item_id: id,
                attr_id,
                value: if attr_id == super::attr_id(2596) {
                    // Pyfa's generic link assumes Shield Command Specialist V.
                    float(value.into_f64() * 1.5 * f64::from(score) / 80.0)
                } else {
                    value
                },
            }));
        data.item_effects.data.push(ed::EItemEffect {
            item_id: id,
            effect_id: effect_id(6737),
            is_default: false,
        });
    }
}

/// Complete the narrow data source with the effects used for shield HP and
/// resonance. Strength, implant bonus, pilot levels and charge multipliers
/// all come from the fit and the pinned database.
pub(crate) fn add_buffs(data: &mut ed::EData) {
    // Pyfa v2.70.0 Fit.__runCommandBoosts and Fit.addCommandBonus. The
    // largest magnitude wins for each buff. Resistance values are negative.
    for (id, aggregate, attributes) in [
        (10, "Minimum", &[271, 272, 273, 274][..]),
        (12, "Maximum", &[263][..]),
    ] {
        data.buffs.data.push(ed::EBuff {
            id: ed::EBuffId::from_i32(id),
            aggregate_mode: aggregate.into(),
            operation: "PostPercent".into(),
            item_mods: attributes
                .iter()
                .map(|&id| ed::EBuffIm {
                    attr_id: attr_id(id),
                })
                .collect(),
            loc_mods: vec![],
            locgroup_mods: vec![],
            locsrq_mods: vec![],
        });
    }

    let direct =
        |domain, source, target, op| modifier("ItemModifier", domain, source, target, op, None);
    // Only the first buff slot is populated in these two charges. Effect
    // 6737 assigns its buff ID and multiplies the module's base strength.
    let charge = vec![
        direct("otherID", 2468, 2468, 7),
        direct("otherID", 2596, 2469, 4),
    ];
    let burst_strength = |source| {
        modifier(
            "LocationRequiredSkillModifier",
            "shipID",
            source,
            2469,
            6,
            Some(3350),
        )
    };
    // Skill and ship modifiers from Phobos build 3682781 and the matching Pyfa handlers.
    for (effect, items, mods) in [
        (6733, &[43555][..], vec![]),
        (6737, &[42695, 42696], charge),
        (6775, &[3351], vec![direct("itemID", 280, 2572, 0)]),
        (6777, &[3351], vec![burst_strength(2572)]),
        (5571, &[23950], vec![direct("shipID", 280, 1924, 0)]),
        (5573, &[22446], vec![burst_strength(1924)]),
        (1645, &[21888], vec![burst_strength(884)]),
    ] {
        add_effect(data, effect, items, mods);
    }
    add_generic_harmonizing_charges(data);
    add_hull_defense(data, &[VULTURE as i32]);
}

pub(super) fn add_ordinary_hull_defense(data: &mut ed::EData) {
    add_hull_defense(data, &[DRAKE as i32, VULTURE as i32]);
}

fn add_hull_defense(data: &mut ed::EData, hulls: &[i32]) {
    let direct = |source, target, op| modifier("ItemModifier", "shipID", source, target, op, None);
    add_effect(data, 2451, &[23950], vec![direct(280, 1000, 0)]);
    add_effect(data, 8073, &[VULTURE as i32], vec![direct(1000, 263, 6)]);
    add_effect(data, 5287, &[33096], vec![direct(280, 745, 0)]);
    // A hull resistance bonus applies without a stacking penalty.
    for (effect, attribute) in (5335..=5338).zip(271..=274) {
        add_effect(data, effect, hulls, vec![direct(745, attribute, 8)]);
    }
}

fn add_effect(data: &mut ed::EData, effect: i32, items: &[i32], mods: Vec<Mod>) {
    let burst = effect == 6733;
    data.effects.data.push(ed::EEffect {
        id: effect_id(effect),
        category_id: ed::EEffectCatId::from_i32(if burst { 1 } else { 0 }),
        is_assistance: false,
        is_offensive: false,
        discharge_attr_id: burst.then(|| attr_id(6)),
        duration_attr_id: burst.then(|| attr_id(73)),
        range_attr_id: burst.then(|| attr_id(54)),
        falloff_attr_id: None,
        tracking_attr_id: None,
        usage_chance_attr_id: None,
        resist_attr_id: None,
        mods,
    });
    for &item in items {
        data.item_effects.data.push(ed::EItemEffect {
            item_id: db_item_id(item),
            effect_id: effect_id(effect),
            is_default: burst,
        });
    }
}
