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
#[cfg(windows)]
const MAX_RECENT_MARKET_BYTES: u64 = 4096;
const MAX_RECENT_MARKET_ITEMS: usize = 64;
const RECENT_MARKET_LIMIT: &str = "recent items exceed the 64-entry limit";
#[cfg(windows)]
const RECENT_MARKET: &str = "pyfaMarketRecentlyUsedModules";
pub(super) const FITTING: &str = "pyfaServiceFittingOptions";
pub(super) const EOS: &str = "pyfaEOSSettings";
pub(super) const GLOBAL_CHARACTER: &str = "useGlobalCharacter";
pub(super) const GLOBAL_DAMAGE_PATTERN: &str = "useGlobalDamagePattern";
pub(super) const FACTOR_RELOAD: &str = "useGlobalForceReload";
pub(super) const STRICT_SKILL_LEVELS: &str = "strictSkillLevels";
pub(super) const DEFAULT_SPOOL_SCALE: &str = "globalDefaultSpoolupPercentage";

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

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Value {
    None,
    Bool(bool),
    Int(i64),
    Float(f64),
    String(String),
    IntegerList(Vec<i64>),
}

#[derive(Clone, Copy)]
pub(super) enum CaptureSettings {
    Fit,
    CombatProfiles,
}

impl ProfileSettings {
    pub(super) fn read(save_dir: &Path) -> Result<Self, Issue> {
        Self::read_for_capture(save_dir, None)
    }

    pub(super) fn read_for_capture(
        save_dir: &Path,
        capture: Option<CaptureSettings>,
    ) -> Result<Self, Issue> {
        let mut files = BTreeMap::new();
        let mut maps = BTreeMap::new();
        for name in [FITTING, EOS] {
            let (hash, map) = read_primitive_settings(save_dir, name, false)?;
            files.insert(name.to_owned(), hash);
            maps.insert(name, map);
        }
        let fitting = &maps[FITTING];
        require(fitting, FITTING, GLOBAL_CHARACTER, Value::Bool(false))?;
        let factor_reload = match fitting.get(FACTOR_RELOAD) {
            Some(Value::Bool(true)) if matches!(capture, Some(CaptureSettings::Fit)) => true,
            Some(Value::Bool(true)) => {
                return Err(unsupported(
                    FITTING,
                    "For a saved fit with Factor Reload, use capture_fit without combat_profiles, then evaluate_fits with fitting metrics and the captured pilot. This action requires Factor Reload off.",
                ));
            }
            _ => {
                require(fitting, FITTING, FACTOR_RELOAD, Value::Bool(false))?;
                false
            }
        };
        let global_incoming_damage = match fitting.get(GLOBAL_DAMAGE_PATTERN) {
            Some(&Value::Bool(true))
                if matches!(capture, Some(CaptureSettings::CombatProfiles)) =>
            {
                true
            }
            _ => {
                require(fitting, FITTING, GLOBAL_DAMAGE_PATTERN, Value::Bool(false))?;
                false
            }
        };
        let eos = &maps[EOS];
        require(eos, EOS, STRICT_SKILL_LEVELS, Value::Bool(true))?;
        require(
            eos,
            EOS,
            "useStaticAdaptiveArmorHardener",
            Value::Bool(false),
        )?;
        require(eos, EOS, DEFAULT_SPOOL_SCALE, Value::Float(1.0))?;
        Ok(Self {
            files,
            provenance: "pyfa_2_70_0_persisted_settings",
            strict_skill_levels: true,
            factor_reload,
            global_incoming_damage,
            default_spool_percent: 100,
        })
    }
}

/// Read only the bounded primitive settings shape; never execute pickle code.
pub(super) fn read_primitive_settings(
    save_dir: &Path,
    name: &str,
    allow_single_pair: bool,
) -> Result<(Option<String>, BTreeMap<String, Value>), Issue> {
    let bytes = read_settings_bytes(save_dir, name, allow_single_pair, MAX_FILE_BYTES)?;
    let map = match &bytes {
        Some(bytes) => decode(bytes, allow_single_pair).map_err(|why| unsupported(name, why))?,
        None => BTreeMap::new(),
    };
    Ok((settings_hash(bytes.as_deref()), map))
}

