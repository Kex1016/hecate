//! A remembered LUKS passphrase, in the user's keyring (the Secret Service, which on CakeOS is
//! gnome-keyring): never in a file, never in the shell's config or state. One item per volume
//! UUID, found by attributes.
//!
//! Sessions are `plain`: the secret crosses the session bus unencrypted, which is only the
//! user's own processes (the same as `secret-tool` does without D-Bus encryption support).
//! A lookup never prompts: if the keyring is locked the passphrase is simply not there, and
//! the shell asks for it.

use std::collections::HashMap;

use futures::StreamExt;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};
use zbus::{Connection, Proxy};
use zeroize::Zeroizing;

const DEST: &str = "org.freedesktop.secrets";
const SERVICE_PATH: &str = "/org/freedesktop/secrets";
const SERVICE: &str = "org.freedesktop.Secret.Service";
const COLLECTION: &str = "org.freedesktop.Secret.Collection";
const DEFAULT_COLLECTION: &str = "/org/freedesktop/secrets/aliases/default";
const SCHEMA: &str = "org.hecate.UdisksPassphrase";

type Secret = (OwnedObjectPath, Vec<u8>, Vec<u8>, String);

fn attributes(uuid: &str) -> HashMap<&str, &str> {
    HashMap::from([("xdg:schema", SCHEMA), ("uuid", uuid)])
}

async fn session(conn: &Connection) -> zbus::Result<OwnedObjectPath> {
    let reply = conn
        .call_method(
            Some(DEST),
            SERVICE_PATH,
            Some(SERVICE),
            "OpenSession",
            &("plain", Value::from("")),
        )
        .await?;
    let (_, path): (OwnedValue, OwnedObjectPath) = reply.body().deserialize()?;
    Ok(path)
}

/// The remembered passphrase for a volume, if the keyring is up, unlocked and has it.
pub async fn lookup(conn: &Connection, uuid: &str) -> Option<Zeroizing<String>> {
    if uuid.is_empty() {
        return None;
    }
    let reply = conn
        .call_method(
            Some(DEST),
            SERVICE_PATH,
            Some(SERVICE),
            "SearchItems",
            &(attributes(uuid),),
        )
        .await
        .ok()?;
    let (unlocked, _locked): (Vec<OwnedObjectPath>, Vec<OwnedObjectPath>) =
        reply.body().deserialize().ok()?;
    if unlocked.is_empty() {
        return None;
    }
    let session = session(conn).await.ok()?;
    let reply = conn
        .call_method(
            Some(DEST),
            SERVICE_PATH,
            Some(SERVICE),
            "GetSecrets",
            &(unlocked, &session),
        )
        .await
        .ok()?;
    let secrets: HashMap<OwnedObjectPath, Secret> = reply.body().deserialize().ok()?;
    let (_, (_, _, value, _)) = secrets.into_iter().next()?;
    let value = Zeroizing::new(value);
    String::from_utf8(value.to_vec()).ok().map(Zeroizing::new)
}

/// Remember a passphrase (replacing an older one for the same volume). Where the keyring
/// is locked this waits for the user to unlock it, up to a minute.
pub async fn store(conn: &Connection, uuid: &str, label: &str, passphrase: &str) -> Result<(), String> {
    if uuid.is_empty() {
        return Err("the volume has no UUID to remember it by".into());
    }
    let session = session(conn).await.map_err(|e| e.to_string())?;
    let mut props: HashMap<&str, Value<'_>> = HashMap::new();
    props.insert(
        "org.freedesktop.Secret.Item.Label",
        Value::from(format!("Passphrase for {label}")),
    );
    props.insert(
        "org.freedesktop.Secret.Item.Attributes",
        Value::from(attributes(uuid)),
    );
    let secret = (
        &session,
        Vec::<u8>::new(),
        passphrase.as_bytes().to_vec(),
        "text/plain",
    );
    let reply = conn
        .call_method(
            Some(DEST),
            DEFAULT_COLLECTION,
            Some(COLLECTION),
            "CreateItem",
            &(props, secret, true),
        )
        .await
        .map_err(|e| e.to_string())?;
    let (_item, prompt): (OwnedObjectPath, OwnedObjectPath) =
        reply.body().deserialize().map_err(|e| e.to_string())?;
    if prompt.as_str() != "/" {
        run_prompt(conn, &prompt).await?;
    }
    Ok(())
}

async fn run_prompt(conn: &Connection, prompt: &OwnedObjectPath) -> Result<(), String> {
    let proxy = Proxy::new(conn, DEST, prompt.as_str(), "org.freedesktop.Secret.Prompt")
        .await
        .map_err(|e| e.to_string())?;
    let mut completed = proxy
        .receive_signal("Completed")
        .await
        .map_err(|e| e.to_string())?;
    proxy
        .call_method("Prompt", &("",))
        .await
        .map_err(|e| e.to_string())?;
    let msg = tokio::time::timeout(std::time::Duration::from_secs(60), completed.next())
        .await
        .map_err(|_| "the keyring was not unlocked".to_string())?
        .ok_or("the keyring went away")?;
    let (dismissed, _): (bool, OwnedValue) = msg.body().deserialize().map_err(|e| e.to_string())?;
    if dismissed {
        Err("the keyring prompt was dismissed".into())
    } else {
        Ok(())
    }
}
