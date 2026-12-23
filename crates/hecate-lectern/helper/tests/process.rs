//! The helper as a process: it goes away with the document, it is replaced when it dies, and
//! nothing it says can hurt the engine, even when a file has taken it over.
//!
//! It needs the whole process for itself, because it counts children and changes the variable
//! that names the helper. The lying helpers are this program under another name.

mod common;

use std::io::Write;
use std::mem::MaybeUninit;
use std::os::fd::AsFd;
use std::time::{Duration, Instant};

use common::{Pdf, open, options};
use hecate_lectern_engine::proto::{Answer, Fault, Response, split};
use hecate_lectern_engine::{
    Dest, Document, Error, Info, Link, MAX_PAGES, Options, PageInfo, PageItems, Priority, RawChar, RawText,
    Rect, RenderRequest, Stop, Target,
};
use rustix::net::{SendAncillaryBuffer, SendAncillaryMessage, SendFlags, sendmsg};

const LIAR: &str = "liar-";

fn main() {
    let name = std::env::args_os()
        .next()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    if let Some((_, lie)) = name.rsplit('/').next().and_then(|n| n.split_once(LIAR)) {
        tell(lie);
        return;
    }
    let before = files();
    helpers_go_with_their_document();
    a_killed_helper_is_replaced();
    lies();
    until("descriptors are left behind", || files() == before);
    println!("process: ok");
}

fn children() -> Vec<i32> {
    let mut out = vec![];
    for task in std::fs::read_dir("/proc/self/task").unwrap().flatten() {
        // a thread may end while this looks
        let list = std::fs::read_to_string(task.path().join("children")).unwrap_or_default();
        out.extend(list.split_whitespace().map(|p| p.parse::<i32>().unwrap()));
    }
    out
}

/// Open descriptors.
fn files() -> usize {
    std::fs::read_dir("/proc/self/fd").unwrap().count()
}

fn document() -> Document {
    let mut pdf = Pdf::new();
    pdf.text_page("", &["one"]);
    pdf.text_page("", &["two"]);
    pdf.open()
}

fn until(what: &str, done: impl Fn() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < Duration::from_secs(10), "{what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn helpers_go_with_their_document() {
    let doc = document();
    for page in [0, 1].repeat(20) {
        doc.text(page, Priority::Now).wait().unwrap();
    }
    assert_eq!(children().len(), 1, "one thing after the other takes one helper");
    let thumbnail = doc.render(RenderRequest::new(0, (20, 30)), Priority::Idle);
    thumbnail.wait().unwrap();
    assert_eq!(
        children().len(),
        2,
        "one for the page on screen, one for the rest"
    );
    let clone = doc.clone();
    drop(doc);
    clone.text(0, Priority::Now).wait().unwrap();
    let late = clone.text(1, Priority::Now);
    drop(clone);
    // it may still have been answered
    assert!(matches!(late.wait(), Ok(_) | Err(Error::Closed)));
    until("helpers are left behind", || children().is_empty());
    // not a file at all: nothing is started
    assert_eq!(open(b"", options()).unwrap_err(), Error::NotPdf);
    until("helpers are left behind", || children().is_empty());
}

