use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rustc-check-cfg=cfg(rufa_bundled_tools)");
    println!("cargo:rustc-check-cfg=cfg(rufa_bundled_local)");
    const LAUNCHER: &str = "pyfa_adapter/launcher.py";
    println!("cargo:rerun-if-changed={LAUNCHER}");
    let launcher = fs::read_to_string(LAUNCHER).expect("read the Pyfa launcher");
    let (_, pin_source) = launcher
        .split_once("\nPYFA_PIN = ")
        .expect("find the JSON Pyfa pin");
    let pin = serde_json::Deserializer::from_str(pin_source)
        .into_iter::<serde_json::Value>()
        .next()
        .expect("read the Pyfa pin")
        .expect("parse the Pyfa pin as JSON");
    let text = |field: &str| {
        pin[field]
            .as_str()
            .unwrap_or_else(|| panic!("invalid Pyfa pin field {field}"))
    };
    let number = |field: &str| {
        pin[field]
            .as_u64()
            .unwrap_or_else(|| panic!("invalid Pyfa pin field {field}"))
    };
    let release = text("release");
    let output = format!(
        "pub const PYFA_BUILD: Build = Build {{
    pyfa_release: {release:?},
    pyfa_commit: {commit:?},
    eve_client_build: {client_build},
    eve_dump_unix_s: {dump_time},
    eve_db_schema: {db_schema},
    eve_db_sha256: {db_sha256:?},
}};
const PINNED_DB_BYTES: u64 = {db_bytes};
pub const PYFA_ORACLE_SOURCE_SHA256: &str = {oracle_sha256:?};
#[cfg(feature = \"mcp-preview\")]
pub(crate) const SOURCE_ZIP_SHA256: &str = {zip_sha256:?};
#[cfg(feature = \"mcp-preview\")]
pub(crate) const SOURCE_ZIP_FILES: usize = {zip_files};
",
        commit = text("commit"),
        client_build = number("client_build"),
        dump_time = number("dump_time"),
        db_schema = number("db_schema"),
        db_sha256 = text("db_sha256"),
        db_bytes = number("db_bytes"),
        oracle_sha256 = text("oracle_source_sha256"),
        zip_sha256 = text("source_zip_sha256"),
        zip_files = number("source_zip_files"),
    );
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo OUT_DIR"));
    fs::write(out.join("pyfa_pin.rs"), output).expect("write compiled Pyfa pin");

    // Keep the database outside the release. Only its verified block digests
    // are needed to prepare catalog rows during the whole-file check.
    const BLOCKS: &str = "src/pyfa_db_blocks.json";
    println!("cargo:rerun-if-changed={BLOCKS}");
    let blocks: serde_json::Value =
        serde_json::from_slice(&fs::read(BLOCKS).expect("read database hashes"))
            .expect("parse database hashes");
    assert_eq!(
        blocks["db_sha256"], pin["db_sha256"],
        "stale game database hashes"
    );
    let size = blocks["block_bytes"].as_u64().expect("database block size");
    assert_eq!(size, 65536);
    let hashes = blocks["blocks"].as_array().expect("game database hashes");
    assert_eq!(hashes.len() as u64, number("db_bytes").div_ceil(size));
    let mut digest_bytes = Vec::with_capacity(hashes.len() * 32);
    for digest in hashes {
        let digest = digest.as_str().expect("hexadecimal block digest");
        assert!(digest.len() == 64 && digest.is_ascii());
        for i in (0..64).step_by(2) {
            digest_bytes
                .push(u8::from_str_radix(&digest[i..i + 2], 16).expect("hexadecimal block digest"));
        }
    }
    fs::write(out.join("db_blocks.bin"), digest_bytes).expect("write game database hashes");

    #[cfg(feature = "prepared-local")]
    {
        println!("cargo:rerun-if-env-changed=RUFA_LOCAL_SOURCE");
        if env::var_os("RUFA_LOCAL_SOURCE").is_some() {
            env::var("RUFA_LOCAL_INPUTS").expect("missing local source input fingerprint");
            println!("cargo:rustc-cfg=rufa_bundled_local");
        }
    }
    #[cfg(feature = "mcp-preview")]
    {
        write_installer_pin(&out, &launcher);
        write_combat_profiles(&out);
        pack_inputs(&out);
    }
}

