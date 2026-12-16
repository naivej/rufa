//! Bounded Pyfa ESI fitting JSON import.

use std::{fmt, marker::PhantomData, mem::discriminant, sync::Arc};

use serde::{
    Deserialize, Deserializer,
    de::{MapAccess, Visitor, value::MapAccessDeserializer},
};

use super::{EftCatalog, Issue, ParsedImport, Revision, RevisionSource, append_imported_module};
use crate::{
    CargoStack, DroneStack, FighterStack, Fit, Module, TypeId,
    refine_cargo::MAX_CARGO_STACKS,
    refine_data::{self, ANTIMATTER_CHARGE_M, CARACAL, KESTREL, VEXOR},
    refine_drones::HOBGOBLIN_I,
    refine_fighters::{self, FIRBOLG_MAX_QUANTITY, FIRBOLG_TYPES, FIRBOLGS, THANATOS},
};

pub(super) const MAX_BYTES: usize = 8192;
const CARGO_FLAG: u64 = super::esi::CARGO_FLAG as u64;
const DRONE_BAY_FLAG: u64 = super::esi::DRONE_BAY_FLAG as u64;
const FIGHTER_BAY_FLAG: u64 = 158;

#[derive(Deserialize)]
struct Payload {
    name: String,
    description: String,
    ship_type_id: TypeId,
    items: Vec<Object<Item>>,
}

#[derive(Deserialize)]
struct Item {
    flag: Flag,
    quantity: u64,
    type_id: TypeId,
}

#[derive(Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(untagged, expecting = "an unsigned numeric flag or a named ESI flag")]
enum Flag {
    Numeric(u64),
    Named(String),
}

enum Placement {
    Cargo,
    DroneBay,
    Fitted,
}

fn placement(flag: &Flag, hull: TypeId, field: &str) -> Result<Placement, Issue> {
    let vexor = hull == VEXOR;
    let bad_flag = match flag {
        Flag::Numeric(CARGO_FLAG) => return Ok(Placement::Cargo),
        Flag::Named(name) if name == "Cargo" => return Ok(Placement::Cargo),
        Flag::Numeric(DRONE_BAY_FLAG) if vexor => return Ok(Placement::DroneBay),
        Flag::Named(name) if vexor && name == "DroneBay" => return Ok(Placement::DroneBay),
        Flag::Numeric(DRONE_BAY_FLAG | FIGHTER_BAY_FLAG) if !vexor => {
            return Err(Issue::new(
                "unsupported_esi",
                field,
                "Drone and fighter rows are outside this import scope.",
                false,
            ));
        }
        // Keep Pyfa's permissive fitted-row fallback for existing Kestrel inputs.
        Flag::Numeric(number) if hull == KESTREL || (11..=34).contains(number) => {
            return Ok(Placement::Fitted);
        }
        Flag::Named(name)
            if ["HiSlot", "MedSlot", "LoSlot"].into_iter().any(|prefix| {
                name.strip_prefix(prefix)
                    .is_some_and(|index| matches!(index.as_bytes(), [b'0'..=b'7']))
            }) =>
        {
            return Ok(Placement::Fitted);
        }
        Flag::Numeric(number) => number.to_string(),
        Flag::Named(name) => format!("{name:?}"),
    };
    let supported = if vexor {
        "Cargo, DroneBay or a high, medium or low fitted-slot flag"
    } else {
        "Cargo or a high, medium or low fitted-slot flag"
    };
    Err(Issue::new(
        "unsupported_esi_flag",
        format!("{field}.flag"),
        format!("Use {supported}. Flag {bad_flag} is outside this import scope."),
        false,
    ))
}

// Deriving Deserialize for a struct also accepts arrays of positional fields.
// Pyfa's fitting documents and rows require named fields in JSON objects.
struct Object<T>(T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        struct ObjectVisitor<T>(PhantomData<T>);

        impl<'de, T: Deserialize<'de>> Visitor<'de> for ObjectVisitor<T> {
            type Value = Object<T>;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("an ESI JSON object")
            }

            fn visit_map<M: MapAccess<'de>>(self, map: M) -> Result<Self::Value, M::Error> {
                T::deserialize(MapAccessDeserializer::new(map)).map(Object)
            }
        }

        de.deserialize_map(ObjectVisitor(PhantomData))
    }
}

