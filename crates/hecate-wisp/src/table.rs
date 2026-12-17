//! The process list as lines: a flat list, a tree by parent, or a tree by systemd unit, sorted
//! and filtered, and the cursor over them.
//!
//! [`lines`] turns a sample into what the window draws, one [`Line`] per row; nothing here
//! draws or reads the machine. The cursor stays on its row while the list moves under it, as
//! htop's does, unless it follows a process ([`Cursor::follow`]), when it stays on the process.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use hecate_sysinfo::proc::Users;
use hecate_sysinfo::{Process, Unit};
use serde::{Deserialize, Serialize};

/// How the processes are laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// One flat list, sorted by the column.
    List,
    /// A tree by parent process.
    Parent,
    /// Grouped by systemd unit, each group a tree by parent.
    #[default]
    Unit,
}

impl Mode {
    pub fn next(self) -> Mode {
        match self {
            Mode::List => Mode::Parent,
            Mode::Parent => Mode::Unit,
            Mode::Unit => Mode::List,
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Mode::List => "list",
            Mode::Parent => "tree by parent",
            Mode::Unit => "tree by unit",
        }
    }

    /// The badge in the status line.
    pub fn badge(self) -> &'static str {
        match self {
            Mode::List => "LIST",
            Mode::Parent | Mode::Unit => "TREE",
        }
    }
}

/// A column of the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Column {
    Pid,
    Name,
    User,
    Cpu,
    Mem,
    Gpu,
    Io,
    Nice,
    Threads,
    State,
    Unit,
}

impl Column {
    pub const ALL: [Column; 11] = [
        Column::Pid,
        Column::Name,
        Column::User,
        Column::Cpu,
        Column::Mem,
        Column::Gpu,
        Column::Io,
        Column::Nice,
        Column::Threads,
        Column::State,
        Column::Unit,
    ];

    pub fn word(self) -> &'static str {
        match self {
            Column::Pid => "pid",
            Column::Name => "name",
            Column::User => "user",
            Column::Cpu => "cpu",
            Column::Mem => "mem",
            Column::Gpu => "gpu",
            Column::Io => "io",
            Column::Nice => "ni",
            Column::Threads => "thr",
            Column::State => "s",
            Column::Unit => "unit",
        }
    }

    pub fn parse(s: &str) -> Option<Column> {
        let s = s.trim().to_ascii_lowercase();
        Column::ALL
            .into_iter()
            .find(|c| c.word() == s)
            .or(match s.as_str() {
                "memory" | "rss" => Some(Column::Mem),
                "nice" => Some(Column::Nice),
                "threads" => Some(Column::Threads),
                "state" => Some(Column::State),
                _ => None,
            })
    }

    /// Numbers read down: the biggest first is where a sort starts.
    pub fn numeric(self) -> bool {
        matches!(
            self,
            Column::Cpu | Column::Mem | Column::Gpu | Column::Io | Column::Threads
        )
    }
}

/// What a line stands for, to find it again after the list changed.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Sel {
    /// A process, by pid and start time.
    Proc(u32, u64),
    /// A unit's group row.
    Group(String),
}

/// A unit's row in the tree by unit.
#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    /// The unit's name, `(no unit)` for the processes in none.
    pub name: String,
    pub unit: Option<Unit>,
    pub procs: usize,
    pub cpu: f32,
    pub rss: u64,
    pub gpu: f32,
    pub vram: u64,
    pub io: f64,
    pub open: bool,
}

/// A process's row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// Into the sample's process list.
    pub index: usize,
    pub depth: usize,
    /// The tree's branches in front of the name (`│ ├─ `).
    pub trail: String,
    /// Shown only because something below it matched the filter.
    pub dim: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Line {
    Group(Group),
    Proc(Row),
}

impl Line {
    pub fn sel(&self, procs: &[Process]) -> Sel {
        match self {
            Line::Group(g) => Sel::Group(g.name.clone()),
            Line::Proc(r) => Sel::Proc(procs[r.index].pid, procs[r.index].start_time),
        }
    }
}

