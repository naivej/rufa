#![cfg(feature = "mcp-preview")]
use serde_json::{Value, json};
use std::{
    env,
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Command, Stdio},
};

fn server_command() -> Command {
    // Native CI repeats the same negotiation from a two-file release directory.
    if let Some(binary) = env::var_os("RUFA_STDIO_BINARY") {
        let path = PathBuf::from(binary);
        let mut command = Command::new(&path);
        command.current_dir(path.parent().unwrap());
        command
    } else {
        Command::new(env!("CARGO_BIN_EXE_rufa"))
    }
}

fn pinned_database() -> PathBuf {
    PathBuf::from(env::var_os("RUFA_EVE_DB").expect("Set RUFA_EVE_DB to the pinned Pyfa eve.db"))
}

fn fixture_root() -> PathBuf {
    env::var_os("RUFA_FIXTURES")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../fixtures"))
}

#[test]
fn downstream_callers_can_construct_existing_saved_fit_capture() {
    use rufa::preview::{CaptureFit, CaptureResult, Issue, Preview};

    let request = CaptureFit {
        profile: 1,
        fit_id: 2,
        combat_profiles: false,
        crystal_implants: false,
        workspace: None,
    };
    let _: fn(&Preview, CaptureFit) -> Result<CaptureResult, Issue> = Preview::capture_fit;
    assert_eq!(request.fit_id, 2);
}

#[test]
fn downstream_callers_can_construct_existing_preference_inspection() {
    use rufa::preview::{InspectPyfaPreferences, Issue, Preview, PyfaPreferences};

    let request = InspectPyfaPreferences {
        profile: 1,
        include_general_controls: true,
        include_reopen_fits: false,
    };
    let _: fn(&Preview, InspectPyfaPreferences) -> Result<PyfaPreferences, Issue> =
        Preview::inspect_pyfa_preferences;
    assert!(request.include_general_controls);
}

#[test]
fn downstream_callers_can_construct_explicit_incoming_targeting() {
    use rufa::preview::ComparisonRequest;

    let projected_modules: Vec<rufa::Module> = Vec::new();
    let request = ComparisonRequest::IncomingTargeting { projected_modules };
    assert_eq!(
        serde_json::to_value(request).unwrap(),
        json!({"kind": "incoming_targeting", "projected_modules": []})
    );
    assert!(
        serde_json::from_value::<ComparisonRequest>(json!({
            "kind": "incoming_targeting"
        }))
        .is_err()
    );
    assert!(
        serde_json::from_value::<ComparisonRequest>(json!({
            "kind": "revision_incoming_targeting", "projected_modules": [],
        }))
        .is_err()
    );
}

#[test]
fn downstream_callers_can_still_construct_a_report_without_global_weights() {
    let request = rufa::preview::ExportFit {
        game_data_language: Default::default(),
        workspace: 1,
        revision: 2,
        format: serde_json::from_value(json!("stats")).unwrap(),
        path: None,
        pilot: serde_json::from_value(json!("captured")).unwrap(),
        loaded_charges: None,
        include_cargo: None,
    };
    assert!(request.pilot.is_some());
}

#[test]
fn downstream_callers_can_still_inspect_tabs_without_patterns() {
    let request = rufa::preview::InspectLiveTabs {
        profile: 1,
        profile_generation: "test-generation".into(),
        include_notes: true,
        include_notes_label: true,
    };
    assert!(request.include_notes_label);
}

#[test]
fn managed_live_profile_access_retains_public_constructor() {
    use rufa::preview::ProfileAccess;

    let access = ProfileAccess::ManagedLive {
        profile_generation: "test-generation".into(),
        effective_fit_capture: true,
        live_caracal_ammunition_capture: false,
        live_kestrel_heat_capture: false,
        live_vexor_drone_capture: false,
        live_vexor_copy_presentation: false,
        live_caracal_copy: false,
        temporary_skill_capture: false,
        replace_active_fit: false,
        live_tab_inventory: false,
        live_fit_selection: false,
        live_tab_notes: false,
        live_tab_notes_label: false,
        live_fit_history: false,
        step_replacement_history: false,
    };
    let access = serde_json::to_value(access).unwrap();
    assert_eq!(access["mode"], "managed_live");
    assert!(access.get("live_crystal_implant_capture").is_none());
}

