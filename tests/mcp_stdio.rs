#![cfg(feature = "mcp-preview")]
use serde_json::{Value, json};
use std::{
    env,
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Command, Stdio},
};

// Guards stdio negotiation, generated schemas, structured results, tool errors and EOF.
#[test]
#[ignore = "requires the pinned Pyfa eve.db"]
fn stdio_negotiates_and_returns_structured_results_and_tool_errors() {
    let db = env::var_os("RUFA_EVE_DB")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("C:/Users/Shifu/Downloads/pyfa-v2.70.0-win/app/eve.db"));
    assert!(db.is_file(), "Set RUFA_EVE_DB to the pinned Pyfa eve.db.");
    let mut child = Command::new(env!("CARGO_BIN_EXE_rufa"))
        .args(["mcp", "--eve-db"])
        .arg(db)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    fn send(input: &mut impl Write, message: Value) {
        writeln!(input, "{message}").unwrap();
        input.flush().unwrap();
    }
    fn receive(output: &mut impl BufRead) -> Value {
        let mut line = String::new();
        assert!(
            output.read_line(&mut line).unwrap() > 0,
            "server closed stdout"
        );
        serde_json::from_str(&line).unwrap()
    }
    send(
        &mut input,
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"rufa-stdio-test","version":"1"}}}),
    );
    assert_eq!(
        receive(&mut output)["result"]["protocolVersion"],
        "2025-06-18"
    );
    send(
        &mut input,
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
    );
    send(
        &mut input,
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
    );
    let list = receive(&mut output);
    let tools = list["result"]["tools"].as_array().unwrap();
    for name in [
        "describe_environment",
        "attach_profile",
        "capture_fit",
        "derive_fit",
        "evaluate_fits",
        "release_workspace",
    ] {
        let tool = tools.iter().find(|tool| tool["name"] == name).unwrap();
        assert_eq!(tool["inputSchema"]["type"], "object");
        assert!(
            tool.get("outputSchema").is_some(),
            "missing output schema for {name}"
        );
    }
    send(
        &mut input,
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"describe_environment","arguments":{}}}),
    );
    let environment = receive(&mut output);
    let result = &environment["result"];
    assert_eq!(result["isError"], false);
    assert!(result["structuredContent"].is_object());
    assert_eq!(
        serde_json::from_str::<Value>(result["content"][0]["text"].as_str().unwrap()).unwrap(),
        result["structuredContent"]
    );
    send(
        &mut input,
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"release_workspace","arguments":{"workspace":999}}}),
    );
    let error = receive(&mut output);
    assert_eq!(error["result"]["isError"], true);
    assert_eq!(
        error["result"]["structuredContent"]["code"],
        "unknown_workspace"
    );
    send(
        &mut input,
        json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"derive_fit","arguments":{"operation":"import","inputs":["[Kestrel, Test]\n"]}}}),
    );
    let imported = receive(&mut output);
    assert_eq!(imported["result"]["isError"], false, "{imported}");
    assert_eq!(
        imported["result"]["structuredContent"]["operation"],
        "import"
    );
    send(
        &mut input,
        json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"derive_fit","arguments":{"operation":"import","inputs":"invalid"}}}),
    );
    let malformed = receive(&mut output);
    assert_eq!(malformed["result"]["isError"], true, "{malformed}");
    assert!(malformed["result"].get("structuredContent").is_none());
    send(
        &mut input,
        json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{}}),
    );
    let invalid_protocol = receive(&mut output);
    assert!(
        invalid_protocol.get("error").is_some(),
        "{invalid_protocol}"
    );
    // The transport rejects the frame before JSON decoding and discards its tail.
    writeln!(input, "{}", json!({"jsonrpc":"2.0","id":99,"method":"tools/call","params":{"name":"derive_fit","arguments":{"operation":"import","inputs":["x".repeat(512 * 1024)]}}})).unwrap();
    input.flush().unwrap();
    send(&mut input, json!({"jsonrpc":"2.0","id":8,"method":"ping"}));
    let after_oversized = receive(&mut output);
    assert_eq!(after_oversized["id"], 8, "{after_oversized}");
    let missing_profile =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("__rufa_missing_profile_for_stdio_test__");
    send(
        &mut input,
        json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"attach_profile","arguments":{"save_directory":missing_profile}}}),
    );
    let attach_error = receive(&mut output);
    assert_eq!(attach_error["result"]["isError"], true, "{attach_error}");
    assert_eq!(
        attach_error["result"]["structuredContent"]["code"], "profile_unavailable",
        "{attach_error}"
    );
    drop(input);
    assert!(child.wait().unwrap().success());
}