/// What to lay out.
pub struct Query<'a> {
    pub mode: Mode,
    pub sort: Column,
    pub desc: bool,
    /// Matches the name, command line, user, unit or pid (case ignored); empty shows everything.
    pub filter: &'a str,
    /// The unit groups that are open.
    pub open: &'a HashSet<String>,
}

pub const NO_UNIT: &str = "(no unit)";

fn unit_name(p: &Process) -> &str {
    p.unit.as_ref().map(|u| u.name.as_str()).unwrap_or(NO_UNIT)
}

fn io_of(p: &Process) -> f64 {
    p.io.map(|i| i.read_bps + i.write_bps).unwrap_or(0.)
}

fn gpu_of(p: &Process) -> f32 {
    p.gpu.as_ref().map(|g| g.busy).unwrap_or(0.)
}

fn number(c: Column, p: &Process) -> Option<f64> {
    Some(match c {
        Column::Pid => p.pid as f64,
        Column::Cpu => p.cpu as f64,
        Column::Mem => p.rss as f64,
        Column::Gpu => gpu_of(p) as f64,
        Column::Io => io_of(p),
        Column::Nice => p.nice as f64,
        Column::Threads => p.threads as f64,
        _ => return None,
    })
}

fn text(c: Column, p: &Process, users: &Users) -> String {
    match c {
        Column::Name => p.name.to_lowercase(),
        Column::User => users.name(p.uid),
        Column::Unit => unit_name(p).to_lowercase(),
        Column::State => p.state.to_string(),
        _ => String::new(),
    }
}

/// `a` against `b` in the column's order, the pid breaking ties.
fn order(c: Column, desc: bool, users: &Users, a: &Process, b: &Process) -> Ordering {
    let by = match (number(c, a), number(c, b)) {
        (Some(x), Some(y)) => x.total_cmp(&y),
        _ => text(c, a, users).cmp(&text(c, b, users)),
    };
    let by = if desc { by.reverse() } else { by };
    by.then(a.pid.cmp(&b.pid))
}

/// Which processes the filter keeps, and which of them it matches itself (the rest are kept
/// only as the parents of one that does).
fn filter(
    procs: &[Process],
    users: &Users,
    text: &str,
    tree: bool,
    same_unit: bool,
) -> (Vec<bool>, Vec<bool>) {
    let f = text.trim().to_lowercase();
    if f.is_empty() {
        return (vec![true; procs.len()], vec![true; procs.len()]);
    }
    let matched: Vec<bool> = procs
        .iter()
        .map(|p| {
            p.name.to_lowercase().contains(&f)
                || p.cmdline.to_lowercase().contains(&f)
                || users.name(p.uid).to_lowercase().contains(&f)
                || unit_name(p).to_lowercase().contains(&f)
                || p.pid.to_string() == f
        })
        .collect();
    let mut kept = matched.clone();
    if tree {
        let by_pid: HashMap<u32, usize> = procs.iter().enumerate().map(|(i, p)| (p.pid, i)).collect();
        for (i, _) in matched.iter().enumerate().filter(|(_, m)| **m) {
            let mut at = i;
            // up the parents, with a bound against a cycle in a torn sample
            for _ in 0..procs.len() {
                let parent = by_pid
                    .get(&procs[at].ppid)
                    .filter(|&&p| !same_unit || unit_name(&procs[p]) == unit_name(&procs[at]));
                match parent {
                    Some(&p) if p != at && !kept[p] => {
                        kept[p] = true;
                        at = p;
                    }
                    Some(&p) if p != at => at = p,
                    _ => break,
                }
            }
        }
    }
    (kept, matched)
}

