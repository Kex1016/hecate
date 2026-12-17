//! The Wayland side: an `ext-data-control-v1` client (the compositor serves it to the shell
//! the way it serves the wlr one), the pipes selections are read through, and the source the
//! service becomes when an entry is put back.

use std::collections::HashMap;
use std::io::Write;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::Arc;
use std::time::Duration;

use tokio::io::AsyncReadExt;
use wayland_client::globals::GlobalListContents;
use wayland_client::protocol::{wl_registry, wl_seat};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, delegate_noop, event_created_child};
use wayland_protocols::ext::data_control::v1::client::{
    ext_data_control_device_v1 as device, ext_data_control_manager_v1 as manager,
    ext_data_control_offer_v1 as offer, ext_data_control_source_v1 as source,
};

pub use device::ExtDataControlDeviceV1 as Device;
pub use manager::ExtDataControlManagerV1 as Manager;
pub use offer::ExtDataControlOfferV1 as Offer;
pub use source::ExtDataControlSourceV1 as Source;

/// Offered by every source this service makes, so its own selection is recognised when the
/// compositor tells every data-control client about it.
pub const OWN_MARKER: &str = "application/x-hecate-clipboard";

/// A selection that arrived: the offer and the types it lists.
pub struct Selected {
    pub offer: Offer,
    pub mimes: Vec<String>,
}

/// What the Wayland events change.
#[derive(Default)]
pub struct Wl {
    /// Offers announced but not yet made the selection, with their types so far.
    offers: HashMap<wayland_client::backend::ObjectId, Vec<String>>,
    /// The newest selection event not taken yet. `Some(None)` is a cleared selection.
    pub selection: Option<Option<Selected>>,
    /// What our own source serves, by type.
    pub payload: Vec<(String, Arc<Vec<u8>>)>,
    /// The source was replaced by another client's selection.
    pub source_cancelled: bool,
    /// The seat or the device went away.
    pub finished: bool,
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Wl {
    fn event(
        _: &mut Wl,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Wl>,
    ) {
    }
}

delegate_noop!(Wl: ignore wl_seat::WlSeat);
delegate_noop!(Wl: Manager);

impl Dispatch<Device, ()> for Wl {
    fn event(wl: &mut Wl, _: &Device, event: device::Event, _: &(), _: &Connection, _: &QueueHandle<Wl>) {
        match event {
            device::Event::DataOffer { id } => {
                wl.offers.insert(id.id(), Vec::new());
            }
            device::Event::Selection { id } => {
                // A selection not read yet is replaced: its offer is no use any more.
                if let Some(Some(old)) = wl.selection.take() {
                    old.offer.destroy();
                }
                wl.selection = Some(id.map(|offer| {
                    let mimes = wl.offers.remove(&offer.id()).unwrap_or_default();
                    Selected { offer, mimes }
                }));
            }
            // Primary selection isn't kept.
            device::Event::PrimarySelection { id: Some(offer) } => {
                wl.offers.remove(&offer.id());
                offer.destroy();
            }
            device::Event::Finished => wl.finished = true,
            _ => {}
        }
    }

    event_created_child!(Wl, Device, [
        device::EVT_DATA_OFFER_OPCODE => (Offer, ()),
    ]);
}

impl Dispatch<Offer, ()> for Wl {
    fn event(wl: &mut Wl, offer: &Offer, event: offer::Event, _: &(), _: &Connection, _: &QueueHandle<Wl>) {
        if let offer::Event::Offer { mime_type } = event {
            wl.offers.entry(offer.id()).or_default().push(mime_type);
        }
    }
}

impl Dispatch<Source, ()> for Wl {
    fn event(
        wl: &mut Wl,
        source: &Source,
        event: source::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Wl>,
    ) {
        match event {
            source::Event::Send { mime_type, fd } => {
                let bytes = wl
                    .payload
                    .iter()
                    .find(|(m, _)| m.eq_ignore_ascii_case(&mime_type))
                    .map(|(_, b)| b.clone());
                if let Some(bytes) = bytes {
                    std::thread::spawn(move || write_all(fd, &bytes));
                }
            }
            source::Event::Cancelled => {
                wl.source_cancelled = true;
                source.destroy();
            }
            _ => {}
        }
    }
}

/// A pipe: (read end, write end), both close-on-exec.
pub fn pipe() -> std::io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [0i32; 2];
    // SAFETY: `fds` has room for the two descriptors pipe2 writes.
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: pipe2 just returned these, and nothing else owns them.
    Ok(unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) })
}

#[derive(Debug, PartialEq, Eq)]
pub enum ReadError {
    TooBig,
    Timeout,
    Io(String),
}

/// Read a source's data from the read end of a pipe: at most `cap` bytes, `timeout` for the
/// whole read.
pub async fn read_all(fd: OwnedFd, cap: usize, timeout: Duration) -> Result<Vec<u8>, ReadError> {
    let mut rx =
        tokio::net::unix::pipe::Receiver::from_owned_fd(fd).map_err(|e| ReadError::Io(e.to_string()))?;
    let work = async {
        let mut out = Vec::new();
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = rx
                .read(&mut buf)
                .await
                .map_err(|e| ReadError::Io(e.to_string()))?;
            if n == 0 {
                return Ok(out);
            }
            if out.len() + n > cap {
                return Err(ReadError::TooBig);
            }
            out.extend_from_slice(&buf[..n]);
        }
    };
    tokio::time::timeout(timeout, work)
        .await
        .unwrap_or(Err(ReadError::Timeout))
}

/// Write everything to a source's pipe on a thread of its own, giving up after 5 s without
/// the reader taking anything (a reader that never reads would hold the thread for ever).
fn write_all(fd: OwnedFd, bytes: &[u8]) {
    // SAFETY: fcntl on a descriptor we own.
    unsafe {
        let flags = libc::fcntl(fd.as_raw_fd(), libc::F_GETFL);
        libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK);
    }
    let mut file = std::fs::File::from(fd);
    let mut rest = bytes;
    while !rest.is_empty() {
        match file.write(rest) {
            Ok(0) => return,
            Ok(n) => rest = &rest[n..],
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                let mut p = libc::pollfd {
                    fd: file.as_raw_fd(),
                    events: libc::POLLOUT,
                    revents: 0,
                };
                // SAFETY: one valid pollfd.
                if unsafe { libc::poll(&mut p, 1, 5000) } <= 0 {
                    return;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return,
        }
    }
}
