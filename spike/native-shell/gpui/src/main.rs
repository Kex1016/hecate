//! N1 spike, gpui side: a bar on every output with a popup menu, a launcher with a text field
//! (IME through text-input-v3), and a session lock on every output.
//!
//!   spike-gpui shell [--launcher] [--popup]    bar on all outputs; optionally open the
//!                                              launcher and/or the bar's menu once bars exist
//!   spike-gpui lock                            lock every output; typing "unlock" + Enter unlocks
//!
//! Prints `SPIKE <event> <value>` lines on stdout for the harness. The lock needs the patch in
//! `patches/session-lock.patch` (gpui has layer shell and xdg popups upstream, not the lock).

#[path = "../../shared/apps.rs"]
mod apps;
mod input;

use std::borrow::Cow;
use std::collections::HashMap;
use std::time::Duration;

use gpui::layer_shell::{Anchor, KeyboardInteractivity, Layer, LayerShellOptions};
use gpui::popup::{PopupAnchor, PopupConstraintAdjustment, PopupGravity, PopupOptions};
use gpui::{
    AnyWindowHandle, App, Bounds, Context, DisplayEvent, DisplayId, Entity, FocusHandle, Focusable,
    KeyBinding, Rgba, Subscription, Window, WindowBackgroundAppearance, WindowBounds, WindowHandle,
    WindowKind, WindowOptions, actions, div, point, prelude::*, px, rgb, size,
};
use gpui_platform::application;

use input::TextInput;

const BASE: u32 = 0x191724;
const OVERLAY: u32 = 0x26233a;
const MUTED: u32 = 0x6e6a86;
const TEXT: u32 = 0xe0def4;
const GOLD: u32 = 0xf6c177;
const PINE: u32 = 0x31748f;
const FOAM: u32 = 0x9ccfd8;
const FONT: &str = "IBM VGA 8x16";
const BAR_H: f32 = 32.;

actions!(spike, [CloseLauncher, Submit]);

fn now_us() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_micros()
}

fn say(event: &str, value: impl std::fmt::Display) {
    println!("SPIKE {event} {value}");
}

fn c(hex: u32) -> Rgba {
    rgb(hex)
}

fn clock() -> String {
    chrono::Local::now().format("%H:%M").to_string()
}

/// The haiiro fonts, read at start from `HAIIRO_FONTS_DIR` (hecate's `haiiro-fonts`).
fn load_fonts(cx: &mut App) {
    let dir = std::env::var("HAIIRO_FONTS_DIR").unwrap_or_default();
    let fonts: Vec<Cow<'static, [u8]>> = [
        "truetype/haiiro/IBMVGA8x16-Regular.ttf",
        "opentype/haiiro/Unifont.otf",
    ]
    .iter()
    .filter_map(|f| std::fs::read(format!("{dir}/share/fonts/{f}")).ok())
    .map(Cow::Owned)
    .collect();
    cx.text_system().add_fonts(fonts).expect("loading fonts");
}

fn main() {
    say("launch", now_us());
    let args: Vec<String> = std::env::args().collect();
    let lock = args.get(1).map(String::as_str) == Some("lock");
    let want_launcher = args.iter().any(|a| a == "--launcher");
    let want_popup = args.iter().any(|a| a == "--popup");
    application().run(move |cx: &mut App| {
        load_fonts(cx);
        input::bind_keys(cx);
        cx.bind_keys([
            KeyBinding::new("escape", CloseLauncher, Some("Launcher")),
            KeyBinding::new("enter", Submit, None),
        ]);
        if lock {
            lock::start(cx);
        } else {
            shell(cx, want_launcher, want_popup);
        }
    });
}

// ---------------------------------------------------------------------------------------------
// Shell: bars, popup, launcher

/// What every bar shows; the bars re-render when it changes.
struct Clock {
    text: String,
}

fn shell(cx: &mut App, want_launcher: bool, want_popup: bool) {
    let clock = cx.new(|_| Clock { text: clock() });
    // Tick on the minute, not every second, so an idle bar draws nothing.
    {
        let clock = clock.clone();
        cx.spawn(async move |cx| {
            loop {
                let secs = 60 - (now_us() / 1_000_000 % 60) as u64;
                cx.background_executor().timer(Duration::from_secs(secs)).await;
                let _ = clock.update(cx, |c, cx| {
                    c.text = self::clock();
                    cx.notify();
                });
            }
        })
        .detach();
    }

    let bars: Entity<HashMap<DisplayId, WindowHandle<Bar>>> = cx.new(|_| HashMap::new());
    for display in cx.displays() {
        open_bar(cx, display.id(), &clock, &bars);
    }
    // New outputs get a bar; a removed output's layer surface is closed by the compositor.
    let (clock2, bars2) = (clock.clone(), bars.clone());
    cx.observe_displays(move |event, cx| match event {
        DisplayEvent::Added(id) => open_bar(cx, id, &clock2, &bars2),
        DisplayEvent::Removed(id) => bars2.update(cx, |b, _| {
            b.remove(&id);
        }),
        _ => {}
    })
    .detach();

    if want_launcher {
        open_launcher(cx);
    }
    if want_popup {
        let first = bars.read(cx).values().next().copied();
        if let Some(bar) = first {
            // Give the bar its first configure before a popup is parented to it.
            cx.spawn(async move |cx| {
                cx.background_executor().timer(Duration::from_millis(300)).await;
                let _ = cx.update(|cx| open_menu(cx, bar.into()));
            })
            .detach();
        }
    }
}

