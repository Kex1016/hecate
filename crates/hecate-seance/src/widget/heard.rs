//! What the terminal core calls back with while it works through output. Nothing here may panic: these
//! run inside the library, where a panic ends the whole program.

use crate::vt::Terminal;
use crate::vt::effect::{self, ClipboardLocation, PromptKind, Replied, SemanticPromptKind};
use crate::vt::report::{ColorScheme, SizeReportSize};

use super::frame::Size;
use super::marks::Mark;
use super::plain;
use super::term::{Clipboard, Notice, Progress};

/// Answers kept for a program that asks without reading what it gets.
pub(super) const MOST_ANSWERS: usize = 1 << 20;
/// Notices, clipboard questions and marks kept between two looks at them.
const MOST: usize = 64;

#[derive(Default)]
pub(super) struct Heard {
    /// Answers for the program.
    pub out: Vec<u8>,
    /// What it is sent now is no answer it should get.
    muted: bool,
    /// What it is sent now comes from the user, who may paste as much as they like.
    pub pasting: bool,
    pub size: Size,
    pub title: bool,
    pub folder: bool,
    pub bell: bool,
    pub held: bool,
    pub reset: bool,
    pub marks: Vec<Mark>,
    pub notices: Vec<Notice>,
    pub progress: Option<Progress>,
    pub copied: Option<Clipboard>,
    pub asked: Option<Clipboard>,
}

pub(super) fn register(term: &mut Terminal<'static>, size: Size) -> super::VtResult<()> {
    term.register_effects(Heard {
        size,
        ..Heard::default()
    })?
    .with_on_pty_write()?
    .with_on_bell()?
    .with_on_render_hold()?
    .with_on_xtversion()?
    .with_on_title_changed()?
    .with_on_pwd_changed()?
    .with_on_size()?
    .with_on_color_scheme()?
    .with_on_clipboard_write()?
    .with_on_clipboard_read()?
    .with_on_desktop_notification()?
    .with_on_progress_report()?
    .with_on_semantic_prompt()?
    .with_on_reset()?;
    Ok(())
}

fn words(bytes: &[u8], max: usize) -> String {
    plain(&String::from_utf8_lossy(bytes), max)
}

impl effect::OnPtyWrite for Heard {
    fn on_pty_write<'t>(&mut self, _: &'t Terminal<'_>, data: &'t [u8]) {
        if !self.muted && (self.pasting || self.out.len() + data.len() <= MOST_ANSWERS) {
            self.out.extend_from_slice(data);
        }
    }
}

impl effect::OnBell for Heard {
    fn on_bell(&mut self, _: &Terminal<'_>) {
        self.bell = true;
    }
}

impl effect::OnRenderHold for Heard {
    fn on_render_hold(&mut self, _: &Terminal<'_>, held: bool) {
        self.held = held;
    }
}

impl effect::OnXtversion for Heard {
    fn on_xtversion<'t>(&mut self, _: &'t Terminal<'_>) -> Option<&'t [u8]> {
        Some(concat!("seance ", env!("CARGO_PKG_VERSION")).as_bytes())
    }
}

impl effect::OnTitleChanged for Heard {
    fn on_title_changed(&mut self, _: &Terminal<'_>) {
        self.title = true;
    }
}

impl effect::OnPwdChanged for Heard {
    fn on_pwd_changed(&mut self, _: &Terminal<'_>) {
        self.folder = true;
    }
}

impl effect::OnReset for Heard {
    fn on_reset(&mut self, _: &Terminal<'_>) {
        self.reset = true;
    }
}

impl effect::OnSize for Heard {
    fn on_size(&mut self, _: &Terminal<'_>) -> Option<SizeReportSize> {
        let (w, h) = self.size.cell();
        Some(SizeReportSize {
            rows: self.size.rows,
            columns: self.size.cols,
            cell_width: u32::from(w),
            cell_height: u32::from(h),
        })
    }
}

