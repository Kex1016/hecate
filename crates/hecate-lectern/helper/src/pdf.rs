//! PDFium behind functions that can't be called wrongly.
//!
//! The library isn't thread-safe; [`Library`] is neither `Send` nor `Sync`, and neither is what
//! comes from it. Counts and lengths come from the file, so every loop over them has a cap, and
//! every tree is walked with a list of what was seen.

use std::collections::{BTreeSet, HashSet, VecDeque};
use std::ffi::{CString, c_char, c_int, c_uchar, c_ulong, c_void};
use std::fs::File;
use std::marker::PhantomData;
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::FileExt;
use std::path::PathBuf;
use std::ptr::{null, null_mut};

use hecate_lectern_engine::proto::{
    Fault, MAX_FONTS, MAX_IMAGES, MAX_LINK_RECTS, MAX_LINKS, MAX_OUTLINE, MAX_SIZES,
};
use hecate_lectern_engine::{
    Dest, Form, Info, Link, MAX_CHARS, MAX_PAGES, OutlineItem, PageInfo, PageItems, RawChar, RawText, Rect,
    RenderRequest, Rotation, Target,
};
use rustix::mm::{MapFlags, ProtFlags, mmap, munmap};

use crate::ffi::*;

/// Parsed pages kept open: the ones on screen are asked about again and again.
const OPEN_PAGES: usize = 3;
/// The longest text taken from the file in one piece, in bytes. Longer ones are left out.
const MAX_STRING: c_ulong = 1 << 20;
const MAX_DEPTH: u16 = 64;
/// Objects on a page that are looked at for pictures and fonts, and how deep in nested ones.
const MAX_OBJECTS: usize = 100_000;
const MAX_NESTED: u8 = 8;

/// PDFium, started. There is one for the life of the process.
pub struct Library {
    /// What PDFium keeps pointers to.
    _fonts: (Vec<CString>, Vec<*const c_char>),
    _one_thread: PhantomData<*mut ()>,
}

impl Library {
    pub fn start(fonts: &[PathBuf]) -> Library {
        let paths: Vec<CString> = fonts
            .iter()
            .filter_map(|p| CString::new(p.as_os_str().as_bytes()).ok())
            .collect();
        let mut list: Vec<*const c_char> = paths.iter().map(|p| p.as_ptr()).collect();
        list.push(null());
        let config = FPDF_LIBRARY_CONFIG {
            version: 2,
            m_pUserFontPaths: list.as_mut_ptr(),
            ..Default::default()
        };
        // SAFETY: the paths live in the `Library`, which is never dropped before the process ends
        // (`serve` holds it), and their buffers don't move with it.
        unsafe { FPDF_InitLibraryWithConfig(&config) };
        Library {
            _fonts: (paths, list),
            _one_thread: PhantomData,
        }
    }
}

/// An open document.
pub struct Pdf<'a> {
    pub(crate) doc: FPDF_DOCUMENT,
    pub(crate) form: FPDF_FORMHANDLE,
    count: u32,
    /// Whether something was filled in.
    pub(crate) filled: bool,
    /// The pages that highlights were added to.
    pub(crate) marked: BTreeSet<u32>,
    pub(crate) pages: VecDeque<Page>,
    /// PDFium reads through these until the document is closed.
    _source: (Box<FPDF_FILEACCESS>, Box<File>, Box<FPDF_FORMFILLINFO>),
    _library: PhantomData<&'a Library>,
}

pub(crate) struct Page {
    index: u32,
    pub page: FPDF_PAGE,
    form: FPDF_FORMHANDLE,
    pub view: View,
}

/// Turns the page's own coordinates into points from its top left corner as it is shown.
#[derive(Clone, Copy)]
pub(crate) struct View {
    area: FS_RECTF,
    turns: c_int,
}

impl View {
    fn point(&self, x: f32, y: f32) -> (f32, f32) {
        let a = &self.area;
        match self.turns.rem_euclid(4) {
            0 => (x - a.left, a.top - y),
            1 => (y - a.bottom, x - a.left),
            2 => (a.right - x, y - a.bottom),
            _ => (a.top - y, a.right - x),
        }
    }

