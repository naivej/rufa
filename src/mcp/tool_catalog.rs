//! The release builder records the target's actual rmcp tool definitions.
//! Ordinary Cargo builds use the derived routers directly. Both paths use
//! the same handlers and the same per-session route selection in Server.

#[cfg(any(test, rufa_bundled_tools))]
use super::{Server, ToolRouter};

#[cfg(not(rufa_bundled_tools))]
pub(super) type Routes = super::Server;

#[cfg(rufa_bundled_tools)]
pub(super) struct Routes;

#[cfg(not(rufa_bundled_tools))]
pub(super) type Published = super::ToolRouter<super::Server>;

#[cfg(any(test, rufa_bundled_tools))]
use {
    rmcp::model::Tool,
    std::sync::{Arc, Mutex, OnceLock},
};

// Filter discovery only. A client holding an earlier catalog still gets the
// original typed refusal, and every handler checks its own permissions.
pub(super) fn advertised(name: &str, offline: bool, live: bool) -> bool {
    match name {
        "capture_live_fit"
        | "inspect_live_tabs"
        | "select_live_fit"
        | "inspect_live_history"
        | "manage_live_logging"
        | "step_live_history" => live,
        "save_fit" | "recover_save_receipt" => offline || live,
        "copy_saved_fit"
        | "delete_saved_fit"
        | "rename_saved_fit"
        | "edit_saved_fit_notes"
        | "select_saved_fit_combat_profiles"
        | "select_saved_fit_pilot"
        | "recover_deleted_fit" => offline,
        _ => true,
    }
}

// Issue is shared by many workflows. Its optional domain details have
// separate producers. Only publish the details each operation can return.
// Run once when building the catalog, including for the release packer.
#[cfg(any(test, not(rufa_bundled_tools)))]
pub(super) fn adapt_push_router(router: &mut super::ToolRouter<super::Server>) -> Vec<String> {
    let mut adapted = Vec::new();
    for route in router.map.values_mut() {
        if adapt_push_tool(&mut route.attr) {
            adapted.push(route.attr.name.to_string());
        }
    }
    adapted
}

#[cfg(any(test, not(rufa_bundled_tools)))]
fn adapt_push_tool(tool: &mut rmcp::model::Tool) -> bool {
    match tool.name.as_ref() {
        "manage_esi_fittings" => {
            tool.description = Some(
                r#"One-time EVE fitting push on Tranquility. The connection stays read-only. Use {"action":"preview_post","server":"Tranquility","connection":"<handle>","character_id":123,"fits":[{"workspace":1,"revision":1,"loaded_charges":true}]} or supply the fit fields at the top level. include_notes defaults to false. One ordered batch uses one of eight review slots per connection. Allow 64 KiB per fitting body, 4 MiB per review and 16 MiB across reviews. Keep source workspaces open until settlement; releasing a required workspace stops an active review. Present review_url to the player for selection, separate write-only EVE sign-in and confirmation in the original tab. Never approve for the player. Keep note text out of MCP replies. Use {"action":"post_status","review_id":"<id>","character_id":123} or cancel_preview even after disconnect. Recover a lost preview via get_esi_connection with {"operation":"list"} and active_reviews. Verify created IDs with read_esi_character. For outcome_unknown, ask the player to check in EVE and acknowledge in the verified tab or after authorizing the next review. Acknowledgement never sends a fitting. Direct posting and deletion are disabled. For Thunderdome use export_fit with format eft."#.into(),
            );
            tool.input_schema = super::object_schema::<super::esi::PushFittingAction>();
            tool.output_schema = Some(super::object_output::<super::esi::PushFittingOutcome>());
        }
        "begin_esi_connection" => {
            tool.description = Some(
                "Start a five-minute read-only EVE sign-in attempt. Present sign_in_url to the player. They open the local Rufa page in a browser on the machine running Rufa and sign in on EVE Online. Never ask for credentials or callback data. Use get_esi_connection with attempt to check the outcome. The connection reads skills and saved fittings and stays read-only. If remember_grant is true, tell the player that continuing saves read-only access for this OS user. In push mode, write permission is requested separately during manage_esi_fittings review, never during read-only sign-in.".into(),
            );
        }
        "get_esi_connection" => {
            if let Some(description) = &mut tool.description {
                description.to_mut().push_str(" In push mode, listing also reports push_on_demand and active_reviews. Use these unsettled reviews to recover a lost preview_post reply. Listing never requests write access.");
            }
        }
        "release_esi_connection" => {
            if let Some(description) = &mut tool.description {
                description.to_mut().push_str(" In push mode, closing a connection with an active fitting push review stops further sends while preserving earlier IDs and any in-flight request outcome.");
            }
        }
        "forget_esi_connection" => {
            if let Some(description) = &mut tool.description {
                description.to_mut().push_str(" In push mode, forgetting the account also stops further sends for any active fitting push review while preserving earlier IDs and any in-flight request outcome.");
            }
        }
        "release_workspace" => {
            if let Some(description) = &mut tool.description {
                description.to_mut().push_str(" Releasing a workspace required by an active EVE fitting push review stops further sends for that review.");
            }
        }
        _ => return false,
    }
    true
}

