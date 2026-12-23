//! Small D-Bus helpers shared by the client services.

use futures::StreamExt;
use futures::stream::BoxStream;
use zbus::message::Type;
use zbus::names::InterfaceName;
use zbus::zvariant::{OwnedObjectPath, Value};
use zbus::{Connection, MatchRule, MessageStream};

use super::value::{Props, owned};

/// One `PropertiesChanged`, whoever sent it.
#[derive(Debug, Clone)]
pub struct PropChange {
    pub path: OwnedObjectPath,
    pub iface: String,
    pub changed: Props,
    pub invalidated: Vec<String>,
}

/// Every `PropertiesChanged` on objects under `namespace`, of interfaces named `interfaces` or
/// below it (one match rule for a whole daemon, instead of a proxy per object).
///
/// The interfaces are there for `dbus-daemon`: taking a rule off, it doesn't compare
/// `path_namespace`, so of two rules that differ in nothing else it may drop the wrong one, and a
/// service that stopped would silence another. (`dbus-broker` compares it.)
pub async fn properties_changed(
    conn: &Connection,
    namespace: &'static str,
    interfaces: &'static str,
) -> zbus::Result<BoxStream<'static, PropChange>> {
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .interface("org.freedesktop.DBus.Properties")?
        .member("PropertiesChanged")?
        .path_namespace(namespace)?
        .arg0ns(interfaces)?
        .build();
    let stream = MessageStream::for_match_rule(rule, conn, Some(256)).await?;
    Ok(stream
        .filter_map(|m| async move { prop_change(&m.ok()?) })
        .boxed())
}

/// One `PropertiesChanged` message, read.
pub fn prop_change(m: &zbus::Message) -> Option<PropChange> {
    let path = OwnedObjectPath::from(m.header().path()?.to_owned());
    let body = m.body();
    let (iface, changed, invalidated): (String, std::collections::HashMap<&str, Value<'_>>, Vec<String>) =
        body.deserialize().ok()?;
    Some(PropChange {
        path,
        iface,
        changed: owned(&changed),
        invalidated,
    })
}

/// Every signal `sender` sends on objects under `namespace`, in the order it sent them.
///
/// A service that follows a daemon's objects reads `InterfacesAdded`, `PropertiesChanged` and
/// `InterfacesRemoved` from this one stream. Separate streams in a `select!` are read in any
/// order, so a change could be seen before the `InterfacesAdded` it follows and be dropped, or be
/// overwritten by that signal's older values.
pub async fn all_signals(
    conn: &Connection,
    sender: &'static str,
    namespace: &'static str,
) -> zbus::Result<BoxStream<'static, zbus::Message>> {
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender(sender)?
        .path_namespace(namespace)?
        .build();
    let stream = MessageStream::for_match_rule(rule, conn, Some(1024)).await?;
    Ok(stream.filter_map(|m| async move { m.ok() }).boxed())
}

/// Every signal `member` of `iface` under `namespace`, as (path, message).
pub async fn signals(
    conn: &Connection,
    namespace: &'static str,
    iface: &'static str,
    member: &'static str,
) -> zbus::Result<BoxStream<'static, zbus::Message>> {
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .interface(iface)?
        .member(member)?
        .path_namespace(namespace)?
        .build();
    let stream = MessageStream::for_match_rule(rule, conn, Some(256)).await?;
    Ok(stream.filter_map(|m| async move { m.ok() }).boxed())
}

/// `GetAll` on one object.
pub async fn get_all(conn: &Connection, dest: &str, path: &str, iface: &str) -> zbus::Result<Props> {
    let reply = conn
        .call_method(
            Some(dest),
            path,
            Some("org.freedesktop.DBus.Properties"),
            "GetAll",
            &(InterfaceName::try_from(iface)?,),
        )
        .await?;
    reply.body().deserialize::<Props>()
}

/// `Get` of one property.
pub async fn get(
    conn: &Connection,
    dest: &str,
    path: &str,
    iface: &str,
    prop: &str,
) -> zbus::Result<zbus::zvariant::OwnedValue> {
    let reply = conn
        .call_method(
            Some(dest),
            path,
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &(iface, prop),
        )
        .await?;
    reply.body().deserialize::<zbus::zvariant::OwnedValue>()
}

/// `Set` of one property.
pub async fn set(
    conn: &Connection,
    dest: &str,
    path: &str,
    iface: &str,
    prop: &str,
    value: Value<'_>,
) -> zbus::Result<()> {
    conn.call_method(
        Some(dest),
        path,
        Some("org.freedesktop.DBus.Properties"),
        "Set",
        &(iface, prop, value),
    )
    .await
    .map(|_| ())
}

/// The bus name's owner changes (`None` when it left).
pub async fn owner_changes(conn: &Connection, name: &'static str) -> zbus::Result<BoxStream<'static, bool>> {
    let dbus = zbus::fdo::DBusProxy::new(conn).await?;
    let stream = dbus.receive_name_owner_changed_with_args(&[(0, name)]).await?;
    Ok(stream
        .filter_map(|s| async move { s.args().ok().map(|a| a.new_owner().is_some()) })
        .boxed())
}

/// Whether a name has an owner now.
pub async fn has_owner(conn: &Connection, name: &str) -> bool {
    let Ok(dbus) = zbus::fdo::DBusProxy::new(conn).await else {
        return false;
    };
    let Ok(name) = zbus::names::BusName::try_from(name) else {
        return false;
    };
    dbus.name_has_owner(name).await.unwrap_or(false)
}

/// Every signal of `iface`, from anyone, on any path.
pub async fn signals_any(
    conn: &Connection,
    iface: &'static str,
) -> zbus::Result<BoxStream<'static, zbus::Message>> {
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .interface(iface)?
        .build();
    let stream = MessageStream::for_match_rule(rule, conn, Some(256)).await?;
    Ok(stream.filter_map(|m| async move { m.ok() }).boxed())
}

/// Signal `member` of `iface`, from anyone, on any path.
pub async fn signals_any_member(
    conn: &Connection,
    iface: &'static str,
    member: &'static str,
) -> zbus::Result<BoxStream<'static, zbus::Message>> {
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .interface(iface)?
        .member(member)?
        .build();
    let stream = MessageStream::for_match_rule(rule, conn, Some(256)).await?;
    Ok(stream.filter_map(|m| async move { m.ok() }).boxed())
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::time::Duration;

    use super::*;
    use crate::services::testing;

    /// One service stops listening; the other still hears its daemon.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_stopped_listener_leaves_the_others_alone() {
        let Some(bus) = testing::bus() else { return };
        let (listener, daemon) = (testing::client(bus).await, testing::client(bus).await);
        let one = properties_changed(&listener, "/test/One", "test.One")
            .await
            .unwrap();
        let mut two = properties_changed(&listener, "/test/Two", "test.Two")
            .await
            .unwrap();
        drop(one);
        // the rule goes from a task of its own
        tokio::time::sleep(Duration::from_millis(200)).await;
        daemon
            .emit_signal(
                None::<&str>,
                "/test/Two/thing",
                "org.freedesktop.DBus.Properties",
                "PropertiesChanged",
                &(
                    "test.Two.Thing",
                    HashMap::from([("Level", Value::from(5))]),
                    Vec::<&str>::new(),
                ),
            )
            .await
            .unwrap();
        let change = tokio::time::timeout(Duration::from_secs(5), two.next()).await;
        assert_eq!(
            change.expect("still listening").unwrap().path.as_str(),
            "/test/Two/thing"
        );
    }
}
