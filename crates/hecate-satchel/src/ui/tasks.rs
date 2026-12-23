//! The task list (`w`, the SatchelTasks board): running, paused and finished tasks with their
//! progress, speed, time left and the file in hand; `Space` pauses or resumes, `x` cancels,
//! `Enter` shows the folder. Finished tasks stay listed a while (failed ones until closed), so
//! a failure can still be read after the status line moved on.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use haiiro_iced::iced::widget::{Column, Space, column, container, row};
use haiiro_iced::iced::{Background, Border, Element, Length, Padding};
use haiiro_iced::tokens::Ink;
use haiiro_iced::{rich, seg};

use hecate_satchel::core::keys::Command;
use hecate_satchel::core::tasks::{Job, TaskInfo, TaskState};
use hecate_satchel::core::vfs::Loc;

use super::{App, Message, fmt};

/// How many finished tasks the list keeps.
const KEEP: usize = 24;

/// A task that ended.
#[derive(Clone, Debug)]
pub struct Ended {
    pub info: TaskInfo,
    /// The error that stopped it, or the first of the files that failed.
    pub error: Option<String>,
    pub failed: usize,
    pub skipped: usize,
    pub at: Instant,
}

/// The list's own state while it is open.
#[derive(Clone, Debug, Default)]
pub struct TaskList {
    pub cursor: usize,
}

/// What the list shows: running and queued tasks first (oldest first), then the ended ones
/// (newest first).
pub enum Item<'a> {
    Live(&'a TaskInfo),
    Ended(&'a Ended),
}

impl Item<'_> {
    pub fn id(&self) -> u64 {
        match self {
            Item::Live(i) => i.id,
            Item::Ended(e) => e.info.id,
        }
    }
}

/// The folder a job works in, for "show the folder".
pub fn job_dir(job: &Job) -> Option<PathBuf> {
    match job {
        Job::Copy { dest, .. } | Job::Move { dest, .. } | Job::Link { dest, .. } => Some(dest.clone()),
        _ => job
            .paths()
            .first()
            .and_then(|p| p.parent())
            .map(Path::to_path_buf),
    }
}

/// Remembers a task that ended, newest first, keeping at most [`KEEP`].
pub fn remember(list: &mut VecDeque<Ended>, e: Ended) {
    list.retain(|x| x.info.id != e.info.id);
    list.push_front(e);
    list.truncate(KEEP);
}

/// `41% · 38 MiB/s · 1 min left`, `paused at 12%`, `done · 2 s ago`, the error.
pub fn right_text(item: &Item, now: Instant) -> (String, Ink) {
    match item {
        Item::Live(i) => {
            let pct = percent(i);
            match i.state {
                TaskState::Queued => ("waiting".into(), Ink::Muted),
                TaskState::Counting => ("counting...".into(), Ink::Subtle),
                TaskState::Paused => (
                    pct.map(|p| format!("paused at {p}%"))
                        .unwrap_or_else(|| "paused".into()),
                    Ink::Gold,
                ),
                TaskState::Asking => ("waiting for your answer".into(), Ink::Gold),
                TaskState::Syncing => ("writing to the drive...".into(), Ink::Foam),
                _ => {
                    let mut parts = Vec::new();
                    if let Some(p) = pct {
                        parts.push(format!("{p}%"));
                    }
                    if i.speed >= 1024. {
                        parts.push(format!("{}/s", fmt::size(i.speed as u64)));
                    }
                    if let Some(eta) = i.eta {
                        parts.push(format!("{} left", fmt::duration(eta)));
                    }
                    (parts.join(" · "), Ink::Text)
                }
            }
        }
        Item::Ended(e) => {
            let ago = ago(now.saturating_duration_since(e.at));
            match (e.info.state, &e.error) {
                (TaskState::Cancelled, _) => (format!("cancelled · {ago}"), Ink::Muted),
                (_, Some(err)) => (fmt::fit(err, 48), Ink::Love),
                _ if e.skipped > 0 => (format!("done, {} skipped · {ago}", e.skipped), Ink::Gold),
                _ => (format!("done · {ago}"), Ink::Subtle),
            }
        }
    }
}

/// `2 s ago`, `1 min ago`.
fn ago(d: Duration) -> String {
    let s = d.as_secs();
    if s < 60 {
        format!("{s} s ago")
    } else if s < 3600 {
        format!("{} min ago", s / 60)
    } else {
        format!("{} h ago", s / 3600)
    }
}