pub(super) fn import(
    catalog: &EftCatalog,
    raw: Arc<str>,
    index: usize,
) -> Result<ParsedImport, Issue> {
    let input = format!("inputs[{index}]");
    if raw.len() > MAX_BYTES {
        return Err(Issue::new(
            "resource_limit",
            &input,
            format!("Each ESI input can use up to {MAX_BYTES} UTF-8 bytes."),
            false,
        ));
    }
    let Object(payload): Object<Payload> = serde_json::from_str(&raw)
        .map_err(|error| Issue::new("invalid_esi", &input, error.to_string(), false))?;
    if !matches!(payload.ship_type_id, KESTREL | CARACAL | VEXOR | THANATOS) {
        return Err(Issue::new(
            "unsupported_ship",
            format!("{input}.ship_type_id"),
            "ESI import supports scoped Kestrel (602), Caracal (621), Vexor (626) and Thanatos (23911) fits.",
            false,
        ));
    }
    let vexor = payload.ship_type_id == VEXOR;
    let caracal = payload.ship_type_id == CARACAL;
    if !caracal && payload.ship_type_id != THANATOS && !payload.description.is_empty() {
        return Err(Issue::new(
            "unsupported_esi",
            format!("{input}.description"),
            "Fit notes are outside this ESI import scope. Use an empty description.",
            false,
        ));
    }

    // Pyfa sorts by flag stably, then assigns a module to its actual rack.
    let mut items: Vec<_> = payload.items.into_iter().enumerate().collect();
    if let Some((_, Object(first))) = items.first()
        && let Some((row, _)) = items
            .iter()
            .find(|(_, Object(item))| discriminant(&item.flag) != discriminant(&first.flag))
    {
        let field = if payload.ship_type_id != KESTREL {
            format!("{input}.items[{row}].flag")
        } else {
            format!("{input}.items")
        };
        return Err(Issue::new(
            "invalid_esi",
            field,
            "Use one flag representation throughout the fit. Pyfa cannot sort strings and numbers together.",
            false,
        ));
    }
    items.sort_by(|(_, Object(left)), (_, Object(right))| left.flag.cmp(&right.flag));
    if payload.ship_type_id == THANATOS {
        return import_thanatos(&input, payload.name, payload.description, raw, items);
    }
    let hull = catalog.export_name(payload.ship_type_id);
    let capacities = super::fleet::racks(payload.ship_type_id);
    let mut racks: [Vec<Module>; 3] = Default::default();
    let mut cargo = Vec::new();
    let mut drones = Vec::new();
    let mut issues = Vec::new();
    let mut has_named_cargo = false;
    let mut has_named_drone_bay = false;
    for (row, Object(item)) in items {
        let field = format!("{input}.items[{row}]");
        let issue = |code, detail: String| Issue::new(code, &field, detail, false);
        let quantity = |kind| {
            u32::try_from(item.quantity).map_err(|_| {
                let location = if vexor {
                    format!("{field}.quantity")
                } else {
                    field.clone()
                };
                Issue::new(
                    "invalid_quantity",
                    location,
                    format!("{kind} quantity must be at most {}.", u32::MAX),
                    false,
                )
            })
        };
        let ammunition = if vexor {
            item.type_id == ANTIMATTER_CHARGE_M
        } else {
            super::ordinary_ammunition(payload.ship_type_id, item.type_id)
        };
        let named = matches!(item.flag, Flag::Named(_));
        match placement(&item.flag, payload.ship_type_id, &field)? {
            Placement::Cargo => {
                let supported = if vexor {
                    ammunition || item.type_id == HOBGOBLIN_I
                } else {
                    ammunition
                        || (!caracal && refine_data::find_module(item.type_id, false).is_some())
                };
                if !supported {
                    return Err(issue(
                        "unsupported_item",
                        format!(
                            "Type {} is outside the supported {hull} ammunition and equipment cargo.",
                            item.type_id
                        ),
                    ));
                }
                if cargo.len() == MAX_CARGO_STACKS {
                    return Err(issue(
                        "resource_limit",
                        format!("Use at most {MAX_CARGO_STACKS} cargo stacks."),
                    ));
                }
                cargo.push(CargoStack {
                    type_id: item.type_id,
                    quantity: quantity("Cargo")?,
                });
                has_named_cargo |= named;
            }
            Placement::DroneBay => {
                if item.type_id != HOBGOBLIN_I {
                    return Err(issue(
                        "unsupported_item",
                        format!(
                            "Vexor ESI drone bay supports Hobgoblin I. Type {} is outside scope.",
                            item.type_id
                        ),
                    ));
                }
                drones.push(DroneStack {
                    mutation: None,
                    type_id: item.type_id,
                    quantity: quantity("Drone bay")?,
                    active_quantity: 0,
                });
                has_named_drone_bay |= named;
            }
            Placement::Fitted if ammunition => {
                issues.push(issue(
                    "omitted_ammunition",
                    format!(
                        "Type {} was omitted because Pyfa imports ammunition only from cargo rows.",
                        item.type_id
                    ),
                ));
            }
            Placement::Fitted => {
                let spec = if vexor {
                    super::eft::archived_module_support(VEXOR, item.type_id)
                } else {
                    super::ordinary_modules(payload.ship_type_id)
                        .find(|spec| spec.id == item.type_id)
                }
                .ok_or_else(|| {
                    issue(
                        "unsupported_item",
                        format!(
                            "Type {} is outside the supported {hull} ESI modules.",
                            item.type_id
                        ),
                    )
                })?;
                if let Some(issue) = append_imported_module(
                    &mut racks,
                    capacities,
                    spec,
                    &field,
                    catalog.export_name(item.type_id),
                    None,
                    false,
                ) {
                    issues.push(issue);
                }
            }
        }
    }
    let mut fit = Fit::from_modules(
        payload.ship_type_id,
        racks.into_iter().rev().flatten().collect(),
    );
    fit.cargo = cargo;
    fit.drones = drones;
    let mut parsed = ParsedImport::new(
        Revision::new(
            None,
            payload.name.into(),
            RevisionSource::Esi {
                raw,
                notes: caracal.then(|| payload.description.into()),
            },
            Arc::new(fit),
        )?,
        issues,
    );
    if has_named_cargo {
        parsed.warnings.push(Issue::new(
            "esi_named_cargo_preserved",
            format!("{input}.items"),
            format!("Kept named Cargo rows with their supplied quantities. Pyfa {} takes them as fitted items and can omit ammunition or fit spare equipment.", crate::PYFA_BUILD.pyfa_release),
            false,
        ));
    }
    if has_named_drone_bay {
        parsed.warnings.push(Issue::new(
            "esi_named_drone_bay_preserved",
            format!("{input}.items"),
            format!("Kept named DroneBay rows as stowed drones with their supplied quantities. Pyfa {} treats these rows as fitted items and drops them.", crate::PYFA_BUILD.pyfa_release),
            false,
        ));
    }
    Ok(parsed)
}

