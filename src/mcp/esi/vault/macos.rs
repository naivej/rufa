use super::{Account, Issue, NAMESPACE, Zeroizing, unavailable};
use security_framework::os::macos::keychain::SecKeychain;
use std::sync::Mutex;

pub(super) type Identity = SecKeychain;

const ERR_SEC_ITEM_NOT_FOUND: i32 = -25300;

fn without_prompt<T>(
    account: &Account,
    operation: impl FnOnce(&SecKeychain) -> Result<T, Issue>,
) -> Result<T, Issue> {
    // The interaction setting is process-wide. Hold it through the operation
    // and restore it only if this call changed it. No GUI is required at EOF.
    static ACCESS: Mutex<()> = Mutex::new(());
    let _access = ACCESS.lock().map_err(|_| unavailable())?;
    let _interaction = SecKeychain::user_interaction_allowed()
        .map_err(|_| unavailable())?
        .then(SecKeychain::disable_user_interaction)
        .transpose()
        .map_err(|_| unavailable())?;
    #[cfg(not(test))]
    let result = SecKeychain::default();
    #[cfg(test)]
    let result = SecKeychain::open(std::env::var_os("RUFA_TEST_KEYCHAIN").ok_or_else(unavailable)?);
    operation(account.bind(result.map_err(|_| unavailable())?)?)
}

pub(super) fn read(account: &Account) -> Result<Option<Zeroizing<Vec<u8>>>, Issue> {
    without_prompt(account, |keychain| {
        match keychain.find_generic_password(NAMESPACE.1, &account.name) {
            Ok((password, _)) => Ok(Some(Zeroizing::new(password.to_vec()))),
            Err(error) if error.code() == ERR_SEC_ITEM_NOT_FOUND => Ok(None),
            Err(_) => Err(unavailable()),
        }
    })
}

pub(super) fn write(account: &Account, plaintext: &[u8]) -> Result<(), Issue> {
    without_prompt(account, |keychain| {
        keychain
            .add_generic_password(NAMESPACE.1, &account.name, plaintext)
            .map_err(|_| unavailable())
    })
}

#[test]
#[ignore = "requires two disposable Keychains"]
fn changing_keychains_cannot_redirect_reads_rotation_or_forget() {
    let account = Account::new(&uuid::Uuid::new_v4().to_string());
    write(&account, b"original").unwrap();
    // Simulate a vault bound before a change in the default keychain.
    // Both paths are temporary. Do not change the user's actual default.
    let switched = Account::new(&account.name);
    let alternate = std::env::var_os("RUFA_TEST_ALTERNATE_KEYCHAIN").unwrap();
    switched
        .bind(SecKeychain::open(alternate).unwrap())
        .unwrap();
    assert!(read(&switched).is_err());
    assert!(write(&switched, b"wrong").is_err());
    assert!(clear(&switched, None).is_err());
    assert_eq!(read(&account).unwrap().unwrap().as_slice(), b"original");
    assert!(clear(&account, None).unwrap());
}

pub(super) fn clear(account: &Account, expected: Option<&[u8]>) -> Result<bool, Issue> {
    without_prompt(account, |keychain| {
        match keychain.find_generic_password(NAMESPACE.1, &account.name) {
            Ok((password, item)) => {
                if expected.is_some_and(|expected| password.as_ref() != expected) {
                    return Ok(false);
                }
                item.delete();
                // The framework's delete wrapper has no result. Confirm removal
                // on this exact keychain before consuming the refresh token.
                match keychain.find_generic_password(NAMESPACE.1, &account.name) {
                    Err(error) if error.code() == ERR_SEC_ITEM_NOT_FOUND => Ok(true),
                    _ => Err(unavailable()),
                }
            }
            Err(error) if error.code() == ERR_SEC_ITEM_NOT_FOUND => Ok(false),
            Err(_) => Err(unavailable()),
        }
    })
}