fn percent(i: &TaskInfo) -> Option<u64> {
    let of = |done: u64, total: u64| done.saturating_mul(100).checked_div(total).map(|p| p.min(100));
    of(i.bytes_done, i.bytes_total).or_else(|| of(i.files_done, i.files_total))
}

/// The fraction done, for the bar.
fn fraction(i: &TaskInfo) -> f32 {
    if i.bytes_total > 0 {
        (i.bytes_done as f64 / i.bytes_total as f64).clamp(0., 1.) as f32
    } else if i.files_total > 0 {
        (i.files_done as f64 / i.files_total as f64).clamp(0., 1.) as f32
    } else {
        0.
    }
}

/// What a task that won't fit says.
pub fn short_text(i: &TaskInfo) -> String {
    format!("may not fit: {} too little free there", fmt::size(i.short_of))
}

/// The keys that work on this task, for the panel's head. `Space` says what it does to it.
fn keys(item: Option<&Item>) -> Vec<(&'static str, &'static str)> {
    let mut out = Vec::new();
    match item {
        Some(Item::Live(i)) => {
            out.push((
                "space",
                if i.state == TaskState::Paused {
                    "resume"
                } else {
                    "pause"
                },
            ));
            out.push(("x", "cancel"));
        }
        Some(Item::Ended(_)) => out.push(("x", "take off the list")),
        None => {}
    }
    if item.is_some() {
        out.push(("enter", "show the folder"));
    }
    out.push(("u", "undo the last one"));
    out
}

/// The line under the title: the file in hand and how far.
pub fn detail(item: &Item) -> String {
    let (i, ended) = match item {
        Item::Live(i) => (*i, None),
        Item::Ended(e) => (&e.info, Some(e)),
    };
    let mut parts = Vec::new();
    if let Some(e) = ended {
        if e.failed > 1 {
            parts.push(format!("{} files failed", e.failed));
        }
        if i.state == TaskState::Done && i.title.starts_with("trash") {
            parts.push("u puts them back".into());
        }
    } else if !i.current.as_os_str().is_empty() {
        parts.push(fmt::tilde(&i.current));
    }
    if i.bytes_total > 0 && !matches!(i.state, TaskState::Done) {
        parts.push(format!(
            "{} of {}",
            fmt::size(i.bytes_done),
            fmt::size(i.bytes_total)
        ));
    } else if i.files_total > 1 && ended.is_none() {
        parts.push(format!("{} of {} files", i.files_done, i.files_total));
    }
    if i.short_of > 0 && ended.is_none() {
        parts.push(short_text(i));
    }
    if i.as_root {
        parts.push("asked for your password; runs through hecate-satchel-helper".into());
    }
    parts.join(" · ")
}

fn bar<'a>(frac: f32, ink: Ink) -> Element<'a, Message> {
    let done = (frac * 1000.).round() as u16;
    let fill = |ink: Ink| {
        move |_: &haiiro_iced::iced::Theme| container::Style {
            background: Some(Background::Color(ink.color())),
            ..container::Style::default()
        }
    };
    let mut r = row![];
    if done > 0 {
        r = r.push(
            container("")
                .width(Length::FillPortion(done))
                .height(4.)
                .style(fill(ink)),
        );
    }
    if done < 1000 {
        r = r.push(
            container("")
                .width(Length::FillPortion(1000 - done))
                .height(4.)
                .style(fill(Ink::HighlightMed)),
        );
    }
    container(r)
        .width(Length::Fill)
        .padding(1)
        .style(|_| container::Style {
            border: Border {
                color: Ink::Subtle.color(),
                width: 1.,
                radius: 0.into(),
            },
            ..container::Style::default()
        })
        .into()
}

