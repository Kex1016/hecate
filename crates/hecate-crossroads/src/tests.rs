//! Crossroads' tests: the pure parts, then one walk through every interface on a private
//! D-Bus daemon, as the portal frontend calls them, with a fake notification server and a
//! fake shell socket. The D-Bus walk returns early (saying so) without a `dbus-daemon`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::StreamExt;
use serde_json::{Value as Json, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use zbus::message::Type;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};
use zbus::{Connection, MatchRule, MessageStream, interface};

use crate::*;

// ---- pure parts ----

#[test]
fn settings_globs() {
    use settings::matches;
    assert!(matches(&[], "org.freedesktop.appearance"));
    assert!(matches(&["".into()], "moe.haiiro.hecate"));
    assert!(matches(
        &["org.freedesktop.*".into()],
        "org.freedesktop.appearance"
    ));
    assert!(!matches(&["org.gnome.*".into()], "org.freedesktop.appearance"));
    assert!(matches(&["moe.haiiro.hecate".into()], "moe.haiiro.hecate"));
    assert!(!matches(&["moe.haiiro".into()], "moe.haiiro.hecate"));
}

#[test]
fn accessibility_settings() {
    use settings::{TextSize, Values};
    let read = settings::accessibility_from_json;
    assert_eq!(
        read(r#"{"accessibility":{"textSize":"large","strongerContrast":true}}"#),
        (true, TextSize::Large)
    );
    assert_eq!(
        read(r#"{"accessibility":{"textSize":"larger"}}"#),
        (false, TextSize::Larger)
    );
    for text in [r#"{"accessibility":{"textSize":3}}"#, "{}", "not json"] {
        assert_eq!(read(text), (false, TextSize::Normal), "{text}");
    }

    let normal = Values::default();
    let larger = Values {
        stronger_contrast: true,
        text_size: TextSize::Larger,
        ..normal
    };
    let told = |from: Values, to: Values| {
        from.changed(&to)
            .into_iter()
            .map(|(n, k, v)| (n, k, format!("{v:?}")))
            .collect::<Vec<_>>()
    };
    let up = told(normal, larger);
    assert_eq!(up.len(), 2, "{up:?}");
    assert_eq!(up[0].1, "contrast");
    assert_eq!((up[1].0, up[1].1), (settings::INTERFACE_NS, settings::TEXT_SCALE));
    assert!(up[1].2.contains("2.0"), "{up:?}");
    let down = told(larger, normal);
    assert_eq!(down.len(), 2, "{down:?}");
    assert!(down[1].2.contains("1.0"), "{down:?}");
    assert!(told(larger, larger).is_empty());
}

#[test]
fn settings_values() {
    let s = settings::Settings::new();
    let all = s.read_all(&[]);
    let appearance = &all[settings::APPEARANCE];
    assert_eq!(u32::try_from(appearance["color-scheme"].clone()).unwrap(), 1);
    assert_eq!(u32::try_from(appearance["contrast"].clone()).unwrap(), 0);
    assert_eq!(u32::try_from(appearance["reduced-motion"].clone()).unwrap(), 0);
    let (r, g, b) = <(f64, f64, f64)>::try_from(appearance["accent-color"].clone()).unwrap();
    assert_eq!(
        (
            (r * 255.0).round() as u32,
            (g * 255.0).round() as u32,
            (b * 255.0).round() as u32
        ),
        (0x31, 0x74, 0x8f)
    );
    assert!(!bool::try_from(all[settings::HECATE]["game-mode"].clone()).unwrap());
    assert_eq!(s.read_all(&["moe.haiiro.*".into()]).len(), 1);
    assert!(s.read("org.freedesktop.appearance", "nope").is_none());

    // At normal size the text scale is the toolkit's own.
    assert!(!all.contains_key(settings::INTERFACE_NS));

    let old = settings::Values::default();
    let new = settings::Values {
        reduced_motion: true,
        gamepad_mode: true,
        ..old
    };
    let changed: Vec<_> = old.changed(&new).into_iter().map(|(n, k, _)| (n, k)).collect();
    assert_eq!(
        changed,
        [
            (settings::APPEARANCE, "reduced-motion"),
            (settings::HECATE, "gamepad-mode")
        ]
    );
}

#[test]
fn settings_sources() {
    assert!(settings::reduced_from_json(r#"{"motion":{"reduced":true}}"#));
    assert!(!settings::reduced_from_json(r#"{"motion":{"reduced":"yes"}}"#));
    assert!(!settings::reduced_from_json("not json"));
}

/// Game Mode is the shell's own state, not "animations are off" (which the config may ask for).
#[tokio::test]
async fn game_mode_is_the_shells_own_state() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("hecate.sock");
    let file = dir.path().join("game-mode");
    let animations = Arc::new(Mutex::new(false));
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    let enabled = animations.clone();
    let hecate = tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            let (read, mut write) = stream.into_split();
            let line = BufReader::new(read).lines().next_line().await.unwrap().unwrap();
            assert!(line.contains("animations.enable"), "{line}");
            let value = *enabled.lock().unwrap();
            let reply =
                serde_json::to_string(&hecate_ipc::Reply::Ok(hecate_ipc::Payload::Value(json!(value))));
            write
                .write_all(format!("{}\n", reply.unwrap()).as_bytes())
                .await
                .unwrap();
        }
    });

    // Animations are off, but Game Mode was never turned on.
    assert!(!settings::read_game_mode(&file).await);
    std::fs::write(&file, socket.as_os_str().as_encoded_bytes()).unwrap();
    assert!(settings::read_game_mode(&file).await);
    // `hecate msg unset` by hand: nothing is held off any more.
    *animations.lock().unwrap() = true;
    assert!(!settings::read_game_mode(&file).await);
    // The state of a hecate that is gone.
    *animations.lock().unwrap() = false;
    std::fs::write(&file, dir.path().join("old.sock").as_os_str().as_encoded_bytes()).unwrap();
    assert!(!settings::read_game_mode(&file).await);
    hecate.abort();
}

#[test]
fn mimeapps_writes_only_its_key() {
    use mimeapps::with_default;
    let fresh = with_default("", "application/pdf", "org.kde.okular");
    assert_eq!(
        fresh,
        "[Default Applications]\napplication/pdf=org.kde.okular.desktop;\n"
    );

    let text = "[Added Associations]\napplication/pdf=a.desktop;\n\n[Default Applications]\ntext/plain=nvim.desktop;\napplication/pdf=old.desktop;\n# kept\n";
    let out = with_default(text, "application/pdf", "hecate-scry.desktop");
    assert_eq!(
        out,
        "[Added Associations]\napplication/pdf=a.desktop;\n\n[Default Applications]\ntext/plain=nvim.desktop;\napplication/pdf=hecate-scry.desktop;\n# kept\n"
    );
    // A key in another group isn't touched; the group gets the key at its end.
    let out = with_default(
        "[Default Applications]\ntext/plain=nvim.desktop;\n[Removed Associations]\nimage/png=x.desktop;\n",
        "image/png",
        "scry",
    );
    assert_eq!(
        out,
        "[Default Applications]\ntext/plain=nvim.desktop;\nimage/png=scry.desktop;\n[Removed Associations]\nimage/png=x.desktop;\n"
    );
    assert_eq!(
        mimeapps::values(
            "[Default Applications]\nimage/png=a.desktop;b.desktop\n",
            "Default Applications",
            "image/png"
        ),
        ["a", "b"]
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("x/hecate-mimeapps.list");
    mimeapps::set_default_in(&path, "image/png", "scry").unwrap();
    assert!(
        std::fs::read_to_string(&path)
            .unwrap()
            .contains("image/png=scry.desktop;")
    );
    assert!(mimeapps::set_default_in(&path, "a\nb", "scry").is_err());
    assert!(mimeapps::set_default_in(&path, "image/png", "x;y").is_err());
}

#[test]
fn desktop_entries() {
    let e = desktop::parse(
        "[Desktop Entry]\nName=Okular\nName[de]=Okular!\nIcon=okular\nGenericName=Document Viewer\nDBusActivatable=true\n[Desktop Action new]\nName=New\n",
        "org.kde.okular",
    )
    .unwrap();
    assert_eq!(e.name, "Okular");
    assert_eq!(e.icon, "okular");
    assert_eq!(e.comment, "Document Viewer");
    assert!(e.dbus_activatable);
    assert!(desktop::parse("[Desktop Entry]\nName=x\nHidden=true\n", "x").is_none());
    assert!(desktop::parse("Name=x\n", "x").is_none());
    assert!(desktop::find("../etc/passwd").is_none());
    assert_eq!(desktop::bare("a.desktop"), "a");
}

#[test]
fn app_chooser_order_and_answers() {
    let choices: Vec<String> = ["zen", "org.kde.okular", "hecate-scry", "scribe"]
        .map(String::from)
        .into();
    let ordered = app_chooser::order(
        &choices,
        "hecate-scry",
        &["org.kde.okular.desktop".into(), "absent".into()],
    );
    assert_eq!(ordered, ["hecate-scry", "org.kde.okular", "zen", "scribe"]);
    assert_eq!(app_chooser::order(&choices, "", &[]), choices);

    let p = app_chooser::picked(
        &json!({"response": 0, "choice": "scribe.desktop", "always": true}),
        &choices,
    );
    assert_eq!((p.response, p.choice.as_str(), p.always), (0, "scribe", true));
    // Something not offered is no answer.
    let p = app_chooser::picked(&json!({"response": 0, "choice": "/bin/sh"}), &choices);
    assert_eq!((p.response, p.choice.as_str(), p.always), (2, "", false));
    let p = app_chooser::picked(&json!({"response": 1, "choice": "zen", "always": true}), &choices);
    assert_eq!((p.response, p.always), (1, false));
    assert_eq!(shell::response(&json!({"response": 7})), 2);
}

#[test]
fn access_answers() {
    let (r, results) = access::results(&json!({"response": 0, "choices": [["remember", "true"], ["bad"]]}));
    assert_eq!(r, 0);
    let choices = Vec::<(String, String)>::try_from(results["choices"].clone()).unwrap();
    assert_eq!(choices, [("remember".to_owned(), "true".to_owned())]);
    let (r, results) = access::results(&json!({"response": 1, "choices": [["remember", "true"]]}));
    assert_eq!(r, 1);
    assert!(results.is_empty());
}

fn ov(v: impl Into<Value<'static>>) -> OwnedValue {
    OwnedValue::try_from(v.into()).unwrap()
}

#[test]
fn notification_conversion() {
    let button = |label: &str, action: &str| -> HashMap<String, OwnedValue> {
        HashMap::from([
            ("label".to_owned(), ov(label.to_owned())),
            ("action".to_owned(), ov(action.to_owned())),
            ("target".to_owned(), ov(7u32)),
        ])
    };
    let n: HashMap<String, OwnedValue> = HashMap::from([
        ("title".to_owned(), ov("Download done")),
        ("body".to_owned(), ov("a <b> & c")),
        ("priority".to_owned(), ov("urgent")),
        ("default-action".to_owned(), ov("app.open")),
        (
            "buttons".to_owned(),
            ov(vec![
                button("Show", "app.show"),
                button("", "system.custom-alert"),
            ]),
        ),
        (
            "display-hint".to_owned(),
            ov(vec!["transient".to_owned(), "show-as-new".to_owned()]),
        ),
        ("category".to_owned(), ov("im.received")),
        (
            "icon".to_owned(),
            ov(zbus::zvariant::Structure::from((
                "themed",
                Value::from(vec!["zen", "web-browser"]),
            ))),
        ),
    ]);
    let c = notification::convert("app.zen_browser.zen", &n);
    assert_eq!(c.summary, "Download done");
    assert_eq!(c.body, "a &lt;b&gt; &amp; c");
    assert_eq!(c.app_icon, "zen");
    assert_eq!(c.actions, ["default", "", "b0", "Show"]);
    assert_eq!(c.keys["b0"].0, "app.show");
    assert_eq!(u8::try_from(c.hints["urgency"].clone()).unwrap(), 2);
    assert!(bool::try_from(c.hints["transient"].clone()).unwrap());
    assert_eq!(
        String::try_from(c.hints["desktop-entry"].clone()).unwrap(),
        "app.zen_browser.zen"
    );
    assert!(c.show_as_new);
    let markup = HashMap::from([
        ("body".to_owned(), ov("plain")),
        ("markup-body".to_owned(), ov("<b>bold</b>")),
    ]);
    assert_eq!(notification::convert("", &markup).body, "<b>bold</b>");
    assert!(
        !notification::convert("", &markup)
            .hints
            .contains_key("desktop-entry")
    );

    assert_eq!(notification::sniff(b"\x89PNG\r\n\x1a\nrest"), Some("png"));
    assert_eq!(notification::sniff(b"\xff\xd8\xff\xe0"), Some("jpg"));
    assert_eq!(notification::sniff(b"  <?xml version='1.0'?><svg/>"), Some("svg"));
    assert_eq!(notification::sniff(b"MZ\x90"), None);
    assert_eq!(
        notification::app_path("org.gnome.Nautilus"),
        "/org/gnome/Nautilus"
    );
    assert_eq!(notification::app_path("app.zen-browser"), "/app/zen_browser");

    let file = tempfile::tempfile().unwrap();
    use std::io::Write;
    (&file).write_all(b"\x89PNG\r\n\x1a\nxyz").unwrap();
    use std::os::fd::AsFd;
    assert_eq!(notification::read_fd(file.as_fd(), 100).unwrap().len(), 11);
    assert!(notification::read_fd(file.as_fd(), 4).is_none());
}

#[test]
fn small_parts() {
    assert_eq!(
        inhibit::flag_names(inhibit::IDLE | inhibit::LOGOUT),
        "logout, idle"
    );
    assert_eq!(inhibit::flag_names(0), "nothing");
    assert_eq!(refuse::escape("<a & b>"), "&lt;a &amp; b&gt;");
    assert_eq!(
        refuse::text("a program", "a permission", "the shell isn't running"),
        (
            "A program asked for a permission".to_owned(),
            "Nobody could answer, so Crossroads said no: the shell isn't running.".to_owned()
        )
    );
    let dir = tempfile::tempdir().unwrap();
    for (name, age) in [
        ("hecate.wayland-1.10.sock", 2),
        ("hecate.wayland-1.20.sock", 1),
        ("hecate.wayland-2.30.sock", 0),
        ("other.sock", 0),
    ] {
        let p = dir.path().join(name);
        std::fs::write(&p, "").unwrap();
        let t = std::time::SystemTime::now() - Duration::from_secs(age * 60);
        std::fs::File::options()
            .write(true)
            .open(&p)
            .unwrap()
            .set_modified(t)
            .unwrap();
    }
    let found: Vec<_> = compositor::scan(dir.path(), "wayland-1")
        .into_iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(found, ["hecate.wayland-1.20.sock", "hecate.wayland-1.10.sock"]);
}

// ---- the D-Bus walk ----

const BUS_CONFIG: &str = r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:dir=@DIR@</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
"#;

fn find(program: &str) -> Option<PathBuf> {
    std::env::var_os("PATH")
        .into_iter()
        .flat_map(|p| std::env::split_paths(&p).collect::<Vec<_>>())
        .chain([
            PathBuf::from("/usr/bin"),
            PathBuf::from("/run/current-system/sw/bin"),
        ])
        .map(|d| d.join(program))
        .find(|p| p.is_file())
}

struct Daemon {
    address: String,
    child: Child,
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn daemon(dir: &Path) -> Option<Daemon> {
    let program = find("dbus-daemon")?;
    let config = dir.join("bus.conf");
    std::fs::write(&config, BUS_CONFIG.replace("@DIR@", &dir.to_string_lossy())).ok()?;
    let mut child = Command::new(program)
        .arg(format!("--config-file={}", config.display()))
        .args(["--nofork", "--print-address=1"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut out = child.stdout.take()?;
    let mut buf = Vec::new();
    let mut byte = [0u8; 1];
    use std::io::Read;
    while out.read(&mut byte).ok()? == 1 && byte[0] != b'\n' {
        buf.push(byte[0]);
    }
    Some(Daemon {
        address: String::from_utf8(buf).ok()?,
        child,
    })
}

#[derive(Debug, Clone)]
struct NotifyCall {
    app_name: String,
    replaces: u32,
    icon: String,
    summary: String,
    body: String,
    actions: Vec<String>,
    hints: HashMap<String, OwnedValue>,
}

#[derive(Default)]
struct FakeNotify {
    calls: Arc<Mutex<Vec<NotifyCall>>>,
    closed: Arc<Mutex<Vec<u32>>>,
    next: AtomicU32,
}

#[interface(name = "org.freedesktop.Notifications")]
impl FakeNotify {
    #[allow(clippy::too_many_arguments)]
    fn notify(
        &self,
        app_name: String,
        replaces_id: u32,
        app_icon: String,
        summary: String,
        body: String,
        actions: Vec<String>,
        hints: HashMap<String, OwnedValue>,
        _expire: i32,
    ) -> u32 {
        self.calls.lock().unwrap().push(NotifyCall {
            app_name,
            replaces: replaces_id,
            icon: app_icon,
            summary,
            body,
            actions,
            hints,
        });
        if replaces_id != 0 {
            replaces_id
        } else {
            self.next.fetch_add(1, Ordering::SeqCst) + 100
        }
    }

    fn close_notification(&self, id: u32) {
        self.closed.lock().unwrap().push(id);
    }

    #[zbus(signal)]
    async fn action_invoked(emitter: &SignalEmitter<'_>, id: u32, key: &str) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn activation_token(emitter: &SignalEmitter<'_>, id: u32, token: &str) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn notification_closed(emitter: &SignalEmitter<'_>, id: u32, reason: u32) -> zbus::Result<()>;
}

/// What the fake shell answers `portal ask` with.
type Script = Arc<Mutex<Box<dyn FnMut(&Json) -> Option<Json> + Send>>>;

/// A fake shell socket: records every call; `portal ask` answers from the script (`None`:
/// never answer, as a person who hasn't clicked yet); `gamepad waitMode` answers `pad`, and holds
/// whoever already has that, as the shell does until the mode changes.
fn fake_shell(path: &Path, script: Script, calls: Arc<Mutex<Vec<Json>>>) -> tokio::task::JoinHandle<()> {
    let _ = std::fs::remove_file(path);
    let listener = tokio::net::UnixListener::bind(path).unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            let script = script.clone();
            let calls = calls.clone();
            tokio::spawn(async move {
                let (read, mut write) = stream.into_split();
                let mut lines = BufReader::new(read).lines();
                let Ok(Some(line)) = lines.next_line().await else {
                    return;
                };
                let req: Json = serde_json::from_str(&line).unwrap();
                let call = req["call"].clone();
                calls.lock().unwrap().push(call.clone());
                let answer = match (call["target"].as_str(), call["function"].as_str()) {
                    (Some("gamepad"), Some("waitMode")) => {
                        if call["args"][0] == "pad" {
                            let _ = lines.next_line().await;
                            return;
                        }
                        json!({"ok": "pad"})
                    }
                    (Some("portal"), Some("ask")) => {
                        let q: Json = serde_json::from_str(call["args"][0].as_str().unwrap()).unwrap();
                        let answer = (script.lock().unwrap())(&q);
                        match answer {
                            Some(a) => json!({"ok": a.to_string()}),
                            None => {
                                // Hold the call until the other side hangs up.
                                let _ = lines.next_line().await;
                                return;
                            }
                        }
                    }
                    (Some("portal"), _) => json!({"ok": null}),
                    _ => json!({"not_mine": null}),
                };
                let mut text = answer.to_string();
                text.push('\n');
                let _ = write.write_all(text.as_bytes()).await;
            });
        }
    })
}

async fn signals(conn: &Connection, iface: &'static str, member: &'static str) -> MessageStream {
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .interface(iface)
        .unwrap()
        .member(member)
        .unwrap()
        .build();
    MessageStream::for_match_rule(rule, conn, Some(64)).await.unwrap()
}

async fn next(stream: &mut MessageStream) -> zbus::Message {
    tokio::time::timeout(Duration::from_secs(5), stream.next())
        .await
        .expect("a signal within 5 s")
        .unwrap()
        .unwrap()
}

async fn call<B>(conn: &Connection, iface: &str, method: &str, body: &B) -> zbus::Result<zbus::Message>
where
    B: serde::Serialize + zbus::zvariant::DynamicType,
{
    conn.call_method(Some(BUS_NAME), PORTAL_PATH, Some(iface), method, body)
        .await
}

async fn eventually(what: &str, mut f: impl FnMut() -> bool) {
    for _ in 0..100 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("timed out waiting for {what}");
}

const IMPL: &str = "org.freedesktop.impl.portal.";

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn portal_walk() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_env("CROSSROADS_TEST_LOG"))
        .with_test_writer()
        .try_init();
    let dir = tempfile::tempdir().unwrap();
    let Some(bus) = daemon(dir.path()) else {
        eprintln!("no dbus-daemon: skipping the D-Bus walk");
        return;
    };
    let home = dir.path().join("home");
    for d in ["config/illogical-impulse", "data/applications", "run"] {
        std::fs::create_dir_all(home.join(d)).unwrap();
    }
    std::fs::write(
        home.join("data/applications/org.kde.okular.desktop"),
        "[Desktop Entry]\nName=Okular\nIcon=okular\nComment=Documents\n",
    )
    .unwrap();
    std::fs::write(
        home.join("data/applications/app.zen.desktop"),
        "[Desktop Entry]\nName=Zen\nIcon=zen\nDBusActivatable=false\n",
    )
    .unwrap();
    std::fs::write(
        home.join("config/mimeapps.list"),
        "[Default Applications]\napplication/pdf=org.kde.okular.desktop;\n",
    )
    .unwrap();
    let shell_socket = home.join("run/hecate-shell.sock");
    // SAFETY: the only test in this binary that touches the environment, before any of
    // Crossroads' tasks or connections exist.
    unsafe {
        std::env::set_var("DBUS_SESSION_BUS_ADDRESS", &bus.address);
        std::env::set_var("DBUS_SYSTEM_BUS_ADDRESS", &bus.address);
        std::env::set_var("XDG_CONFIG_HOME", home.join("config"));
        std::env::set_var("XDG_CONFIG_DIRS", home.join("none"));
        std::env::set_var("XDG_DATA_HOME", home.join("data"));
        std::env::set_var("XDG_DATA_DIRS", home.join("none"));
        std::env::set_var("XDG_RUNTIME_DIR", home.join("run"));
        std::env::set_var("XDG_STATE_HOME", home.join("state"));
        std::env::set_var(
            crate::file_chooser::satchel::PROGRAM_ENV,
            home.join("satchel/satchel.sh"),
        );
        std::env::set_var("HECATE_SHELL_SOCKET", &shell_socket);
        std::env::remove_var("HECATE_SHELL_CONFIG");
        std::env::remove_var("HECATE_SOCKET");
        std::env::remove_var("WAYLAND_DISPLAY");
    }

    let server = connect(zbus::connection::Builder::address(bus.address.as_str()).unwrap())
        .await
        .unwrap();
    let services = serve(&server).await.unwrap();
    let frontend = zbus::connection::Builder::address(bus.address.as_str())
        .unwrap()
        .build()
        .await
        .unwrap();

    // The notification server.
    let notify = FakeNotify::default();
    let notified = notify.calls.clone();
    let closed = notify.closed.clone();
    let notifier = zbus::connection::Builder::address(bus.address.as_str())
        .unwrap()
        .serve_at("/org/freedesktop/Notifications", notify)
        .unwrap()
        .name("org.freedesktop.Notifications")
        .unwrap()
        .build()
        .await
        .unwrap();

    // ---- Settings ----
    let mut changed = signals(
        &frontend,
        "org.freedesktop.impl.portal.Settings",
        "SettingChanged",
    )
    .await;
    let all: HashMap<String, HashMap<String, OwnedValue>> =
        call(&frontend, &format!("{IMPL}Settings"), "ReadAll", &(vec![""],))
            .await
            .unwrap()
            .body()
            .deserialize()
            .unwrap();
    assert_eq!(
        u32::try_from(all[settings::APPEARANCE]["color-scheme"].clone()).unwrap(),
        1
    );
    let one: OwnedValue = call(
        &frontend,
        &format!("{IMPL}Settings"),
        "Read",
        &(settings::APPEARANCE, "color-scheme"),
    )
    .await
    .unwrap()
    .body()
    .deserialize()
    .unwrap();
    assert_eq!(u32::try_from(one).unwrap(), 1);
    let err = call(
        &frontend,
        &format!("{IMPL}Settings"),
        "Read",
        &("org.example", "x"),
    )
    .await
    .unwrap_err();
    assert!(
        err.to_string().contains("org.freedesktop.portal.Error.NotFound"),
        "{err}"
    );
    let version: OwnedValue = frontend
        .call_method(
            Some(BUS_NAME),
            PORTAL_PATH,
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &(format!("{IMPL}Settings"), "version"),
        )
        .await
        .unwrap()
        .body()
        .deserialize()
        .unwrap();
    assert_eq!(u32::try_from(version).unwrap(), 2);

    // reduced-motion follows the shell's config file.
    std::fs::write(
        home.join("config/illogical-impulse/config.json"),
        r#"{"motion":{"reduced":true}}"#,
    )
    .unwrap();
    let msg = next(&mut changed).await;
    let (ns, key, value): (String, String, OwnedValue) = msg.body().deserialize().unwrap();
    assert_eq!(
        (ns.as_str(), key.as_str()),
        (settings::APPEARANCE, "reduced-motion")
    );
    assert_eq!(u32::try_from(value).unwrap(), 1);

    // ---- Inhibit ----
    let mut listed = signals(&frontend, control::INTERFACE, "InhibitorsChanged").await;
    let handle = "/org/freedesktop/portal/desktop/request/1_9/inhibit1";
    let opts: HashMap<&str, Value<'_>> = HashMap::from([("reason", Value::from("Playing video"))]);
    call(
        &frontend,
        &format!("{IMPL}Inhibit"),
        "Inhibit",
        &(
            OwnedObjectPath::try_from(handle).unwrap(),
            "app.zen",
            "",
            inhibit::IDLE | inhibit::LOGOUT,
            opts,
        ),
    )
    .await
    .unwrap();
    let (list,): (Vec<control::Wire>,) = next(&mut listed).await.body().deserialize().unwrap();
    assert_eq!(
        list,
        [("app.zen".to_owned(), String::new(), 9, "Playing video".to_owned())]
    );
    assert!(services.inhibits.holds_idle());
    let (list,): (Vec<control::Wire>,) = frontend
        .call_method(
            Some(BUS_NAME),
            control::PATH,
            Some(control::INTERFACE),
            "Inhibitors",
            &(),
        )
        .await
        .unwrap()
        .body()
        .deserialize()
        .map(|l: Vec<control::Wire>| (l,))
        .unwrap();
    assert_eq!(list.len(), 1);

    // Suspend: no logind on this bus, so it is listed but holds nothing.
    let handle2 = "/org/freedesktop/portal/desktop/request/1_9/inhibit2";
    call(
        &frontend,
        &format!("{IMPL}Inhibit"),
        "Inhibit",
        &(
            OwnedObjectPath::try_from(handle2).unwrap(),
            "",
            "",
            inhibit::SUSPEND,
            HashMap::<&str, Value<'_>>::new(),
        ),
    )
    .await
    .unwrap();
    let _ = next(&mut listed).await;
    assert_eq!(services.inhibits.list().len(), 2);

    // Another peer can't close it, nor put its own request in its place.
    {
        let stranger = zbus::connection::Builder::address(bus.address.as_str())
            .unwrap()
            .build()
            .await
            .unwrap();
        let err = stranger
            .call_method(
                Some(BUS_NAME),
                handle,
                Some(format!("{IMPL}Request").as_str()),
                "Close",
                &(),
            )
            .await
            .unwrap_err();
        assert!(err.to_string().contains("AccessDenied"), "{err}");
        let _ = call(
            &stranger,
            &format!("{IMPL}Inhibit"),
            "Inhibit",
            &(
                OwnedObjectPath::try_from(handle).unwrap(),
                "stranger",
                "",
                inhibit::IDLE,
                HashMap::<&str, Value<'_>>::new(),
            ),
        )
        .await;
        assert_eq!(services.inhibits.list().len(), 2, "the first one still holds");
    }

    // Close ends an inhibition.
    frontend
        .call_method(
            Some(BUS_NAME),
            handle,
            Some(format!("{IMPL}Request").as_str()),
            "Close",
            &(),
        )
        .await
        .unwrap();
    let (list,): (Vec<control::Wire>,) = next(&mut listed).await.body().deserialize().unwrap();
    assert_eq!(list.len(), 1);
    assert!(!services.inhibits.holds_idle());

    // A caller that leaves the bus takes its inhibitions with it.
    {
        let leaving = zbus::connection::Builder::address(bus.address.as_str())
            .unwrap()
            .build()
            .await
            .unwrap();
        let handle3 = "/org/freedesktop/portal/desktop/request/1_10/inhibit3";
        call(
            &leaving,
            &format!("{IMPL}Inhibit"),
            "Inhibit",
            &(
                OwnedObjectPath::try_from(handle3).unwrap(),
                "leaver",
                "",
                inhibit::IDLE,
                HashMap::<&str, Value<'_>>::new(),
            ),
        )
        .await
        .unwrap();
        let _ = next(&mut listed).await;
        assert_eq!(services.inhibits.list().len(), 2);
        leaving.close().await.unwrap();
    }
    let (list,): (Vec<control::Wire>,) = next(&mut listed).await.body().deserialize().unwrap();
    assert_eq!(list.len(), 1, "{list:?}");

    // Monitors: the state at once, then query-end answered.
    let mut state = signals(&frontend, "org.freedesktop.impl.portal.Inhibit", "StateChanged").await;
    let session = OwnedObjectPath::try_from("/org/freedesktop/portal/desktop/session/1_9/mon1").unwrap();
    let r: u32 = call(
        &frontend,
        &format!("{IMPL}Inhibit"),
        "CreateMonitor",
        &(
            OwnedObjectPath::try_from("/org/freedesktop/portal/desktop/request/1_9/m").unwrap(),
            &session,
            "app.zen",
            "",
        ),
    )
    .await
    .unwrap()
    .body()
    .deserialize()
    .unwrap();
    assert_eq!(r, 0);
    let (path, st): (OwnedObjectPath, HashMap<String, OwnedValue>) =
        next(&mut state).await.body().deserialize().unwrap();
    assert_eq!(path, session);
    assert_eq!(
        u32::try_from(st["session-state"].clone()).unwrap(),
        inhibit::RUNNING
    );
    assert!(!bool::try_from(st["screensaver-active"].clone()).unwrap());

    let control_call = {
        let frontend = frontend.clone();
        tokio::spawn(async move {
            let started = std::time::Instant::now();
            let list: Vec<control::Wire> = frontend
                .call_method(
                    Some(BUS_NAME),
                    control::PATH,
                    Some(control::INTERFACE),
                    "QueryEnd",
                    &(inhibit::LOGOUT,),
                )
                .await
                .unwrap()
                .body()
                .deserialize()
                .unwrap();
            (list, started.elapsed())
        })
    };
    let (_, st): (OwnedObjectPath, HashMap<String, OwnedValue>) =
        next(&mut state).await.body().deserialize().unwrap();
    assert_eq!(
        u32::try_from(st["session-state"].clone()).unwrap(),
        inhibit::QUERY_END
    );
    // The app adds a logout inhibitor, then answers.
    let handle4 = "/org/freedesktop/portal/desktop/request/1_9/inhibit4";
    call(
        &frontend,
        &format!("{IMPL}Inhibit"),
        "Inhibit",
        &(
            OwnedObjectPath::try_from(handle4).unwrap(),
            "app.zen",
            "",
            inhibit::LOGOUT,
            HashMap::from([("reason", Value::from("Unsaved form"))]),
        ),
    )
    .await
    .unwrap();
    call(
        &frontend,
        &format!("{IMPL}Inhibit"),
        "QueryEndResponse",
        &(&session,),
    )
    .await
    .unwrap();
    let (list, took) = control_call.await.unwrap();
    assert_eq!(
        list,
        [(
            "app.zen".to_owned(),
            String::new(),
            inhibit::LOGOUT,
            "Unsaved form".to_owned()
        )]
    );
    assert!(took < Duration::from_secs(2), "{took:?}");
    // A monitor that never answers holds QueryEnd only as long as the wait.
    let started = std::time::Instant::now();
    services
        .inhibits
        .query_end(inhibit::LOGOUT, Duration::from_millis(300))
        .await;
    assert!(started.elapsed() >= Duration::from_millis(300));
    frontend
        .call_method(
            Some(BUS_NAME),
            control::PATH,
            Some(control::INTERFACE),
            "CancelEnd",
            &(),
        )
        .await
        .unwrap();
    // Closing the monitor session: not for another peer.
    {
        let stranger = zbus::connection::Builder::address(bus.address.as_str())
            .unwrap()
            .build()
            .await
            .unwrap();
        let err = stranger
            .call_method(
                Some(BUS_NAME),
                session.as_str(),
                Some(format!("{IMPL}Session").as_str()),
                "Close",
                &(),
            )
            .await
            .unwrap_err();
        assert!(err.to_string().contains("AccessDenied"), "{err}");
    }
    frontend
        .call_method(
            Some(BUS_NAME),
            session.as_str(),
            Some(format!("{IMPL}Session").as_str()),
            "Close",
            &(),
        )
        .await
        .unwrap();
    eventually("the monitor to go", || services.sessions.is_empty()).await;

    // ---- Notification ----
    let mut invoked = signals(
        &frontend,
        "org.freedesktop.impl.portal.Notification",
        "ActionInvoked",
    )
    .await;
    let n: HashMap<&str, Value<'_>> = HashMap::from([
        ("title", Value::from("Hi")),
        ("body", Value::from("x < y")),
        ("priority", Value::from("high")),
        (
            "buttons",
            Value::from(vec![HashMap::from([
                ("label", Value::from("Reply")),
                ("action", Value::from("reply")),
                ("target", Value::from("thread-1")),
            ])]),
        ),
    ]);
    call(
        &frontend,
        &format!("{IMPL}Notification"),
        "AddNotification",
        &("app.zen", "n1", &n),
    )
    .await
    .unwrap();
    let first = notified.lock().unwrap().last().cloned().unwrap();
    assert_eq!(first.app_name, "Zen");
    assert_eq!(first.summary, "Hi");
    assert_eq!(first.body, "x &lt; y");
    assert_eq!(first.actions, ["b0", "Reply"]);
    assert_eq!(first.replaces, 0);
    assert_eq!(
        String::try_from(first.hints["desktop-entry"].clone()).unwrap(),
        "app.zen"
    );
    // The same id again replaces it.
    call(
        &frontend,
        &format!("{IMPL}Notification"),
        "AddNotification",
        &("app.zen", "n1", &n),
    )
    .await
    .unwrap();
    let second = notified.lock().unwrap().last().cloned().unwrap();
    assert_eq!(second.replaces, 100);
    assert_eq!(services.notifications.len(), 1);
    // The person presses Reply.
    let emitter = SignalEmitter::new(&notifier, "/org/freedesktop/Notifications").unwrap();
    FakeNotify::activation_token(&emitter, 100, "token-1")
        .await
        .unwrap();
    FakeNotify::action_invoked(&emitter, 100, "b0").await.unwrap();
    let (app_id, id, action, parameter): (String, String, String, Vec<OwnedValue>) =
        next(&mut invoked).await.body().deserialize().unwrap();
    assert_eq!(
        (app_id.as_str(), id.as_str(), action.as_str()),
        ("app.zen", "n1", "reply")
    );
    assert_eq!(String::try_from(parameter[0].clone()).unwrap(), "thread-1");
    let platform = HashMap::<String, OwnedValue>::try_from(parameter[1].clone()).unwrap();
    assert_eq!(
        String::try_from(platform["activation-token"].clone()).unwrap(),
        "token-1"
    );
    // An icon from a file descriptor becomes a file the server can read.
    let png = tempfile::tempfile().unwrap();
    use std::io::Write;
    (&png).write_all(b"\x89PNG\r\n\x1a\nnot really").unwrap();
    let fd = zbus::zvariant::Fd::from(std::os::fd::AsFd::as_fd(&png));
    let with_icon: HashMap<&str, Value<'_>> = HashMap::from([
        ("title", Value::from("Icon")),
        (
            "icon",
            Value::from(zbus::zvariant::Structure::from((
                "file-descriptor",
                Value::from(fd),
            ))),
        ),
    ]);
    call(
        &frontend,
        &format!("{IMPL}Notification"),
        "AddNotification",
        &("app.zen", "n2", &with_icon),
    )
    .await
    .unwrap();
    let iconed = notified.lock().unwrap().last().cloned().unwrap();
    let image = PathBuf::from(String::try_from(iconed.hints["image-path"].clone()).unwrap());
    assert_eq!(std::fs::read(&image).unwrap(), b"\x89PNG\r\n\x1a\nnot really");
    // Withdrawn: closed on the server, icon file gone.
    call(
        &frontend,
        &format!("{IMPL}Notification"),
        "RemoveNotification",
        &("app.zen", "n2"),
    )
    .await
    .unwrap();
    assert_eq!(closed.lock().unwrap().last(), Some(&iconed_id(&notified)));
    assert!(!image.exists());
    // The server closing one forgets it.
    FakeNotify::notification_closed(&emitter, 100, 2).await.unwrap();
    eventually("the closed notification to be forgotten", || {
        services.notifications.is_empty()
    })
    .await;
    assert!(iconed.icon.is_empty());

    // ---- AppChooser and Access without a shell: refused, and the person is told ----
    let before = notified.lock().unwrap().len();
    let ask_apps = |frontend: Connection, handle: &'static str, choices: Vec<&'static str>| {
        tokio::spawn(async move {
            let opts: HashMap<&str, Value<'_>> = HashMap::from([
                ("content_type", Value::from("application/pdf")),
                ("filename", Value::from("zine.pdf")),
            ]);
            let (r, results): (u32, HashMap<String, OwnedValue>) = call(
                &frontend,
                &format!("{IMPL}AppChooser"),
                "ChooseApplication",
                &(
                    OwnedObjectPath::try_from(handle).unwrap(),
                    "app.zen",
                    "wayland:abc",
                    choices,
                    opts,
                ),
            )
            .await
            .unwrap()
            .body()
            .deserialize()
            .unwrap();
            (r, results)
        })
    };
    let (r, results) = ask_apps(
        frontend.clone(),
        "/org/freedesktop/portal/desktop/request/1_9/c1",
        vec!["app.zen", "org.kde.okular"],
    )
    .await
    .unwrap();
    assert_eq!(r, 2);
    assert!(results.is_empty());
    let told = notified.lock().unwrap()[before..].to_vec();
    assert_eq!(told.len(), 1);
    assert_eq!(told[0].app_name, "Crossroads");
    assert_eq!(told[0].summary, "Zen asked for an app to open something with");
    assert_eq!(
        told[0].body,
        "Nobody could answer, so Crossroads said no: the shell isn&apos;t running.".replace("&apos;", "'")
    );
    // Only the two inhibitions still held are open.
    let held = [
        "/org/freedesktop/portal/desktop/request/1_9/inhibit2",
        "/org/freedesktop/portal/desktop/request/1_9/inhibit4",
    ];
    assert_eq!(services.requests.paths(), held);

    // ---- with a shell ----
    let asked: Arc<Mutex<Vec<Json>>> = Arc::default();
    let shell_calls: Arc<Mutex<Vec<Json>>> = Arc::default();
    let script: Script = {
        let asked = asked.clone();
        Arc::new(Mutex::new(Box::new(move |q: &Json| {
            asked.lock().unwrap().push(q.clone());
            match q["kind"].as_str() {
                Some("app_chooser") if q["filename"] == "hold.pdf" => None,
                Some("app_chooser") => Some(
                    json!({"response": 0, "choice": "org.kde.okular", "always": true, "activation_token": "tok"}),
                ),
                Some("access") => Some(json!({"response": 0, "choices": [["remember", "true"]]})),
                _ => Some(json!({"response": 2})),
            }
        })))
    };
    let _shell = fake_shell(&shell_socket, script.clone(), shell_calls.clone());

    let (r, results) = ask_apps(
        frontend.clone(),
        "/org/freedesktop/portal/desktop/request/1_9/c2",
        vec!["app.zen", "org.kde.okular"],
    )
    .await
    .unwrap();
    assert_eq!(r, 0);
    assert_eq!(
        String::try_from(results["choice"].clone()).unwrap(),
        "org.kde.okular"
    );
    assert_eq!(
        String::try_from(results["activation_token"].clone()).unwrap(),
        "tok"
    );
    let q = asked.lock().unwrap().last().cloned().unwrap();
    assert_eq!(q["id"], "/org/freedesktop/portal/desktop/request/1_9/c2");
    assert_eq!(q["app_name"], "Zen");
    assert_eq!(q["parent_window"], "wayland:abc");
    // The Nix default comes first, with its desktop file's name.
    assert_eq!(q["apps"][0]["id"], "org.kde.okular");
    assert_eq!(q["apps"][0]["name"], "Okular");
    assert_eq!(q["apps"][0]["default"], true);
    assert_eq!(q["apps"][1]["id"], "app.zen");
    let choices = std::fs::read_to_string(home.join("config/hecate-mimeapps.list")).unwrap();
    assert_eq!(
        choices,
        "[Default Applications]\napplication/pdf=org.kde.okular.desktop;\n"
    );
    assert_eq!(services.requests.paths(), held);

    // Closed by the frontend while the person still looks at it: the dialog is told to go.
    let waiting = {
        let frontend = frontend.clone();
        tokio::spawn(async move {
            let opts: HashMap<&str, Value<'_>> = HashMap::from([("filename", Value::from("hold.pdf"))]);
            let (r, _): (u32, HashMap<String, OwnedValue>) = call(
                &frontend,
                &format!("{IMPL}AppChooser"),
                "ChooseApplication",
                &(
                    OwnedObjectPath::try_from("/org/freedesktop/portal/desktop/request/1_9/c3").unwrap(),
                    "app.zen",
                    "",
                    vec!["app.zen"],
                    opts,
                ),
            )
            .await
            .unwrap()
            .body()
            .deserialize()
            .unwrap();
            r
        })
    };
    eventually("the held question", || {
        asked.lock().unwrap().iter().any(|q| q["filename"] == "hold.pdf")
    })
    .await;
    call(
        &frontend,
        &format!("{IMPL}AppChooser"),
        "UpdateChoices",
        &(
            OwnedObjectPath::try_from("/org/freedesktop/portal/desktop/request/1_9/c3").unwrap(),
            vec!["app.zen", "org.kde.okular"],
        ),
    )
    .await
    .unwrap();
    eventually("the update", || {
        shell_calls
            .lock()
            .unwrap()
            .iter()
            .any(|c| c["function"] == "update")
    })
    .await;
    let update = shell_calls
        .lock()
        .unwrap()
        .iter()
        .find(|c| c["function"] == "update")
        .cloned()
        .unwrap();
    let changes: Json = serde_json::from_str(update["args"][1].as_str().unwrap()).unwrap();
    assert_eq!(changes["apps"].as_array().unwrap().len(), 2);
    frontend
        .call_method(
            Some(BUS_NAME),
            "/org/freedesktop/portal/desktop/request/1_9/c3",
            Some(format!("{IMPL}Request").as_str()),
            "Close",
            &(),
        )
        .await
        .unwrap();
    assert_eq!(waiting.await.unwrap(), 2);
    eventually("portal close", || {
        shell_calls.lock().unwrap().iter().any(|c| {
            c["function"] == "close" && c["args"][0] == "/org/freedesktop/portal/desktop/request/1_9/c3"
        })
    })
    .await;

    // Access.
    let choices: Vec<access::Choice> = vec![(
        "remember".into(),
        "Remember for Zen".into(),
        vec![],
        "false".into(),
    )];
    let opts: HashMap<&str, Value<'_>> = HashMap::from([
        ("grant_label", Value::from("Allow")),
        ("choices", Value::from(choices)),
    ]);
    let (r, results): (u32, HashMap<String, OwnedValue>) = call(
        &frontend,
        &format!("{IMPL}Access"),
        "AccessDialog",
        &(
            OwnedObjectPath::try_from("/org/freedesktop/portal/desktop/request/1_9/a1").unwrap(),
            "app.zen",
            "",
            "Use the camera?",
            "Zen wants the camera",
            "",
            opts,
        ),
    )
    .await
    .unwrap()
    .body()
    .deserialize()
    .unwrap();
    assert_eq!(r, 0);
    let q = asked.lock().unwrap().last().cloned().unwrap();
    assert_eq!(q["kind"], "access");
    assert_eq!(q["grant_label"], "Allow");
    assert_eq!(q["choices"][0]["label"], "Remember for Zen");
    assert_eq!(
        Vec::<(String, String)>::try_from(results["choices"].clone()).unwrap(),
        [("remember".to_owned(), "true".to_owned())]
    );

    // gamepad-mode from the shell's pad mode.
    loop {
        let msg = next(&mut changed).await;
        let (_, key, value): (String, String, OwnedValue) = msg.body().deserialize().unwrap();
        if key == "gamepad-mode" {
            assert!(bool::try_from(value).unwrap());
            break;
        }
    }
    assert!(services.settings.values().gamepad_mode);

    file_chooser_walk(&frontend, &home, &bus.address, &notified).await;

    assert_eq!(services.requests.paths(), held);
    drop(notifier);
}