#[cfg(any(test, not(rufa_bundled_tools)))]
pub(super) fn publish(router: &mut super::ToolRouter<super::Server>, push_enabled: bool) {
    for route in router.map.values_mut() {
        publish_tool(&mut route.attr, push_enabled);
        publish_schema(&mut route.attr.input_schema, true);
        if let Some(output) = &mut route.attr.output_schema {
            publish_schema(output, false);
        }
    }
}

#[cfg(any(test, not(rufa_bundled_tools)))]
fn publish_schema(shared: &mut std::sync::Arc<rmcp::model::JsonObject>, input: bool) {
    use schemars::transform::{RestrictFormats, Transform};

    // JSON Schema clients can reject implementation-specific formats such
    // as uint32 and double. Preserve the type and validation keywords.
    let root = std::sync::Arc::make_mut(shared);
    let mut schema = schemars::Schema::from(std::mem::take(root));
    RestrictFormats::default().transform(&mut schema);
    *root = std::mem::take(schema.as_object_mut().unwrap());

    // Failed candidates echo the original pilot, including invalid levels.
    if input && let Some(pilot) = root.get_mut("$defs").and_then(|defs| defs.get_mut("Pilot")) {
        let fields = &mut pilot["properties"];
        fields["default_skill_level"]["maximum"] = 5.into();
        for level in fields["skill_levels"]["patternProperties"]
            .as_object_mut()
            .unwrap()
            .values_mut()
        {
            level["maximum"] = 5.into();
        }
    }
}

