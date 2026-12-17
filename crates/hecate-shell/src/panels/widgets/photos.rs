//! `ApplePhotosWidget.qml`, "cat wallpapers.toml": where wallpapers come from, the folder or an
//! iCloud Photos album ([`crate::services::apple::photos`]). The wallpaper picker shows it above
//! the pictures, as the QML one did; it is also a desktop widget (`applePhotos`). Wallpaper
//! mode only: with the blobs it says so and offers nothing.

use std::sync::Arc;

use haiiro_iced::iced;
use haiiro_iced::{Ink, InkButton, Role, Toggle, segmented};
use iced::widget::{Row, mouse_area};
use iced::{Alignment, Element, Length, Subscription, Task};

use crate::core::panel::Ctx;
use crate::panels::common;
use crate::services::Handle;
use crate::services::apple::{Photos, photos};

#[derive(Debug, Clone)]
pub enum Msg {
    Svc(Arc<photos::State>),
    Source(usize),
    ToggleAlbums,
    Album(String),
    SignIn,
}

#[derive(Default)]
pub struct State {
    pub svc: Option<Arc<photos::State>>,
    choosing: bool,
}

/// "rotate hourly", "never rotates", ...
pub fn rotate_text(minutes: i64) -> String {
    match minutes {
        m if m <= 0 => "never rotates".into(),
        60 => "rotate hourly".into(),
        1440 => "rotate daily".into(),
        m if m % 60 == 0 => format!("rotate every {}h", m / 60),
        m => format!("rotate every {m} min"),
    }
}

fn send(c: photos::Command) {
    if Handle::<Photos>::is_running() {
        Handle::<Photos>::get().send(c);
    }
}

impl State {
    /// The picker opened: nothing to fetch yet (the album list comes on a click).
    pub fn opened(&mut self, _: &Ctx) -> Task<Msg> {
        self.choosing = false;
        Task::none()
    }

    pub fn subscription(&self, ctx: &Ctx) -> Subscription<Msg> {
        crate::services::watch::<Photos>(ctx).map(Msg::Svc)
    }

    pub fn update(&mut self, msg: Msg, _: &Ctx) -> Task<Msg> {
        match msg {
            Msg::Svc(s) => self.svc = Some(s),
            Msg::Source(i) => {
                common::set_config(
                    "background.source",
                    if i == 1 { "icloudAlbum" } else { "folder" }.into(),
                );
            }
            Msg::ToggleAlbums => {
                self.choosing = !self.choosing;
                if self.choosing && self.svc.as_ref().is_none_or(|s| s.albums.is_empty()) {
                    send(photos::Command::ListAlbums);
                }
            }
            Msg::Album(a) => {
                common::set_config("background.album", a.into());
                self.choosing = false;
            }
            Msg::SignIn => send(photos::Command::SignIn),
        }
        Task::none()
    }

    /// `icloudPhotos next|sync|status`: the status's JSON, or work to do; `None` for a function
    /// that isn't one of them.
    pub fn ipc(&self, function: &str, _: &Ctx) -> Option<Result<String, Task<Msg>>> {
        match function {
            "next" => send(photos::Command::Next),
            "sync" => send(photos::Command::Sync),
            "status" => {
                let s = self.svc.clone().unwrap_or_default();
                return Some(Ok(status(&s).to_string()));
            }
            _ => return None,
        }
        Some(Err(Task::none()))
    }

    /// The picker's window, or nothing outside wallpaper mode (`Loader { active: Wallpapers.enabled }`).
    pub fn view<'a>(&'a self, ctx: &'a Ctx) -> Option<Element<'a, Msg>> {
        if ctx.config.background.mode != "wallpaper" {
            return None;
        }
        let mut f = haiiro_iced::frame("cat wallpapers.toml").widget().width(360);
        for k in self.rows(ctx, false) {
            f = f.push(k);
        }
        Some(f.into())
    }

