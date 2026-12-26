//! Publish the subset of the shared result types each workflow can return.
//! Only the development router and the release catalog generator need this.
use rmcp::model::{JsonObject, Tool};
use serde_json::Value;
use std::sync::Arc;

pub(super) fn specialize(tool: &mut Tool, push_enabled: bool) {
    let Some(output) = &mut tool.output_schema else {
        return;
    };
    let root = Arc::make_mut(output);
    let name = tool.name.as_ref();
    if name == "get_esi_connection"
        && !push_enabled
        && let Some(variants) = root.get_mut("anyOf").and_then(Value::as_array_mut)
    {
        for variant in variants {
            if let Some(fields) = variant.get_mut("properties").and_then(Value::as_object_mut) {
                fields.remove("push_on_demand");
                fields.remove("active_reviews");
            }
        }
    }
    let Some(Value::Object(mut definitions)) = root.remove("$defs") else {
        return;
    };
    revision(name, &mut definitions);
    market(name, &mut definitions);
    issues(name, &mut definitions);

    // Follow references from the root. A type omitted in one branch may
    // still be needed by another branch.
    let mut published = JsonObject::new();
    let mut schema = Value::Object(std::mem::take(root));
    referenced(&schema, &mut definitions, &mut published);
    *root = std::mem::take(schema.as_object_mut().unwrap());
    root.insert("$defs".into(), Value::Object(published));
}

fn referenced(value: &Value, available: &mut JsonObject, published: &mut JsonObject) {
    match value {
        Value::Object(object) => {
            if let Some(name) = object
                .get("$ref")
                .and_then(Value::as_str)
                .and_then(|r| r.strip_prefix("#/$defs/"))
                && let Some((key, definition)) = available.remove_entry(name)
            {
                referenced(&definition, available, published);
                published.insert(key, definition);
            }
            for child in object.values() {
                referenced(child, available, published);
            }
        }
        Value::Array(values) => {
            for child in values {
                referenced(child, available, published);
            }
        }
        _ => {}
    }
}

fn revision(name: &str, definitions: &mut JsonObject) {
    // Every newly created revision starts without projections. Only a live
    // capture can attach projected modules here. Edits, forks and searches
    // retain the full source and state of their base revision.
    let kinds: &[&str] = match name {
        "capture_fit" => &["saved"],
        "capture_live_fit" => &["live"],
        "import_fit_files" => &["eft_cfg_file", "xml_file", "esi", "dna"],
        "plan_saved_fit_purchase" => &["purchase"],
        _ => return,
    };
    let sources = definitions.get_mut("RevisionOrigin").unwrap()["oneOf"]
        .as_array_mut()
        .unwrap();
    sources
        .retain(|source| kinds.contains(&source["properties"]["kind"]["const"].as_str().unwrap()));
    assert_eq!(sources.len(), kinds.len());

    let fields = definitions.get_mut("RevisionView").unwrap()["properties"]
        .as_object_mut()
        .unwrap();
    fields.remove("projected_drones");
    fields.remove("projected_fighters");
    if name != "capture_live_fit" {
        fields.remove("projected_modules");
    }
    if name != "capture_fit" {
        fields.remove("propulsion_context");
    }
    match name {
        "capture_live_fit" => {
            fields.remove("notes");
            fields.remove("notes_issue");
        }
        "import_fit_files" => {
            fields.remove("notes_issue");
            fields.remove("implant_context");
        }
        // PurchaseDraft admits ordinary Kestrel modules and cargo.
        "plan_saved_fit_purchase" => fields.retain(|field, _| {
            matches!(
                field.as_str(),
                "id" | "parent"
                    | "title"
                    | "notes"
                    | "notes_issue"
                    | "ship_type_id"
                    | "racks"
                    | "cargo"
                    | "source"
            )
        }),
        _ => {}
    }
}

fn market(name: &str, definitions: &mut JsonObject) {
    // Both readers page through market items, but only the saved grid
    // can carry override rows and only catalog browsing offers shortcuts.
    match name {
        "browse_catalog" => {
            definitions.get_mut("MarketItemPage").unwrap()["properties"]
                .as_object_mut()
                .unwrap()
                .remove("attribute_overrides");
            definitions.get_mut("MarketMember").unwrap()["properties"]
                .as_object_mut()
                .unwrap()
                .remove("overrides");
        }
        "read_attribute_overrides" => {
            let page = definitions.get_mut("MarketItemPage").unwrap();
            let properties = page["properties"].as_object_mut().unwrap();
            properties.remove("fit_charges");
            properties.remove("shortcuts");
            page["required"]
                .as_array_mut()
                .unwrap()
                .push("attribute_overrides".into());
            let member = definitions.get_mut("MarketMember").unwrap();
            member["properties"]
                .as_object_mut()
                .unwrap()
                .remove("direct_member");
            member["required"]
                .as_array_mut()
                .unwrap()
                .push("overrides".into());
        }
        _ => {}
    }
}

fn issues(name: &str, definitions: &mut JsonObject) {
    let Some(fields) = definitions
        .get_mut("Issue")
        .and_then(|issue| issue.get_mut("properties"))
        .and_then(Value::as_object_mut)
    else {
        return;
    };
    if !matches!(name, "derive_fit" | "import_fit_files" | "evaluate_fits") {
        fields.remove("mutation_clamp");
        fields.remove("fitting_limit");
    }
    if !matches!(name, "save_fit" | "recover_save_receipt") {
        fields.remove("conflict");
    }
    // Sources and candidates carry fitting diagnostics. Legacy revision and fleet rows use plain issues.
    if name == "evaluate_fits" {
        let mut comparison = definitions["Issue"].clone();
        let properties = comparison["properties"].as_object_mut().unwrap();
        properties.remove("mutation_clamp");
        properties.remove("fitting_limit");
        definitions.insert("ComparisonIssue".into(), comparison);
        for name in ["Variant", "FleetVariant"] {
            for variant in definitions.get_mut(name).unwrap()["oneOf"]
                .as_array_mut()
                .unwrap()
            {
                if let Some(issue) = variant.pointer_mut("/properties/issue") {
                    *issue = serde_json::json!({"$ref":"#/$defs/ComparisonIssue"});
                }
            }
        }
    }
}