fn open_bar(
    cx: &mut App,
    display: DisplayId,
    clock: &Entity<Clock>,
    bars: &Entity<HashMap<DisplayId, WindowHandle<Bar>>>,
) {
    let clock = clock.clone();
    let handle = cx
        .open_window(
            WindowOptions {
                titlebar: None,
                window_bounds: Some(WindowBounds::Windowed(Bounds {
                    origin: point(px(0.), px(0.)),
                    size: size(px(0.), px(BAR_H)),
                })),
                display_id: Some(display),
                app_id: Some("spike-gpui".into()),
                window_background: WindowBackgroundAppearance::Opaque,
                kind: WindowKind::LayerShell(LayerShellOptions {
                    namespace: "spike-bar".into(),
                    layer: Layer::Top,
                    anchor: Anchor::TOP | Anchor::LEFT | Anchor::RIGHT,
                    exclusive_zone: Some(px(BAR_H)),
                    keyboard_interactivity: KeyboardInteractivity::None,
                    ..Default::default()
                }),
                ..Default::default()
            },
            |_, cx| {
                cx.new(|cx| {
                    let sub = cx.observe(&clock, |_, _, cx| cx.notify());
                    Bar { clock, _sub: sub }
                })
            },
        )
        .expect("opening a bar");
    bars.update(cx, |b, _| {
        b.insert(display, handle);
        say("bar-opened", b.len());
    });
}

struct Bar {
    clock: Entity<Clock>,
    _sub: Subscription,
}

impl Render for Bar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let me = window.window_handle();
        let ws = (1..=4).map(|i| {
            let on = i == 1;
            div()
                .px(px(10.))
                .py(px(4.))
                .when(on, |d| d.bg(c(GOLD)))
                .text_color(c(if on { BASE } else { MUTED }))
                .child(i.to_string())
        });
        div()
            .size_full()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(16.))
            .px(px(12.))
            .bg(c(BASE))
            .font_family(FONT)
            .text_size(px(16.))
            .line_height(px(16.))
            .text_color(c(TEXT))
            .child(
                div()
                    .id("menu")
                    .px(px(10.))
                    .py(px(4.))
                    .text_color(c(GOLD))
                    .child("hecate")
                    .on_click(move |_, _, cx| open_menu(cx, me)),
            )
            .child(div().flex().flex_row().gap(px(4.)).children(ws))
            .child(div().flex_1())
            .child(div().text_color(c(FOAM)).child("vol 62%"))
            .child(div().child(self.clock.read(cx).text.clone()))
    }
}

fn open_menu(cx: &mut App, parent: AnyWindowHandle) {
    say("popup", "open");
    cx.open_window(
        WindowOptions {
            titlebar: None,
            window_bounds: Some(WindowBounds::Windowed(Bounds {
                origin: point(px(0.), px(0.)),
                size: size(px(220.), px(152.)),
            })),
            window_background: WindowBackgroundAppearance::Opaque,
            kind: WindowKind::AnchoredPopup(PopupOptions {
                parent,
                anchor_rect: Bounds {
                    origin: point(px(8.), px(0.)),
                    size: size(px(72.), px(BAR_H)),
                },
                anchor: PopupAnchor::BottomLeft,
                gravity: PopupGravity::BottomRight,
                constraint_adjustment: PopupConstraintAdjustment::FLIP_Y | PopupConstraintAdjustment::SLIDE_X,
                offset: point(px(0.), px(0.)),
                grab: true,
            }),
            ..Default::default()
        },
        |_, cx| cx.new(|_| Menu),
    )
    .expect("opening the menu");
}

struct Menu;

impl Render for Menu {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let items = ["Settings", "Screenshot", "Lock", "Log out"];
        div()
            .size_full()
            .p(px(8.))
            .bg(c(OVERLAY))
            .border_2()
            .border_color(c(PINE))
            .font_family(FONT)
            .text_size(px(16.))
            .line_height(px(16.))
            .text_color(c(TEXT))
            .flex()
            .flex_col()
            .gap(px(2.))
            .children(items.iter().enumerate().map(|(i, s)| {
                div()
                    .px(px(10.))
                    .py(px(9.))
                    .when(i == 0, |d| d.bg(c(GOLD)).text_color(c(BASE)))
                    .child(*s)
            }))
    }
}

