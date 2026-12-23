//! SVG through usvg and resvg, with limits checked before they see the file.
//!
//! Both walk the file by recursion, from element to element and from a reference to what it
//! names (a mask on a mask, a pattern filled with a pattern), and a stack that runs out ends the
//! whole program. So [`nesting`] measures the text before anything parses it, and [`references`]
//! the parsed file before usvg converts it. An SVG inside the file goes through the same gate.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Cursor, Read};
use std::path::Path;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

use image::ImageReader;
use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg::roxmltree::{self, Document, Node, NodeId};
use resvg::usvg::{self, Group, ImageHrefResolver, ImageKind, Tree};
use simplecss::{DeclarationTokenizer, StyleSheet};

use crate::decode::{Error, Format, Options, Still, check_size};

/// The file, and what a `.svgz` unpacks to.
const MAX_TEXT: usize = 64 << 20;
/// Elements inside each other, counting what a reference leads to as inside. The deepest of
/// 89,000 icons and drawings has 12. A level takes up to 4 KiB of stack in a release build, and
/// the threads that decode have 2 MiB.
const MAX_DEPTH: u32 = 128;
/// Elements and text nodes in the file (usvg's own limit).
const MAX_NODES: u32 = 1_000_000;
/// Elements to convert, with those behind a reference counted every time it is used.
const MAX_ELEMENTS: u64 = 1_000_000;
/// What those come from, in bytes, counted the same way.
const MAX_BYTES: u64 = 128 << 20;
/// A letter that is drawn, as bytes: usvg places and outlines each on its own, which takes long.
const LETTER: u64 = 2048;
/// References, with every element that one could mean.
const MAX_WAYS: usize = 4_000_000;
/// Style rules times elements, each pair of which is tried.
const MAX_MATCHES: usize = 200_000_000;
/// How far a style rule may walk from an element to its parents and siblings.
const MAX_STEPS: u32 = 256;
/// Pictures inside the file, unpacked from base64 or read from beside it, all together.
const MAX_EMBEDDED: usize = 256 << 20;
/// The pixels resvg may hold at once, in bytes: it draws a group with an effect on a layer of
/// its own.
const MAX_LAYERS: u64 = 1 << 30;

fn refused(why: &str) -> Error {
    Error::Other(format!("this SVG {why}"))
}

fn fonts() -> Arc<usvg::fontdb::Database> {
    static DB: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
    DB.get_or_init(|| {
        let mut db = usvg::fontdb::Database::new();
        db.load_system_fonts();
        Arc::new(db)
    })
    .clone()
}