/// `idx` as a forest by parent; `connect` draws branches in front of the roots too.
fn forest(
    procs: &[Process],
    idx: &[usize],
    q: &Query,
    users: &Users,
    matched: &[bool],
    connect: bool,
) -> Vec<Row> {
    let present: HashSet<u32> = idx.iter().map(|&i| procs[i].pid).collect();
    let mut children: HashMap<u32, Vec<usize>> = HashMap::new();
    let mut roots = Vec::new();
    for &i in idx {
        let p = &procs[i];
        if present.contains(&p.ppid) && p.ppid != p.pid {
            children.entry(p.ppid).or_default().push(i);
        } else {
            roots.push(i);
        }
    }
    let cmp = |a: &usize, b: &usize| order(q.sort, q.desc, users, &procs[*a], &procs[*b]);
    roots.sort_by(cmp);
    for kids in children.values_mut() {
        kids.sort_by(cmp);
    }
    // each entry: the process, its own branch prefix, its children's prefix, its depth
    let mut stack: Vec<(usize, String, String, usize)> = Vec::new();
    let n = roots.len();
    for (k, &r) in roots.iter().enumerate().rev() {
        let last = k + 1 == n;
        let (own, kids) = if connect {
            (branch(last), gap(last))
        } else {
            ("", "")
        };
        stack.push((r, own.into(), kids.into(), 0));
    }
    let mut out = Vec::with_capacity(idx.len());
    while let Some((i, own, kids, depth)) = stack.pop() {
        out.push(Row {
            index: i,
            depth,
            trail: own,
            dim: !matched[i],
        });
        if let Some(ch) = children.get(&procs[i].pid) {
            let n = ch.len();
            for (k, &c) in ch.iter().enumerate().rev() {
                let last = k + 1 == n;
                stack.push((
                    c,
                    format!("{kids}{}", branch(last)),
                    format!("{kids}{}", gap(last)),
                    depth + 1,
                ));
            }
        }
    }
    out
}

fn branch(last: bool) -> &'static str {
    if last { "└─ " } else { "├─ " }
}

fn gap(last: bool) -> &'static str {
    if last { "   " } else { "│  " }
}

/// The list as lines.
pub fn lines(procs: &[Process], users: &Users, q: &Query) -> Vec<Line> {
    let tree = q.mode != Mode::List;
    let (kept, matched) = filter(procs, users, q.filter, tree, q.mode == Mode::Unit);
    let idx: Vec<usize> = (0..procs.len()).filter(|&i| kept[i]).collect();
    match q.mode {
        Mode::List => {
            let mut idx = idx;
            idx.sort_by(|a, b| order(q.sort, q.desc, users, &procs[*a], &procs[*b]));
            idx.into_iter()
                .map(|i| {
                    Line::Proc(Row {
                        index: i,
                        depth: 0,
                        trail: String::new(),
                        dim: false,
                    })
                })
                .collect()
        }
        Mode::Parent => forest(procs, &idx, q, users, &matched, false)
            .into_iter()
            .map(Line::Proc)
            .collect(),
        Mode::Unit => {
            let mut groups: Vec<(Group, Vec<usize>)> = Vec::new();
            let mut at: HashMap<&str, usize> = HashMap::new();
            for &i in &idx {
                let p = &procs[i];
                let name = unit_name(p);
                let g = *at.entry(name).or_insert_with(|| {
                    groups.push((
                        Group {
                            name: name.to_owned(),
                            unit: p.unit.clone(),
                            procs: 0,
                            cpu: 0.,
                            rss: 0,
                            gpu: 0.,
                            vram: 0,
                            io: 0.,
                            open: q.open.contains(name) || !q.filter.trim().is_empty(),
                        },
                        Vec::new(),
                    ));
                    groups.len() - 1
                });
                let (g, members) = &mut groups[g];
                g.procs += 1;
                g.cpu += p.cpu;
                g.rss += p.rss;
                g.gpu += gpu_of(p);
                g.vram += p.gpu.as_ref().map(|x| x.vram).unwrap_or(0);
                g.io += io_of(p);
                members.push(i);
            }
            let group_key = |g: &Group| match q.sort {
                Column::Cpu => Some(g.cpu as f64),
                Column::Mem => Some(g.rss as f64),
                Column::Gpu => Some(g.gpu as f64),
                Column::Io => Some(g.io),
                Column::Pid | Column::Nice | Column::Threads | Column::State => Some(g.procs as f64),
                _ => None,
            };
            groups.sort_by(|(a, _), (b, _)| {
                let by = match (group_key(a), group_key(b)) {
                    (Some(x), Some(y)) => x.total_cmp(&y),
                    _ => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                };
                let by = if q.desc { by.reverse() } else { by };
                by.then_with(|| a.name.cmp(&b.name))
            });
            let mut out = Vec::with_capacity(idx.len() + groups.len());
            for (g, members) in groups {
                let open = g.open;
                out.push(Line::Group(g));
                if open {
                    out.extend(
                        forest(procs, &members, q, users, &matched, true)
                            .into_iter()
                            .map(Line::Proc),
                    );
                }
            }
            out
        }
    }
}

