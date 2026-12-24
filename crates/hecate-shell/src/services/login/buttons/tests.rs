use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::json;
use zbus::interface;

use super::*;
use crate::services::testing;

#[test]
fn words_from_the_config() {
    let c = Config::default();
    assert_eq!(Button::from_config(&c.power.button), Button::System);
    assert_eq!(Lid::from_config(&c.power.lid), Lid::System);
    assert_eq!(Button::from_config("menu"), Button::Menu);
    assert_eq!(Lid::from_config("lock"), Lid::Lock);
    assert_eq!(
        Button::from_config("explode"),
        Button::System,
        "unknown is logind's"
    );
}

#[test]
fn a_press_opens_nothing_over_the_lock_and_not_right_after_waking() {
    assert_eq!(on_press(Button::Menu, false, None), Some(Button::Menu));
    assert_eq!(on_press(Button::Menu, true, None), None, "locked");
    assert_eq!(on_press(Button::Sleep, true, None), Some(Button::Sleep));
    let ago = |s| Some(Duration::from_secs(s));
    assert_eq!(
        on_press(Button::Sleep, false, ago(1)),
        None,
        "the press that woke it doesn't put it back to sleep"
    );
    assert_eq!(on_press(Button::Sleep, false, ago(5)), Some(Button::Sleep));
    assert_eq!(on_press(Button::System, false, None), None);
    assert_eq!(on_press(Button::Nothing, false, None), None);
}

#[test]
fn finds_its_bind_however_it_is_written() {
    assert!(sends_signal(&json!({"signal": "power-button"})));
    assert!(sends_signal(
        &json!({"action": {"signal": "power-button"}, "flags": {"allow_when_locked": true}})
    ));
    assert!(sends_signal(&json!({"on_press": {"signal": "power-button"}})));
    assert!(!sends_signal(&json!({"action": {"signal": "alt-tab-next"}})));
    assert!(!sends_signal(&json!({"action": {"spawn": ["power-button"]}})));
    assert!(!sends_signal(&json!("close")));
}

#[test]
fn another_monitor_is_a_dock() {
    let output = |name: &str, virt: bool| -> Output {
        let mut v = json!({
            "name": name, "make": "", "model": "", "serial": null, "physical_size": null,
            "modes": [], "current_mode": null, "vrr_supported": false, "vrr_enabled": false,
            "logical": null, "is_focused": false, "usable_area": null,
        });
        if virt {
            v["virtual"] = json!({"refresh_mhz": 60000, "took_over": false, "age_ms": 1});
        }
        serde_json::from_value(v).unwrap()
    };
    assert!(!docked(&[output("eDP-1", false)]));
    assert!(docked(&[output("eDP-1", false), output("DP-2", false)]));
    assert!(
        !docked(&[output("eDP-1", false), output("SUNSHINE", true)]),
        "a stream is no monitor"
    );
}

#[test]
fn only_the_button_itself_reports_it() {
    let bind = |key: &str, action| Bind {
        key: key.into(),
        source: "config".into(),
        action,
        description: None,
    };
    let signal = || json!({"signal": "power-button"});
    assert!(reports_button(&bind("XF86PowerOff", signal())));
    assert!(!reports_button(&bind("Mod+P", signal())), "another key sends it");
    assert!(!reports_button(&bind("XF86PowerOff", json!("none"))));
}

#[test]
fn a_closed_lid_waits_for_the_last_monitor() {
    let mut s = Shut::default();
    assert_eq!(s.lid(true, false), None, "started with it closed");
    assert_eq!(s.lid(false, false), Some(LidStep::Open));
    assert_eq!(s.lid(true, false), Some(LidStep::Close));
    assert_eq!(
        s.outputs(false),
        None,
        "its own screen turning off is no unplugging"
    );
    s.lid(false, false);

    assert_eq!(s.lid(true, true), None, "docked");
    assert_eq!(s.lid(true, true), None, "said again");
    assert_eq!(s.outputs(true), None);
    assert_eq!(s.outputs(false), Some(LidStep::Close), "unplugged");
    assert_eq!(s.outputs(false), None, "once");
    s.outputs(true);
    assert_eq!(
        s.outputs(false),
        Some(LidStep::Close),
        "docked and unplugged again"
    );
    s.lid(false, false);
    assert_eq!(s.outputs(false), None, "open");

    let mut s = Shut::default();
    assert_eq!(s.lid(true, true), None, "started closed on the desk");
    assert_eq!(s.outputs(false), Some(LidStep::Close));
}

/// logind's `Inhibit`, keeping the other end of each descriptor to see it closed.
#[derive(Clone, Default)]
struct Logind(Arc<Mutex<Vec<(String, std::os::unix::net::UnixStream)>>>);

