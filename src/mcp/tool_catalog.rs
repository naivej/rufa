//! The release builder records the target's actual rmcp tool definitions.
//! Ordinary Cargo builds use the derived routers directly. Both paths use
//! the same handlers and the same per-session route selection in Server.

#[cfg(any(test, rufa_bundled_tools))]
use super::{Server, ToolRouter};

#[cfg(not(rufa_bundled_tools))]
pub(super) type Routes = super::Server;

#[cfg(rufa_bundled_tools)]
pub(super) struct Routes;

#[cfg(rufa_bundled_tools)]
fn definitions(data: &[u8]) -> std::vec::IntoIter<rmcp::model::Tool> {
    let bytes = lz4_flex::block::decompress_size_prepended(data).expect("bundled tool catalog");
    let tools: Vec<rmcp::model::Tool> =
        serde_json::from_slice(&bytes).expect("bundled tool definitions");
    tools.into_iter()
}

#[cfg(rufa_bundled_tools)]
macro_rules! bundled_router {
    ($name:ident, $($handler:ident),+) => {
        impl Routes {
            pub(super) fn $name() -> ToolRouter<Server> {
                let mut tools = definitions(include_bytes!(concat!(
                    env!("RUFA_TOOL_OUTPUT"), "/", stringify!($name), ".lz4"
                )));
                let mut router = ToolRouter::new();
                $(
                    let tool = tools.next().expect("missing tool definition");
                    assert_eq!(tool.name, stringify!($handler));
                    router = router.with_route((tool, Server::$handler));
                )+
                assert!(tools.next().is_none());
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
    for (name, group) in groups {
        let tools = group.list_all();
        assert!(!tools.is_empty());
        let packed = lz4_flex::block::compress_prepend_size(&serde_json::to_vec(&tools).unwrap());
        let unpacked = lz4_flex::block::decompress_size_prepended(&packed).unwrap();
        let decoded: Vec<rmcp::model::Tool> = serde_json::from_slice(&unpacked).unwrap();
        assert_eq!(
            serde_json::to_value(&tools).unwrap(),
            serde_json::to_value(decoded).unwrap()
        );

        // A renamed tool must still resolve to a real handler at compile time.
        routes.push_str(&format!("bundled_router!({name}"));
        for tool in tools {
            assert!(
                tool.name
                    .bytes()
                    .all(|b| b == b'_' || b.is_ascii_lowercase() || b.is_ascii_digit())
            );
            routes.push_str(&format!(", {}", tool.name));
        }
        routes.push_str(");\n");
        if let Some(directory) = &output {
            fs::write(directory.join(format!("{name}.lz4")), packed).unwrap();
        }
    }
    if let Some(directory) = output {
        fs::write(directory.join("routers.rs"), routes).unwrap();
    }
}
