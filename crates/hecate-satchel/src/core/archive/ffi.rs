//! The few libarchive calls the archive explorer uses, by hand (no bindgen, no wrapper crate),
//! and safe owners around them.
//!
//! Every handle is used by one thread at a time; [`Reader`] and [`Writer`] are `Send` so a task
//! can move them to its worker, never `Sync`. Names go in and out as bytes: a name that isn't
//! UTF-8 round-trips. Each handle is made and used under [`Utf8Locale`], so libarchive reads and
//! writes UTF-8 names as UTF-8 even though a Rust program never calls `setlocale`.

#![allow(non_camel_case_types)]

use std::ffi::{CStr, CString, OsStr, OsString, c_char, c_int, c_long, c_uint, c_void};
use std::fs::File;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::ptr::NonNull;

#[repr(C)]
pub struct archive {
    _p: [u8; 0],
}

#[repr(C)]
pub struct archive_entry {
    _p: [u8; 0],
}

pub const ARCHIVE_EOF: c_int = 1;
pub const ARCHIVE_OK: c_int = 0;
pub const ARCHIVE_WARN: c_int = -20;
pub const ARCHIVE_FAILED: c_int = -25;
pub const ARCHIVE_FATAL: c_int = -30;

pub const AE_IFMT: c_uint = 0o170000;
pub const AE_IFREG: c_uint = 0o100000;
pub const AE_IFLNK: c_uint = 0o120000;
pub const AE_IFSOCK: c_uint = 0o140000;
pub const AE_IFCHR: c_uint = 0o020000;
pub const AE_IFBLK: c_uint = 0o060000;
pub const AE_IFDIR: c_uint = 0o040000;
pub const AE_IFIFO: c_uint = 0o010000;

/// `archive_format()` codes (the family; the low 16 bits are the variant).
pub mod format {
    pub const BASE_MASK: i32 = 0xff0000;
    pub const CPIO: i32 = 0x10000;
    pub const TAR: i32 = 0x30000;
    #[cfg_attr(not(test), allow(dead_code))]
    pub const ISO9660: i32 = 0x40000;
    pub const ZIP: i32 = 0x50000;
    #[cfg_attr(not(test), allow(dead_code))]
    pub const AR: i32 = 0x70000;
    #[cfg_attr(not(test), allow(dead_code))]
    pub const RAR: i32 = 0xD0000;
    pub const SEVEN_ZIP: i32 = 0xE0000;
}

/// `archive_filter_code()` codes.
pub mod filter {
    pub const NONE: i32 = 0;
    pub const GZIP: i32 = 1;
    pub const BZIP2: i32 = 2;
    pub const XZ: i32 = 6;
    pub const LZ4: i32 = 13;
    pub const ZSTD: i32 = 14;
}