impl App {
    /// Everything the list shows, in order.
    pub fn task_items(&self) -> Vec<Item<'_>> {
        let mut out: Vec<Item> = self
            .tasks
            .values()
            .filter(|t| !super::ops::is_over(t))
            .map(Item::Live)
            .collect();
        out.extend(self.ended.iter().map(Item::Ended));
        out
    }

    pub fn open_tasks(&mut self) {
        self.task_list = Some(TaskList::default());
    }

    /// A command of the `[tasks]` section.
    pub fn tasks_command(&mut self, c: Command) {
        let n = self.task_items().len();
        let cur = self
            .task_list
            .as_ref()
            .map_or(0, |l| l.cursor)
            .min(n.saturating_sub(1));
        let id = self.task_items().get(cur).map(|i| i.id());
        let live = id
            .and_then(|id| self.tasks.get(&id))
            .filter(|t| !super::ops::is_over(t))
            .cloned();
        match c {
            Command::Close { .. } | Command::Escape { .. } | Command::TasksShow => self.task_list = None,
            Command::Arrow(m) => {
                let rows = self.rows();
                if let Some(l) = &mut self.task_list {
                    l.cursor = super::update::moved(cur, m, n, rows / 3);
                }
            }
            Command::Pause => match live.and_then(|t| self.sched.toggle_pause(t.id)) {
                Some(_) => {}
                None => self.say("that task has ended", false),
            },
            Command::Cancel => match live {
                Some(t) => {
                    self.sched.cancel(t.id);
                    self.say(format!("cancelling: {}", t.title), false);
                }
                None => {
                    // an ended one: take it off the list
                    if let Some(id) = id {
                        self.ended.retain(|e| e.info.id != id);
                    }
                }
            },
            Command::Inspect => {
                let dir = id.and_then(|id| self.task_dirs.get(&id).cloned()).or_else(|| {
                    live.as_ref()
                        .and_then(|t| t.current.parent().map(Path::to_path_buf))
                        .filter(|p| !p.as_os_str().is_empty())
                });
                match dir {
                    Some(d) if d.is_dir() => {
                        self.task_list = None;
                        self.cd(Loc::Local(d));
                    }
                    _ => self.say("that task has no folder to show", false),
                }
            }
            Command::Help => self.open_help("tasks"),
            _ => {}
        }
    }

    /// The task list panel.
    pub fn tasks_view(&self) -> Element<'_, Message> {
        let items = self.task_items();
        let cursor = self
            .task_list
            .as_ref()
            .map_or(0, |l| l.cursor)
            .min(items.len().saturating_sub(1));
        let running = self
            .tasks
            .values()
            .filter(|t| {
                matches!(
                    t.state,
                    TaskState::Running | TaskState::Counting | TaskState::Syncing | TaskState::Asking
                )
            })
            .count();
        let paused = self
            .tasks
            .values()
            .filter(|t| t.state == TaskState::Paused)
            .count();
        let failed = self.ended.iter().filter(|e| e.error.is_some()).count();
        let mut head = vec![
            seg("w", Ink::Gold),
            seg(" · ", Ink::Muted),
            seg("tasks", Ink::Text),
        ];
        for (n, what, ink) in [
            (running, "running", Ink::Foam),
            (paused, "paused", Ink::Gold),
            (failed, "failed", Ink::Love),
        ] {
            if n > 0 {
                head.push(seg(" · ", Ink::Muted));
                head.push(seg(format!("{n} {what}"), ink));
            }
        }
        let mut hints = Vec::new();
        for (key, what) in keys(items.get(cursor)) {
            let gap = if hints.is_empty() { "" } else { "  " };
            hints.push(seg(format!("{gap}{key} "), Ink::Gold));
            hints.push(seg(what, Ink::Muted));
        }
        let keys = rich::<Message>(hints);
        let mut col = Column::new().spacing(2).push(row![
            rich::<Message>(head),
            Space::new().width(Length::Fill),
            keys
        ]);
        col = col.push(
            container("")
                .height(1.)
                .width(Length::Fill)
                .style(|_| container::Style {
                    background: Some(Background::Color(Ink::InkHairline.color())),
                    ..container::Style::default()
                }),
        );
        if items.is_empty() {
            col = col.push(
                container(rich::<Message>([seg(
                    "no tasks: copies, moves, trashing and archives show here while they run",
                    Ink::Muted,
                )]))
                .padding(Padding::from([8., 4.])),
            );
        }
        let now = Instant::now();
        let fits = (self.rows() / 3).max(2);
        let start = cursor.saturating_sub(fits - 1);
        for (i, it) in items.iter().enumerate().skip(start).take(fits) {
            let on = i == cursor;
            let (info, ended) = match it {
                Item::Live(t) => (*t, None),
                Item::Ended(e) => (&e.info, Some(*e)),
            };
            let failed = ended.is_some_and(|e| e.error.is_some());
            let (icon, icon_ink) = match (info.state, failed) {
                (_, true) => ("✗", Ink::Love),
                (TaskState::Paused, _) => ("‖", Ink::Gold),
                (TaskState::Done, _) => ("✓", Ink::Foam),
                (TaskState::Cancelled, _) => ("·", Ink::Muted),
                _ => ("»", Ink::Iris),
            };
            let (right, right_ink) = right_text(it, now);
            let mut title = vec![
                seg(format!("{icon} "), icon_ink),
                seg(
                    fmt::fit(&info.title, 64),
                    if failed { Ink::Love } else { Ink::Text },
                ),
            ];
            if info.as_root {
                title.push(seg("  as root", Ink::Gold));
            }
            let mut block = column![row![
                rich::<Message>(title),
                Space::new().width(Length::Fill),
                rich::<Message>([seg(right, right_ink)])
            ]];
            if ended.is_none() || failed {
                let ink = if failed {
                    Ink::Love
                } else if info.state == TaskState::Paused {
                    Ink::Gold
                } else {
                    Ink::Foam
                };
                block = block
                    .push(container(bar(fraction(info), ink)).padding(Padding::from([2., 0.]).left(16.)));
            }
            let d = detail(it);
            if !d.is_empty() {
                block = block.push(
                    container(rich::<Message>([seg(fmt::fit(&d, 120), Ink::Subtle)]))
                        .padding(Padding::from([0., 0.]).left(16.)),
                );
            }
            col = col.push(
                container(block)
                    .width(Length::Fill)
                    .padding(Padding::from([4., 6.]))
                    .style(move |_| container::Style {
                        background: on.then(|| Background::Color(Ink::HighlightLow.color())),
                        ..container::Style::default()
                    }),
            );
        }
        container(col)
            .width(Length::Fill)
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

