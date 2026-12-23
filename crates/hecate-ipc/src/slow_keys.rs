//! How long slow keys hold a press back, for programs that ask questions.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use crate::{Request, SOCKET_ENV};

/// The longest wait for hecate's answer.
const TIMEOUT: Duration = Duration::from_millis(100);

/// How long a key is held before hecate hands it on: zero without slow keys, and where hecate
/// isn't running or doesn't answer.
///
/// A question that ignores keys for a moment after it came up waits this much longer: a key
/// that went down before it arrives that much later. Asks hecate, so call it when a question
/// comes up, not for every key.
pub fn slow_keys_delay() -> Duration {
    std::env::var_os(SOCKET_ENV)
        .and_then(|path| ask(Path::new(&path)))
        .unwrap_or_default()
}

fn ask(socket: &Path) -> Option<Duration> {
    let mut stream = UnixStream::connect(socket).ok()?;
    stream.set_read_timeout(Some(TIMEOUT)).ok()?;
    stream.set_write_timeout(Some(TIMEOUT)).ok()?;
    let path = "accessibility.slow_keys".into();
    let mut line = serde_json::to_string(&Request::Get { path }).ok()?;
    line.push('\n');
    stream.write_all(line.as_bytes()).ok()?;
    let mut answer = String::new();
    BufReader::new(stream).read_line(&mut answer).ok()?;
    delay(&answer)
}

fn delay(answer: &str) -> Option<Duration> {
    let answer: serde_json::Value = serde_json::from_str(answer).ok()?;
    let slow = &answer["ok"];
    let ms = slow["delay_ms"].as_u64()?;
    // hecate holds no key longer than two seconds, whatever its config says.
    (slow["enable"] == true).then(|| Duration::from_millis(ms.min(2000)))
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixListener;

    use super::*;

    #[test]
    fn hecate_is_asked() {
        let dir = std::env::temp_dir().join(format!("hecate-ipc-slow-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("socket");
        assert_eq!(ask(&path), None, "no hecate");
        let listener = UnixListener::bind(&path).unwrap();
        let hecate = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut line = String::new();
            BufReader::new(&stream).read_line(&mut line).unwrap();
            stream
                .write_all(b"{\"ok\":{\"enable\":true,\"delay_ms\":700}}\n")
                .unwrap();
            line
        });
        assert_eq!(ask(&path), Some(Duration::from_millis(700)));
        let asked: Request = serde_json::from_str(&hecate.join().unwrap()).unwrap();
        assert_eq!(
            asked,
            Request::Get {
                path: "accessibility.slow_keys".into()
            }
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn off_or_unknown_is_no_delay() {
        assert_eq!(delay(r#"{"ok":{"enable":false,"delay_ms":700}}"#), None);
        assert_eq!(delay(r#"{"error":"no config value"}"#), None);
        let long = delay(r#"{"ok":{"enable":true,"delay_ms":9000}}"#);
        assert_eq!(long, Some(Duration::from_millis(2000)));
    }
}
