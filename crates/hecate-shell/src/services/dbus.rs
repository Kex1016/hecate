//! Small D-Bus helpers shared by the client services.

use futures::StreamExt;
use futures::stream::BoxStream;
use zbus::export::ordered_stream;
use zbus::message::Type;
use zbus::names::InterfaceName;
use zbus::zvariant::{OwnedObjectPath, Value};
use zbus::{Connection, MatchRule, MessageStream};

use super::value::{LeanProps, Props, owned};

/// One `PropertiesChanged`.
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
///
/// It takes anybody's word. [`properties_changed_from`] takes the daemon's alone.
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

/// [`properties_changed`], of `sender` only.
pub async fn properties_changed_from(
    conn: &Connection,
    sender: &'static str,
    namespace: &'static str,
    interfaces: &'static str,
) -> zbus::Result<BoxStream<'static, PropChange>> {
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender(sender)?
        .interface("org.freedesktop.DBus.Properties")?
        .member("PropertiesChanged")?
        .path_namespace(namespace)?
        .arg0ns(interfaces)?
        .build();
    let stream = from_owner(conn, sender, rule, 256).await?;
    Ok(stream.filter_map(|m| async move { prop_change(&m) }).boxed())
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
    from_owner(conn, sender, rule, 1024).await
}

/// What `rule` matches, kept to what the owner of `name` sent.
///
/// A rule's `.sender(name)` alone does not do that: the bus hands a signal addressed to one
/// connection over without asking its rules, and zbus gives a stream every message the connection
/// gets, whichever rule brought it, comparing all of the rule but a well-known sender. So the
/// sender is compared here with the name's owner, whose changes come in the same order as the
/// signals.
async fn from_owner(
    conn: &Connection,
    name: &'static str,
    rule: MatchRule<'static>,
    queue: usize,
) -> zbus::Result<BoxStream<'static, zbus::Message>> {
    const BUS: &str = "org.freedesktop.DBus";
    let owners = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender(BUS)?
        .interface(BUS)?
        .member("NameOwnerChanged")?
        .arg(0, name)?
        .build();
    let owners = MessageStream::for_match_rule(owners, conn, Some(64)).await?;
    let messages = MessageStream::for_match_rule(rule, conn, Some(queue)).await?;
    // asked after both are listened to: a change meanwhile comes through `owners`
    let mut owner = zbus::fdo::DBusProxy::new(conn)
        .await?
        .get_name_owner(name.try_into()?)
        .await
        .ok()
        .map(|o| o.to_string());
    let both = ordered_stream::OrderedStreamExt::into_stream(ordered_stream::join(owners, messages));
    Ok(both
        .filter_map(move |m| {
            let m = m.ok().filter(|m| {
                let header = m.header();
                let sender = header.sender().map(|s| s.as_str());
                if sender != Some(BUS) {
                    return sender.is_some() && sender == owner.as_deref();
                }
                if header.member().is_some_and(|n| n == "NameOwnerChanged")
                    && let Ok((of, _, new)) = m.body().deserialize::<(&str, &str, &str)>()
                    && of == name
                {
                    owner = (!new.is_empty()).then(|| new.to_owned());
                }
                false
            });
            futures::future::ready(m)
        })
        .boxed())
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

/// [`signals`], of `sender` only.
pub async fn signals_from(
    conn: &Connection,
    sender: &'static str,
    namespace: &'static str,
    iface: &'static str,
    member: &'static str,
) -> zbus::Result<BoxStream<'static, zbus::Message>> {
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender(sender)?
        .interface(iface)?
        .member(member)?
        .path_namespace(namespace)?
        .build();
    from_owner(conn, sender, rule, 256).await
}

/// `GetAll` on one object.
pub async fn get_all(conn: &Connection, dest: &str, path: &str, iface: &str) -> zbus::Result<Props> {
    let reply = ask_all(conn, dest, path, iface).await?;
    reply.body().deserialize::<Props>()
}