#[cfg(any(test, not(rufa_bundled_tools)))]
fn publish_tool(tool: &mut rmcp::model::Tool, push_enabled: bool) {
    let Some(output) = &mut tool.output_schema else {
        return;
    };
    if tool.name == "get_esi_connection" && !push_enabled {
        let root = std::sync::Arc::make_mut(output);
        if let Some(variants) = root
            .get_mut("anyOf")
            .and_then(serde_json::Value::as_array_mut)
        {
            for variant in variants {
                if let Some(properties) = variant
                    .get_mut("properties")
                    .and_then(serde_json::Value::as_object_mut)
                {
                    properties.remove("push_on_demand");
                    properties.remove("active_reviews");
                }
            }
        }
        if let Some(definitions) = root
            .get_mut("$defs")
            .and_then(serde_json::Value::as_object_mut)
        {
            definitions.remove("ActiveReviewSummary");
            definitions.remove("ReviewPhase");
        }
    }
    let Some(definitions) = std::sync::Arc::make_mut(output)
        .get_mut("$defs")
        .and_then(serde_json::Value::as_object_mut)
    else {
        return;
    };
    // Both readers page through market items, but only the saved grid
    // can carry override rows and only catalog browsing offers shortcuts.
    match tool.name.as_ref() {
        "browse_catalog" => {
            definitions.get_mut("MarketItemPage").unwrap()["properties"]
                .as_object_mut()
                .unwrap()
                .remove("attribute_overrides");
            definitions.get_mut("MarketMember").unwrap()["properties"]
                .as_object_mut()
                .unwrap()
                .remove("overrides");
            for name in ["OverridePage", "UnresolvedOverride", "SavedOverride"] {
                definitions.remove(name);
            }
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
            definitions.remove("FitMarketCharges");
        }
        _ => {}
    }
    if !definitions.contains_key("Issue") {
        return;
    }
    let fit = matches!(
        tool.name.as_ref(),
        "derive_fit" | "import_fit_files" | "evaluate_fits"
    );
    let save = matches!(tool.name.as_ref(), "save_fit" | "recover_save_receipt");
    for (field, definition, applicable) in [
        ("conflict", "ReplacementConflict", save),
        ("mutation_clamp", "MutationClamp", fit),
        ("fitting_limit", "FittingLimit", fit),
    ] {
        if !applicable
            && let Some(properties) = definitions
                .get_mut("Issue")
                .and_then(|issue| issue.get_mut("properties"))
                .and_then(serde_json::Value::as_object_mut)
            && properties.remove(field).is_some()
        {
            definitions.remove(definition);
        }
    }
    // Sources and candidates carry fitting diagnostics. Legacy revision and fleet rows use plain issues.
    if tool.name == "evaluate_fits" {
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

// The release packer encodes complete, named tool definitions. Discovery
// needs no schema tree. Readers can finish sending a list after dispatch
// drops the session's copy of the catalog.
#[cfg(any(test, rufa_bundled_tools))]
type Catalog = std::collections::BTreeMap<String, Arc<serde_json::value::RawValue>>;

#[cfg(any(test, rufa_bundled_tools))]
type Definitions = Arc<OnceLock<Catalog>>;

#[cfg(any(test, rufa_bundled_tools))]
#[derive(Default)]
struct Discovery(Mutex<Option<Definitions>>);

#[cfg(any(test, rufa_bundled_tools))]
impl Discovery {
    fn share(&self) -> Definitions {
        self.0
            .lock()
            .unwrap()
            .get_or_insert_with(Definitions::default)
            .clone()
    }

    fn release(&self) {
        let _previous = self.0.lock().unwrap().take();
    }
}

#[cfg(rufa_bundled_tools)]
pub(super) type Published = Arc<SessionTools>;

#[cfg(rufa_bundled_tools)]
pub(super) struct SessionTools {
    handlers: ToolRouter<Server>,
    push_enabled: bool,
    discovery: Discovery,
}

#[cfg(rufa_bundled_tools)]
impl SessionTools {
    pub(super) fn new(handlers: ToolRouter<Server>, push_enabled: bool) -> Published {
        Arc::new(Self {
            handlers,
            push_enabled,
            discovery: Discovery::default(),
        })
    }

    fn definitions<'a>(&self, shared: &'a Definitions) -> &'a Catalog {
        shared.get_or_init(|| {
            let data = include_bytes!(concat!(env!("RUFA_TOOL_OUTPUT"), "/tools.lz4"));
            let mut tools = unpack(data);
            if self.push_enabled {
                tools.extend(unpack(include_bytes!(concat!(
                    env!("RUFA_TOOL_OUTPUT"),
                    "/push_tools.lz4"
                ))));
            }
            tools.retain(|name, _| self.handlers.get(name).is_some());
            tools
        })
    }

    pub(super) fn list_all(&self) -> Vec<Tool> {
        // The server selects enabled routes. The stdio encoder attaches
        // the corresponding definitions after rmcp negotiates the envelope.
        self.handlers.list_all()
    }

    pub(super) fn encoded(
        &self,
        routes: &[Tool],
    ) -> std::io::Result<Vec<Arc<serde_json::value::RawValue>>> {
        let shared = self.discovery.share();
        let catalog = self.definitions(&shared);
        routes
            .iter()
            .map(|route| {
                catalog
                    .get(route.name.as_ref())
                    .cloned()
                    .ok_or_else(|| std::io::Error::other("missing bundled tool definition"))
            })
            .collect()
    }

    pub(super) fn get_tool(&self, name: &str) -> Option<Tool> {
        self.handlers.get(name)?;
        let shared = self.discovery.share();
        let raw = self.definitions(&shared).get(name)?;
        Some(serde_json::from_str(raw.get()).expect("bundled tool"))
    }

    pub(super) async fn call(
        &self,
        context: rmcp::handler::server::tool::ToolCallContext<'_, Server>,
    ) -> Result<rmcp::model::CallToolResponse, rmcp::ErrorData> {
        self.discovery.release();
        self.handlers.call(context).await
    }
}

