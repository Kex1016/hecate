//! A form's fields, highlights, and the copy they are saved in. All of it changes only this
//! process's own copy of the document in memory; the file stays as it is.

use std::ffi::{c_int, c_ulong, c_void};
use std::fs::File;
use std::os::unix::fs::FileExt;

use hecate_lectern_engine::proto::{Fault, MAX_ADDED, MAX_ALL_OPTIONS, MAX_FIELDS, MAX_OPTIONS};
use hecate_lectern_engine::{Choices, Field, FieldKind, Fill, Highlight, MAX_FIELD_TEXT, Rect};

use crate::ffi::*;
use crate::pdf::{Canvas, Page, Pdf, utf16};

/// The most of what [`write_block`] compares at a time.
const PIECE: usize = 1 << 16;

/// An annotation, closed when it is dropped. The page it is on has to stay open meanwhile.
struct Annotation(FPDF_ANNOTATION);

impl Annotation {
    fn on(page: &Page, index: c_int) -> Option<Annotation> {
        // SAFETY: the page is open; PDFium checks the index.
        let annotation = unsafe { FPDFPage_GetAnnot(page.page, index) };
        (!annotation.is_null()).then_some(Annotation(annotation))
    }

    /// Where it is, if it can be seen there. A file can have fields that only its scripts show, and
    /// nothing may be typed into a place that doesn't show it.
    fn seen(&self, page: &Page) -> Option<Rect> {
        const UNSEEN: u32 = FPDF_ANNOT_FLAG_INVISIBLE | FPDF_ANNOT_FLAG_HIDDEN | FPDF_ANNOT_FLAG_NOVIEW;
        let mut r = FS_RECTF::default();
        // SAFETY: the annotation is open.
        let (flags, placed) = unsafe { (FPDFAnnot_GetFlags(self.0), FPDFAnnot_GetRect(self.0, &mut r)) };
        let rect = page.view.rect(r.left, r.top, r.right, r.bottom);
        (flags as u32 & UNSEEN == 0 && placed != 0 && page.view.shows(&rect)).then_some(rect)
    }
}

impl Drop for Annotation {
    fn drop(&mut self) {
        // SAFETY: opened in `on` or `highlight`, closed only here.
        unsafe { FPDFPage_CloseAnnot(self.0) }
    }
}

/// A copy of the document: what it shares with the file from the start, and the rest.
#[derive(Default)]
pub struct Copy {
    same: u64,
    more: Vec<u8>,
}

impl Copy {
    pub fn lengths(&self) -> (u64, u64) {
        (self.same, self.more.len() as u64)
    }

    pub fn take(&self, from: u64, length: u32, canvas: &mut Canvas) -> Result<(), Fault> {
        let from = usize::try_from(from).map_err(|_| Fault::TooLarge)?;
        let part = from
            .checked_add(length as usize)
            .and_then(|end| self.more.get(from..end))
            .ok_or(Fault::TooLarge)?;
        canvas.put(part);
        Ok(())
    }
}

/// Where PDFium writes to. The first field is what it knows of.
#[repr(C)]
struct Writer<'a> {
    calls: FPDF_FILEWRITE,
    file: &'a File,
    length: u64,
    copy: Copy,
    room: usize,
}

unsafe extern "C" fn write_block(this: *mut FPDF_FILEWRITE, data: *const c_void, size: c_ulong) -> c_int {
    if size == 0 {
        return 1;
    }
    // SAFETY: `this` is the first field of the `Writer` that `Pdf::save` passed, which nothing
    // else uses meanwhile, and PDFium's data has `size` bytes.
    let (writer, mut data) = unsafe {
        (
            &mut *this.cast::<Writer>(),
            std::slice::from_raw_parts(data.cast::<u8>(), size as usize),
        )
    };
    writer.write(&mut data).into()
}

impl Writer<'_> {
    /// Notes how long what is written is the same as the file, and keeps the rest.
    fn write(&mut self, data: &mut &[u8]) -> bool {
        let copy = &mut self.copy;
        let mut ours = [0; PIECE];
        while copy.more.is_empty() && !data.is_empty() && copy.same < self.length {
            let left = usize::try_from(self.length - copy.same).unwrap_or(PIECE);
            let piece = PIECE.min(data.len()).min(left);
            if self.file.read_exact_at(&mut ours[..piece], copy.same).is_err() {
                break;
            }
            let same = ours[..piece]
                .iter()
                .zip(&**data)
                .take_while(|(a, b)| a == b)
                .count();
            copy.same += same as u64;
            *data = &data[same..];
            if same < piece {
                break;
            }
        }
        if copy.more.len() + data.len() > self.room || copy.more.try_reserve(data.len()).is_err() {
            return false;
        }
        copy.more.extend_from_slice(data);
        true
    }
}

