//! Pages that live in their own module: the module is the only file the page's work touches.
//!
//! Each names its [`model::Page`] (`PAGE`, listed in [`model::PAGES`]), a state that is a
//! [`Slot`], and its section of the shell's config. A page is left out of the rail, the search
//! and `settings page` while `PAGE.hidden` is set.
//!
//! A page is built one of three ways:
//! - fixed rows: `Body::Columns` in its `PAGE`, as the pages in [`model`] are;
//! - rows made from its own state: `Body::Slot`, [`Slot::columns`] with [`Op::Slot`] as each
//!   row's op, and [`Slot::used`] for what was done to one;
//! - its own drawing: `Body::Slot` and [`Slot::view`], with [`Slot::key`] for the keys.
//!
//! [`Op::Slot`]: super::items::Op::Slot
//! [`model`]: super::model

use std::fmt::Debug;

use haiiro_iced::iced;
use iced::keyboard::{self, Key};
use iced::{Element, Subscription, Task};

use super::Settings;
use super::items::Column;
use crate::core::panel::Ctx;

/// What was done to one of a slot's rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Use {
    /// A toggle or chip, now on or off.
    Toggle(bool),
    /// A segment was picked.
    Pick(usize),
    /// ← → or an arrow of a spin: -1 or 1, and which spin of a pair (0 or 1).
    Step(i32, u8),
    /// A button of a row of buttons; 0 for one of an [`Entry::Actions`] row, whose own
    /// `Op::Slot` key says which.
    ///
    /// [`Entry::Actions`]: super::items::Entry::Actions
    Press(usize),
    /// A text field was committed.
    Text(String),
}

/// What a page that draws itself does with a key.
pub enum Keyed<M> {
    Done(Task<M>),
    /// Back to the rail.
    Back,
    /// The key is the settings window's usual business (Tab, `/`).
    Pass,
}

/// A page's state and behaviour. Every method has a default, so a page only writes what it
/// uses. The [`Settings`] given to them has this slot's own state taken out for the call.
pub trait Slot: Default {
    type Msg: Clone + Debug + Send + 'static;

    /// What the search finds: (section, row, description).
    const ENTRIES: &'static [(&'static str, &'static str, &'static str)] = &[];

    /// The rail's quiet text after the page.
    fn meta(&self, _settings: &Settings) -> Option<String> {
        None
    }

    /// The rows, when the page's body is `Body::Slot` and it doesn't draw itself.
    fn columns(&self, _settings: &Settings) -> Vec<Column> {
        Vec::new()
    }

    /// One of its rows (`Op::Slot(key)`) was used.
    fn used(&mut self, _settings: &mut Settings, _key: &str, _what: Use, _ctx: &Ctx) -> Task<Self::Msg> {
        Task::none()
    }

    fn update(&mut self, _settings: &mut Settings, _msg: Self::Msg, _ctx: &Ctx) -> Task<Self::Msg> {
        Task::none()
    }

    /// Whether a message of [`Slot::view`] is the mouse on the page, which gives it the keys.
    fn from_pointer(_msg: &Self::Msg) -> bool {
        false
    }

    /// Whether the page draws itself and takes the keys (→ or Enter goes into it).
    fn draws(&self) -> bool {
        false
    }

    /// The body, when [`Slot::draws`].
    fn view<'a>(&'a self, _settings: &'a Settings, _ctx: &'a Ctx) -> Element<'a, Self::Msg> {
        iced::widget::Space::new().into()
    }

    /// A key while the page has them, when [`Slot::draws`].
    fn key(
        &mut self,
        _settings: &mut Settings,
        _key: &Key,
        _mods: keyboard::Modifiers,
        _captured: bool,
        _ctx: &Ctx,
    ) -> Keyed<Self::Msg> {
        Keyed::Pass
    }

    /// Whether a held `key` is one press only while the page has the keys. The window drops
    /// its repeats before [`Slot::key`] sees them, so a held key can't answer a question the
    /// first press asked.
    fn once(&self, _key: &Key) -> bool {
        false
    }

    /// The page came up: read what it shows.
    fn shown(&mut self, _settings: &mut Settings, _ctx: &Ctx) -> Task<Self::Msg> {
        Task::none()
    }

    /// The page left the screen (settings closed, home, another page, search): drop what
    /// should not outlive it, such as a half-typed password or an open meter. It is not called
    /// when the screen locks over open settings, so don't rely on it for that.
    fn hidden(&mut self, _settings: &mut Settings, _ctx: &Ctx) {}

    /// The page's key hints in the window's foot, when [`Slot::draws`].
    fn hints(&self) -> &'static [(&'static str, &'static str)] {
        &[]
    }

    /// Listened to only while the page is on screen.
    fn subscription(&self, _ctx: &Ctx) -> Subscription<Self::Msg> {
        Subscription::none()
    }
}