/// GTK's FileChooser backend, for the fallback.
struct FakeGtk {
    titles: Arc<Mutex<Vec<String>>>,
}

#[interface(name = "org.freedesktop.impl.portal.FileChooser")]
impl FakeGtk {
    async fn open_file(
        &self,
        _handle: OwnedObjectPath,
        _app_id: String,
        _parent_window: String,
        title: String,
        _options: HashMap<String, OwnedValue>,
    ) -> (u32, HashMap<String, OwnedValue>) {
        self.titles.lock().unwrap().push(title);
        let uris = OwnedValue::try_from(Value::from(vec!["file:///from/gtk".to_owned()])).unwrap();
        (0, HashMap::from([("uris".to_owned(), uris)]))
    }
}

/// A stand-in for `hecate-satchel --portal`: keeps the question, then does what `mode` says.
const FAKE_SATCHEL: &str = r#"#!/bin/sh
D=${0%/*}
cat > "$D/ask.json"
case $(cat "$D/mode") in
  answer) cat "$D/answer.json" ;;
  sleep) echo $$ > "$D/pid"; trap 'echo term > "$D/term"; exit 0' TERM; sleep 30 & wait $! ;;
  *) exit 3 ;;
esac
"#;

/// Write an executable without this process ever holding it open for writing: a child forked on
/// another test's thread would inherit the handle, and running the script meanwhile fails with
/// "Text file busy". A `sh` writes it, and is gone by the time this returns.
fn write_script(path: &Path, contents: &str) {
    use std::io::Write;
    let mut sh = std::process::Command::new("sh")
        .args(["-c", "cat > \"$1\" && chmod 755 \"$1\"", "sh"])
        .arg(path)
        .stdin(std::process::Stdio::piped())
        .spawn()
        .expect("sh");
    let mut stdin = sh.stdin.take().expect("stdin");
    stdin.write_all(contents.as_bytes()).expect("write");
    drop(stdin);
    assert!(sh.wait().expect("sh").success(), "writing {}", path.display());
}

async fn file_chooser_walk(
    frontend: &Connection,
    home: &Path,
    address: &str,
    notified: &Arc<Mutex<Vec<NotifyCall>>>,
) {
    use std::os::unix::ffi::OsStrExt;
    let fc = format!("{IMPL}FileChooser");
    let d = home.join("satchel");
    std::fs::create_dir_all(&d).unwrap();
    let script = d.join("satchel.sh");
    write_script(&script, FAKE_SATCHEL);
    let start = home.join("pictures");
    std::fs::create_dir_all(&start).unwrap();
    std::fs::write(start.join("a.txt"), "").unwrap();
    let start_uri = crate::file_chooser::uri::from_path(&start).unwrap();
    let set = |mode: &str, answer: Json| {
        std::fs::write(d.join("mode"), mode).unwrap();
        std::fs::write(d.join("answer.json"), format!("{answer}\n")).unwrap();
    };
    let ask = || -> Json { serde_json::from_slice(&std::fs::read(d.join("ask.json")).unwrap()).unwrap() };
    type Filter = (String, Vec<(u32, String)>);
    let images: Filter = (
        "Images".into(),
        vec![(0, "*.png".into()), (1, "image/jpeg".into())],
    );
    let all: Filter = ("All files".into(), vec![(0, "*".into())]);
    let switch: Vec<crate::access::Choice> = vec![("ro".into(), "Read only".into(), vec![], "false".into())];
    let mut folder = start.as_os_str().as_bytes().to_vec();
    folder.push(0);

    // OpenFile, answered: the question Satchel gets, and the results from its answer.
    set(
        "answer",
        json!({"response": 0, "uris": ["file:///tmp/a.png", "file:///tmp/b%20c.png", "https://no"],
               "choices": [["ro", "true"]], "current_filter": 1, "folder": start_uri}),
    );
    let opts: HashMap<&str, Value<'_>> = HashMap::from([
        ("filters", Value::from(vec![images.clone(), all.clone()])),
        ("current_filter", Value::from(all.clone())),
        ("choices", Value::from(switch.clone())),
        ("multiple", Value::from(true)),
        ("accept_label", Value::from("_Attach")),
        ("current_folder", Value::from(folder.clone())),
    ]);
    let handle = |n: &str| {
        OwnedObjectPath::try_from(format!("/org/freedesktop/portal/desktop/request/1_9/fc{n}")).unwrap()
    };
    let (r, res): (u32, HashMap<String, OwnedValue>) = call(
        frontend,
        &fc,
        "OpenFile",
        &(handle("1"), "app.zen", "wayland:abc", "Attach files", opts),
    )
    .await
    .unwrap()
    .body()
    .deserialize()
    .unwrap();
    assert_eq!(r, 0);
    assert_eq!(
        Vec::<String>::try_from(res["uris"].clone()).unwrap(),
        ["file:///tmp/a.png", "file:///tmp/b%20c.png"]
    );
    assert_eq!(Filter::try_from(res["current_filter"].clone()).unwrap(), all);
    assert_eq!(
        Vec::<(String, String)>::try_from(res["choices"].clone()).unwrap(),
        [("ro".to_owned(), "true".to_owned())]
    );
    let q = ask();
    assert_eq!(q["kind"], "open");
    assert_eq!(q["multiple"], true);
    assert_eq!(q["accept_label"], "Attach");
    assert_eq!(q["parent_window"], "wayland:abc");
    assert_eq!(q["current_filter"], 1);
    assert_eq!(q["filters"][0]["rules"][1]["kind"], "mime");
    assert_eq!(q["choices"][0]["value"], "false");
    assert_eq!(q["folder"], json!(start_uri));

    // SaveFiles: no folder given, so the one Zen ended in last time; names numbered.
    set("answer", json!({"response": 0, "folder": start_uri}));
    let opts: HashMap<&str, Value<'_>> = HashMap::from([(
        "files",
        Value::from(vec![b"a.txt\0".to_vec(), b"a.txt\0".to_vec()]),
    )]);
    let (r, res): (u32, HashMap<String, OwnedValue>) = call(
        frontend,
        &fc,
        "SaveFiles",
        &(handle("2"), "app.zen", "", "", opts),
    )
    .await
    .unwrap()
    .body()
    .deserialize()
    .unwrap();
    assert_eq!(r, 0);
    assert_eq!(ask()["folder"], json!(start_uri), "the last folder of the app");
    assert_eq!(ask()["directory"], true);
    let uris = Vec::<String>::try_from(res["uris"].clone()).unwrap();
    assert!(uris[0].ends_with("/pictures/a%20%282%29.txt"), "{uris:?}");
    assert!(uris[1].ends_with("/pictures/a%20%283%29.txt"), "{uris:?}");

    // Cancelled.
    set("answer", json!({"response": 1}));
    let (r, _): (u32, HashMap<String, OwnedValue>) = call(
        frontend,
        &fc,
        "SaveFile",
        &(
            handle("3"),
            "",
            "",
            "Save",
            HashMap::from([("current_name", Value::from("x.pdf"))]),
        ),
    )
    .await
    .unwrap()
    .body()
    .deserialize()
    .unwrap();
    assert_eq!(r, 1);
    assert_eq!(ask()["name"], "x.pdf");

    // Closed by the frontend: Satchel gets SIGTERM.
    set("sleep", json!({}));
    let _ = std::fs::remove_file(d.join("term"));
    let _ = std::fs::remove_file(d.join("pid"));
    let pending = tokio::spawn({
        let frontend = frontend.clone();
        let fc = fc.clone();
        async move {
            let m = call(
                &frontend,
                &fc,
                "OpenFile",
                &(handle("4"), "", "", "", HashMap::<&str, Value<'_>>::new()),
            )
            .await
            .unwrap();
            m.body()
                .deserialize::<(u32, HashMap<String, OwnedValue>)>()
                .unwrap()
                .0
        }
    });
    eventually("the stand-in to start", || d.join("pid").exists()).await;
    frontend
        .call_method(
            Some(BUS_NAME),
            handle("4").as_str(),
            Some("org.freedesktop.impl.portal.Request"),
            "Close",
            &(),
        )
        .await
        .unwrap();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(10), pending)
            .await
            .unwrap()
            .unwrap(),
        2
    );
    eventually("SIGTERM", || d.join("term").exists()).await;

    // Satchel can't open and there is no GTK: refused, and the person is told.
    set("fail", json!({}));
    let before = notified.lock().unwrap().len();
    let (r, _): (u32, HashMap<String, OwnedValue>) = call(
        frontend,
        &fc,
        "OpenFile",
        &(handle("5"), "app.zen", "", "", HashMap::<&str, Value<'_>>::new()),
    )
    .await
    .unwrap()
    .body()
    .deserialize()
    .unwrap();
    assert_eq!(r, 2);
    eventually("a refusal notification", || {
        notified.lock().unwrap().len() > before
    })
    .await;
    assert!(
        notified
            .lock()
            .unwrap()
            .last()
            .unwrap()
            .summary
            .contains("a file to open")
    );

    // With GTK there, it answers instead.
    let titles = Arc::new(Mutex::new(Vec::new()));
    let _gtk = zbus::connection::Builder::address(address)
        .unwrap()
        .serve_at(
            PORTAL_PATH,
            FakeGtk {
                titles: titles.clone(),
            },
        )
        .unwrap()
        .name(crate::file_chooser::gtk::BUS_NAME)
        .unwrap()
        .build()
        .await
        .unwrap();
    let (r, res): (u32, HashMap<String, OwnedValue>) = call(
        frontend,
        &fc,
        "OpenFile",
        &(
            handle("6"),
            "app.zen",
            "",
            "From GTK",
            HashMap::<&str, Value<'_>>::new(),
        ),
    )
    .await
    .unwrap()
    .body()
    .deserialize()
    .unwrap();
    assert_eq!(r, 0);
    assert_eq!(
        Vec::<String>::try_from(res["uris"].clone()).unwrap(),
        ["file:///from/gtk"]
    );
    assert_eq!(*titles.lock().unwrap(), ["From GTK"]);
}

fn iconed_id(notified: &Arc<Mutex<Vec<NotifyCall>>>) -> u32 {
    // The fake numbers new notifications 100, 101, ...: the icon one was the second new one.
    let new = notified
        .lock()
        .unwrap()
        .iter()
        .filter(|c| c.replaces == 0)
        .count() as u32;
    99 + new
}