pub(crate) fn decode(path: &Path, opts: &Options) -> Result<Still, Error> {
    let text = text(&read(File::open(path)?)?)?;
    let doc = parse(&text)?;
    let options = usvg::Options {
        resources_dir: path.parent().map(Path::to_path_buf),
        fontdb: fonts(),
        image_href_resolver: pictures(*opts),
        ..Default::default()
    };
    let tree = Tree::from_xmltree(&doc, &options).map_err(|e| Error::Other(e.to_string()))?;
    drop(doc);
    let size = tree.size();
    let (sw, sh) = (size.width().max(1.0), size.height().max(1.0));
    // A vector has no pixel size: render at its own size, or to fill the box.
    let scale = match opts.fit {
        Some((w, h)) => (w as f32 / sw).min(h as f32 / sh),
        None => 1.0,
    };
    let (w, h) = (
        ((sw * scale).round() as u32).max(1),
        ((sh * scale).round() as u32).max(1),
    );
    check_size((w, h), opts)?;
    let scale = Transform::from_scale(scale, scale);
    let canvas = Canvas::new(w as f32, h as f32);
    if canvas.with(tree.root(), scale) > MAX_LAYERS.max(4 * canvas.bytes) {
        return Err(refused("needs too much memory to draw"));
    }
    let mut pixmap = Pixmap::new(w, h).ok_or(Error::Unsupported)?;
    resvg::render(&tree, scale, &mut pixmap.as_mut());
    // tiny-skia is premultiplied.
    let mut rgba = pixmap.take();
    for px in rgba.as_chunks_mut::<4>().0 {
        let a = px[3] as u32;
        if a != 0 && a != 255 {
            for c in &mut px[..3] {
                *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    Ok(Still {
        width: w,
        height: h,
        rgba,
        format: Format::Svg,
        source_size: (sw.round() as u32, sh.round() as u32),
        path: path.to_path_buf(),
    })
}

/// All of `r`, unless it is larger than an SVG may be.
fn read(r: impl Read) -> Result<Vec<u8>, Error> {
    let mut data = Vec::new();
    r.take(MAX_TEXT as u64 + 1).read_to_end(&mut data)?;
    if data.len() > MAX_TEXT {
        return Err(refused("is too large"));
    }
    Ok(data)
}

/// The XML, unpacked when it is an `.svgz`.
fn text(data: &[u8]) -> Result<String, Error> {
    let data = match data {
        [0x1f, 0x8b, ..] => read(flate2::read::GzDecoder::new(data))?,
        _ => data.to_vec(),
    };
    String::from_utf8(data).map_err(|_| refused("is not UTF-8"))
}

/// Parses the text into a document that usvg can convert.
fn parse(text: &str) -> Result<Document<'_>, Error> {
    nesting(text)?;
    let options = roxmltree::ParsingOptions {
        allow_dtd: true,
        nodes_limit: MAX_NODES,
    };
    let doc = Document::parse_with_options(text, options).map_err(|e| Error::Other(e.to_string()))?;
    references(&doc)?;
    Ok(doc)
}

/// Goes over the text as roxmltree's tokenizer does, without recursion: how deep the elements
/// nest and what the entities unpack to. Where the two could tell a file apart it isn't
/// well-formed, and roxmltree stops there too.
fn nesting(text: &str) -> Result<(), Error> {
    let broken = || refused("is not well-formed");
    let find = |from: usize, what: &str| text[from..].find(what).map(|n| from + n + what.len());
    let mut at = 0;
    let mut depth = 0u32;
    while let Some(n) = text[at..].find('<') {
        at += n;
        let rest = &text[at..];
        if rest.starts_with("<!--") {
            at = find(at + 4, "-->").ok_or_else(broken)?;
        } else if rest.starts_with("<![CDATA[") {
            at = find(at + 9, "]]>").ok_or_else(broken)?;
        } else if rest.starts_with("<?") {
            at = find(at + 2, "?>").ok_or_else(broken)?;
        } else if rest.starts_with("<!DOCTYPE") {
            at = doctype(text, at + 9)?;
        } else if rest.starts_with("</") {
            depth = depth.saturating_sub(1);
            at += 2;
        } else {
            depth += 1;
            if depth > MAX_DEPTH {
                return Err(refused("nests too deep"));
            }
            let end = unquoted(text, at + 1, b">").ok_or_else(broken)?;
            if text[..end].ends_with("/>") {
                depth -= 1;
            }
            at = end;
        }
    }
    Ok(())
}

/// Past the next of `ends` that isn't in quotes.
fn unquoted(text: &str, from: usize, ends: &[u8]) -> Option<usize> {
    let mut quote = None;
    let end = text.as_bytes()[from..].iter().position(|b| {
        match quote {
            Some(q) if q == *b => quote = None,
            None if matches!(b, b'"' | b'\'') => quote = Some(*b),
            None => return ends.contains(b),
            Some(_) => {}
        }
        false
    });
    end.map(|n| from + n + 1)
}

/// Past the `>` that ends the document type, whose name starts at `at`. Entities may only stand
/// for plain text, and not for more of it than a file may have.
fn doctype(text: &str, mut at: usize) -> Result<usize, Error> {
    let broken = || refused("is not well-formed");
    // the name and the external id, whose quotes may hold a bracket
    at = unquoted(text, at, b"[>").ok_or_else(broken)?;
    if text[..at].ends_with('>') {
        return Ok(at);
    }
    let mut longest = 0;
    loop {
        let rest = text[at..].trim_start_matches([' ', '\t', '\n', '\r']);
        at = text.len() - rest.len();
        let end = |what: &str| rest.find(what).map(|n| at + n + what.len()).ok_or_else(broken);
        if rest.starts_with("<!ENTITY") {
            let to = unquoted(text, at, b">").ok_or_else(broken)?;
            let entity = &text[at..to];
            let value = entity.find(['"', '\'']).map_or("", |n| &entity[n + 1..]);
            if value.contains(['<', '&']) {
                return Err(refused("has entities that unpack to more than text"));
            }
            longest = longest.max(value.len());
            at = to;
        } else if rest.starts_with("<!--") {
            at = text[at + 4..].find("-->").ok_or_else(broken)? + at + 7;
        } else if rest.starts_with("<?") {
            at = end("?>")?;
        } else if ["<!ELEMENT", "<!ATTLIST", "<!NOTATION"]
            .iter()
            .any(|d| rest.starts_with(d))
        {
            at = end(">")?;
        } else if rest.starts_with(']') {
            at = end(">")?;
            break;
        } else {
            return Err(broken());
        }
    }
    let uses = text[at..].bytes().filter(|b| *b == b'&').count();
    if uses.saturating_mul(longest) > MAX_TEXT {
        return Err(refused("unpacks to too much text"));
    }
    Ok(at)
}

/// The properties that make usvg go on into another element. What draws inherits the first
/// [`INHERITED`].
const LINKS: [&str; 9] = [
    "fill",
    "stroke",
    "marker",
    "marker-start",
    "marker-mid",
    "marker-end",
    "mask",
    "clip-path",
    "filter",
];
const INHERITED: usize = 6;
const FIRST_MARKER: usize = 2;
/// The elements that use what they inherit; one that `use` copies inherits from the `use`.
const DRAWN: [&str; 13] = [
    "path", "rect", "circle", "ellipse", "line", "polyline", "polygon", "text", "tspan", "tref", "textPath",
    "a", "use",
];
const GRADIENTS: [&str; 2] = ["linearGradient", "radialGradient"];
/// What the properties can name.
const TARGETS: [&str; 7] = [
    "mask",
    "clipPath",
    "pattern",
    "marker",
    "filter",
    GRADIENTS[0],
    GRADIENTS[1],
];
/// What takes its attributes and children from what its `href` names, however often that goes on.
const TEMPLATES: [&str; 4] = ["pattern", "filter", GRADIENTS[0], GRADIENTS[1]];
/// How often usvg copies the paint of a text for each letter: three times for the text itself
/// and for each of the lines that can go with it.
const PER_LETTER: u64 = 12;

/// What usvg makes of an element and everything it leads to.
#[derive(Clone, Copy, Default, PartialEq)]
struct Cost {
    depth: u32,
    elements: u64,
    /// The points of its shapes, each of which can get a marker.
    points: u64,
    letters: u64,
    /// The text it comes from, and that of the properties it inherits.
    bytes: u64,
}

impl Cost {
    fn add(&mut self, other: Cost, times: u64) {
        let add = |a: &mut u64, b: u64| *a = a.saturating_add(b.saturating_mul(times));
        self.depth = self.depth.max(other.depth);
        add(&mut self.elements, other.elements);
        add(&mut self.points, other.points);
        add(&mut self.letters, other.letters);
        add(&mut self.bytes, other.bytes);
    }

    fn check(&self) -> Result<(), Error> {
        if self.depth > MAX_DEPTH {
            return Err(refused("nests too deep"));
        }
        let bytes = self.bytes.saturating_add(self.letters.saturating_mul(LETTER));
        if self.elements > MAX_ELEMENTS || bytes > MAX_BYTES {
            return Err(refused("uses its elements too many times"));
        }
        Ok(())
    }
}

/// A way from an element into another.
#[derive(Clone, Copy, PartialEq)]
enum Link {
    Once(NodeId),
    /// Up to once for each point that is drawn in the element.
    Marker(NodeId),
    /// Copied for each shape and letter in the element: they may inherit it, or take it as the
    /// paint of their context.
    Paint(NodeId),
}

impl Link {
    fn to(self) -> NodeId {
        match self {
            Link::Once(id) | Link::Marker(id) | Link::Paint(id) => id,
        }
    }

    /// How often it is taken from an element that has cost this much without it.
    fn times(self, so_far: &Cost) -> u64 {
        match self {
            Link::Once(_) => 1,
            Link::Marker(_) => so_far.points.saturating_add(1),
            Link::Paint(_) => {
                let letters = so_far.letters.saturating_mul(PER_LETTER);
                so_far.elements.saturating_add(letters).max(1)
            }
        }
    }
}

/// Follows every way usvg can take through the file, from an element to its children and to what
/// it references. Refuses one that is too long, goes round in a circle, or comes to the same
/// elements too many times.
///
/// This may see a way that usvg doesn't take, such as a property that a stronger style replaces,
/// but never the other way round. So where usvg picks one of several by rules of its own, all of
/// them count, and names count in any namespace.
fn references(doc: &Document) -> Result<(), Error> {
    let elements = || doc.descendants().filter(|n| n.is_element());
    let letters = |e: &Node| {
        let texts = e.children().filter(|n| n.is_text());
        texts
            .filter_map(|n| n.text())
            .map(|t| t.len() as u64)
            .sum::<u64>()
    };
    let mut ids: HashMap<&str, Vec<NodeId>> = HashMap::new();
    let mut sheet = StyleSheet::new();
    let (mut count, mut nodes, mut all_letters) = (0, 0, 0);
    for e in elements() {
        count += 1;
        nodes = e.id().get_usize() + 1;
        for id in e.attributes().filter(|a| a.name() == "id") {
            ids.entry(id.value()).or_default().push(e.id());
        }
        if e.tag_name().name() != "style" {
            all_letters += letters(&e);
        } else if matches!(e.attribute("type"), None | Some("text/css"))
            && let Some(css) = e.text()
        {
            sheet.parse_more(css);
        }
    }
    if sheet.rules.len().saturating_mul(count) > MAX_MATCHES {
        return Err(refused("has too many styles"));
    }
    let tag = |id: NodeId| doc.get_node(id).map_or("", |n| n.tag_name().name());
    let ways = Cell::new(0);
    let named = |id: &str| {
        let ids = ids.get(id).map_or(&[][..], Vec::as_slice);
        ways.set(ways.get() + ids.len());
        // the error comes below
        let ids = if ways.get() > MAX_WAYS { &[] } else { ids };
        ids.iter().copied()
    };

    let mut own_cost = vec![Cost::default(); nodes];
    let mut links: Vec<Vec<Link>> = vec![Vec::new(); nodes];
    let mut hrefs: HashMap<NodeId, Vec<NodeId>> = HashMap::new();
    // For the properties that are inherited, by property. Elements that set none share their
    // parent's.
    let mut paints: Vec<Rc<Vec<(usize, NodeId)>>> = vec![Rc::default(); nodes];
    // A line under a text has the colour of the element that asks for it, however far up.
    let mut lines = paints.clone();
    let mut functions = vec![0; nodes];
    // usvg keeps the fonts and the dashes with each shape.
    let mut longest = 0;
    let steps = Steps::default();
    for e in elements() {
        let at = e.id().get_usize();
        let name = e.tag_name().name();
        let parent = e.parent_element().map(|p| p.id().get_usize());
        let mut own: Vec<(usize, &str)> = Vec::new();
        let mut lined = false;
        let mut set = |name: &str, value| {
            match name {
                "text-decoration" => lined = true,
                "font" | "font-family" | "stroke-dasharray" => longest = longest.max(str::len(value) as u64),
                _ => {}
            }
            own.extend(LINKS.iter().position(|l| *l == name).map(|l| (l, value)));
        };
        let cost = &mut own_cost[at];
        // a paint has a few numbers and no element
        cost.elements = u64::from(name != "stop" && !GRADIENTS.contains(&name));
        cost.letters = match name {
            "tref" => all_letters,
            "text" | "tspan" | "textPath" | "a" => letters(&e),
            _ => 0,
        };
        for a in e.attributes() {
            let len = a.value().len() as u64;
            cost.bytes += len;
            if matches!(a.name(), "d" | "points") {
                cost.points += len / 2;
            }
            set(a.name(), a.value());
            if a.name() == "style" {
                DeclarationTokenizer::from(a.value()).for_each(|d| set(d.name, d.value));
            }
        }
        for rule in &sheet.rules {
            if rule.selector.matches(&Styled::new(e, &steps)) {
                rule.declarations.iter().for_each(|d| set(d.name, d.value));
                // usvg copies them to the element
                cost.bytes += rule
                    .declarations
                    .iter()
                    .map(|d| d.value.len() as u64)
                    .sum::<u64>();
            }
        }
        if steps.exceeded.get() {
            return Err(refused("has styles that take too long to match"));
        }
        // each function of a filter is a filter of its own
        for (_, value) in own.iter().filter(|(l, _)| LINKS[*l] == "filter") {
            functions[at] += value.matches('(').count() as u64;
            if value.trim() == "inherit" {
                functions[at] += parent.map_or(0, |p| functions[p]);
            }
        }
        cost.elements += functions[at];
        let targets = |value| {
            urls(value)
                .flat_map(named)
                .filter(|id| TARGETS.contains(&tag(*id)))
        };

        let from = parent.map(|p| paints[p].clone()).unwrap_or_default();
        paints[at] = if own.iter().any(|(l, _)| *l < INHERITED) {
            let replaced = |l: usize| own.iter().any(|(o, v)| *o == l && v.trim() != "inherit");
            let kept = from.iter().copied().filter(|(l, _)| !replaced(*l));
            let new = own.iter().filter(|(l, _)| *l < INHERITED);
            let new = new.flat_map(|(l, v)| targets(v).map(|id| (*l, id)));
            Rc::new(kept.chain(new).collect())
        } else {
            from
        };
        lines[at] = parent.map(|p| lines[p].clone()).unwrap_or_default();
        if lined && !paints[at].is_empty() {
            let all: HashSet<_> = lines[at].iter().chain(paints[at].iter()).copied().collect();
            ways.set(ways.get() + all.len());
            lines[at] = Rc::new(all.into_iter().collect());
        }

        let mut to: Vec<Link> = Vec::new();
        for (_, value) in own.iter().filter(|(l, _)| *l >= INHERITED) {
            if value.trim() == "inherit" {
                to.extend(parent.iter().flat_map(|p| links[*p].iter().copied()));
            }
            to.extend(targets(value).map(Link::Once));
        }
        let template = TEMPLATES.contains(&name);
        for href in e.attributes().filter(|a| a.name() == "href") {
            let id = href.value().trim_start().strip_prefix('#').unwrap_or_default();
            // usvg stops at an element that names itself
            let ids = named(id.split(' ').next().unwrap_or_default()).filter(|id| *id != e.id());
            let ids: Vec<_> = ids.collect();
            if template {
                let same = |id: &&NodeId| match GRADIENTS.contains(&name) {
                    true => GRADIENTS.contains(&tag(**id)),
                    false => tag(**id) == name,
                };
                to.extend(ids.iter().filter(same).copied().map(Link::Once));
            } else if matches!(name, "use" | "feImage" | "textPath") {
                to.extend(ids.iter().copied().map(Link::Once));
            }
            hrefs.entry(e.id()).or_default().extend(ids);
        }
        // Markers and paints come last, for they count what else is in the element. One that only
        // hands its own on counts as well, for a circle.
        let drawn = DRAWN.contains(&name);
        if drawn || own.iter().any(|(l, _)| *l < INHERITED) {
            let (markers, fills): (Vec<_>, Vec<_>) = paints[at].iter().partition(|(l, _)| *l >= FIRST_MARKER);
            let lines = lines[at].iter().filter(|(l, _)| drawn && *l < FIRST_MARKER);
            let link = |kind: fn(NodeId) -> Link, id| if drawn { kind(id) } else { Link::Once(id) };
            to.extend(markers.iter().map(|(_, id)| link(Link::Marker, *id)));
            to.extend(fills.iter().chain(lines).map(|(_, id)| link(Link::Paint, *id)));
        }
        to.dedup();
        ways.set(ways.get() + to.len() + paints[at].len());
        if ways.get() > MAX_WAYS {
            return Err(refused("has too many references"));
        }
        links[at] = to;
    }
    for e in elements().filter(|e| DRAWN.contains(&e.tag_name().name())) {
        own_cost[e.id().get_usize()].bytes += longest;
    }
    let templates = elements().filter(|e| TEMPLATES.contains(&e.tag_name().name()));
    follow_hrefs(&hrefs, templates.map(|e| e.id()).collect(), nodes)?;

    // depth first: what an element costs with everything behind it
    struct Open<'a, 'i> {
        id: NodeId,
        child: Option<Node<'a, 'i>>,
        link: usize,
        by: Link,
        cost: Cost,
    }
    let open = |by: Link| Open {
        id: by.to(),
        child: doc.get_node(by.to()).and_then(|n| n.first_element_child()),
        link: 0,
        by,
        cost: own_cost[by.to().get_usize()],
    };
    #[derive(Clone, Copy)]
    enum Seen {
        No,
        Open,
        Done(Cost),
    }
    let mut seen = vec![Seen::No; nodes];
    let root = Link::Once(doc.root_element().id());
    let mut stack = vec![open(root)];
    seen[root.to().get_usize()] = Seen::Open;
    while let Some(top) = stack.last_mut() {
        let next = match top.child {
            Some(c) => {
                top.child = c.next_sibling_element();
                Some(Link::Once(c.id()))
            }
            None => {
                top.link += 1;
                links[top.id.get_usize()].get(top.link - 1).copied()
            }
        };
        let (cost, by) = match next {
            Some(by) => match seen[by.to().get_usize()] {
                Seen::Open => return Err(refused("refers to itself")),
                Seen::Done(cost) => (cost, by),
                Seen::No => {
                    seen[by.to().get_usize()] = Seen::Open;
                    stack.push(open(by));
                    continue;
                }
            },
            None => {
                let mut cost = top.cost;
                cost.depth += 1;
                cost.check()?;
                seen[top.id.get_usize()] = Seen::Done(cost);
                let by = top.by;
                stack.pop();
                (cost, by)
            }
        };
        if let Some(top) = stack.last_mut() {
            top.cost.add(cost, by.times(&top.cost));
        }
    }
    Ok(())
}

/// Refuses what goes on from `href` to `href` for too long. usvg does that for a template, over
/// elements of any kind, and stops only where it comes back to the first.
fn follow_hrefs(
    hrefs: &HashMap<NodeId, Vec<NodeId>>,
    mut from: Vec<NodeId>,
    nodes: usize,
) -> Result<(), Error> {
    let mut last = vec![0; nodes];
    for step in 1..=MAX_DEPTH {
        let next = from.iter().filter_map(|id| hrefs.get(id)).flatten().copied();
        from = next
            .filter(|id| std::mem::replace(&mut last[id.get_usize()], step) != step)
            .collect();
        if from.is_empty() {
            return Ok(());
        }
    }
    Err(refused("refers to itself"))
}

/// The ids in a property's `url(#id)`; a filter may have several, and an id may look like one.
fn urls(value: &str) -> impl Iterator<Item = &str> {
    value.match_indices("url(").filter_map(|(at, open)| {
        let url = value[at + open.len()..].trim_start();
        let quote = url.chars().next().filter(|c| matches!(c, '"' | '\''));
        let id = url
            .trim_start_matches(['"', '\''])
            .trim_start()
            .strip_prefix('#')?;
        match quote {
            Some(q) => id.split(q).next().map(str::trim_end),
            None => id.split([' ', ')']).next(),
        }
    })
}

/// How far the styles of a file walked to match, and whether that was too far.
#[derive(Default)]
struct Steps {
    exceeded: Cell<bool>,
    all: Cell<usize>,
}

/// An element as a style selector sees it, the way usvg tells it.
struct Styled<'a, 'i> {
    node: Node<'a, 'i>,
    /// How many moves from the element that is matched: simplecss recurses with each.
    moves: u32,
    steps: &'a Steps,
}

impl<'a, 'i> Styled<'a, 'i> {
    fn new(node: Node<'a, 'i>, steps: &'a Steps) -> Self {
        Styled {
            node,
            moves: 0,
            steps,
        }
    }

    fn to(&self, node: Option<Node<'a, 'i>>) -> Option<Self> {
        let steps = self.steps;
        steps.all.set(steps.all.get() + 1);
        if self.moves >= MAX_STEPS || steps.all.get() > MAX_MATCHES {
            steps.exceeded.set(true);
        }
        let moves = self.moves + 1;
        node.filter(|_| !steps.exceeded.get())
            .map(|node| Styled { node, moves, steps })
    }
}

impl simplecss::Element for Styled<'_, '_> {
    fn parent_element(&self) -> Option<Self> {
        self.to(self.node.parent_element())
    }

    fn prev_sibling_element(&self) -> Option<Self> {
        self.to(self.node.prev_sibling_element())
    }

    fn has_local_name(&self, name: &str) -> bool {
        self.node.tag_name().name() == name
    }

    fn attribute_matches(&self, name: &str, operator: simplecss::AttributeOperator) -> bool {
        self.node.attribute(name).is_some_and(|v| operator.matches(v))
    }

    fn pseudo_class_matches(&self, class: simplecss::PseudoClass) -> bool {
        class == simplecss::PseudoClass::FirstChild && self.node.prev_sibling_element().is_none()
    }
}

/// The pictures of an SVG: what usvg takes, after a look at how large they are.
fn pictures(opts: Options) -> ImageHrefResolver<'static> {
    let left = Arc::new(AtomicUsize::new(MAX_EMBEDDED));
    let usual = ImageHrefResolver::default_data_resolver();
    let picture = move |mime: &str, data: Arc<Vec<u8>>, options: &usvg::Options| -> Option<ImageKind> {
        left.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
            n.checked_sub(data.len())
        })
        .ok()?;
        if let Ok(format) = image::guess_format(&data) {
            let size = ImageReader::with_format(Cursor::new(&data[..]), format).into_dimensions();
            check_size(size.ok()?, &opts).ok()?;
            return usual(mime, data, options);
        }
        // an SVG, or nothing usvg knows
        let text = text(&data).ok()?;
        left.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
            n.checked_sub(text.len())
        })
        .ok()?;
        parse(&text).ok()?;
        usual(mime, Arc::new(text.into_bytes()), options)
    };
    let picture = Arc::new(picture);
    let beside = picture.clone();
    ImageHrefResolver {
        resolve_data: Box::new(move |mime, data, options| picture(mime, data, options)),
        resolve_string: Box::new(move |href, options| {
            let path = options.get_abs_path(Path::new(href));
            let svg = matches!(Format::from_name(&path), Some(Format::Svg));
            // not a pipe or a device, which may never end
            let file = path
                .metadata()
                .ok()
                .filter(|m| m.is_file())
                .and_then(|_| File::open(&path).ok())?;
            let data = read(file).ok()?;
            let mime = if svg { "image/svg+xml" } else { "text/plain" };
            (svg || image::guess_format(&data).is_ok()).then(|| beside(mime, Arc::new(data), options))?
        }),
    }
}

