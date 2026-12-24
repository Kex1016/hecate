use std::os::unix::net::UnixListener;

use zbus::connection::Builder;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::OwnedValue;

use super::*;

const SECOND: Duration = Duration::from_secs(1);

#[test]
fn a_command_says_how_it_ended_and_where() {
    let t = Toast::command(
        7,
        1,
        "cargo test -p hecate-seance",
        true,
        15 * SECOND,
        "~/src/hecate",
    );
    assert_eq!((t.tab, t.about), (7, About::Command));
    assert_eq!(t.summary, "cargo test -p hecate-seance failed");
    assert_eq!(t.body, "15 s · tab 1 · ~/src/hecate");
    let t = Toast::command(7, 2, "  ", false, 90 * SECOND, "~");
    assert_eq!(t.summary, "a command finished");
    assert_eq!(t.body, "1 min 30 s · tab 2 · ~");
}

#[test]
fn what_a_program_says_is_cut_and_has_nothing_unseen_in_it() {
    let long = "x".repeat(500);
    let t = Toast::command(1, 1, &format!("echo \u{202e}{long}"), false, SECOND, &long);
    // how it ended is still there, after the cut words
    assert!(t.summary.ends_with("… finished"), "{}", t.summary);
    assert!(t.summary.chars().count() <= 70, "{}", t.summary);
    assert!(!t.summary.contains('\u{202e}'));
    assert!(t.body.chars().count() <= 220, "{}", t.body);

    let t = Toast::program(3, 3, "nixos-rebuild switch", "", "the new configuration is live");
    assert_eq!((t.tab, t.about), (3, About::Program));
    assert_eq!(t.summary, "tab 3 · nixos-rebuild switch");
    assert_eq!(t.body, "the new configuration is live");
    let t = Toast::program(3, 3, &long, "Build\u{1b}", &format!("done\n{long}"));
    assert!(t.summary.starts_with("tab 3 · x"));
    assert!(t.summary.chars().count() <= 70, "{}", t.summary);
    assert!(t.body.starts_with("Build: done x"), "{}", t.body);
    assert!(t.body.chars().count() <= BODY);
}

#[test]
fn a_tab_has_one_of_a_kind_in_two_seconds() {
    let (mut post, mut got) = Post::new();
    let start = Instant::now();
    let program = |tab, words| Toast::program(tab, 1, "sh", "", words);
    post.send(program(1, "first"), start);
    post.send(program(1, "too soon"), start + SECOND);
    post.send(program(2, "another tab"), start + SECOND);
    post.send(Toast::command(1, 1, "make", false, SECOND, "~"), start + SECOND);
    post.send(program(1, "later"), start + 3 * SECOND);
    let mut said = vec![];
    while let Ok(toast) = got.try_recv() {
        said.push(toast.body);
    }
    assert_eq!(said, ["first", "another tab", "1 s · tab 1 · ~", "later"]);
}

async fn soon<T>(f: impl Future<Output = T>) -> T {
    tokio::time::timeout(10 * SECOND, f).await.expect("nothing came")
}

/// A notification server at the other end of a socket pair, so that no bus is needed.
struct Desktop {
    said: UnboundedSender<(u32, String, String, Vec<String>)>,
    last: u32,
}

#[zbus::interface(name = "org.freedesktop.Notifications")]
impl Desktop {
    fn get_capabilities(&self) -> Vec<String> {
        vec!["actions".into(), "body-markup".into()]
    }

    #[allow(clippy::too_many_arguments)]
    fn notify(
        &mut self,
        app: String,
        replaces: u32,
        _icon: String,
        summary: String,
        body: String,
        actions: Vec<String>,
        _hints: HashMap<String, OwnedValue>,
        _expire: i32,
    ) -> u32 {
        assert_eq!(app, "seance");
        let _ = self.said.unbounded_send((replaces, summary, body, actions));
        if replaces != 0 {
            return replaces;
        }
        self.last += 1;
        self.last
    }

