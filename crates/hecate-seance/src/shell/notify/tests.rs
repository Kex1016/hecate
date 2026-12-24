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

#[test]
fn hecate_is_asked_for_the_window_with_the_title() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("socket");
    let titles = ["seance: before".to_owned(), "seance: sh".to_owned()];
    assert_eq!(raise(&path, 5, &titles), None, "no hecate");
    let listener = UnixListener::bind(&path).unwrap();
    let hecate = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut out = stream.try_clone().unwrap();
        let mut lines = BufReader::new(stream).lines();
        let asked: Request = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
        assert_eq!(asked, Request::Windows);
        let window = |id: u64, pid: i32, title: &str| {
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
        };
        let windows = [
            window(1, 9, "seance: sh"),
            window(2, 5, "seance: other"),
            window(3, 5, "seance: sh"),
        ];
        let reply = serde_json::json!({ "ok": windows });
        writeln!(out, "{reply}").unwrap();
        let asked: Request = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
        writeln!(out, "{}", serde_json::json!({ "ok": null })).unwrap();
        asked
    });
    assert_eq!(raise(&path, 5, &titles), Some(()));
    assert_eq!(
        hecate.join().unwrap(),
        Request::Action {
            action: serde_json::json!("focus"),
            target: Some(Selector::Id(3)),
        }
    );
}