    pub fn rect(&self, left: f32, top: f32, right: f32, bottom: f32) -> Rect {
        let (a, b) = (self.point(left, top), self.point(right, bottom));
        Rect::new(a.0.min(b.0), a.1.min(b.1), a.0.max(b.0), a.1.max(b.1))
    }

    /// Whether a part of the page can be seen: it isn't next to the page, and not without a size.
    pub fn shows(&self, rect: &Rect) -> bool {
        let a = &self.area;
        let page = self.rect(a.left, a.top, a.right, a.bottom);
        let across = rect.right.min(page.right) - rect.left.max(page.left);
        let down = rect.bottom.min(page.bottom) - rect.top.max(page.top);
        across >= 1.0 && down >= 1.0
    }

    /// The way back from [`View::rect`].
    pub fn back(&self, rect: &Rect) -> FS_RECTF {
        let a = &self.area;
        let point = |x: f32, y: f32| match self.turns.rem_euclid(4) {
            0 => (x + a.left, a.top - y),
            1 => (y + a.left, x + a.bottom),
            2 => (a.right - x, y + a.bottom),
            _ => (a.right - y, a.top - x),
        };
        let (p, q) = (point(rect.left, rect.top), point(rect.right, rect.bottom));
        FS_RECTF {
            left: p.0.min(q.0),
            top: p.1.max(q.1),
            right: p.0.max(q.0),
            bottom: p.1.min(q.1),
        }
    }
}

impl Drop for Page {
    fn drop(&mut self) {
        // SAFETY: the page is open, and closed only here. `Pdf` drops its pages before the
        // form and the document.
        unsafe {
            if !self.form.is_null() {
                FORM_OnBeforeClosePage(self.page, self.form);
            }
            FPDF_ClosePage(self.page);
        }
    }
}

impl Drop for Pdf<'_> {
    fn drop(&mut self) {
        self.pages.clear();
        // SAFETY: both are open and closed only here, the form first as PDFium asks.
        unsafe {
            if !self.form.is_null() {
                FPDFDOC_ExitFormFillEnvironment(self.form);
            }
            FPDF_CloseDocument(self.doc);
        }
    }
}

unsafe extern "C" fn read_block(
    file: *mut c_void,
    at: c_ulong,
    buffer: *mut c_uchar,
    size: c_ulong,
) -> c_int {
    // SAFETY: `file` is the boxed file `Pdf::open` passed, and PDFium's buffer has `size` bytes.
    let (file, buffer) = unsafe {
        (
            &*file.cast::<File>(),
            std::slice::from_raw_parts_mut(buffer, size as usize),
        )
    };
    // a file that became shorter since is an error, not a crash
    file.read_exact_at(buffer, at).is_ok().into()
}

impl<'a> Pdf<'a> {
    pub fn open(
        _library: &'a Library,
        file: File,
        password: Option<String>,
    ) -> Result<(Pdf<'a>, Info), Fault> {
        let length = file.metadata().map_err(|_| Fault::NotPdf)?.len();
        let password = password
            .map(CString::new)
            .transpose()
            .map_err(|_| Fault::Password)?;
        let mut file = Box::new(file);
        let mut access = Box::new(FPDF_FILEACCESS {
            m_FileLen: length as c_ulong,
            m_GetBlock: Some(read_block),
            m_Param: (&raw mut *file).cast(),
        });
        // SAFETY: `access` and the file it points to are boxed and live as long as the document.
        let doc = unsafe {
            FPDF_LoadCustomDocument(&mut *access, password.as_ref().map_or(null(), |p| p.as_ptr()))
        };
        if doc.is_null() {
            // SAFETY: a plain call.
            return Err(match unsafe { FPDF_GetLastError() } as u32 {
                FPDF_ERR_PASSWORD => Fault::Password,
                FPDF_ERR_SECURITY => Fault::UnknownLock,
                _ => Fault::NotPdf,
            });
        }
        let mut forms = Box::new(form_callbacks());
        // SAFETY: the document is open, and `forms` is boxed and lives as long as it.
        let form = unsafe { FPDFDOC_InitFormFillEnvironment(doc, &mut *forms) };
        if !form.is_null() {
            // SAFETY: the form was just made. Fields are drawn as the file has them, untinted.
            unsafe { FPDF_SetFormFieldHighlightAlpha(form, 0) };
        }
        // SAFETY: the document is open.
        let count = unsafe { FPDF_GetPageCount(doc) }.clamp(0, MAX_PAGES as c_int) as u32;
        let pdf = Pdf {
            doc,
            form,
            count,
            filled: false,
            marked: BTreeSet::new(),
            pages: VecDeque::new(),
            _source: (access, file, forms),
            _library: PhantomData,
        };
        if count == 0 {
            return Err(Fault::NotPdf);
        }
        let info = pdf.info();
        Ok((pdf, info))
    }

