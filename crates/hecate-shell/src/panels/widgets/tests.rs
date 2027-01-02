//! The mouse or a finger goes down on a widget, something changes by itself, and it is let go.

use haiiro_iced::iced::Size;
use haiiro_iced::testing::held;

use super::*;
use crate::config::Config;
use crate::services::notifications::{Notification, State as Notifications};
use sources::{Commit, Todo, Updates};
use views::V;

type Said = Vec<(Vec<Message>, Vec<Message>)>;

fn change(key: &str, free: bool, before: &Widgets, after: &Widgets) -> Said {
    let ctx = Ctx::new(Arc::new(Config::default()));
    let view = |w| {
        let v = V {
            w,
            ctx: &ctx,
            now: Local::at(0),
        };
        views::view(&v, key, free, false).unwrap()
    };
    let said = held(Size::new(460., 360.), || view(before), || view(after));
    assert!(!said.is_empty(), "nothing to press on {key}");
    said
}

/// What a task is written from may change while its button is down: the click still counts.
#[test]
fn a_click_is_not_lost_when_what_it_sends_changes() {
    let brief = |minute| {
        let mut w = Widgets::default();
        w.now.minute = minute;
        w
    };
    let notes = |n: usize| {
        let mut w = Widgets::default();
        w.data.updates = Some(Updates::CakeOs {
            installed: "a".into(),
            behind: Some(n as u64),
            commits: vec![
                Commit {
                    sha: "abcdef0".into(),
                    subject: "fix".into()
                };
                n
            ],
        });
        w
    };
    let digest = |n: u32| {
        let mut w = Widgets::default();
        w.claude.locked_at = 1;
        w.data.notifications = Some(Arc::new(Notifications {
            list: (1..=n)
                .map(|id| Notification {
                    id,
                    time: 2,
                    summary: "s".into(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }));
        w
    };
    for (key, before, after) in [
        ("claudeBrief", brief(1), brief(2)),
        ("claudeUpdates", notes(2), notes(3)),
        ("claudeDigest", digest(2), digest(3)),
    ] {
        for free in [false, true] {
            for (was, got) in change(key, free, &before, &after) {
                assert_eq!(was.len(), got.len(), "{key}: {was:?} got lost");
            }
        }
    }
}

/// The file changes while a line's check is held: the line that came to its place isn't ticked.
#[test]
fn a_held_check_stays_with_its_line() {
    let list = |lines: &[&str]| {
        let mut w = Widgets::default();
        w.data.todo = lines
            .iter()
            .map(|l| Todo {
                content: (*l).to_owned(),
                done: false,
            })
            .collect();
        w
    };
    let (before, after) = (list(&["milk", "bread"]), list(&["eggs", "milk", "bread"]));
    let alone = change("todo", true, &before, &before);
    let ticks = |m: &[Message]| m.iter().any(|m| matches!(m, Message::TodoToggle(..)));
    // the check answers on the release, the rest of the line on the press
    assert!(alone.iter().any(|(_, got)| ticks(got)));
    for (was, got) in change("todo", true, &before, &after) {
        assert!(!ticks(&got), "pressed {was:?}, did {got:?}");
    }
}

/// The widget's short form is `rm`; what runs is the whole line, and the widget is taller for it.
#[test]
fn the_sessions_widget_shows_the_command_it_allows() {
    use crate::services::claude::bridge;
    let with = |detail: &str| {
        let mut w = Widgets::default();
        w.claude.bridge = Some(Arc::new(bridge::State {
            sessions: vec![bridge::Session {
                id: "s".into(),
                state: "waiting".into(),
                ..Default::default()
            }],
            requests: vec![bridge::Request {
                id: "r".into(),
                session_id: "s".into(),
                subject: "rm".into(),
                detail: detail.into(),
                ..Default::default()
            }],
            ..Default::default()
        }));
        w
    };
    let ctx = Ctx::new(Arc::new(Config::default()));
    let height = |w: &Widgets| {
        let v = V {
            w,
            ctx: &ctx,
            now: Local::at(0),
        };
        let ui = haiiro_iced::testing::Ui::sized(
            views::view(&v, "claudeSessions", false, false).unwrap(),
            Size::new(460., 800.),
        );
        ui.taken().height
    };
    let (one, many) = (with("rm -rf a"), with(&["rm -rf a"; 9].join("\n")));
    assert!(height(&many) > height(&one) + 100.);
    let mut cut = with("rm -rf a");
    Arc::make_mut(cut.claude.bridge.as_mut().unwrap()).requests[0].detail_cut = true;
    assert!(height(&cut) > height(&one), "it says that there was more");
}

/// Two tools with the same values must not look the same, however long their names are.
#[test]
fn the_sessions_widget_names_the_tool_a_request_uses() {
    // without a font nothing is drawn, and nothing looks like nothing
    haiiro_iced::fonts::load();
    use crate::services::claude::bridge;
    let ctx = Ctx::new(Arc::new(Config::default()));
    let drawn = |tool: &str, text_length: Option<u64>| {
        let mut w = Widgets::default();
        w.claude.bridge = Some(Arc::new(bridge::State {
            sessions: vec![bridge::Session {
                id: "s".into(),
                state: "waiting".into(),
                ..Default::default()
            }],
            requests: vec![bridge::Request {
                id: "r".into(),
                session_id: "s".into(),
                name: "a-project-with-a-name".into(),
                verb: if text_length.is_some() { "write" } else { "use" }.into(),
                text_length,
                subject: format!("a server with a long name: {tool}"),
                detail: r#"{"id": 7}"#.into(),
                ..Default::default()
            }],
            ..Default::default()
        }));
        let v = V {
            w: &w,
            ctx: &ctx,
            now: Local::at(0),
        };
        let view = views::view(&v, "claudeSessions", false, false).unwrap();
        haiiro_iced::testing::Ui::sized(view, Size::new(460., 800.)).draw()
    };
    assert!(drawn("read", None) == drawn("read", None));
    assert!(drawn("read", None) != drawn("wipe", None));
    // and how long a file it writes is
    assert!(drawn("a.txt", Some(5000)) != drawn("a.txt", Some(9000)));
}

/// One came in after the question was asked: it was never looked at.
#[test]
fn clearing_the_rest_leaves_what_the_digest_never_saw() {
    let mut w = Widgets::default();
    w.claude.locked_at = 1;
    w.claude.digest_ids = vec![1, 2];
    w.claude.picks = vec![(1, "a person asks".into())];
    w.claude.digest.finish(Ok("1: a person asks".into()));
    w.data.notifications = Some(Arc::new(Notifications {
        list: [3, 1, 2]
            .map(|id| Notification {
                id,
                time: 2,
                summary: "s".into(),
                ..Default::default()
            })
            .into(),
        ..Default::default()
    }));
    let cleared: Vec<_> = change("claudeDigest", false, &w, &w)
        .into_iter()
        .flat_map(|(_, got)| got)
        .filter_map(|m| match m {
            Message::ClearDigest(ids) => Some(ids),
            _ => None,
        })
        .collect();
    assert!(
        !cleared.is_empty() && cleared.iter().all(|ids| *ids == [2]),
        "{cleared:?}"
    );
}