#[test]
fn external_callers_can_construct_existing_save_commands_and_receipts() {
    use rufa::preview::{OfflineSaveCommand, OfflineSaveReceipt, ScopedSaveReceipt};

    let command = OfflineSaveCommand {
        operation_id: "external".into(),
        profile_generation: "generation".into(),
        source_fit_id: 1,
        expected_source_revision: "source".into(),
        expected_pilot_revision: "pilot".into(),
        name: "Copy".into(),
        candidate: serde_json::from_value(json!({"ship_type_id": 602})).unwrap(),
        caracal_high_order: None,
        open_after_save: false,
    };
    let mut wire_command = serde_json::to_value(command).unwrap();
    assert_eq!(
        wire_command,
        json!({
            "operation_id": "external", "profile_generation": "generation", "source_fit_id": 1,
            "expected_source_revision": "source", "expected_pilot_revision": "pilot", "name": "Copy",
            "candidate": {"ship_type_id": 602, "modules": []},
        })
    );
    wire_command["crystal_implant_source"] = json!("fit");
    assert!(serde_json::from_value::<OfflineSaveCommand>(wire_command).is_err());

    let receipt = OfflineSaveReceipt {
        operation_id: "external".into(),
        profile_generation: "generation".into(),
        request_hash: "request".into(),
        saved_fit_id: 2,
        saved_revision: "fit".into(),
        backup_id: "preimage.db".into(),
        backup_attestation: None,
        new_fit: None,
        open_after_save: false,
        replacement: None,
        renamed: None,
        notes_edited: false,
        copied_from: None,
        deleted: None,
        undo_revisions: None,
        history_step: None,
        recovered_from: None,
    };
    let old_wire = serde_json::to_string(&receipt).unwrap();
    assert_eq!(
        serde_json::to_string(&ScopedSaveReceipt::from(receipt.clone())).unwrap(),
        old_wire
    );
    assert_eq!(
        serde_json::from_str::<ScopedSaveReceipt>(&old_wire)
            .unwrap()
            .operation_id,
        receipt.operation_id
    );
}