/// Renames the key of the form in XML, which has no other name of that length: what it stood for
/// is then no part of the form. False when it isn't in there.
fn without_xfa(pdf: &mut [u8]) -> bool {
    let regular = |b: &&u8| !b.is_ascii_whitespace() && **b != 0 && !b"()<>[]{}/%".contains(b);
    let mut found = false;
    let mut at = 0;
    while at < pdf.len() {
        let left = &pdf[at..];
        at += match left[0] {
            b'%' => left.iter().take_while(|b| !matches!(b, b'\r' | b'\n')).count(),
            b'(' => text_length(left),
            b'/' => {
                let length = 1 + left[1..].iter().take_while(regular).count();
                if &left[..length] == b"/XFA" {
                    pdf[at + 1..at + 4].copy_from_slice(b"xfa");
                    found = true;
                }
                length
            }
            // a word is read whole, so that one with "stream" in it isn't taken for a stream
            ref b if regular(&b) => {
                let length = left.iter().take_while(regular).count();
                let data = &left[length..];
                if &left[..length] == b"stream" && matches!(data.first(), Some(b'\r' | b'\n')) {
                    let end = data.windows(9).position(|w| w == b"endstream");
                    end.map_or(left.len(), |end| length + end + 9)
                } else {
                    length
                }
            }
            _ => 1,
        };
    }
    found
}

/// How long the text is that begins with this parenthesis.
fn text_length(pdf: &[u8]) -> usize {
    let (mut open, mut at) = (0, 0);
    while at < pdf.len() {
        match pdf[at] {
            b'\\' => at += 1,
            b'(' => open += 1,
            b')' => open -= 1,
            _ => {}
        }
        at += 1;
        if open == 0 {
            break;
        }
    }
    at
}

/// UTF-16 with a closing zero, as PDFium takes texts.
fn wide(text: &str) -> Vec<u16> {
    let units = text.encode_utf16().filter(|u| *u != 0);
    units.chain([0]).collect()
}

