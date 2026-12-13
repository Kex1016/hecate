//! The spot (`Tab`, SatchelSpot board): everything about the file under the cursor on one
//! card over the preview, and the keys that change it: permissions (`C`), owner (`O`), tags
//! (`t`), a note (`n`), a rating (`0`-`5`) and a checksum (`s`). `h`/`l` go to the previous or
//! next file without closing it.

use std::path::PathBuf;

use haiiro_iced::iced::widget::{Column, column, container};
use haiiro_iced::iced::{Background, Border, Element, Length, Padding};
use haiiro_iced::tokens::Ink;
use haiiro_iced::{rich, seg};

use hecate_satchel::core::meta::{Meta, Rating};
use hecate_satchel::core::ops::ModeSpec;
use hecate_satchel::core::vfs::{Entry, Extra, Loc};

use super::Message;
use super::fmt;
use super::model::Row;

pub struct Spot {
    pub loc: Loc,
    pub row: Row,
    pub meta: Option<Meta>,
    /// sha256, once `s` has run (`None` while it runs).
    pub checksum: Option<Option<String>>,
    pub cursor: usize,
}

impl Spot {
    pub fn new(loc: Loc, row: Row) -> Spot {
        let meta = loc
            .as_local()
            .and_then(|p| hecate_satchel::core::meta::read(p).ok());
        Spot {
            loc,
            row,
            meta,
            checksum: None,
            cursor: 0,
        }
    }

    pub fn path(&self) -> Option<PathBuf> {
        self.loc.as_local().map(PathBuf::from)
    }

    /// The fields as (label, value, ink) rows.
    pub fn fields(&self) -> Vec<(&'static str, String, Ink)> {
        let e: &Entry = &self.row.entry;
        let mut out = vec![
            ("name", self.row.shown.clone(), Ink::Iris),
            ("type", self.row.mime.clone(), Ink::Foam),
        ];
        if !e.is_dir() {
            let mut size = format!("{} ({} bytes)", fmt::size(e.size), fmt::grouped(e.size));
            if e.is_sparse() {
                size.push_str(&format!(", {} on disk", fmt::size(e.allocated)));
            }
            out.push(("size", size, Ink::Text));
        } else if let Some(n) = self.row.items {
            out.push(("holds", fmt::items(n as usize), Ink::Text));
        }
        if let Some(t) = &e.link_target {
            let ink = if e.is_broken_link() { Ink::Love } else { Ink::Text };
            let word = if e.is_broken_link() { " (broken)" } else { "" };
            out.push(("link to", format!("{}{word}", t.display()), ink));
        }
        out.push((
            "where",
            fmt::tilde(&hecate_satchel::core::archive::display(&self.loc)),
            Ink::Subtle,
        ));
        out.push((
            "rights",
            format!("{} {:04o}", fmt::perms(e.mode, e.is_symlink()), e.mode & 0o7777),
            Ink::Text,
        ));
        out.push((
            "owner",
            format!("{} : {}", fmt::user_name(e.uid), fmt::group_name(e.gid)),
            Ink::Text,
        ));
        out.push(("modified", fmt::long_time(e.mtime), Ink::Text));
        if e.btime.is_some() {
            out.push(("created", fmt::long_time(e.btime), Ink::Text));
        }
        out.push(("opened", fmt::long_time(e.atime), Ink::Subtle));
        if let Extra::Trash {
            original, deleted, ..
        } = &e.extra
        {
            out.push(("was at", fmt::tilde(original), Ink::Text));
            out.push((
                "trashed",
                super::trash::deletion_date(deleted, fmt::civil(std::time::SystemTime::now())),
                Ink::Text,
            ));
            if let Extra::Trash { trash_dir, .. } = &e.extra {
                out.push(("trash of", fmt::tilde(trash_dir), Ink::Subtle));
            }
        }
        if let Some(m) = &self.meta {
            out.push((
                "tags",
                if m.tags.is_empty() {
                    "none".into()
                } else {
                    m.tags.join(", ")
                },
                if m.tags.is_empty() { Ink::Muted } else { Ink::Gold },
            ));
            out.push(("rating", stars(m.rating), Ink::Gold));
            out.push((
                "note",
                m.comment.clone().unwrap_or_else(|| "none".into()),
                if m.comment.is_some() {
                    Ink::Text
                } else {
                    Ink::Muted
                },
            ));
        }
        match &self.checksum {
            Some(Some(s)) => out.push(("sha256", s.clone(), Ink::Foam)),
            Some(None) => out.push(("sha256", "reading...".into(), Ink::Muted)),
            None => {}
        }
        out
    }

