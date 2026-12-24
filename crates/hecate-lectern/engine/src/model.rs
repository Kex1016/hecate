//! What a document is made of, as the app sees it.
//!
//! Every position is in points (1/72 inch) from the top left corner of the page the way it is
//! shown, with the page's own rotation already applied and `y` growing downwards.

use std::ops::Range;

use serde::{Deserialize, Serialize};

use crate::proto::{MAX_FONTS, MAX_IMAGES, MAX_LINK_RECTS, MAX_LINKS, at_most};

/// The most pages a document is shown with.
pub const MAX_PAGES: u32 = 100_000;
/// The longest side of a page in points. The format's own limit is 14,400.
pub const MAX_SIDE: f32 = 14_400.0;
/// The largest page, in pixels a side, that a [`RenderRequest`] may ask for a part of.
pub const MAX_PAGE_PIXELS: u32 = 100_000;

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Rect {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl Rect {
    pub fn new(left: f32, top: f32, right: f32, bottom: f32) -> Self {
        Rect {
            left,
            top,
            right,
            bottom,
        }
    }

    pub fn width(&self) -> f32 {
        self.right - self.left
    }

    pub fn height(&self) -> f32 {
        self.bottom - self.top
    }

    pub fn is_empty(&self) -> bool {
        // also true for NaN
        !(self.width() > 0.0 && self.height() > 0.0)
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }

    pub fn union(&self, other: &Rect) -> Rect {
        Rect {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }

    /// The rectangle with its sides in order and on the page's scale, or an empty one if a side
    /// isn't a number. The helper's numbers come from the file, so nothing is taken as it is.
    pub(crate) fn sane(self) -> Rect {
        let sides = [self.left, self.top, self.right, self.bottom];
        if sides.iter().any(|s| !s.is_finite()) {
            return Rect::default();
        }
        let [l, t, r, b] = sides.map(|s| s.clamp(-MAX_SIDE, 2.0 * MAX_SIDE));
        Rect {
            left: l.min(r),
            top: t.min(b),
            right: l.max(r),
            bottom: t.max(b),
        }
    }
}

/// How the reader turned the page, clockwise, on top of the page's own rotation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum Rotation {
    #[default]
    None,
    Quarter,
    Half,
    ThreeQuarters,
}

impl Rotation {
    pub fn clockwise(self) -> Self {
        match self {
            Rotation::None => Rotation::Quarter,
            Rotation::Quarter => Rotation::Half,
            Rotation::Half => Rotation::ThreeQuarters,
            Rotation::ThreeQuarters => Rotation::None,
        }
    }

    pub fn counter_clockwise(self) -> Self {
        self.clockwise().clockwise().clockwise()
    }

    pub fn is_sideways(self) -> bool {
        matches!(self, Rotation::Quarter | Rotation::ThreeQuarters)
    }

    /// Where `rect` of an unturned page of this size is once the page is turned.
    pub fn rect(self, rect: Rect, width: f32, height: f32) -> Rect {
        let Rect {
            left: l,
            top: t,
            right: r,
            bottom: b,
        } = rect;
        match self {
            Rotation::None => rect,
            Rotation::Quarter => Rect::new(height - b, l, height - t, r),
            Rotation::Half => Rect::new(width - r, height - b, width - l, height - t),
            Rotation::ThreeQuarters => Rect::new(t, width - r, b, width - l),
        }
    }

    /// Where a point of the turned page is on the unturned page of this size: the pointer's way
    /// back to [`PageText::char_at`](crate::PageText::char_at).
    pub fn point_back(self, x: f32, y: f32, width: f32, height: f32) -> (f32, f32) {
        match self {
            Rotation::None => (x, y),
            Rotation::Quarter => (y, height - x),
            Rotation::Half => (width - x, height - y),
            Rotation::ThreeQuarters => (width - y, x),
        }
    }
}

/// A page's size and its printed number.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PageInfo {
    pub width: f32,
    pub height: f32,
    /// The number the document gives the page ("iv", "A-3"), when it numbers them itself.
    pub label: Option<String>,
}

impl PageInfo {
    /// The whole page in pixels at `scale` pixels a point, for [`RenderRequest::size`].
    pub fn pixels(&self, scale: f32, rotation: Rotation) -> (u32, u32) {
        let side = |points: f32| ((points * scale).round() as u32).clamp(1, MAX_PAGE_PIXELS);
        let (w, h) = (side(self.width), side(self.height));
        if rotation.is_sideways() { (h, w) } else { (w, h) }
    }
}