    fn info(&self) -> Info {
        let doc = self.doc;
        let meta = |tag: &std::ffi::CStr| {
            // SAFETY: the document is open; `utf16` passes a buffer of the size it says.
            utf16(|buffer, size| unsafe { FPDF_GetMetaText(doc, tag.as_ptr(), buffer, size) })
                .filter(|t| !t.is_empty())
        };
        let count = |n: c_int| n.max(0) as u32;
        let mut version = 0;
        // SAFETY: plain questions about an open document.
        unsafe {
            let known = FPDF_GetFileVersion(doc, &mut version) != 0;
            let allowed = FPDF_GetDocPermissions(doc);
            Info {
                pages: self.count,
                version: known.then_some(count(version)),
                title: meta(c"Title"),
                author: meta(c"Author"),
                subject: meta(c"Subject"),
                keywords: meta(c"Keywords"),
                creator: meta(c"Creator"),
                producer: meta(c"Producer"),
                created: meta(c"CreationDate"),
                modified: meta(c"ModDate"),
                encrypted: FPDF_GetSecurityHandlerRevision(doc) >= 0,
                // bits 3 and 5 of the table in the format's description
                may_print: allowed & (1 << 2) != 0,
                may_copy: allowed & (1 << 4) != 0,
                form: match FPDF_GetFormType(doc) as u32 {
                    FORMTYPE_ACRO_FORM => Form::Fields,
                    FORMTYPE_XFA_FULL | FORMTYPE_XFA_FOREGROUND => Form::Xfa,
                    _ => Form::None,
                },
                signatures: count(FPDF_GetSignatureCount(doc)),
                attachments: count(FPDFDoc_GetAttachmentCount(doc)),
                scripts: count(FPDFDoc_GetJavaScriptActionCount(doc)),
            }
        }
    }

    pub fn sizes(&self, from: u32, count: u32) -> Result<Vec<PageInfo>, Fault> {
        let end = from.saturating_add(count.min(MAX_SIZES));
        if end > self.count {
            return Err(Fault::NoSuchPage);
        }
        let doc = self.doc;
        let page = |i: u32| {
            let mut size = FS_SIZEF::default();
            // SAFETY: the document is open and has page `i`.
            unsafe {
                // a page that can't be read keeps a size of 0, which the engine replaces
                FPDF_GetPageSizeByIndexF(doc, i as c_int, &mut size);
                let label = utf16(|buffer, room| FPDF_GetPageLabel(doc, i as c_int, buffer, room));
                PageInfo {
                    width: size.width,
                    height: size.height,
                    label: label.filter(|l| !l.is_empty()),
                }
            }
        };
        Ok((from..end).map(page).collect())
    }