fn a_killed_helper_is_replaced() {
    let doc = document();
    for page in [0, 1, 0, 1] {
        doc.text(page, Priority::Now).wait().unwrap();
        for pid in children() {
            // SAFETY: a plain system call, on a child that was not waited for.
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
        assert_eq!(doc.text(page, Priority::Now).wait().unwrap().len(), 3);
    }
    drop(doc);
    until("helpers are left behind", || children().is_empty());
}

fn lies() {
    let dir = tempfile::tempdir().unwrap();
    // reads the page in every way with a helper that tells this lie
    let with = |lie: &str| {
        let path = dir.path().join(format!("{LIAR}{lie}"));
        std::os::unix::fs::symlink(std::env::current_exe().unwrap(), &path).unwrap();
        let mut options = Options::default();
        options.limits.page = Duration::from_millis(400);
        options.limits.open = Duration::from_millis(400);
        common::options();
        // SAFETY: every document is closed and its threads are done, so nobody reads it.
        unsafe { std::env::set_var("HECATE_LECTERN_HELPER", &path) };
        let started = Instant::now();
        let result = open(b"whatever", options);
        assert!(started.elapsed() < Duration::from_secs(5), "{lie}");
        result
    };
    let done = |doc: Document| {
        drop(doc);
        until("helpers are left behind", || children().is_empty());
    };
    let crashed = Error::Stopped(Stop::Crashed);
    assert!(matches!(with("gone").unwrap_err(), Error::Helper(_)));
    assert_eq!(with("unlocked").unwrap_err(), Error::Helper("no seccomp".into()));
    for lie in ["noise", "endless", "other-id", "other-answer", "half"] {
        assert_eq!(with(lie).unwrap_err(), crashed, "{lie}");
    }
    assert_eq!(with("stalls").unwrap_err(), Error::Stopped(Stop::TooSlow));

    let doc = with("wild").unwrap();
    assert_eq!(doc.page_count(), MAX_PAGES);
    assert_eq!(doc.info().title.as_deref(), Some("a b"));
    let size = &doc.sizes(0..1).wait().unwrap()[0];
    assert_eq!((size.width, size.height), (612.0, 792.0));
    // fewer sizes than were asked for
    assert_eq!(doc.sizes(0..2).wait().unwrap_err(), crashed);
    let text = doc.text(0, Priority::Now).wait().unwrap();
    assert_eq!((text.len(), text.rects(0..9)), (2, vec![]));
    assert_eq!((text.char_at(1.0, 1.0), text.position_at(1.0, 1.0)), (None, None));
    let items = doc.items(0, Priority::Now).wait().unwrap();
    assert_eq!((items.links.len(), items.images.len()), (1, 0));
    assert_eq!(items.links[0].target, Target::Nowhere);
    let place = doc.locate(Dest::from_file(0, None, None, None)).wait().unwrap();
    assert_eq!((place.x, place.y), (None, Some(14_400.0)));
    // says it drew, and drew nothing
    let image = doc
        .render(RenderRequest::new(0, (5, 5)), Priority::Now)
        .wait()
        .unwrap();
    assert_eq!(image.pixels.len(), 100);
    done(doc);

    // descriptors that come along are not taken in
    let doc = with("gives-files").unwrap();
    let with_document = files();
    for _ in 0..20 {
        doc.text(0, Priority::Now).wait().unwrap();
    }
    assert_eq!(files(), with_document);
    done(doc);
}

/// The other side: a helper that locks nothing down and says what it likes.
fn tell(lie: &str) {
    if lie == "gone" {
        return;
    }
    let mut raw = std::fs::File::from(std::io::stdin().as_fd().try_clone_to_owned().unwrap());
    let (sender, mut receiver) = split(raw.try_clone().unwrap().into()).unwrap();
    let mut first = true;
    while let Ok((ask, _)) = receiver.request() {
        let say = |id, response| {
            sender
                .answer(&Answer {
                    id,
                    result: Ok(response),
                })
                .unwrap()
        };
        if first {
            first = false;
            let result = if lie == "unlocked" {
                Err(Fault::Sandbox("no\nseccomp".into()))
            } else {
                Ok(Response::Ready)
            };
            sender.answer(&Answer { id: ask.id, result }).unwrap();
            continue;
        }
        let raw = &mut raw;
        match lie {
            "noise" => raw
                .write_all(&[9, 0, 0, 0, 255, 255, 255, 255, 255, 255, 255, 255, 255])
                .unwrap(),
            "endless" => raw.write_all(&[0xff; 64]).unwrap(),
            "other-id" => say(
                ask.id + 1,
                Response::Opened(Info {
                    pages: 1,
                    ..Info::default()
                }),
            ),
            "other-answer" => say(ask.id, Response::Rendered),
            "half" => {
                raw.write_all(&[100, 0, 0, 0, 1, 2, 3]).unwrap();
                return;
            }
            "stalls" => {
                raw.write_all(&[100, 0, 0, 0, 1, 2, 3]).unwrap();
                std::thread::sleep(Duration::from_secs(60));
            }
            _ => {
                let response = wild(&ask.request);
                if lie == "gives-files" && matches!(response, Response::Text(_)) {
                    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
                    let mut control = SendAncillaryBuffer::new(&mut space);
                    let stdin = std::io::stdin();
                    let fds = [stdin.as_fd()];
                    control.push(SendAncillaryMessage::ScmRights(&fds));
                    // the first byte of the answer's length brings the descriptor
                    let answer = postcard::to_stdvec(&Answer {
                        id: ask.id,
                        result: Ok(response),
                    })
                    .unwrap();
                    let mut frame = u32::try_from(answer.len()).unwrap().to_le_bytes().to_vec();
                    frame.extend(answer);
                    let sent = sendmsg(
                        &*raw,
                        &[std::io::IoSlice::new(&frame)],
                        &mut control,
                        SendFlags::empty(),
                    );
                    assert_eq!(sent.unwrap(), frame.len());
                } else {
                    say(ask.id, response);
                }
            }
        }
    }
}

fn wild(request: &hecate_lectern_engine::proto::Request) -> Response {
    use hecate_lectern_engine::proto::Request;
    let nowhere = Rect::new(f32::NAN, f32::INFINITY, 1.0, 1.0);
    match request {
        Request::Open { .. } => Response::Opened(Info {
            pages: u32::MAX,
            title: Some("a\n\u{202e}b".into()),
            ..Info::default()
        }),
        Request::Sizes { .. } => Response::Sizes(vec![PageInfo {
            width: f32::NAN,
            height: -1.0,
            label: None,
        }]),
        Request::Text { .. } => {
            let char = RawChar {
                code: u32::MAX,
                rect: nowhere,
                hyphen: false,
            };
            Response::Text(RawText {
                chars: vec![char; 2],
                cut: false,
            })
        }
        Request::Items { .. } => {
            let link = |rect| Link {
                rects: vec![rect],
                target: Target::Page(Dest::from_file(u32::MAX, None, None, None)),
            };
            let links = vec![link(nowhere), link(Rect::new(5.0, 5.0, 1.0, 1.0))];
            Response::Items(PageItems {
                links,
                images: vec![nowhere],
                fonts: vec![],
            })
        }
        Request::Locate(_) => Response::Located {
            x: Some(f32::NAN),
            y: Some(1e30),
        },
        _ => Response::Rendered,
    }
}