/// A part of a page in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Area {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// A page to draw.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RenderRequest {
    pub page: u32,
    /// The whole page in pixels, turned; see [`PageInfo::pixels`].
    pub size: (u32, u32),
    /// Only this part of it, for a page zoomed past the screen.
    pub area: Option<Area>,
    pub rotation: Rotation,
}

impl RenderRequest {
    pub fn new(page: u32, size: (u32, u32)) -> Self {
        RenderRequest {
            page,
            size,
            area: None,
            rotation: Rotation::None,
        }
    }

    pub(crate) fn output(&self) -> (u32, u32) {
        self.area.map_or(self.size, |a| (a.width, a.height))
    }

    /// The bytes the picture takes, if the request is one that can be drawn.
    pub(crate) fn bytes(&self, max_pixels: u32) -> Option<usize> {
        let fits = |side: u32| (1..=MAX_PAGE_PIXELS).contains(&side);
        if !fits(self.size.0) || !fits(self.size.1) {
            return None;
        }
        if let Some(a) = self.area
            && (a.x.checked_add(a.width)? > self.size.0 || a.y.checked_add(a.height)? > self.size.1)
        {
            return None;
        }
        let (w, h) = self.output();
        let pixels = u64::from(w) * u64::from(h);
        (pixels > 0 && pixels <= u64::from(max_pixels)).then_some(pixels as usize * 4)
    }
}

/// A drawn page: opaque RGBA rows without padding, on white paper.
#[derive(Clone, PartialEq, Eq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl std::fmt::Debug for Image {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Image({}x{})", self.width, self.height)
    }
}

/// The file's facts, as the file states them. None of it is checked.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Info {
    pub pages: u32,
    /// 14 for PDF 1.4.
    pub version: Option<u32>,
    pub title: Option<String>,
    pub author: Option<String>,
    pub subject: Option<String>,
    pub keywords: Option<String>,
    pub creator: Option<String>,
    pub producer: Option<String>,
    /// As written in the file, usually `D:20261223101500+01'00'`.
    pub created: Option<String>,
    pub modified: Option<String>,
    pub encrypted: bool,
    /// What the file's owner allows. A request, not a lock: the pages are readable either way.
    pub may_print: bool,
    pub may_copy: bool,
    pub form: Form,
    pub signatures: u32,
    pub attachments: u32,
    /// Scripts the file brings. They are counted and never run: the library is built without
    /// a script engine.
    pub scripts: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Form {
    #[default]
    None,
    Fields,
    /// A form in XML (XFA), which only Adobe's own programs show. Most files bring it a second time
    /// as fields, and those can be filled in.
    Xfa,
}

/// A place in the document. The position is in the page's own coordinates, which only the page
/// can turn into a [`Place`]: ask [`Document::locate`](crate::Document::locate).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Dest {
    pub page: u32,
    pub(crate) x: Option<f32>,
    pub(crate) y: Option<f32>,
    /// The zoom the file asks for, 1.0 being 100 %.
    pub zoom: Option<f32>,
}

impl Dest {
    /// For the helper, which reads these from the file.
    pub fn from_file(page: u32, x: Option<f32>, y: Option<f32>, zoom: Option<f32>) -> Self {
        Dest { page, x, y, zoom }
    }

    pub fn file_position(&self) -> (Option<f32>, Option<f32>) {
        (self.x, self.y)
    }

    pub(crate) fn sane(self) -> Dest {
        let finite = |v: Option<f32>| v.filter(|v| v.is_finite());
        Dest {
            page: self.page,
            x: finite(self.x),
            y: finite(self.y),
            zoom: finite(self.zoom).filter(|z| (0.01..=64.0).contains(z)),
        }
    }
}

/// Where a [`Dest`] is on its page.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Place {
    pub page: u32,
    pub x: Option<f32>,
    pub y: Option<f32>,
}

/// Where a link or a line of the contents leads.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Target {
    Page(Dest),
    /// An `http`, `https` or `mailto` address. Open it only when the person asks.
    Web(String),
    /// Anything else: another file, a program, an address of another kind. To be shown, never
    /// to be opened.
    Refused(String),
    /// A line of the contents that leads nowhere.
    Nowhere,
}