    pub fn outline(&self) -> Vec<OutlineItem> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        // the next item on each level
        // SAFETY: the document is open; so for every call below, whose handles it gave.
        let mut levels = vec![unsafe { FPDFBookmark_GetFirstChild(self.doc, null_mut()) }];
        while let Some(item) = levels.pop() {
            // the lists in a damaged or hostile file can lead back into themselves
            if item.is_null() || out.len() >= MAX_OUTLINE || !seen.insert(item) {
                continue;
            }
            let depth = levels.len() as u16;
            unsafe {
                out.push(OutlineItem {
                    title: utf16(|b, size| FPDFBookmark_GetTitle(item, b, size)).unwrap_or_default(),
                    depth,
                    open: FPDFBookmark_GetCount(item) > 0,
                    target: self.target(FPDFBookmark_GetDest(self.doc, item), FPDFBookmark_GetAction(item)),
                });
                levels.push(FPDFBookmark_GetNextSibling(self.doc, item));
                if depth + 1 < MAX_DEPTH {
                    levels.push(FPDFBookmark_GetFirstChild(self.doc, item));
                }
            }
        }
        out
    }

    /// # Safety
    /// Both handles must be null or come from this document.
    unsafe fn target(&self, dest: FPDF_DEST, action: FPDF_ACTION) -> Target {
        // SAFETY: as the caller promises.
        unsafe {
            if !dest.is_null() {
                return self.dest(dest);
            }
            if action.is_null() {
                return Target::Nowhere;
            }
            match FPDFAction_GetType(action) as u32 {
                PDFACTION_GOTO => match FPDFAction_GetDest(self.doc, action) {
                    dest if dest.is_null() => Target::Nowhere,
                    dest => self.dest(dest),
                },
                PDFACTION_URI => {
                    let uri = bytes(|b, size| FPDFAction_GetURIPath(self.doc, action, b, size));
                    // the engine decides whether it is one that can be opened
                    Target::Web(uri.unwrap_or_default())
                }
                PDFACTION_LAUNCH | PDFACTION_REMOTEGOTO => {
                    let path = bytes(|b, size| FPDFAction_GetFilePath(action, b, size));
                    Target::Refused(path.unwrap_or_default())
                }
                _ => Target::Refused(String::new()),
            }
        }
    }

    /// # Safety
    /// `dest` must come from this document.
    unsafe fn dest(&self, dest: FPDF_DEST) -> Target {
        // SAFETY: as the caller promises; the numbers are written to locals of the right type.
        unsafe {
            let page = FPDFDest_GetDestPageIndex(self.doc, dest);
            let Ok(page) = u32::try_from(page) else {
                return Target::Nowhere;
            };
            let (mut count, mut numbers) = (0, [0.0; 4]);
            let view = FPDFDest_GetView(dest, &mut count, numbers.as_mut_ptr()) as u32;
            let number = |i: usize| (i < count as usize).then(|| numbers[i.min(3)]);
            let (x, y, zoom) = match view {
                PDFDEST_VIEW_XYZ => {
                    let (mut has_x, mut has_y, mut has_zoom) = (0, 0, 0);
                    let (mut x, mut y, mut zoom) = (0.0, 0.0, 0.0);
                    FPDFDest_GetLocationInPage(
                        dest,
                        &mut has_x,
                        &mut has_y,
                        &mut has_zoom,
                        &mut x,
                        &mut y,
                        &mut zoom,
                    );
                    let some = |has, value| (has != 0).then_some(value);
                    (
                        some(has_x, x),
                        some(has_y, y),
                        some(has_zoom, zoom).filter(|z| *z != 0.0),
                    )
                }
                PDFDEST_VIEW_FITH | PDFDEST_VIEW_FITBH => (None, number(0), None),
                PDFDEST_VIEW_FITV | PDFDEST_VIEW_FITBV => (number(0), None, None),
                // left, bottom, right, top
                PDFDEST_VIEW_FITR => (number(0), number(3), None),
                _ => (None, None, None),
            };
            Target::Page(Dest::from_file(page, x, y, zoom))
        }
    }

    pub(crate) fn length(&self) -> u64 {
        self._source.0.m_FileLen
    }

    pub(crate) fn file(&self) -> &File {
        &self._source.1
    }

    pub(crate) fn page(&mut self, index: u32) -> Result<&Page, Fault> {
        if index >= self.count {
            return Err(Fault::NoSuchPage);
        }
        if let Some(at) = self.pages.iter().position(|p| p.index == index) {
            let page = self.pages.remove(at).expect("just found");
            self.pages.push_front(page);
            return Ok(&self.pages[0]);
        }
        self.pages.truncate(OPEN_PAGES - 1);
        // SAFETY: the document is open and has the page; the form belongs to the document.
        let page = unsafe {
            let page = FPDF_LoadPage(self.doc, index as c_int);
            if page.is_null() {
                return Err(Fault::BrokenPage);
            }
            if !self.form.is_null() {
                FORM_OnAfterLoadPage(page, self.form);
            }
            let mut area = FS_RECTF::default();
            FPDF_GetPageBoundingBox(page, &mut area);
            Page {
                index,
                page,
                form: self.form,
                view: View {
                    area,
                    turns: FPDFPage_GetRotation(page),
                },
            }
        };
        self.pages.push_front(page);
        Ok(&self.pages[0])
    }

    pub fn locate(&mut self, dest: &Dest) -> Result<(Option<f32>, Option<f32>), Fault> {
        let view = self.page(dest.page)?.view;
        let (x, y) = dest.file_position();
        let place = view.point(x.unwrap_or(view.area.left), y.unwrap_or(view.area.top));
        // on a page that lies on its side, across and down change places
        let (x, y) = if view.turns % 2 == 0 { (x, y) } else { (y, x) };
        Ok((x.map(|_| place.0), y.map(|_| place.1)))
    }

    pub fn text(&mut self, index: u32) -> Result<RawText, Fault> {
        let page = self.page(index)?;
        let text = TextPage::load(page)?;
        let count = text.count();
        let mut chars = Vec::with_capacity(count.min(MAX_CHARS));
        for i in 0..count.min(MAX_CHARS) as c_int {
            let mut r = FS_RECTF::default();
            // SAFETY: the text page is open and has character `i`.
            let (code, has_rect, hyphen) = unsafe {
                (
                    FPDFText_GetUnicode(text.0, i),
                    FPDFText_GetLooseCharBox(text.0, i, &mut r) != 0,
                    FPDFText_IsHyphen(text.0, i) == 1,
                )
            };
            let rect = if has_rect {
                page.view.rect(r.left, r.top, r.right, r.bottom)
            } else {
                Rect::default()
            };
            chars.push(RawChar { code, rect, hyphen });
        }
        Ok(RawText {
            chars,
            cut: count > MAX_CHARS,
        })
    }

    pub fn items(&mut self, index: u32) -> Result<PageItems, Fault> {
        self.page(index)?;
        let page = &self.pages[0];
        let mut out = PageItems::default();
        let mut at = 0;
        let mut link = null_mut();
        // SAFETY: the page is open; the handles come from it and the document.
        unsafe {
            while out.links.len() < MAX_LINKS && FPDFLink_Enumerate(page.page, &mut at, &mut link) != 0 {
                let mut r = FS_RECTF::default();
                if FPDFLink_GetAnnotRect(link, &mut r) != 0 {
                    let target = self.target(FPDFLink_GetDest(self.doc, link), FPDFLink_GetAction(link));
                    out.links.push(Link {
                        rects: vec![page.view.rect(r.left, r.top, r.right, r.bottom)],
                        target,
                    });
                }
            }
        }
        written_links(page, &mut out.links);
        let mut fonts = BTreeSet::new();
        let mut left = MAX_OBJECTS;
        // SAFETY: the page is open, and `i` is below its count.
        let objects = (0..unsafe { FPDFPage_CountObjects(page.page) })
            .map(|i| unsafe { FPDFPage_GetObject(page.page, i) });
        let whole = FS_MATRIX {
            a: 1.0,
            d: 1.0,
            ..Default::default()
        };
        // SAFETY: the objects are the page's.
        unsafe {
            look_at(
                objects,
                &whole,
                0,
                &mut left,
                page.view,
                &mut out.images,
                &mut fonts,
            )
        };
        out.fonts = fonts.into_iter().collect();
        Ok(out)
    }

    /// Draws a page. `look` says that `is_cancelled` has something to read.
    pub fn draw(
        &mut self,
        request: &RenderRequest,
        canvas: &mut Canvas,
        look: &dyn Fn() -> bool,
        is_cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<(), Fault> {
        let page = self.page(request.page)?;
        let (x, y) = request
            .area
            .map_or((0, 0), |a| (-(a.x as c_int), -(a.y as c_int)));
        let (width, height) = (request.size.0 as c_int, request.size.1 as c_int);
        let turns = match request.rotation {
            Rotation::None => 0,
            Rotation::Quarter => 1,
            Rotation::Half => 2,
            Rotation::ThreeQuarters => 3,
        };
        let flags = (FPDF_ANNOT | FPDF_REVERSE_BYTE_ORDER) as c_int;
        let bitmap = Bitmap::over(canvas)?;
        let mut look = look;
        let mut pause = IFSDK_PAUSE {
            version: 1,
            NeedToPauseNow: Some(should_pause),
            user: (&raw mut look).cast(),
        };
        // SAFETY: the page and the bitmap are open and stay so to the end of the block, `pause`
        // and `look` too, and a started drawing is always closed.
        let state = unsafe {
            let mut state = FPDF_RenderPageBitmap_Start(
                bitmap.0, page.page, x, y, width, height, turns, flags, &mut pause,
            );
            while state as u32 == FPDF_RENDER_TOBECONTINUED {
                if is_cancelled() {
                    FPDF_RenderPage_Close(page.page);
                    return Err(Fault::Cancelled);
                }
                state = FPDF_RenderPage_Continue(page.page, &mut pause);
            }
            FPDF_RenderPage_Close(page.page);
            if !page.form.is_null() {
                FPDF_FFLDraw(page.form, bitmap.0, page.page, x, y, width, height, turns, flags);
            }
            state as u32
        };
        if state == FPDF_RENDER_DONE {
            Ok(())
        } else {
            Err(Fault::BrokenPage)
        }
    }
}

