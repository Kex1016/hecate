//! A fake tailscaled: the LocalAPI on a unix socket, with the replies the real one gives (the
//! JSON shapes are trimmed copies of `tailscale status --json` and `tailscale debug prefs`).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::json;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;
use tokio::sync::broadcast;

use super::*;
use crate::services::hub::Handle;

#[derive(Default)]
struct Daemon {
    running: bool,
    exit: String,
    lan: bool,
    logged_in: bool,
    auth: String,
    /// Requests as `METHOD path body`.
    log: Vec<String>,
}

fn status(d: &Daemon) -> Json {
    json!({
        "Version": "1.90.0",
        "BackendState": if !d.logged_in { "NeedsLogin" } else if d.running { "Running" } else { "Stopped" },
        "AuthURL": if d.logged_in { "" } else if d.auth.is_empty() { "https://login.tailscale.com/a/abc123" } else { d.auth.as_str() },
        "Self": {
            "ID": "nSelf", "HostName": "universe", "DNSName": "universe.tail1234.ts.net.",
            "OS": "linux", "UserID": 1, "TailscaleIPs": ["100.64.0.1", "fd7a:115c:a1e0::1"],
            "Online": true, "KeyExpiry": "2027-06-01T00:00:00Z"
        },
        "CurrentTailnet": { "Name": "cakes@example.com", "MagicDNSSuffix": "tail1234.ts.net", "MagicDNSEnabled": true },
        "User": {
            "1": { "ID": 1, "LoginName": "cakes@example.com", "DisplayName": "cakes" },
            "2": { "ID": 2, "LoginName": "friend@example.com", "DisplayName": "friend" }
        },
        "Peer": {
            "nodekey:a": {
                "ID": "nThinkpad", "HostName": "thinkpad", "DNSName": "thinkpad.tail1234.ts.net.",
                "OS": "linux", "UserID": 1, "TailscaleIPs": ["100.64.0.2"], "Online": false,
                "LastSeen": "2026-12-10T08:00:00Z", "ExitNodeOption": false, "ExitNode": false
            },
            "nodekey:b": {
                "ID": "nAttic", "HostName": "attic", "DNSName": "attic.tail1234.ts.net.",
                "OS": "linux", "UserID": 1, "TailscaleIPs": ["100.64.0.3"], "Online": true,
                "LastSeen": "0001-01-01T00:00:00Z", "ExitNodeOption": true, "ExitNode": d.exit == "nAttic"
            },
            "nodekey:c": {
                "ID": "nPixel", "HostName": "Pixel 9", "DNSName": "pixel-9.tail1234.ts.net.",
                "OS": "android", "UserID": 2, "TailscaleIPs": ["100.64.0.4"], "Online": true,
                "ExitNodeOption": false, "ExitNode": false
            }
        }
    })
}

fn prefs(d: &Daemon) -> Json {
    json!({
        "ControlURL": "https://controlplane.tailscale.com",
        "WantRunning": d.running,
        "ExitNodeID": d.exit,
        "ExitNodeAllowLANAccess": d.lan,
        "OperatorUser": std::env::var("USER").unwrap_or_default(),
    })
}

async fn respond(mut w: impl AsyncWriteExt + Unpin, code: u16, body: &str, chunked: bool) {
    let head = if chunked {
        format!("HTTP/1.1 {code} X\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\n\r\n")
    } else {
        format!(
            "HTTP/1.1 {code} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
            body.len()
        )
    };
    let _ = w.write_all(head.as_bytes()).await;
    if chunked {
        // in two chunks, to cross a boundary mid-value
        let (a, b) = body.split_at(body.len() / 2);
        for part in [a, b] {
            let _ = w
                .write_all(format!("{:x}\r\n{part}\r\n", part.len()).as_bytes())
                .await;
        }
        let _ = w.write_all(b"0\r\n\r\n").await;
    } else {
        let _ = w.write_all(body.as_bytes()).await;
    }
}