    /// The value of the field under the cursor (`c c` copies it).
    pub fn cell(&self) -> Option<String> {
        self.fields().into_iter().nth(self.cursor).map(|f| f.1)
    }

    pub fn view<'a>(&self, rows: usize) -> Element<'a, Message> {
        let fields = self.fields();
        let mut col: Column<'a, Message> = column![rich::<Message>([
            seg("spot ", Ink::Gold),
            seg(fmt::fit(&self.row.shown, 40), Ink::Iris),
        ])];
        let start = self.cursor.saturating_sub(rows.saturating_sub(4));
        for (i, (label, value, ink)) in fields.into_iter().enumerate().skip(start) {
            let on = i == self.cursor;
            col = col.push(
                container(rich::<Message>([
                    seg(if on { "» " } else { "  " }, Ink::Rose),
                    seg(format!("{label:<9}"), Ink::Muted),
                    seg(value, ink),
                ]))
                .width(Length::Fill)
                .style(move |_| container::Style {
                    background: on.then(|| Background::Color(Ink::HighlightLow.color())),
                    ..container::Style::default()
                }),
            );
        }
        let keys: &[(&str, &str)] = &[
            ("C", "rights"),
            ("O", "owner"),
            ("t", "tags"),
            ("n", "note"),
            ("0-5", "rating"),
            ("s", "sha256"),
            ("h l", "files"),
        ];
        let mut segs = vec![seg("  ", Ink::Muted)];
        for (k, w) in keys {
            segs.push(seg(format!("{k} "), Ink::Gold));
            segs.push(seg(format!("{w}  "), Ink::Subtle));
        }
        col = col.push(rich::<Message>(segs));
        container(col)
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(Padding::from([8., 12.]))
            .style(|_| container::Style {
                background: Some(Background::Color(Ink::Surface.color())),
                border: Border {
                    color: Ink::Pine.color(),
                    width: 1.,
                    radius: 0.into(),
                },
                ..container::Style::default()
            })
            .into()
    }
}

fn stars(r: Rating) -> String {
    let n = r.get().min(5) as usize;
    if n == 0 {
        "none".into()
    } else {
        format!("{}{}", "*".repeat(n), ".".repeat(5 - n))
    }
}