impl effect::OnColorScheme for Heard {
    fn on_color_scheme(&mut self, _: &Terminal<'_>) -> Option<ColorScheme> {
        Some(ColorScheme::Dark)
    }
}

impl effect::OnClipboardWrite for Heard {
    fn on_clipboard_write<'t>(&mut self, _: &'t Terminal<'_>, write: effect::ClipboardWrite<'t>) -> Replied {
        let primary = !matches!(write.location(), ClipboardLocation::Standard);
        let mut text = None;
        let mut any = false;
        for content in write.contents() {
            any = true;
            if text.is_none() && content.mime.starts_with(b"text/plain") {
                text = Some(String::from_utf8_lossy(content.data).into_owned());
            }
        }
        // Emptying the clipboard is nobody's business but the user's, and pictures aren't taken yet.
        let Some(text) = text.filter(|t| !t.is_empty()) else {
            let error = if any {
                effect::ClipboardWriteError::Unsupported
            } else {
                effect::ClipboardWriteError::Denied
            };
            return write.reply(Err(error)).finish();
        };
        self.copied = Some(Clipboard::Write { text, primary });
        write.reply(Ok(())).finish()
    }
}

impl effect::OnClipboardRead for Heard {
    /// The answer has to be given before this returns, and the user can't be asked that fast. So the
    /// program is told nothing now, and [`Core::answer_clipboard`](super::Core::answer_clipboard)
    /// writes the answer later. That works for OSC 52, which is one line; the newer protocol is
    /// refused, and programs that know it fall back.
    fn on_clipboard_read<'t>(&mut self, _: &'t Terminal<'_>, read: effect::ClipboardRead<'t>) -> Replied {
        let newer = read.list()
            || !read.name().is_empty()
            || read.can_remember()
            || !read.mimes().eq([&b"text/plain"[..]]);
        // a second question while the first waits is refused, so answers can't get mixed up
        if !newer && self.asked.is_none() {
            let primary = !matches!(read.location(), ClipboardLocation::Standard);
            self.asked = Some(Clipboard::Read { primary });
            self.muted = true;
        }
        let replied = read.reply(Err(effect::ClipboardReadError::Denied)).finish();
        self.muted = false;
        replied
    }
}

impl effect::OnDesktopNotification for Heard {
    fn on_desktop_notification<'t>(&mut self, _: &'t Terminal<'_>, notice: effect::DesktopNotification<'t>) {
        if self.notices.len() < MOST {
            self.notices.push(Notice {
                title: words(notice.title(), 120),
                body: words(notice.body(), 500),
            });
        }
    }
}

impl effect::OnProgressReport for Heard {
    fn on_progress_report<'t>(&mut self, _: &'t Terminal<'_>, report: effect::ProgressReport<'t>) {
        use effect::ProgressState as S;
        let part = report.progress().unwrap_or(0).min(100);
        self.progress = match report.state() {
            Ok(S::Remove) => Some(Progress::None),
            Ok(S::Set) => Some(Progress::Part(part)),
            Ok(S::Error) => Some(Progress::Failed(part)),
            Ok(S::Pause) => Some(Progress::Paused(part)),
            Ok(S::Indeterminate) => Some(Progress::Busy),
            _ => return,
        };
    }
}

impl effect::OnSemanticPrompt for Heard {
    fn on_semantic_prompt<'t>(&mut self, _: &'t Terminal<'_>, mark: effect::SemanticPrompt<'t>) {
        let Ok(kind) = mark.kind() else { return };
        if kind == SemanticPromptKind::PromptStart && !matches!(mark.prompt_kind(), Ok(PromptKind::Primary)) {
            return;
        }
        if self.marks.len() < MOST {
            self.marks.push(Mark {
                kind,
                code: mark.exit_code(),
                text: words(mark.command(), 1000),
            });
        }
    }
}