#[cfg(windows)]
pub(super) fn read_recent_market_settings(
    save_dir: &Path,
) -> Result<(Option<String>, Option<Vec<i64>>), Issue> {
    let bytes = read_settings_bytes(save_dir, RECENT_MARKET, true, MAX_RECENT_MARKET_BYTES)?;
    let ids = match &bytes {
        Some(bytes) => {
            let mut settings =
                decode_settings(bytes, true, Some(RECENT_MARKET)).map_err(|why| {
                    if why == RECENT_MARKET_LIMIT {
                        Issue::new(
                            "resource_limit",
                            format!("settings/{RECENT_MARKET}"),
                            why,
                            false,
                        )
                    } else {
                        unsupported(RECENT_MARKET, why)
                    }
                })?;
            match settings.remove(RECENT_MARKET) {
                Some(Value::IntegerList(ids)) => Some(ids),
                None => None,
                _ => {
                    return Err(unsupported(
                        RECENT_MARKET,
                        "recent items must be an integer list",
                    ));
                }
            }
        }
        None => None,
    };
    Ok((settings_hash(bytes.as_deref()), ids))
}

/// Revalidate a settings file already decoded for the operation.
#[cfg(windows)]
pub(super) fn primitive_settings_hash(
    save_dir: &Path,
    name: &str,
) -> Result<Option<String>, Issue> {
    let bytes = read_settings_bytes(save_dir, name, true, MAX_FILE_BYTES)?;
    Ok(settings_hash(bytes.as_deref()))
}

fn settings_hash(bytes: Option<&[u8]>) -> Option<String> {
    bytes.map(|value| format!("{:x}", Sha256::digest(value)))
}

fn read_settings_bytes(
    save_dir: &Path,
    name: &str,
    require_containment: bool,
    max_bytes: u64,
) -> Result<Option<Vec<u8>>, Issue> {
    let path = save_dir.join("settings").join(name);
    if require_containment {
        match std::fs::canonicalize(save_dir.join("settings")) {
            Ok(directory) if !directory.starts_with(save_dir) => {
                return Err(unsupported(
                    name,
                    "settings directory leaves the attached profile",
                ));
            }
            Ok(_) => (),
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(io_issue(name, e)),
        }
    }
    match File::open(&path) {
        Ok(file) => {
            if require_containment {
                verify_containment(&file, &path, save_dir, name)?;
            }
            let mut bytes = Vec::new();
            file.take(max_bytes + 1)
                .read_to_end(&mut bytes)
                .map_err(|e| io_issue(name, e))?;
            if bytes.len() as u64 > max_bytes {
                return Err(unsupported(name, "settings file exceeds the size limit"));
            }
            Ok(Some(bytes))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io_issue(name, e)),
    }
}

fn verify_containment(file: &File, path: &Path, save_dir: &Path, name: &str) -> Result<(), Issue> {
    let resolved = opened_path(file, path).map_err(|e| io_issue(name, e))?;
    if !resolved.starts_with(save_dir) {
        return Err(unsupported(
            name,
            "settings file leaves the attached profile",
        ));
    }
    Ok(())
}

#[cfg(windows)]
fn opened_path(file: &File, _path: &Path) -> io::Result<std::path::PathBuf> {
    use std::{
        ffi::OsString,
        os::windows::{ffi::OsStringExt, io::AsRawHandle},
    };
    use windows_sys::Win32::Storage::FileSystem::GetFinalPathNameByHandleW;

    let mut buffer = vec![0u16; 32768];
    // The kernel resolves the already-open handle, so pathname replacement
    // cannot redirect the read after this check.
    let length = unsafe {
        GetFinalPathNameByHandleW(
            file.as_raw_handle(),
            buffer.as_mut_ptr(),
            buffer.len() as u32,
            0,
        )
    } as usize;
    if length == 0 {
        return Err(io::Error::last_os_error());
    }
    if length >= buffer.len() {
        return Err(io::Error::other("settings path exceeds the size limit"));
    }
    buffer.truncate(length);
    Ok(std::path::PathBuf::from(OsString::from_wide(&buffer)))
}

#[cfg(not(windows))]
fn opened_path(_file: &File, _path: &Path) -> io::Result<std::path::PathBuf> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "preference handle containment is supported on Windows only",
    ))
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
        let matches = *value == default || (key == DEFAULT_SPOOL_SCALE && *value == Value::Int(1));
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

// Accept a flat string-keyed dictionary with primitive values or one designated
// integer-list entry. Object construction, memo references and nested
// collections are rejected.
fn decode(bytes: &[u8], allow_single_pair: bool) -> Result<BTreeMap<String, Value>, &'static str> {
    decode_settings(bytes, allow_single_pair, None)
}

