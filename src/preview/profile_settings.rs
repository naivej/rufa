//! Bounded, non-executing reader for the pinned Pyfa settings format.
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
const MAX_ID_LIST_FILE_BYTES: u64 = 4096;
const MAX_SETTING_IDS: usize = 64;
const SETTING_IDS_LIMIT: &str = "settings ID list exceeds the 64-entry limit";
const MAX_SHORT_MEMO_ENTRIES: usize = u8::MAX as usize + 1;
const RECENT_MARKET: &str = "pyfaMarketRecentlyUsedModules";
pub(super) const NETWORK: &str = "pyfaServiceNetworkSettings";
pub(super) const GRAPH: &str = "graphSettings";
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
pub(super) struct NetworkAccess(i64);

impl Default for NetworkAccess {
    fn default() -> Self {
        // NetworkSettings enables all four categories in the pinned release.
        Self(15)
    }
}

impl NetworkAccess {
    pub(super) const KEY: &str = "access";

    pub(super) fn from_setting(value: &Value) -> Option<Self> {
        match value {
            Value::Int(mask) => Some(Self(*mask)),
            _ => None,
        }
    }

    pub(super) fn enabled(self) -> bool {
        self.0 & 1 != 0
    }

    pub(super) fn eve_servers(self) -> bool {
        self.0 & 2 != 0
    }

    pub(super) fn pricing_updates(self) -> bool {
        self.0 & 4 != 0
    }

    pub(super) fn allows_eve(self) -> bool {
        self.enabled() && self.eve_servers()
    }

    pub(super) fn allows_pricing(self) -> bool {
        self.enabled() && self.pricing_updates()
    }
}

#[derive(Clone, Copy)]
pub(super) enum CaptureSettings {
    Fit,
    CrystalImplants,
    CombatProfiles,
}

impl ProfileSettings {
    pub(super) fn read(save_dir: &Path) -> Result<Self, Issue> {
        Self::read_for_capture(save_dir, None)
    }

