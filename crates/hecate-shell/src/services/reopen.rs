//! Opens the apps of the last session again, right after a login. Off by default
//! (`startupApps.reopen`, Settings › startup apps).
//!
//! hecate knows which windows were open and puts them back where they were; it hands the list out
//! once per session (`last_session`), so a shell that restarts opens nothing twice. Left out are
//! apps that start at login anyway, those that have a window already, and games.

use std::collections::BTreeSet;
use std::time::Duration;

use haiiro_iced::iced;
use hecate_ipc::{LastWindow, Payload, Request};
use iced::{Element, Task};

use crate::core::panel::{Ctx, Event, Panel};
use crate::core::surfaces::SurfaceKey;
use crate::ipc::compositor;
use crate::panels::launcher::apps::{self, App};
use crate::panels::settings::defaults::entries::Env;
use crate::panels::settings::startup;
use crate::panels::windows::model::{Apps, stem};

/// Between two apps, so that they don't all start at the same moment.
const GAP: Duration = Duration::from_millis(250);

#[derive(Debug, Clone)]
pub enum Message {}

/// No target, only the work at start.
#[derive(Default)]
pub struct Target {
    done: bool,
}

impl Panel for Target {
    type Message = Message;

    fn name(&self) -> &'static str {
        "reopen"
    }

    fn view<'a>(&'a self, _: &SurfaceKey, _: &'a Ctx) -> Element<'a, Message> {
        iced::widget::text("").into()
    }

    fn update(&mut self, message: Message, _: &Ctx) -> Task<Message> {
        match message {}
    }

    fn event(&mut self, event: &Event, ctx: &Ctx) -> Task<Message> {
        if self.wants(event, ctx) {
            let terminal = ctx.config.apps.terminal.clone();
            crate::services::hub::runtime().spawn(reopen(terminal));
        }
        Task::none()
    }
}

impl Target {
    /// Whether the apps are to be opened now. The shell starts on the defaults: the first
    /// `Config` is the user's settings. Turned on after that, it counts from the next login.
    fn wants(&mut self, event: &Event, ctx: &Ctx) -> bool {
        matches!(event, Event::Config)
            && !std::mem::replace(&mut self.done, true)
            && ctx.config.startup_apps.reopen
    }
}

async fn reopen(terminal: String) {
    let last = match compositor::request(Request::LastSession).await {
        Ok(Payload::LastSession { last_session }) => last_session,
        Ok(other) => {
            tracing::warn!("reopening apps: hecate said {other:?}");
            return;
        }
        Err(e) => {
            tracing::warn!("reopening apps: {e}");
            return;
        }
    };
    if last.is_empty() {
        return;
    }
    let open = match compositor::request(Request::Windows).await {
        Ok(Payload::Windows(windows)) => windows.into_iter().filter_map(|w| w.app_id).collect(),
        _ => Vec::new(),
    };
    let read = || {
        let all = apps::load_all(&apps::data_dirs());
        (all, startup::at_login(&Env::real()))
    };
    let Ok((all, at_login)) = tokio::task::spawn_blocking(read).await else {
        return;
    };
    for app in choose(&last, &open, all, &at_login) {
        tracing::info!("reopening {}", stem(&app));
        app.start(None, &terminal);
        tokio::time::sleep(GAP).await;
    }
}

/// The apps to open for the windows in `last`, each once: `open` are the app ids that have a
/// window, `at_login` the commands that start by themselves, with their entries' ids.
fn choose(
    last: &[LastWindow],
    open: &[String],
    installed: Vec<App>,
    at_login: &[(String, Vec<String>)],
) -> Vec<App> {
    // an entry of an installed app's own id is that app, whatever else runs the same program
    let known: BTreeSet<String> = installed.iter().map(|a| a.id.clone()).collect();
    let (by_id, by_program): (Vec<_>, Vec<_>) = at_login.iter().partition(|(id, _)| known.contains(id));
    let starts_anyway = |app: &App| {
        by_id.iter().any(|(id, _)| *id == app.id)
            || by_program.iter().any(|(_, argv)| same_program(app, argv))
    };
    let mut apps = Apps::new(installed);
    let named = last
        .iter()
        .flat_map(|w| [w.sandbox_app_id.as_deref(), Some(&w.app_id)]);
    apps.learn(named.flatten().chain(open.iter().map(String::as_str)));
    let mut seen: BTreeSet<String> = open
        .iter()
        .filter_map(|id| apps.of(id))
        .map(|a| a.id.clone())
        .collect();
    let mut out = Vec::new();
    for w in last {
        // Steam's names for its games
        if w.app_id.starts_with("steam_app_") || w.app_id == "gamescope" {
            continue;
        }
        let sandbox = w.sandbox_app_id.as_deref().and_then(|id| apps.of(id));
        let Some(app) = sandbox.or_else(|| apps.of(&w.app_id)) else {
            tracing::info!("reopening apps: no app is known for {}", w.app_id);
            continue;
        };
        if starts_anyway(app) || !seen.insert(app.id.clone()) {
            continue;
        }
        out.push(App::clone(app));
    }
    out
}

/// Whether a command starts this app. A terminal is started for what it runs, so it isn't what
/// the command is about.
fn same_program(app: &App, command: &[String]) -> bool {
    let terminal = app.categories.iter().any(|c| c == "TerminalEmulator");
    !terminal && program(command).is_some_and(|p| Some(p) == program(&app.argv()))
}