#[link(name = "archive")]
unsafe extern "C" {
    fn archive_read_new() -> *mut archive;
    fn archive_read_support_filter_gzip(a: *mut archive) -> c_int;
    fn archive_read_support_filter_bzip2(a: *mut archive) -> c_int;
    fn archive_read_support_filter_compress(a: *mut archive) -> c_int;
    fn archive_read_support_filter_lzma(a: *mut archive) -> c_int;
    fn archive_read_support_filter_xz(a: *mut archive) -> c_int;
    fn archive_read_support_filter_lzip(a: *mut archive) -> c_int;
    fn archive_read_support_filter_zstd(a: *mut archive) -> c_int;
    fn archive_read_support_filter_lz4(a: *mut archive) -> c_int;
    fn archive_read_support_filter_rpm(a: *mut archive) -> c_int;
    fn archive_read_support_format_7zip(a: *mut archive) -> c_int;
    fn archive_read_support_format_ar(a: *mut archive) -> c_int;
    fn archive_read_support_format_cab(a: *mut archive) -> c_int;
    fn archive_read_support_format_cpio(a: *mut archive) -> c_int;
    fn archive_read_support_format_iso9660(a: *mut archive) -> c_int;
    fn archive_read_support_format_lha(a: *mut archive) -> c_int;
    fn archive_read_support_format_rar(a: *mut archive) -> c_int;
    fn archive_read_support_format_rar5(a: *mut archive) -> c_int;
    fn archive_read_support_format_tar(a: *mut archive) -> c_int;
    fn archive_read_support_format_xar(a: *mut archive) -> c_int;
    fn archive_read_support_format_zip(a: *mut archive) -> c_int;
    fn archive_read_add_passphrase(a: *mut archive, p: *const c_char) -> c_int;
    fn archive_read_open_fd(a: *mut archive, fd: c_int, block_size: usize) -> c_int;
    fn archive_read_next_header(a: *mut archive, e: *mut *mut archive_entry) -> c_int;
    fn archive_read_data(a: *mut archive, buf: *mut c_void, len: usize) -> isize;
    fn archive_read_has_encrypted_entries(a: *mut archive) -> c_int;
    fn archive_read_free(a: *mut archive) -> c_int;

    fn archive_format(a: *mut archive) -> c_int;
    fn archive_filter_count(a: *mut archive) -> c_int;
    fn archive_filter_code(a: *mut archive, n: c_int) -> c_int;
    fn archive_error_string(a: *mut archive) -> *const c_char;

    fn archive_write_new() -> *mut archive;
    fn archive_write_set_format_zip(a: *mut archive) -> c_int;
    fn archive_write_set_format_7zip(a: *mut archive) -> c_int;
    fn archive_write_set_format_pax_restricted(a: *mut archive) -> c_int;
    fn archive_write_set_format_cpio_newc(a: *mut archive) -> c_int;
    fn archive_write_add_filter_gzip(a: *mut archive) -> c_int;
    fn archive_write_add_filter_bzip2(a: *mut archive) -> c_int;
    fn archive_write_add_filter_xz(a: *mut archive) -> c_int;
    fn archive_write_add_filter_zstd(a: *mut archive) -> c_int;
    fn archive_write_add_filter_lz4(a: *mut archive) -> c_int;
    fn archive_write_set_options(a: *mut archive, opts: *const c_char) -> c_int;
    fn archive_write_set_passphrase(a: *mut archive, p: *const c_char) -> c_int;
    fn archive_write_open_fd(a: *mut archive, fd: c_int) -> c_int;
    fn archive_write_header(a: *mut archive, e: *mut archive_entry) -> c_int;
    fn archive_write_data(a: *mut archive, buf: *const c_void, len: usize) -> isize;
    fn archive_write_finish_entry(a: *mut archive) -> c_int;
    fn archive_write_close(a: *mut archive) -> c_int;
    fn archive_write_free(a: *mut archive) -> c_int;

    fn archive_entry_new() -> *mut archive_entry;
    fn archive_entry_free(e: *mut archive_entry);
    fn archive_entry_pathname(e: *mut archive_entry) -> *const c_char;
    fn archive_entry_pathname_utf8(e: *mut archive_entry) -> *const c_char;
    fn archive_entry_copy_pathname(e: *mut archive_entry, p: *const c_char);
    fn archive_entry_symlink(e: *mut archive_entry) -> *const c_char;
    fn archive_entry_copy_symlink(e: *mut archive_entry, p: *const c_char);
    fn archive_entry_hardlink(e: *mut archive_entry) -> *const c_char;
    fn archive_entry_copy_hardlink(e: *mut archive_entry, p: *const c_char);
    fn archive_entry_filetype(e: *mut archive_entry) -> c_uint;
    fn archive_entry_set_filetype(e: *mut archive_entry, t: c_uint);
    fn archive_entry_perm(e: *mut archive_entry) -> c_uint;
    fn archive_entry_set_perm(e: *mut archive_entry, p: c_uint);
    fn archive_entry_size(e: *mut archive_entry) -> i64;
    fn archive_entry_size_is_set(e: *mut archive_entry) -> c_int;
    fn archive_entry_set_size(e: *mut archive_entry, s: i64);
    fn archive_entry_uid(e: *mut archive_entry) -> i64;
    fn archive_entry_gid(e: *mut archive_entry) -> i64;
    fn archive_entry_set_uid(e: *mut archive_entry, u: i64);
    fn archive_entry_set_gid(e: *mut archive_entry, g: i64);
    fn archive_entry_mtime(e: *mut archive_entry) -> i64;
    fn archive_entry_mtime_nsec(e: *mut archive_entry) -> c_long;
    fn archive_entry_mtime_is_set(e: *mut archive_entry) -> c_int;
    fn archive_entry_set_mtime(e: *mut archive_entry, s: i64, ns: c_long);
    fn archive_entry_atime(e: *mut archive_entry) -> i64;
    fn archive_entry_atime_nsec(e: *mut archive_entry) -> c_long;
    fn archive_entry_atime_is_set(e: *mut archive_entry) -> c_int;
    fn archive_entry_ctime(e: *mut archive_entry) -> i64;
    fn archive_entry_ctime_nsec(e: *mut archive_entry) -> c_long;
    fn archive_entry_ctime_is_set(e: *mut archive_entry) -> c_int;
    fn archive_entry_birthtime(e: *mut archive_entry) -> i64;
    fn archive_entry_birthtime_nsec(e: *mut archive_entry) -> c_long;
    fn archive_entry_birthtime_is_set(e: *mut archive_entry) -> c_int;
    fn archive_entry_is_encrypted(e: *mut archive_entry) -> c_int;
}