// Guards stdio negotiation, generated schemas, structured results, tool errors and EOF.
#[test]
#[ignore = "requires the pinned Pyfa eve.db"]
fn stdio_negotiates_and_returns_structured_results_and_tool_errors() {
    let db = pinned_database();
    assert!(db.is_file(), "Set RUFA_EVE_DB to the pinned Pyfa eve.db.");
    let mut child = server_command()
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
        "backup_saved_fits",
        "browse_catalog",
        "browse_combat_profiles",
        "export_combat_profiles",
        "browse_market_groups",
        "browse_market_items",
        "browse_recent_market_items",
        "browse_ship_groups",
        "inspect_catalog_item",
        "browse_saved_fits",
        "browse_saved_characters",
        "capture_fit",
        "derive_fit",
        "evaluate_fits",
        "evaluate_local_fits",
        "import_fit_files",
        "import_skill_text",
        "inspect_pyfa_preferences",
        "inspect_pyfa_character",
        "release_workspace",
    ] {
        let tool = tools.iter().find(|tool| tool["name"] == name).unwrap();
        assert_eq!(tool["inputSchema"]["type"], "object");
        assert!(
            tool.get("outputSchema").is_some(),
            "missing output schema for {name}"
        );
    }
    {
        let overrides = tools
            .iter()
            .find(|tool| tool["name"] == "edit_attribute_overrides")
            .unwrap();
        assert_eq!(overrides["inputSchema"]["type"], "object");
        assert_eq!(overrides["outputSchema"]["type"], "object");
        let schema = &overrides["outputSchema"];
        let variants = schema["anyOf"].as_array().unwrap();
        assert_eq!(variants.len(), 2);
        for field in ["override_revision", "text"] {
            assert!(variants.iter().any(|variant| {
                let pointer = variant["$ref"].as_str().unwrap().strip_prefix('#').unwrap();
                schema.pointer(pointer).unwrap()["properties"][field].is_object()
            }));
        }

        let combat_edit = tools
            .iter()
            .find(|tool| tool["name"] == "edit_combat_profiles")
            .unwrap();
        assert_eq!(combat_edit["inputSchema"]["type"], "object");
        assert_eq!(combat_edit["outputSchema"]["type"], "object");

        let skill_edit = tools
            .iter()
            .find(|tool| tool["name"] == "edit_saved_character_skills")
            .unwrap();
        assert_eq!(skill_edit["inputSchema"]["type"], "object");
        assert_eq!(skill_edit["outputSchema"]["type"], "object");

        let roster_edit = tools
            .iter()
            .find(|tool| tool["name"] == "edit_saved_character_roster")
            .unwrap();
        assert_eq!(roster_edit["inputSchema"]["type"], "object");
        assert_eq!(roster_edit["outputSchema"]["type"], "object");
        assert!(roster_edit["outputSchema"]["properties"]["saved_character_state"].is_object());

        let implant_set_edit = tools
            .iter()
            .find(|tool| tool["name"] == "edit_saved_implant_set")
            .unwrap();
        assert_eq!(implant_set_edit["inputSchema"]["type"], "object");
        assert_eq!(implant_set_edit["outputSchema"]["type"], "object");
        assert!(implant_set_edit["outputSchema"]["properties"]["historical"].is_object());

        let combat_selection = tools
            .iter()
            .find(|tool| tool["name"] == "select_saved_fit_combat_profiles")
            .unwrap();
        assert_eq!(combat_selection["inputSchema"]["type"], "object");
        assert_eq!(combat_selection["outputSchema"]["type"], "object");
        let required = combat_selection["inputSchema"]["required"]
            .as_array()
            .unwrap();
        assert!(!required.contains(&json!("incoming_damage_pattern")));
        assert!(!required.contains(&json!("target")));

        let pilot_selection = tools
            .iter()
            .find(|tool| tool["name"] == "select_saved_fit_pilot")
            .unwrap();
        assert_eq!(pilot_selection["inputSchema"]["type"], "object");
        assert_eq!(pilot_selection["outputSchema"]["type"], "object");
        let required = pilot_selection["inputSchema"]["required"]
            .as_array()
            .unwrap();
        for guard in [
            "expected_source_revision",
            "expected_pilot_revision",
            "expected_selection_revision",
        ] {
            assert!(required.contains(&json!(guard)), "{required:?}");
        }

        let inspect_character = tools
            .iter()
            .find(|tool| tool["name"] == "inspect_pyfa_character")
            .unwrap();
        for selector in inspect_character["inputSchema"]["anyOf"]
            .as_array()
            .unwrap()
        {
            let properties = &selector["properties"];
            if properties.get("character_id").is_some() {
                assert_eq!(properties["include_selection_revision"]["default"], false);
            } else {
                assert!(properties.get("include_selection_revision").is_none());
            }
        }
    }
    {
        let attach = tools
            .iter()
            .find(|tool| tool["name"] == "attach_profile")
            .unwrap();
        let schema = &attach["outputSchema"];
        let access_ref = schema["properties"]["access"]["$ref"].as_str().unwrap();
        let access = schema
            .pointer(access_ref.strip_prefix('#').unwrap())
            .unwrap();
        let capability = "live_crystal_implant_capture";
        assert!(access["properties"].get(capability).is_some(), "{access}");
        assert!(
            !access["required"]
                .as_array()
                .is_some_and(|required| required.iter().any(|field| field == capability)),
            "{access}"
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
    let local = &result["structuredContent"]["local_fitting"];
    assert_eq!(local["tool"], "evaluate_local_fits");
    assert_eq!(local["settings"]["security"], "hisec");
    assert_eq!(local["settings"]["implant_source"], "fit");
    assert_eq!(local["metrics"].as_array().unwrap().len(), 6);
    assert_eq!(local["resource_fields"].as_array().unwrap().len(), 19);
    assert_eq!(local["candidates_per_call"], 128);
    assert_eq!(local["modules_per_fit"], 64);
    let limits = &result["structuredContent"]["limits"];
    let workers = limits["evaluation_workers"].as_u64().unwrap() as usize;
    let available = std::thread::available_parallelism().map_or(1, usize::from);
    assert_eq!(workers, available.min(4));
    assert_eq!(limits["evaluations_in_progress"], 32);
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

// Guards typed loss-derived comparisons, independent edits and per-candidate failures.
#[test]
#[ignore = "requires the pinned Pyfa eve.db and fixture snapshot"]
fn stdio_local_candidates_compare_loss_and_report_unsupported_input() {
    let db = pinned_database();
    let fixtures = fixture_root();
    let rows = std::fs::read_to_string(fixtures.join("inputs/haul-family.jsonl")).unwrap();
    let loss: Value = rows
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|row| row["id"] == "zkill-139953985")
        .unwrap();
    let rows = std::fs::read_to_string(
        fixtures
            .join("expected")
            .join("haul-family/haul-family.jsonl"),
    )
    .unwrap();
    let expected: Value = rows
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|row| row["id"] == "zkill-139953985")
        .unwrap();
    let mut edited = loss["fit"].clone();
    edited["modules"][2]["state"] = json!("offline");
    let mut unsupported = loss["fit"].clone();
    unsupported["ship_type_id"] = json!(1);
    let pilot = loss["scenario"]["pilot"].clone();
    let mut child = server_command()
        .args(["mcp", "--eve-db"])
        .arg(db)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut call = |message: Value| -> Value {
        writeln!(input, "{message}").unwrap();
        input.flush().unwrap();
        let mut line = String::new();
        assert!(output.read_line(&mut line).unwrap() > 0);
        serde_json::from_str(&line).unwrap()
    };
    call(
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"local-fixture-test","version":"1"}}}),
    );
    // Notifications have no response.
    drop(call);
    writeln!(
        input,
        "{}",
        json!({"jsonrpc":"2.0","method":"notifications/initialized"})
    )
    .unwrap();
    writeln!(input, "{}", json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"evaluate_local_fits","arguments":{"candidates":[{"fit":loss["fit"],"pilot":pilot},{"fit":edited,"pilot":pilot},{"fit":unsupported,"pilot":pilot}]}}})).unwrap();
    input.flush().unwrap();
    let mut line = String::new();
    output.read_line(&mut line).unwrap();
    let response: Value = serde_json::from_str(&line).unwrap();
    let data = &response["result"]["structuredContent"];
    assert_eq!(data["settings"]["security"], "hisec");
    assert_eq!(data["settings"]["implant_source"], "fit");
    assert_eq!(data["variants"][0]["outcome"], "complete", "{response}");
    assert_eq!(data["variants"][1]["outcome"], "complete", "{response}");
    assert_eq!(data["variants"][2]["outcome"], "failed", "{response}");
    assert!(data["variants"][2]["issue"]["code"].is_string());
    for (key, values) in data["variants"][0]["metrics"]["resources"]
        .as_object()
        .unwrap()
    {
        for (a, b) in values
            .as_array()
            .unwrap()
            .iter()
            .zip(expected["expected"]["resources"][key].as_array().unwrap())
        {
            let (a, b) = (a.as_f64().unwrap(), b.as_f64().unwrap());
            assert!(
                (a - b).abs() <= 1e-8_f64.max(b.abs() * 1e-9),
                "{key}: {a} != {b}"
            );
        }
    }
    assert_ne!(
        data["variants"][0]["metrics"]["resources"]["powergrid_mw"],
        data["variants"][1]["metrics"]["resources"]["powergrid_mw"]
    );
    drop(input);
    assert!(child.wait().unwrap().success());
}