/// The processes of a group of lines: every process of the unit, open or not.
pub fn members(procs: &[Process], unit: &str) -> Vec<usize> {
    (0..procs.len())
        .filter(|&i| unit_name(&procs[i]) == unit)
        .collect()
}

/// The cursor: a row, what it is on, and the window of rows shown.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Cursor {
    pub index: usize,
    /// The first row shown.
    pub top: usize,
    /// Stays on the process (or group) it is on while the list changes.
    pub follow: bool,
    pub sel: Option<Sel>,
}

impl Cursor {
    /// The list changed (or the window did): put the cursor where it belongs.
    pub fn reconcile(&mut self, lines: &[Line], procs: &[Process], rows: usize) {
        if lines.is_empty() {
            *self = Cursor {
                follow: self.follow,
                ..Cursor::default()
            };
            return;
        }
        let found = self
            .sel
            .as_ref()
            .filter(|_| self.follow)
            .and_then(|s| lines.iter().position(|l| &l.sel(procs) == s));
        match found {
            Some(i) => self.index = i,
            None => {
                if self.follow {
                    // what it followed is gone
                    self.follow = false;
                }
                self.index = self.index.min(lines.len() - 1);
            }
        }
        self.sel = Some(lines[self.index].sel(procs));
        self.keep_visible(lines.len(), rows);
    }

    /// Moves by `delta` rows, stopping at the ends.
    pub fn step(&mut self, delta: isize, lines: &[Line], procs: &[Process], rows: usize) {
        if lines.is_empty() {
            return;
        }
        let to = (self.index as isize + delta).clamp(0, lines.len() as isize - 1) as usize;
        self.jump(to, lines, procs, rows);
    }

    pub fn jump(&mut self, to: usize, lines: &[Line], procs: &[Process], rows: usize) {
        if lines.is_empty() {
            return;
        }
        self.index = to.min(lines.len() - 1);
        self.sel = Some(lines[self.index].sel(procs));
        self.keep_visible(lines.len(), rows);
    }

    pub fn keep_visible(&mut self, len: usize, rows: usize) {
        let rows = rows.max(1);
        if self.index < self.top {
            self.top = self.index;
        } else if self.index >= self.top + rows {
            self.top = self.index + 1 - rows;
        }
        self.top = self.top.min(len.saturating_sub(rows));
    }