/// Parses what `C` takes: octal (`644`, `0755`) or chmod's symbols (`u+x`, `go-w`, `a+rX`).
pub fn parse_mode(s: &str) -> Result<ModeSpec, String> {
    let s = s.trim();
    if s.is_empty() {
        return Err("type octal digits (644) or symbols (u+x, go-w)".into());
    }
    if s.chars().all(|c| c.is_ascii_digit()) {
        return u32::from_str_radix(s, 8)
            .ok()
            .filter(|m| *m <= 0o7777)
            .map(ModeSpec::Set)
            .ok_or_else(|| format!("`{s}` is not an octal mode"));
    }
    let (mut add, mut remove, mut exec_like_x) = (0u32, 0u32, false);
    for clause in s.split(',') {
        let op_at = clause
            .find(['+', '-'])
            .ok_or_else(|| format!("`{clause}` needs + or -"))?;
        let (who, rest) = clause.split_at(op_at);
        let plus = rest.starts_with('+');
        let mut who_mask = 0u32;
        for c in who.chars() {
            who_mask |= match c {
                'u' => 0o4700,
                'g' => 0o2070,
                'o' => 0o1007,
                'a' => 0o7777,
                _ => return Err(format!("`{c}` is not u, g, o or a")),
            };
        }
        if who_mask == 0 {
            who_mask = 0o7777;
        }
        let mut bits = 0u32;
        for c in rest[1..].chars() {
            bits |= match c {
                'r' => 0o444,
                'w' => 0o222,
                'x' => 0o111,
                'X' => {
                    exec_like_x = true;
                    0o111
                }
                's' => 0o6000,
                't' => 0o1000,
                _ => return Err(format!("`{c}` is not r, w, x, X, s or t")),
            };
        }
        let bits = bits & who_mask;
        if plus {
            add |= bits;
        } else {
            remove |= bits;
        }
    }
    Ok(ModeSpec::Change {
        add,
        remove,
        exec_like_x,
    })
}

/// Parses what `O` takes: `user`, `user:group` or `:group`, by name or number.
pub fn parse_owner(s: &str) -> Result<(Option<u32>, Option<u32>), String> {
    let (u, g) = match s.trim().split_once(':') {
        Some((u, g)) => (u, Some(g)),
        None => (s.trim(), None),
    };
    let uid = if u.is_empty() {
        None
    } else {
        Some(lookup(u, true).ok_or_else(|| format!("no user `{u}`"))?)
    };
    let gid = match g {
        None | Some("") => None,
        Some(g) => Some(lookup(g, false).ok_or_else(|| format!("no group `{g}`"))?),
    };
    if uid.is_none() && gid.is_none() {
        return Err("type user, user:group or :group".into());
    }
    Ok((uid, gid))
}

fn lookup(name: &str, user: bool) -> Option<u32> {
    if let Ok(n) = name.parse() {
        return Some(n);
    }
    let c = std::ffi::CString::new(name).ok()?;
    let mut buf = vec![0 as libc::c_char; 16384];
    unsafe {
        if user {
            let mut pw: libc::passwd = std::mem::zeroed();
            let mut out = std::ptr::null_mut();
            let r = libc::getpwnam_r(c.as_ptr(), &mut pw, buf.as_mut_ptr(), buf.len(), &mut out);
            (r == 0 && !out.is_null()).then_some(pw.pw_uid)
        } else {
            let mut gr: libc::group = std::mem::zeroed();
            let mut out = std::ptr::null_mut();
            let r = libc::getgrnam_r(c.as_ptr(), &mut gr, buf.as_mut_ptr(), buf.len(), &mut out);
            (r == 0 && !out.is_null()).then_some(gr.gr_gid)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn octal_and_symbolic_modes() {
        assert_eq!(parse_mode("644"), Ok(ModeSpec::Set(0o644)));
        assert_eq!(parse_mode("0755"), Ok(ModeSpec::Set(0o755)));
        assert!(parse_mode("999").is_err());
        assert_eq!(
            parse_mode("u+x,go-w"),
            Ok(ModeSpec::Change {
                add: 0o100,
                remove: 0o022,
                exec_like_x: false
            })
        );
        assert_eq!(
            parse_mode("a+rX"),
            Ok(ModeSpec::Change {
                add: 0o555,
                remove: 0,
                exec_like_x: true
            })
        );
        assert!(parse_mode("q+x").is_err());
        assert!(parse_mode("u").is_err());
    }

    #[test]
    fn owners_by_number_and_name() {
        assert_eq!(parse_owner("1000:100"), Ok((Some(1000), Some(100))));
        assert_eq!(parse_owner(":100"), Ok((None, Some(100))));
        assert_eq!(parse_owner("root"), Ok((Some(0), None)));
        assert!(parse_owner(":").is_err());
    }
}