#[test]
#[ignore = "requires the pinned Pyfa eve.db"]
fn stdio_session_registration_exposes_only_the_consented_esi_routes() {
    use std::{fs, net::TcpListener};
    let directory = env::temp_dir().join(format!("rufa-registration-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&directory).unwrap();
    let registration = directory.join("registration.json");
    for writes in [false, true] {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        fs::write(
            &registration,
            json!({
                "client_id":"fixture-client",
                "redirect_uri":format!("http://127.0.0.1:{port}/esi/callback"),
                "allow_fitting_writes":writes
            })
            .to_string(),
        )
        .unwrap();
        drop(listener);
        let mut child = server_command()
            .args(["mcp", "--eve-db"])
            .arg(pinned_database())
            .arg("--esi-registration")
            .arg(&registration)
            .env_remove("DBUS_SESSION_BUS_ADDRESS")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap());
        let mut request = |id, method: &str, mut params: Value| {
            params["_meta"] = json!({"io.modelcontextprotocol/protocolVersion":"2026-07-28", "io.modelcontextprotocol/clientCapabilities":{}});
            writeln!(
                input,
                "{}",
                json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})
            )
            .unwrap();
            input.flush().unwrap();
            let mut line = String::new();
            assert!(output.read_line(&mut line).unwrap() > 0);
            let response: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(response["id"], id);
            response["result"].clone()
        };
        let result = request(1, "tools/list", json!({}));
        let has = |name: &str| {
            result["tools"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["name"] == name)
        };
        for name in [
            "get_esi_connection",
            "begin_esi_connection",
            "read_esi_character",
            "release_esi_connection",
            "cancel_esi_connection",
            "resolve_market_quotes",
        ] {
            assert!(has(name), "missing {name}");
        }
        assert_eq!(has("manage_esi_fittings"), writes);
        assert!(has("refresh_saved_character"));
        assert!(!has("resume_esi_connection") && !has("forget_esi_connection"));
        let begin = request(
            2,
            "tools/call",
            json!({"name":"begin_esi_connection","arguments":{}}),
        );
        assert_eq!(begin["isError"], false, "{begin}");
        assert!(
            begin["structuredContent"]["sign_in_url"]
                .as_str()
                .unwrap()
                .starts_with(&format!("http://127.0.0.1:{port}/"))
        );
        assert!(TcpListener::bind(("127.0.0.1", port)).is_err());
        // Dispatch releases the decoded schema tree. Rediscovery must still
        // honor the same registration, including fitting write consent.
        assert_eq!(request(3, "tools/list", json!({})), result);
        drop(input);
        assert!(child.wait().unwrap().success());
    }
    fs::remove_dir_all(directory).unwrap();
}