    /// The wheel: moves the window, not the cursor.
    pub fn scroll(&mut self, delta: isize, len: usize, rows: usize) {
        let max = len.saturating_sub(rows.max(1));
        self.top = (self.top as isize + delta).clamp(0, max as isize) as usize;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hecate_sysinfo::UnitKind;

    fn unit(n: &str) -> Option<Unit> {
        Some(Unit {
            name: n.into(),
            kind: UnitKind::Service,
            user: Some(1000),
            cgroup: String::new(),
        })
    }

    fn p(pid: u32, ppid: u32, name: &str, cpu: f32, rss: u64, u: Option<&str>) -> Process {
        Process {
            pid,
            ppid,
            start_time: pid as u64 * 10,
            name: name.into(),
            cmdline: format!("/usr/bin/{name} --flag"),
            cpu,
            rss,
            unit: u.and_then(unit),
            threads: 1,
            ..Default::default()
        }
    }

    fn fixture() -> Vec<Process> {
        vec![
            p(1, 0, "systemd", 0.0, 10, None),
            p(100, 1, "steam", 0.1, 600, Some("app-steam.scope")),
            p(101, 100, "reaper", 0.0, 2, Some("app-steam.scope")),
            p(102, 101, "deepwell", 0.4, 5000, Some("app-steam.scope")),
            p(103, 101, "gamescope", 0.0, 48, Some("app-steam.scope")),
            p(200, 1, "zen", 0.07, 3000, Some("app-zen.scope")),
            p(201, 200, "zen web", 0.0, 100, Some("app-zen.scope")),
            p(300, 1, "hecate-shell", 0.01, 148, Some("hecate-shell.service")),
        ]
    }

    fn query<'a>(mode: Mode, sort: Column, filter: &'a str, open: &'a HashSet<String>) -> Query<'a> {
        Query {
            mode,
            sort,
            desc: sort.numeric(),
            filter,
            open,
        }
    }

    fn names(procs: &[Process], lines: &[Line]) -> Vec<String> {
        lines
            .iter()
            .map(|l| match l {
                Line::Group(g) => format!("[{}{}]", g.name, if g.open { "" } else { " +" }),
                Line::Proc(r) => format!("{}{}", r.trail, procs[r.index].name),
            })
            .collect()
    }

    #[test]
    fn a_list_sorts_by_the_column() {
        let ps = fixture();
        let open = HashSet::new();
        let l = lines(&ps, &Users::parse(""), &query(Mode::List, Column::Cpu, "", &open));
        assert_eq!(names(&ps, &l)[..3], ["deepwell", "steam", "zen"]);
        let l = lines(&ps, &Users::parse(""), &query(Mode::List, Column::Mem, "", &open));
        assert_eq!(names(&ps, &l)[0], "deepwell");
        let mut q = query(Mode::List, Column::Name, "", &open);
        q.desc = false;
        let l = lines(&ps, &Users::parse(""), &q);
        assert_eq!(names(&ps, &l)[0], "deepwell");
    }

    #[test]
    fn a_tree_by_parent_draws_branches() {
        let ps = fixture();
        let open = HashSet::new();
        let l = lines(
            &ps,
            &Users::parse(""),
            &query(Mode::Parent, Column::Pid, "", &open),
        );
        let n = names(&ps, &l);
        assert_eq!(n[0], "systemd");
        assert_eq!(n[1], "├─ steam");
        assert_eq!(n[2], "│  └─ reaper");
        assert_eq!(n[3], "│     ├─ deepwell");
        assert_eq!(n[4], "│     └─ gamescope");
        assert_eq!(n[5], "├─ zen");
        assert_eq!(n[6], "│  └─ zen web");
        assert_eq!(n[7], "└─ hecate-shell");
    }

    #[test]
    fn units_group_and_open_and_close() {
        let ps = fixture();
        let mut open = HashSet::new();
        let l = lines(&ps, &Users::parse(""), &query(Mode::Unit, Column::Cpu, "", &open));
        // busiest group first, every group closed
        assert_eq!(
            names(&ps, &l),
            [
                "[app-steam.scope +]",
                "[app-zen.scope +]",
                "[hecate-shell.service +]",
                "[(no unit) +]"
            ]
        );
        let Line::Group(g) = &l[0] else { panic!() };
        assert_eq!(g.procs, 4);
        assert!((g.cpu - 0.5).abs() < 1e-6);
        open.insert("app-steam.scope".to_string());
        let l = lines(&ps, &Users::parse(""), &query(Mode::Unit, Column::Cpu, "", &open));
        let n = names(&ps, &l);
        assert_eq!(n[0], "[app-steam.scope]");
        assert_eq!(n[1], "└─ steam");
        assert_eq!(n[2], "   └─ reaper");
        assert_eq!(n[3], "      ├─ deepwell");
        assert_eq!(n.len(), 4 + 4);
    }

    #[test]
    fn the_filter_keeps_parents_dim_and_opens_groups() {
        let ps = fixture();
        let open = HashSet::new();
        let l = lines(
            &ps,
            &Users::parse(""),
            &query(Mode::Unit, Column::Cpu, "deepw", &open),
        );
        let n = names(&ps, &l);
        assert_eq!(
            n,
            [
                "[app-steam.scope]",
                "└─ steam",
                "   └─ reaper",
                "      └─ deepwell"
            ]
        );
        let dim: Vec<bool> = l
            .iter()
            .filter_map(|l| if let Line::Proc(r) = l { Some(r.dim) } else { None })
            .collect();
        assert_eq!(dim, [true, true, false]);
        // a list keeps only the matches
        let l = lines(
            &ps,
            &Users::parse(""),
            &query(Mode::List, Column::Cpu, "ZEN", &open),
        );
        assert_eq!(names(&ps, &l), ["zen", "zen web"]);
        // and so does a pid
        let l = lines(
            &ps,
            &Users::parse(""),
            &query(Mode::List, Column::Cpu, "300", &open),
        );
        assert_eq!(names(&ps, &l), ["hecate-shell"]);
    }

    #[test]
    fn the_cursor_keeps_its_row_unless_it_follows() {
        let mut ps = fixture();
        let open = HashSet::new();
        let q = query(Mode::List, Column::Mem, "", &open);
        let users = Users::parse("");
        let mut l = lines(&ps, &users, &q);
        let mut c = Cursor::default();
        c.reconcile(&l, &ps, 5);
        c.step(1, &l, &ps, 5);
        assert_eq!(c.sel, Some(Sel::Proc(200, 2000)));
        // zen shrinks: it moves down the list
        ps[5].rss = 1;
        l = lines(&ps, &users, &q);
        let mut stays = c.clone();
        stays.reconcile(&l, &ps, 5);
        assert_eq!(stays.index, 1);
        assert_ne!(stays.sel, Some(Sel::Proc(200, 2000)));
        let mut follows = c.clone();
        follows.follow = true;
        follows.reconcile(&l, &ps, 5);
        assert_eq!(follows.sel, Some(Sel::Proc(200, 2000)));
        assert!(follows.index > 1);
        // what it follows exits: it stops following
        ps.retain(|p| p.pid != 200);
        l = lines(&ps, &users, &q);
        follows.reconcile(&l, &ps, 5);
        assert!(!follows.follow);
    }

    #[test]
    fn the_window_follows_the_cursor() {
        let ps = fixture();
        let open = HashSet::new();
        let l = lines(&ps, &Users::parse(""), &query(Mode::List, Column::Pid, "", &open));
        let mut c = Cursor::default();
        c.reconcile(&l, &ps, 3);
        c.step(5, &l, &ps, 3);
        assert_eq!((c.index, c.top), (5, 3));
        c.step(-5, &l, &ps, 3);
        assert_eq!((c.index, c.top), (0, 0));
        c.scroll(100, l.len(), 3);
        assert_eq!(c.top, 5);
        c.step(100, &l, &ps, 3);
        assert_eq!(c.index, 7);
    }

    #[test]
    fn columns_parse() {
        assert_eq!(Column::parse("CPU"), Some(Column::Cpu));
        assert_eq!(Column::parse("memory"), Some(Column::Mem));
        assert_eq!(Column::parse("nope"), None);
    }
}