    #[zbus(signal)]
    async fn action_invoked(to: &SignalEmitter<'_>, id: u32, key: &str) -> zbus::Result<()>;
}

#[test]
fn a_notice_reaches_the_desktop_and_show_comes_back_with_its_tab() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let (said, mut heard) = mpsc::unbounded();
        let server = Builder::async_io_unix_stream(theirs)
            .server(zbus::Guid::generate())
            .unwrap()
            .p2p()
            .serve_at(PATH, Desktop { said, last: 0 })
            .unwrap()
            .build();
        let client = Builder::async_io_unix_stream(ours).p2p().build();
        let (server, client) = futures::future::join(server, client).await;
        let (server, client) = (server.unwrap(), client.unwrap());

        let (mut post, toasts) = Post::new();
        let connect = move || {
            let client = client.clone();
            async move { Ok(client) }
        };
        let (tabs, mut asked) = mpsc::unbounded();
        tokio::spawn(serve_on(toasts, connect).for_each(move |tab| {
            let _ = tabs.unbounded_send(tab);
            async {}
        }));

        let start = Instant::now();
        post.send(Toast::program(41, 2, "sh", "", "<b>1 & 2</b>"), start);
        let (replaces, summary, body, actions) = soon(heard.next()).await.unwrap();
        assert_eq!(replaces, 0);
        assert_eq!(summary, "tab 2 · sh");
        assert_eq!(body, "&lt;b&gt;1 &amp; 2&lt;/b&gt;");
        assert_eq!(actions, ["default", "show", "show", "show"]);
        // the tab's next one takes its place
        post.send(Toast::program(41, 2, "sh", "", "again"), start + 3 * SECOND);
        let (replaces, ..) = soon(heard.next()).await.unwrap();
        assert_eq!(replaces, 1);

        let desktop = server.object_server();
        let desktop = desktop.interface::<_, Desktop>(PATH).await.unwrap();
        let to = desktop.signal_emitter();
        // somebody else's notice is nothing of ours
        Desktop::action_invoked(to, 99, "show").await.unwrap();
        Desktop::action_invoked(to, 1, "default").await.unwrap();
        assert_eq!(soon(asked.next()).await, Some(41));
    });
}

/// A window of hecate's, as its socket tells it.
fn window(id: u64, pid: i32, title: &str) -> serde_json::Value {
    serde_json::json!({
        "id": id, "title": title, "app_id": "hecate-seance", "pid": pid,
        "workspace_id": 1, "is_focused": false, "is_floating": false, "is_urgent": false,
        "layout": {
            "window_size": [1, 1], "tile_size": [1.0, 1.0], "pos_in_scrolling_layout": null,
            "tile_pos_in_workspace_view": null, "window_offset_in_tile": [0.0, 0.0],
        },
        "output": null, "geometry": {"x": 0, "y": 0, "width": 1, "height": 1}, "stacking": 0,
        "is_maximized": false, "is_fullscreen": false, "is_minimized": false,
        "always_on_top": false, "always_on_bottom": false, "omnipresent": false,
        "is_x11": false, "focus_order": 0,
    })
}

/// A stand-in for hecate's socket: `list` says which windows there are the nth time it is asked.
/// Gives back what else it was asked to do.
fn hecate(
    path: &std::path::Path,
    list: impl Fn(usize) -> Vec<serde_json::Value> + Send + 'static,
) -> std::thread::JoinHandle<Vec<Request>> {
    let listener = UnixListener::bind(path).unwrap();
    std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut out = stream.try_clone().unwrap();
        let (mut asked, mut listed) = (vec![], 0);
        for line in BufReader::new(stream).lines() {
            let answer = match serde_json::from_str(&line.unwrap()).unwrap() {
                Request::Windows => {
                    listed += 1;
                    serde_json::json!({ "ok": list(listed) })
                }
                other => {
                    asked.push(other);
                    serde_json::json!({ "ok": null })
                }
            };
            writeln!(out, "{answer}").unwrap();
        }
        asked
    })
}

fn focus(id: u64) -> Request {
    Request::Action {
        action: serde_json::json!("focus"),
        target: Some(Selector::Id(id)),
    }
}