/// The longest address a link may have.
const MAX_ADDRESS: usize = 8192;
/// The longest name of a site, in the way names are looked up.
const MAX_SITE: usize = 253;

impl Target {
    /// Decides on this side of the wall what counts as a web address. The helper reads hostile
    /// files, so its word isn't taken for it.
    pub(crate) fn sane(self, pages: u32) -> Target {
        match self {
            Target::Page(dest) if dest.page < pages => Target::Page(dest.sane()),
            Target::Page(_) | Target::Nowhere => Target::Nowhere,
            Target::Web(address) | Target::Refused(address) => match web_address(&address) {
                Some(address) => Target::Web(address),
                None => Target::Refused(one_line(&address, 300)),
            },
        }
    }
}

/// The address if it is one that may be opened, in plain ASCII as the standard for addresses asks.
/// What people write into the path in other scripts is spelled out as `%…`, which also shows
/// characters that would otherwise not be seen. In the name of the site or the person it is refused.
fn web_address(address: &str) -> Option<String> {
    let (scheme, rest) = address.split_once(':')?;
    let path = match scheme.to_ascii_lowercase().as_str() {
        "http" | "https" => {
            let site = rest.strip_prefix("//")?;
            if !site.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '[') {
                return None;
            }
            let end = site.find(['/', '?', '#']).unwrap_or(site.len());
            // browsers take a backslash for a slash, others don't, and no name is longer than that
            if site[..end].contains('\\') || site_of(address)?.len() > MAX_SITE {
                return None;
            }
            address.len() - site.len() + end
        }
        "mailto" if is_message(rest) => address.len() - rest.len() + rest.find('?').unwrap_or(rest.len()),
        _ => return None,
    };
    let (front, path) = address.split_at(path);
    let mut out = front.to_owned();
    for c in path.chars() {
        if c.is_ascii() {
            out.push(c);
        } else {
            let mut bytes = [0; 4];
            out.extend(c.encode_utf8(&mut bytes).bytes().map(|b| format!("%{b:02X}")));
        }
    }
    (out.len() <= MAX_ADDRESS && out.chars().all(|c| c.is_ascii_graphic())).then_some(out)
}

/// The name of the site that a web address leads to, as browsers read it: without who signs in there
/// (`https://www.bank.example@evil.example/`) and without the port. Nothing for a letter.
pub fn site_of(address: &str) -> Option<&str> {
    let (scheme, rest) = address.split_once("://")?;
    if !["http", "https"].iter().any(|s| scheme.eq_ignore_ascii_case(s)) {
        return None;
    }
    let site = rest.split(['/', '\\', '?', '#']).next()?;
    let site = site.rsplit('@').next()?;
    if site.starts_with('[') {
        return Some(site.split_inclusive(']').next().unwrap_or(site));
    }
    Some(site.split(':').next().unwrap_or(site))
}

/// Whether what follows `mailto:` only fills in a message. Some mail programs know more fields, such
/// as `attach`, which adds a file of the sender's choice to the letter.
fn is_message(rest: &str) -> bool {
    let (to, fields) = rest.split_once('?').unwrap_or((rest, ""));
    let one_line = |value: &str| {
        let value = value.to_ascii_lowercase();
        !value.contains("%0a") && !value.contains("%0d")
    };
    let field = |field: &str| {
        let (name, value) = field.split_once('=').unwrap_or((field, ""));
        match name.to_ascii_lowercase().as_str() {
            "to" | "cc" | "bcc" | "subject" => one_line(value),
            "body" => true,
            _ => false,
        }
    };
    !rest.is_empty()
        && !rest.starts_with('/')
        && one_line(to)
        && fields.split('&').filter(|f| !f.is_empty()).all(field)
}

/// Characters that aren't seen, or that change how the text around them reads: all that Unicode calls
/// default-ignorable (DerivedCoreProperties.txt), and the marks for annotations.
fn is_invisible(c: char) -> bool {
    matches!(c,
        '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}'..='\u{1160}' | '\u{17b4}'..='\u{17b5}'
        | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}' | '\u{ffa0}'
        | '\u{fff0}'..='\u{fffb}' | '\u{1bca0}'..='\u{1bca3}' | '\u{1d173}'..='\u{1d17a}'
        | '\u{e0000}'..='\u{e0fff}')
}