fn serve(listener: UnixListener, d: Arc<Mutex<Daemon>>, notes: broadcast::Sender<String>) {
    tokio::spawn(async move {
        let mut n = 0;
        while let Ok((stream, _)) = listener.accept().await {
            n += 1;
            let d = d.clone();
            let notes = notes.clone();
            let chunked = n % 2 == 0;
            tokio::spawn(async move {
                let (r, mut w) = stream.into_split();
                let mut r = BufReader::new(r);
                let mut line = String::new();
                if r.read_line(&mut line).await.unwrap_or(0) == 0 {
                    return;
                }
                let mut parts = line.split_whitespace();
                let (method, path) = (parts.next().unwrap().to_owned(), parts.next().unwrap().to_owned());
                let (mut length, mut host) = (0usize, String::new());
                loop {
                    let mut h = String::new();
                    r.read_line(&mut h).await.unwrap();
                    let h = h.trim_end();
                    if h.is_empty() {
                        break;
                    }
                    let (k, v) = h.split_once(':').unwrap();
                    match k.to_ascii_lowercase().as_str() {
                        "content-length" => length = v.trim().parse().unwrap(),
                        "host" => host = v.trim().to_owned(),
                        _ => {}
                    }
                }
                let mut body = vec![0; length];
                r.read_exact(&mut body).await.unwrap();
                let body = String::from_utf8(body).unwrap();
                if host != http::HOST {
                    return respond(w, 403, "invalid localapi request", false).await;
                }
                if path.starts_with("/localapi/v0/watch-ipn-bus") {
                    assert!(path.ends_with("mask=22"), "{path}");
                    let mut rx = notes.subscribe();
                    let _ = w
                        .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\n\r\n")
                        .await;
                    // The daemon's own state, as tailscaled's first note is. A fixed Running
                    // here showed a logged-out daemon as Running to a test that looked before
                    // the service re-read the status.
                    let first = {
                        let d = d.lock().unwrap();
                        let n = if !d.logged_in {
                            2
                        } else if d.running {
                            6
                        } else {
                            4
                        };
                        format!("{{\"State\":{n}}}\n")
                    };
                    let _ = w
                        .write_all(format!("{:x}\r\n{first}\r\n", first.len()).as_bytes())
                        .await;
                    while let Ok(note) = rx.recv().await {
                        let note = format!("{note}\n");
                        if w.write_all(format!("{:x}\r\n{note}\r\n", note.len()).as_bytes())
                            .await
                            .is_err()
                        {
                            return;
                        }
                    }
                    return;
                }
                let (code, reply) = {
                    let mut d = d.lock().unwrap();
                    d.log
                        .push(format!("{method} {path} {body}").trim_end().to_owned());
                    match (method.as_str(), path.as_str()) {
                        ("GET", "/localapi/v0/status") => (200, status(&d).to_string()),
                        ("GET", "/localapi/v0/prefs") => (200, prefs(&d).to_string()),
                        ("PATCH", "/localapi/v0/prefs") => {
                            let m: Json = serde_json::from_str(&body).unwrap();
                            if m["ExitNodeIDSet"] == json!(true) && m["ExitNodeID"] == json!("nThinkpad") {
                                (500, "node is not an exit node".to_string())
                            } else {
                                if m["WantRunningSet"] == json!(true) {
                                    d.running = m["WantRunning"].as_bool().unwrap();
                                }
                                if m["ExitNodeIDSet"] == json!(true) {
                                    d.exit = m["ExitNodeID"].as_str().unwrap().to_owned();
                                }
                                if m["ExitNodeAllowLANAccessSet"] == json!(true) {
                                    d.lan = m["ExitNodeAllowLANAccess"].as_bool().unwrap();
                                }
                                (200, prefs(&d).to_string())
                            }
                        }
                        ("POST", "/localapi/v0/login-interactive") => {
                            d.auth = "https://login.tailscale.com/a/xyz789".into();
                            let _ = notes
                                .send("{\"BrowseToURL\":\"https://login.tailscale.com/a/xyz789\"}".into());
                            (204, String::new())
                        }
                        _ => (404, "not found".to_string()),
                    }
                };
                respond(w, code, &reply, chunked).await;
            });
        }
    });
}

