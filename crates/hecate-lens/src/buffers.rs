//! Buffers the compositor copies into: memfds (shm) and GBM buffer objects (DMA-BUF).

use std::fs::File;
use std::os::fd::OwnedFd;
use std::os::unix::fs::FileExt;
use std::path::PathBuf;

use crate::format::{MOD_INVALID, MOD_LINEAR};

/// An anonymous shared-memory file of `size` bytes.
pub fn memfd(name: &str, size: usize) -> std::io::Result<OwnedFd> {
    let fd = rustix::fs::memfd_create(
        name,
        rustix::fs::MemfdFlags::CLOEXEC | rustix::fs::MemfdFlags::ALLOW_SEALING,
    )?;
    rustix::fs::ftruncate(&fd, size as u64)?;
    Ok(fd)
}

/// A read-only map of the first `len` bytes of a memfd.
pub struct Map {
    ptr: *mut std::ffi::c_void,
    len: usize,
}

impl Map {
    pub fn new(fd: &OwnedFd, len: usize) -> std::io::Result<Map> {
        // SAFETY: a fresh shared read-only mapping of a file we own; unmapped on drop.
        let ptr = unsafe {
            rustix::mm::mmap(
                std::ptr::null_mut(),
                len,
                rustix::mm::ProtFlags::READ,
                rustix::mm::MapFlags::SHARED,
                fd,
                0,
            )?
        };
        Ok(Map { ptr, len })
    }

    pub fn bytes(&self) -> &[u8] {
        // SAFETY: `len` mapped bytes, alive as long as `self`.
        unsafe { std::slice::from_raw_parts(self.ptr as *const u8, self.len) }
    }
}

impl Drop for Map {
    fn drop(&mut self) {
        // SAFETY: our own mapping.
        unsafe {
            let _ = rustix::mm::munmap(self.ptr, self.len);
        }
    }
}

/// Read `len` bytes at offset 0 of a memfd.
pub fn read_memfd(fd: &OwnedFd, len: usize) -> std::io::Result<Vec<u8>> {
    let f = File::from(fd.try_clone()?);
    let mut v = vec![0u8; len];
    f.read_exact_at(&mut v, 0)?;
    Ok(v)
}

/// The render node for a DRM device number the compositor names (it may name the primary
/// node; a client allocates on the render node, which needs no DRM master or seat).
pub fn render_node(dev: u64) -> Option<PathBuf> {
    let (major, minor) = (rustix::fs::major(dev), rustix::fs::minor(dev));
    // Render nodes are minors 128 and up.
    let sys = PathBuf::from(format!("/sys/dev/char/{major}:{minor}/device/drm"));
    if let Ok(dir) = std::fs::read_dir(&sys) {
        for e in dir.flatten() {
            let name = e.file_name();
            let name = name.to_string_lossy();
            if name.starts_with("renderD") {
                return Some(PathBuf::from("/dev/dri").join(&*name));
            }
        }
    }
    // No sysfs (a container): find a /dev/dri node with that very number.
    std::fs::read_dir("/dev/dri").ok()?.flatten().find_map(|e| {
        let st = rustix::fs::stat(e.path()).ok()?;
        (st.st_rdev == dev).then(|| e.path())
    })
}

/// One plane of a DMA-BUF.
pub struct Plane {
    pub fd: OwnedFd,
    pub offset: u32,
    pub stride: u32,
}

/// A GBM buffer object's planes, kept alive with the object.
pub struct DmaBuf {
    pub planes: Vec<Plane>,
    _bo: gbm::BufferObject<()>,
}

/// A GBM device on a render node.
pub struct Gbm {
    dev: gbm::Device<File>,
    pub path: PathBuf,
}

impl Gbm {
    pub fn open(dev: u64) -> std::io::Result<Gbm> {
        let path = render_node(dev).ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("no render node for device {dev:#x}"),
            )
        })?;
        let f = File::options().read(true).write(true).open(&path)?;
        Ok(Gbm {
            dev: gbm::Device::new(f)?,
            path,
        })
    }

    fn bo(
        &self,
        width: u32,
        height: u32,
        fourcc: u32,
        modifiers: &[u64],
    ) -> std::io::Result<gbm::BufferObject<()>> {
        let format = gbm::Format::try_from(fourcc)
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "unknown fourcc"))?;
        let usage = gbm::BufferObjectFlags::RENDERING;
        // Only the implicit modifier: the plain call (with LINEAR the driver can't pick).
        if modifiers.iter().all(|m| *m == MOD_INVALID) {
            return self.dev.create_buffer_object(width, height, format, usage);
        }
        let mods: Vec<gbm::Modifier> = modifiers
            .iter()
            .filter(|m| **m != MOD_INVALID)
            .map(|m| gbm::Modifier::from(*m))
            .collect();
        self.dev
            .create_buffer_object_with_modifiers2(width, height, format, mods.iter().copied(), usage)
            // Older drivers refuse usage flags together with modifiers.
            .or_else(|_| {
                self.dev
                    .create_buffer_object_with_modifiers(width, height, format, mods.iter().copied())
            })
            .or_else(|e| {
                if mods.iter().all(|m| u64::from(*m) == MOD_LINEAR) {
                    self.dev.create_buffer_object(
                        width,
                        height,
                        format,
                        usage | gbm::BufferObjectFlags::LINEAR,
                    )
                } else {
                    Err(e)
                }
            })
    }

    /// Allocate a test buffer from `modifiers` and return the modifier the driver chose and its
    /// plane count: the "fixate" step of PipeWire's DMA-BUF negotiation.
    pub fn choose(
        &self,
        width: u32,
        height: u32,
        fourcc: u32,
        modifiers: &[u64],
    ) -> std::io::Result<(u64, u32)> {
        let bo = self.bo(width, height, fourcc, modifiers)?;
        let m = if modifiers.iter().all(|m| *m == MOD_INVALID) {
            MOD_INVALID
        } else {
            u64::from(bo.modifier())
        };
        Ok((m, bo.plane_count()))
    }

    /// Allocate one buffer with exactly `modifier`.
    pub fn alloc(&self, width: u32, height: u32, fourcc: u32, modifier: u64) -> std::io::Result<DmaBuf> {
        let bo = self.bo(width, height, fourcc, &[modifier])?;
        let n = bo.plane_count() as i32;
        let mut planes = Vec::with_capacity(n as usize);
        for i in 0..n {
            let fd = bo
                .fd_for_plane(i)
                .map_err(|e| std::io::Error::other(e.to_string()))?;
            planes.push(Plane {
                fd,
                offset: bo.offset(i),
                stride: bo.stride_for_plane(i),
            });
        }
        Ok(DmaBuf { planes, _bo: bo })
    }
}
