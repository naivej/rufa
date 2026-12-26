//! Current-user protection for a single explicitly selected read-only EVE account.
use rufa::preview::Issue;
use serde::{Deserialize, Deserializer, Serialize};
use sha2::{Digest, Sha256};
use std::path::Path;
use zeroize::Zeroizing;

#[cfg(unix)]
#[path = "vault/unix.rs"]
mod platform;
#[cfg(windows)]
#[path = "vault/windows.rs"]
mod platform;

use super::{issue, provider::SCOPES};

const MAX_TOKEN: usize = 16_384;
const MAX_FILE: usize = 128 * 1024;
// A development opt-in never authorizes the release to open the same slot.
#[cfg(feature = "esi-development-vault")]
const NAMESPACE: (&str, &str) = ("DevelopmentEsi", "Rufa development ESI vault v1");
#[cfg(not(feature = "esi-development-vault"))]
const NAMESPACE: (&str, &str) = ("Esi", "Rufa ESI vault v1");

pub(super) struct Vault {
    store: platform::Store,
    #[cfg(unix)]
    binding: [u8; 32],
}

#[derive(Default)]
pub(super) struct Slot {
    #[cfg(unix)]
    selected: platform::Selection,
    #[cfg(test)]
    pub directory: Option<std::path::PathBuf>,
}

impl Slot {
    pub(super) fn open(&self, client: &str, redirect: &str, slot: &str) -> Result<Vault, Issue> {
        #[cfg(test)]
        let directory = self
            .directory
            .clone()
            .map(Ok)
            .unwrap_or_else(platform::directory)?;
        #[cfg(not(test))]
        let directory = platform::directory()?;
        let vault = Vault::open_directory(&directory, client, redirect, slot)?;
        #[cfg(unix)]
        let vault = {
            let mut vault = vault;
            vault.store.use_selection(&self.selected);
            vault
        };
        Ok(vault)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RememberedGrant {
    version: u8,
    #[cfg(unix)]
    binding: [u8; 32],
    pub character_id: u64,
    #[serde(deserialize_with = "secret")]
    pub refresh_token: Zeroizing<String>,
}

fn secret<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Zeroizing<String>, D::Error> {
    String::deserialize(deserializer).map(Zeroizing::new)
}

#[derive(Serialize)]
struct StoredGrant<'a> {
    version: u8,
    #[cfg(unix)]
    binding: [u8; 32],
    character_id: u64,
    refresh_token: &'a str,
}

impl Vault {
    pub(super) fn open_directory(
        directory: &Path,
        client: &str,
        redirect: &str,
        slot: &str,
    ) -> Result<Self, Issue> {
        let mut digest = Sha256::new();
        for part in [NAMESPACE.1, client, redirect, slot]
            .into_iter()
            .chain(SCOPES)
        {
            digest.update(part.as_bytes());
            digest.update([0]);
        }
        // Native store tests always use unique synthetic account names,
        // including across restarts in a child process.
        #[cfg(all(test, unix))]
        digest.update(directory.as_os_str().as_encoded_bytes());
        let binding: [u8; 32] = digest.finalize().into();
        let slot = binding
            .iter()
            .map(|part| format!("{part:02x}"))
            .collect::<String>();
        Ok(Self {
            store: platform::Store::open(directory, &slot, binding)?,
            #[cfg(unix)]
            binding,
        })
    }

    pub(super) fn exists(&self) -> Result<bool, Issue> {
        self.store.exists()
    }

    pub(super) fn load(&self) -> Result<Option<RememberedGrant>, Issue> {
        let Some(plaintext) = self.store.read()? else {
            return Ok(None);
        };
        if plaintext.len() > MAX_FILE {
            return Err(unavailable());
        }
        let record: RememberedGrant =
            serde_json::from_slice(&plaintext).map_err(|_| unavailable())?;
        if record.version != 1 || !valid(record.character_id, record.refresh_token.as_str()) {
            return Err(unavailable());
        }
        #[cfg(unix)]
        if record.binding != self.binding {
            return Err(unavailable());
        }
        Ok(Some(record))
    }

    fn encode(&self, character_id: u64, refresh_token: &str) -> Result<Zeroizing<Vec<u8>>, Issue> {
        if !valid(character_id, refresh_token) {
            return Err(unavailable());
        }
        Ok(Zeroizing::new(
            serde_json::to_vec(&StoredGrant {
                version: 1,
                #[cfg(unix)]
                binding: self.binding,
                character_id,
                refresh_token,
            })
            .map_err(|_| unavailable())?,
        ))
    }

    pub(super) fn write(&self, character_id: u64, refresh_token: &str) -> Result<(), Issue> {
        self.store.write(&self.encode(character_id, refresh_token)?)
    }

    pub(super) fn remove_if_matches(
        &self,
        character_id: u64,
        refresh_token: &str,
    ) -> Result<bool, Issue> {
        // Compare the entire versioned record, including its account binding,
        // on the same native item that will be deleted.
        self.store
            .clear(Some(&self.encode(character_id, refresh_token)?))
    }

    pub(super) fn clear(&self) -> Result<bool, Issue> {
        self.store.clear(None)
    }
}

fn valid(character_id: u64, refresh_token: &str) -> bool {
    character_id > 0 && !refresh_token.is_empty() && refresh_token.len() <= MAX_TOKEN
}

fn unavailable() -> Issue {
    #[cfg(windows)]
    let detail = "Rufa could not access this Windows user's remembered connection. Close other Rufa processes using this registration and slot. Check access to your Windows local app data. For session-only access, restart with --esi-session-only and remove --esi-remember and --esi-check-on-start.";
    #[cfg(target_os = "linux")]
    let detail = "Close other Rufa processes using this slot. Restore and unlock the original default Secret Service collection on the user session bus. For session-only access, restart with --esi-session-only and remove --esi-remember and --esi-check-on-start.";
    #[cfg(target_os = "macos")]
    let detail = "Close other Rufa processes using this slot. Restore and unlock the original default Keychain. For session-only access, restart with --esi-session-only and remove --esi-remember and --esi-check-on-start.";
    issue("esi_vault_unavailable", "connection", detail, false)
}