/// Adds up the layers resvg draws on at the same time.
#[derive(Clone, Copy)]
struct Canvas {
    size: (f32, f32),
    /// No layer is larger: resvg cuts them to five times the size of the drawing.
    most: (f32, f32),
    bytes: u64,
}

impl Canvas {
    fn new(w: f32, h: f32) -> Canvas {
        Canvas {
            size: (w, h),
            most: (w * 5., h * 5.),
            bytes: (w.ceil() as u64)
                .saturating_mul(h.ceil() as u64)
                .saturating_mul(4),
        }
    }

    fn layer(&self, w: f32, h: f32) -> Canvas {
        Canvas {
            most: self.most,
            ..Canvas::new((w + 5.).min(self.most.0), (h + 5.).min(self.most.1))
        }
    }

    /// The bytes that drawing this group takes at most, besides the canvas.
    fn with(&self, group: &Group, at: Transform) -> u64 {
        group
            .children()
            .iter()
            .map(|n| self.node(n, at))
            .max()
            .unwrap_or(0)
    }

    fn node(&self, node: &usvg::Node, at: Transform) -> u64 {
        match node {
            usvg::Node::Group(g) => self.group(g, at.pre_concat(g.transform())),
            usvg::Node::Text(t) => self.with(t.flattened(), at),
            usvg::Node::Path(p) => {
                let paints = [p.fill().map(|f| f.paint()), p.stroke().map(|s| s.paint())];
                paints
                    .into_iter()
                    .flatten()
                    .map(|p| self.paint(p, at))
                    .max()
                    .unwrap_or(0)
            }
            usvg::Node::Image(i) => match i.kind() {
                ImageKind::SVG(tree) => {
                    self.bytes + Canvas::new(self.size.0, self.size.1).with(tree.root(), at)
                }
                _ => 0,
            },
        }
    }