// Guards discovery-only EOF and the stateless protocol lifecycle on fresh processes.
#[test]
#[ignore = "requires the pinned Pyfa eve.db"]
fn stdio_discovery_and_inline_requests_close_cleanly() {
    let db = pinned_database();
    assert!(db.is_file(), "Set RUFA_EVE_DB to the pinned Pyfa eve.db.");
    for inline_call in [false, true] {
        let mut child = server_command()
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
            let mut tools: Vec<_> = list["result"]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .map(|tool| tool["name"].as_str().unwrap())
                .collect();
            tools.sort_unstable();
            let mut expected = vec![
                "attach_profile",
                "backup_saved_fits",
                "browse_builtin_implant_sets",
                "browse_catalog",
                "browse_combat_profiles",
                "export_combat_profiles",
                "browse_market_groups",
                "browse_market_items",
                "browse_recent_market_items",
                "browse_saved_characters",
                "browse_saved_fits",
                "browse_saved_implant_sets",
                "browse_ship_groups",
                "cancel_job",
                "capture_fit",
                "derive_fit",
                "describe_environment",
                "estimate_fit_price",
                "evaluate_fits",
                "evaluate_local_fits",
                "export_fit",
                "export_saved_html",
                "export_saved_implant_sets",
                "get_job",
                "import_fit_files",
                "import_skill_text",
                "inspect_catalog_item",
                "inspect_pyfa_character",
                "inspect_pyfa_preferences",
                "inspect_saved_implant_set",
                "plan_saved_fit_purchase",
                "release_job",
                "release_workspace",
                "resolve_market_quotes",
                "start_search",
            ];
            expected.extend([
                "copy_saved_fit",
                "delete_saved_fit",
                "clear_price_cache",
                "edit_attribute_overrides",
                "edit_saved_character_roster",
                "edit_saved_character_skills",
                "edit_saved_fit_notes",
                "edit_saved_implant_set",
                "import_combat_profiles",
                "edit_combat_profiles",
                "import_saved_implant_sets",
                "select_saved_fit_combat_profiles",
                "select_saved_fit_pilot",
                "recover_deleted_fit",
                "recover_save_receipt",
                "rename_saved_fit",
                "save_fit",
            ]);
            expected.extend([
                "capture_live_fit",
                "inspect_live_tabs",
                "select_live_fit",
                "inspect_live_history",
                "manage_live_logging",
                "step_live_history",
            ]);
            expected.sort_unstable();
            assert_eq!(tools, expected);
            {
                writeln!(
                    input,
                    "{}",
                    json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{
                        "_meta":meta,"name":"capture_live_fit",
                        "arguments":{"profile":1,"profile_generation":"unregistered"}
                    }})
                )
                .unwrap();
                input.flush().unwrap();
                line.clear();
                assert!(output.read_line(&mut line).unwrap() > 0);
                let capture: Value = serde_json::from_str(&line).unwrap();
                assert_eq!(capture["id"], 3);
                assert_eq!(capture["result"]["isError"], true, "{capture}");
                assert_eq!(
                    capture["result"]["structuredContent"]["code"], "desktop_unavailable",
                    "{capture}"
                );
                writeln!(
                    input,
                    "{}",
                    json!({"jsonrpc":"2.0","id":4,"method":"tools/list","params":{"_meta":meta}})
                )
                .unwrap();
                input.flush().unwrap();
                line.clear();
                assert!(output.read_line(&mut line).unwrap() > 0);
                let rediscovered: Value = serde_json::from_str(&line).unwrap();
                assert_eq!(rediscovered["id"], 4);
                assert_eq!(rediscovered["result"], list["result"]);
            }
        }
        drop(input);
        assert!(child.wait().unwrap().success());
    }
}

