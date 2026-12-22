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
    // Pyfa derives these item properties from all effects, including unimplemented ones.
    // Keep the Effects page rows unchanged on the wire.
    #[serde(default, skip_serializing)]
    #[schemars(skip)]
    pub(super) assistive: bool,
    #[serde(default, skip_serializing)]
    #[schemars(skip)]
    pub(super) offensive: bool,
}

#[derive(Deserialize)]
struct ItemEffects {
    effects: Box<[CatalogEffect]>,
    items: Box<[(u32, Box<[u16]>)]>,
}

// The generator sorts each item's rows by name and shares rows between items.
// Prepare the pinned table on the first opt-in request.
static ITEM_EFFECTS: LazyLock<ItemEffects> = LazyLock::new(|| {
    crate::catalog::packed_table(include_bytes!(concat!(
        env!("OUT_DIR"),
        "/pyfa_item_effects.lz4"
    )))
});

// Rows are shared and ordered by name, so the slice also identifies
// the effect set for Pyfa's similar-module selection.
pub(super) fn indices(type_id: u32) -> &'static [u16] {
    let items = &ITEM_EFFECTS.items;
    items
        .binary_search_by_key(&type_id, |(id, _)| *id)
        .map(|index| items[index].1.as_ref())
        .unwrap_or_default()
}

pub(super) fn for_item(type_id: u32) -> Vec<&'static CatalogEffect> {
    let table = &*ITEM_EFFECTS;
    indices(type_id)
        .iter()
        .map(|&index| &table.effects[usize::from(index)])
        .collect()
}

#[cfg(test)]
mod tests {
    use super::CatalogEffect;

    #[test]
    fn projected_tags_alone_do_not_identify_assistance_or_offense() {
        let launcher = super::for_item(499);
        let web = super::for_item(527);
        let repairer = super::for_item(49770);
        let empty = super::for_item(34);
        for item in [&launcher, &web, &repairer] {
            assert!(
                item.iter()
                    .any(|effect| effect.types.iter().any(|tag| &**tag == "projected"))
            );
        }
        assert!(
            !launcher
                .iter()
                .any(|effect| effect.offensive || effect.assistive)
        );
        assert!(web.iter().any(|effect| effect.offensive));
        assert!(!web.iter().any(|effect| effect.assistive));
        assert!(repairer.iter().any(|effect| effect.assistive));
        assert!(!repairer.iter().any(|effect| effect.offensive));
        let field_generator = super::for_item(4248);
        assert!(field_generator.iter().any(|effect| effect.assistive));
        assert!(field_generator.iter().any(|effect| effect.offensive));
        assert!(empty.is_empty());
    }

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