#[cfg(test)]
mod tests {
    use super::*;

    fn info(state: TaskState) -> TaskInfo {
        TaskInfo {
            id: 1,
            title: "copy 3 items to x".into(),
            state,
            bytes_done: 41,
            bytes_total: 100,
            files_done: 1,
            files_total: 3,
            short_of: 0,
            current: "/a/b.png".into(),
            speed: 38. * 1024. * 1024.,
            eta: Some(Duration::from_secs(72)),
            as_root: false,
        }
    }

    #[test]
    fn rows_say_how_far_a_task_is() {
        let now = Instant::now();
        let i = info(TaskState::Running);
        assert_eq!(right_text(&Item::Live(&i), now).0, "41% · 38 MiB/s · 1 min left");
        let p = info(TaskState::Paused);
        assert_eq!(right_text(&Item::Live(&p), now).0, "paused at 41%");
        let e = Ended {
            info: info(TaskState::Done),
            error: None,
            failed: 0,
            skipped: 0,
            at: now,
        };
        assert_eq!(right_text(&Item::Ended(&e), now).0, "done · 0 s ago");
        let f = Ended {
            error: Some("no space left on the device".into()),
            ..e.clone()
        };
        assert_eq!(
            right_text(&Item::Ended(&f), now),
            ("no space left on the device".into(), Ink::Love)
        );
    }

    #[test]
    fn the_keys_say_what_they_do_to_this_task() {
        let space = |s| {
            let i = info(s);
            keys(Some(&Item::Live(&i)))[0]
        };
        assert_eq!(space(TaskState::Running), ("space", "pause"));
        assert_eq!(space(TaskState::Counting), ("space", "pause"));
        assert_eq!(space(TaskState::Paused), ("space", "resume"));
        let e = Ended {
            info: info(TaskState::Done),
            error: None,
            failed: 0,
            skipped: 0,
            at: Instant::now(),
        };
        let ended = keys(Some(&Item::Ended(&e)));
        assert!(
            !ended.iter().any(|(k, _)| *k == "space"),
            "an ended task can't be paused"
        );
        assert_eq!(keys(None), [("u", "undo the last one")]);
    }

    #[test]
    fn a_task_that_will_not_fit_says_how_much_is_missing() {
        let mut i = info(TaskState::Running);
        assert!(!detail(&Item::Live(&i)).contains("fit"));
        i.short_of = 936 << 20;
        assert!(detail(&Item::Live(&i)).ends_with("may not fit: 936 MiB too little free there"));
    }

    #[test]
    fn the_list_keeps_the_newest_ended_tasks() {
        let mut l = VecDeque::new();
        for id in 0..40 {
            let mut i = info(TaskState::Done);
            i.id = id;
            remember(
                &mut l,
                Ended {
                    info: i,
                    error: None,
                    failed: 0,
                    skipped: 0,
                    at: Instant::now(),
                },
            );
        }
        assert_eq!(l.len(), KEEP);
        assert_eq!(l.front().unwrap().info.id, 39);
    }

    #[test]
    fn a_copy_shows_its_destination() {
        let j = Job::Copy {
            sources: vec!["/a/x".into()],
            dest: "/b".into(),
            opts: Default::default(),
        };
        assert_eq!(job_dir(&j), Some(PathBuf::from("/b")));
        let j = Job::Trash {
            paths: vec!["/c/d".into()],
        };
        assert_eq!(job_dir(&j), Some(PathBuf::from("/c")));
    }
}
