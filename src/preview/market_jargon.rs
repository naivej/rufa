//! Read Pyfa's documented user_jargon.yaml block lists as data, without YAML constructors.

use std::{
    collections::HashMap,
    fs::{self, File},
    io::{self, Read},
    path::Path,
    sync::{Arc, Mutex},
};
use tokio_util::sync::CancellationToken;

use same_file::Handle;
use schemars::JsonSchema;
use serde::Serialize;
use sha2::{Digest, Sha256};

use super::{Issue, market_search::check_cancelled, profiles::Attachment};

const MAX_BYTES: u64 = 65_536;
const MAX_TERMS: usize = 512;
const MAX_ALTERNATIVES: usize = 32;

#[derive(Serialize, JsonSchema)]
pub struct JargonSource {
    pub profile: u64,
    /// SHA-256 of the exact user_jargon.yaml bytes, or null when the file is absent.
    pub file_sha256: Option<Arc<str>>,
}

pub(super) struct Dictionary {
    pub digest: Arc<str>,
    pub terms: HashMap<String, Vec<String>>,
}

#[derive(Default)]
pub(super) struct Cache(Mutex<Option<Arc<Dictionary>>>);

impl Cache {
    pub(super) fn load(
        &self,
        attachment: &Attachment,
        cancellation: &CancellationToken,
    ) -> Result<Option<Arc<Dictionary>>, Issue> {
        check_cancelled(cancellation)?;
        let first = read(attachment.directory_checked()?)?;
        check_cancelled(cancellation)?;
        let second = read(attachment.directory_checked()?)?;
        check_cancelled(cancellation)?;
        attachment.directory_checked()?;
        if first != second {
            return Err(Issue::new(
                "profile_settings_changed",
                "profile",
                "user_jargon.yaml changed during the read. Retry the search.",
                true,
            ));
        }
        let Some((_, bytes)) = first else {
            return Ok(None);
        };
        let digest: Arc<str> = format!("{:x}", Sha256::digest(&bytes)).into();
        let mut cache = self.0.lock().expect("Market dictionary lock");
        check_cancelled(cancellation)?;
        if let Some(dictionary) = cache.as_ref().filter(|entry| entry.digest == digest) {
            return Ok(Some(Arc::clone(dictionary)));
        }
        let dictionary = Arc::new(Dictionary {
            digest,
            terms: parse(&bytes)?,
        });
        *cache = Some(Arc::clone(&dictionary));
        Ok(Some(dictionary))
    }
}

pub(super) fn unsupported(detail: &str) -> Issue {
    Issue::new("unsupported_market_jargon", "profile", detail, false)
}

fn read(directory: &Path) -> Result<Option<(Handle, Vec<u8>)>, Issue> {
    let path = directory.join("user_jargon.yaml");
    let failure = |e: io::Error| {
        Issue::new(
            "profile_settings_read_failed",
            "profile",
            format!("Cannot read user_jargon.yaml. {e}"),
            true,
        )
    };
    let metadata = match fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(failure(e)),
    };
    if !metadata.is_file() {
        return Err(unsupported(
            "Use a regular user_jargon.yaml file inside the profile.",
        ));
    }
    // A path can be replaced between the metadata check and the open.
    let mut options = File::options();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
        if metadata.nlink() != 1 {
            return Err(unsupported(
                "Use a single-link user_jargon.yaml inside the profile.",
            ));
        }
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(&path).map_err(failure)?;
    if !file.metadata().map_err(failure)?.is_file() {
        return Err(unsupported(
            "user_jargon.yaml must be a regular profile file.",
        ));
    }
    #[cfg(windows)]
    if !super::profile_settings::opened_path(&file, &path)
        .map_err(failure)?
        .starts_with(directory)
    {
        return Err(unsupported("user_jargon.yaml leaves the attached profile."));
    }
    let handle = Handle::from_file(file).map_err(failure)?;
    let mut bytes = Vec::new();
    handle
        .as_file()
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(failure)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(unsupported("Use at most 65536 bytes in user_jargon.yaml."));
    }
    Ok(Some((handle, bytes)))
}

