//! Works off the engine's requests, one after the other, until the engine hangs up.

use std::cell::Cell;
use std::io;
use std::os::fd::OwnedFd;
use std::time::{Duration, Instant};

use hecate_lectern_engine::RenderRequest;
use hecate_lectern_engine::proto::{Answer, Fault, Receiver, Request, Response, Sender, split};

use crate::form::Copy;
use crate::pdf::{Canvas, Library, Pdf};
use crate::sandbox::lock_down;

/// How often a running drawing looks whether it is still wanted.
const LOOK: Duration = Duration::from_millis(3);

pub fn serve(socket: OwnedFd) -> io::Result<()> {
    let (sender, mut receiver) = split(socket)?;
    let Ok((ask, Some(document))) = receiver.request() else {
        return Err(io::Error::other("the engine said nothing"));
    };
    let Request::Init {
        fonts,
        memory,
        max_pixels,
    } = ask.request
    else {
        return Err(io::Error::other("the engine began with something else"));
    };
    let library = Library::start(&fonts);
    // from here on the process can be handed to the file
    let result = lock_down(&fonts, memory)
        .map(|()| Response::Ready)
        .map_err(Fault::Sandbox);
    let locked = result.is_ok();
    sender.answer(&Answer { id: ask.id, result })?;
    if !locked {
        return Ok(());
    }

    let mut document = Some(document);
    let mut pdf: Option<Pdf> = None;
    let mut copy = Copy::default();
    while let Ok((ask, fd)) = receiver.request() {
        let id = ask.id;
        let result = match (ask.request, &mut pdf) {
            // it came too late, the answer is on its way
            (Request::Cancel, _) => continue,
            (Request::Open { password }, None) => match document.take() {
                Some(file) => Pdf::open(&library, file.into(), password).map(|(opened, info)| {
                    pdf = Some(opened);
                    Response::Opened(info)
                }),
                None => Err(Fault::NotPdf),
            },
            (Request::Sizes { from, count }, Some(pdf)) => pdf.sizes(from, count).map(Response::Sizes),
            (Request::Outline, Some(pdf)) => Ok(Response::Outline(pdf.outline())),
            (Request::Items { page }, Some(pdf)) => pdf.items(page).map(Response::Items),
            (Request::Text { page }, Some(pdf)) => pdf.text(page).map(Response::Text),
            (Request::Locate(dest), Some(pdf)) => pdf.locate(&dest).map(|(x, y)| Response::Located { x, y }),
            (Request::Render(request), Some(pdf)) => {
                draw(pdf, &request, fd, max_pixels, &mut receiver, id).map(|()| Response::Rendered)
            }
            (Request::Fields { page }, Some(pdf)) => pdf.fields(page).map(Response::Fields),
            (Request::Fill { page, field, fill }, Some(pdf)) => {
                pdf.fill(page, field, &fill).map(|()| Response::Filled)
            }
            (Request::Mark(marks), Some(pdf)) => pdf.mark(&marks).map(|()| Response::Marked),
            (Request::Save { anew }, Some(pdf)) => pdf.save(anew).map(|saved| {
                copy = saved;
                let (same, more) = copy.lengths();
                Response::Saved { same, more }
            }),
            (Request::Take { from, length }, Some(_)) => fd
                .and_then(|memory| Canvas::map(memory, length.div_ceil(4), 1).ok())
                .ok_or(Fault::TooLarge)
                .and_then(|mut canvas| copy.take(from, length, &mut canvas))
                .map(|()| Response::Rendered),
            (Request::Init { .. } | Request::Open { .. }, _) | (_, None) => {
                return Err(io::Error::other("the engine asked out of order"));
            }
        };
        answer(&sender, Answer { id, result })?;
    }
    Ok(())
}

fn answer(sender: &Sender, answer: Answer) -> io::Result<()> {
    sender.answer(&answer)
}

fn draw(
    pdf: &mut Pdf,
    request: &RenderRequest,
    memory: Option<OwnedFd>,
    max_pixels: u32,
    receiver: &mut Receiver,
    id: u32,
) -> Result<(), Fault> {
    let (width, height) = request.area.map_or(request.size, |a| (a.width, a.height));
    if u64::from(width) * u64::from(height) > u64::from(max_pixels) {
        return Err(Fault::TooLarge);
    }
    let mut canvas = memory
        .and_then(|m| Canvas::map(m, width, height).ok())
        .ok_or(Fault::TooLarge)?;
    let looked = Cell::new(Instant::now());
    let receiver = std::cell::RefCell::new(receiver);
    pdf.draw(
        request,
        &mut canvas,
        // something came in: pause and read it
        &|| {
            if looked.get().elapsed() < LOOK {
                return false;
            }
            looked.set(Instant::now());
            receiver.borrow().has_message()
        },
        &mut || match receiver.borrow_mut().request() {
            Ok((ask, _)) => ask.id == id && matches!(ask.request, Request::Cancel),
            // the engine is gone
            Err(_) => std::process::exit(0),
        },
    )
}