unsafe extern "C" fn should_pause(pause: *mut IFSDK_PAUSE) -> FPDF_BOOL {
    // SAFETY: `Pdf::draw` set `user` to its `look`, which outlives the drawing.
    let look = unsafe { &*(*pause).user.cast::<&dyn Fn() -> bool>() };
    look().into()
}

/// Addresses that are only written in the text, without a link of their own.
fn written_links(page: &Page, links: &mut Vec<Link>) {
    let Ok(text) = TextPage::load(page) else { return };
    // PDFium looks through the whole text, which a hostile page can make endless
    if text.count() > MAX_CHARS {
        return;
    }
    let known = links.len();
    // SAFETY: the text page stays open until the links are closed; indices are below the counts
    // PDFium gives, and buffers have the size that is passed.
    unsafe {
        let found = FPDFLink_LoadWebLinks(text.0);
        if found.is_null() {
            return;
        }
        for i in 0..FPDFLink_CountWebLinks(found).clamp(0, MAX_LINKS as c_int) {
            let length = FPDFLink_GetURL(found, i, null_mut(), 0).clamp(0, 1 << 16);
            let mut url = vec![0u16; length as usize];
            FPDFLink_GetURL(found, i, url.as_mut_ptr(), length);
            let url = String::from_utf16_lossy(&url);
            let mut rects = Vec::new();
            for r in 0..FPDFLink_CountRects(found, i).clamp(0, MAX_LINK_RECTS as c_int) {
                let (mut left, mut top, mut right, mut bottom) = (0.0, 0.0, 0.0, 0.0);
                if FPDFLink_GetRect(found, i, r, &mut left, &mut top, &mut right, &mut bottom) != 0 {
                    rects.push(
                        page.view
                            .rect(left as f32, top as f32, right as f32, bottom as f32),
                    );
                }
            }
            // where the file has a link of its own, that one counts
            let covered = |r: &Rect| {
                let (x, y) = ((r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0);
                links[..known]
                    .iter()
                    .any(|l| l.rects.iter().any(|l| l.contains(x, y)))
            };
            if links.len() < MAX_LINKS && !rects.is_empty() && !rects.iter().any(covered) {
                links.push(Link {
                    rects,
                    target: Target::Web(url.trim_end_matches('\0').into()),
                });
            }
        }
        FPDFLink_CloseWebLinks(found);
    }
}

/// Notes the pictures and fonts among `objects`, and in what is nested in them.
///
/// # Safety
/// The objects must be null or belong to an open page.
unsafe fn look_at(
    objects: impl Iterator<Item = FPDF_PAGEOBJECT>,
    outer: &FS_MATRIX,
    nested: u8,
    left: &mut usize,
    view: View,
    images: &mut Vec<Rect>,
    fonts: &mut BTreeSet<String>,
) {
    for object in objects {
        if object.is_null() || *left == 0 {
            return;
        }
        *left -= 1;
        // SAFETY: as the caller promises; what is nested belongs to the same page.
        unsafe {
            match FPDFPageObj_GetType(object) as u32 {
                FPDF_PAGEOBJ_IMAGE if images.len() < MAX_IMAGES => {
                    let (mut l, mut b, mut r, mut t) = (0.0, 0.0, 0.0, 0.0);
                    if FPDFPageObj_GetBounds(object, &mut l, &mut b, &mut r, &mut t) != 0 {
                        let corners = [(l, b), (r, b), (l, t), (r, t)].map(|(x, y)| apply(outer, x, y));
                        let least =
                            |f: fn(&(f32, f32)) -> f32| corners.iter().map(f).fold(f32::MAX, f32::min);
                        let most = |f: fn(&(f32, f32)) -> f32| corners.iter().map(f).fold(f32::MIN, f32::max);
                        images.push(view.rect(least(|c| c.0), most(|c| c.1), most(|c| c.0), least(|c| c.1)));
                    }
                }
                FPDF_PAGEOBJ_TEXT => {
                    let font = FPDFTextObj_GetFont(object);
                    if !font.is_null() && fonts.len() < MAX_FONTS {
                        let name = bytes(|b, size| {
                            FPDFFont_GetBaseFontName(font, b.cast(), size as usize) as c_ulong
                        });
                        fonts.extend(name.filter(|n| !n.is_empty()));
                    }
                }
                FPDF_PAGEOBJ_FORM if nested < MAX_NESTED => {
                    let mut own = FS_MATRIX::default();
                    if FPDFPageObj_GetMatrix(object, &mut own) == 0 {
                        continue;
                    }
                    let count = FPDFFormObj_CountObjects(object).max(0) as c_ulong;
                    let inside = (0..count).map(|i| FPDFFormObj_GetObject(object, i));
                    // `dyn`, or the type would nest without end
                    let mut inside: Box<dyn Iterator<Item = _>> = Box::new(inside);
                    look_at(
                        &mut *inside,
                        &then(&own, outer),
                        nested + 1,
                        left,
                        view,
                        images,
                        fonts,
                    );
                }
                _ => {}
            }
        }
    }
}

fn apply(m: &FS_MATRIX, x: f32, y: f32) -> (f32, f32) {
    (m.a * x + m.c * y + m.e, m.b * x + m.d * y + m.f)
}

/// `first`, and `second` on what comes out.
fn then(first: &FS_MATRIX, second: &FS_MATRIX) -> FS_MATRIX {
    let origin = apply(second, first.e, first.f);
    FS_MATRIX {
        a: first.a * second.a + first.b * second.c,
        b: first.a * second.b + first.b * second.d,
        c: first.c * second.a + first.d * second.c,
        d: first.c * second.b + first.d * second.d,
        e: origin.0,
        f: origin.1,
    }
}

struct TextPage(FPDF_TEXTPAGE);

impl TextPage {
    /// The caller keeps the page open as long as this lives.
    fn load(page: &Page) -> Result<TextPage, Fault> {
        // SAFETY: the page is open.
        let text = unsafe { FPDFText_LoadPage(page.page) };
        if text.is_null() {
            Err(Fault::BrokenPage)
        } else {
            Ok(TextPage(text))
        }
    }

    fn count(&self) -> usize {
        // SAFETY: the text page is open.
        unsafe { FPDFText_CountChars(self.0) }.max(0) as usize
    }
}

impl Drop for TextPage {
    fn drop(&mut self) {
        // SAFETY: opened in `load`, closed only here.
        unsafe { FPDFText_ClosePage(self.0) }
    }
}

/// The engine's memory, to draw into.
pub struct Canvas {
    memory: *mut c_void,
    size: usize,
    width: u32,
    height: u32,
}

impl Canvas {
    pub fn map(memory: OwnedFd, width: u32, height: u32) -> rustix::io::Result<Canvas> {
        let size = width as usize * height as usize * 4;
        // beyond the end of the memory, writing would kill the process
        if size == 0 || rustix::fs::fstat(&memory)?.st_size < size as i64 {
            return Err(rustix::io::Errno::INVAL);
        }
        let access = ProtFlags::READ | ProtFlags::WRITE;
        // SAFETY: a new mapping, of memory whose size is sealed.
        let memory = unsafe { mmap(null_mut(), size, access, MapFlags::SHARED, &memory, 0)? };
        Ok(Canvas {
            memory,
            size,
            width,
            height,
        })
    }

    /// Copies as much of `data` to the start as there is room for.
    pub fn put(&mut self, data: &[u8]) {
        let length = data.len().min(self.size);
        // SAFETY: the mapping has `size` bytes, and `data` isn't in it.
        unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), self.memory.cast(), length) };
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        // SAFETY: mapped in `map` with this size; no bitmap over it is left (`Bitmap` borrows).
        let _ = unsafe { munmap(self.memory, self.size) };
    }
}

