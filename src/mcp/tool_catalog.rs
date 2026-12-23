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

// Issue is shared by many workflows. Its optional domain details have
// separate producers. Only publish the details each operation can return.
// Run once when building the catalog, including for the release packer.
#[cfg(any(test, not(rufa_bundled_tools)))]
pub(super) fn publish(router: &mut super::ToolRouter<super::Server>) {
    for route in router.map.values_mut() {
        let tool = &mut route.attr;
        let Some(output) = &mut tool.output_schema else {
            continue;
        };
        if output.get("$defs").and_then(|d| d.get("Issue")).is_none() {
            continue;
        }
        let Some(definitions) = std::sync::Arc::make_mut(output)
            .get_mut("$defs")
            .and_then(serde_json::Value::as_object_mut)
        else {
            continue;
        };
        let fit = matches!(
            tool.name.as_ref(),
            "derive_fit" | "import_fit_files" | "evaluate_local_fits"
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
    }
}

// Parsing the shared schemas creates a large JSON tree. A discovery burst
// shares one decode. Dispatch releases it, leaving the compressed definitions
// and handlers. Readers still serializing their responses keep their own Arcs.
#[cfg(any(test, rufa_bundled_tools))]
type Definitions = Arc<OnceLock<Vec<Tool>>>;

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
    discovery: Discovery,
}

#[cfg(rufa_bundled_tools)]
impl SessionTools {
    pub(super) fn new(handlers: ToolRouter<Server>) -> Published {
        let tools = Arc::new(Self {
            handlers,
            discovery: Discovery::default(),
        });
        // Acquire before spawning. A client may skip discovery altogether,
        // and a late startup task must not repopulate a released catalog.
        let startup = tools.clone();
        let definitions = tools.discovery.share();
        tokio::task::spawn_blocking(move || {
            startup.definitions(&definitions);
        });
        tools
    }

    fn definitions<'a>(&self, shared: &'a Definitions) -> &'a [Tool] {
        shared.get_or_init(|| {
            let data = include_bytes!(concat!(env!("RUFA_TOOL_OUTPUT"), "/tools.lz4"));
            let mut tools = unpack(data);
            // The router includes only the routes enabled by this session.
            tools.retain(|tool| self.handlers.get(tool.name.as_ref()).is_some());
            tools
        })
    }

    pub(super) fn list_all(&self) -> Vec<Tool> {
        self.definitions(&self.discovery.share()).to_vec()
    }

    pub(super) fn get_tool(&self, name: &str) -> Option<Tool> {
        self.handlers.get(name)?;
        self.definitions(&self.discovery.share())
            .iter()
            .find(|tool| tool.name == name)
            .cloned()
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
fn unpack(data: &[u8]) -> Vec<Tool> {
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
        publish(&mut group);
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
    let packed = lz4_flex::block::compress_prepend_size(&serde_json::to_vec(&all).unwrap());
    let decoded = unpack(&packed);
    assert_eq!(
        serde_json::to_value(&all).unwrap(),
        serde_json::to_value(decoded).unwrap()
    );
    if let Some(directory) = output {
        fs::write(directory.join("tools.lz4"), packed).unwrap();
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
    // Even a late startup decode belongs to the old discovery request.
    early.set(Vec::new()).unwrap();
    assert!(discovery.share().get().is_none());
    drop(early);
    assert!(stale.upgrade().is_none());
}
