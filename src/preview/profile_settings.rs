//! Bounded, non-executing reader for the primitive Pyfa 2.70.0 settings shape.
//!
//! Call `read` on both sides of the SQLite capture and compare the results. The
//! hashes include absent files, so creation, deletion and content changes count.
use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, Read},
    path::Path,
};

use schemars::JsonSchema;
use serde::Serialize;
use sha2::{Digest, Sha256};

use super::model::Issue;

const MAX_FILE_BYTES: u64 = 1024 * 1024;
const FITTING: &str = "pyfaServiceFittingOptions";
const EOS: &str = "pyfaEOSSettings";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, JsonSchema)]
pub(super) struct ProfileSettings {
    /// SHA-256 of each persisted file, or null if the file was absent.
    pub files: BTreeMap<String, Option<String>>,
    pub provenance: &'static str,
    pub strict_skill_levels: bool,
    pub factor_reload: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub global_incoming_damage: bool,
    /// M3 supports the Pyfa default spool scale of 1.0.
    pub default_spool_percent: u8,
}

#[derive(Debug, PartialEq)]
enum Value {
    None,
    Bool(bool),
    Int(i64),
    Float(f64),
    String(String),
}

impl ProfileSettings {
    #[cfg(test)]
    pub(super) fn read(save_dir: &Path) -> Result<Self, Issue> {
        Self::read_for_capture(save_dir, false)
    }

    pub(super) fn read_for_capture(save_dir: &Path, include_profiles: bool) -> Result<Self, Issue> {
        let mut files = BTreeMap::new();
        let mut maps = BTreeMap::new();
        for name in [FITTING, EOS] {
            let path = save_dir.join("settings").join(name);
            let bytes = match File::open(&path) {
                Ok(file) => {
                    let mut bytes = Vec::new();
                    file.take(MAX_FILE_BYTES + 1)
                        .read_to_end(&mut bytes)
                        .map_err(|e| io_issue(name, e))?;
                    if bytes.len() as u64 > MAX_FILE_BYTES {
                        return Err(unsupported(name, "settings file exceeds the size limit"));
                    }
                    Some(bytes)
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => None,
                Err(e) => return Err(io_issue(name, e)),
            };
            let map = match &bytes {
                Some(bytes) => decode(bytes).map_err(|why| unsupported(name, why))?,
                None => BTreeMap::new(),
            };
            files.insert(
                name.to_owned(),
                bytes
                    .as_ref()
                    .map(|bytes| format!("{:x}", Sha256::digest(bytes))),
            );
            maps.insert(name, map);
        }
        let fitting = &maps[FITTING];
        for key in ["useGlobalCharacter", "useGlobalForceReload"] {
            require(fitting, FITTING, key, Value::Bool(false))?;
        }
        let global_incoming_damage = match fitting.get("useGlobalDamagePattern") {
            Some(&Value::Bool(true)) if include_profiles => true,
            _ => {
                require(
                    fitting,
                    FITTING,
                    "useGlobalDamagePattern",
                    Value::Bool(false),
                )?;
                false
            }
        };
        let eos = &maps[EOS];
        require(eos, EOS, "strictSkillLevels", Value::Bool(true))?;
        require(
            eos,
            EOS,
            "useStaticAdaptiveArmorHardener",
            Value::Bool(false),
        )?;
        require(
            eos,
            EOS,
            "globalDefaultSpoolupPercentage",
            Value::Float(1.0),
        )?;
        Ok(Self {
            files,
            provenance: "pyfa_2_70_0_persisted_settings",
            strict_skill_levels: true,
            factor_reload: false,
            global_incoming_damage,
            default_spool_percent: 100,
        })
    }
}

fn is_false(value: &bool) -> bool {
    !*value
}

fn require(
    map: &BTreeMap<String, Value>,
    file: &str,
    key: &str,
    default: Value,
) -> Result<(), Issue> {
    if let Some(value) = map.get(key) {
        // Python treats numeric 1 and 1.0 alike for the spool setting.
        let matches = *value == default
            || (key == "globalDefaultSpoolupPercentage" && *value == Value::Int(1));
        if !matches {
            return Err(unsupported(
                file,
                format!("{key} has an unsupported value or type"),
            ));
        }
    }
    Ok(())
}

fn unsupported(file: &str, detail: impl Into<String>) -> Issue {
    Issue::new(
        "unsupported_profile_settings",
        format!("settings/{file}"),
        detail,
        false,
    )
}
fn io_issue(file: &str, error: io::Error) -> Issue {
    Issue::new(
        "profile_settings_read_failed",
        format!("settings/{file}"),
        error.to_string(),
        true,
    )
}

// Only a flat string-keyed dictionary and primitive values are accepted. This
// is deliberately not a pickle virtual machine: object construction, memo
// references, nested collections and all other opcodes are rejected.
fn decode(bytes: &[u8]) -> Result<BTreeMap<String, Value>, &'static str> {
    let mut p = Parser { bytes, pos: 0 };
    if p.take(2)? != [0x80, 5] {
        return Err("unsupported pickle protocol");
    }
    if p.byte()? != 0x95 {
        return Err("missing pickle frame");
    }
    let frame = u64::from_le_bytes(p.take(8)?.try_into().unwrap());
    if frame != (bytes.len() - p.pos) as u64 {
        return Err("invalid pickle frame length");
    }
    if p.byte()? != b'}' {
        return Err("settings root is not a dictionary");
    }
    p.memo();
    let mut map = BTreeMap::new();
    match p.byte()? {
        b'.' if p.pos == bytes.len() => return Ok(map),
        b'(' => (),
        _ => return Err("unsupported dictionary encoding"),
    }
    loop {
        if p.peek()? == b'u' {
            p.pos += 1;
            break;
        }
        let key = match p.value()? {
            Value::String(s) => s,
            _ => return Err("settings key is not a string"),
        };
        let value = p.value()?;
        if map.insert(key, value).is_some() {
            return Err("duplicate settings key");
        }
    }
    if p.byte()? != b'.' || p.pos != bytes.len() {
        return Err("trailing or unsupported pickle data");
    }
    Ok(map)
}

