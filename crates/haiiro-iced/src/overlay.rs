//! What floats: Modal over the veil, Toast (the notification card) and its stack, the Claude
//! permission toast, and Tooltip.

use std::hash::Hash;

use iced::keyboard::{Key, key::Named};
use iced::widget::{Column, Row, Space, container, mouse_area, opaque, row, stack, tooltip};
use iced::{Element, Length, Padding};

use crate::button::InkButton;
use crate::by_id;
use crate::deco::deco;
use crate::dither::{Dith, dith, veil};
use crate::draw;
use crate::focus::{inert, on_keys};
use crate::frame::Frame;
use crate::press::Message;
use crate::text::{Seg, body, rich, seg, text};
use crate::tokens::{Ink, MODAL_WIDTH, MODAL_WIDTH_WIDE, Role, TOAST_GAP, TOAST_WIDTH};

/// `base` with `dialog` over the veil: the page behind takes no input or focus, Esc and a click
/// on the veil send `on_dismiss`. The dialog sits 44px from the top, centred. Build the dialog
/// with [`modal_frame`] (or any [`Frame`] 520 or 896px wide).
///
/// Focus is not moved for you: focus the first field (or the safe button) with a task when the
/// modal opens, and the opener when it closes.
pub fn modal<'a, M: Message + 'a>(
    base: impl Into<Element<'a, M>>,
    dialog: impl Into<Element<'a, M>>,
    on_dismiss: M,
) -> Element<'a, M> {
    let dismiss = on_dismiss.clone();
    let layer = container(opaque(dialog))
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(iced::alignment::Horizontal::Center)
        .padding(Padding {
            top: 44.,
            bottom: 32.,
            left: 16.,
            right: 16.,
        });
    stack![
        inert(base, true),
        mouse_area(veil(false).width(Length::Fill).height(Length::Fill)).on_press(dismiss),
        on_keys(layer, move |key, _| match key {
            Key::Named(Named::Escape) => Some(on_dismiss.clone()),
            _ => None,
        }),
    ]
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

/// A modal's window: labelled like a prompt (`confirm: ~/store/delete`), 520px, or 896px when
/// `wide` (two-column editors). Love for a destructive confirm, gold when the user is needed.
pub fn modal_frame<'a, M: 'a>(label: impl Into<String>, wide: bool) -> Frame<'a, M> {
    Frame::new()
        .label(label)
        .width(if wide { MODAL_WIDTH_WIDE } else { MODAL_WIDTH })
}

/// How much a toast matters; the frame colour says it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Urgency {
    /// Pine: ordinary.
    #[default]
    Normal,
    /// Love: critical, stays until dismissed.
    Critical,
    /// Gold: you are needed (a permission, an event in 10 minutes). Breaks through do-not-disturb.
    Needed,
    /// Foam: something finished.
    Done,
}

impl Urgency {
    fn tone(self) -> Ink {
        match self {
            Urgency::Normal => Ink::Pine,
            Urgency::Critical => Ink::Love,
            Urgency::Needed => Ink::Gold,
            Urgency::Done => Ink::Foam,
        }
    }

    /// The ink of the app's name in the label.
    fn app_ink(self) -> Ink {
        match self {
            Urgency::Normal | Urgency::Done => Ink::Foam,
            Urgency::Critical => Ink::Love,
            Urgency::Needed => Ink::Gold,
        }
    }
}

/// The notification card: a 420px window labelled `notify: <app>`, the app's art as a dithered
/// square on the left, a title, the body, and actions. Nothing slides: wrap it in
/// [`crate::pixelate::Pixelate`] to bring it in.
///
/// ```ignore
/// Toast::new("discord").art(avatar).title("Kuro").body("are we still on for tonight?")
/// ```
pub struct Toast<'a, M> {
    app: String,
    urgency: Urgency,
    art: Option<Element<'a, M>>,
    title: Option<Vec<Seg>>,
    body: Vec<Element<'a, M>>,
    actions: Vec<Element<'a, M>>,
    width: Length,
}

impl<'a, M: Message + 'a> Toast<'a, M> {
    /// A toast from `app`.
    pub fn new(app: impl Into<String>) -> Self {
        Self {
            app: app.into(),
            urgency: Urgency::Normal,
            art: None,
            title: None,
            body: Vec::new(),
            actions: Vec::new(),
            width: Length::Fixed(TOAST_WIDTH),
        }
    }

    /// How much it matters (the frame colour).
    pub fn urgency(mut self, urgency: Urgency) -> Self {
        self.urgency = urgency;
        self
    }

    /// The app's art (48px), or [`Toast::placeholder_art`].
    pub fn art(mut self, art: impl Into<Element<'a, M>>) -> Self {
        self.art = Some(art.into());
        self
    }

    /// A dithered pine square for an app with no art.
    pub fn placeholder_art(self) -> Self {
        self.art(dith(Dith::Pine).size(48., 48.))
    }

    /// The first line: a sender in pine, a headline in the urgency's ink.
    pub fn title(mut self, title: impl Into<String>) -> Self {
        let ink = match self.urgency {
            Urgency::Normal => Ink::Pine,
            u => u.app_ink(),
        };
        self.title = Some(vec![seg(title, ink)]);
        self
    }

    /// A first line in segments.
    pub fn title_segs(mut self, segs: impl IntoIterator<Item = impl Into<Seg>>) -> Self {
        self.title = Some(segs.into_iter().map(Into::into).collect());
        self
    }

    /// A paragraph of the body.
    pub fn body(mut self, words: impl Into<String>) -> Self {
        self.body.push(body(words).wrap().width(Length::Fill).into());
        self
    }

    /// Anything else under the title (segments, a quiet 14px line).
    pub fn push(mut self, e: impl Into<Element<'a, M>>) -> Self {
        self.body.push(e.into());
        self
    }

    /// An action button (an InkButton; the dismissing one muted).
    pub fn action(mut self, b: impl Into<Element<'a, M>>) -> Self {
        self.actions.push(b.into());
        self
    }

    /// The width (420px by default).
    pub fn width(mut self, width: impl Into<Length>) -> Self {
        self.width = width.into();
        self
    }
}