/// [`get_all`] of an object of an app's, which may have anything in it.
pub async fn get_all_lean(conn: &Connection, dest: &str, path: &str, iface: &str) -> zbus::Result<LeanProps> {
    let reply = ask_all(conn, dest, path, iface).await?;
    reply.body().deserialize::<LeanProps>()
}

async fn ask_all(conn: &Connection, dest: &str, path: &str, iface: &str) -> zbus::Result<zbus::Message> {
    conn.call_method(
        Some(dest),
        path,
        Some("org.freedesktop.DBus.Properties"),
        "GetAll",
        &(InterfaceName::try_from(iface)?,),
    )
    .await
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

    fn level(iface: &str, to: i32) -> (&str, HashMap<&str, Value<'static>>, Vec<&'static str>) {
        (iface, HashMap::from([("Level", Value::from(to))]), Vec::new())
    }

    async fn next(stream: &mut BoxStream<'static, PropChange>) -> Option<i64> {
        use crate::services::value::PropsExt;
        tokio::time::timeout(Duration::from_secs(5), stream.next())
            .await
            .ok()??
            .changed
            .i64("Level")
    }

    /// Another program of the user can send any signal it likes, to everyone or straight to the
    /// shell, which no match rule keeps out.
    #[tokio::test(flavor = "multi_thread")]
    async fn only_the_daemon_can_say_what_changed() {
        let Some(bus) = testing::bus() else { return };
        const NAME: &str = "test.Pinned";
        const PROPS: &str = "org.freedesktop.DBus.Properties";
        let (listener, other) = (testing::client(bus).await, testing::client(bus).await);
        let daemon = testing::peer(bus, &[NAME]).await;
        let mut changes = properties_changed_from(&listener, NAME, "/test/Pinned", "test.Pinned")
            .await
            .unwrap();
        let mut signals = signals_from(&listener, NAME, "/test/Pinned", "test.Pinned", "Moved")
            .await
            .unwrap();
        let mut all = all_signals(&listener, NAME, "/test/Pinned").await.unwrap();
        // an unpinned rule on the same connection has the bus deliver everybody's
        let _everyone = properties_changed(&listener, "/test/Pinned", "test.Pinned")
            .await
            .unwrap();
        let me = listener.unique_name().unwrap().to_string();
        for to in [None, Some(me.as_str())] {
            other
                .emit_signal(to, "/test/Pinned", PROPS, "PropertiesChanged", &level(NAME, 1))
                .await
                .unwrap();
            other
                .emit_signal(to, "/test/Pinned", NAME, "Moved", &(1i32,))
                .await
                .unwrap();
        }
        // the bus has both by now: a call on that connection is answered after them
        assert!(has_owner(&other, NAME).await);
        daemon
            .emit_signal(
                None::<&str>,
                "/test/Pinned",
                PROPS,
                "PropertiesChanged",
                &level(NAME, 2),
            )
            .await
            .unwrap();
        daemon
            .emit_signal(None::<&str>, "/test/Pinned", NAME, "Moved", &(2i32,))
            .await
            .unwrap();
        let moved = |m: zbus::Message| m.body().deserialize::<i32>().unwrap();
        assert_eq!(next(&mut changes).await, Some(2));
        assert_eq!(moved(signals.next().await.unwrap()), 2);
        assert_eq!(prop_change(&all.next().await.unwrap()).unwrap().iface, NAME);
        assert_eq!(moved(all.next().await.unwrap()), 2);

        // the daemon restarts: its next process is the one to believe
        daemon.release_name(NAME).await.unwrap();
        let again = testing::peer(bus, &[NAME]).await;
        daemon
            .emit_signal(
                None::<&str>,
                "/test/Pinned",
                PROPS,
                "PropertiesChanged",
                &level(NAME, 3),
            )
            .await
            .unwrap();
        assert!(!has_owner(&daemon, "test.Nobody").await);
        again
            .emit_signal(
                None::<&str>,
                "/test/Pinned",
                PROPS,
                "PropertiesChanged",
                &level(NAME, 4),
            )
            .await
            .unwrap();
        assert_eq!(next(&mut changes).await, Some(4));
    }
}