/// Makes libarchive see a UTF-8 locale on this thread while the guard lives (`uselocale`, so
/// no other thread notices). libarchive picks its name conversions from the locale when a
/// handle is created and when names are converted, so hold one around both.
pub struct Utf8Locale {
    prev: libc::locale_t,
}

impl Utf8Locale {
    pub fn enter() -> Self {
        static LOCALE: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
        let loc = *LOCALE.get_or_init(|| {
            // glibc 2.35+ has C.UTF-8 built in; a missing one leaves the thread's locale alone
            let l = unsafe { libc::newlocale(libc::LC_ALL_MASK, c"C.UTF-8".as_ptr(), std::ptr::null_mut()) };
            l as usize
        });
        let prev = if loc == 0 {
            std::ptr::null_mut()
        } else {
            unsafe { libc::uselocale(loc as libc::locale_t) }
        };
        Self { prev }
    }
}

impl Drop for Utf8Locale {
    fn drop(&mut self) {
        if !self.prev.is_null() {
            unsafe { libc::uselocale(self.prev) };
        }
    }
}

/// What libarchive said went wrong.
#[derive(Debug, Clone)]
pub struct LibError {
    /// libarchive's status. From reading data, `ARCHIVE_WARN` is damage in that entry alone.
    pub code: c_int,
    pub message: String,
}

impl std::fmt::Display for LibError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

fn error_of(a: *mut archive, code: c_int) -> LibError {
    let msg = unsafe { archive_error_string(a) };
    let message = if msg.is_null() {
        "the archive is damaged or in a format we can't read".to_owned()
    } else {
        unsafe { CStr::from_ptr(msg) }.to_string_lossy().into_owned()
    };
    LibError { code, message }
}

fn cstring(bytes: &[u8]) -> Result<CString, LibError> {
    CString::new(bytes).map_err(|_| LibError {
        code: ARCHIVE_FAILED,
        message: "a name or password contains a NUL byte".into(),
    })
}

fn bytes_of(p: *const c_char) -> Option<Vec<u8>> {
    (!p.is_null()).then(|| unsafe { CStr::from_ptr(p) }.to_bytes().to_vec())
}

/// One header as read, copied out of libarchive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    /// The name exactly as the archive has it.
    pub path: OsString,
    pub filetype: c_uint,
    pub perm: u32,
    /// `None` when the archive doesn't say (streamed zip entries).
    pub size: Option<u64>,
    pub uid: i64,
    pub gid: i64,
    pub mtime: Option<(i64, i64)>,
    pub atime: Option<(i64, i64)>,
    pub ctime: Option<(i64, i64)>,
    pub btime: Option<(i64, i64)>,
    pub symlink: Option<OsString>,
    pub hardlink: Option<OsString>,
    pub encrypted: bool,
}