fn thanatos_low_slot(flag: &Flag) -> bool {
    match flag {
        Flag::Numeric(number) => (11..=16).contains(number),
        Flag::Named(name) => name
            .strip_prefix("LoSlot")
            .is_some_and(|slot| matches!(slot.as_bytes(), [b'0'..=b'5'])),
    }
}

fn import_thanatos(
    input: &str,
    name: String,
    description: String,
    raw: Arc<str>,
    items: Vec<(usize, Object<Item>)>,
) -> Result<ParsedImport, Issue> {
    let mut fit = Fit::from_modules(THANATOS, Vec::new());
    let mut warnings = Vec::new();
    for (row, Object(item)) in items {
        let field = format!("{input}.items[{row}]");
        let named = matches!(item.flag, Flag::Named(_));
        if thanatos_low_slot(&item.flag) {
            if item.type_id != refine_data::DRONE_DAMAGE_AMPLIFIER_II || !fit.modules.is_empty() {
                return Err(Issue::new(
                    "unsupported_item",
                    format!("{field}.type_id"),
                    "Fit at most one Drone Damage Amplifier II (4405) in a Thanatos low slot.",
                    false,
                ));
            }
            // Port assigns one module per fitted row and fills the first free slot.
            let spec = refine_data::find_module(item.type_id, true).expect("qualified amplifier");
            fit.modules.push(super::imported_module(spec, 0, None));
            continue;
        }
        let fighter_bay = match item.flag {
            Flag::Numeric(FIGHTER_BAY_FLAG) => true,
            Flag::Named(ref flag) if flag == "FighterBay" => true,
            Flag::Numeric(CARGO_FLAG) => false,
            Flag::Named(ref flag) if flag == "Cargo" => false,
            _ => {
                return Err(Issue::new(
                    "unsupported_esi_flag",
                    format!("{field}.flag"),
                    "Use FighterBay (158), Cargo (5) or LoSlot0 through LoSlot5 (11 through 16) on the Thanatos.",
                    false,
                ));
            }
        };
        if !FIRBOLGS.contains(&item.type_id) {
            return Err(Issue::new(
                "unsupported_item",
                format!("{field}.type_id"),
                FIRBOLG_TYPES,
                false,
            ));
        }
        let quantity = u32::try_from(item.quantity).map_err(|_| {
            Issue::new(
                "invalid_quantity",
                format!("{field}.quantity"),
                format!("Firbolg quantity must be at most {}.", u32::MAX),
                false,
            )
        })?;
        if fighter_bay {
            if named {
                warnings.push(Issue::new(
                    "esi_named_fighter_bay_preserved",
                    format!("{field}.flag"),
                    format!("Kept this named FighterBay row with its supplied quantity and Pyfa's default fighter deployment and attacks. Pyfa {} drops the named row.", crate::PYFA_BUILD.pyfa_release),
                    false,
                ));
            } else if quantity != FIRBOLG_MAX_QUANTITY {
                warnings.push(Issue::new(
                    "esi_fighter_quantity_preserved",
                    format!("{field}.quantity"),
                    format!("Kept the supplied quantity {quantity}. Pyfa {} imports this numeric fighter flag as a full squadron of {FIRBOLG_MAX_QUANTITY}.", crate::PYFA_BUILD.pyfa_release),
                    false,
                ));
            }
            if !(1..=FIRBOLG_MAX_QUANTITY).contains(&quantity) {
                warnings.push(Issue::new(
                    "esi_fighter_quantity_out_of_scope",
                    format!("{field}.quantity"),
                    "Kept the supplied squadron size. Fitting comparisons require one to six fighters per squadron.",
                    false,
                ));
            }
            if fit.fighters.len() == refine_fighters::MAX_SQUADRONS {
                warnings.push(Issue::new(
                    "esi_fighter_count_out_of_scope",
                    format!("{field}.flag"),
                    "Kept the supplied squadron rows. Fitting comparisons support up to four squadrons.",
                    false,
                ));
            }
            fit.fighters.push(FighterStack {
                type_id: item.type_id,
                quantity,
                active: true,
                active_effect_ids: Some(refine_fighters::DEFAULT_ACTIVE_EFFECT_IDS.to_vec()),
            });
        } else {
            if fit.cargo.len() == MAX_CARGO_STACKS {
                return Err(Issue::new(
                    "resource_limit",
                    &field,
                    format!("Use at most {MAX_CARGO_STACKS} cargo stacks."),
                    false,
                ));
            }
            fit.cargo.push(CargoStack {
                type_id: item.type_id,
                quantity,
            });
            if named {
                warnings.push(Issue::new(
                    "esi_named_cargo_preserved",
                    format!("{field}.flag"),
                    format!(
                        "Kept this named Cargo row as spare fighters. Pyfa {} drops the named row.",
                        crate::PYFA_BUILD.pyfa_release
                    ),
                    false,
                ));
            }
        }
    }
    if fit.fighters.is_empty() {
        return Err(Issue::new(
            "unsupported_esi",
            format!("{input}.items"),
            "Use a Thanatos with at least one Firbolg FighterBay row.",
            false,
        ));
    }
    let mut parsed = ParsedImport::new(
        Revision::new(
            None,
            name.into(),
            RevisionSource::Esi {
                raw,
                notes: (!description.is_empty()).then(|| description.into()),
            },
            Arc::new(fit),
        )?,
        Vec::new(),
    );
    parsed.warnings = warnings;
    Ok(parsed)
}