#[cfg(any(test, rufa_bundled_tools))]
fn unpack(data: &[u8]) -> Catalog {
    let bytes = lz4_flex::block::decompress_size_prepended(data).expect("bundled tool catalog");
    serde_json::from_slice(&bytes).expect("bundled tool definitions")
}

#[cfg(rufa_bundled_tools)]
macro_rules! bundled_router {
    ($name:ident, $($handler:ident),+) => {
        impl Routes {
            pub(super) fn $name() -> ToolRouter<Server> {
                let mut router = ToolRouter::new();
                $(
                    let tool = rmcp::model::Tool::new_with_raw(
                        stringify!($handler), None, rmcp::model::JsonObject::new(),
                    );
                    router = router.with_route((tool, Server::$handler));
                )+
                router
            }
        }
    };
}

#[cfg(rufa_bundled_tools)]
include!(concat!(env!("RUFA_TOOL_OUTPUT"), "/routers.rs"));

#[cfg(test)]
#[test]
fn desktop_discovery_keeps_live_saves_and_omits_offline_only_writes() {
    for tool in Server::desktop_router().list_all() {
        assert!(advertised(&tool.name, false, true));
        assert!(!advertised(&tool.name, false, false));
        assert!(!advertised(&tool.name, true, false));
    }
    let writes = Server::profile_write_router();
    for tool in writes.list_all() {
        let name = tool.name.as_ref();
        assert!(advertised(name, true, false));
        let preview = advertised(name, false, false);
        assert_eq!(
            advertised(name, false, true),
            preview || matches!(name, "save_fit" | "recover_save_receipt"),
            "{name}"
        );
    }
}

