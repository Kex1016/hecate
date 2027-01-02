//! What nushell and Seance say to each other over the tab's socket: HTTP, since nushell's `http post` is
//! its one way to a socket, with a JSON body.
//!
//! | `POST` | Body | Answer |
//! | --- | --- | --- |
//! | `/hello` | `{nushell, history: [past]}` | 204 |
//! | `/line` | `{line, pos, cwd}`, what nushell gives its hinter | 200, `{number, rest, look}` |
//! | `/list` | `{number, rows, more, place, signature}` | 204 |
//! | `/ran` | `{line}`, null if nushell doesn't keep it | 204 |
//!
//! - a `past` is a line that ran before, as text, or `{line, when, cwd, took, status}` with what nushell
//!   knows of it. `when` is in nanoseconds since 1970 and `took` in nanoseconds.
//! - `look` is `"no"`, `"quiet"` or `"asked"`, and `rest` is null when there is none.
//! - `rows` are those of `commandline complete --detailed` as they are. A row of a command may have a
//!   `signature` on top, while there is room. Only `value` and `span` have to be there.
//! - `place` is what `commandline complete --input` calls so, as it is.
//! - a `signature` is `{name, about, parameters, types}`. A parameter is a row of `scope commands`'
//!   signatures as it is (`parameter_name`, `parameter_type`, `syntax_shape`, `is_optional`,
//!   `short_flag`, `description`), without the types of input and output. Those are in `types`, a pair
//!   `[input, output]` each.
//!
//! What may be missing may be null too, and fields nobody knows are passed over. A row that makes no
//! sense costs only itself.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use serde_json::error::Category;

use super::{
    Hello, Kind, List, Look, MOST_HISTORY, MOST_ROWS, Parameter, ParameterKind, Past, Place, PlaceKind, Ran,
    Reply, Signature, Source, Suggestion, Told, Words,
};

pub const HELLO: &str = "/hello";
pub const LINE: &str = "/line";
pub const LIST: &str = "/list";
pub const RAN: &str = "/ran";

/// Bytes in the body of a [`HELLO`].
pub const MOST_HELLO: usize = 1 << 20;
/// Bytes in any other body.
pub const MOST_BODY: usize = 64 << 10;

/// The longest name of a type or a parameter.
const SHAPE: usize = 120;

#[derive(Debug, thiserror::Error)]
pub enum Wrong {
    #[error("no such path")]
    Path,
    #[error("more than {0} bytes")]
    Long(usize),
    /// What kind of mistake, in which line and column.
    #[error("wrong JSON ({0:?}, {1}:{2})")]
    Json(Category, usize, usize),
    #[error("the cursor is not in the line")]
    Cursor,
}

/// serde's own message quotes what it couldn't read, and that is what somebody typed. So it isn't kept.
impl From<serde_json::Error> for Wrong {
    fn from(e: serde_json::Error) -> Wrong {
        Wrong::Json(e.classify(), e.line(), e.column())
    }
}

/// What the shell said.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Said {
    Hello(Hello),
    Told(Told),
    List(List),
    Ran(Option<String>),
}

/// How long the body of a request to `path` may be. To be asked before the body is read.
pub fn most(path: &str) -> Result<usize, Wrong> {
    match path {
        HELLO => Ok(MOST_HELLO),
        LINE | LIST | RAN => Ok(MOST_BODY),
        _ => Err(Wrong::Path),
    }
}

/// Reads a request.
pub fn read(path: &str, body: &[u8]) -> Result<Said, Wrong> {
    let most = most(path)?;
    if body.len() > most {
        return Err(Wrong::Long(most));
    }
    Ok(match path {
        HELLO => {
            let hello: HelloBody = serde_json::from_slice(body)?;
            let mut history = hello.history.unwrap_or_default();
            history.drain(..history.len().saturating_sub(MOST_HISTORY));
            Said::Hello(Hello {
                nushell: hello.nushell,
                history: history
                    .into_iter()
                    .filter_map(some::<PastBody>)
                    .map(Past::from)
                    .collect(),
            })
        }
        LINE => {
            let line: LineBody = serde_json::from_slice(body)?;
            Said::Told(Told::new(line.line, line.pos, line.cwd).ok_or(Wrong::Cursor)?)
        }
        LIST => Said::List(serde_json::from_slice::<ListBody>(body)?.into()),
        RAN => Said::Ran(serde_json::from_slice::<RanBody>(body)?.line),
        _ => return Err(Wrong::Path),
    })
}