/// Every slot: its id, its messages, its state, and the calls into the one a page names.
macro_rules! slots {
    ($( $(#[$meta:meta])* $id:ident : $field:ident => $state:path ),* $(,)?) => {
        /// Which slot a `Body::Slot` page is.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum SlotId {
            $( $(#[$meta])* $id, )*
        }

        #[derive(Debug, Clone)]
        pub enum SlotMsg {
            $( $(#[$meta])* $id(<$state as Slot>::Msg), )*
        }

        impl SlotMsg {
            pub fn from_pointer(&self) -> bool {
                match self {
                    $( $(#[$meta])* SlotMsg::$id(m) => <$state as Slot>::from_pointer(m), )*
                }
            }
        }

        #[derive(Default)]
        pub struct Slots {
            $( $(#[$meta])* pub $field: $state, )*
        }

        impl SlotId {
            pub const ALL: &'static [SlotId] = &[ $( $(#[$meta])* SlotId::$id, )* ];

            pub fn entries(self) -> &'static [(&'static str, &'static str, &'static str)] {
                match self {
                    $( $(#[$meta])* SlotId::$id => <$state as Slot>::ENTRIES, )*
                }
            }
        }

        impl Slots {
            pub fn meta(&self, id: SlotId, settings: &Settings) -> Option<String> {
                match id {
                    $( $(#[$meta])* SlotId::$id => Slot::meta(&self.$field, settings), )*
                }
            }

            pub fn columns(&self, id: SlotId, settings: &Settings) -> Vec<Column> {
                match id {
                    $( $(#[$meta])* SlotId::$id => Slot::columns(&self.$field, settings), )*
                }
            }

            pub fn draws(&self, id: SlotId) -> bool {
                match id {
                    $( $(#[$meta])* SlotId::$id => Slot::draws(&self.$field), )*
                }
            }

            pub fn view<'a>(
                &'a self,
                id: SlotId,
                settings: &'a Settings,
                ctx: &'a Ctx,
            ) -> Element<'a, SlotMsg> {
                match id {
                    $( $(#[$meta])* SlotId::$id => {
                        Slot::view(&self.$field, settings, ctx).map(SlotMsg::$id)
                    } )*
                }
            }

            pub fn once(&self, id: SlotId, key: &Key) -> bool {
                match id {
                    $( $(#[$meta])* SlotId::$id => Slot::once(&self.$field, key), )*
                }
            }

            pub fn hints(&self, id: SlotId) -> &'static [(&'static str, &'static str)] {
                match id {
                    $( $(#[$meta])* SlotId::$id => Slot::hints(&self.$field), )*
                }
            }

            pub fn subscription(&self, id: SlotId, ctx: &Ctx) -> Subscription<SlotMsg> {
                match id {
                    $( $(#[$meta])* SlotId::$id => {
                        Slot::subscription(&self.$field, ctx).map(SlotMsg::$id)
                    } )*
                }
            }
        }

        impl Settings {
            /// Runs `f` on one slot with the rest of the settings free for it to use: its state
            /// is taken out for the call.
            fn with_slot<S: Slot, R>(
                &mut self,
                slot: fn(&mut Slots) -> &mut S,
                f: impl FnOnce(&mut S, &mut Settings) -> R,
            ) -> R {
                let mut state = std::mem::take(slot(&mut self.slots));
                let out = f(&mut state, self);
                *slot(&mut self.slots) = state;
                out
            }

            pub(super) fn slot_used(
                &mut self,
                id: SlotId,
                key: &str,
                what: Use,
                ctx: &Ctx,
            ) -> Task<SlotMsg> {
                match id {
                    $( $(#[$meta])* SlotId::$id => self
                        .with_slot(|s| &mut s.$field, |p, me| p.used(me, key, what, ctx))
                        .map(SlotMsg::$id), )*
                }
            }

            pub(super) fn slot_update(&mut self, msg: SlotMsg, ctx: &Ctx) -> Task<SlotMsg> {
                match msg {
                    $( $(#[$meta])* SlotMsg::$id(m) => self
                        .with_slot(|s| &mut s.$field, |p, me| p.update(me, m, ctx))
                        .map(SlotMsg::$id), )*
                }
            }

            pub(super) fn slot_shown(&mut self, id: SlotId, ctx: &Ctx) -> Task<SlotMsg> {
                match id {
                    $( $(#[$meta])* SlotId::$id => self
                        .with_slot(|s| &mut s.$field, |p, me| p.shown(me, ctx))
                        .map(SlotMsg::$id), )*
                }
            }

            pub(super) fn slot_hidden(&mut self, id: SlotId, ctx: &Ctx) {
                match id {
                    $( $(#[$meta])* SlotId::$id => self
                        .with_slot(|s| &mut s.$field, |p, me| p.hidden(me, ctx)), )*
                }
            }

            pub(super) fn slot_key(
                &mut self,
                id: SlotId,
                key: &Key,
                mods: keyboard::Modifiers,
                captured: bool,
                ctx: &Ctx,
            ) -> Keyed<SlotMsg> {
                match id {
                    $( $(#[$meta])* SlotId::$id => {
                        let out = self.with_slot(
                            |s| &mut s.$field,
                            |p, me| p.key(me, key, mods, captured, ctx),
                        );
                        match out {
                            Keyed::Done(t) => Keyed::Done(t.map(SlotMsg::$id)),
                            Keyed::Back => Keyed::Back,
                            Keyed::Pass => Keyed::Pass,
                        }
                    } )*
                }
            }
        }
    };
}

slots! {
    Keyboard: keyboard => super::keyboard_page::State,
    Pointer: pointer => super::pointer::State,
    Tablet: tablet => super::pointer::Tablet,
    Keybinds: keybinds => super::keybinds::State,
    Sound: sound => super::sound::State,
    Defaults: defaults => super::defaults::State,
    Startup: startup => super::startup::State,
    Notifications: notifications => super::notifications::State,
    Power: power => super::power::State,
    User: user => super::user::State,
    Region: region => super::region::State,
    Privacy: privacy => super::privacy::State,
    Accessibility: accessibility => super::accessibility::State,
    Terminal: terminal => super::terminal::State,
    #[cfg(test)]
    Probe: probe => super::tests::Probe,
}