#[cfg(test)]
#[test]
fn round_trip_tool_definitions() {
    use std::{env, fs, path::PathBuf};

    let output = env::var_os("RUFA_TOOL_OUTPUT").map(PathBuf::from);
    let mut routes = String::new();
    let groups: [(&str, ToolRouter<Server>); 7] = [
        ("shared_tool_router", Server::shared_tool_router()),
        ("market_router", Server::market_router()),
        ("profile_write_router", Server::profile_write_router()),
        ("desktop_router", Server::desktop_router()),
        ("esi_router", Server::esi_router()),
        ("esi_refresh_router", Server::esi_refresh_router()),
        ("remembered_esi_router", Server::remembered_esi_router()),
    ];
    let mut all = Vec::new();
    for (name, mut group) in groups {
        publish(&mut group, false);
        let tools = group.list_all();
        assert!(!tools.is_empty());

        // A renamed tool must still resolve to a real handler at compile time.
        routes.push_str(&format!("bundled_router!({name}"));
        for tool in &tools {
            assert!(
                tool.name
                    .bytes()
                    .all(|b| b == b'_' || b.is_ascii_lowercase() || b.is_ascii_digit())
            );
            routes.push_str(&format!(", {}", tool.name));
        }
        routes.push_str(");\n");
        all.extend(tools);
    }
    all.sort_by(|a, b| a.name.cmp(&b.name));
    assert!(all.windows(2).all(|pair| pair[0].name != pair[1].name));
    let std_conn = all
        .iter()
        .find(|tool| tool.name == "get_esi_connection")
        .unwrap();
    let std_conn_json = serde_json::to_string(std_conn.output_schema.as_ref().unwrap()).unwrap();
    for push_only in [
        "push_on_demand",
        "active_reviews",
        "ActiveReviewSummary",
        "ReviewPhase",
    ] {
        assert!(
            !std_conn_json.contains(push_only),
            "standard get_esi_connection leaked {push_only}"
        );
    }
    fn pack(tools: &[Tool]) -> Vec<u8> {
        let by_name = tools
            .iter()
            .map(|t| (t.name.as_ref(), t))
            .collect::<std::collections::BTreeMap<&str, _>>();
        let packed = lz4_flex::block::compress_prepend_size(&serde_json::to_vec(&by_name).unwrap());
        let decoded = unpack(&packed);
        assert_eq!(decoded.len(), tools.len());
        for tool in tools {
            let raw = &decoded[tool.name.as_ref()];
            assert_eq!(
                serde_json::to_value(raw).unwrap(),
                serde_json::to_value(tool).unwrap()
            );
        }
        packed
    }
    let packed = pack(&all);

    let mut push_group = Server::shared_tool_router();
    push_group.merge(Server::esi_router());
    push_group.merge(Server::remembered_esi_router());
    let adapted_names = adapt_push_router(&mut push_group);
    publish(&mut push_group, true);
    let push_tools: Vec<Tool> = push_group
        .list_all()
        .into_iter()
        .filter(|tool| adapted_names.iter().any(|name| name == tool.name.as_ref()))
        .collect();
    assert_eq!(push_tools.len(), 6);
    for isolated in [
        "release_workspace",
        "release_esi_connection",
        "forget_esi_connection",
    ] {
        let std_desc = all
            .iter()
            .find(|tool| tool.name == isolated)
            .unwrap()
            .description
            .as_deref()
            .unwrap();
        assert!(
            !std_desc.contains("fitting push"),
            "standard {isolated} leaked push wording"
        );
        let push_desc = push_tools
            .iter()
            .find(|tool| tool.name == isolated)
            .unwrap()
            .description
            .as_deref()
            .unwrap();
        assert!(
            push_desc.contains("fitting push"),
            "push {isolated} missing push stop guidance"
        );
    }
    let push_begin = push_tools
        .iter()
        .find(|tool| tool.name == "begin_esi_connection")
        .unwrap();
    let push_begin_desc = push_begin.description.as_deref().unwrap();
    assert!(push_begin_desc.contains("stays read-only"));
    assert!(!push_begin_desc.contains("choose that additional access"));
    let push_conn = push_tools
        .iter()
        .find(|tool| tool.name == "get_esi_connection")
        .unwrap();
    let push_conn_json = serde_json::to_string(push_conn.output_schema.as_ref().unwrap()).unwrap();
    for expected in [
        "push_on_demand",
        "active_reviews",
        "ActiveReviewSummary",
        "ReviewPhase",
    ] {
        assert!(
            push_conn_json.contains(expected),
            "push get_esi_connection missing {expected}"
        );
    }
    let manage = push_tools
        .iter()
        .find(|tool| tool.name == "manage_esi_fittings")
        .unwrap();
    let defs = manage
        .output_schema
        .as_ref()
        .and_then(|s| s.get("$defs"))
        .and_then(serde_json::Value::as_object)
        .unwrap();
    for forbidden in ["ReplacementConflict", "MutationClamp", "FittingLimit"] {
        assert!(
            !defs.contains_key(forbidden),
            "push manage_esi_fittings leaked {forbidden}"
        );
    }
    let packed_push = pack(&push_tools);

    if let Some(directory) = output {
        fs::write(directory.join("tools.lz4"), packed).unwrap();
        fs::write(directory.join("push_tools.lz4"), packed_push).unwrap();
        fs::write(directory.join("routers.rs"), routes).unwrap();
    }
}

#[cfg(test)]
#[test]
fn clients_share_discovery_until_dispatch_and_cannot_restore_a_retired_catalog() {
    let discovery = Discovery::default();
    let early = discovery.share();
    let stale = std::sync::Arc::downgrade(&early);
    for _ in 0..8 {
        assert!(std::sync::Arc::ptr_eq(&early, &discovery.share()));
    }
    discovery.release();
    // Even a late decode belongs to the old discovery request.
    early.set(Catalog::default()).unwrap();
    assert!(discovery.share().get().is_none());
    drop(early);
    assert!(stale.upgrade().is_none());
}