impl<'a, M: Message + 'a> From<Toast<'a, M>> for Element<'a, M> {
    fn from(t: Toast<'a, M>) -> Self {
        let mut lines: Vec<Element<'a, M>> = Vec::new();
        if let Some(title) = t.title {
            lines.push(rich(title));
        }
        lines.extend(t.body);
        if !t.actions.is_empty() {
            lines.push(Row::with_children(t.actions).spacing(8).into());
        }
        let text_col = Column::with_children(lines).spacing(6).width(Length::Fill);
        let content: Element<'a, M> = match t.art {
            Some(art) => row![art, text_col].spacing(12).into(),
            None => text_col.into(),
        };
        Frame::new()
            .label_segs([seg("notify: ", Ink::Text), seg(t.app, t.urgency.app_ink())])
            .tone(t.urgency.tone())
            .width(t.width)
            .push(content)
            .into()
    }
}

/// Toasts stacked top down with 22px between them, so the labels clear.
///
/// Each with its id: a button on a toast stays that toast's when another comes or goes.
pub fn toast_stack<'a, M: 'a>(
    toasts: impl IntoIterator<Item = (impl Hash, Element<'a, M>)>,
) -> Element<'a, M> {
    by_id(toasts)
        .spacing(TOAST_GAP)
        .padding(Padding {
            top: 4.,
            ..Padding::ZERO
        })
        .into()
}

/// A Claude session asking to run something: a gold toast with allow, deny and look. It stays
/// until answered.
pub fn permission_toast<'a, M: Message + 'a>(
    path: impl Into<String>,
    command: impl Into<String>,
    allow: M,
    deny: M,
    look: M,
) -> Element<'a, M> {
    Toast::new("claude")
        .urgency(Urgency::Needed)
        .title_segs([
            seg(path, Ink::Foam),
            seg(" wants to run ", Ink::Text),
            seg(command, Ink::Gold),
        ])
        .action(InkButton::new("allow").gold().on_press(allow))
        .action(InkButton::new("deny").love().on_press(deny))
        .action(InkButton::new("look").muted().on_press(look))
        .into()
}

/// The quiet foam toast a Claude session sends when it finishes.
pub fn done_toast<'a, M: Message + 'a>(
    path: impl Into<String>,
    summary: impl Into<String>,
) -> Element<'a, M> {
    Toast::new("claude")
        .urgency(Urgency::Done)
        .title_segs([seg(path, Ink::Foam), seg(" is done.", Ink::Text)])
        .push(text(Role::Code, summary).ink(Ink::Muted))
        .into()
}

/// The tooltip card: overlay, 1px ink-muted, 8px by 12px, at most 46ch (64ch when `wide`),
/// 16px text. Lines are segments: emphasis gold, examples iris, keys on a subtle line.
pub fn tip<'a, M: 'a>(lines: Vec<Vec<Seg>>, wide: bool) -> Element<'a, M> {
    let max = if wide { 64. } else { 46. } * crate::tokens::CH + 24.;
    let col = Column::with_children(lines.into_iter().map(|l| rich(l))).spacing(8);
    deco(col)
        .padding([8., 12.])
        .max_width(max)
        .fg(Ink::Text)
        .under(|r, b| {
            draw::rect(r, b, Ink::Overlay);
            draw::outline(r, b, 1., Ink::InkMuted);
        })
        .into()
}

/// `content` with a [`tip`] 8px below it (above when there is no room), on hover after a short
/// rest. No arrow, no fade.
pub fn with_tip<'a, M: 'a>(
    content: impl Into<Element<'a, M>>,
    card: impl Into<Element<'a, M>>,
) -> Element<'a, M> {
    tooltip(content, card, tooltip::Position::Bottom)
        .gap(8)
        .snap_within_viewport(true)
        .delay(std::time::Duration::from_millis(400))
        .into()
}

/// A gap the height of the frame label above a window, so a label is not cut by what is above.
pub fn label_room<'a, M: 'a>() -> Element<'a, M> {
    Space::new().height(4).into()
}