impl Header {
    fn read(e: *mut archive_entry) -> Self {
        unsafe {
            let path = bytes_of(archive_entry_pathname(e))
                .or_else(|| bytes_of(archive_entry_pathname_utf8(e)))
                .unwrap_or_default();
            // c_long is i64 here, not on every target
            #[allow(clippy::useless_conversion)]
            let t = |set: c_int, s: i64, ns: c_long| (set != 0).then_some((s, i64::from(ns)));
            Header {
                path: OsString::from_vec(path),
                filetype: archive_entry_filetype(e) & AE_IFMT,
                perm: archive_entry_perm(e) as u32 & 0o7777,
                size: (archive_entry_size_is_set(e) != 0).then(|| archive_entry_size(e).max(0) as u64),
                uid: archive_entry_uid(e),
                gid: archive_entry_gid(e),
                mtime: t(
                    archive_entry_mtime_is_set(e),
                    archive_entry_mtime(e),
                    archive_entry_mtime_nsec(e),
                ),
                atime: t(
                    archive_entry_atime_is_set(e),
                    archive_entry_atime(e),
                    archive_entry_atime_nsec(e),
                ),
                ctime: t(
                    archive_entry_ctime_is_set(e),
                    archive_entry_ctime(e),
                    archive_entry_ctime_nsec(e),
                ),
                btime: t(
                    archive_entry_birthtime_is_set(e),
                    archive_entry_birthtime(e),
                    archive_entry_birthtime_nsec(e),
                ),
                symlink: bytes_of(archive_entry_symlink(e)).map(OsString::from_vec),
                hardlink: bytes_of(archive_entry_hardlink(e)).map(OsString::from_vec),
                encrypted: archive_entry_is_encrypted(e) != 0,
            }
        }
    }
}

/// An archive open for reading. Owns the file it reads, so the descriptor lives as long as
/// libarchive uses it.
pub struct Reader {
    a: NonNull<archive>,
    entry: *mut archive_entry,
    _file: File,
}

// One thread at a time uses a reader; libarchive keeps no thread-local state per handle.
unsafe impl Send for Reader {}

impl Reader {
    /// Opens `file` (any position: libarchive seeks where the format needs it). `passwords`
    /// are tried in order on encrypted entries.
    pub fn open(file: File, passwords: &[String]) -> Result<Self, LibError> {
        let _l = Utf8Locale::enter();
        let a = NonNull::new(unsafe { archive_read_new() }).ok_or(LibError {
            code: ARCHIVE_FATAL,
            message: "out of memory".into(),
        })?;
        let r = Reader {
            a,
            entry: std::ptr::null_mut(),
            _file: file,
        };
        unsafe {
            // Named one by one, not `_all`: `_all` brings mtree, whose entries can name files on
            // this disk as their contents, and filters that run external programs.
            let p = a.as_ptr();
            for f in [
                archive_read_support_filter_gzip,
                archive_read_support_filter_bzip2,
                archive_read_support_filter_compress,
                archive_read_support_filter_lzma,
                archive_read_support_filter_xz,
                archive_read_support_filter_lzip,
                archive_read_support_filter_zstd,
                archive_read_support_filter_lz4,
                archive_read_support_filter_rpm,
                archive_read_support_format_7zip,
                archive_read_support_format_ar,
                archive_read_support_format_cab,
                archive_read_support_format_cpio,
                archive_read_support_format_iso9660,
                archive_read_support_format_lha,
                archive_read_support_format_rar,
                archive_read_support_format_rar5,
                archive_read_support_format_tar,
                archive_read_support_format_xar,
                archive_read_support_format_zip,
            ] {
                f(p);
            }
            for p in passwords {
                let p = cstring(p.as_bytes())?;
                archive_read_add_passphrase(a.as_ptr(), p.as_ptr());
            }
            let rc = archive_read_open_fd(a.as_ptr(), r._file.as_raw_fd(), 64 * 1024);
            if rc < ARCHIVE_WARN {
                return Err(r.error(rc));
            }
        }
        Ok(r)
    }

    fn error(&self, code: c_int) -> LibError {
        error_of(self.a.as_ptr(), code)
    }

    /// The next header, `None` at the end.
    pub fn next(&mut self) -> Result<Option<Header>, LibError> {
        let _l = Utf8Locale::enter();
        let mut e = std::ptr::null_mut();
        let rc = unsafe { archive_read_next_header(self.a.as_ptr(), &mut e) };
        match rc {
            ARCHIVE_EOF => {
                self.entry = std::ptr::null_mut();
                Ok(None)
            }
            // WARN: a name that didn't convert, an unknown extension header; the entry is fine
            ARCHIVE_OK | ARCHIVE_WARN => {
                self.entry = e;
                Ok(Some(Header::read(e)))
            }
            rc => {
                self.entry = std::ptr::null_mut();
                Err(self.error(rc))
            }
        }
    }