/// What a command runs: its program, or the app a runner is given.
fn program(argv: &[String]) -> Option<&str> {
    let mut words = argv.iter().map(String::as_str);
    let first = words.next()?;
    let name = first.rsplit('/').next().unwrap_or(first);
    match name {
        // `flatpak run [options] <app>`
        "flatpak" => words.filter(|w| !w.starts_with('-')).nth(1),
        // `env A=b program`
        "env" => {
            let program = words.find(|w| !w.contains('=') && !w.starts_with('-'))?;
            program.rsplit('/').next()
        }
        // what these run is not known by their name
        "sh" | "bash" | "python3" | "systemd-run" | "gtk-launch" | "dex" => None,
        _ => Some(name),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;

    use super::*;
    use crate::config::Config;

    fn app(id: &str, exec: &str) -> App {
        let text = format!("[Desktop Entry]\nType=Application\nName={id}\nExec={exec}\n");
        apps::parse(
            &format!("{id}.desktop"),
            &text,
            &Default::default(),
            Path::new("/x"),
        )
        .unwrap()
    }

    fn installed() -> Vec<App> {
        let mut kitty = app("kitty", "/run/current-system/sw/bin/kitty");
        kitty.categories = vec!["System".into(), "TerminalEmulator".into()];
        vec![
            app("org.kde.dolphin", "dolphin %u"),
            kitty,
            app("steam", "steam %U"),
            app(
                "com.spotify.Client",
                "/usr/bin/flatpak run --branch=stable --command=spotify com.spotify.Client @@u %U @@",
            ),
            app(
                "org.example.Other",
                "/usr/bin/flatpak run --branch=stable org.example.Other",
            ),
        ]
    }

    fn windows(ids: &[&str]) -> Vec<LastWindow> {
        let window = |id: &&str| LastWindow {
            app_id: (*id).to_owned(),
            sandbox_app_id: None,
        };
        ids.iter().map(window).collect()
    }

    fn ids(apps: Vec<App>) -> Vec<String> {
        apps.iter().map(|a| stem(a).to_owned()).collect()
    }

    fn argv(line: &str) -> Vec<String> {
        line.split(' ').map(str::to_owned).collect()
    }

    #[test]
    fn the_first_config_decides() {
        let ctx = |reopen| {
            let mut config = Config::default();
            config.startup_apps.reopen = reopen;
            Ctx::new(Arc::new(config))
        };
        let mut on = Target::default();
        // still the defaults
        assert!(!on.wants(&Event::Enabled(true), &ctx(false)));
        assert!(on.wants(&Event::Config, &ctx(true)));
        assert!(!on.wants(&Event::Config, &ctx(true)), "once");
        let mut later = Target::default();
        assert!(!later.wants(&Event::Config, &ctx(false)));
        assert!(!later.wants(&Event::Config, &ctx(true)), "from the next login on");
    }

    #[test]
    fn each_app_once_and_no_games() {
        let last = windows(&[
            "kitty",
            "steam_app_620",
            "kitty",
            "dolphin",
            "gone",
            "steam",
            "hecate-shell",
        ]);
        let got = choose(&last, &[], installed(), &[]);
        assert_eq!(ids(got), ["kitty", "org.kde.dolphin", "steam"]);
    }

    #[test]
    fn an_app_with_a_window_isnt_opened() {
        let last = windows(&["kitty", "steam"]);
        let got = choose(&last, &["kitty".into()], installed(), &[]);
        assert_eq!(ids(got), ["steam"]);
    }

    #[test]
    fn a_flatpak_goes_by_its_own_id() {
        let last = [LastWindow {
            app_id: "spotify".into(),
            sandbox_app_id: Some("com.spotify.Client".into()),
        }];
        assert_eq!(ids(choose(&last, &[], installed(), &[])), ["com.spotify.Client"]);
    }

    /// What Settings › startup apps starts must not come up twice.
    #[test]
    fn what_starts_at_login_is_left_to_that() {
        let last = windows(&[
            "kitty",
            "steam",
            "com.spotify.Client",
            "org.example.Other",
            "dolphin",
        ]);
        let at_login = [
            // the page's link has the app's own id
            ("kitty.desktop".to_owned(), argv("something else")),
            // an entry the app wrote itself
            (
                "Steam-autostart.desktop".to_owned(),
                argv("env A=b /x/bin/steam -silent"),
            ),
            (
                "spotify-login.desktop".to_owned(),
                argv("flatpak run --command=spotify com.spotify.Client --minimized"),
            ),
            ("script.desktop".to_owned(), argv("sh -c dolphin")),
        ];
        let got = choose(&last, &[], installed(), &at_login);
        assert_eq!(ids(got), ["org.example.Other", "org.kde.dolphin"]);
    }

    /// The same program under two entries: each is its own app. A terminal that starts for
    /// something else is not the terminal that was open.
    #[test]
    fn another_apps_entry_does_not_count() {
        let mut all = installed();
        all.push(app("mail", "webapp --app=mail"));
        all.push(app("chat", "webapp --app=chat"));
        let last = windows(&["mail", "chat", "kitty"]);
        let at_login = [
            ("chat.desktop".to_owned(), argv("webapp --app=chat")),
            ("monitor.desktop".to_owned(), argv("kitty -e btop")),
        ];
        assert_eq!(ids(choose(&last, &[], all, &at_login)), ["mail", "kitty"]);
    }
}
