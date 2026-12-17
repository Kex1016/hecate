//! One reader and one writer type over the two engines: libarchive for everything, and
//! `sevenz-rust2` for 7z with a password.

use std::fs::File;

use super::ffi::{self, Header, LibError, NewEntry, WriteFormat};
use super::sevenz::{SzReader, SzWriter};

pub(crate) enum Source {
    Lib(ffi::Reader),
    Sz(SzReader),
}

impl Source {
    pub fn next(&mut self) -> Result<Option<Header>, LibError> {
        match self {
            Source::Lib(r) => r.next(),
            Source::Sz(r) => r.next(),
        }
    }

    pub fn read(&mut self, buf: &mut [u8]) -> Result<usize, LibError> {
        match self {
            Source::Lib(r) => r.read(buf),
            Source::Sz(r) => r.read(buf),
        }
    }

    pub fn format(&self) -> i32 {
        match self {
            Source::Lib(r) => r.format(),
            Source::Sz(_) => ffi::format::SEVEN_ZIP,
        }
    }

    pub fn filters(&self) -> Vec<i32> {
        match self {
            Source::Lib(r) => r.filters(),
            Source::Sz(_) => vec![],
        }
    }

    pub fn has_encrypted(&self) -> i32 {
        match self {
            Source::Lib(r) => r.has_encrypted(),
            Source::Sz(_) => 1,
        }
    }

    /// Writes the current header to `w` unchanged (libarchive to libarchive keeps everything
    /// it read, extended attributes included), or as `h` says.
    pub fn copy_header_to(&self, h: &Header, w: &mut Sink) -> Result<(), LibError> {
        match (self, w) {
            (Source::Lib(r), Sink::Lib(w)) => r.copy_header_to(w),
            (_, w) => w.header(&NewEntry {
                path: &h.path,
                filetype: h.filetype,
                perm: h.perm,
                size: h.size.unwrap_or(0),
                uid: h.uid.clamp(0, u32::MAX as i64) as u32,
                gid: h.gid.clamp(0, u32::MAX as i64) as u32,
                mtime: h.mtime.unwrap_or((0, 0)),
                symlink: h.symlink.as_deref(),
                hardlink: h.hardlink.as_deref(),
            }),
        }
    }
}

pub(crate) enum Sink {
    Lib(ffi::Writer),
    Sz(SzWriter),
}

impl Sink {
    /// A writer into `file`. A password picks AES-256: zip through libarchive, 7z through
    /// `sevenz-rust2`; other formats have no encryption and refuse one (the caller checks).
    pub fn new(
        fmt: WriteFormat,
        filter: i32,
        options: &[String],
        password: Option<&str>,
        level: Option<u32>,
        file: File,
    ) -> Result<Self, LibError> {
        if let (WriteFormat::SevenZip, Some(pw)) = (fmt, password) {
            return SzWriter::new(file, pw, level).map(Sink::Sz);
        }
        let mut w = ffi::Writer::new(fmt, &[filter], options, password)?;
        w.open(file)?;
        Ok(Sink::Lib(w))
    }

    pub fn header(&mut self, h: &NewEntry<'_>) -> Result<(), LibError> {
        match self {
            Sink::Lib(w) => w.header(h),
            Sink::Sz(w) => w.header(h),
        }
    }

    pub fn data(&mut self, buf: &[u8]) -> Result<(), LibError> {
        match self {
            Sink::Lib(w) => w.data(buf),
            Sink::Sz(w) => w.data(buf),
        }
    }

    pub fn finish_entry(&mut self) -> Result<(), LibError> {
        match self {
            Sink::Lib(w) => w.finish_entry(),
            Sink::Sz(w) => w.finish_entry(),
        }
    }

    pub fn close(self) -> Result<File, LibError> {
        match self {
            Sink::Lib(w) => w.close(),
            Sink::Sz(w) => w.close(),
        }
    }
}