struct Parser<'a> {
    bytes: &'a [u8],
    pos: usize,
}
impl<'a> Parser<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8], &'static str> {
        let end = self.pos.checked_add(len).ok_or("pickle length overflow")?;
        let value = self.bytes.get(self.pos..end).ok_or("truncated pickle")?;
        self.pos = end;
        Ok(value)
    }
    fn byte(&mut self) -> Result<u8, &'static str> {
        Ok(self.take(1)?[0])
    }
    fn peek(&self) -> Result<u8, &'static str> {
        self.bytes.get(self.pos).copied().ok_or("truncated pickle")
    }
    fn memo(&mut self) {
        if self.bytes.get(self.pos) == Some(&0x94) {
            self.pos += 1;
        }
    }
    fn value(&mut self) -> Result<Value, &'static str> {
        let value = match self.byte()? {
            b'N' => Value::None,
            0x88 => Value::Bool(true),
            0x89 => Value::Bool(false),
            b'K' => Value::Int(self.byte()? as i64),
            b'M' => Value::Int(u16::from_le_bytes(self.take(2)?.try_into().unwrap()) as i64),
            b'J' => Value::Int(i32::from_le_bytes(self.take(4)?.try_into().unwrap()) as i64),
            b'G' => Value::Float(f64::from_be_bytes(self.take(8)?.try_into().unwrap())),
            0x8c => {
                let len = self.byte()? as usize;
                Value::String(
                    std::str::from_utf8(self.take(len)?)
                        .map_err(|_| "invalid UTF-8")?
                        .to_owned(),
                )
            }
            b'X' => {
                let len = u32::from_le_bytes(self.take(4)?.try_into().unwrap()) as usize;
                Value::String(
                    std::str::from_utf8(self.take(len)?)
                        .map_err(|_| "invalid UTF-8")?
                        .to_owned(),
                )
            }
            _ => return Err("unsupported pickle opcode"),
        };
        self.memo();
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        sync::atomic::{AtomicU64, Ordering},
    };
    static NEXT: AtomicU64 = AtomicU64::new(0);
    fn profile() -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!(
            "rufa-settings-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(path.join("settings")).unwrap();
        path
    }
    fn pickle(body: &[u8]) -> Vec<u8> {
        let mut out = vec![0x80, 5, 0x95];
        out.extend_from_slice(&(body.len() as u64).to_le_bytes());
        out.extend_from_slice(body);
        out
    }
    #[test]
    fn captures_actual_pyfa_primitive_files_and_absence() {
        let dir = profile();
        // Protocol 5 primitives as saved by Pyfa: a dict, memoized UTF-8 keys,
        // booleans, and a big-endian float. Unrelated preferences are retained
        // in the digest but do not affect the result.
        fs::write(dir.join("settings").join(FITTING), pickle(b"}\x94(\x8c\x12useGlobalCharacter\x94\x89\x8c\x0bpriceSystem\x94\x8c\x04Jita\x94u.")).unwrap();
        fs::write(dir.join("settings").join(EOS), pickle(b"}\x94(\x8c\x11strictSkillLevels\x94\x88\x8c\x1eglobalDefaultSpoolupPercentage\x94G\x3f\xf0\x00\x00\x00\x00\x00\x00u.")).unwrap();
        let first = ProfileSettings::read(&dir).unwrap();
        assert_eq!(first, ProfileSettings::read(&dir).unwrap());
        assert!(first.files.values().all(Option::is_some));
        fs::remove_file(dir.join("settings").join(EOS)).unwrap();
        assert_eq!(ProfileSettings::read(&dir).unwrap().files[EOS], None);
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn rejects_object_construction_opcode() {
        let dir = profile();
        fs::write(
            dir.join("settings").join(EOS),
            pickle(b"}\x94(cos\nsystem\nN u."),
        )
        .unwrap();
        assert_eq!(
            ProfileSettings::read(&dir).unwrap_err().code,
            "unsupported_profile_settings"
        );
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn rejects_global_character_override() {
        let dir = profile();
        fs::write(
            dir.join("settings").join(FITTING),
            pickle(b"}\x94(\x8c\x12useGlobalCharacter\x94\x88u."),
        )
        .unwrap();
        let err = ProfileSettings::read(&dir).unwrap_err();
        assert_eq!(err.code, "unsupported_profile_settings");
        assert!(err.detail.contains("useGlobalCharacter"));
        fs::remove_dir_all(dir).unwrap();
    }
}