#[cfg(feature = "mcp-preview")]
fn write_installer_pin(out: &std::path::Path, launcher: &str) {
    use sha2::{Digest, Sha256};

    let runtime = fs::read("pyfa_adapter/runtime.json").expect("read Python runtime pin");
    let pin = format!(
        r#"pub(super) const LAUNCHER_LEN: u64 = {};
pub(super) const LAUNCHER_SHA256: &str = "{:x}";
pub(super) const RUNTIME_SHA256: &str = "{:x}";
"#,
        launcher.len(),
        Sha256::digest(launcher.as_bytes()),
        Sha256::digest(runtime),
    );
    fs::write(out.join("installer_pin.rs"), pin).expect("write installer pin");
}

// Both the executable and the Pyfa library look up these profiles by ID.
// Compile sorted slices so neither needs a JSON parser and two maps for them.
#[cfg(feature = "mcp-preview")]
fn write_combat_profiles(out: &std::path::Path) {
    use std::{collections::BTreeMap, fmt::Write};

    const INPUT: &str = "src/pyfa_builtin_combat_profiles.json";
    println!("cargo:rerun-if-changed={INPUT}");
    let mut profiles: serde_json::Value =
        serde_json::from_slice(&fs::read(INPUT).expect("read builtin combat profiles"))
            .expect("parse builtin combat profiles");
    let damage: BTreeMap<i64, (String, [f64; 4])> =
        serde_json::from_value(profiles["damage"].take()).expect("damage patterns");
    let targets: BTreeMap<i64, (String, serde_json::Value)> =
        serde_json::from_value(profiles["targets"].take()).expect("targets");

    let mut rows = String::from("pub(super) static DAMAGE: &[(i64, &str, [f64; 4])] = &[\n");
    for (id, (name, weights)) in damage {
        writeln!(rows, "({id}, {name:?}, {weights:?}),").unwrap();
    }
    // A 31.8% resistance is a literal Pyfa value, unrelated to 1/pi.
    rows.push_str("];\n#[allow(clippy::approx_constant)]\npub(super) static TARGETS: &[(i64, &str, TargetProfile)] = &[\n");
    for (id, (name, mut profile)) in targets {
        let resistances: [f64; 4] = serde_json::from_value(profile["resistances"].take()).unwrap();
        let speed = profile["speed_m_per_s"].as_f64().unwrap();
        let radius = profile["radius_m"].as_f64().unwrap();
        let signature: Option<f64> =
            serde_json::from_value(profile["signature_radius_m"].take()).unwrap();
        let hp: Option<f64> = serde_json::from_value(profile["hp"].take()).unwrap();
        writeln!(rows, "({id}, {name:?}, TargetProfile {{ resistances: {resistances:?}, \
            speed_m_per_s: {speed:?}, signature_radius_m: {signature:?}, radius_m: {radius:?}, hp: {hp:?} }}),").unwrap();
    }
    rows.push_str("];\n");
    fs::write(out.join("combat_profiles.rs"), rows).expect("write builtin combat profiles");
}

// Preserve the independently regenerated inputs in source releases. Only the
// native application packs them, and it opens each view on demand.
#[cfg(feature = "mcp-preview")]
fn pack_inputs(out: &std::path::Path) {
    let pack = |path: &std::path::Path| {
        println!("cargo:rerun-if-changed={}", path.display());
        let data = fs::read(path).expect("read bundled input");
        assert!(
            data.len() <= 4 * 1024 * 1024,
            "bundled input too large: {}",
            path.display()
        );
        let block = zstd::bulk::compress(&data, 16).expect("compress bundled input");
        let name = PathBuf::from(path.file_stem().unwrap()).with_extension("zst");
        fs::write(out.join(name), block).expect("write bundled input");
    };
    for path in [
        "pyfa_adapter/runtime.json",
        "src/preview/pyfa_item_effects.json",
        "src/preview/pyfa_market_item_attributes.json",
        "src/preview/pyfa_market_damage_weights.json",
        "src/preview/pyfa_market_search.json",
        "src/preview/pyfa_port_aliases.tsv",
    ] {
        pack(path.as_ref());
    }
    println!("cargo:rerun-if-changed=src/refine_data/catalog.rs");
    for entry in fs::read_dir("src").expect("list dogma tables") {
        let path = entry.expect("dogma path").path();
        let name = path.file_name().unwrap().to_string_lossy();
        if name.starts_with("catalog_") && name.ends_with("dogma.json") {
            pack(&path);
        }
    }
}
