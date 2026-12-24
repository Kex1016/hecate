//! The `portal` target: questions Crossroads (`hecate-crossroads`, the portal backend) asks the
//! person, routed by the core to the panel that draws that kind of dialog. The contract is
//! Crossroads' (`crates/hecate-crossroads/src/shell.rs`):
//!
//! | Call | Arguments | Answer |
//! | --- | --- | --- |
//! | `portal ask <question>` | JSON with at least `id` and `kind` | the panel's JSON answer, `{"response": 0/1/2, ...}`, when the person answers |
//! | `portal update <id> <changes>` | JSON object of changed fields | none, at once |
//! | `portal close <id>` | | none, at once; the `ask` answers `{"response": 2}` |
//!
//! A panel takes kinds with [`Panel::portal_kinds`](super::panel::Panel::portal_kinds), gets
//! the question in [`Panel::portal_ask`](super::panel::Panel::portal_ask) and answers later,
//! from any of its updates, with [`answer`]. `ask` holds its connection until then.
//!
//! **One dialog at a time** (plan part 1, "Two dialogs at once"): a question that comes while
//! another is open, or while the session is locked or locking, waits in a queue and is handed
//! to its panel once nothing is open and the session is unlocked. A waiting question is never
//! shown to a panel when it goes: `close`, or its asker leaving (the `ask` connection closed),
//! drops it and answers 2. `portal_close` reaches a panel only for the question it holds.
//!
//! No panel for the kind: `not_mine`, so Crossroads refuses the request and says so.

use std::collections::VecDeque;
use std::sync::Mutex;

use serde_json::Value;

use crate::ipc::Response;
use crate::ipc::server::Responder;

/// Answer the question `id` (the panel that was handed it calls this from an update). The
/// answer is an object with at least `response` (0 done, 1 cancelled by the person, 2 other).
/// Answers to questions the core no longer holds are dropped.
pub fn answer(id: &str, answer: Value) {
    with_answers(|answers| answers.push((id.to_owned(), answer)));
}

/// Answers given since the core last looked.
#[cfg(not(test))]
static ANSWERS: Mutex<Vec<(String, Value)>> = Mutex::new(Vec::new());

// One list for each test: they run in parallel, and a test that runs the core would take the
// answers of the others.
#[cfg(test)]
thread_local! {
    static ANSWERS: Mutex<Vec<(String, Value)>> = const { Mutex::new(Vec::new()) };
}

fn with_answers<T>(f: impl FnOnce(&mut Vec<(String, Value)>) -> T) -> T {
    #[cfg(not(test))]
    return f(&mut ANSWERS.lock().unwrap());
    #[cfg(test)]
    ANSWERS.with(|answers| f(&mut answers.lock().unwrap()))
}

/// Take the answer a panel gave to `id` (panel tests).
#[cfg(test)]
pub fn take_answer(id: &str) -> Option<Value> {
    with_answers(|answers| {
        let at = answers.iter().position(|(i, _)| i == id)?;
        Some(answers.remove(at).1)
    })
}

fn take_answers() -> Vec<(String, Value)> {
    with_answers(std::mem::take)
}

/// One question.
pub struct Held {
    pub id: String,
    pub kind: String,
    pub question: Value,
    /// The panel (index in the core's list) that draws this kind.
    pub panel: usize,
    responder: Responder,
}

/// What the core must do after a step of the queue.
#[derive(Debug, PartialEq)]
pub enum Step {
    /// Hand `id` to panel `panel` (`portal_ask`).
    Ask { panel: usize, id: String },
    /// Panel `panel` must drop its dialog for `id` (`portal_close`).
    Close { panel: usize, id: String },
    /// Tell panel `panel` that `id` changed (`portal_update`).
    Update {
        panel: usize,
        id: String,
        changes: Value,
    },
}

/// The open question and the ones waiting.
#[derive(Default)]
pub struct Queue {
    open: Option<Held>,
    waiting: VecDeque<Held>,
}

/// The `{"response": 2}` a question gets when it ends without the person.
fn ended() -> Response {
    Response::Ok(Some(serde_json::json!({ "response": 2 }).to_string()))
}

/// The fields of `changes` over `into`'s.
fn merge(into: &mut Value, changes: &Value) {
    if let (Value::Object(into), Value::Object(changes)) = (into, changes) {
        for (k, v) in changes {
            into.insert(k.clone(), v.clone());
        }
    }
}