#[test]
fn hecate_is_asked_for_the_window_that_carries_the_mark() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("socket");
    // one isn't the start of another, or a late title would do for a newer one
    let (ours, newer) = (mark(1), mark(3));
    assert!(!newer.starts_with(&ours) && !ours.starts_with(&newer));
    assert_eq!(raise(&path, 5, &ours), None, "no hecate");
    // two windows at the same prompt, and the mark takes a moment to arrive
    let marked = format!("{ours}seance: ~");
    let fake = hecate(&path, move |time| {
        let third = if time < 3 { "seance: ~" } else { &marked };
        vec![
            window(1, 9, &marked),
            window(2, 5, "seance: ~"),
            window(3, 5, third),
        ]
    });
    assert_eq!(raise(&path, 5, &ours), Some(()));
    assert_eq!(fake.join().unwrap(), [focus(3)]);
}

#[test]
fn hecate_is_left_alone_when_the_window_cant_be_told() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("socket");
    let fake = hecate(&path, |_| {
        vec![window(2, 5, "seance: ~"), window(3, 5, "seance: ~")]
    });
    assert_eq!(raise(&path, 5, &mark(1)), None);
    assert_eq!(fake.join().unwrap(), []);
}

#[test]
fn hecate_is_asked_for_the_only_window_whatever_it_is_called() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("socket");
    let fake = hecate(&path, |_| vec![window(1, 9, "other"), window(2, 5, "seance: ~")]);
    assert_eq!(raise(&path, 5, &mark(1)), Some(()));
    assert_eq!(fake.join().unwrap(), [focus(2)]);
}

#[test]
fn a_server_that_starts_again_has_none_of_our_numbers() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let (said, mut heard) = mpsc::unbounded();
        let server = Builder::async_io_unix_stream(theirs)
            .server(zbus::Guid::generate())
            .unwrap()
            .p2p()
            .serve_at(PATH, Desktop { said, last: 0 })
            .unwrap()
            .build();
        let client = Builder::async_io_unix_stream(ours).p2p().build();
        let (server, client) = futures::future::join(server, client).await;
        let (server, client) = (server.unwrap(), client.unwrap());

        let (mut post, toasts) = Post::new();
        let connect = move || {
            let client = client.clone();
            async move { Ok(client) }
        };
        let (tabs, mut asked) = mpsc::unbounded();
        tokio::spawn(serve_on(toasts, connect).for_each(move |tab| {
            let _ = tabs.unbounded_send(tab);
            async {}
        }));
        // what the bus says when the name passes from one process to another
        let passes = async |old: &str, new: &str| {
            let signal = zbus::Message::signal(
                "/org/freedesktop/DBus",
                "org.freedesktop.DBus",
                "NameOwnerChanged",
            )
            .unwrap()
            .sender("org.freedesktop.DBus")
            .unwrap()
            .build(&(NAME, old, new))
            .unwrap();
            server.send(&signal).await.unwrap();
            tokio::time::sleep(Duration::from_millis(200)).await;
        };

        let start = Instant::now();
        post.send(Toast::program(41, 1, "sh", "", "one"), start);
        soon(heard.next()).await.unwrap();
        // a server that the first notice started: nothing to forget
        passes("", ":1.2").await;
        post.send(Toast::program(41, 1, "sh", "", "two"), start + 3 * SECOND);
        let (replaces, ..) = soon(heard.next()).await.unwrap();
        assert_eq!(replaces, 1);

        // it ends and starts again, and counts from 1
        passes(":1.2", "").await;
        passes("", ":1.3").await;
        let desktop = server.object_server();
        let desktop = desktop.interface::<_, Desktop>(PATH).await.unwrap();
        desktop.get_mut().await.last = 0;
        // number 1 is another app's now
        Desktop::action_invoked(desktop.signal_emitter(), 1, "default")
            .await
            .unwrap();
        post.send(Toast::program(42, 2, "sh", "", "three"), start + 6 * SECOND);
        let (replaces, ..) = soon(heard.next()).await.unwrap();
        assert_eq!(replaces, 0);
        post.send(Toast::program(41, 1, "sh", "", "four"), start + 9 * SECOND);
        let (replaces, ..) = soon(heard.next()).await.unwrap();
        assert_eq!(replaces, 0, "the number from before is nothing of ours");
        Desktop::action_invoked(desktop.signal_emitter(), 1, "default")
            .await
            .unwrap();
        assert_eq!(soon(asked.next()).await, Some(42));
    });
}