struct Bitmap<'a>(FPDF_BITMAP, PhantomData<&'a mut Canvas>);

impl Bitmap<'_> {
    /// White paper over the whole canvas.
    fn over(canvas: &mut Canvas) -> Result<Bitmap<'_>, Fault> {
        let (width, height) = (canvas.width as c_int, canvas.height as c_int);
        // SAFETY: the canvas has `width * 4` bytes for each of `height` rows and outlives the
        // bitmap, which borrows it.
        unsafe {
            let bitmap =
                FPDFBitmap_CreateEx(width, height, FPDFBitmap_BGRx as c_int, canvas.memory, width * 4);
            if bitmap.is_null() {
                return Err(Fault::TooLarge);
            }
            FPDFBitmap_FillRect(bitmap, 0, 0, width, height, 0xffff_ffff);
            Ok(Bitmap(bitmap, PhantomData))
        }
    }
}

impl Drop for Bitmap<'_> {
    fn drop(&mut self) {
        // SAFETY: made in `over`, destroyed only here.
        unsafe { FPDFBitmap_Destroy(self.0) }
    }
}

/// A text PDFium writes as UTF-16 with a closing zero; the call gives its size in bytes.
pub(crate) fn utf16(read: impl Fn(*mut c_void, c_ulong) -> c_ulong) -> Option<String> {
    let size = read(null_mut(), 0);
    if !(2..=MAX_STRING).contains(&size) {
        return None;
    }
    let mut text = vec![0u16; size as usize / 2];
    read(text.as_mut_ptr().cast(), text.len() as c_ulong * 2);
    let end = text.iter().position(|c| *c == 0).unwrap_or(text.len());
    Some(String::from_utf16_lossy(&text[..end]))
}

