//! The details of the process (or unit) under the cursor.

use haiiro_iced::iced::widget::{Row as IRow, column, container};
use haiiro_iced::iced::{Alignment, Element, Length, Padding};
use haiiro_iced::tokens::{Ink, Role};
use haiiro_iced::{Seg, keycap, seg, text};

use hecate_sysinfo::Process;

use super::view::{PAD, PANE, ch, code, fill};
use super::{App, Message};
use crate::act;
use crate::fmt;
use crate::table::{self, Line};

/// What fits on a line of the pane, in cells.
fn room() -> usize {
    ((PANE - 2. * PAD) / ch()).floor() as usize
}

fn heading<'a>(words: &str) -> Element<'a, Message> {
    container(text(Role::Label, words.to_uppercase()).ink(Ink::InkMuted))
        .padding(Padding {
            top: 10.,
            bottom: 2.,
            ..Padding::ZERO
        })
        .into()
}

/// `key  value`, the value in segments, with the key cap that acts on it.
fn kv<'a>(key: &str, value: Vec<Seg>, cap: Option<&str>) -> Element<'a, Message> {
    let mut segs = vec![seg(fmt::pad(key, 12), Ink::Muted)];
    segs.extend(value);
    let mut r = IRow::new()
        .spacing(6.)
        .align_y(Alignment::Center)
        .push(code(segs));
    if let Some(c) = cap {
        r = r.push(keycap(c.to_owned()));
    }
    r.into()
}

fn val(s: impl Into<String>, ink: Ink) -> Vec<Seg> {
    vec![seg(s.into(), ink)]
}

/// Unix time of `jiffies` after boot.
fn start_unix(start_time: u64) -> Option<f64> {
    let up: f64 = std::fs::read_to_string("/proc/uptime")
        .ok()?
        .split_whitespace()
        .next()?
        .parse()
        .ok()?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs_f64();
    // SAFETY: sysconf is a plain query.
    let hz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) }.max(1) as f64;
    Some(now - up + start_time as f64 / hz)
}

/// `20:02` in the local time zone.
fn clock(unix: f64) -> String {
    let t = unix as libc::time_t;
    // SAFETY: localtime_r writes into the struct we give it.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let ok = !unsafe { libc::localtime_r(&t, &mut tm) }.is_null();
    if ok {
        format!("{:02}:{:02}", tm.tm_hour, tm.tm_min)
    } else {
        String::new()
    }
}