    /// Reads the current entry's data; 0 at its end.
    pub fn read(&mut self, buf: &mut [u8]) -> Result<usize, LibError> {
        let n = unsafe { archive_read_data(self.a.as_ptr(), buf.as_mut_ptr().cast(), buf.len()) };
        if n >= 0 {
            Ok(n as usize)
        } else if n as c_int == ARCHIVE_WARN {
            // Not a lesser error here: the 7z and LHa readers say a wrong checksum this way, once,
            // and hold back the bytes of this call. The next entry can still be read.
            Err(self.error(ARCHIVE_WARN))
        } else {
            Err(self.error(n as c_int))
        }
    }

    /// The format family (after the first header).
    pub fn format(&self) -> i32 {
        unsafe { archive_format(self.a.as_ptr()) }
    }

    /// The compression filters, outermost first, without "none".
    pub fn filters(&self) -> Vec<i32> {
        let n = unsafe { archive_filter_count(self.a.as_ptr()) };
        let mut out: Vec<i32> = (0..n)
            .map(|i| unsafe { archive_filter_code(self.a.as_ptr(), i) })
            .filter(|&c| c != filter::NONE)
            .collect();
        // libarchive counts from the one next to the data
        out.reverse();
        out
    }

    /// 1 when the archive has encrypted entries, 0 when it doesn't, negative when it can't
    /// tell yet.
    pub fn has_encrypted(&self) -> i32 {
        unsafe { archive_read_has_encrypted_entries(self.a.as_ptr()) }
    }

    /// Writes the current header, unchanged, to `w` (rewriting an archive).
    pub fn copy_header_to(&self, w: &mut Writer) -> Result<(), LibError> {
        if self.entry.is_null() {
            return Err(LibError {
                code: ARCHIVE_FATAL,
                message: "no entry to copy".into(),
            });
        }
        w.write_raw_header(self.entry)
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        unsafe { archive_read_free(self.a.as_ptr()) };
    }
}

/// The formats Satchel writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteFormat {
    Zip,
    SevenZip,
    /// pax: long names, big files, any bytes in names.
    Tar,
    Cpio,
}

/// A header to write.
#[derive(Debug, Clone)]
pub struct NewEntry<'a> {
    pub path: &'a OsStr,
    pub filetype: c_uint,
    pub perm: u32,
    pub size: u64,
    pub uid: u32,
    pub gid: u32,
    pub mtime: (i64, i64),
    pub symlink: Option<&'a OsStr>,
    pub hardlink: Option<&'a OsStr>,
}

/// An archive open for writing into a file it owns.
pub struct Writer {
    a: NonNull<archive>,
    file: Option<File>,
    open: bool,
}

unsafe impl Send for Writer {}

impl Writer {
    /// `options` are libarchive's `module:key=value` options; `password` turns on encryption
    /// where the options ask for it.
    pub fn new(
        format: WriteFormat,
        filters: &[i32],
        options: &[String],
        password: Option<&str>,
    ) -> Result<Self, LibError> {
        let _l = Utf8Locale::enter();
        let a = NonNull::new(unsafe { archive_write_new() }).ok_or(LibError {
            code: ARCHIVE_FATAL,
            message: "out of memory".into(),
        })?;
        let w = Writer {
            a,
            file: None,
            open: false,
        };
        let p = a.as_ptr();
        let check = |rc: c_int| {
            if rc < ARCHIVE_WARN {
                Err(error_of(p, rc))
            } else {
                Ok(())
            }
        };
        unsafe {
            check(match format {
                WriteFormat::Zip => archive_write_set_format_zip(p),
                WriteFormat::SevenZip => archive_write_set_format_7zip(p),
                WriteFormat::Tar => archive_write_set_format_pax_restricted(p),
                WriteFormat::Cpio => archive_write_set_format_cpio_newc(p),
            })?;
            for &f in filters {
                check(match f {
                    filter::GZIP => archive_write_add_filter_gzip(p),
                    filter::BZIP2 => archive_write_add_filter_bzip2(p),
                    filter::XZ => archive_write_add_filter_xz(p),
                    filter::ZSTD => archive_write_add_filter_zstd(p),
                    filter::LZ4 => archive_write_add_filter_lz4(p),
                    filter::NONE => ARCHIVE_OK,
                    _ => {
                        return Err(LibError {
                            code: ARCHIVE_FAILED,
                            message: "we can't write this compression".into(),
                        });
                    }
                })?;
            }
            for o in options {
                let o = cstring(o.as_bytes())?;
                check(archive_write_set_options(p, o.as_ptr()))?;
            }
            if let Some(pw) = password {
                let pw = cstring(pw.as_bytes())?;
                check(archive_write_set_passphrase(p, pw.as_ptr()))?;
            }
        }
        Ok(w)
    }

