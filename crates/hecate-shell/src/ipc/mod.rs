//! IPC: the shell's own socket ([`server`], [`client`]), the targets the binds call ([`targets`]) and
//! the compositor's ([`compositor`]).
//!
//! The shell's socket speaks newline-delimited JSON, one [`Request`] line in, one
//! [`Response`] line out, like hecate's own socket:
//!
//! ```text
//! {"call":{"target":"bar","function":"toggle","args":[]}}   ->  {"ok":null}
//! {"call":{"target":"gameMode","function":"isOn","args":[]}} -> {"ok":"false"}
//! {"call":{"target":"settings","function":"open","args":[]}} -> {"not_mine":null}
//! "targets"                                                   -> {"targets":[...]}
//! ```
//!
//! `not_mine` means no panel of the shell answers that target (it is switched off, or there is
//! none): `hecate-shell msg` prints an error and exits 1.

pub mod client;
pub mod compositor;
pub mod server;
pub mod targets;

use serde::{Deserialize, Serialize};

pub use targets::{TARGETS, Ty};

/// Environment variable naming the shell's socket.
pub const SOCKET_ENV: &str = "HECATE_SHELL_SOCKET";

/// The shell's socket: one per user, like `qs ipc --any-display`, so binds, a TTY and ssh all
/// reach it.
pub fn socket_path() -> std::path::PathBuf {
    if let Some(p) = std::env::var_os(SOCKET_ENV).filter(|p| !p.is_empty()) {
        return p.into();
    }
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|p| !p.is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            // SAFETY: getuid has no failure mode.
            std::path::PathBuf::from(format!("/run/user/{}", unsafe { libc_getuid() }))
        });
    dir.join("hecate-shell.sock")
}

unsafe extern "C" {
    #[link_name = "getuid"]
    fn libc_getuid() -> u32;
}

/// A call as the command line gives it: every argument a string, like `qs ipc call`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Call {
    pub target: String,
    pub function: String,
    #[serde(default)]
    pub args: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Request {
    Call(Call),
    /// The targets the running native shell answers right now.
    Targets,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Response {
    /// Done; the function's return value as `qs ipc call` prints it, if it has one.
    Ok(Option<String>),
    /// No native panel or service answers this target now.
    NotMine,
    Error(String),
    Targets(Vec<String>),
}

/// An argument after checking it against the target's signature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Arg {
    Str(String),
    Int(i64),
    Bool(bool),
}

impl Arg {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Arg::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_int(&self) -> Option<i64> {
        match self {
            Arg::Int(i) => Some(*i),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Arg::Bool(b) => Some(*b),
            _ => None,
        }
    }
}

/// A call checked against [`TARGETS`]: a known target and function, the right number of
/// arguments, each of the right type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checked {
    pub target: &'static targets::Target,
    pub function: &'static targets::Function,
    pub args: Vec<Arg>,
}

impl Checked {
    pub fn target(&self) -> &'static str {
        self.target.name
    }

    pub fn function(&self) -> &'static str {
        self.function.name
    }

    /// The first argument as a string (most targets take one at most).
    pub fn str_arg(&self, i: usize) -> &str {
        self.args.get(i).and_then(Arg::as_str).unwrap_or("")
    }

    /// An int argument, 0 when it isn't one.
    pub fn int_arg(&self, i: usize) -> i64 {
        self.args.get(i).and_then(Arg::as_int).unwrap_or(0)
    }
}

impl Call {
    pub fn new(target: &str, function: &str, args: &[&str]) -> Call {
        Call {
            target: target.into(),
            function: function.into(),
            args: args.iter().map(|a| a.to_string()).collect(),
        }
    }

    /// Check the call like Quickshell does, with errors in the same spirit.
    pub fn check(&self) -> Result<Checked, String> {
        let target =
            targets::target(&self.target).ok_or_else(|| format!("no target named {:?}", self.target))?;
        let function = target
            .function(&self.function)
            .ok_or_else(|| format!("target {:?} has no function {:?}", self.target, self.function))?;
        let most = function.args.len();
        if self.args.len() > most || self.args.len() < most - function.optional {
            return Err(format!(
                "{}.{} takes {} argument(s), got {}: {function}",
                target.name,
                function.name,
                if function.optional > 0 {
                    format!("{} to {most}", most - function.optional)
                } else {
                    most.to_string()
                },
                self.args.len()
            ));
        }
        let args = function
            .args
            .iter()
            .zip(&self.args)
            .map(|((name, ty), raw)| {
                parse_arg(*ty, raw).ok_or_else(|| {
                    format!(
                        "argument {name} of {}.{}: {raw:?} is not a {}",
                        target.name,
                        function.name,
                        ty.name()
                    )
                })
            })
            .collect::<Result<_, _>>()?;
        Ok(Checked {
            target,
            function,
            args,
        })
    }
}

fn parse_arg(ty: Ty, raw: &str) -> Option<Arg> {
    match ty {
        Ty::Str => Some(Arg::Str(raw.to_owned())),
        Ty::Int => raw.trim().parse().ok().map(Arg::Int),
        Ty::Bool => match raw.trim() {
            "true" | "1" => Some(Arg::Bool(true)),
            "false" | "0" => Some(Arg::Bool(false)),
            _ => None,
        },
    }
}

#[cfg(test)]
mod tests;