    fn group(&self, g: &Group, at: Transform) -> u64 {
        if !g.should_isolate() {
            return self.with(g, at);
        }
        let Some(bounds) = g.layer_bounding_box().transform(at) else {
            return 0;
        };
        let mut layer = self.layer(bounds.width(), bounds.height());
        // inside a clip path it is as large as the canvas
        if g.clip_path().is_some() && layer.bytes < self.bytes {
            layer = *self;
        }
        let mut inside = layer.with(g, at);
        for f in g.filters() {
            // a filter keeps the result of each of its steps
            let kept = layer.bytes.saturating_mul(f.primitives().len() as u64 + 2);
            let images = f.primitives().iter().filter_map(|p| match p.kind() {
                usvg::filter::Kind::Image(i) => Some(layer.with(i.root(), at)),
                _ => None,
            });
            inside = inside.max(kept.saturating_add(images.max().unwrap_or(0)));
        }
        if let Some(c) = g.clip_path() {
            inside = inside.max(layer.clip(c, at));
        }
        if let Some(m) = g.mask() {
            inside = inside.max(layer.mask(m, at));
        }
        layer.bytes.saturating_add(inside)
    }

    fn clip(&self, c: &usvg::ClipPath, at: Transform) -> u64 {
        let own = self.with(c.root(), at.pre_concat(c.transform()));
        let on = c.clip_path().map_or(0, |c| self.clip(c, at));
        self.bytes.saturating_add(own.max(on))
    }