/// The body that answers a [`LINE`].
pub fn write(reply: &Reply) -> Vec<u8> {
    let body = ReplyBody {
        number: reply.number,
        rest: reply.rest.as_deref(),
        look: match reply.look {
            Look::No => "no",
            Look::Quiet => "quiet",
            Look::Asked => "asked",
        },
    };
    serde_json::to_vec(&body).expect("numbers and text can be written as JSON")
}

#[derive(Serialize)]
struct ReplyBody<'a> {
    number: u64,
    rest: Option<&'a str>,
    look: &'a str,
}

#[derive(Deserialize)]
struct HelloBody {
    nushell: String,
    history: Option<Vec<Value>>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum PastBody {
    Line(String),
    Known {
        line: String,
        when: Option<i64>,
        cwd: Option<String>,
        took: Option<i64>,
        status: Option<i32>,
    },
}

impl From<PastBody> for Past {
    fn from(past: PastBody) -> Past {
        let time = |nanos: Option<i64>| {
            let nanos = nanos.and_then(|n| u64::try_from(n).ok());
            nanos.map(Duration::from_nanos)
        };
        match past {
            PastBody::Line(line) => Past {
                line,
                ran: Ran::default(),
            },
            PastBody::Known {
                line,
                when,
                cwd,
                took,
                status,
            } => Past {
                line,
                ran: Ran {
                    when: time(when).and_then(|t| SystemTime::UNIX_EPOCH.checked_add(t)),
                    folder: cwd.map(|cwd| Ran::folder(Path::new(&cwd))),
                    took: time(took),
                    status,
                },
            },
        }
    }
}

#[derive(Deserialize)]
struct LineBody {
    line: String,
    pos: usize,
    cwd: PathBuf,
}

#[derive(Deserialize)]
struct RanBody {
    line: Option<String>,
}

#[derive(Deserialize)]
struct ListBody {
    number: u64,
    rows: Option<Vec<Value>>,
    more: Option<bool>,
    place: Option<Value>,
    signature: Option<Value>,
}

/// `value` as a `T`, if it is one.
fn some<T: for<'a> Deserialize<'a>>(value: Value) -> Option<T> {
    serde_json::from_value(value)
        .map_err(Wrong::from)
        .inspect_err(|e| tracing::debug!("passed over: {e}"))
        .ok()
}

impl From<ListBody> for List {
    fn from(body: ListBody) -> List {
        let rows = body.rows.unwrap_or_default();
        List {
            more: body.more.unwrap_or(false) || rows.len() > MOST_ROWS,
            rows: rows
                .into_iter()
                .take(MOST_ROWS)
                .filter_map(some::<RowBody>)
                .map(Suggestion::from)
                .collect(),
            place: body.place.and_then(some::<PlaceBody>).map(Place::from),
            signature: body
                .signature
                .and_then(some::<SignatureBody>)
                .map(Signature::from),
            ..List::new(body.number, Source::Shell)
        }
    }
}

#[derive(Deserialize)]
struct Span {
    start: usize,
    end: usize,
}

#[derive(Deserialize)]
struct RowBody {
    value: String,
    span: Span,
    description: Option<String>,
    append_whitespace: Option<bool>,
    kind: Option<String>,
    r#type: Option<String>,
    signature: Option<Value>,
}

impl From<RowBody> for Suggestion {
    fn from(row: RowBody) -> Suggestion {
        let kind = match (row.kind.as_deref(), row.r#type.as_deref()) {
            (Some("command"), Some("keyword")) => Kind::Keyword,
            (Some("command"), Some("alias")) => Kind::Alias,
            (Some("command"), Some("external")) => Kind::Program,
            (Some("command"), _) => Kind::Command,
            (Some("flag"), _) => Kind::Flag,
            (Some("file"), _) => Kind::File,
            (Some("directory"), _) => Kind::Folder,
            (Some("variable"), _) => Kind::Variable,
            (Some("cell-path"), _) => Kind::Field,
            (Some("module"), _) => Kind::Module,
            (Some("operator"), _) => Kind::Operator,
            _ => Kind::Value,
        };
        Suggestion {
            space: row.append_whitespace.unwrap_or(false),
            signature: row
                .signature
                .and_then(some::<SignatureBody>)
                .map(|s| Box::new(s.into())),
            ..Suggestion::new(&row.value, kind, row.span.start..row.span.end)
                .about(row.description.as_deref().unwrap_or_default())
        }
    }
}

#[derive(Deserialize)]
struct PlaceBody {
    kind: String,
    target: Span,
    command: Option<Vec<String>>,
    index: Option<usize>,
    flag: Option<String>,
    shape: Option<String>,
}

impl From<PlaceBody> for Place {
    fn from(place: PlaceBody) -> Place {
        Place {
            kind: match (place.kind.as_str(), place.index, place.flag) {
                ("command", ..) => PlaceKind::Command,
                ("flag-name", ..) => PlaceKind::Flag,
                ("flag-value", _, Some(flag)) => PlaceKind::FlagValue(flag),
                ("positional", Some(number), _) => PlaceKind::Positional(number),
                ("external-arg", Some(number), _) => PlaceKind::External(number),
                _ => PlaceKind::Other,
            },
            command: place.command.unwrap_or_default(),
            word: place.target.start..place.target.end,
            shape: place.shape.map(|s| Words::new(&s, SHAPE)),
        }
    }
}

#[derive(Deserialize)]
struct SignatureBody {
    name: String,
    about: Option<String>,
    parameters: Option<Vec<Value>>,
    types: Option<Vec<(Option<String>, Option<String>)>>,
}

impl From<SignatureBody> for Signature {
    fn from(body: SignatureBody) -> Signature {
        let shape = |s: Option<String>| Words::new(s.as_deref().unwrap_or("any"), SHAPE);
        Signature {
            name: Words::new(&body.name, Suggestion::LABEL),
            about: Words::new(body.about.as_deref().unwrap_or_default(), Suggestion::ABOUT),
            parameters: body
                .parameters
                .unwrap_or_default()
                .into_iter()
                .filter_map(some::<ParameterBody>)
                .filter_map(ParameterBody::parameter)
                .collect(),
            types: body
                .types
                .unwrap_or_default()
                .into_iter()
                .map(|(input, output)| (shape(input), shape(output)))
                .collect(),
        }
    }
}

#[derive(Deserialize)]
struct ParameterBody {
    parameter_name: Option<String>,
    parameter_type: String,
    syntax_shape: Option<String>,
    is_optional: Option<bool>,
    short_flag: Option<String>,
    description: Option<String>,
}

impl ParameterBody {
    fn parameter(self) -> Option<Parameter> {
        let kind = match self.parameter_type.as_str() {
            "positional" => ParameterKind::Positional,
            "rest" => ParameterKind::Rest,
            "named" => ParameterKind::Named,
            "switch" => ParameterKind::Switch,
            _ => return None,
        };
        let name = match self.parameter_name?.as_str() {
            // nushell leaves the name out of a parameter that is called just this
            "" if kind == ParameterKind::Rest => Words::new("rest", SHAPE),
            name => Words::new(name, SHAPE),
        };
        Some(Parameter {
            name,
            kind,
            short: self.short_flag.and_then(|s| Words::new(&s, 1).chars().next()),
            shape: self.syntax_shape.map(|s| Words::new(&s, SHAPE)),
            optional: self.is_optional.unwrap_or(false),
            about: Words::new(self.description.as_deref().unwrap_or_default(), Suggestion::ABOUT),
        })
    }
}

#[cfg(test)]
mod tests;