#[interface(name = "org.freedesktop.login1.Manager")]
impl Logind {
    fn inhibit(&self, what: &str, _who: &str, _why: &str, mode: &str) -> OwnedFd {
        let (ours, theirs) = std::os::unix::net::UnixStream::pair().unwrap();
        ours.set_nonblocking(true).unwrap();
        self.0.lock().unwrap().push((format!("{what}:{mode}"), ours));
        std::os::fd::OwnedFd::from(theirs).into()
    }
}

impl Logind {
    /// What is inhibited now.
    fn now(&self) -> Vec<String> {
        use std::io::Read;
        self.0
            .lock()
            .unwrap()
            .iter_mut()
            // open: nothing to read yet; closed: read says 0
            .filter_map(|(what, s)| s.read(&mut [0]).is_err().then(|| what.clone()))
            .collect()
    }

    async fn wait(&self, want: &[&str]) {
        for _ in 0..100 {
            if self.now() == want {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("inhibited {:?}, wanted {want:?}", self.now());
    }
}

static BOUND: AtomicBool = AtomicBool::new(true);

fn fake_bound() -> BoxFuture<'static, bool> {
    async { BOUND.load(Ordering::SeqCst) }.boxed()
}

/// The whole watch against a fake logind: the inhibitor is taken only for what the shell does
/// itself and can hear of, and given back the moment that ends.
#[tokio::test(flavor = "multi_thread")]
async fn takes_and_gives_back_the_inhibitor() {
    const FAKE: &str = "org.freedesktop.login1.ButtonsTest";
    let Some(bus) = testing::bus() else { return };
    let logind = Logind::default();
    let server = testing::client(bus).await;
    server.object_server().at(PATH, logind.clone()).await.unwrap();
    server.request_name(FAKE).await.unwrap();

    let mut config = Config::default();
    let (tx, rx) = watch::channel(Arc::new(config.clone()));
    let shared: &Shared = Box::leak(Box::new(Shared::new()));
    // where the shell runs it
    let serving = hub::runtime().spawn(serve(rx, FAKE, fake_bound, shared));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(logind.now().is_empty(), "logind keeps the button by default");

    config.power.button = "nothing".into();
    tx.send_replace(Arc::new(config.clone()));
    logind.wait(&["handle-power-key:block"]).await;
    assert!(shared.held.borrow().button);

    // the bind goes away, and comes back
    BOUND.store(false, Ordering::SeqCst);
    shared.event(&Event::ConfigReloaded { failed: false });
    logind.wait(&[]).await;
    BOUND.store(true, Ordering::SeqCst);
    shared.event(&Event::ConfigReloaded { failed: false });
    logind.wait(&["handle-power-key:block"]).await;

    // logind restarts
    server.release_name(FAKE).await.unwrap();
    server.request_name(FAKE).await.unwrap();
    logind.wait(&["handle-power-key:block"]).await;

    config.power.button = "system".into();
    tx.send_replace(Arc::new(config.clone()));
    logind.wait(&[]).await;

    config.power.button = "sleep".into();
    tx.send_replace(Arc::new(config));
    logind.wait(&["handle-power-key:block"]).await;
    serving.abort();
    logind.wait(&[]).await;
}

static ASKED: AtomicUsize = AtomicUsize::new(0);

fn counting_bound() -> BoxFuture<'static, bool> {
    async {
        ASKED.fetch_add(1, Ordering::SeqCst);
        true
    }
    .boxed()
}

/// An aborted watch ends a moment later, when the next one can already run.
#[tokio::test(flavor = "multi_thread")]
async fn a_watch_that_ends_late_leaves_the_next_one_alone() {
    const FAKE: &str = "org.freedesktop.login1.RestartTest";
    const HELD: &str = "handle-power-key:block";
    let Some(bus) = testing::bus() else { return };
    let logind = Logind::default();
    let server = testing::client(bus).await;
    server.object_server().at(PATH, logind.clone()).await.unwrap();
    server.request_name(FAKE).await.unwrap();

    let mut config = Config::default();
    config.power.button = "nothing".into();
    let (_tx, rx) = watch::channel(Arc::new(config));
    let shared: &Shared = Box::leak(Box::new(Shared::new()));
    let start = || hub::runtime().spawn(serve(rx.clone(), FAKE, counting_bound, shared));
    let old = start();
    logind.wait(&[HELD]).await;
    let new = start();
    logind.wait(&[HELD, HELD]).await;

    old.abort();
    logind.wait(&[HELD]).await;
    assert!(old.await.unwrap_err().is_cancelled());
    assert!(shared.held.borrow().button, "the new one holds it");
    let asked = ASKED.load(Ordering::SeqCst);
    shared.event(&Event::ConfigReloaded { failed: false });
    for _ in 0..100 {
        if ASKED.load(Ordering::SeqCst) > asked {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(ASKED.load(Ordering::SeqCst) > asked, "the new one hears events");

    new.abort();
    assert!(new.await.unwrap_err().is_cancelled());
    assert!(!shared.held.borrow().button, "nobody holds it");
    assert!(shared.news.borrow().is_none(), "nobody listens");
}