impl Queue {
    /// The question being shown.
    pub fn open(&self) -> Option<&Held> {
        self.open.as_ref()
    }

    /// A question to the question with `id`'s panel, `None` if nobody draws its kind (the
    /// caller answers `not_mine`). `Err` for a question that isn't JSON with `id` and `kind`.
    pub fn ask(
        &mut self,
        text: &str,
        responder: Responder,
        panel_for: impl Fn(&str) -> Option<usize>,
    ) -> Result<Option<()>, (String, Responder)> {
        let question: Value = match serde_json::from_str(text) {
            Ok(v @ Value::Object(_)) => v,
            _ => return Err(("the question isn't a JSON object".into(), responder)),
        };
        let field = |k: &str| {
            question
                .get(k)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        let (id, kind) = (field("id"), field("kind"));
        if id.is_empty() || kind.is_empty() {
            return Err(("the question has no id or kind".into(), responder));
        }
        let Some(panel) = panel_for(&kind) else {
            responder.send(Response::NotMine);
            return Ok(None);
        };
        // The same id again: the older one is over.
        self.drop_id(&id);
        self.waiting.push_back(Held {
            id,
            kind,
            question,
            panel,
            responder,
        });
        Ok(Some(()))
    }

    /// End `id` without the person, wherever it is. The open one needs its panel told.
    fn drop_id(&mut self, id: &str) -> Option<Step> {
        if let Some(at) = self.waiting.iter().position(|h| h.id == id) {
            let held = self.waiting.remove(at).expect("position is in range");
            held.responder.send(ended());
            return None;
        }
        if self.open.as_ref().is_some_and(|h| h.id == id) {
            let held = self.open.take().expect("checked");
            held.responder.send(ended());
            return Some(Step::Close {
                panel: held.panel,
                id: held.id,
            });
        }
        None
    }

    /// `portal close <id>`.
    pub fn close(&mut self, id: &str) -> Option<Step> {
        self.drop_id(id)
    }

    /// `portal update <id> <changes>`: a waiting question takes the changes into its question,
    /// the open one is passed to its panel.
    pub fn update(&mut self, id: &str, changes: Value) -> Option<Step> {
        if let Some(held) = self.waiting.iter_mut().find(|h| h.id == id) {
            merge(&mut held.question, &changes);
            return None;
        }
        let held = self.open.as_mut().filter(|h| h.id == id)?;
        merge(&mut held.question, &changes);
        Some(Step::Update {
            panel: held.panel,
            id: id.to_owned(),
            changes,
        })
    }

    /// After every message: pass on the panels' answers, drop questions whose asker left, and
    /// hand the next question to its panel when nothing is open and the session isn't locked.
    /// `enabled` says whether a panel is still switched on: a question for one that went off
    /// ends with 2.
    pub fn pump(&mut self, locked: bool, enabled: impl Fn(usize) -> bool) -> Vec<Step> {
        self.pump_with(take_answers(), locked, enabled)
    }

    fn pump_with(
        &mut self,
        answers: Vec<(String, Value)>,
        locked: bool,
        enabled: impl Fn(usize) -> bool,
    ) -> Vec<Step> {
        let mut steps = Vec::new();
        for (id, answer) in answers {
            if self.open.as_ref().is_some_and(|h| h.id == id) {
                let held = self.open.take().expect("checked");
                let answer = match answer {
                    v @ Value::Object(_) => v,
                    _ => serde_json::json!({ "response": 2 }),
                };
                held.responder.send(Response::Ok(Some(answer.to_string())));
            } else {
                tracing::debug!("portal: an answer to {id}, which isn't open");
            }
        }
        self.waiting.retain(|h| {
            let keep = !h.responder.is_gone() && enabled(h.panel);
            if !keep {
                tracing::debug!("portal: {} ended while it waited", h.id);
                h.responder.send(ended());
            }
            keep
        });
        if let Some(held) = &self.open
            && (held.responder.is_gone() || !enabled(held.panel))
        {
            let held = self.open.take().expect("checked");
            held.responder.send(ended());
            steps.push(Step::Close {
                panel: held.panel,
                id: held.id,
            });
        }
        if self.open.is_none()
            && !locked
            && let Some(next) = self.waiting.pop_front()
        {
            steps.push(Step::Ask {
                panel: next.panel,
                id: next.id.clone(),
            });
            self.open = Some(next);
        }
        steps
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(id: &str, kind: &str) -> String {
        serde_json::json!({ "id": id, "kind": kind, "title": "t" }).to_string()
    }

    fn panel_for(kind: &str) -> Option<usize> {
        match kind {
            "screencast" => Some(3),
            "access" => Some(7),
            _ => None,
        }
    }

    fn ask(queue: &mut Queue, id: &str, kind: &str) -> tokio::sync::oneshot::Receiver<Response> {
        let (responder, rx) = Responder::new();
        assert!(matches!(
            queue.ask(&q(id, kind), responder, panel_for),
            Ok(Some(()))
        ));
        rx
    }

    fn answered(rx: &mut tokio::sync::oneshot::Receiver<Response>) -> Option<Value> {
        match rx.try_recv() {
            Ok(Response::Ok(Some(text))) => serde_json::from_str(&text).ok(),
            Ok(other) => panic!("{other:?}"),
            Err(_) => None,
        }
    }

    #[test]
    fn one_at_a_time_and_held_while_locked() {
        let mut queue = Queue::default();
        let mut a = ask(&mut queue, "/a", "screencast");
        let mut b = ask(&mut queue, "/b", "access");
        assert!(
            queue.pump_with(vec![], true, |_| true).is_empty(),
            "nothing while locked"
        );
        let steps = queue.pump_with(vec![], false, |_| true);
        assert_eq!(
            steps,
            [Step::Ask {
                panel: 3,
                id: "/a".into()
            }]
        );
        assert!(
            queue.pump_with(vec![], false, |_| true).is_empty(),
            "b waits for a"
        );
        let steps = queue.pump_with(
            vec![("/a".into(), serde_json::json!({ "response": 0, "x": 1 }))],
            false,
            |_| true,
        );
        assert_eq!(answered(&mut a).unwrap()["x"], 1);
        assert_eq!(
            steps,
            [Step::Ask {
                panel: 7,
                id: "/b".into()
            }]
        );
        assert!(answered(&mut b).is_none());
    }

    #[test]
    fn closing_a_waiting_question_never_reaches_a_panel() {
        let mut queue = Queue::default();
        let _a = ask(&mut queue, "/a", "screencast");
        let mut b = ask(&mut queue, "/b", "access");
        queue.pump_with(vec![], false, |_| true);
        assert_eq!(queue.close("/b"), None);
        assert_eq!(answered(&mut b).unwrap()["response"], 2);
        assert_eq!(
            queue.close("/a"),
            Some(Step::Close {
                panel: 3,
                id: "/a".into()
            })
        );
        assert!(queue.pump_with(vec![], false, |_| true).is_empty());
    }

    #[test]
    fn an_asker_that_left_is_dropped_before_it_shows() {
        let mut queue = Queue::default();
        let _a = ask(&mut queue, "/a", "screencast");
        let b = ask(&mut queue, "/b", "access");
        queue.pump_with(vec![], false, |_| true);
        drop(b);
        let steps = queue.pump_with(
            vec![("/a".into(), serde_json::json!({"response": 1}))],
            false,
            |_| true,
        );
        assert!(steps.is_empty(), "{steps:?}");
        assert!(queue.open().is_none());
    }

    #[test]
    fn updates_merge_and_unknown_kinds_are_not_mine() {
        let mut queue = Queue::default();
        let _a = ask(&mut queue, "/a", "screencast");
        assert_eq!(queue.update("/a", serde_json::json!({ "title": "u" })), None);
        queue.pump_with(vec![], false, |_| true);
        assert_eq!(queue.open().unwrap().question["title"], "u");
        let step = queue.update("/a", serde_json::json!({ "apps": [] }));
        assert!(matches!(step, Some(Step::Update { panel: 3, .. })));
        let (responder, mut rx) = Responder::new();
        assert!(matches!(
            queue.ask(&q("/c", "wallpaper"), responder, panel_for),
            Ok(None)
        ));
        assert!(matches!(rx.try_recv(), Ok(Response::NotMine)));
        let (responder, _rx) = Responder::new();
        assert!(queue.ask("[]", responder, panel_for).is_err());
    }

    #[test]
    fn a_panel_switched_off_ends_its_questions() {
        let mut queue = Queue::default();
        let mut a = ask(&mut queue, "/a", "screencast");
        queue.pump_with(vec![], false, |_| true);
        let steps = queue.pump_with(vec![], false, |p| p != 3);
        assert_eq!(
            steps,
            [Step::Close {
                panel: 3,
                id: "/a".into()
            }]
        );
        assert_eq!(answered(&mut a).unwrap()["response"], 2);
    }
}