/// Text from the file made fit for one line of ours: no control characters, no direction
/// overrides, runs of space as one, at most `max` characters.
pub fn one_line(text: &str, max: usize) -> String {
    let mut out = String::new();
    let mut count = 0;
    for word in text
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|w| !w.is_empty())
    {
        if count > 0 {
            out.push(' ');
            count += 1;
        }
        for c in word.chars().filter(|c| !is_invisible(*c)) {
            if count >= max {
                out.push('…');
                return out;
            }
            out.push(c);
            count += 1;
        }
    }
    out
}

/// One line of the contents.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OutlineItem {
    pub title: String,
    /// 0 for the top level. The items are in reading order, so the children of an item are the
    /// deeper ones right after it.
    pub depth: u16,
    /// Whether the file wants its children shown at first.
    pub open: bool,
    pub target: Target,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Link {
    /// More than one when the link's text breaks over lines.
    #[serde(deserialize_with = "at_most::<_, _, MAX_LINK_RECTS>")]
    pub rects: Vec<Rect>,
    pub target: Target,
}

/// What lies on a page besides its text.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct PageItems {
    #[serde(deserialize_with = "at_most::<_, _, MAX_LINKS>")]
    pub links: Vec<Link>,
    /// Where the pictures are, for dark pages.
    #[serde(deserialize_with = "at_most::<_, _, MAX_IMAGES>")]
    pub images: Vec<Rect>,
    /// The names of the fonts the page uses, each once.
    #[serde(deserialize_with = "at_most::<_, _, MAX_FONTS>")]
    pub fonts: Vec<String>,
}

/// One match of a search on a page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Match {
    /// The characters of the page's [`PageText`](crate::PageText) it covers.
    pub range: Range<usize>,
    /// The line around it, for a list of results: what comes before, the match, what follows.
    pub before: String,
    pub hit: String,
    pub after: String,
}

/// What a search found on one page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageMatches {
    pub page: u32,
    pub matches: Vec<Match>,
    pub searched: Searched,
}