/// The same for a text of bytes.
fn bytes(read: impl Fn(*mut c_void, c_ulong) -> c_ulong) -> Option<String> {
    let size = read(null_mut(), 0);
    if !(1..=MAX_STRING).contains(&size) {
        return None;
    }
    let mut text = vec![0u8; size as usize];
    read(text.as_mut_ptr().cast(), size);
    let end = text.iter().position(|c| *c == 0).unwrap_or(text.len());
    Some(String::from_utf8_lossy(&text[..end]).into_owned())
}

/// What PDFium asks of whoever shows a form. Fields are only drawn, so nothing happens.
fn form_callbacks() -> FPDF_FORMFILLINFO {
    unsafe extern "C" fn invalidate(_: *mut FPDF_FORMFILLINFO, _: FPDF_PAGE, _: f64, _: f64, _: f64, _: f64) {
    }
    unsafe extern "C" fn cursor(_: *mut FPDF_FORMFILLINFO, _: c_int) {}
    unsafe extern "C" fn set_timer(_: *mut FPDF_FORMFILLINFO, _: c_int, _: TimerCallback) -> c_int {
        0
    }
    unsafe extern "C" fn kill_timer(_: *mut FPDF_FORMFILLINFO, _: c_int) {}
    unsafe extern "C" fn time(_: *mut FPDF_FORMFILLINFO) -> FPDF_SYSTEMTIME {
        FPDF_SYSTEMTIME::default()
    }
    unsafe extern "C" fn page(_: *mut FPDF_FORMFILLINFO, _: FPDF_DOCUMENT, _: c_int) -> FPDF_PAGE {
        null_mut()
    }
    unsafe extern "C" fn current_page(_: *mut FPDF_FORMFILLINFO, _: FPDF_DOCUMENT) -> FPDF_PAGE {
        null_mut()
    }
    unsafe extern "C" fn rotation(_: *mut FPDF_FORMFILLINFO, _: FPDF_PAGE) -> c_int {
        0
    }
    unsafe extern "C" fn named_action(_: *mut FPDF_FORMFILLINFO, _: FPDF_BYTESTRING) {}
    FPDF_FORMFILLINFO {
        version: 1,
        FFI_Invalidate: Some(invalidate),
        FFI_SetCursor: Some(cursor),
        FFI_SetTimer: Some(set_timer),
        FFI_KillTimer: Some(kill_timer),
        FFI_GetLocalTime: Some(time),
        FFI_GetPage: Some(page),
        FFI_GetCurrentPage: Some(current_page),
        FFI_GetRotation: Some(rotation),
        FFI_ExecuteNamedAction: Some(named_action),
        ..Default::default()
    }
}