impl Pdf<'_> {
    pub fn fields(&mut self, index: u32) -> Result<Vec<Field>, Fault> {
        let form = self.form;
        let page = self.page(index)?;
        let mut out = Vec::new();
        if form.is_null() {
            return Ok(out);
        }
        let mut options_left = MAX_ALL_OPTIONS;
        // SAFETY: the page is open.
        let count = unsafe { FPDFPage_GetAnnotCount(page.page) };
        for id in 0..count.max(0) {
            if out.len() == MAX_FIELDS {
                break;
            }
            let Some(annotation) = Annotation::on(page, id) else {
                continue;
            };
            let Some(rect) = annotation.seen(page) else {
                continue;
            };
            if let Some(kind) = kind(form, &annotation, &mut options_left) {
                // SAFETY: the annotation and the form are open.
                let (flags, name, label) = unsafe {
                    (
                        FPDFAnnot_GetFormFieldFlags(form, annotation.0) as u32,
                        utf16(|b, size| FPDFAnnot_GetFormFieldName(form, annotation.0, b.cast(), size)),
                        utf16(|b, size| {
                            FPDFAnnot_GetFormFieldAlternateName(form, annotation.0, b.cast(), size)
                        }),
                    )
                };
                out.push(Field {
                    id: id as u32,
                    rect,
                    name: name.unwrap_or_default(),
                    label,
                    kind,
                    read_only: flags & FPDF_FORMFLAG_READONLY != 0,
                    required: flags & FPDF_FORMFLAG_REQUIRED != 0,
                });
            }
        }
        Ok(out)
    }

    /// Fills a field in the way a person at PDFium's own form would, so that what it looks like
    /// and the other fields of the same name follow.
    pub fn fill(&mut self, index: u32, field: u32, fill: &Fill) -> Result<(), Fault> {
        let form = self.form;
        let page = self.page(index)?;
        if form.is_null() {
            return Err(Fault::NotAField);
        }
        let id = c_int::try_from(field).map_err(|_| Fault::NotAField)?;
        let annotation = Annotation::on(page, id).ok_or(Fault::NotAField)?;
        annotation.seen(page).ok_or(Fault::NotAField)?;
        let kind = kind(form, &annotation, &mut { MAX_ALL_OPTIONS }).ok_or(Fault::NotAField)?;
        // SAFETY: the form, the page and the annotation are open, texts end in a zero, and the
        // focus is given back before the annotation is closed.
        unsafe {
            let flags = FPDFAnnot_GetFormFieldFlags(form, annotation.0) as u32;
            if flags & FPDF_FORMFLAG_READONLY != 0 || FORM_SetFocusedAnnot(form, annotation.0) == 0 {
                return Err(Fault::NotAField);
            }
            let took = match (&kind, fill) {
                (FieldKind::Text { .. } | FieldKind::Choice { writable: true, .. }, Fill::Text(text)) => {
                    let text: String = text.chars().take(MAX_FIELD_TEXT).collect();
                    // its own editor starts a new line at a carriage return
                    let mut text = wide(&text.replace('\n', "\r"));
                    FORM_SelectAllText(form, page.page);
                    FORM_ReplaceSelection(form, page.page, text.as_mut_ptr());
                    true
                }
                (FieldKind::Check { on }, Fill::On(wanted)) => {
                    on == wanted || FORM_OnChar(form, page.page, ' ' as c_int, 0) != 0
                }
                // one of them stays on, as in every form
                (FieldKind::Radio { on, .. }, Fill::On(true)) => {
                    *on || FORM_OnChar(form, page.page, ' ' as c_int, 0) != 0
                }
                (FieldKind::Choice { options, .. }, Fill::Chosen(chosen)) => match chosen[..] {
                    [one] if (one as usize) < options.len() => {
                        FORM_SetIndexSelected(form, page.page, one as c_int, 1) != 0
                    }
                    _ => false,
                },
                (FieldKind::List { options, many, .. }, Fill::Chosen(chosen))
                    if *many || chosen.len() <= 1 =>
                {
                    for i in 0..options.len() as u32 {
                        let on = chosen.contains(&i);
                        if !on || *many {
                            FORM_SetIndexSelected(form, page.page, i as c_int, on.into());
                        }
                    }
                    match chosen[..] {
                        [one] if !many => FORM_SetIndexSelected(form, page.page, one as c_int, 1) != 0,
                        _ => true,
                    }
                }
                _ => false,
            };
            // this is what puts it into the document
            FORM_ForceToKillFocus(form);
            if !took {
                return Err(Fault::NotAField);
            }
        }
        self.filled = true;
        Ok(())
    }

    pub fn mark(&mut self, marks: &[Highlight]) -> Result<(), Fault> {
        for mark in marks {
            highlight(self.page(mark.page)?, mark)?;
            self.marked.insert(mark.page);
        }
        Ok(())
    }

    /// Writes the document into memory: what is new after what the file has already, or all of it
    /// anew.
    pub fn save(&mut self, anew: bool) -> Result<Copy, Fault> {
        // SAFETY: the document is open.
        let twice = unsafe { FPDF_GetFormType(self.doc) } as u32;
        let twice = matches!(twice, FORMTYPE_XFA_FULL | FORMTYPE_XFA_FOREGROUND);
        if !(self.filled && twice) {
            return self.write(anew, false);
        }
        // Such a file has its form two times, and the one in XML, which isn't filled in, is the one
        // that Adobe's programs show. Without it they show the one everyone else shows.
        let mut copy = self.write(anew, anew)?;
        if !without_xfa(&mut copy.more) && !anew {
            // where the form is in the part that is taken from the file
            copy = self.write(true, true)?;
            without_xfa(&mut copy.more);
        }
        Ok(copy)
    }

    /// `whole` keeps all of the copy, the part that is as in the file too.
    fn write(&mut self, anew: bool, whole: bool) -> Result<Copy, Fault> {
        // PDFium draws highlights when a page is opened, and only drawn ones show everywhere
        self.pages.clear();
        for page in std::mem::take(&mut self.marked) {
            self.page(page)?;
        }
        let length = self.length();
        let compared = if whole { 0 } else { length };
        let mut writer = Writer {
            calls: FPDF_FILEWRITE {
                version: 1,
                WriteBlock: Some(write_block),
            },
            file: self.file(),
            length: compared,
            copy: Copy::default(),
            room: usize::try_from(length + MAX_ADDED).unwrap_or(usize::MAX),
        };
        let flags = if anew {
            FPDF_NO_INCREMENTAL
        } else {
            FPDF_INCREMENTAL
        };
        // SAFETY: the document is open, and PDFium only passes `calls` back to `write_block`.
        // The pointer is one to all of the writer.
        let saved = unsafe { FPDF_SaveAsCopy(self.doc, (&raw mut writer).cast(), flags as FPDF_DWORD) };
        if saved == 0 {
            return Err(Fault::TooLarge);
        }
        Ok(writer.copy)
    }
}

