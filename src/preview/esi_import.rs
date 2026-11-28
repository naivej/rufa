//! Bounded Pyfa ESI fitting JSON import.

use std::{fmt, marker::PhantomData, mem::discriminant, sync::Arc};

use serde::{
    Deserialize, Deserializer,
    de::{MapAccess, Visitor, value::MapAccessDeserializer},
};

use super::{EftCatalog, Issue, ParsedImport, Revision, RevisionSource, append_imported_module};
use crate::{CargoStack, Fit, Module, TypeId, refine_cargo::MAX_CARGO_STACKS, refine_data};

pub(super) const MAX_BYTES: usize = 8192;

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
    if payload.ship_type_id != refine_data::KESTREL {
        return Err(Issue::new(
            "unsupported_ship",
            format!("{input}.ship_type_id"),
            "ESI import supports the Kestrel hull (type 602).",
            false,
        ));
    }
    if !payload.description.is_empty() {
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
        && items
            .iter()
            .any(|(_, Object(item))| discriminant(&item.flag) != discriminant(&first.flag))
    {
        return Err(Issue::new(
            "invalid_esi",
            format!("{input}.items"),
            "Use one flag representation throughout the fit. Pyfa cannot sort strings and numbers together.",
            false,
        ));
    }
    items.sort_by(|(_, Object(left)), (_, Object(right))| left.flag.cmp(&right.flag));
    let mut racks: [Vec<Module>; 3] = Default::default();
    let mut cargo = Vec::new();
    let mut issues = Vec::new();
    let mut has_named_cargo = false;
    for (row, Object(item)) in items {
        let field = format!("{input}.items[{row}]");
        let issue = |code, detail: String| Issue::new(code, &field, detail, false);
        let numeric_flag = match &item.flag {
            Flag::Numeric(flag) => Some(*flag),
            Flag::Named(flag) if flag == "Cargo" => {
                has_named_cargo = true;
                Some(u64::from(super::esi::CARGO_FLAG))
            }
            Flag::Named(flag) => {
                if !["HiSlot", "MedSlot", "LoSlot"].into_iter().any(|prefix| {
                    flag.strip_prefix(prefix)
                        .is_some_and(|index| matches!(index.as_bytes(), [b'0'..=b'7']))
                }) {
                    return Err(Issue::new(
                        "unsupported_esi_flag",
                        format!("{field}.flag"),
                        format!(
                            "Use Cargo or a supported Kestrel fitted-slot flag. Flag {flag:?} is outside this import scope."
                        ),
                        false,
                    ));
                }
                None
            }
        };
        if matches!(numeric_flag, Some(87 | 158)) {
            return Err(issue(
                "unsupported_esi",
                "Drone and fighter rows are outside this import scope.".into(),
            ));
        }
        let ammunition = refine_data::MODULES
            .iter()
            .any(|m| m.charges.contains(&item.type_id));
        if numeric_flag == Some(u64::from(super::esi::CARGO_FLAG)) {
            if !ammunition && refine_data::find_module(item.type_id, false).is_none() {
                return Err(issue(
                    "unsupported_item",
                    format!(
                        "Type {} is outside the supported Kestrel ammunition and equipment cargo.",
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
            let quantity = u32::try_from(item.quantity).map_err(|_| {
                issue(
                    "invalid_quantity",
                    "Cargo quantity must be at most 4294967295.".into(),
                )
            })?;
            cargo.push(CargoStack {
                type_id: item.type_id,
                quantity,
            });
        } else if ammunition {
            issues.push(issue(
                "omitted_ammunition",
                format!(
                    "Type {} was omitted because Pyfa imports ammunition only from cargo rows.",
                    item.type_id
                ),
            ));
        } else {
            let spec = refine_data::find_module(item.type_id, false).ok_or_else(|| {
                issue(
                    "unsupported_item",
                    format!(
                        "Type {} is outside the supported Kestrel ESI modules.",
                        item.type_id
                    ),
                )
            })?;
            if let Some(issue) = append_imported_module(
                &mut racks,
                &super::KESTREL_RACKS,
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
    let mut fit = Fit::from_modules(
        refine_data::KESTREL,
        racks.into_iter().rev().flatten().collect(),
    );
    fit.cargo = cargo;
    let mut parsed = ParsedImport::new(
        Revision::new(
            None,
            payload.name.into(),
            RevisionSource::Esi(raw),
            Arc::new(fit),
        )?,
        issues,
    );
    if has_named_cargo {
        parsed.warnings.push(Issue::new(
            "esi_named_cargo_preserved",
            format!("{input}.items"),
            "Kept named Cargo rows with their supplied quantities. Pyfa v2.70.1 takes them as fitted items and can omit ammunition or fit spare equipment.",
            false,
        ));
    }
    Ok(parsed)
}