// Guards discovery-only EOF and the stateless protocol lifecycle on fresh processes.
#[test]
#[ignore = "requires the pinned Pyfa eve.db"]
fn stdio_discovery_and_inline_requests_close_cleanly() {
    let db = env::var_os("RUFA_EVE_DB")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("C:/Users/Shifu/Downloads/pyfa-v2.70.0-win/app/eve.db"));
    assert!(db.is_file(), "Set RUFA_EVE_DB to the pinned Pyfa eve.db.");
    for inline_call in [false, true] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_rufa"))
            .args(["mcp", "--eve-db"])
            .arg(&db)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap());
        let meta = json!({"io.modelcontextprotocol/protocolVersion":"2026-07-28", "io.modelcontextprotocol/clientCapabilities":{}});
        writeln!(
            input,
            "{}",
            json!({"jsonrpc":"2.0","id":1,"method":"server/discover","params":{"_meta":meta}})
        )
        .unwrap();
        input.flush().unwrap();
        let mut line = String::new();
        assert!(output.read_line(&mut line).unwrap() > 0);
        let discovery: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(discovery["id"], 1);
        assert_eq!(discovery["result"]["resultType"], "complete");
        assert!(
            discovery["result"]["supportedVersions"]
                .as_array()
                .unwrap()
                .iter()
                .any(|version| version == "2026-07-28"),
            "{discovery}"
        );
        assert!(
            discovery["result"]["capabilities"]["tools"].is_object(),
            "{discovery}"
        );
        if inline_call {
            writeln!(
                input,
                "{}",
                json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{"_meta":meta}})
            )
            .unwrap();
            input.flush().unwrap();
            line.clear();
            assert!(output.read_line(&mut line).unwrap() > 0);
            let list: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(list["id"], 2);
            assert_eq!(
                list["result"]["tools"].as_array().unwrap().len(),
                6,
                "{list}"
            );
        }
        drop(input);
        assert!(child.wait().unwrap().success());
    }
}

// Guards the legacy negotiated stdio cancellation notification and shared process recovery.
#[test]
#[ignore = "requires the pinned Pyfa eve.db"]
fn stdio_cancelled_evaluation_drops_response_and_allows_retry() {
    let db = env::var_os("RUFA_EVE_DB")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("C:/Users/Shifu/Downloads/pyfa-v2.70.0-win/app/eve.db"));
    assert!(db.is_file(), "Set RUFA_EVE_DB to the pinned Pyfa eve.db.");
    let eft = std::fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../fixtures/inputs/legacy-eft/inputs/kestrel-insufficient-skills.eft"),
    )
    .unwrap();
    for _ in 0..3 {
        let mut child = Command::new(env!("CARGO_BIN_EXE_rufa"))
            .args(["mcp", "--eve-db"])
            .arg(&db)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap());
        fn write_message(input: &mut impl Write, message: Value) {
            writeln!(input, "{message}").unwrap();
            input.flush().unwrap();
        }
        fn read_message(output: &mut impl BufRead) -> Value {
            let mut line = String::new();
            assert!(output.read_line(&mut line).unwrap() > 0);
            serde_json::from_str(&line).unwrap()
        }
        write_message(
            &mut input,
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"cancellation-test","version":"1"}}}),
        );
        assert_eq!(
            read_message(&mut output)["result"]["protocolVersion"],
            "2025-06-18"
        );
        write_message(
            &mut input,
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        );
        write_message(
            &mut input,
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"derive_fit","arguments":{"operation":"import","inputs":[eft]}}}),
        );
        let imported = read_message(&mut output);
        let workspace = imported["result"]["structuredContent"]["workspace"]
            .as_u64()
            .unwrap();
        let revision = imported["result"]["structuredContent"]["inputs"][0]["revision"]["id"]
            .as_u64()
            .unwrap();
        let args = json!({"workspace":workspace,"revisions":[revision],"pilots":["all_0","all_5"]});
        let request = json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"evaluate_fits","arguments":args}});
        let cancel = json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":3,"reason":"test cancellation"}});
        let barrier = json!({"jsonrpc":"2.0","id":4,"method":"ping"});
        // One write keeps the request, cancellation and barrier adjacent on the pipe.
        write!(input, "{request}\n{cancel}\n{barrier}\n").unwrap();
        input.flush().unwrap();
        let response = read_message(&mut output);
        assert_eq!(
            response["id"], 4,
            "cancelled request replied or barrier failed: {response}"
        );
        write_message(
            &mut input,
            json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"evaluate_fits","arguments":args}}),
        );
        let retry = read_message(&mut output);
        assert_eq!(
            retry["id"], 5,
            "unexpected response after cancellation: {retry}"
        );
        assert_eq!(retry["result"]["isError"], false, "{retry}");
        assert_eq!(
            retry["result"]["structuredContent"]["variants"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        drop(input);
        assert!(child.wait().unwrap().success());
    }
}