#[test]
fn reads_status_and_prefs() {
    let d = Daemon {
        running: true,
        logged_in: true,
        exit: "nAttic".into(),
        ..Daemon::default()
    };
    let mut st = State::default();
    read(&status(&d), &prefs(&d), "nobody-else", &mut st);
    assert_eq!(st.backend, Backend::Running);
    assert!(st.auth_url.is_none());
    assert_eq!(st.account, "cakes@example.com");
    assert_eq!(st.tailnet, "cakes@example.com");
    assert_eq!(st.me.as_ref().unwrap().dns_name, "universe.tail1234.ts.net");
    let names: Vec<&str> = st.peers.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(
        names,
        vec!["attic", "Pixel 9", "thinkpad"],
        "online first, then by name"
    );
    assert_eq!(st.exit_node_peer().unwrap().name, "attic");
    assert_eq!(st.exit_nodes().count(), 1);
    assert_eq!(st.peers[1].owner, "friend@example.com");
    assert_eq!(st.peers[0].owner, "", "the user's own machines name no owner");
    assert_eq!(st.peers[0].last_seen, "");
    assert_eq!(st.peers[2].last_seen, "2026-12-10T08:00:00Z");
    assert_eq!(st.key_expiry.as_deref(), Some("2027-06-01T00:00:00Z"));
    // SAFETY: getuid can't fail.
    if unsafe { libc::getuid() } != 0 {
        assert!(!st.can_change, "not the operator");
    }
    assert_eq!(patch(&Command::Login), None);
    assert_eq!(
        patch(&Command::SetExitNode(None)).unwrap()["ExitNodeID"],
        json!(""),
        "none clears the id"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn follows_tailscaled() {
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("tailscaled.sock");
    set_test_socket(sock.clone());
    let d = Arc::new(Mutex::new(Daemon::default()));
    let (notes, _) = broadcast::channel(8);
    // Bound on the services runtime, where the service connects from.
    {
        let (d, notes, sock) = (d.clone(), notes.clone(), sock.clone());
        crate::services::hub::runtime()
            .spawn(async move { serve(UnixListener::bind(&sock).unwrap(), d, notes) })
            .await
            .unwrap();
    }
    let t = Duration::from_secs(5);
    let h = Handle::<Tailscale>::get();

    // Not signed in: the login link is there to open.
    let s = h.wait_for(t, |s| s.status.is_ready()).await.expect("loaded");
    assert_eq!(s.backend, Backend::NeedsLogin);
    assert_eq!(
        s.auth_url.as_deref(),
        Some("https://login.tailscale.com/a/abc123")
    );

    // Log in: the new link arrives through the watched stream.
    h.send(Command::Login);
    assert!(
        h.wait_for(t, |s| s.auth_url.as_deref()
            == Some("https://login.tailscale.com/a/xyz789"))
            .await
            .is_some()
    );
    d.lock().unwrap().logged_in = true;

    h.send(Command::ToggleRunning);
    let s = h
        .wait_for(t, |s| s.want_running && s.connected())
        .await
        .expect("up");
    assert!(s.auth_url.is_none());

    h.send(Command::SetExitNode(Some("nAttic".into())));
    h.send(Command::SetAllowLan(true));
    let s = h
        .wait_for(t, |s| s.exit_node.as_deref() == Some("nAttic") && s.allow_lan)
        .await
        .expect("exit node set");
    assert!(s.exit_node_peer().unwrap().exit_node);

    // A refusal comes back as the error, and nothing changes.
    h.send(Command::SetExitNode(Some("nThinkpad".into())));
    let s = h
        .wait_for(t, |s| s.error.is_some() && !s.busy)
        .await
        .expect("refused");
    assert!(s.error.as_ref().unwrap().contains("not an exit node"));
    assert_eq!(s.exit_node.as_deref(), Some("nAttic"));

    h.send(Command::SetExitNode(None));
    h.send(Command::SetRunning(false));
    assert!(
        h.wait_for(t, |s| s.exit_node.is_none()
            && !s.want_running
            && s.backend == Backend::Stopped)
            .await
            .is_some()
    );

    let log = d.lock().unwrap().log.clone();
    let patches: Vec<&String> = log.iter().filter(|l| l.starts_with("PATCH")).collect();
    assert_eq!(patches.len(), 6, "{log:#?}");
    assert!(patches[0].contains("\"WantRunningSet\":true"));
    assert!(log.iter().any(|l| l == "POST /localapi/v0/login-interactive"));
}