    /// The widget's rows; `free` draws them for the desktop's free form.
    pub fn rows<'a>(&'a self, ctx: &'a Ctx, free: bool) -> Vec<Element<'a, Msg>> {
        let ln = |role: Role, s: String| {
            if free {
                haiiro_iced::free(role, s)
            } else {
                haiiro_iced::text(role, s)
            }
        };
        let s = self.svc.clone().unwrap_or_default();
        let bg = &ctx.config.background;
        let offered = bg.mode == "wallpaper";
        let icloud = bg.source == "icloudAlbum";
        let mut kids: Vec<Element<'a, Msg>> = vec![];
        let gap = haiiro_iced::text::width(Role::Code, 2);
        if offered {
            kids.push(
                Row::new()
                    .spacing(gap)
                    .align_y(Alignment::Center)
                    .push(ln(Role::Code, "source".into()))
                    .push(segmented(
                        ["folder", "icloud album"],
                        usize::from(icloud),
                        Msg::Source,
                    ))
                    .into(),
            );
        }
        if offered && icloud {
            let album = if bg.album.is_empty() {
                "none picked".to_owned()
            } else {
                bg.album.clone()
            };
            let more = if s.count() > 0 {
                format!(" · {} photos", s.count())
            } else if s.syncing {
                " · fetching".into()
            } else {
                String::new()
            };
            kids.push(
                Row::new()
                    .spacing(gap)
                    .align_y(Alignment::Center)
                    .push(ln(Role::Code, "album".into()).ink(Ink::Gold))
                    .push(
                        mouse_area(
                            ln(Role::Code, format!("{album}{more}"))
                                .truncate()
                                .width(Length::Fill),
                        )
                        .on_press(Msg::ToggleAlbums),
                    )
                    .into(),
            );
            if self.choosing {
                if s.albums.is_empty() {
                    kids.push(
                        ln(
                            Role::Caption,
                            if s.listing {
                                "asking icloud…"
                            } else {
                                "no albums yet · sign in first"
                            }
                            .into(),
                        )
                        .ink(Ink::Muted)
                        .into(),
                    );
                } else {
                    let chips = s.albums.iter().map(|a| {
                        let name = a.to_lowercase();
                        let pick = a.clone();
                        Toggle::new(*a == bg.album)
                            .words(name.clone(), name)
                            .on_toggle(move |_| Msg::Album(pick.clone()))
                            .into()
                    });
                    kids.push(Row::with_children(chips).spacing(6).wrap().into());
                }
            }
            let rotate = rotate_text(ctx.config.apple.photos.rotate);
            let (first, rest) = rotate.split_once(' ').unwrap_or((rotate.as_str(), ""));
            kids.push(
                Row::new()
                    .spacing(gap)
                    .push(ln(Role::Code, first.to_owned()).ink(Ink::Gold))
                    .push(ln(
                        Role::Code,
                        format!(
                            "{rest}{}",
                            if bg.dither {
                                " · dithered to haiiro"
                            } else {
                                " · as it is"
                            }
                        ),
                    ))
                    .into(),
            );
            if matches!(s.status.as_str(), "signIn" | "error" | "missing") || s.apple_id.is_empty() {
                let words = if s.status == "missing" {
                    "icloudpd is not installed".to_owned()
                } else if s.apple_id.is_empty() {
                    "add an iCloud calendar account first, or set apple.appleId".into()
                } else if s.message.is_empty() {
                    "sign in to iCloud".into()
                } else {
                    s.message.clone()
                };
                let mut r = Row::new().spacing(8).align_y(Alignment::Center).push(
                    ln(Role::Code, words)
                        .ink(if s.status == "error" { Ink::Love } else { Ink::Rose })
                        .wrap()
                        .width(Length::Fill),
                );
                if s.status != "missing" && !s.apple_id.is_empty() {
                    r = r.push(InkButton::new("sign in").gold().on_press(Msg::SignIn));
                }
                kids.push(r.into());
            }
        }
        kids.push(
            ln(
                Role::Caption,
                if offered {
                    "only when background = wallpaper · fetched with icloudpd".into()
                } else {
                    "background is blobs · turn wallpapers on to pick a source".into()
                },
            )
            .ink(Ink::Muted)
            .wrap()
            .width(Length::Fill)
            .into(),
        );
        kids
    }
}

/// `Photos.qml`'s `status()`.
pub fn status(s: &photos::State) -> serde_json::Value {
    serde_json::json!({
        "status": s.status,
        "message": s.message,
        "album": s.album,
        "count": s.count(),
        "appleId": s.apple_id,
        "active": s.active,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotate_words() {
        assert_eq!(rotate_text(0), "never rotates");
        assert_eq!(rotate_text(60), "rotate hourly");
        assert_eq!(rotate_text(1440), "rotate daily");
        assert_eq!(rotate_text(180), "rotate every 3h");
        assert_eq!(rotate_text(15), "rotate every 15 min");
    }

    #[test]
    fn status_has_the_qml_keys() {
        let v = status(&photos::State::default());
        let mut k: Vec<&String> = v.as_object().unwrap().keys().collect();
        k.sort();
        assert_eq!(k, ["active", "album", "appleId", "count", "message", "status"]);
    }
}