// Guards the legacy negotiated stdio cancellation notification and shared process recovery.
#[test]
#[ignore = "requires the pinned Pyfa eve.db and fixture snapshot"]
fn stdio_cancelled_evaluation_drops_response_and_allows_retry() {
    let db = pinned_database();
    assert!(db.is_file(), "Set RUFA_EVE_DB to the pinned Pyfa eve.db.");
    let eft = std::fs::read_to_string(
        fixture_root().join("inputs/legacy-eft/inputs/kestrel-insufficient-skills.eft"),
    )
    .unwrap();
    for _ in 0..3 {
        let mut child = server_command()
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
        let messages = format!("{request}\n{cancel}\n{barrier}\n");
        input.write_all(messages.as_bytes()).unwrap();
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

#[test]
fn game_data_language_keeps_help_in_english() {
    let help = server_command().arg("--help").output().unwrap();
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("Usage: rufa"));
    assert!(!String::from_utf8_lossy(&help.stdout).contains("--lang"));
    let removed = server_command()
        .args(["--lang", "zh", "mcp"])
        .output()
        .unwrap();
    assert!(!removed.status.success());
    assert!(removed.stdout.is_empty());
}

#[test]
#[ignore = "requires the pinned Pyfa eve.db"]
fn stdio_localized_game_data_and_english_tools() {
    let mut child = server_command()
        .args(["mcp", "--eve-db"])
        .arg(pinned_database())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut id = 0;
    let mut request = |method: &str, params: Value| {
        id += 1;
        let message = json!({"jsonrpc":"2.0", "id": id, "method":method, "params":params});
        writeln!(input, "{message}").unwrap();
        input.flush().unwrap();
        let mut line = String::new();
        assert!(output.read_line(&mut line).unwrap() > 0);
        let reply: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(reply["id"], id);
        assert!(reply.get("error").is_none(), "{reply}");
        if method == "initialize" {
            writeln!(
                input,
                "{}",
                json!({"jsonrpc":"2.0","method":"notifications/initialized"})
            )
            .unwrap();
        }
        reply["result"].clone()
    };
    let init = request(
        "initialize",
        json!({"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"rufa-language-test","version":"1"}}),
    );
    assert!(
        init["instructions"]
            .as_str()
            .unwrap()
            .contains("Call describe_environment")
    );
    let list = request("tools/list", json!({}));
    let tools = list["tools"].as_array().unwrap();
    for name in [
        "export_fit",
        "inspect_pyfa_character",
        "export_saved_html",
        "plan_saved_fit_purchase",
    ] {
        let tool = tools.iter().find(|t| t["name"] == name).unwrap();
        assert!(
            tool["inputSchema"]
                .to_string()
                .contains("game_data_language"),
            "{name}"
        );
    }
    for name in ["derive_fit", "import_skill_text"] {
        let tool = tools.iter().find(|t| t["name"] == name).unwrap();
        assert!(
            !tool["inputSchema"]
                .to_string()
                .contains("game_data_language"),
            "{name}"
        );
    }
    assert!(
        !tools
            .iter()
            .any(|tool| tool["name"] == "begin_esi_connection")
    );
    let mut call = |name: &str, arguments: Value, error: bool| {
        let result = request("tools/call", json!({"name":name, "arguments":arguments}));
        assert_eq!(result["isError"], error, "{name}: {result}");
        let value: Value =
            serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(value, result["structuredContent"]);
        value
    };
    let env = call("describe_environment", json!({}), false);
    assert_eq!(env["local_fitting"]["tool"], "evaluate_local_fits");
    assert_eq!(env["implementation"]["validation_status"], "validated");
    assert!(
        env["capacitor"]["example_eft"]
            .as_str()
            .unwrap()
            .contains("Kestrel")
    );
    for (language, hull, launcher, ammo, skill) in [
        (
            "en",
            "Kestrel",
            "Light Missile Launcher I",
            "Scourge Light Missile",
            "Gunnery",
        ),
        (
            "fr",
            "Kestrel",
            "Lance-missiles léger I",
            "Missile léger Scourge",
            "Armement",
        ),
        (
            "ja",
            "ケストレル",
            "ライトミサイルランチャーI",
            "スコージライトミサイル",
            "ガンナリー",
        ),
        (
            "ko",
            "케스트렐",
            "라이트 미사일 런처 I",
            "스커지 라이트 미사일",
            "터렛 운용",
        ),
        (
            "ru",
            "Kestrel",
            "Light Missile Launcher I",
            "Scourge Light Missile",
            "Ведение орудийного огня",
        ),
        ("zh", "茶隼级", "轻型导弹发射器 I", "鞭挞轻型导弹", "射击学"),
    ] {
        let page = call(
            "browse_catalog",
            json!({"view":"skills","text":skill,"game_data_language":language}),
            false,
        );
        assert!(
            page["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["type_id"] == 3300 && item["name"] == skill),
            "{language}: {page}"
        );
        if language == "en" {
            // A player can ask for a translated term on an existing English connection.
            for (view, lang, term, id) in [
                ("raw", "zh", "茶隼", 602),
                ("skills", "ru", "Ведение орудийного огня", 3300),
            ] {
                let page = call(
                    "browse_catalog",
                    json!({"view":view,"game_data_language":lang,"text":term}),
                    false,
                );
                assert_eq!(page["items"][0]["type_id"], id);
            }
        }
        let text = format!("{skill} IV");
        let imported = call(
            "import_skill_text",
            json!({"text":text,"base":{"default_skill_level":0,"skill_levels":{}}}),
            false,
        );
        assert_eq!(imported["pilot"]["skill_levels"]["3300"], 4, "{language}");
        let pilot = call(
            "inspect_pyfa_character",
            json!({"preset":"all_5","include_skill_text":true,"skill_type_ids":[3300],"game_data_language":language}),
            false,
        );
        assert_eq!(pilot["skills"][0]["name"], skill);
        let skill_text = pilot["skill_text"].as_str().unwrap();
        assert!(skill_text.contains(&format!("{skill} 5")), "{language}");
        let copy = call(
            "import_skill_text",
            json!({"text":skill_text,"base":{"default_skill_level":0,"skill_levels":{}}}),
            false,
        );
        assert_eq!(copy["lines_applied"], skill_text.lines().count());
        assert_eq!(copy["pilot"]["skill_levels"]["17940"], 5);
        let eft = format!("[{hull}, Test]\n{launcher}, {ammo}");
        let fit = call(
            "derive_fit",
            json!({"operation":"import","inputs":[eft]}),
            false,
        );
        let row = &fit["inputs"][0];
        assert_eq!(row["outcome"], "accepted", "{language}: {row}");
        assert_eq!(row["revision"]["ship_type_id"], 602);
        let exported = call(
            "export_fit",
            json!({"workspace":fit["workspace"],"revision":row["revision"]["id"],"format":"eft","game_data_language":language}),
            false,
        );
        let output = exported["text"].as_str().unwrap();
        assert!(
            output.contains(&format!("[{hull}, Test]")),
            "{language}: {output}"
        );
        assert!(
            output.contains(&format!("{launcher}, {ammo}")),
            "{language}: {output}"
        );
        let default_export = call(
            "export_fit",
            json!({"workspace":fit["workspace"],"revision":row["revision"]["id"],"format":"eft"}),
            false,
        );
        assert!(
            default_export["text"]
                .as_str()
                .unwrap()
                .contains("[Kestrel, Test]")
        );
        assert!(
            default_export["text"]
                .as_str()
                .unwrap()
                .contains("Light Missile Launcher I, Scourge Light Missile")
        );
        let again = call(
            "derive_fit",
            json!({"operation":"import","workspace":fit["workspace"],"inputs":[output]}),
            false,
        );
        assert_eq!(
            again["inputs"][0]["revision"]["racks"],
            row["revision"]["racks"]
        );
        call(
            "release_workspace",
            json!({"workspace":fit["workspace"]}),
            false,
        );
        if language == "zh" {
            check_mixed_eft(&mut call, skill_text);
        }
    }
    let pilot = call(
        "inspect_pyfa_character",
        json!({"preset":"all_5","include_skill_text":true,"skill_type_ids":[3300]}),
        false,
    );
    assert_eq!(pilot["skills"][0]["name"], "Gunnery");
    assert!(pilot["skill_text"].as_str().unwrap().contains("Gunnery 5"));
    drop(input);
    assert!(child.wait().unwrap().success());
}

fn check_mixed_eft(call: &mut impl FnMut(&str, Value, bool) -> Value, skill_text: &str) {
    for (view, text, type_id) in [
        ("raw", "茶隼", 602),
        ("ships", "茶隼", 602),
        ("market", "轻型导弹发射器", 499),
        ("skills", "射击学", 3300),
    ] {
        let page = call(
            "browse_catalog",
            json!({"view":view,"text":text,"game_data_language":"zh"}),
            false,
        );
        assert_eq!(page["items"][0]["type_id"], type_id);
        assert!(page["items"][0]["name"].as_str().unwrap().contains(text));
    }
    let english = call(
        "browse_catalog",
        json!({"view":"ships","text":"Kestrel"}),
        false,
    );
    assert_eq!(english["items"][0]["name"], "Kestrel");
    let ships = call(
        "browse_ship_groups",
        json!({"group_id":25,"game_data_language":"zh"}),
        false,
    );
    assert_eq!(ships["groups"][0]["name"], "护卫舰");
    let market = call(
        "browse_market_groups",
        json!({"game_data_language":"zh"}),
        false,
    );
    assert!(
        market["groups"]
            .as_array()
            .unwrap()
            .iter()
            .any(|g| g["name"] == "舰船装备")
    );
    let launchers = call(
        "browse_market_items",
        json!({"market_group_id":640,"game_data_language":"zh"}),
        false,
    );
    assert_eq!(launchers["items"][0]["name"], "轻型导弹发射器 I");
    let detail = call(
        "inspect_catalog_item",
        json!({"name":"茶隼级","game_data_language":"zh","include_description":true,"include_traits":true}),
        false,
    );
    assert_eq!(detail["name"], "Kestrel");
    assert_eq!(detail["localized_names"]["zh"], "茶隼级");
    assert!(detail["description"].as_str().unwrap().contains("茶隼级"));
    let ambiguous = call("inspect_catalog_item", json!({"name":"《和平艾玛》"}), true);
    assert_eq!(ambiguous["code"], "ambiguous_type");
    assert!(ambiguous["detail"].as_str().unwrap().contains("type_id"));
    let skills = call(
        "import_skill_text",
        json!({"text":"射击学 IV\nCaldari Frigate III\n采矿驳船操作 II","base":{"default_skill_level":0,"skill_levels":{}}}),
        false,
    );
    assert_eq!(skills["pilot"]["skill_levels"]["3300"], 4);
    assert_eq!(skills["pilot"]["skill_levels"]["3330"], 3);
    assert_eq!(skills["pilot"]["skill_levels"]["17940"], 2);
    assert_eq!(
        call("inspect_catalog_item", json!({"name":"采矿驳船操作"}), true)["code"],
        "ambiguous_type"
    );
    assert!(skill_text.contains("采矿驳船操作 5"));
    let ambiguous = call("inspect_catalog_item", json!({"name":"家畜"}), true);
    assert_eq!(ambiguous["code"], "ambiguous_type");
    for id in ["3725", "21734"] {
        assert!(ambiguous["detail"].as_str().unwrap().contains(id));
    }
    let ambiguous_skill = call(
        "import_skill_text",
        json!({"text":"アマー暗号方式 IV","base":{"default_skill_level":0,"skill_levels":{}}}),
        true,
    );
    assert!(
        ambiguous_skill["detail"]
            .as_str()
            .unwrap()
            .contains("Ambiguous skill name"),
        "{ambiguous_skill}"
    );
    let zh = include_str!("fixtures/kestrel-zh.eft");
    let en = include_str!("fixtures/kestrel-insufficient-skills.eft");
    let mixed = format!(
        "{0}\n鞭挞轻型导弹 x100",
        zh.replace(',', "，")
            .replacen("损伤控制 I", "Damage Control I", 1)
            .replacen("轻型导弹发射器 I", "ライトミサイルランチャーI", 1)
            .replacen("鞭挞轻型导弹", "Missile léger Scourge", 1)
    );
    let imports = call(
        "derive_fit",
        json!({"operation":"import","inputs":[zh,en,mixed,"[茶隼级, 试装]\n无此装备","[不存在, 示例]"]}),
        false,
    );
    let rows = &imports["inputs"];
    for i in 0..3 {
        assert_eq!(rows[i]["outcome"], "accepted", "{}", rows[i]);
        assert_eq!(rows[i]["revision"]["ship_type_id"], 602);
        assert_eq!(rows[i]["revision"]["racks"], rows[0]["revision"]["racks"]);
    }
    assert_eq!(rows[3]["outcome"], "partial");
    assert!(
        rows[3]["issues"][0]["detail"]
            .as_str()
            .unwrap()
            .contains("no item named")
    );
    assert_eq!(rows[4]["outcome"], "rejected");
    assert_eq!(rows[4]["issue"]["code"], "unknown_ship");
    assert!(
        rows[4]["issue"]["detail"]
            .as_str()
            .unwrap()
            .contains("no ship named")
    );
    let workspace = &imports["workspace"];
    let evaluation = call(
        "evaluate_fits",
        json!({"workspace":workspace,"revisions":[rows[0]["revision"]["id"],rows[1]["revision"]["id"]],"pilots":["all_5"]}),
        false,
    );
    let variants = &evaluation["variants"];
    assert!(
        variants[0]["metrics"]["paper_dps"]["total"]
            .as_f64()
            .unwrap()
            > 0.0
    );
    assert_eq!(variants[0]["metrics"], variants[1]["metrics"]);

    let stats = call(
        "export_fit",
        json!({"workspace":workspace,"revision":rows[0]["revision"]["id"],"format":"stats","pilot":"all_5","game_data_language":"zh"}),
        false,
    );
    let text = stats["text"].as_str().unwrap();
    assert!(text.contains("轻导主动盾 (茶隼级)"));
    assert!(text.contains("Volley") && text.contains("Scan resolution"));
    let original = &rows[2]["revision"];
    let mut export = |format: &str| {
        let out = call(
            "export_fit",
            json!({"workspace":workspace,"revision":original["id"],"format":format,"game_data_language":"zh"}),
            false,
        );
        out["text"].as_str().unwrap().to_owned()
    };
    let eft = export("eft");
    assert!(eft.contains("[茶隼级, 轻导主动盾]"));
    assert!(eft.contains("轻型导弹发射器 I, 鞭挞轻型导弹"));
    assert!(export("multi_buy").contains("轻型导弹发射器 I x4"));
    let html = export("html_safe");
    assert!(html.contains(r#"<html lang="en">"#));
    assert!(html.contains("轻型导弹发射器 I, 鞭挞轻型导弹"));
    assert!(export("xml").contains("<shipType value=\"Kestrel\"/>"));
    let reimport = call(
        "derive_fit",
        json!({"operation":"import","workspace":workspace,"inputs":[eft]}),
        false,
    );
    assert_eq!(reimport["inputs"][0]["outcome"], "accepted");
    for key in ["ship_type_id", "racks", "cargo", "title"] {
        assert_eq!(reimport["inputs"][0]["revision"][key], original[key]);
    }
    call("release_workspace", json!({"workspace":workspace}), false);
}