impl App {
    pub fn pane_view(&self) -> Element<'_, Message> {
        let body: Element<'_, Message> = match self.current() {
            Some(Line::Proc(r)) => self.proc_pane(&self.procs()[r.index]),
            Some(Line::Group(g)) => self.unit_pane(g),
            None => container(text(Role::Code, "nothing selected").ink(Ink::Muted))
                .padding(PAD)
                .into(),
        };
        fill(
            container(body)
                .padding(Padding::from([PAD, PAD]))
                .width(PANE)
                .height(Length::Fill),
            Ink::Base,
        )
        .width(PANE)
        .height(Length::Fill)
        .into()
    }

    fn proc_pane<'a>(&'a self, p: &'a Process) -> Element<'a, Message> {
        let fetched = self
            .fetched
            .as_ref()
            .filter(|f| (f.pid, f.start_time) == (p.pid, p.start_time));
        let started = start_unix(p.start_time);
        let mut sub = format!("pid {} · {}", p.pid, act::state_word(p.state));
        if let Some(s) = started {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs_f64())
                .unwrap_or(s);
            sub.push_str(&format!(" · started {} · {}", clock(s), fmt::age(now - s)));
        }
        let mut c = column![
            text(Role::Body, fmt::fit(&p.name, room())).ink(Ink::Text),
            text(Role::Caption, fmt::fit(&sub, room() + 8)).ink(Ink::Subtle),
        ]
        .spacing(2);

        c = c.push(heading("where it runs"));
        match &p.unit {
            Some(u) => c = c.push(kv("unit", val(fmt::fit(&u.name, room() - 10), Ink::Foam), None)),
            None => c = c.push(kv("unit", val("none", Ink::Muted), None)),
        }
        let parent = self.procs().iter().find(|q| q.pid == p.ppid);
        c = c.push(kv(
            "parent",
            match parent {
                Some(q) => vec![
                    seg(q.name.clone(), Ink::Text),
                    seg(format!(" {}", q.pid), Ink::Subtle),
                ],
                None => val(p.ppid.to_string(), Ink::Subtle),
            },
            None,
        ));
        let cmd = fetched
            .map(|f| f.details.args.join(" "))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| p.cmdline.clone());
        c = c.push(kv("command", val(fmt::fit(&cmd, room() - 10), Ink::Text), None));
        if let Some(cwd) = fetched.and_then(|f| f.details.cwd.as_ref()) {
            c = c.push(kv("folder", val(fmt::fit(cwd, room() - 10), Ink::Foam), None));
        }

        c = c.push(heading("what it takes"));
        let cpu_time = hecate_sysinfo::proc::format_cpu_time(p.cpu_time);
        c = c.push(kv(
            "cpu",
            vec![
                seg(format!("{}%", fmt::share(p.cpu)), fmt::tone(p.cpu)),
                seg(
                    format!(" · {} threads · {cpu_time} of cpu", p.threads),
                    Ink::Muted,
                ),
            ],
            None,
        ));
        let pss = fetched.and_then(|f| f.details.pss);
        c = c.push(kv(
            "memory",
            vec![
                seg(fmt::kib(p.rss), Ink::Text),
                seg(
                    match pss {
                        Some(s) => format!(" · pss {}", fmt::kib(s)),
                        None => " · pss not readable".into(),
                    },
                    Ink::Muted,
                ),
            ],
            None,
        ));
        if let Some(g) = &p.gpu {
            c = c.push(kv(
                "gpu",
                vec![
                    seg(format!("{:.0}%", g.busy * 100.), fmt::tone(g.busy)),
                    seg(format!(" · {} vram", fmt::kib(g.vram)), Ink::Muted),
                ],
                None,
            ));
        }
        let io = p.io.map(|i| (i.read_bps, i.write_bps));
        let files = fetched.map(|f| f.details.files.len());
        let mut disk = vec![];
        match io {
            Some((r, w)) => disk.push(seg(
                format!("r {} · w {}", fmt::rate_short(r), fmt::rate_short(w)),
                Ink::Text,
            )),
            None => disk.push(seg("not readable", Ink::Muted)),
        }
        if let Some(n) = files {
            disk.push(seg(format!(" · {n} files open"), Ink::Muted));
        }
        c = c.push(kv("disk", disk, Some("o")));

        c = c.push(heading("priority"));
        c = c.push(kv(
            "nice",
            vec![seg(
                p.nice.to_string(),
                if p.nice < 0 { Ink::Gold } else { Ink::Text },
            )],
            Some("n"),
        ));
        c = c.push(kv(
            "io",
            match fetched.and_then(|f| f.io) {
                Some((class, level)) => val(class.describe(level), Ink::Text),
                None => val("not readable", Ink::Muted),
            },
            Some("i"),
        ));
        let limits = fetched
            .map(|f| {
                f.details
                    .limits
                    .iter()
                    .filter(|(_, v)| v != "max" && v != "100")
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        c = c.push(kv(
            "limits",
            if limits.is_empty() {
                val("none on this unit", Ink::Muted)
            } else {
                val(
                    fmt::fit(
                        &limits
                            .iter()
                            .map(|(k, v)| format!("{k} {v}"))
                            .collect::<Vec<_>>()
                            .join(", "),
                        room() - 10,
                    ),
                    Ink::Text,
                )
            },
            None,
        ));

        c = c.push(heading("more"));
        let kids: Vec<&Process> = self.procs().iter().filter(|q| q.ppid == p.pid).collect();
        c = c.push(kv(
            "children",
            if kids.is_empty() {
                val("none", Ink::Muted)
            } else {
                let mut v = Vec::new();
                for (i, k) in kids.iter().take(3).enumerate() {
                    if i > 0 {
                        v.push(seg(", ", Ink::Muted));
                    }
                    v.push(seg(k.name.clone(), Ink::Text));
                    v.push(seg(format!(" {}", k.pid), Ink::Subtle));
                }
                if kids.len() > 3 {
                    v.push(seg(format!(" +{}", kids.len() - 3), Ink::Muted));
                }
                v
            },
            None,
        ));
        let env = fetched.map(|f| f.details.environ.len()).unwrap_or(0);
        c = c.push(kv(
            "environment",
            if env > 0 {
                val(format!("{env} variables"), Ink::Text)
            } else {
                val("not readable (not yours)", Ink::Muted)
            },
            Some("e"),
        ));
        if self.files
            && let Some(f) = fetched
        {
            c = c.push(heading("open files"));
            for (fd, target) in f.details.files.iter().take(24) {
                c = c.push(code(vec![
                    seg(fmt::pad_left(&fd.to_string(), 3), Ink::Subtle),
                    seg(format!("  {}", fmt::fit(target, room() - 5)), Ink::Iris),
                ]));
            }
        }
        if self.env
            && let Some(f) = fetched
        {
            c = c.push(heading("environment"));
            for line in f.details.environ.iter().take(24) {
                c = c.push(code(vec![seg(fmt::fit(line, room()), Ink::Text)]));
            }
        }
        c.into()
    }

    fn unit_pane<'a>(&'a self, g: &'a table::Group) -> Element<'a, Message> {
        let mut c = column![
            text(Role::Body, fmt::fit(&g.name, room())).ink(Ink::Foam),
            text(
                Role::Caption,
                match &g.unit {
                    Some(u) => format!(
                        "{} · {}",
                        match u.kind {
                            hecate_sysinfo::UnitKind::Service => "service",
                            hecate_sysinfo::UnitKind::Scope => "scope",
                        },
                        match u.user {
                            Some(uid) => format!("of {}'s manager", self.users().name(uid)),
                            None => "of the system".into(),
                        }
                    ),
                    None => "processes in no unit".into(),
                }
            )
            .ink(Ink::Subtle),
        ]
        .spacing(2);
        c = c.push(heading("what it takes"));
        c = c.push(kv("processes", val(g.procs.to_string(), Ink::Text), None));
        c = c.push(kv(
            "cpu",
            val(format!("{}%", fmt::share(g.cpu)), fmt::tone(g.cpu)),
            None,
        ));
        c = c.push(kv("memory", val(fmt::kib(g.rss), Ink::Text), None));
        if g.gpu > 0. {
            c = c.push(kv(
                "gpu",
                val(
                    format!("{:.0}% · {} vram", g.gpu * 100., fmt::kib(g.vram)),
                    Ink::Text,
                ),
                None,
            ));
        }
        c = c.push(kv("disk", val(fmt::rate_short(g.io), Ink::Text), None));
        if let Some(u) = &g.unit {
            c = c.push(heading("where it runs"));
            c = c.push(kv(
                "cgroup",
                val(fmt::fit(&u.cgroup, room() - 10), Ink::Foam),
                None,
            ));
        }
        c = c.push(heading("act on it"));
        c = c.push(kv("signal", val("every process of it", Ink::Muted), Some("K")));
        c = c.push(kv("stop", val("the whole unit", Ink::Muted), Some("u")));
        c = c.push(kv("weights", val("cpu and io", Ink::Muted), Some("p")));
        c.into()
    }
}
