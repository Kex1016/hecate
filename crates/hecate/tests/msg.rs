//! `hecate msg` as a program: how it ends when whoever reads its output is done.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixListener;
use std::process::{Command, Stdio};

/// `hecate msg event-stream | head -1`: the reader takes one line and closes the pipe.
#[test]
fn an_event_stream_ends_quietly_when_its_reader_is_done() {
    let path = std::env::temp_dir().join(format!("hecate-msg-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).unwrap();
    let server = std::thread::spawn(move || {
        let (mut client, _) = listener.accept().unwrap();
        let mut request = String::new();
        BufReader::new(client.try_clone().unwrap())
            .read_line(&mut request)
            .unwrap();
        client.write_all(b"{\"ok\":{}}\n").unwrap();
        // events until the client is gone
        while client.write_all(b"{\"CapsLockChanged\":{\"on\":true}}\n").is_ok() {}
        request
    });

    let mut child = Command::new(env!("CARGO_BIN_EXE_hecate"))
        .args(["msg", "event-stream"])
        .env("HECATE_SOCKET", &path)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    out.read_line(&mut line).unwrap();
    assert_eq!(line, "{\"CapsLockChanged\":{\"on\":true}}\n");
    drop(out);

    let _ = std::fs::remove_file(&path);
    let status = child.wait().unwrap();
    let mut said = String::new();
    child.stderr.take().unwrap().read_to_string(&mut said).unwrap();
    assert_eq!((status.code(), said.as_str()), (Some(0), ""));
    assert_eq!(server.join().unwrap(), "\"event_stream\"\n");
}
