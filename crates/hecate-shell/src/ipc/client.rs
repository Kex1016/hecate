//! `hecate-shell msg`: one call to the running shell, as `qs ipc call` was.
//!
//! A call nothing answers (`not_mine`, or no shell running) is an error with exit code 1.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

use super::{Call, Request, Response};

/// Send one request to the running native shell. `None`: no shell listens.
pub fn request(request: &Request) -> Option<Result<Response, String>> {
    let path = super::socket_path();
    let stream = UnixStream::connect(&path).ok()?;
    Some(exchange(stream, request))
}

/// How long to wait for the answer. A panel answers at once, and the limit only guards against
/// a hung shell. Some calls answer when something happens, and the target table says which.
fn limit(request: &Request) -> Option<Duration> {
    let late = match request {
        Request::Call(c) => super::targets::target(&c.target)
            .and_then(|t| t.function(&c.function))
            .is_some_and(|f| f.late),
        _ => false,
    };
    (!late).then_some(Duration::from_secs(10))
}

fn exchange(mut stream: UnixStream, request: &Request) -> Result<Response, String> {
    let _ = stream.set_read_timeout(limit(request));
    let mut line = serde_json::to_string(request).map_err(|e| e.to_string())?;
    line.push('\n');
    stream.write_all(line.as_bytes()).map_err(|e| e.to_string())?;
    let mut reply = String::new();
    BufReader::new(&stream)
        .read_line(&mut reply)
        .map_err(|e| format!("no answer from the shell: {e}"))?;
    serde_json::from_str(&reply).map_err(|e| format!("bad answer from the shell: {e}"))
}

/// `hecate-shell msg <target> <function> [args...]`. Returns the exit code.
pub fn msg(call: Call) -> i32 {
    match request(&Request::Call(call.clone())) {
        Some(Ok(Response::Ok(value))) => {
            if let Some(v) = value {
                println!("{v}");
            }
            0
        }
        Some(Ok(Response::Error(e))) => {
            eprintln!("hecate-shell msg: {e}");
            1
        }
        Some(Ok(Response::NotMine)) => {
            eprintln!(
                "hecate-shell msg: nothing answers {}.{}",
                call.target, call.function
            );
            1
        }
        None => {
            eprintln!(
                "hecate-shell msg: no shell at {} (is hecate-shell running?)",
                super::socket_path().display()
            );
            1
        }
        Some(Ok(other)) => {
            eprintln!("hecate-shell msg: unexpected answer {other:?}");
            1
        }
        Some(Err(e)) => {
            eprintln!("hecate-shell msg: {e}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_that_answers_late_has_no_limit() {
        let waits = |target, function| limit(&Request::Call(Call::new(target, function, &[]))).is_none();
        assert!(waits("gamepad", "waitMode"));
        assert!(waits("portal", "ask"));
        assert!(!waits("gamepad", "state"));
        assert!(!waits("nothing", "here"));
    }
}