    pub(super) fn read_new_fit_defaults(save_dir: &Path) -> Result<Self, Issue> {
        let settings = Self::read(save_dir)?;
        let (hash, fitting) = read_primitive_settings(save_dir, FITTING, false)?;
        if hash != settings.files[FITTING] {
            return Err(Issue::new(
                "profile_busy",
                "profile.settings",
                "The fitting preferences changed during the read. Retry.",
                true,
            ));
        }
        let key = "useCharacterImplantsByDefault";
        match fitting.get(key) {
            None | Some(Value::Bool(true)) => Ok(settings),
            _ => Err(unsupported(
                FITTING,
                "New Caracal creation requires character implants by default.",
            )),
        }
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
            Some(Value::Bool(true))
                if matches!(
                    capture,
                    Some(CaptureSettings::Fit | CaptureSettings::CrystalImplants)
                ) =>
            {
                true
            }
            Some(Value::Bool(true)) => {
                return Err(unsupported(
                    FITTING,
                    "The profile has Factor Reload enabled. This action supports Factor Reload off.",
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
        let strict_skill_levels = if matches!(capture, Some(CaptureSettings::Fit))
            && eos.get(STRICT_SKILL_LEVELS) == Some(&Value::Bool(false))
        {
            false
        } else {
            require(eos, EOS, STRICT_SKILL_LEVELS, Value::Bool(true))?;
            true
        };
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
            strict_skill_levels,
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

/// Stock Network settings share a memoized string for identical address and port values.
pub(super) fn read_network_settings(
    save_dir: &Path,
) -> Result<(Option<String>, BTreeMap<String, Value>), Issue> {
    read_settings_with_string_refs(save_dir, NETWORK)
}

/// The Network and ESI pages both save repeated empty strings by memo reference.
pub(super) fn read_settings_with_string_refs(
    save_dir: &Path,
    name: &str,
) -> Result<(Option<String>, BTreeMap<String, Value>), Issue> {
    let bytes = read_settings_bytes(save_dir, name, true, MAX_FILE_BYTES)?;
    let map = match &bytes {
        Some(bytes) => decode_settings(bytes, true, Encoding::MemoizedStrings)
            .map_err(|why| unsupported(name, why))?,
        None => BTreeMap::new(),
    };
    Ok((settings_hash(bytes.as_deref()), map))
}

pub(super) fn read_graph_settings(
    save_dir: &Path,
) -> Result<(Option<String>, BTreeMap<String, Value>), Issue> {
    let bytes = read_settings_bytes(save_dir, GRAPH, true, MAX_FILE_BYTES)?;
    let map = match &bytes {
        Some(bytes) => {
            decode_settings(bytes, true, Encoding::Graph).map_err(|why| unsupported(GRAPH, why))?
        }
        None => BTreeMap::new(),
    };
    Ok((settings_hash(bytes.as_deref()), map))
}

pub(super) fn read_recent_market_settings(
    save_dir: &Path,
) -> Result<(Option<String>, Option<Vec<i64>>), Issue> {
    let (hash, mut settings) = read_id_list_settings(save_dir, RECENT_MARKET, RECENT_MARKET)?;
    let ids = match settings.remove(RECENT_MARKET) {
        Some(Value::IntegerList(ids)) => Some(ids),
        None => None,
        _ => {
            return Err(unsupported(
                RECENT_MARKET,
                "recent items must be an integer list",
            ));
        }
    };
    Ok((hash, ids))
}

pub(super) fn read_id_list_settings(
    save_dir: &Path,
    name: &str,
    list_key: &str,
) -> Result<(Option<String>, BTreeMap<String, Value>), Issue> {
    let bytes = read_settings_bytes(save_dir, name, true, MAX_ID_LIST_FILE_BYTES)?;
    let settings = match &bytes {
        Some(bytes) => {
            decode_settings(bytes, true, Encoding::IntegerList(list_key)).map_err(|why| {
                if why == SETTING_IDS_LIMIT {
                    Issue::new("resource_limit", format!("settings/{name}"), why, false)
                } else {
                    unsupported(name, why)
                }
            })?
        }
        None => BTreeMap::new(),
    };
    Ok((settings_hash(bytes.as_deref()), settings))
}

/// Revalidate a settings file already decoded for the operation.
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
    let Some(file) = open_setting(save_dir, name, require_containment)? else {
        return Ok(None);
    };
    let mut bytes = Vec::new();
    file.take(max_bytes + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| io_issue(name, e))?;
    if bytes.len() as u64 > max_bytes {
        return Err(unsupported(name, "settings file exceeds the size limit"));
    }
    Ok(Some(bytes))
}

#[cfg(windows)]
fn open_setting(
    save_dir: &Path,
    name: &str,
    require_containment: bool,
) -> Result<Option<File>, Issue> {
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
            Ok(Some(file))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io_issue(name, e)),
    }
}

#[cfg(windows)]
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
pub(super) fn opened_path(file: &File, _path: &Path) -> io::Result<std::path::PathBuf> {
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

#[cfg(unix)]
fn open_setting(save_dir: &Path, name: &str, _: bool) -> Result<Option<File>, Issue> {
    use crate::unix_files::child;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

    // Pin both directories. Resolving the full pathname a second time
    // could follow a concurrently replaced settings link.
    let root = File::options()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(save_dir)
        .map_err(|e| io_issue(name, e))?;
    let result = child(&root, "settings".as_ref(), libc::O_DIRECTORY)
        .and_then(|dir| child(&dir, name.as_ref(), libc::O_RDONLY));
    match result {
        Ok(file) => {
            let metadata = file.metadata().map_err(|e| io_issue(name, e))?;
            if !metadata.is_file() || metadata.nlink() != 1 {
                return Err(unsupported(
                    name,
                    "use a regular, single-link settings file",
                ));
            }
            Ok(Some(file))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) if matches!(e.raw_os_error(), Some(libc::ELOOP | libc::ENOTDIR)) => {
            Err(unsupported(
                name,
                "use a real settings directory and a regular single-link file",
            ))
        }
        Err(e) => Err(io_issue(name, e)),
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

fn decode(bytes: &[u8], allow_single_pair: bool) -> Result<BTreeMap<String, Value>, &'static str> {
    decode_settings(bytes, allow_single_pair, Encoding::Primitive)
}

// Accept a flat string-keyed dictionary with primitive values and the selected
// setting type's bounded exceptions.
#[derive(Clone, Copy)]
enum Encoding<'a> {
    Primitive,
    MemoizedStrings,
    IntegerList(&'a str),
    Graph,
}

fn decode_settings(
    bytes: &[u8],
    allow_single_pair: bool,
    encoding: Encoding<'_>,
) -> Result<BTreeMap<String, Value>, &'static str> {
    // Python emits an unframed protocol-5 encoding for an empty dictionary.
    if allow_single_pair && (bytes == b"\x80\x05}\x94." || bytes == b"\x80\x05}.") {
        return Ok(BTreeMap::new());
    }
    let mut p = Parser {
        bytes,
        pos: 0,
        string_memo: matches!(encoding, Encoding::MemoizedStrings).then(|| StringMemo {
            entries: Vec::new(),
            remaining_bytes: MAX_FILE_BYTES as usize,
        }),
    };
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
    p.memo(None);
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
            let value = p.setting_value(&key, encoding)?;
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
        let value = p.setting_value(&key, encoding)?;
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
    string_memo: Option<StringMemo<'a>>,
}

struct StringMemo<'a> {
    // Every MEMOIZE occupies an index, but only literal strings can be read back.
    entries: Vec<Option<&'a str>>,
    remaining_bytes: usize,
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
    fn memo(&mut self, string: Option<&'a str>) {
        if self.bytes.get(self.pos) == Some(&0x94) {
            self.pos += 1;
            if let Some(memo) = &mut self.string_memo
                && memo.entries.len() < MAX_SHORT_MEMO_ENTRIES
            {
                memo.entries.push(string);
            }
        }
    }
    fn setting_value(&mut self, key: &str, encoding: Encoding<'_>) -> Result<Value, &'static str> {
        match encoding {
            Encoding::IntegerList(list_key) if key == list_key => {
                return self.integer_list().map(Value::IntegerList);
            }
            Encoding::Graph if key == "mobileDroneMode" => {
                return self.graph_drone_mode();
            }
            _ => {}
        }
        if self.string_memo.is_some() && self.peek()? == b'h' {
            self.pos += 1;
            let index = usize::from(self.byte()?);
            let value = self
                .string_memo
                .as_ref()
                .and_then(|memo| memo.entries.get(index).copied().flatten())
                .ok_or("invalid settings string reference")?;
            return self.decoded_string(value);
        }
        self.value()
    }

    fn graph_drone_mode(&mut self) -> Result<Value, &'static str> {
        // Stock protocol 5 saves this IntEnum by value. Match the complete
        // encoding as bytes; no global lookup or object construction occurs.
        const PREFIX: &[u8] = b"\x8c\x0dservice.const\x94\x8c\x11GraphDpsDroneMode\x94\x93\x94K";
        if !self.bytes[self.pos..].starts_with(PREFIX) {
            return self.value();
        }
        self.pos += PREFIX.len();
        let mode = self.byte()?;
        if !(1..=3).contains(&mode) || self.take(4)? != b"\x85\x94R\x94" {
            return Err("unsupported graph drone mode encoding");
        }
        Ok(Value::Int(i64::from(mode)))
    }

    fn integer_list(&mut self) -> Result<Vec<i64>, &'static str> {
        if self.byte()? != b']' {
            return Err("setting must be an integer list");
        }
        self.memo(None);
        let mut ids = Vec::new();
        if self.peek()? == b'(' {
            self.pos += 1;
            while self.peek()? != b'e' {
                if ids.len() == MAX_SETTING_IDS {
                    return Err(SETTING_IDS_LIMIT);
                }
                ids.push(self.integer()?);
            }
            self.pos += 1;
        } else if matches!(self.peek()?, b'K' | b'M' | b'J' | 0x8a) {
            ids.push(self.integer()?);
            if self.byte()? != b'a' {
                return Err("invalid settings ID list append");
            }
        }
        Ok(ids)
    }

    fn integer(&mut self) -> Result<i64, &'static str> {
        if self.peek()? != 0x8a {
            return match self.value()? {
                Value::Int(id) => Ok(id),
                _ => Err("settings ID is not an integer"),
            };
        }
        self.pos += 1;
        let size = self.byte()? as usize;
        if size > 8 {
            return Err("settings ID exceeds the signed integer range");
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
                return self.literal_string(len);
            }
            b'X' => {
                let len = u32::from_le_bytes(self.take(4)?.try_into().unwrap()) as usize;
                return self.literal_string(len);
            }
            _ => return Err("unsupported pickle opcode"),
        };
        self.memo(None);
        Ok(value)
    }

    fn literal_string(&mut self, length: usize) -> Result<Value, &'static str> {
        let value = std::str::from_utf8(self.take(length)?).map_err(|_| "invalid UTF-8")?;
        self.memo(Some(value));
        self.decoded_string(value)
    }

    fn decoded_string(&mut self, value: &str) -> Result<Value, &'static str> {
        if let Some(memo) = &mut self.string_memo {
            memo.remaining_bytes = memo
                .remaining_bytes
                .checked_sub(value.len())
                .ok_or("decoded settings strings exceed the size limit")?;
        }
        Ok(Value::String(value.to_owned()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn profile() -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("rufa-settings-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&path).unwrap();
        fs::create_dir(path.join("settings")).unwrap();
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

    #[test]
    fn graph_settings_accept_stock_drone_modes_only_at_their_own_key() {
        let body = b"}\x94(\x8c\x0fmobileDroneMode\x94\
                     \x8c\x0dservice.const\x94\x8c\x11GraphDpsDroneMode\x94\x93\x94\
                     K\x01\x85\x94R\x94\
                     \x8c\x0dignoreResists\x94\x89\x8c\x0eapplyProjected\x94\x88u.";
        let mut fixture = pickle(body);
        for mode in 1..=3 {
            fixture[71] = mode;
            let graph = decode_settings(&fixture, true, Encoding::Graph).unwrap();
            assert_eq!(graph["mobileDroneMode"], Value::Int(i64::from(mode)));
            assert_eq!(graph["ignoreResists"], Value::Bool(false));
            assert_eq!(graph["applyProjected"], Value::Bool(true));
            assert!(decode(&fixture, true).is_err());
        }
        fixture[71] = 4;
        assert_eq!(
            decode_settings(&fixture, true, Encoding::Graph).unwrap_err(),
            "unsupported graph drone mode encoding"
        );
        fixture[71] = 1;
        fixture[15 + 1] = b'M';
        assert!(decode_settings(&fixture, true, Encoding::Graph).is_err());

        let mut duplicate = body[..body.len() - 2].to_vec();
        duplicate.extend_from_slice(b"\x8c\x0eapplyProjected\x94\x89u.");
        assert_eq!(
            decode_settings(&pickle(&duplicate), true, Encoding::Graph).unwrap_err(),
            "duplicate settings key"
        );
        let mut changed_global = pickle(body);
        changed_global[34] = b'S';
        assert!(decode_settings(&changed_global, true, Encoding::Graph).is_err());
        let mut trailing = pickle(body);
        trailing.push(b'.');
        assert_eq!(
            decode_settings(&trailing, true, Encoding::Graph).unwrap_err(),
            "invalid pickle frame length"
        );
    }

    #[test]
    fn reads_stock_disabled_network_settings_and_retains_the_original_hash() {
        // Body written by Pyfa NetworkSettings.save(), with address and port sharing "".
        let fixture = pickle(
            b"}\x94(\x8c\x04mode\x94K\x01\x8c\x04type\x94\x8c\x05https\x94\
              \x8c\x07address\x94\x8c\x00\x94\x8c\x04port\x94h\x05\x8c\x06access\x94K\x00\
              \x8c\x05login\x94N\x8c\x08password\x94Nu.",
        );
        let dir = fs::canonicalize(profile()).unwrap();
        let network = dir.join("settings").join(NETWORK);
        fs::write(&network, &fixture).unwrap();
        let (hash, values) = read_network_settings(&dir).unwrap();
        assert_eq!(
            values,
            BTreeMap::from([
                ("mode".to_owned(), Value::Int(1)),
                ("type".to_owned(), Value::String("https".to_owned())),
                ("address".to_owned(), Value::String(String::new())),
                ("port".to_owned(), Value::String(String::new())),
                ("access".to_owned(), Value::Int(0)),
                ("login".to_owned(), Value::None),
                ("password".to_owned(), Value::None),
            ])
        );
        assert_eq!(hash, settings_hash(Some(&fixture)));
        assert_eq!(hash, primitive_settings_hash(&dir, NETWORK).unwrap());
        assert_eq!(fs::read(&network).unwrap(), fixture);
        fs::write(dir.join("settings").join(FITTING), &fixture).unwrap();
        assert_eq!(
            read_primitive_settings(&dir, FITTING, true)
                .unwrap_err()
                .detail,
            "unsupported pickle opcode"
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn network_string_references_require_a_prior_literal_string() {
        for (body, error) in [
            (
                &b"}\x94(\x8c\x04port\x94h\x00u."[..],
                "invalid settings string reference",
            ),
            (
                &b"}\x94(\x8c\x04port\x94h\xf0u."[..],
                "invalid settings string reference",
            ),
            (
                &b"}\x94(\x8c\x04mode\x94K\x01\x94\x8c\x04port\x94h\x02u."[..],
                "invalid settings string reference",
            ),
            (
                &b"}\x94(\x8c\x04mode\x94K\x01h\x01K\x02u."[..],
                "unsupported pickle opcode",
            ),
            (
                &b"}\x94(\x8c\x04port\x94j\x00\x00\x00\x00u."[..],
                "unsupported pickle opcode",
            ),
            (&b"}\x94(\x8c\x04port\x94h"[..], "truncated pickle"),
            (
                &b"}\x94(\x8c\x04port\x94cos\nsystem\nNu."[..],
                "unsupported pickle opcode",
            ),
        ] {
            assert_eq!(
                decode_settings(&pickle(body), true, Encoding::MemoizedStrings).unwrap_err(),
                error
            );
        }
    }

    #[test]
    fn network_string_references_count_against_the_decoded_size_limit() {
        let length = (MAX_FILE_BYTES as usize - 2) / 2;
        let mut body = b"}\x94(\x8c\x01a\x94X".to_vec();
        body.extend_from_slice(&(length as u32).to_le_bytes());
        body.resize(body.len() + length, b'x');
        body.extend_from_slice(b"\x94\x8c\x01b\x94h\x02");
        let mut boundary = body.clone();
        boundary.extend_from_slice(b"u.");
        let decoded = decode_settings(&pickle(&boundary), true, Encoding::MemoizedStrings).unwrap();
        assert_eq!(decoded["a"], decoded["b"]);
        body.extend_from_slice(b"\x8c\x01c\x94Nu.");
        let oversized = pickle(&body);
        assert!(oversized.len() < MAX_FILE_BYTES as usize);
        assert_eq!(
            decode_settings(&oversized, true, Encoding::MemoizedStrings).unwrap_err(),
            "decoded settings strings exceed the size limit"
        );
    }
    #[cfg(unix)]
    #[test]
    fn rejects_redirected_settings_directory_and_file_even_for_fit_capture() {
        use std::os::unix::fs::symlink;

        let root = profile();
        let other = profile();
        let file = other.join("settings").join(FITTING);
        fs::write(&file, pickle(b"}\x94.")).unwrap();
        let settings = root.join("settings");
        let target = settings.join(FITTING);
        symlink(&file, &target).unwrap();
        assert_eq!(
            ProfileSettings::read(&root).unwrap_err().code,
            "unsupported_profile_settings"
        );
        fs::remove_file(&target).unwrap();
        fs::hard_link(&file, &target).unwrap();
        assert!(read_primitive_settings(&root, FITTING, true).is_err());
        fs::remove_file(&target).unwrap();
        fs::remove_dir(&settings).unwrap();
        symlink(other.join("settings"), &settings).unwrap();
        assert!(ProfileSettings::read(&root).is_err());
        assert!(read_network_settings(&root).is_err());
        fs::remove_dir_all(root).unwrap();
        fs::remove_dir_all(other).unwrap();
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
