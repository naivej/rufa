use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rustc-check-cfg=cfg(rufa_bundled_tools)");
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

    // Leave the pinned, independently regenerated JSON intact in source releases.
    // Only the native application needs the full set of optional catalog views.
    #[cfg(feature = "mcp-preview")]
    for (directory, table) in [
        ("src", "catalog_dogma"),
        ("src/preview", "pyfa_item_effects"),
        ("src/preview", "pyfa_market_item_attributes"),
    ] {
        let input = format!("{directory}/{table}.json");
        println!("cargo:rerun-if-changed={input}");
        let data = fs::read(input).expect("read catalog table");
        let block = lz4_flex::block::compress_prepend_size(&data);
        fs::write(out.join(format!("{table}.lz4")), block).expect("write packed catalog table");
    }
}
