//! Read-only estimates from caller-supplied fixed prices.
use std::collections::{HashMap, HashSet};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{Issue, Preview, RevisionSource, dna};
use crate::{Slot, TypeId, refine_cargo::MAX_CARGO_STACKS, refine_data};

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EstimateFitPrice {
    pub workspace: u64,
    pub revision: u64,
    pub quotes: Vec<Quote>,
    /// Include cargo in the selected total; defaults to true.
    #[serde(default = "yes")]
    pub include_cargo: bool,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Quote {
    pub type_id: TypeId,
    /// A null quote means unavailable; zero is an available price.
    #[serde(deserialize_with = "required_nullable")]
    #[schemars(schema_with = "nullable_price_schema")]
    pub unit_isk: Option<f64>,
}

fn required_nullable<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<f64>, D::Error> {
    Option::<f64>::deserialize(d)
}

fn nullable_price_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
    generator.subschema_for::<Option<f64>>()
}

#[derive(Serialize, JsonSchema)]
pub struct PriceEstimate {
    workspace: u64,
    revision: u64,
    include_cargo: bool,
    ship: ComponentTotal,
    fittings: ComponentTotal,
    cargo: ComponentTotal,
    total: ComponentTotal,
    lines: Vec<PriceLine>,
}

#[derive(Default, Serialize, JsonSchema)]
struct ComponentTotal {
    known_isk: f64,
    complete: bool,
    missing_type_ids: Vec<TypeId>,
}

#[derive(Clone, Copy, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum Component {
    Ship,
    Fittings,
    Cargo,
}

#[derive(Serialize, JsonSchema)]
struct PriceLine {
    component: Component,
    type_id: TypeId,
    quantity: u64,
    unit_isk: Option<f64>,
    cost_isk: Option<f64>,
}

fn issue(code: &'static str, field: impl Into<String>, detail: impl Into<String>) -> Issue {
    Issue::new(code, field, detail, false)
}

fn supported(id: TypeId) -> bool {
    id == refine_data::KESTREL
        || refine_data::MODULES
            .iter()
            .any(|m| m.id == id || m.charges.contains(&id))
}

impl Preview {
    pub fn estimate_fit_price(&self, request: EstimateFitPrice) -> Result<PriceEstimate, Issue> {
        if request.quotes.len() > MAX_CARGO_STACKS {
            return Err(issue(
                "resource_limit",
                "quotes",
                format!("Supply at most {MAX_CARGO_STACKS} quotes."),
            ));
        }
        let mut quotes = HashMap::new();
        for (index, quote) in request.quotes.iter().enumerate() {
            if !supported(quote.type_id) {
                return Err(issue(
                    "unsupported_quote",
                    format!("quotes[{index}].type_id"),
                    format!(
                        "Type {} is outside the supported price scope.",
                        quote.type_id
                    ),
                ));
            }
            if quote
                .unit_isk
                .is_some_and(|price| !price.is_finite() || price < 0.0)
            {
                return Err(issue(
                    "invalid_quote",
                    format!("quotes[{index}].unit_isk"),
                    "Use a finite nonnegative ISK price or null.",
                ));
            }
            if quotes.insert(quote.type_id, quote.unit_isk).is_some() {
                return Err(issue(
                    "duplicate_quote",
                    format!("quotes[{index}].type_id"),
                    format!("Type {} has more than one quote.", quote.type_id),
                ));
            }
        }
        let revision = self
            .lock()?
            .revision(request.workspace, request.revision, "revision")?;
        if !matches!(
            &revision.source,
            RevisionSource::Created
                | RevisionSource::Eft(_)
                | RevisionSource::Dna(_)
                | RevisionSource::Esi(_)
                | RevisionSource::Xml(_)
                | RevisionSource::XmlFile { .. }
                | RevisionSource::EftCfg(_)
                | RevisionSource::EftCfgFile { .. }
        ) {
            return Err(issue(
                "unsupported_price_origin",
                "revision",
                "Use a created or imported ordinary Kestrel revision, or one of its edits or forks.",
            ));
        }
        let admitted =
            dna::validate(&revision.fit, self.engine.dna_charges(), true).map_err(|mut err| {
                err.code = "unsupported_price_fit";
                err
            })?;
        let mut seen = HashSet::new();
        for (slot, module) in &admitted {
            if *slot != Slot::High && !seen.insert(module.type_id) {
                return Err(issue(
                    "unsupported_price_fit",
                    "fit.modules",
                    format!(
                        "Multiple non-launcher modules of type {} are outside the price scope.",
                        module.type_id
                    ),
                ));
            }
        }
        if revision.fit.cargo.len() > MAX_CARGO_STACKS {
            return Err(issue(
                "resource_limit",
                "fit.cargo",
                format!("At most {MAX_CARGO_STACKS} cargo stacks are supported."),
            ));
        }
        for stack in &revision.fit.cargo {
            if !refine_data::MODULES
                .iter()
                .any(|m| m.charges.contains(&stack.type_id))
            {
                return Err(issue(
                    "unsupported_price_fit",
                    "fit.cargo",
                    format!(
                        "Cargo type {} is outside the supported price scope.",
                        stack.type_id
                    ),
                ));
            }
        }
        let mut lines = Vec::new();
        let mut ship = ComponentTotal {
            complete: true,
            ..Default::default()
        };
        let mut fittings = ComponentTotal {
            complete: true,
            ..Default::default()
        };
        let mut cargo = ComponentTotal {
            complete: true,
            ..Default::default()
        };
        add(
            &mut ship,
            &mut lines,
            &quotes,
            Component::Ship,
            refine_data::KESTREL,
            1,
        )?;
        for (_, module) in admitted {
            add(
                &mut fittings,
                &mut lines,
                &quotes,
                Component::Fittings,
                module.type_id,
                1,
            )?;
        }
        for stack in &revision.fit.cargo {
            add(
                &mut cargo,
                &mut lines,
                &quotes,
                Component::Cargo,
                stack.type_id,
                u64::from(stack.quantity),
            )?;
        }
        let mut total = ComponentTotal {
            complete: true,
            ..Default::default()
        };
        for component in [&ship, &fittings]
            .into_iter()
            .chain(request.include_cargo.then_some(&cargo))
        {
            total.known_isk = checked_sum(total.known_isk, component.known_isk)?;
            for &id in &component.missing_type_ids {
                if !total.missing_type_ids.contains(&id) {
                    total.missing_type_ids.push(id);
                }
            }
        }
        total.complete = total.missing_type_ids.is_empty();
        Ok(PriceEstimate {
            workspace: request.workspace,
            revision: request.revision,
            include_cargo: request.include_cargo,
            ship,
            fittings,
            cargo,
            total,
            lines,
        })
    }
}

