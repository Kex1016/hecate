//! Whose session the menu ends: your picture and name, as set in Settings › you.

use haiiro_iced::iced;
use haiiro_iced::text::{Seg, rich_role, seg};
use haiiro_iced::tokens::Role;
use haiiro_iced::{Dith, Ink, deco, dith, draw};
use iced::widget::image::{self, Handle};
use iced::widget::{column, row};
use iced::{Alignment, Element, Length};

use super::Message;
use crate::core::panel::Ctx;
use crate::panels::common;
use crate::panels::settings::user::picture;

/// The picture's side.
const SIDE: u32 = 48;

/// What is read when the menu opens.
#[derive(Debug, Clone, Default)]
pub struct Me {
    picture: Option<Handle>,
    host: String,
}

pub async fn read() -> Me {
    let read = || Me {
        picture: std::env::home_dir().and_then(|home| picture::portrait(&home, SIDE)),
        host: std::fs::read_to_string("/proc/sys/kernel/hostname")
            .map(|h| h.trim().to_owned())
            .unwrap_or_default(),
    };
    let task = crate::services::hub::runtime().spawn_blocking(read);
    task.await.unwrap_or_default()
}

impl Me {
    /// Your picture, with `name@host` over `words` beside it.
    pub fn beside<'a>(
        &self,
        ctx: &Ctx,
        size: Role,
        words: impl Into<Element<'a, Message>>,
    ) -> Element<'a, Message> {
        let who = self.words(ctx);
        row![
            self.face(),
            column![rich_role(size, who), words.into()]
                .spacing(4.)
                .width(Length::Fill)
        ]
        .spacing(14.)
        .align_y(Alignment::Center)
        .into()
    }

    fn words(&self, ctx: &Ctx) -> Vec<Seg> {
        let name = match ctx.config.profile.display_name.as_str() {
            "" => common::user(),
            name => name.to_owned(),
        };
        let mut words = vec![seg(name, Ink::Pine)];
        if !self.host.is_empty() {
            words.extend([seg("@", Ink::Muted), seg(self.host.clone(), Ink::Text)]);
        }
        words
    }

    fn face<'a>(&self) -> Element<'a, Message> {
        let side = SIDE as f32;
        let inner: Element<'a, Message> = match &self.picture {
            Some(picture) => image::Image::new(picture.clone())
                .width(side)
                .height(side)
                .filter_method(image::FilterMethod::Nearest)
                .into(),
            None => dith(Dith::Pine).size(side, side).into(),
        };
        deco(inner)
            .padding(2.)
            .under(|r, b| draw::outline(r, b, 2., Ink::Text))
            .into()
    }
}

#[cfg(test)]
impl Me {
    pub fn of(host: &str) -> Self {
        Self {
            picture: None,
            host: host.into(),
        }
    }

    pub fn who(&self, ctx: &Ctx) -> String {
        self.words(ctx).into_iter().map(|s| s.text.to_string()).collect()
    }
}