    pub fn open(&mut self, file: File) -> Result<(), LibError> {
        let rc = unsafe { archive_write_open_fd(self.a.as_ptr(), file.as_raw_fd()) };
        self.file = Some(file);
        if rc < ARCHIVE_WARN {
            return Err(self.error(rc));
        }
        self.open = true;
        Ok(())
    }

    fn error(&self, code: c_int) -> LibError {
        error_of(self.a.as_ptr(), code)
    }

    fn write_raw_header(&mut self, e: *mut archive_entry) -> Result<(), LibError> {
        let _l = Utf8Locale::enter();
        let rc = unsafe { archive_write_header(self.a.as_ptr(), e) };
        if rc < ARCHIVE_WARN {
            Err(self.error(rc))
        } else {
            Ok(())
        }
    }

    pub fn header(&mut self, h: &NewEntry<'_>) -> Result<(), LibError> {
        // a name that isn't UTF-8 goes in as its bytes: under a UTF-8 locale libarchive would
        // fail to convert it and write an empty name into a zip
        let utf8 = std::str::from_utf8(h.path.as_bytes()).is_ok()
            && h.symlink
                .is_none_or(|s| std::str::from_utf8(s.as_bytes()).is_ok());
        let _l = utf8.then(Utf8Locale::enter);
        let path = cstring(h.path.as_bytes())?;
        let symlink = h.symlink.map(|s| cstring(s.as_bytes())).transpose()?;
        let hardlink = h.hardlink.map(|s| cstring(s.as_bytes())).transpose()?;
        unsafe {
            let e = archive_entry_new();
            if e.is_null() {
                return Err(LibError {
                    code: ARCHIVE_FATAL,
                    message: "out of memory".into(),
                });
            }
            archive_entry_copy_pathname(e, path.as_ptr());
            archive_entry_set_filetype(e, h.filetype);
            archive_entry_set_perm(e, h.perm & 0o7777);
            archive_entry_set_size(e, h.size as i64);
            archive_entry_set_uid(e, h.uid as i64);
            archive_entry_set_gid(e, h.gid as i64);
            archive_entry_set_mtime(e, h.mtime.0, h.mtime.1 as c_long);
            if let Some(s) = &symlink {
                archive_entry_copy_symlink(e, s.as_ptr());
            }
            if let Some(s) = &hardlink {
                archive_entry_copy_hardlink(e, s.as_ptr());
            }
            let rc = archive_write_header(self.a.as_ptr(), e);
            archive_entry_free(e);
            if rc < ARCHIVE_WARN {
                return Err(self.error(rc));
            }
        }
        Ok(())
    }

    pub fn data(&mut self, mut buf: &[u8]) -> Result<(), LibError> {
        while !buf.is_empty() {
            let n = unsafe { archive_write_data(self.a.as_ptr(), buf.as_ptr().cast(), buf.len()) };
            if n < 0 {
                return Err(self.error(n as c_int));
            }
            if n == 0 {
                return Err(LibError {
                    code: ARCHIVE_FATAL,
                    message: "the archive took no more data".into(),
                });
            }
            buf = &buf[n as usize..];
        }
        Ok(())
    }

    pub fn finish_entry(&mut self) -> Result<(), LibError> {
        let rc = unsafe { archive_write_finish_entry(self.a.as_ptr()) };
        if rc < ARCHIVE_WARN {
            Err(self.error(rc))
        } else {
            Ok(())
        }
    }

    /// Finishes the archive (writes the zip directory, flushes the compressor) and hands the
    /// file back.
    pub fn close(mut self) -> Result<File, LibError> {
        let _l = Utf8Locale::enter();
        let rc = unsafe { archive_write_close(self.a.as_ptr()) };
        self.open = false;
        if rc < ARCHIVE_WARN {
            return Err(self.error(rc));
        }
        Ok(self.file.take().expect("closed a writer that was never opened"))
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        // free closes too; a writer dropped without close leaves a half archive in a file
        // nobody will link in
        unsafe { archive_write_free(self.a.as_ptr()) };
    }
}
