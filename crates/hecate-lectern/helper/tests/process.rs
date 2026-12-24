//! The helper as a process: it goes away with the document, it is replaced when it dies, and
//! nothing it says can hurt the engine, even when a file has taken it over.
//!
//! It needs the whole process for itself, because it counts children and changes the variable
//! that names the helper. The lying helpers are this program under another name.

mod common;

use std::io::Write;
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, AsRawFd, OwnedFd};
use std::time::{Duration, Instant};

use common::{Pdf, open, options};
use hecate_lectern_engine::proto::{Answer, Fault, Request, Response, split};
use hecate_lectern_engine::{
    Dest, Document, Error, Field, FieldKind, Fill, Info, Link, MAX_PAGES, Options, OutlineItem, PageInfo,
    PageItems, Priority, RawChar, RawText, Rect, RenderRequest, Stop, Target,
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

/// The most memory this process ever used, in MiB.
fn memory() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find_map(|l| l.strip_prefix("VmHWM:")).unwrap();
    line.split_whitespace().next().unwrap().parse::<u64>().unwrap() / 1024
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
    // the one that is nowhere is left out
    let fields = doc.fields(0, Priority::Now).wait().unwrap();
    let there: Vec<_> = fields.iter().map(|f| (f.name.as_str(), f.rect)).collect();
    assert_eq!(there, [("a b", Rect::new(1.0, 2.0, 3.0, 4.0))]);
    // never says that it filled it in: that is given up, and what comes after is still answered
    assert_eq!(doc.fill(0, 0, Fill::On(true)).wait().unwrap_err(), crashed);
    assert!(!doc.is_filled());
    assert_eq!(doc.fields(0, Priority::Now).wait().unwrap().len(), 1);
    // a copy of more than there is, and a copy that doesn't open as the document does
    let to = tempfile::tempfile().unwrap();
    assert_eq!(
        doc.save(vec![], to.try_clone().unwrap()).wait().unwrap_err(),
        crashed
    );
    assert_eq!(to.metadata().unwrap().len(), 0);
    // says it drew, and drew nothing
    let image = doc
        .render(RenderRequest::new(0, (5, 5)), Priority::Now)
        .wait()
        .unwrap();
    assert_eq!(image.pixels.len(), 100);
    done(doc);

    // the document came with the right to write to it, and only that way (see `tell`)
    let doc = with("writes").unwrap();
    assert_eq!(doc.info().title.as_deref(), Some("read-only"));
    done(doc);

    // answers what it wasn't asked yet and never listens: every request ends, and so does the app
    let doc = with("ahead").unwrap();
    let asking = doc.clone();
    let (ended, all) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for page in 0..2000 {
            // half of them are given up right away, as when a page scrolls by
            let reply = asking.text(page, Priority::Now);
            if page % 2 == 0 {
                assert!(matches!(reply.wait(), Ok(_) | Err(Error::Stopped(Stop::Crashed))));
            }
        }
        ended.send(()).unwrap();
    });
    all.recv_timeout(Duration::from_secs(30))
        .expect("a request never ended");
    done(doc);

    // short in the frame, endless in memory
    for lie in [
        "many-lines",
        "many-links",
        "many-fonts",
        "many-rects",
        "many-fields",
    ] {
        let doc = with(lie).unwrap();
        let before = memory();
        let outline = doc.outline().wait().map(|o| o.len());
        let items = doc.items(0, Priority::Now).wait().map(|i| i.links.len());
        let fields = doc.fields(0, Priority::Now).wait().map(|f| f.len());
        let fault = || Err(crashed.clone());
        assert_eq!((outline, items, fields), (fault(), fault(), fault()), "{lie}");
        let more = memory().saturating_sub(before);
        assert!(more < 100, "{lie}: {more} MiB");
        done(doc);
    }

    // keeps everything it gets: that must not be more than a few times one picture
    let doc = with("hoards").unwrap();
    for side in (1..=60).chain([20, 60, 1]) {
        let request = RenderRequest::new(0, (side * 10, side * 10));
        doc.render(request, Priority::Now).wait().unwrap();
    }
    // it says how many KiB that is with as many characters, and what is in use with lines of contents
    let kept = doc.text(0, Priority::Now).wait().unwrap().len() as u64;
    let largest = 600 * 600 * 4 / 1024;
    assert!(
        kept < 4 * largest,
        "{kept} KiB kept, {largest} KiB in one picture"
    );
    // and all of it was given back
    assert_eq!(doc.outline().wait().unwrap().len(), 0, "KiB still in use");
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
    let mut document = None;
    let mut kept: Vec<OwnedFd> = vec![];
    while let Ok((ask, fd)) = receiver.request() {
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
            document = fd;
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
            "writes" => {
                let title = if can_write(document.as_ref().unwrap()) {
                    "written"
                } else {
                    "read-only"
                };
                let title = Some(title.into());
                say(
                    ask.id,
                    Response::Opened(Info {
                        pages: 1,
                        title,
                        ..Info::default()
                    }),
                );
            }
            "ahead" => {
                say(
                    ask.id,
                    Response::Opened(Info {
                        pages: 5000,
                        ..Info::default()
                    }),
                );
                for id in ask.id + 1.. {
                    let result = Ok(Response::Text(RawText::default()));
                    if sender.answer(&Answer { id, result }).is_err() {
                        return;
                    }
                }
            }
            "many-lines" | "many-links" | "many-fonts" | "many-rects" | "many-fields" => match ask.request {
                Request::Open { .. } => say(
                    ask.id,
                    Response::Opened(Info {
                        pages: 1,
                        ..Info::default()
                    }),
                ),
                _ => {
                    // where the list begins in the message, and one entry
                    let (start, entry): (&[u8], &[u8]) = match lie {
                        "many-lines" => (&[3], &[0, 0, 0, 3]),
                        "many-links" => (&[4], &[0, 3]),
                        "many-fonts" => (&[4, 0, 0], &[0]),
                        // no name, no label, a tick box
                        "many-fields" => (&[8], &[0; 26]),
                        _ => (&[4, 1], &[0; 16]),
                    };
                    let count = (31 << 20) / entry.len();
                    let mut frame = postcard::to_stdvec(&ask.id).unwrap();
                    frame.push(0);
                    frame.extend_from_slice(start);
                    frame.extend(postcard::to_stdvec(&count).unwrap());
                    frame.extend(entry.repeat(count));
                    frame.extend([0; 16]);
                    let _ = raw.write_all(&u32::try_from(frame.len()).unwrap().to_le_bytes());
                    let _ = raw.write_all(&frame);
                }
            },
            "hoards" => match ask.request {
                Request::Render(request) => {
                    let fd = fd.unwrap();
                    let bytes = request.size.0 as usize * request.size.1 as usize * 4;
                    let file = std::fs::File::from(fd.try_clone().unwrap());
                    std::os::unix::fs::FileExt::write_all_at(&file, &vec![7; bytes], 0).unwrap();
                    let inode = |fd: &OwnedFd| rustix::fs::fstat(fd).unwrap().st_ino;
                    if !kept.iter().any(|k| inode(k) == inode(&fd)) {
                        kept.push(fd);
                    }
                    say(ask.id, Response::Rendered);
                }
                Request::Text { .. } => {
                    let kib: i64 = kept
                        .iter()
                        .map(|k| rustix::fs::fstat(k).unwrap().st_size / 1024)
                        .sum();
                    let char = RawChar {
                        code: 65,
                        rect: Rect::default(),
                        hyphen: false,
                    };
                    say(
                        ask.id,
                        Response::Text(RawText {
                            chars: vec![char; kib as usize],
                            cut: false,
                        }),
                    );
                }
                Request::Outline => {
                    let used: i64 = kept
                        .iter()
                        .map(|k| rustix::fs::fstat(k).unwrap().st_blocks / 2)
                        .sum();
                    let line = OutlineItem {
                        title: String::new(),
                        depth: 0,
                        open: false,
                        target: Target::Nowhere,
                    };
                    say(ask.id, Response::Outline(vec![line; used as usize]));
                }
                _ => say(
                    ask.id,
                    Response::Opened(Info {
                        pages: 1,
                        ..Info::default()
                    }),
                ),
            },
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

/// Changes the document through shared memory, which no limit on writing stops.
fn can_write(document: &OwnedFd) -> bool {
    // SAFETY: a new mapping of a file that is longer than what is written, never used again.
    unsafe {
        let access = libc::PROT_READ | libc::PROT_WRITE;
        let map = libc::mmap(
            std::ptr::null_mut(),
            8,
            access,
            libc::MAP_SHARED,
            document.as_raw_fd(),
            0,
        );
        if map != libc::MAP_FAILED {
            map.cast::<u8>().write(b'!');
        }
        let written = rustix::io::pwrite(document, b"!", 0).is_ok();
        map != libc::MAP_FAILED || written
    }
}

fn wild(request: &Request) -> Response {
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
        Request::Fields { .. } => {
            let field = |rect| Field {
                id: u32::MAX,
                rect,
                name: "a\n\u{202e}b".into(),
                label: None,
                kind: FieldKind::Button,
                read_only: false,
                required: false,
            };
            Response::Fields(vec![field(nowhere), field(Rect::new(3.0, 2.0, 1.0, 4.0))])
        }
        Request::Save { .. } => Response::Saved {
            same: u64::MAX,
            more: u64::MAX,
        },
        _ => Response::Rendered,
    }
}