// Only accept unambiguous strings. A plain YAML boolean, null or number has
// different semantics in SafeLoader. Quotes allow those spellings as strings.
fn scalar(value: &str) -> Option<&str> {
    let value = value.trim();
    if let Some(quote @ ('\'' | '"')) = value.chars().next() {
        let (text, tail) = value[1..].split_once(quote)?;
        if !tail.is_empty() && !(tail.starts_with(' ') && tail.trim_start().starts_with('#')) {
            return None;
        }
        return (!text.is_empty()
            && !text.contains(quote)
            && !(quote == '"' && text.contains('\\')))
        .then_some(text);
    }
    let value = value.split_once(" #").map_or(value, |(s, _)| s.trim_end());
    let first = value.as_bytes().first()?;
    if !first.is_ascii_alphabetic()
        || value.contains([':', '#'])
        || matches!(
            value.to_ascii_lowercase().as_str(),
            "yes" | "no" | "on" | "off" | "true" | "false" | "null"
        )
    {
        return None;
    }
    Some(value)
}

fn parse(bytes: &[u8]) -> Result<HashMap<String, Vec<String>>, Issue> {
    let syntax = || {
        unsupported(
            "Use plain or quoted ASCII abbreviations and indented '- replacement' lines in user_jargon.yaml.",
        )
    };
    let text = std::str::from_utf8(bytes).map_err(|_| syntax())?;
    let mut entries = Vec::<(String, Vec<String>)>::new();
    let mut exact = HashMap::new();
    let mut current = None;
    let mut indent = None;
    for line in text.split(['\r', '\n']) {
        if !line.bytes().all(|c| c.is_ascii_graphic() || c == b' ') {
            return Err(syntax());
        }
        let body = line.trim_start_matches(' ');
        if body.starts_with('#') || body.is_empty() {
            continue;
        }
        let width = line.len() - body.len();
        if width == 0 {
            let value = body.split_once(" #").map_or(body, |(s, _)| s).trim_end();
            let key = scalar(value.strip_suffix(':').ok_or_else(syntax)?).ok_or_else(syntax)?;
            if key.len() > 64
                || !key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
                || entries.len() >= MAX_TERMS
            {
                return Err(syntax());
            }
            let index = *exact.entry(key).or_insert_with(|| {
                entries.push((key.to_owned(), Vec::new()));
                entries.len() - 1
            });
            entries[index].1.clear();
            current = Some(index);
            indent = None;
        } else {
            let terms = &mut entries[current.ok_or_else(syntax)?].1;
            if *indent.get_or_insert(width) != width || terms.len() >= MAX_ALTERNATIVES {
                return Err(syntax());
            }
            let term = scalar(body.strip_prefix("- ").ok_or_else(syntax)?).ok_or_else(syntax)?;
            if term.len() > 256 {
                return Err(syntax());
            }
            terms.push(term.to_owned());
        }
    }
    // Pyfa updates the exact bundled keys first, then folds names in insertion
    // order. A differently cased new key comes after the original bundled key.
    entries.sort_by_key(|(key, _)| !super::market_search::is_bundled_key(key));
    let mut result = HashMap::new();
    for (key, terms) in entries {
        if terms.is_empty() {
            return Err(syntax());
        }
        result.insert(key.to_ascii_lowercase(), terms);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoted_hashes_are_part_of_jargon_and_comments_end_at_cr_or_lf() {
        let dictionary =
            parse(b"# pilot\rqz: # alternative\r\n  - 'Cargo #1' # Label\n  - Cargo Bay # Label\n")
                .unwrap();
        assert_eq!(dictionary["qz"], ["Cargo #1", "Cargo Bay"]);
    }

    #[test]
    fn updating_an_exact_key_keeps_its_original_position_before_case_folding() {
        let dictionary = parse(b"SML:\n  - medium\nsml:\n  - large\naaa:\n  - oneA\nAAA:\n  - twoB\naaa:\n  - threeC\n").unwrap();
        assert_eq!(dictionary["sml"], ["medium"]);
        assert_eq!(dictionary["aaa"], ["twoB"]);
    }

    #[test]
    fn comments_cannot_hide_invalid_bytes_or_other_yaml_line_breaks() {
        assert!(parse(b"# note\0").is_err());
        assert!(parse("# note\u{2028}alias:\n  - ammunition".as_bytes()).is_err());
    }

    #[test]
    fn no_implicit_yaml_scalars_aliases_or_nested_containers() {
        for value in [
            "null",
            "On",
            "false",
            "12",
            "&other x",
            "*other",
            "key: value",
            "[one, two]",
        ] {
            assert!(parse(format!("x:\n  - {value}").as_bytes()).is_err());
        }
        assert_eq!(parse(b"x:\n  - 'On'").unwrap()["x"], ["On"]);
    }
}
