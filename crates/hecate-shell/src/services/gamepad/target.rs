//! The `gamepad` IPC target, a panel with no surfaces: it keeps the gamepad service running
//! while it is switched on (so the mode switch works before any pad panel opens) and answers
//! `hecate-shell msg gamepad state` (JSON, for the VM test and for debugging detection) and
//! `hecate-shell msg gamepad recheck`. `gamepad waitMode <mode>` answers with the mode once it is
//! another one than `<mode>`: Crossroads follows gamepad mode with it, without a poll.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use futures::{FutureExt, Stream, StreamExt};
use iced::{Element, Task};
use serde_json::{Value, json};

use super::{Gamepad, LAST_CHECK_US, Mode, Owner, State};
use crate::core::panel::{Answer, Ctx, Event, Panel};
use crate::core::surfaces::SurfaceKey;
use crate::ipc::Checked;
use crate::services::hub::Handle;

#[derive(Debug, Clone)]
pub enum Message {}

#[derive(Default)]
pub struct GamepadTarget(Option<Handle<Gamepad>>);

/// A mode's name in the answers.
fn mode_name(mode: Mode) -> &'static str {
    match mode {
        Mode::Desktop => "desktop",
        Mode::Pad => "pad",
        Mode::Game => "game",
    }
}

/// The first mode in `states` that is not called `not`.
async fn next_mode(states: impl Stream<Item = Arc<State>>, not: String) -> Result<Option<String>, String> {
    let mut states = std::pin::pin!(states);
    while let Some(s) = states.next().await {
        let mode = mode_name(s.mode);
        if mode != not {
            return Ok(Some(mode.into()));
        }
    }
    Err("the gamepad service stopped".into())
}

/// The state as `gamepad state` prints it.
pub fn to_json(s: &State) -> Value {
    let mode = mode_name(s.mode);
    let owner = match &s.owner {
        Owner::Free => json!({ "kind": "free" }),
        Owner::Game { pid, app_id, window } => {
            json!({ "kind": "game", "pid": pid, "app_id": app_id, "window": window })
        }
        Owner::Fullscreen { window } => json!({ "kind": "fullscreen", "window": window }),
    };
    let pads: Vec<Value> = s
        .pads
        .iter()
        .map(|p| {
            json!({
                "id": p.id.0,
                "player": p.player,
                "name": p.name,
                "kind": format!("{:?}", p.kind),
                "connection": format!("{:?}", p.connection),
                "battery": format!("{:?}", p.battery),
                "vendor": format!("{:04x}", p.vendor),
                "product": format!("{:04x}", p.product),
                "nodes": p.nodes,
                "steam_virtual": p.steam_virtual,
            })
        })
        .collect();
    json!({
        "status": format!("{:?}", s.status),
        "enabled": s.enabled,
        "mode": mode,
        "owner": owner,
        "pads": pads,
        "text_field": s.text_field,
        "route": { "apps": s.route_apps, "to": s.routed_to },
        "last_check_us": LAST_CHECK_US.load(Ordering::Relaxed),
        "held": super::held()
            .into_iter()
            .map(|(pad, b)| json!({ "pad": pad.0, "button": format!("{b:?}") }))
            .collect::<Vec<_>>(),
    })
}

impl Panel for GamepadTarget {
    type Message = Message;

    fn name(&self) -> &'static str {
        "gamepad"
    }

    fn view<'a>(&'a self, _: &SurfaceKey, _: &'a Ctx) -> Element<'a, Message> {
        iced::widget::text("").into()
    }

    fn update(&mut self, message: Message, _: &Ctx) -> Task<Message> {
        match message {}
    }

    fn event(&mut self, event: &Event, _: &Ctx) -> Task<Message> {
        if let Event::Enabled(on) = event {
            self.0 = on.then(Handle::get);
        }
        Task::none()
    }

    fn targets(&self) -> &'static [&'static str] {
        &["gamepad"]
    }

    fn ipc(&mut self, call: &Checked, _: &Ctx) -> Answer<Message> {
        let handle = self.0.get_or_insert_with(Handle::get);
        match call.function() {
            "state" => Answer::value(to_json(&handle.state())),
            "recheck" => {
                handle.send(super::Command::Recheck);
                Answer::ok(Task::none())
            }
            "waitMode" => Answer::Later(next_mode(handle.changes(), call.str_arg(0).to_owned()).boxed()),
            _ => Answer::Pass,
        }
    }
}

#[cfg(test)]
mod tests {
    use futures::stream;

    use super::*;

    fn states(modes: &[Mode]) -> impl Stream<Item = Arc<State>> + use<> {
        let states: Vec<_> = modes
            .iter()
            .map(|&mode| {
                Arc::new(State {
                    mode,
                    ..Default::default()
                })
            })
            .collect();
        stream::iter(states)
    }

    #[test]
    fn wait_mode_answers_at_the_first_other_mode() {
        let wait = |modes: &[Mode], not: &str| {
            futures::executor::block_on(next_mode(states(modes), not.into())).map(|m| m.unwrap())
        };
        use Mode::{Desktop, Game, Pad};
        // a caller that knows nothing yet hears the mode at once
        assert_eq!(wait(&[Desktop, Pad], "").as_deref(), Ok("desktop"));
        assert_eq!(
            wait(&[Desktop, Desktop, Pad, Game], "desktop").as_deref(),
            Ok("pad")
        );
        assert_eq!(wait(&[Game, Desktop], "game").as_deref(), Ok("desktop"));
        assert!(wait(&[Pad, Pad], "pad").is_err(), "no answer without a change");
    }

    #[test]
    fn wait_mode_holds_its_answer() {
        let ctx = Ctx::new(Default::default());
        let mut target = GamepadTarget::default();
        let call = crate::ipc::Call::new("gamepad", "waitMode", &["desktop"]);
        let Answer::Later(answer) = target.ipc(&call.check().unwrap(), &ctx) else {
            panic!("answered at once");
        };
        assert!(answer.now_or_never().is_none(), "the mode is still desktop");
    }
}
