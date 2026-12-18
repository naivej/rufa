use super::{Account, Issue, NAMESPACE, Zeroizing, unavailable};
use dbus_secret_service::{Collection, EncryptionType, Item, SecretService};
use std::{
    collections::HashMap,
    os::unix::fs::FileTypeExt,
    path::PathBuf,
    sync::{Mutex, mpsc},
    time::Duration,
};

pub(super) type Identity = dbus_secret_service::Path<'static>;

fn service() -> Result<SecretService, Issue> {
    // Without a bus address the client can fall back to unbounded desktop
    // autolaunch. A headless session should simply report an unavailable store.
    let local_bus = match std::env::var_os("DBUS_SESSION_BUS_ADDRESS") {
        Some(address) if !address.is_empty() => address
            .to_str()
            .is_some_and(|s| s.split(';').all(|address| address.starts_with("unix:"))),
        _ => std::env::var_os("XDG_RUNTIME_DIR")
            .and_then(|root| PathBuf::from(root).join("bus").symlink_metadata().ok())
            .is_some_and(|m| m.file_type().is_socket() && crate::unix_files::owner(&m)),
    };
    if !local_bus {
        return Err(unavailable());
    }
    // The client supports separate constructors for a connection timeout
    // and disabled prompts. Creation and deletion can request a prompt even
    // on an unlocked collection. Disable prompts and bound the handshake
    // independently. Only the connection is set up on the helper thread.
    // A wedged bus can retain at most one helper, with no grant or slot lease.
    static CONNECTING: Mutex<()> = Mutex::new(());
    let (send, receive) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("rufa-secret-service".into())
        .spawn(move || {
            let Ok(connecting) = CONNECTING.try_lock() else {
                return;
            };
            let result = SecretService::connect_with_max_prompt_timeout(EncryptionType::Dh, 0);
            drop(connecting);
            let _ = send.send(result);
        })
        .map_err(|_| unavailable())?;
    receive
        .recv_timeout(Duration::from_secs(2))
        .map_err(|_| unavailable())?
        .map_err(|_| unavailable())
}

fn collection<'a>(service: &'a SecretService, account: &Account) -> Result<Collection<'a>, Issue> {
    // A locked collection cannot be treated as a missing grant. Leave
    // unlocking to the desktop, including during an opt-in startup check.
    let selected = service
        .get_default_collection()
        .map_err(|_| unavailable())?;
    account.bind(selected.path.clone())?;
    if selected.is_locked().map_err(|_| unavailable())? {
        return Err(unavailable());
    }
    Ok(selected)
}

fn attributes(account: &str) -> HashMap<&str, &str> {
    HashMap::from([("application", NAMESPACE.1), ("account", account)])
}

fn item<'a>(collection: &'a Collection<'_>, account: &str) -> Result<Option<Item<'a>>, Issue> {
    let mut found = collection
        .search_items(attributes(account))
        .map_err(|_| unavailable())?;
    if found.len() > 1 {
        return Err(unavailable());
    }
    let selected = found.pop();
    if let Some(item) = &selected
        && item.is_locked().map_err(|_| unavailable())?
    {
        return Err(unavailable());
    }
    Ok(selected)
}

pub(super) fn read(account: &Account) -> Result<Option<Zeroizing<Vec<u8>>>, Issue> {
    let service = service()?;
    let selected = collection(&service, account)?;
    item(&selected, &account.name)?
        .map(|item| {
            item.get_secret()
                .map(Zeroizing::new)
                .map_err(|_| unavailable())
        })
        .transpose()
}

pub(super) fn write(account: &Account, plaintext: &[u8]) -> Result<(), Issue> {
    let service = service()?;
    let selected = collection(&service, account)?;
    if item(&selected, &account.name)?.is_some() {
        return Err(unavailable());
    }
    selected
        .create_item(
            NAMESPACE.1,
            attributes(&account.name),
            plaintext,
            false,
            "application/json",
        )
        .map(drop)
        .map_err(|_| unavailable())
}

pub(super) fn clear(account: &Account, expected: Option<&[u8]>) -> Result<bool, Issue> {
    let service = service()?;
    let selected = collection(&service, account)?;
    let Some(previous) = item(&selected, &account.name)? else {
        return Ok(false);
    };
    if let Some(expected) = expected
        && Zeroizing::new(previous.get_secret().map_err(|_| unavailable())?).as_slice() != expected
    {
        return Ok(false);
    }
    previous.delete().map_err(|_| unavailable())?;
    // Confirm removal from the same collection before dispatching a refresh.
    if item(&selected, &account.name)?.is_some() {
        return Err(unavailable());
    }
    Ok(true)
}

#[cfg(test)]
use crate::mcp::esi::tests::require_disposable_bus;

#[test]
#[ignore = "requires a private, empty D-Bus session"]
fn a_delete_prompt_is_rejected_without_interaction() {
    use dbus::{
        arg::Variant,
        blocking::{Connection, stdintf::org_freedesktop_dbus::RequestNameReply},
        channel::{MatchingReceiver, Sender},
        message::MatchRule,
    };
    require_disposable_bus();
    let bus = Connection::new_session().unwrap();
    let name = bus
        .request_name("org.freedesktop.secrets", false, false, true)
        .unwrap();
    assert_eq!(name, RequestNameReply::PrimaryOwner);
    bus.start_receive(
        MatchRule::new_method_call(),
        Box::new(|call, bus| {
            let reply = match call.member().unwrap().to_string().as_str() {
                // Echo the public session parameter. This test never sends a secret.
                "OpenSession" => {
                    let (_, public) = call.read2::<String, Variant<Vec<u8>>>().unwrap();
                    call.method_return()
                        .append2(public, Identity::new("/test/session").unwrap())
                }
                "Delete" => call
                    .method_return()
                    .append1(Identity::new("/test/prompt").unwrap()),
                other => panic!("unexpected Secret Service call {other}"),
            };
            bus.send(reply).unwrap();
            true
        }),
    );
    let client = std::thread::spawn(|| {
        let service = service().unwrap();
        let item = Item::new(&service, Identity::new("/test/item").unwrap());
        assert!(matches!(
            item.delete(),
            Err(dbus_secret_service::Error::Prompt)
        ));
    });
    let start = std::time::Instant::now();
    while !client.is_finished() {
        assert!(start.elapsed() < Duration::from_secs(5));
        bus.process(Duration::from_millis(50)).unwrap();
    }
    client.join().unwrap();
}

#[test]
#[ignore = "requires a disposable login and session collection"]
fn grants_in_another_collection_are_never_read_changed_or_removed() {
    require_disposable_bus();
    let service = service().unwrap();
    let other = service.get_collection_by_alias("session").unwrap();
    assert_ne!(other.path, service.get_default_collection().unwrap().path);
    let account = Account::new(&uuid::Uuid::new_v4().to_string());
    let previous = other
        .create_item(
            NAMESPACE.1,
            attributes(&account.name),
            b"other collection",
            false,
            "application/json",
        )
        .unwrap();
    assert!(read(&account).unwrap().is_none());
    assert!(!clear(&account, None).unwrap());
    write(&account, b"selected collection").unwrap();
    assert_eq!(
        read(&account).unwrap().unwrap().as_slice(),
        b"selected collection"
    );
    assert!(clear(&account, None).unwrap());
    assert_eq!(previous.get_secret().unwrap(), b"other collection");
    previous.delete().unwrap();
}