/// Whether "no matches" means that the words aren't there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Searched {
    Yes,
    /// The page has no text, as in a scan.
    NoText,
    /// The page has more text than is read, and only the start was searched.
    Partly,
    Failed(crate::Error),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turning_a_point_back_undoes_turning_a_rect() {
        let (w, h) = (200.0, 300.0);
        let dot = Rect::new(20.0, 40.0, 30.0, 45.0);
        let mut turn = Rotation::None;
        for _ in 0..4 {
            let r = turn.rect(dot, w, h);
            let mid = turn.point_back((r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0, w, h);
            assert_eq!(mid, (25.0, 42.5), "{turn:?}");
            assert_eq!(turn.clockwise().counter_clockwise(), turn);
            turn = turn.clockwise();
        }
        // a quarter clockwise brings the left edge to the top
        assert_eq!(
            Rotation::Quarter.rect(Rect::new(0.0, 0.0, 10.0, 300.0), w, h).top,
            0.0
        );
        assert_eq!(
            Rotation::Quarter
                .rect(Rect::new(0.0, 0.0, 200.0, 10.0), w, h)
                .right,
            h
        );
    }

    #[test]
    fn only_web_addresses_can_be_opened() {
        let kind = |s: &str| match Target::Web(s.into()).sane(10) {
            Target::Web(_) => "web",
            Target::Refused(_) => "refused",
            _ => "other",
        };
        for ok in [
            "https://example.org/a?b=c#d",
            "HTTP://example.org",
            "mailto:a@example.org",
            "http://[::1]/",
        ] {
            assert_eq!(kind(ok), "web", "{ok}");
        }
        for bad in [
            "file:///etc/passwd",
            "javascript:alert(1)",
            "https:example.org",
            "https:///etc/passwd",
            "https://-oProxyCommand=x",
            "https://example.org/\n--flag",
            "--help",
            "example.org",
            "smb://host/share",
            "mailto:",
            "mailto:a@example.org?attach=/home/me/.ssh/id_ed25519",
            "mailto:a@example.org?subject=x&Attachment=/etc/passwd",
            "mailto:a@example.org?body=x&amp;attach=/etc/passwd",
            "mailto:a@example.org?subject=x%0AAttach:%20y",
            "mailto:%0abcc:x@example.org",
            "https://bank\u{ad}.example/",
            "https://evil.example\\@bank.example/",
            "https://b\u{430}nk.example/",
            "mailto:\u{3164}a@example.org",
            "",
        ] {
            assert_eq!(kind(bad), "refused", "{bad:?}");
        }
        assert_eq!(kind(&format!("https://e.org/{}", "a".repeat(9000))), "refused");
        assert_eq!(kind(&format!("https://{}.org/", "a.".repeat(125))), "refused");
        for (address, site) in [
            ("https://example.org/a?b=c@d", Some("example.org")),
            ("HTTP://a:b@example.org:80#x", Some("example.org")),
            ("https://bank.example@evil.example", Some("evil.example")),
            ("https://evil.example\\@bank.example/", Some("evil.example")),
            ("http://u@[::1]:8080/", Some("[::1]")),
            ("mailto:a@example.org", None),
        ] {
            assert_eq!(site_of(address), site, "{address}");
        }
        let opened = |s: &str| match Target::Web(s.into()).sane(1) {
            Target::Web(address) => address,
            other => panic!("{s}: {other:?}"),
        };
        for ok in [
            "mailto:a@example.org,b@example.org?CC=c@example.org&subject=a%20b&body=a%0D%0Ab",
            "mailto:?to=a@example.org",
        ] {
            assert_eq!(opened(ok), ok);
        }
        // nothing in an address goes unseen
        assert_eq!(
            opened("https://example.org/Käse?q=ü"),
            "https://example.org/K%C3%A4se?q=%C3%BC"
        );
        assert_eq!(
            opened("https://example.org/\u{ad}\u{e0041}\u{fff9}"),
            "https://example.org/%C2%AD%F3%A0%81%81%EF%BF%B9"
        );
        // a helper that calls an address refused can't hide a good one, or promote a bad one
        assert_eq!(
            Target::Refused("https://e.org/".into()).sane(1),
            Target::Web("https://e.org/".into())
        );
    }

    #[test]
    fn places_outside_the_document_lead_nowhere() {
        let dest = Dest {
            page: 3,
            x: Some(f32::NAN),
            y: Some(5.0),
            zoom: Some(0.0),
        };
        assert_eq!(Target::Page(dest).sane(3), Target::Nowhere);
        let kept = Dest {
            page: 3,
            x: None,
            y: Some(5.0),
            zoom: None,
        };
        assert_eq!(Target::Page(dest).sane(4), Target::Page(kept));
    }

    #[test]
    fn numbers_from_the_file_are_put_in_order() {
        assert!(Rect::new(f32::NAN, 0.0, 1.0, 1.0).sane().is_empty());
        assert!(Rect::new(0.0, f32::INFINITY, 1.0, 1.0).sane().is_empty());
        assert_eq!(
            Rect::new(9.0, 8.0, 1.0, 2.0).sane(),
            Rect::new(1.0, 2.0, 9.0, 8.0)
        );
    }

    #[test]
    fn lines_from_the_file_stay_one_line() {
        assert_eq!(one_line("  a\r\n\tb\u{202e}c\u{7}  ", 99), "a bc");
        for hidden in [
            '\u{ad}',
            '\u{61c}',
            '\u{200b}',
            '\u{3164}',
            '\u{fff9}',
            '\u{1d173}',
            '\u{e0041}',
        ] {
            assert_eq!(one_line(&format!("a{hidden}b"), 99), "ab", "{hidden:?}");
        }
        assert_eq!(one_line("abcdef", 3), "abc…");
    }

    #[test]
    fn sizes_that_cannot_be_drawn_are_refused() {
        let max = 1000;
        let part = |x, y, width, height| Some(Area { x, y, width, height });
        let ask = |size, area| {
            RenderRequest {
                page: 0,
                size,
                area,
                rotation: Rotation::None,
            }
            .bytes(max)
        };
        assert_eq!(ask((10, 20), None), Some(800));
        assert_eq!(ask((10, 200), None), None);
        assert_eq!(ask((10, 200), part(0, 190, 10, 10)), Some(400));
        assert_eq!(ask((10, 200), part(0, 191, 10, 10)), None);
        assert_eq!(ask((10, 200), part(u32::MAX, 0, 10, 10)), None);
        assert_eq!(ask((10, 200), part(0, 0, 0, 10)), None);
        assert_eq!(ask((0, 200), None), None);
        assert_eq!(ask((MAX_PAGE_PIXELS + 1, 1), None), None);
    }
}