fn open_launcher(cx: &mut App) {
    cx.open_window(
        WindowOptions {
            titlebar: None,
            window_bounds: Some(WindowBounds::Windowed(Bounds {
                origin: point(px(0.), px(0.)),
                size: size(px(640.), px(420.)),
            })),
            window_background: WindowBackgroundAppearance::Opaque,
            kind: WindowKind::LayerShell(LayerShellOptions {
                namespace: "spike-launcher".into(),
                layer: Layer::Overlay,
                anchor: Anchor::empty(),
                keyboard_interactivity: KeyboardInteractivity::Exclusive,
                ..Default::default()
            }),
            ..Default::default()
        },
        |window, cx| cx.new(|cx| Launcher::new(window, cx)),
    )
    .expect("opening the launcher");
}

struct Launcher {
    input: Entity<TextInput>,
    results: Vec<&'static str>,
    focus: FocusHandle,
    _sub: Subscription,
}

impl Launcher {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| TextInput::new("search apps", cx));
        let sub = cx.subscribe(&input, |this, input, _: &input::Changed, cx| {
            let q = input.read(cx).content.to_string();
            this.results = apps::search(&q);
            say("query", &q);
            cx.notify();
        });
        window.focus(&input.focus_handle(cx), cx);
        Launcher {
            input,
            results: apps::search(""),
            focus: cx.focus_handle(),
            _sub: sub,
        }
    }
}

impl Render for Launcher {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .key_context("Launcher")
            .track_focus(&self.focus)
            .on_action(|_: &CloseLauncher, window, _| window.remove_window())
            .on_action({
                let first = self.results.first().copied().unwrap_or("");
                move |_: &Submit, _, _| say("submit", first)
            })
            .size_full()
            .p(px(16.))
            .bg(c(BASE))
            .border_2()
            .border_color(c(PINE))
            .font_family(FONT)
            .text_size(px(16.))
            .line_height(px(16.))
            .text_color(c(TEXT))
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(self.input.clone())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .children(self.results.iter().take(9).enumerate().map(|(i, name)| {
                        div()
                            .w_full()
                            .px(px(10.))
                            .py(px(6.))
                            .when(i == 0, |d| d.bg(c(FOAM)).text_color(c(BASE)))
                            .child(*name)
                    })),
            )
    }
}

// ---------------------------------------------------------------------------------------------
// Lock

mod lock {
    use super::*;

    pub fn start(cx: &mut App) {
        let windows: Entity<HashMap<DisplayId, WindowHandle<LockView>>> = cx.new(|_| HashMap::new());
        for display in cx.displays() {
            open(cx, display.id(), &windows);
        }
        // An output that appears while locked gets its own lock surface.
        let windows2 = windows.clone();
        cx.observe_displays(move |event, cx| match event {
            DisplayEvent::Added(id) => open(cx, id, &windows2),
            DisplayEvent::Removed(id) => windows2.update(cx, |w, _| {
                w.remove(&id);
            }),
            _ => {}
        })
        .detach();
    }

    fn open(cx: &mut App, display: DisplayId, windows: &Entity<HashMap<DisplayId, WindowHandle<LockView>>>) {
        let handle = cx
            .open_window(
                WindowOptions {
                    titlebar: None,
                    display_id: Some(display),
                    window_background: WindowBackgroundAppearance::Opaque,
                    kind: WindowKind::SessionLock,
                    ..Default::default()
                },
                |window, cx| {
                    // One field per output; the compositor gives the keyboard to one of them.
                    let pass = cx.new(|cx| TextInput::new("password", cx));
                    window.focus(&pass.focus_handle(cx), cx);
                    cx.new(|_| LockView { pass })
                },
            )
            .expect("opening a lock surface");
        windows.update(cx, |w, _| {
            w.insert(display, handle);
            say("lock-surface", w.len());
        });
    }

    pub struct LockView {
        pass: Entity<TextInput>,
    }

    impl Render for LockView {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let pass = self.pass.clone();
            div()
                .on_action(move |_: &Submit, window, cx| {
                    if pass.read(cx).content.as_ref() == "unlock" {
                        say("unlock", now_us());
                        window.unlock_session();
                        cx.quit();
                    }
                })
                .size_full()
                .bg(c(BASE))
                .font_family(FONT)
                .text_size(px(16.))
                .line_height(px(16.))
                .text_color(c(TEXT))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(16.))
                .child(
                    div()
                        .text_size(px(64.))
                        .line_height(px(64.))
                        .text_color(c(GOLD))
                        .child(clock()),
                )
                .child(div().text_color(c(MUTED)).child("locked"))
                .child(div().w(px(320.)).child(self.pass.clone()))
        }
    }
}