fn kind(form: FPDF_FORMHANDLE, annotation: &Annotation, options_left: &mut usize) -> Option<FieldKind> {
    let at = annotation.0;
    // SAFETY: the form and the annotation are open; so for all calls below. Buffers have the
    // size that is passed, and indices are below the count.
    unsafe {
        if FPDFAnnot_GetSubtype(at) as u32 != FPDF_ANNOT_WIDGET {
            return None;
        }
        let flags = FPDFAnnot_GetFormFieldFlags(form, at) as u32;
        let value =
            || utf16(|b, size| FPDFAnnot_GetFormFieldValue(form, at, b.cast(), size)).unwrap_or_default();
        let mut options = || {
            let count = FPDFAnnot_GetOptionCount(form, at).max(0) as usize;
            let count = count.min(MAX_OPTIONS).min(*options_left);
            *options_left -= count;
            Choices::new((0..count as c_int).map(|i| {
                utf16(|b, size| FPDFAnnot_GetOptionLabel(form, at, i, b.cast(), size)).unwrap_or_default()
            }))
        };
        Some(match FPDFAnnot_GetFormFieldType(form, at) as u32 {
            FPDF_FORMFIELD_TEXTFIELD => {
                let mut longest = 0.0;
                let limited = FPDFAnnot_GetNumberValue(at, c"MaxLen".as_ptr(), &mut longest) != 0;
                FieldKind::Text {
                    value: value(),
                    lines: flags & FPDF_FORMFLAG_TEXT_MULTILINE != 0,
                    secret: flags & FPDF_FORMFLAG_TEXT_PASSWORD != 0,
                    longest: (limited && longest >= 1.0).then_some(longest as u32),
                }
            }
            FPDF_FORMFIELD_CHECKBOX => FieldKind::Check {
                on: FPDFAnnot_IsChecked(form, at) != 0,
            },
            FPDF_FORMFIELD_RADIOBUTTON => FieldKind::Radio {
                on: FPDFAnnot_IsChecked(form, at) != 0,
                value: utf16(|b, size| FPDFAnnot_GetFormFieldExportValue(form, at, b.cast(), size))
                    .unwrap_or_default(),
            },
            FPDF_FORMFIELD_COMBOBOX => FieldKind::Choice {
                value: value(),
                options: options(),
                writable: flags & FPDF_FORMFLAG_CHOICE_EDIT != 0,
            },
            FPDF_FORMFIELD_LISTBOX => {
                let options = options();
                let chosen = |i: &u32| FPDFAnnot_IsOptionSelected(form, at, *i as c_int) != 0;
                FieldKind::List {
                    chosen: (0..options.len() as u32).filter(chosen).collect(),
                    options,
                    many: flags & FPDF_FORMFLAG_CHOICE_MULTI_SELECT != 0,
                }
            }
            FPDF_FORMFIELD_PUSHBUTTON => FieldKind::Button,
            FPDF_FORMFIELD_SIGNATURE => FieldKind::Signature,
            _ => return None,
        })
    }
}

fn highlight(page: &Page, mark: &Highlight) -> Result<(), Fault> {
    // SAFETY: the page is open.
    let annotation = Annotation(unsafe { FPDFPage_CreateAnnot(page.page, FPDF_ANNOT_HIGHLIGHT as c_int) });
    if annotation.0.is_null() {
        return Err(Fault::BrokenPage);
    }
    let at = annotation.0;
    let mut all: Option<FS_RECTF> = None;
    let [red, green, blue] = mark.colour.map(u32::from);
    // SAFETY: the annotation is open, and what is passed lives through each call.
    let done = unsafe {
        let mut done = FPDFAnnot_SetColor(
            at,
            FPDFANNOT_COLORTYPE_FPDFANNOT_COLORTYPE_Color,
            red,
            green,
            blue,
            255,
        ) != 0
            && FPDFAnnot_SetFlags(at, FPDF_ANNOT_FLAG_PRINT as c_int) != 0;
        for rect in &mark.rects {
            let r = page.view.back(rect);
            let quad = FS_QUADPOINTSF {
                x1: r.left,
                y1: r.top,
                x2: r.right,
                y2: r.top,
                x3: r.left,
                y3: r.bottom,
                x4: r.right,
                y4: r.bottom,
            };
            done &= FPDFAnnot_AppendAttachmentPoints(at, &quad) != 0;
            let all = all.get_or_insert(r);
            all.left = all.left.min(r.left);
            all.bottom = all.bottom.min(r.bottom);
            all.right = all.right.max(r.right);
            all.top = all.top.max(r.top);
        }
        done &= all.is_some_and(|r| FPDFAnnot_SetRect(at, &r) != 0);
        if !mark.note.is_empty() {
            let note = wide(&mark.note.replace('\n', "\r"));
            done &= FPDFAnnot_SetStringValue(at, c"Contents".as_ptr(), note.as_ptr()) != 0;
        }
        done
    };
    if done { Ok(()) } else { Err(Fault::BrokenPage) }
}