    fn mask(&self, m: &usvg::Mask, at: Transform) -> u64 {
        let own = self.with(m.root(), at);
        let on = m.mask().map_or(0, |m| self.mask(m, at));
        // the mask of its region is a quarter more
        (self.bytes + self.bytes / 4).saturating_add(own.max(on))
    }

    fn paint(&self, paint: &usvg::Paint, at: Transform) -> u64 {
        let usvg::Paint::Pattern(p) = paint else {
            return 0;
        };
        // the only layer that resvg doesn't cut
        let (sx, sy) = at.pre_concat(p.transform()).get_scale();
        let tile = Canvas {
            most: self.most,
            ..Canvas::new(p.rect().width() * sx, p.rect().height() * sy)
        };
        tile.bytes
            .saturating_add(tile.with(p.root(), Transform::from_scale(sx, sy)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    const RECT: &str = r#"<rect width="50" height="50"/>"#;

    fn svg(body: &str) -> String {
        let ns = r#"xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink""#;
        format!(r#"<svg {ns} width="100" height="100">{body}</svg>"#)
    }

    fn nested(open: &str, n: usize, close: &str) -> String {
        svg(&(open.repeat(n) + RECT + &close.repeat(n)))
    }

    /// `n` elements `#m0`, `#m1`… made by `one(id, id of the next)`, the last of which goes on to
    /// `#m<last>`, and something that uses the first.
    fn chain(n: usize, last: usize, one: impl Fn(usize, usize) -> String, first: &str) -> String {
        let all: String = (0..n)
            .map(|i| one(i, if i + 1 == n { last } else { i + 1 }))
            .collect();
        svg(&(all + first))
    }

    /// Decodes a file in a thread like those of the apps, where running out of stack would end
    /// the test program too. A debug build takes several times the stack.
    fn decode_in(dir: &Path, name: &str, data: &[u8]) -> Result<Still, String> {
        let path = dir.join(name);
        std::fs::write(&path, data).unwrap();
        let opts = Options {
            fit: Some((64, 64)),
            ..Default::default()
        };
        let stack = if cfg!(debug_assertions) { 16 << 20 } else { 2 << 20 };
        let thread = std::thread::Builder::new().stack_size(stack);
        let result = thread
            .spawn(move || decode(&path, &opts))
            .unwrap()
            .join()
            .unwrap();
        result.map_err(|e| e.to_string())
    }

    fn decoded(text: &str) -> Result<Still, String> {
        decode_in(tempfile::tempdir().unwrap().path(), "a.svg", text.as_bytes())
    }

    #[track_caller]
    fn refuses(text: &str, why: &str) {
        let error = decoded(text).map(|_| ()).unwrap_err();
        assert!(error.contains(why), "{error}: {}", &text[..text.len().min(400)]);
    }

    fn gz(parts: impl IntoIterator<Item = Vec<u8>>) -> Vec<u8> {
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        parts.into_iter().for_each(|p| gz.write_all(&p).unwrap());
        gz.finish().unwrap()
    }

    /// Whether the middle of the left upper quarter has something drawn on it.
    fn drawn(still: &Still) -> bool {
        still.rgba[(16 * still.width as usize + 16) * 4 + 3] != 0
    }

    #[test]
    fn deep_nesting_is_refused() {
        refuses(&nested("<g>", 20_000, "</g>"), "nests too deep");
        refuses(&nested(r#"<g opacity=".9">"#, 900, "</g>"), "nests too deep");
        // a bracket in quotes, a comment or CDATA doesn't hide the rest
        let hidden = r#"<g a="/>" b='>"'><!-- </g> --><![CDATA[</g>]]><?x </g>?>"#;
        refuses(&nested(hidden, 20_000, "</g>"), "nests too deep");
        let doctype = r#"<!DOCTYPE svg PUBLIC "[" ">" [<!-- ]> --><!ENTITY a "]>"> <!ELEMENT g ANY> ] >"#;
        refuses(
            &(doctype.to_owned() + &nested("<g>", 20_000, "</g>")),
            "nests too deep",
        );
        // elements beside each other are not deep
        assert!(drawn(
            &decoded(&svg(&("<g></g><g/>".repeat(5_000) + RECT))).unwrap()
        ));
    }

    #[test]
    fn long_chains_of_references_are_refused() {
        type One = fn(usize, usize) -> String;
        let chains: [(One, &str); 8] = [
            (
                |i, to| format!(r#"<mask id="m{i}" mask="url(#m{to})">{RECT}</mask>"#),
                r#"<rect width="9" height="9" mask="url(#m0)"/>"#,
            ),
            (
                |i, to| format!(r#"<clipPath id="m{i}" clip-path="url(#m{to})">{RECT}</clipPath>"#),
                r#"<rect width="9" height="9" clip-path="url(#m0)"/>"#,
            ),
            (
                |i, to| {
                    let rect = format!(r#"<rect width="9" height="9" fill="url(#m{to})"/>"#);
                    format!(r#"<pattern id="m{i}" width="1" height="1">{rect}</pattern>"#)
                },
                r#"<rect width="9" height="9" fill="url(#m0)"/>"#,
            ),
            (
                |i, to| {
                    format!(r#"<marker id="m{i}"><path d="M0 0L1 1" marker-end="url(#m{to})"/></marker>"#)
                },
                r#"<path d="M0 0L9 9" marker-end="url(#m0)"/>"#,
            ),
            (
                |i, to| {
                    let rect = format!(r#"<rect id="r{i}" width="9" height="9" filter="url(#m{to})"/>"#);
                    format!(r##"<filter id="m{i}"><feImage href="#r{i}"/></filter>{rect}"##)
                },
                r#"<rect width="9" height="9" filter="url(#m0)"/>"#,
            ),
            (
                |i, to| format!(r##"<symbol id="m{i}"><use xlink:href="#m{to}"/></symbol>"##),
                r##"<use xlink:href="#m0"/>"##,
            ),
            (
                |i, to| {
                    let text = format!(r#"<text y="9"><a fill="url(#m{to})">a</a></text>"#);
                    format!(r#"<pattern id="m{i}" width="1" height="1">{text}</pattern>"#)
                },
                r#"<text y="9" fill="url(#m0)">a</text>"#,
            ),
            (
                |i, to| {
                    let text = r#"<text y="9" fill="red">a</text>"#;
                    let g = format!(r#"<g text-decoration="underline" fill="url(#m{to})">{text}</g>"#);
                    format!(r#"<pattern id="m{i}" width="1" height="1">{g}</pattern>"#)
                },
                r#"<text y="9" fill="url(#m0)">a</text>"#,
            ),
        ];
        for (one, first) in chains {
            let error = decoded(&chain(5_000, 5_000, one, first)).map(|_| ()).unwrap_err();
            assert!(
                error.contains("too deep") || error.contains("too many times"),
                "{error}: {first}"
            );
            // three that go round
            refuses(&chain(3, 0, one, first), "refers to itself");
            // the longest that pass; a text pattern is copied, so few of them do
            for n in 1..MAX_DEPTH as usize {
                match decoded(&chain(n, n, one, first)) {
                    Ok(_) => {}
                    Err(e) => {
                        assert!(n > 4 && e.starts_with("this SVG"), "{n}: {e}: {first}");
                        break;
                    }
                }
            }
        }
    }

    #[test]
    fn a_circle_behind_other_elements_of_the_same_id_is_refused() {
        // usvg takes the mask: it knows no `foo`, and `m:id` is not an id
        let circle = |before: &str, after: &str| {
            let one = |i, to| {
                let rect = format!(r#"<rect width="9" height="9" mask="url(#m{to})"/>"#);
                let named = |other: &str| other.replace('?', &format!("m{i}"));
                format!(
                    r#"{}<mask id="m{i}">{rect}</mask>{}"#,
                    named(before),
                    named(after)
                )
            };
            chain(3, 0, one, r#"<rect width="9" height="9" mask="url(#m0)"/>"#)
        };
        refuses(
            &circle(r#"<rect id="?"/>"#, r#"<foo id="?"/>"#),
            "refers to itself",
        );
        let uses = |i, to| {
            let other = format!(r#"<rect xmlns:m="urn:m" m:id="m{i}"/>"#);
            format!(r##"{other}<g id="m{i}"><use href="#m{to}"/></g><rect id="m{i}"/>"##)
        };
        refuses(&chain(3, 0, uses, r##"<use href="#m0"/>"##), "refers to itself");
        let ids = |i, to| {
            let rect = format!(r##"<rect width="9" height="9" mask="url('#aurl(m{to}')"/>"##);
            format!(r#"<mask id="aurl(m{i}">{rect}</mask>"#)
        };
        let first = r##"<rect width="9" height="9" mask="url('#aurl(m0')"/>"##;
        refuses(&chain(3, 0, ids, first), "refers to itself");
        // each reference could mean any of them
        let many = r##"<g id="a"/><use href="#a"/>"##.repeat(3_000);
        refuses(&svg(&many), "too many references");
    }

    #[test]
    fn a_circle_of_templates_is_refused() {
        // the first is not in the circle, where usvg would stop
        for tag in ["linearGradient", "radialGradient", "pattern", "filter"] {
            let first = r#"<rect width="9" height="9" fill="url(#m0)" filter="url(#m0)"/>"#;
            let one = |i, to| format!(r##"<{tag} id="m{i}" href="#m{to}"/>"##);
            refuses(&chain(3, 1, one, first), "refers to itself");
        }
        let through = r##"<filter id="a" href="#b"/><rect id="b" href="#c"/><rect id="c" href="#b"/>"##;
        refuses(&svg(through), "refers to itself");
        // usvg stops here, and some programs write it
        let own = r##"<linearGradient id="a" href="#a"><stop stop-color="red"/></linearGradient>"##;
        let own = own.to_owned() + r#"<rect width="50" height="50" fill="url(#a)"/>"#;
        assert!(decoded(&svg(&own)).is_ok());
        // links between places in the drawing are no templates
        let links = r##"<a id="a" href="#b">?</a><a id="b" href="#a">?</a>"##.replace('?', RECT);
        assert!(drawn(&decoded(&svg(&links)).unwrap()));
        // a filter that takes its steps from another
        let steps = |i, to| {
            let steps = format!(r##"<filter id="s{i}"><feImage href="#r{i}"/></filter>"##);
            let rect = format!(r#"<rect id="r{i}" width="9" height="9" filter="url(#m{to})"/>"#);
            format!(r##"{steps}<filter id="m{i}" href="#s{i}"/>{rect}"##)
        };
        let first = r#"<rect width="9" height="9" filter="url(#m0)"/>"#;
        refuses(&chain(3, 0, steps, first), "refers to itself");
    }

    #[test]
    fn a_circle_through_styles_is_refused() {
        let masks = |attributes: [&str; 3]| {
            let mask = |(id, a): (&str, &str)| format!(r#"<mask id="{id}" fill="white" {a}>{RECT}</mask>"#);
            let masks: String = ["a", "b", "c"].into_iter().zip(attributes).map(mask).collect();
            masks + r#"<rect width="50" height="50" mask="url(#a)"/>"#
        };
        let classes = masks([r#"class="x a""#, r#"class="b""#, r#"class="c""#]);
        let css = "<style>.a{mask:url(#b)} svg > .b{mask:url( '#c' )} mask[id=c]{mask:url(#a)}</style>";
        refuses(&svg(&(css.to_owned() + &classes)), "refers to itself");
        // the same without the last rule
        let css = "<style>.a{mask:url(#b)} svg > .b{mask:url( '#c' )}</style>";
        assert!(drawn(&decoded(&svg(&(css.to_owned() + &classes))).unwrap()));
        let inline = [
            r#"style="mask:url(#b)""#,
            r#"style="a:b;mask : url('#c')""#,
            r#"mask="url(#a) ""#,
        ];
        refuses(&svg(&masks(inline)), "refers to itself");
        // through what the inside of a pattern inherits
        let inherited = r#"<g fill="url(#b)"><pattern id="a" width="1" height="1"><path d="M0 0H9V9"/></pattern></g>
            <pattern id="b" width="1" height="1"><path d="M0 0H9V9" fill="url(#c)"/></pattern>
            <pattern id="c" width="1" height="1"><path d="M0 0H9V9" fill="url(#a)"/></pattern>
            <rect width="9" height="9" fill="url(#a)"/>"#;
        refuses(&svg(inherited), "refers to itself");
    }

    #[test]
    fn styles_that_never_finish_matching_are_refused() {
        let many = |rule: &str| format!("<style>{}</style>{}", rule, "<g/>".repeat(2_000));
        refuses(
            &svg(&many(&format!("{} g{{fill:red}}", "g + ".repeat(1_000)))),
            "too long to match",
        );
        assert!(decoded(&svg(&many("g + g > g g{fill:red}"))).is_ok());
    }

    #[test]
    fn references_that_multiply_are_refused() {
        let twice = |i, to| {
            let rect = format!(r#"<rect width="9" height="9" fill="url(#m{to})"/>"#).repeat(2);
            format!(r#"<pattern id="m{i}" width="1" height="1">{rect}</pattern>"#)
        };
        let first = r#"<rect width="9" height="9" fill="url(#m0)"/>"#;
        refuses(&chain(30, 30, twice, first), "too many times");
        // usvg copies the pattern of a text a few times, so one in each is enough
        let text = |i, to| {
            let text = format!(r#"<text y="20" fill="url(#m{to})">a</text>"#);
            format!(r#"<pattern id="m{i}" width="1" height="1">{text}</pattern>"#)
        };
        refuses(&chain(16, 16, text, first), "too many times");
        assert!(decoded(&chain(2, 2, text, first)).is_ok());
        // so it does for a shape that takes the paint of its context, however that is written
        let context = |i, to| {
            let shapes = r#"<path d="M0 0H9V9" fill="con&#116;ext-fill"/>"#.repeat(5);
            let used = format!(r##"<symbol id="s{i}">{shapes}</symbol>"##);
            let used = format!(r##"{used}<use href="#s{i}" fill="url(#m{to})"/>"##);
            format!(r#"<pattern id="m{i}" width="1" height="1">{used}</pattern>"#)
        };
        refuses(&chain(12, 12, context, first), "too many times");
        assert!(decoded(&chain(2, 2, context, first)).is_ok());
        // few elements, but large ones
        let used = |element: String, times| {
            svg(&format!(
                "<defs>{element}</defs>{}",
                r##"<use href="#a"/>"##.repeat(times)
            ))
        };
        let path = format!(r#"<path id="a" d="M0 0{}"/>"#, "h1".repeat(40_000));
        refuses(&used(path, 4_000), "too many times");
        let text = format!(r#"<text id="a">{}</text>"#, "a ".repeat(5_000));
        refuses(&used(text, 200), "too many times");
        let dashes = format!(
            r#"<g id="a" stroke-dasharray="{}">{RECT}</g>"#,
            "1 ".repeat(20_000)
        );
        refuses(&used(dashes, 5_000), "too many times");
        let dashes = format!(r##"<use href="#a" stroke-dasharray="{}"/>"##, "1 ".repeat(20_000));
        let shapes = format!(r#"<g id="a">{}</g>"#, RECT.repeat(5_000));
        refuses(&svg(&(shapes + &dashes)), "too many times");
        let style = format!("<style>*{{color:{}}}</style>", "a".repeat(100_000));
        refuses(&svg(&(style + &"<g/>".repeat(5_000))), "too many times");
        let functions = "blur(0)".repeat(5_000);
        refuses(
            &used(format!(r#"<g id="a" filter="{functions}"/>"#), 300),
            "too many times",
        );
        let inherit = r#"<g filter="inherit"/>"#.repeat(300);
        refuses(
            &svg(&format!(r#"<g filter="{functions}">{inherit}</g>"#)),
            "too many times",
        );
    }

    #[test]
    fn unpacked_text_has_a_limit() {
        let dir = tempfile::tempdir().unwrap();
        let start = svg("").replace("</svg>", "").into_bytes();
        let spaces = std::iter::repeat_n(vec![b' '; 1 << 20], (MAX_TEXT >> 20) + 1);
        let bomb = gz([start].into_iter().chain(spaces).chain([b"</svg>".to_vec()]));
        assert!(bomb.len() < 1 << 20);
        let error = decode_in(dir.path(), "a.svgz", &bomb).map(|_| ()).unwrap_err();
        assert!(error.contains("too large"), "{error}");
        let small = gz([svg(RECT).into_bytes()]);
        assert!(drawn(&decode_in(dir.path(), "b.svgz", &small).unwrap()));

        let entity = format!(r#"<!DOCTYPE svg [<!ENTITY a "{}">]>"#, "x".repeat(1 << 20));
        refuses(
            &(entity + &svg(&format!("<text>{}</text>", "&a;".repeat(100)))),
            "too much text",
        );
        let elements = r#"<!DOCTYPE svg [<!ENTITY a "<g>&#38;b;</g>">]>"#;
        refuses(&(elements.to_owned() + &svg("&a;")), "more than text");
        // what Illustrator writes
        let ns = r#"<!DOCTYPE svg PUBLIC "-//W3C//DTD SVG 1.1//EN" "http://www.w3.org/svg11.dtd" [
            <!ENTITY ns_svg "http://www.w3.org/2000/svg">
        ]>"#;
        let file = ns.to_owned() + &svg(RECT).replace("http://www.w3.org/2000/svg", "&ns_svg;");
        assert!(drawn(&decoded(&file).unwrap()));
    }

    #[test]
    fn pictures_inside_have_the_same_limits() {
        let dir = tempfile::tempdir().unwrap();
        let image =
            |href: &str| svg(&format!(r#"<image width="50" height="50" href="{href}"/>"#)).into_bytes();
        let data = |text: &str| {
            let hex: String = text.bytes().map(|b| format!("%{b:02x}")).collect();
            image(&format!("data:image/svg+xml,{hex}"))
        };
        let deep = nested("<g>", 20_000, "</g>");
        let full = svg(r#"<rect width="100" height="100"/>"#);
        std::fs::write(dir.path().join("deep.svg"), &deep).unwrap();
        std::fs::write(dir.path().join("full.svg"), &full).unwrap();
        let shown = |data: &[u8]| drawn(&decode_in(dir.path(), "a.svg", data).unwrap());
        assert!(shown(&data(&full)));
        assert!(shown(&image("full.svg")));
        // the drawing stays, without the picture
        assert!(!shown(&data(&deep)));
        assert!(!shown(&image("deep.svg")));
        assert!(!shown(&image("/dev/zero")));

        let png = |name: &str, w, h| {
            let path = dir.path().join(name);
            image::RgbaImage::from_pixel(w, h, image::Rgba([1, 2, 3, 255]))
                .save(path)
                .unwrap();
        };
        png("small.png", 4, 4);
        assert!(shown(&image("small.png")));
        // says it is 60000 pixels wide and high
        let mut large = std::fs::read(dir.path().join("small.png")).unwrap();
        large[16..24].copy_from_slice(&[0, 0, 0xea, 0x60, 0, 0, 0xea, 0x60]);
        let crc = flate2::Crc::new();
        let crc = [&large[12..29]].iter().fold(crc, |mut crc, part| {
            crc.update(part);
            crc
        });
        large[29..33].copy_from_slice(&crc.sum().to_be_bytes());
        std::fs::write(dir.path().join("large.png"), large).unwrap();
        assert!(!shown(&image("large.png")));
    }

    #[test]
    fn layers_have_a_limit() {
        let pattern = |size: u32| {
            let pattern = format!(
                r#"<pattern id="p" width="{size}" height="{size}" patternUnits="userSpaceOnUse">{RECT}</pattern>"#
            );
            svg(&(pattern + r#"<rect width="50" height="50" fill="url(#p)"/>"#))
        };
        refuses(&pattern(1_000_000), "too much memory");
        assert!(drawn(&decoded(&pattern(100)).unwrap()));
    }
}
