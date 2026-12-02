use std::sync::LazyLock;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// One row from the pinned Pyfa Item Stats Effects page.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct CatalogEffect {
    pub name: Box<str>,
    /// Pyfa's default. Null represents a blank Active cell for an unimplemented effect.
    pub active_by_default: Option<bool>,
    /// Effect type tags in Pyfa display order.
    pub types: Box<[Box<str>]>,
}

#[derive(Deserialize)]
struct ItemEffects {
    effects: Box<[CatalogEffect]>,
    items: Box<[(u32, Box<[u16]>)]>,
}

// The generator sorts each item's rows by name and shares rows between items.
// Prepare the pinned table on the first opt-in request.
static ITEM_EFFECTS: LazyLock<ItemEffects> = LazyLock::new(|| {
    serde_json::from_str(include_str!("pyfa_item_effects.json"))
        .expect("valid pinned Pyfa Item Stats Effects")
});

pub(super) fn for_item(type_id: u32) -> Vec<&'static CatalogEffect> {
    let table = &*ITEM_EFFECTS;
    let Ok(index) = table.items.binary_search_by_key(&type_id, |(id, _)| *id) else {
        return Vec::new();
    };
    table.items[index]
        .1
        .iter()
        .map(|&index| &table.effects[usize::from(index)])
        .collect()
}

#[cfg(test)]
mod tests {
    use super::CatalogEffect;

    #[test]
    fn disabled_effect_keeps_false_distinct_from_blank() {
        let disabled = serde_json::json!({
            "name": "example", "active_by_default": false, "types": ["active"]
        });
        let blank = serde_json::json!({
            "name": "example", "active_by_default": null, "types": []
        });
        for input in [disabled, blank] {
            let row: CatalogEffect = serde_json::from_value(input.clone()).unwrap();
            assert_eq!(serde_json::to_value(row).unwrap(), input);
        }
    }
}