fn decode_settings(
    bytes: &[u8],
    allow_single_pair: bool,
    integer_list_key: Option<&str>,
) -> Result<BTreeMap<String, Value>, &'static str> {
    // Python emits an unframed protocol-5 encoding for an empty dictionary.
    if allow_single_pair && (bytes == b"\x80\x05}\x94." || bytes == b"\x80\x05}.") {
        return Ok(BTreeMap::new());
    }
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
        _ if !allow_single_pair => return Err("unsupported dictionary encoding"),
        _ => {
            // Pyfa's pickle writer uses SETITEM (without MARK) for one pair.
            p.pos -= 1;
            let key = match p.value()? {
                Value::String(s) => s,
                _ => return Err("settings key is not a string"),
            };
            let value = p.setting_value(&key, integer_list_key)?;
            if p.byte()? != b's' || p.byte()? != b'.' || p.pos != bytes.len() {
                return Err("trailing or unsupported pickle data");
            }
            map.insert(key, value);
            return Ok(map);
        }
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
        let value = p.setting_value(&key, integer_list_key)?;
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
    fn setting_value(
        &mut self,
        key: &str,
        integer_list_key: Option<&str>,
    ) -> Result<Value, &'static str> {
        if integer_list_key == Some(key) {
            return self.integer_list().map(Value::IntegerList);
        }
        self.value()
    }

    fn integer_list(&mut self) -> Result<Vec<i64>, &'static str> {
        if self.byte()? != b']' {
            return Err("recent items must be an integer list");
        }
        self.memo();
        let mut ids = Vec::new();
        if self.peek()? == b'(' {
            self.pos += 1;
            while self.peek()? != b'e' {
                if ids.len() == MAX_RECENT_MARKET_ITEMS {
                    return Err(RECENT_MARKET_LIMIT);
                }
                ids.push(self.integer()?);
            }
            self.pos += 1;
        } else if matches!(self.peek()?, b'K' | b'M' | b'J' | 0x8a) {
            ids.push(self.integer()?);
            if self.byte()? != b'a' {
                return Err("invalid recent item append");
            }
        }
        Ok(ids)
    }

    fn integer(&mut self) -> Result<i64, &'static str> {
        if self.peek()? != 0x8a {
            return match self.value()? {
                Value::Int(id) => Ok(id),
                _ => Err("recent item ID is not an integer"),
            };
        }
        self.pos += 1;
        let size = self.byte()? as usize;
        if size > 8 {
            return Err("recent item ID exceeds the signed integer range");
        }
        let bytes = self.take(size)?;
        let fill = if bytes.last().is_some_and(|last| last & 0x80 != 0) {
            0xff
        } else {
            0
        };
        let mut extended = [fill; 8];
        extended[..size].copy_from_slice(bytes);
        Ok(i64::from_le_bytes(extended))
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
    fn preferences_allow_empty_and_single_pair_without_changing_capture_rules() {
        let single = pickle(b"}\x94\x8c\x07version\x94\x8c\x08retained\x94s.");
        assert_eq!(
            decode(&single, true).unwrap().get("version"),
            Some(&Value::String("retained".to_owned()))
        );
        assert!(decode(&single, false).is_err());
        assert!(decode(b"\x80\x05}\x94.", true).unwrap().is_empty());
        assert!(decode(b"\x80\x05}\x94.", false).is_err());
        let framed_empty = pickle(b"}\x94.");
        assert!(decode(&framed_empty, true).unwrap().is_empty());
        // Saved-fit capture already accepted a framed empty dictionary as defaults.
        assert!(decode(&framed_empty, false).unwrap().is_empty());
        assert!(decode(&pickle(b"}\x94cos\nsystem\nNs."), true).is_err());
    }
    #[cfg(windows)]
    #[test]
    fn preference_handle_must_resolve_inside_attached_profile() {
        let attached = profile();
        let foreign = profile();
        let contained = attached.join("settings").join("sample");
        let outside = foreign.join("settings").join("sample");
        fs::write(&contained, b"inside").unwrap();
        fs::write(&outside, b"outside").unwrap();
        let root = fs::canonicalize(&attached).unwrap();
        assert!(
            verify_containment(
                &File::open(&contained).unwrap(),
                &contained,
                &root,
                "sample"
            )
            .is_ok()
        );
        assert_eq!(
            verify_containment(&File::open(&outside).unwrap(), &contained, &root, "sample")
                .unwrap_err()
                .code,
            "unsupported_profile_settings"
        );
        fs::remove_dir_all(attached).unwrap();
        fs::remove_dir_all(foreign).unwrap();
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