fn checked_sum(a: f64, b: f64) -> Result<f64, Issue> {
    let sum = a + b;
    if sum.is_finite() {
        Ok(sum)
    } else {
        Err(issue(
            "price_overflow",
            "quotes",
            "Price calculation exceeds the finite ISK range.",
        ))
    }
}

fn add(
    total: &mut ComponentTotal,
    lines: &mut Vec<PriceLine>,
    quotes: &HashMap<TypeId, Option<f64>>,
    component: Component,
    id: TypeId,
    quantity: u64,
) -> Result<(), Issue> {
    let unit = quotes.get(&id).copied().flatten();
    let cost = if quantity == 0 {
        Some(0.0)
    } else {
        unit.map(|p| p * quantity as f64)
    };
    if cost.is_some_and(|value| !value.is_finite()) {
        return Err(issue(
            "price_overflow",
            "quotes",
            "Price calculation exceeds the finite ISK range.",
        ));
    }
    if let Some(cost) = cost {
        total.known_isk = checked_sum(total.known_isk, cost)?;
    } else if !total.missing_type_ids.contains(&id) {
        total.missing_type_ids.push(id);
        total.complete = false;
    }
    if let Some(line) = lines
        .iter_mut()
        .find(|line| line.component == component && line.type_id == id)
    {
        line.quantity += quantity;
        line.cost_isk = match (line.cost_isk, cost) {
            (Some(a), Some(b)) => Some(checked_sum(a, b)?),
            _ => None,
        };
    } else {
        lines.push(PriceLine {
            component,
            type_id: id,
            quantity,
            unit_isk: unit,
            cost_isk: cost,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_cargo_and_unavailable_zero_stack_preserve_known_cost() {
        let quotes = HashMap::from([(210, Some(2.5)), (211, None)]);
        let mut total = ComponentTotal {
            complete: true,
            ..Default::default()
        };
        let mut lines = Vec::new();
        add(&mut total, &mut lines, &quotes, Component::Cargo, 210, 2).unwrap();
        add(&mut total, &mut lines, &quotes, Component::Cargo, 211, 0).unwrap();
        add(&mut total, &mut lines, &quotes, Component::Cargo, 210, 3).unwrap();
        assert_eq!(total.known_isk, 12.5);
        assert!(total.complete);
        assert_eq!(
            lines
                .iter()
                .map(|line| (line.type_id, line.quantity, line.cost_isk))
                .collect::<Vec<_>>(),
            vec![(210, 5, Some(12.5)), (211, 0, Some(0.0))]
        );
        add(&mut total, &mut lines, &quotes, Component::Cargo, 211, 1).unwrap();
        assert!(!total.complete);
        assert_eq!(total.missing_type_ids, vec![211]);
        assert_eq!(lines[1].cost_isk, None);
    }

    #[test]
    fn finite_quotes_cannot_overflow_a_subtotal() {
        let quotes = HashMap::from([(210, Some(f64::MAX))]);
        let mut total = ComponentTotal {
            complete: true,
            ..Default::default()
        };
        let err = add(
            &mut total,
            &mut Vec::new(),
            &quotes,
            Component::Cargo,
            210,
            2,
        )
        .err()
        .unwrap();
        assert_eq!(err.code, "price_overflow");
    }
}
