//! Ley (portal plan part 10c): Settings › network (wi-fi, ethernet, vpn, saved) and, in
//! [`super::bluetooth`], Settings › bluetooth. The full managers behind the quick panel's lists,
//! drawn after D0's LeyWifi, LeyEdit, LeyVpn and LeyBluetooth boards, on W1's services:
//! NetworkManager (`services::network`), tailscaled's LocalAPI (`network::tailscale`), BlueZ
//! (`services::bluetooth`, whose pairing questions are the `pairing` panel's dialogs).
//!
//! These pages are not rows of [`super::model`]: each has its own list and keys (one letter per
//! action, shown in the window's footer), and [`Ley`] keeps what they need. The settings panel
//! hands them its keys while the cursor is in the page, and its pad input in pad mode, where
//! every action is also on Menu's list and text fields type with the kit's on-screen keyboard
//! (`haiiro_iced::pad::keyboard`).
//!
//! Secrets never sit in [`Ley`] longer than a screen needs them: a typed password lives in the
//! field until it is sent, a shared network's password until the share card closes, and both
//! are wiped then.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use haiiro_iced::iced;
use haiiro_iced::pad::{self, Actions, Kind as PadKind, keyboard as osk};
use haiiro_iced::tokens::{CH, Role};
use haiiro_iced::{
    Ink, InkButton, TextInput, Typed, body, caption, deco, draw, scroll, segmented, spin, text,
};
use iced::keyboard::{Key, Modifiers, key::Named};
use iced::widget::{Column, Row, Space, column, container, mouse_area, row, stack};
use iced::{Alignment, Element, Length, Padding, Rectangle, Task};
use zeroize::Zeroize;

use crate::services::audio;
use crate::services::bluetooth::{self, Bluetooth};
use crate::services::hub::{Handle, Status};
use crate::services::network::model::{Connectivity, WifiStatus};
use crate::services::network::profiles::{
    Eap, EapMethod, Ip, IpMethod, Kind as PKind, Mac, Metered, Proxy, WgPeer, WifiSecurity, wifi_qr,
};
use crate::services::network::tailscale::{self, Backend, Tailscale};
use crate::services::network::{self, Network, Profile, Secrets};
use crate::services::updates::text::visible;

/// The one text field a Ley page has at a time.
pub const FIELD_ID: &str = "ley-field";
/// The page's scroll area.
pub const SCROLL_ID: &str = "ley-scroll";
/// What the Wi-Fi list's last row, "a hidden network…", goes by: no SSID holds a zero byte.
const HIDDEN_ROW: &str = "\0hidden";
/// How long "press D again" stays armed.
const ARMED_FOR: std::time::Duration = std::time::Duration::from_secs(5);

/// The Ley pages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LeyPage {
    Wifi,
    Ethernet,
    Vpn,
    Saved,
    Bluetooth,
}

impl LeyPage {
    /// In the rail's order: LB/RB walk it.
    pub const ALL: [LeyPage; 5] = [
        LeyPage::Wifi,
        LeyPage::Ethernet,
        LeyPage::Vpn,
        LeyPage::Saved,
        LeyPage::Bluetooth,
    ];

    /// The settings page id.
    pub fn id(self) -> &'static str {
        match self {
            LeyPage::Wifi => "wi-fi",
            LeyPage::Ethernet => "ethernet",
            LeyPage::Vpn => "vpn",
            LeyPage::Saved => "saved",
            LeyPage::Bluetooth => "bluetooth",
        }
    }

    pub fn from_id(id: &str) -> Option<LeyPage> {
        LeyPage::ALL.into_iter().find(|p| p.id() == id)
    }

    fn path(self) -> &'static str {
        match self {
            LeyPage::Wifi => "network/wi-fi",
            LeyPage::Ethernet => "network/ethernet",
            LeyPage::Vpn => "network/vpn",
            LeyPage::Saved => "network/saved",
            LeyPage::Bluetooth => "bluetooth",
        }
    }
}

/// What the pages are told.
#[derive(Debug, Clone)]
pub enum LeyMsg {
    Net(Arc<network::State>),
    Ts(Arc<tailscale::State>),
    Bt(Arc<bluetooth::State>),
    Audio(Arc<audio::State>),
    /// The mouse on a row: select it, or act on it when it already is.
    Click(usize),
    /// A page action by its key (a button pressed with the mouse): for the page as a whole.
    Act(char),
    /// A button of the card of the network in use: that network's SSID and the action's key.
    OnNetwork(String, char),
    /// The switch of a saved connection's row: its uuid, and on or off.
    SetProfile(String, bool),
    SetWifi(bool),
    SetTailscale(bool),
    SetLanAccess(bool),
    /// The text field's new value.
    Input(Typed),
    /// Enter in the text field.
    Submit,
    /// The editor's controls, with the mouse.
    EdFocus(u8, usize),
    EdStep(u8, usize, i32),
    EdPick(u8, usize, usize),
    /// A profile's stored secrets came back, for a share card or a copy.
    Secrets(String, Want, Result<Secrets, String>),
    /// The pad, while the page has it.
    Pad(pad::Input),
    PadTick(Instant),
    /// Pad Menu's action list: run the action at this index.
    MenuPick(usize),
    /// Back to the rail (the pad's B with nothing open); the settings panel takes it.
    Back,
    Nothing,
}

/// What a secrets request was for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Want {
    Share,
    Copy,
}

/// What a page's key did, for the settings panel.
pub enum Outcome {
    Done(Task<LeyMsg>),
    /// Back to the rail (Esc with nothing open).
    Back,
    /// Not the page's: let the settings panel have it.
    Pass,
}

/// A one-line question under the list: a password, a name, a file.
#[derive(Clone, PartialEq)]
pub struct Ask {
    pub what: AskWhat,
    pub value: String,
    pub caret: usize,
    pub secret: bool,
    /// A secret shown in clear ("shown").
    pub shown: bool,
}

impl std::fmt::Debug for Ask {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Ask")
            .field("what", &self.what)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum AskWhat {
    /// The password of a network; `again` when the service asked (a wrong or missing one).
    Password { ssid: String, again: bool },
    /// A VPN file to import.
    Import,
    /// A Bluetooth device's new name (its path), or the adapter's (empty).
    Rename(String),
}

impl Drop for Ask {
    fn drop(&mut self) {
        self.value.zeroize();
    }
}

/// The QR code of a shared network, and its password until the card closes.
pub struct Share {
    pub uuid: String,
    pub ssid: String,
    pub modules: Vec<bool>,
    pub width: usize,
    password: Option<String>,
    pub error: Option<String>,
}

impl Drop for Share {
    fn drop(&mut self) {
        if let Some(p) = &mut self.password {
            p.zeroize();
        }
        // the code holds the password too
        self.modules.zeroize();
    }
}

/// What has the text field: the question, or one of the editor's rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Typing {
    Ask,
    Editor(F),
}

/// The pages' state.
pub struct Ley {
    pub net: Arc<network::State>,
    pub ts: Arc<tailscale::State>,
    pub bt: Arc<bluetooth::State>,
    pub audio: Arc<audio::State>,
    /// The row under the cursor, per page.
    pub rows: [usize; 5],
    pub ask: Option<Ask>,
    pub editor: Option<Editor>,
    pub share: Option<Share>,
    pub typing: Option<Typing>,
    /// A forget waiting for its second D: the uuid or device path.
    pub confirm: Option<String>,
    /// When it was armed.
    pub confirm_at: Option<Instant>,
    /// The last thing said: words and their ink.
    pub said: Option<(String, Ink)>,
    pub pad: pad::Pad,
    pub keyboard: osk::Keyboard,
    /// Pad Menu's list of the page's actions, and the one lit.
    pub menu: Option<usize>,
    /// The page shown, for leaving it (Bluetooth discovery).
    pub shown: Option<LeyPage>,
    /// The shell is in pad mode: text fields open the on-screen keyboard.
    pub pad_mode: bool,
    /// `apps.terminal`, for `ssh` on a Tailscale machine.
    pub terminal: String,
}

impl Default for Ley {
    fn default() -> Self {
        Ley {
            net: Arc::default(),
            ts: Arc::default(),
            bt: Arc::default(),
            audio: Arc::default(),
            rows: [0; 5],
            ask: None,
            editor: None,
            share: None,
            typing: None,
            confirm: None,
            confirm_at: None,
            said: None,
            pad: pad::Pad::default(),
            keyboard: osk::Keyboard::new(),
            menu: None,
            shown: None,
            pad_mode: false,
            terminal: String::new(),
        }
    }
}

fn net() -> Handle<Network> {
    Handle::<Network>::get()
}

fn ts() -> Handle<Tailscale> {
    Handle::<Tailscale>::get()
}

pub(super) fn bt() -> Handle<Bluetooth> {
    Handle::<Bluetooth>::get()
}

/// `~/x` → `$HOME/x`.
fn expand(path: &str) -> PathBuf {
    match path.trim().strip_prefix("~/") {
        Some(rest) => PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(rest),
        None => PathBuf::from(path.trim()),
    }
}

/// An action of a page: its key, its words and whether it is offered now.
#[derive(Debug, Clone, PartialEq)]
pub struct Action {
    pub key: char,
    pub label: &'static str,
}

const fn act(key: char, label: &'static str) -> Action {
    Action { key, label }
}

/// `2.4 GHz`, `5 GHz ch 44`.
pub fn band(freq: u32) -> (&'static str, u32) {
    match freq {
        2400..=2500 => ("2.4 GHz", (freq.saturating_sub(2407)) / 5),
        5000..=5900 => ("5 GHz", (freq - 5000) / 5),
        5925..=7125 => ("6 GHz", freq.saturating_sub(5950) / 5),
        _ => ("", 0),
    }
}

/// The Tailscale sign-in address, if it is one a browser should be given.
fn login_link(url: &str) -> Option<&str> {
    let host = url.strip_prefix("https://")?;
    (!host.is_empty() && !host.starts_with('/') && !url.chars().any(|c| c.is_whitespace() || c.is_control()))
        .then_some(url)
}

/// A name somebody else chose, as the page draws it.
/// Hidden and direction characters show as a mark, so that no name passes for another or
/// reorders the words around it.
fn clean(name: &str) -> String {
    const LONGEST: usize = 64;
    let mut chars = name.chars().map(|c| if visible(c) { c } else { '·' });
    let mut out: String = chars.by_ref().take(LONGEST).collect();
    if chars.next().is_some() {
        out.push('…');
    }
    out
}

/// The AP's security as the page writes it.
pub fn security_words(sec: &str) -> &'static str {
    match sec {
        "WPA3" => "wpa3",
        "WPA2" => "wpa2",
        "WPA1" => "wpa",
        "802.1X" => "wpa2 enterprise",
        "WEP" => "wep",
        _ => "open",
    }
}

/// The four pixel steps of a signal, lit in foam.
pub fn bars<'a, M: 'a>(strength: u8) -> Element<'a, M> {
    let lit = match strength {
        0 => 0,
        1..=29 => 1,
        30..=54 => 2,
        55..=79 => 3,
        _ => 4,
    };
    deco(Space::new().width(16).height(14))
        .width(16)
        .height(14)
        .under(move |r, b| {
            for i in 0..4u8 {
                let h = 5. + 3. * f32::from(i);
                let bar = Rectangle {
                    x: b.x + f32::from(i) * 4.,
                    y: b.y + b.height - h,
                    width: 3.,
                    height: h,
                };
                draw::rect(r, bar, if i < lit { Ink::Foam } else { Ink::HighlightMed });
            }
        })
        .into()
}

/// A list row: the rose `»` and the overlay band when selected, a click selects it. `id` is what the
/// row stands for: the lists change while a finger is down.
fn line<'a>(selected: bool, index: usize, id: &str, cells: Row<'a, LeyMsg>) -> Element<'a, LeyMsg> {
    let marker = text(Role::Body, if selected { "»" } else { "" })
        .ink(Ink::Rose)
        .width(CH * 2.);
    let r = row![marker, cells.align_y(Alignment::Center).width(Length::Fill)]
        .align_y(Alignment::Center)
        .padding([6., 8.]);
    let band = deco(r).width(Length::Fill).under(move |rd, b| {
        if selected {
            draw::rect(rd, b, Ink::Overlay);
        }
    });
    haiiro_iced::card(id, band).on_press(LeyMsg::Click(index)).into()
}

fn cell<'a>(e: impl Into<Element<'a, LeyMsg>>, w: f32) -> Element<'a, LeyMsg> {
    container(e).width(Length::Fixed(w)).into()
}

fn heading<'a>(words: impl Into<String>, aside: impl Into<String>) -> Element<'a, LeyMsg> {
    row![
        text(Role::Body, words).ink(Ink::Foam),
        caption(aside).ink(Ink::InkMuted)
    ]
    .spacing(CH * 2.)
    .align_y(Alignment::Center)
    .padding(Padding {
        top: 14.,
        right: 0.,
        bottom: 6.,
        left: 0.,
    })
    .into()
}

/// A hairline box with a title in its top edge, as the boards' cards.
fn card<'a>(title: Element<'a, LeyMsg>, aside: String, body_: Element<'a, LeyMsg>) -> Element<'a, LeyMsg> {
    let head = row![
        title,
        Space::new().width(Length::Fill),
        caption(aside).ink(Ink::InkMuted)
    ]
    .align_y(Alignment::Center);
    deco(column![head, body_].spacing(8.))
        .width(Length::Fill)
        .padding([8., 16.])
        .under(|r, b| draw::outline(r, b, 1., Ink::HighlightMed))
        .into()
}

fn kv<'a>(k: &'a str, v: impl Into<String>, ink: Ink) -> Element<'a, LeyMsg> {
    row![text(Role::Body, k).ink(Ink::Subtle), text(Role::Body, v).ink(ink)]
        .spacing(CH)
        .into()
}

fn btn<'a>(words: String, ink: Ink, key: char) -> Element<'a, LeyMsg> {
    InkButton::new(words).ink(ink).on_press(LeyMsg::Act(key)).into()
}

/// on/off as two words, the current one on a pine band.
fn onoff<'a>(on: bool, set: impl Fn(bool) -> LeyMsg + Clone + 'a) -> Element<'a, LeyMsg> {
    switch(["off", "on"], on, set)
}

/// Two words, the current one lit: the word that is clicked is the one that is wanted.
fn switch<'a>(
    words: [&'a str; 2],
    on: bool,
    set: impl Fn(bool) -> LeyMsg + Clone + 'a,
) -> Element<'a, LeyMsg> {
    segmented(words, usize::from(on), move |i| {
        if (i == 1) == on {
            LeyMsg::Nothing
        } else {
            set(i == 1)
        }
    })
}

impl Ley {
    // ── what each page lists ─────────────────────────────────────────────────────────

    fn wifi_profile(&self, ssid: &str) -> Option<&Profile> {
        self.net
            .profiles
            .iter()
            .find(|p| matches!(&p.kind, PKind::Wifi { ssid: s, .. } if s == ssid))
    }

    fn ethernets(&self) -> Vec<&Profile> {
        self.net
            .profiles
            .iter()
            .filter(|p| matches!(p.kind, PKind::Ethernet))
            .collect()
    }

    fn saved(&self) -> Vec<&Profile> {
        let mut v: Vec<&Profile> = self.net.profiles.iter().collect();
        let rank = |p: &Profile| match p.kind {
            PKind::Wifi { .. } => 0,
            PKind::Ethernet => 1,
            PKind::WireGuard { .. } | PKind::Vpn { .. } => 2,
            PKind::Other(_) => 3,
        };
        v.sort_by(|a, b| {
            rank(a)
                .cmp(&rank(b))
                .then_with(|| a.id.to_lowercase().cmp(&b.id.to_lowercase()))
        });
        v
    }

    /// The tailnet's machines: this one first, then the online ones, then by name.
    pub fn peers(&self) -> Vec<&tailscale::Peer> {
        let mut v: Vec<&tailscale::Peer> = self.ts.me.iter().collect();
        let mut rest: Vec<&tailscale::Peer> = self.ts.peers.iter().collect();
        rest.sort_by(|a, b| {
            b.online
                .cmp(&a.online)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        v.extend(rest);
        v
    }

    fn ts_shown(&self) -> bool {
        !matches!(self.ts.status, Status::Unavailable(_))
    }

    /// How many rows the page has.
    pub fn count(&self, page: LeyPage) -> usize {
        match page {
            // the access points and "a hidden network…"
            LeyPage::Wifi => self.net.access_points.len() + 1,
            LeyPage::Ethernet => self.ethernets().len(),
            LeyPage::Vpn => (if self.ts_shown() { self.peers().len() } else { 0 }) + self.net.vpns().count(),
            LeyPage::Saved => self.saved().len(),
            LeyPage::Bluetooth => self.bt_rows().len(),
        }
    }

    pub fn row(&self, page: LeyPage) -> usize {
        let n = self.count(page);
        self.rows[page as usize].min(n.saturating_sub(1))
    }

    /// What each row of a page stands for. The lists are sorted anew by themselves, so the
    /// cursor goes by this and not by the row's number.
    fn row_ids(&self, page: LeyPage) -> Vec<String> {
        match page {
            LeyPage::Wifi => self
                .net
                .access_points
                .iter()
                .map(|a| a.ssid.clone())
                .chain([HIDDEN_ROW.to_owned()])
                .collect(),
            LeyPage::Ethernet => self.ethernets().iter().map(|p| p.uuid.clone()).collect(),
            LeyPage::Vpn => {
                let peers = if self.ts_shown() { self.peers() } else { Vec::new() };
                peers
                    .iter()
                    .map(|p| p.id.clone())
                    .chain(self.net.vpns().map(|p| p.uuid.clone()))
                    .collect()
            }
            LeyPage::Saved => self.saved().iter().map(|p| p.uuid.clone()).collect(),
            LeyPage::Bluetooth => self.bt_rows().iter().map(|(_, d)| d.path.clone()).collect(),
        }
    }

    /// Changes what a page lists and puts the cursor back on what it was on. When that is gone,
    /// the row stays and nothing is left armed.
    fn keep_cursor(&mut self, page: Option<LeyPage>, change: impl FnOnce(&mut Self)) {
        let Some(page) = page else { return change(self) };
        let ids = self.row_ids(page);
        // a list with nothing but "a hidden network…" yet has nothing to keep to
        let on = ids
            .get(self.row(page))
            .filter(|id| *id != HIDDEN_ROW || ids.len() > 1)
            .cloned();
        change(self);
        let Some(on) = on else { return };
        match self.row_ids(page).iter().position(|id| *id == on) {
            Some(row) => self.rows[page as usize] = row,
            None => self.confirm = None,
        }
    }

    fn set_row(&mut self, page: LeyPage, row: usize) {
        self.rows[page as usize] = row;
        self.confirm = None;
    }

    // ── the rail's quiet words ───────────────────────────────────────────────────────

    /// What the rail shows after a Ley page (and after "network").
    pub fn meta(&self, id: &str) -> String {
        let n = &self.net;
        match id {
            "network" | "wi-fi" if !n.network_name.is_empty() => n.network_name.clone(),
            "network" | "wi-fi" if !n.wifi_enabled => "off".into(),
            "network" | "wi-fi" => String::new(),
            "ethernet" => if n.ethernet { "cable" } else { "no cable" }.into(),
            "vpn" if self.ts.connected() => "tailscale".into(),
            "vpn" => match n.vpns().filter(|p| p.active).count() {
                0 => String::new(),
                k => format!("{k} on"),
            },
            "saved" => n.profiles.len().to_string(),
            "bluetooth" => self.bt_meta(),
            _ => String::new(),
        }
    }

    // ── the window around a page ─────────────────────────────────────────────────────

    /// The page window's label.
    pub fn label(&self, page: LeyPage) -> String {
        match &self.editor {
            Some(e) if page != LeyPage::Bluetooth => format!("edit network/{}", e.title()),
            _ => format!("cat {}", page.path()),
        }
    }

    /// The page's actions now, for its footer and pad Menu's list.
    pub fn actions(&self, page: LeyPage) -> Vec<Action> {
        if self.editor.is_some() && page != LeyPage::Bluetooth {
            return vec![
                act('\n', "save and connect"),
                act('S', "save"),
                act('\u{1b}', "cancel"),
            ];
        }
        if self.share.is_some() {
            return vec![act('y', "copy the password"), act('\u{1b}', "close")];
        }
        match page {
            LeyPage::Wifi => {
                let mut v = vec![act('\n', "connect"), act('e', "edit"), act('s', "share")];
                if self.net.wifi_status == WifiStatus::Connected
                    || self.net.wifi_status == WifiStatus::Limited
                {
                    v.push(act('d', "disconnect"));
                }
                v.extend([
                    act('D', "forget"),
                    act('r', "scan again"),
                    act('h', "hidden network"),
                    act('w', "wi-fi on/off"),
                ]);
                v
            }
            LeyPage::Ethernet => vec![
                act('\n', "connect"),
                act('e', "edit"),
                act('n', "new"),
                act('D', "forget"),
            ],
            LeyPage::Vpn => {
                let mut v = vec![
                    act('\n', "up / down"),
                    act('x', "exit node"),
                    act('l', "lan access"),
                    act('y', "copy address"),
                    act('Y', "copy name"),
                    act('s', "ssh"),
                    act('i', "import"),
                    act('a', "new wireguard"),
                    act('e', "edit"),
                    act('D', "forget"),
                ];
                if self.ts.auth_url.is_some() || self.ts.backend == Backend::NeedsLogin {
                    v.push(act('o', "sign in"));
                }
                v
            }
            LeyPage::Saved => vec![act('\n', "connect"), act('e', "edit"), act('D', "forget")],
            LeyPage::Bluetooth => self.bt_actions(),
        }
    }

    /// The footer's key hints: the first few actions.
    pub fn hints(&self, page: LeyPage) -> Vec<(String, &'static str)> {
        let mut v: Vec<(String, &'static str)> = vec![("j k".into(), self.row_word(page))];
        for a in self.actions(page).into_iter().take(6) {
            v.push((key_name(a.key), a.label));
        }
        v
    }

    fn row_word(&self, page: LeyPage) -> &'static str {
        match page {
            _ if self.editor.is_some() && page != LeyPage::Bluetooth => "row",
            LeyPage::Wifi => "network",
            LeyPage::Bluetooth => "device",
            _ => "row",
        }
    }

    // ── keys ─────────────────────────────────────────────────────────────────────────

    /// A key while the cursor is in the page.
    pub fn key(&mut self, page: LeyPage, key: &Key, mods: Modifiers, captured: bool) -> Outcome {
        let esc = matches!(key, Key::Named(Named::Escape));
        if self.typing.is_some() {
            // the field has the keys; Esc leaves it, and Tab moves on in the editor
            if esc {
                return Outcome::Done(self.stop_typing(true));
            }
            if matches!(key, Key::Named(Named::Tab)) && self.editor.is_some() {
                let t = self.stop_typing(false);
                return Outcome::Done(Task::batch([t, self.editor_key(page, key, mods)]));
            }
            return Outcome::Done(Task::none());
        }
        if captured && !esc {
            return Outcome::Done(Task::none());
        }
        if self.menu.is_some() {
            self.menu = None;
            if !esc {
                return Outcome::Pass;
            }
            return Outcome::Done(Task::none());
        }
        if self.editor.is_some() && page != LeyPage::Bluetooth {
            if esc {
                self.close_editor();
                return Outcome::Done(Task::none());
            }
            return Outcome::Done(self.editor_key(page, key, mods));
        }
        if esc {
            if self.share.take().is_some() || self.ask.take().is_some() || self.confirm.take().is_some() {
                return Outcome::Done(Task::none());
            }
            return Outcome::Back;
        }
        let n = self.count(page);
        let row = self.row(page);
        match key.as_ref() {
            Key::Named(Named::ArrowDown) | Key::Character("j") if n > 0 => {
                self.set_row(page, (row + 1).min(n - 1));
                return Outcome::Done(self.keep_visible(page));
            }
            Key::Named(Named::ArrowUp) | Key::Character("k") => {
                self.set_row(page, row.saturating_sub(1));
                return Outcome::Done(self.keep_visible(page));
            }
            Key::Named(Named::ArrowLeft) => return Outcome::Back,
            Key::Named(Named::Home) | Key::Character("g") => {
                self.set_row(page, 0);
                return Outcome::Done(self.keep_visible(page));
            }
            Key::Named(Named::End) | Key::Character("G") => {
                self.set_row(page, n.saturating_sub(1));
                return Outcome::Done(self.keep_visible(page));
            }
            _ => {}
        }
        let c = match key.as_ref() {
            Key::Named(Named::Enter) => '\n',
            Key::Character(s) if !mods.control() && !mods.alt() && !mods.logo() => match s.chars().next() {
                Some(c) if s.chars().count() == 1 => c,
                _ => return Outcome::Pass,
            },
            _ => return Outcome::Pass,
        };
        if c == '/' {
            return Outcome::Pass;
        }
        Outcome::Done(self.run(page, c))
    }

    /// Runs a page action by its key.
    pub fn run(&mut self, page: LeyPage, c: char) -> Task<LeyMsg> {
        if c != 'D' {
            self.confirm = None;
        }
        if self.share.is_some() {
            return match c {
                'y' => self.copy_share(),
                '\u{1b}' => {
                    self.share = None;
                    Task::none()
                }
                _ => Task::none(),
            };
        }
        if self.editor.is_some() && page != LeyPage::Bluetooth {
            return match c {
                '\n' => self.save_editor(true),
                'S' => self.save_editor(false),
                '\u{1b}' => {
                    self.close_editor();
                    Task::none()
                }
                _ => Task::none(),
            };
        }
        match page {
            LeyPage::Wifi => self.wifi_act(c),
            LeyPage::Ethernet => self.ethernet_act(c),
            LeyPage::Vpn => self.vpn_act(c),
            LeyPage::Saved => self.saved_act(c),
            LeyPage::Bluetooth => self.bt_act(c),
        }
    }

    fn say(&mut self, words: impl Into<String>, ink: Ink) {
        // a question whose words are gone is not asked any more
        self.confirm = None;
        self.said = Some((words.into(), ink));
    }

    /// D once arms, D again forgets: once the person can have read what the first one said, as
    /// in every consent dialog ([`crate::core::arm`]).
    pub(super) fn arm(&mut self, what: &str, name: &str) -> bool {
        if self.confirm.as_deref() == Some(what)
            && let Some(age) = self.confirm_at.map(|t| t.elapsed())
            && age < ARMED_FOR
        {
            if age < crate::core::arm::DELAY {
                return false;
            }
            self.confirm = None;
            return true;
        }
        self.say(format!("press D again to forget {}", clean(name)), Ink::Love);
        self.confirm = Some(what.to_owned());
        self.confirm_at = Some(Instant::now());
        false
    }

    fn keep_visible(&self, page: LeyPage) -> Task<LeyMsg> {
        // rows are about 30px; keep the cursor's row a few rows from the edges
        let row = self.row(page) as f32;
        let y = (row * 30. - 120.).max(0.);
        iced::widget::operation::scroll_to(
            iced::widget::Id::new(SCROLL_ID),
            iced::widget::scrollable::AbsoluteOffset { x: 0., y },
        )
    }

    // ── wi-fi ────────────────────────────────────────────────────────────────────────

    fn wifi_act(&mut self, c: char) -> Task<LeyMsg> {
        let row = self.row(LeyPage::Wifi);
        let ap = self.net.access_points.get(row).cloned();
        self.wifi_act_on(ap, c)
    }

    /// A Wi-Fi action on a network: the cursor's (keys, pad) or the card's.
    fn wifi_act_on(&mut self, ap: Option<network::AccessPoint>, c: char) -> Task<LeyMsg> {
        match c {
            '\n' => match ap {
                None => self.open_editor(Editor::new_wifi(String::new(), true)),
                Some(ap) => {
                    if ap.active {
                        return Task::none();
                    }
                    let known = self.wifi_profile(&ap.ssid).is_some();
                    if known || ap.security.is_empty() {
                        net().send(network::Command::Connect {
                            ssid: ap.ssid.clone(),
                            password: None,
                        });
                        self.say(format!("connecting to {}", clean(&ap.ssid)), Ink::Subtle);
                        Task::none()
                    } else if ap.security == "802.1X" {
                        self.open_editor(Editor::new_wifi(ap.ssid.clone(), false).enterprise())
                    } else {
                        self.ask_for(
                            AskWhat::Password {
                                ssid: ap.ssid.clone(),
                                again: false,
                            },
                            true,
                        )
                    }
                }
            },
            'e' => {
                let ssid = ap
                    .as_ref()
                    .map(|a| a.ssid.clone())
                    .unwrap_or_else(|| self.net.network_name.clone());
                if let Some(p) = self.wifi_profile(&ssid).cloned() {
                    self.edit_profile(&p)
                } else if let Some(ap) = ap.filter(|a| a.security == "802.1X") {
                    self.open_editor(Editor::new_wifi(ap.ssid, false).enterprise())
                } else {
                    self.say(
                        "only a saved network can be edited: connect to it first",
                        Ink::Gold,
                    );
                    Task::none()
                }
            }
            's' => {
                let ssid = ap
                    .map(|a| a.ssid)
                    .unwrap_or_else(|| self.net.network_name.clone());
                match self.wifi_profile(&ssid).cloned() {
                    Some(p) => self.share(&p),
                    None => {
                        self.say("only a saved network can be shared", Ink::Gold);
                        Task::none()
                    }
                }
            }
            'd' => {
                net().send(network::Command::Disconnect);
                Task::none()
            }
            'D' => {
                let ssid = ap.map(|a| a.ssid).unwrap_or_default();
                if let Some(p) = self.wifi_profile(&ssid).cloned()
                    && self.arm(&p.uuid, &p.id)
                {
                    net().send(network::Command::Forget(p.uuid.clone()));
                    self.say(format!("forgot {}", clean(&p.id)), Ink::Subtle);
                }
                Task::none()
            }
            'r' => {
                net().send(network::Command::Rescan);
                Task::none()
            }
            'h' => self.open_editor(Editor::new_wifi(String::new(), true)),
            'w' => {
                net().send(network::Command::SetWifiEnabled(!self.net.wifi_enabled));
                Task::none()
            }
            _ => Task::none(),
        }
    }

    fn share(&mut self, p: &Profile) -> Task<LeyMsg> {
        if matches!(
            p.kind,
            PKind::Wifi {
                security: WifiSecurity::Enterprise(_),
                ..
            }
        ) {
            self.say("phones can't join an enterprise network from a code", Ink::Gold);
            return Task::none();
        }
        let PKind::Wifi { ssid, .. } = &p.kind else {
            return Task::none();
        };
        self.share = Some(Share {
            uuid: p.uuid.clone(),
            ssid: ssid.clone(),
            modules: Vec::new(),
            width: 0,
            password: None,
            error: None,
        });
        secrets(p.uuid.clone(), Want::Share)
    }

    fn copy_share(&mut self) -> Task<LeyMsg> {
        let Some(s) = &self.share else {
            return Task::none();
        };
        match &s.password {
            Some(p) => {
                copy_secret(p);
                self.say("password copied: no clipboard history keeps it", Ink::Foam);
            }
            None => self.say("this network has no password", Ink::Subtle),
        }
        Task::none()
    }

    fn got_secrets(&mut self, uuid: String, want: Want, r: Result<Secrets, String>) {
        let mut sec = match r {
            Ok(s) => s,
            Err(e) => {
                if let Some(s) = self.share.as_mut().filter(|s| s.uuid == uuid) {
                    s.error = Some(e.clone());
                }
                self.say(format!("could not read the password: {e}"), Ink::Love);
                return;
            }
        };
        let profile = self.net.profile(&uuid).cloned();
        match want {
            Want::Share => {
                if let (Some(s), Some(p)) = (self.share.as_mut().filter(|s| s.uuid == uuid), profile)
                    && let PKind::Wifi {
                        ssid,
                        hidden,
                        security,
                    } = &p.kind
                {
                    let mut code = wifi_qr(ssid, security, sec.psk.as_deref(), *hidden);
                    match code.as_deref().map(qr) {
                        Some(Some((m, w))) => {
                            s.modules = m;
                            s.width = w;
                        }
                        _ => s.error = Some("no code for this network".into()),
                    }
                    if let Some(c) = &mut code {
                        c.zeroize();
                    }
                    s.password = sec.psk.take();
                }
            }
            Want::Copy => {
                if let Some(p) = &sec.psk {
                    copy_secret(p);
                    self.say("password copied: no clipboard history keeps it", Ink::Foam);
                }
            }
        }
        sec.wipe();
    }

    // ── ethernet and saved ───────────────────────────────────────────────────────────

    fn ethernet_act(&mut self, c: char) -> Task<LeyMsg> {
        let p = self
            .ethernets()
            .get(self.row(LeyPage::Ethernet))
            .map(|p| (*p).clone());
        match c {
            'n' => self.open_editor(Editor::new(Profile {
                id: "wired".into(),
                kind: PKind::Ethernet,
                autoconnect: true,
                ..Profile::default()
            })),
            _ => match p {
                Some(p) => self.profile_act(c, &p),
                None => Task::none(),
            },
        }
    }

    fn saved_act(&mut self, c: char) -> Task<LeyMsg> {
        match self.saved().get(self.row(LeyPage::Saved)).map(|p| (*p).clone()) {
            Some(p) => self.profile_act(c, &p),
            None => Task::none(),
        }
    }

    /// Enter, e and D on a saved connection.
    fn profile_act(&mut self, c: char, p: &Profile) -> Task<LeyMsg> {
        match c {
            '\n' => {
                if p.active {
                    net().send(network::Command::Deactivate(p.uuid.clone()));
                } else {
                    net().send(network::Command::Activate(p.uuid.clone()));
                }
                Task::none()
            }
            'e' => self.edit_profile(p),
            'D' => {
                if self.arm(&p.uuid, &p.id) {
                    net().send(network::Command::Forget(p.uuid.clone()));
                    self.say(format!("forgot {}", clean(&p.id)), Ink::Subtle);
                }
                Task::none()
            }
            _ => Task::none(),
        }
    }

    // ── vpn ──────────────────────────────────────────────────────────────────────────

    /// Where `s` connects for a Tailscale machine: its MagicDNS name (else its host name), or
    /// why it can't (this machine, offline). Tailscale SSH and the tailnet policy decide the
    /// rest; a refusal shows in the terminal.
    pub fn ssh_target(&self, p: &tailscale::Peer) -> Result<String, String> {
        if self.ts.me.as_ref().is_some_and(|me| me.id == p.id) {
            return Err("that's this machine".into());
        }
        if !p.online {
            return Err(format!("{} is offline", p.name));
        }
        let host = p.dns_name.trim_end_matches('.');
        let host = if host.is_empty() { p.name.as_str() } else { host };
        // the host name is the other machine's choice: ssh would read "-o..." as an option
        // (the command also passes `--`)
        if host.starts_with('-') {
            return Err(format!("{host} isn't a host name ssh can take"));
        }
        Ok(host.to_owned())
    }

    fn vpn_act(&mut self, c: char) -> Task<LeyMsg> {
        let row = self.row(LeyPage::Vpn);
        let peers: Vec<tailscale::Peer> = if self.ts_shown() {
            self.peers().into_iter().cloned().collect()
        } else {
            Vec::new()
        };
        let vpn = row
            .checked_sub(peers.len())
            .and_then(|i| self.net.vpns().nth(i).cloned());
        let peer = peers.get(row).cloned();
        match c {
            '\n' if peer.is_some() => {
                ts().send(tailscale::Command::ToggleRunning);
                Task::none()
            }
            'x' => {
                if let Some(p) = peer {
                    if self.ts.exit_node.as_deref() == Some(p.id.as_str()) {
                        ts().send(tailscale::Command::SetExitNode(None));
                        self.say("no exit node", Ink::Subtle);
                    } else if p.exit_node_option {
                        ts().send(tailscale::Command::SetExitNode(Some(p.id.clone())));
                        self.say(format!("{} is the exit node", clean(&p.name)), Ink::Subtle);
                    } else {
                        let name = clean(&p.name);
                        self.say(format!("{name} doesn't offer to be an exit node"), Ink::Gold);
                    }
                } else if self.ts.exit_node.is_some() {
                    ts().send(tailscale::Command::SetExitNode(None));
                }
                Task::none()
            }
            'l' => {
                ts().send(tailscale::Command::SetAllowLan(!self.ts.allow_lan));
                Task::none()
            }
            'u' => {
                ts().send(tailscale::Command::ToggleRunning);
                Task::none()
            }
            'y' | 'Y' => {
                if let Some(p) = peer {
                    let what = if c == 'y' {
                        p.ips.first().cloned().unwrap_or_default()
                    } else if p.dns_name.is_empty() {
                        p.name.clone()
                    } else {
                        p.dns_name.trim_end_matches('.').to_owned()
                    };
                    if !what.is_empty() {
                        crate::panels::common::copy_text(&what);
                        self.say(format!("copied {}", clean(&what)), Ink::Foam);
                    }
                }
                Task::none()
            }
            's' => {
                match peer.as_ref().map(|p| self.ssh_target(p)) {
                    Some(Ok(host)) => {
                        super::about::open_terminal(
                            &self.terminal,
                            &format!("exec ssh -- {}", crate::panels::launcher::apps::quote(&host)),
                        );
                        self.say(format!("ssh {}", clean(&host)), Ink::Foam);
                    }
                    Some(Err(why)) => self.say(why, Ink::Gold),
                    None => {}
                }
                Task::none()
            }
            'o' => {
                match self.ts.auth_url.clone() {
                    Some(url) => match login_link(&url) {
                        Some(url) => {
                            crate::panels::launcher::apps::spawn(&["xdg-open".into(), url.into()]);
                            self.say("the login link is open in your browser", Ink::Subtle);
                        }
                        None => self.say("tailscale's login link is not a web address", Ink::Love),
                    },
                    None => ts().send(tailscale::Command::Login),
                }
                Task::none()
            }
            'i' => self.ask_for(AskWhat::Import, false),
            'a' => self.open_editor(Editor::new_wireguard()),
            _ => match vpn {
                Some(p) => self.profile_act(c, &p),
                None => Task::none(),
            },
        }
    }

    // ── the question line ────────────────────────────────────────────────────────────

    fn ask_for(&mut self, what: AskWhat, secret: bool) -> Task<LeyMsg> {
        let value = match &what {
            AskWhat::Rename(path) if path.is_empty() => {
                self.bt.adapter().map(|a| a.name.clone()).unwrap_or_default()
            }
            AskWhat::Rename(path) => self.bt.device(path).map(|d| d.name.clone()).unwrap_or_default(),
            _ => String::new(),
        };
        self.ask = Some(Ask {
            caret: value.len(),
            what,
            value,
            secret,
            shown: false,
        });
        self.start_typing(Typing::Ask)
    }

    fn answer(&mut self) -> Task<LeyMsg> {
        let Some(mut ask) = self.ask.take() else {
            return Task::none();
        };
        let value = std::mem::take(&mut ask.value);
        match &ask.what {
            AskWhat::Password { ssid, again } => {
                if value.is_empty() {
                    self.ask = Some(ask);
                    return Task::none();
                }
                let cmd = if *again {
                    network::Command::ChangePassword {
                        ssid: ssid.clone(),
                        password: value.into(),
                    }
                } else {
                    network::Command::Connect {
                        ssid: ssid.clone(),
                        password: Some(value.into()),
                    }
                };
                net().send(cmd);
                self.say(format!("connecting to {}", clean(ssid)), Ink::Subtle);
            }
            AskWhat::Import => {
                if !value.trim().is_empty() {
                    net().send(network::Command::ImportVpn(expand(&value)));
                    self.say(format!("importing {}", value.trim()), Ink::Subtle);
                }
            }
            AskWhat::Rename(path) => {
                let name = value.trim().to_owned();
                if !name.is_empty() {
                    if path.is_empty() {
                        bt().send(bluetooth::Command::SetAdapterName(name));
                    } else {
                        bt().send(bluetooth::Command::Rename(path.clone(), name));
                    }
                }
            }
        }
        Task::none()
    }

    // ── typing ───────────────────────────────────────────────────────────────────────

    fn start_typing(&mut self, t: Typing) -> Task<LeyMsg> {
        self.typing = Some(t);
        if self.pad_mode {
            self.keyboard.open();
            let caret = self.field_value().map_or(0, str::len);
            self.set_caret(caret);
        }
        Task::batch([
            crate::panels::common::focus(FIELD_ID),
            iced::widget::operation::move_cursor_to_end(iced::widget::Id::new(FIELD_ID)),
        ])
    }

    /// The field is left: Esc (`cancel`) drops a question, a field of the editor keeps what
    /// was typed.
    fn stop_typing(&mut self, cancel: bool) -> Task<LeyMsg> {
        let t = self.typing.take();
        self.keyboard.close();
        if cancel && t == Some(Typing::Ask) {
            self.ask = None;
        }
        iced::widget::operation::focus_next::<LeyMsg>().discard()
    }

    fn field_value(&self) -> Option<&str> {
        match self.typing? {
            Typing::Ask => self.ask.as_ref().map(|a| a.value.as_str()),
            Typing::Editor(f) => self.editor.as_ref().map(|e| e.text(f)),
        }
    }

    fn field_mut(&mut self) -> Option<(&mut String, &mut usize)> {
        match self.typing? {
            Typing::Ask => self.ask.as_mut().map(|a| (&mut a.value, &mut a.caret)),
            Typing::Editor(f) => self.editor.as_mut().map(|e| e.text_mut(f)),
        }
    }

    fn set_caret(&mut self, caret: usize) {
        if let Some((_, c)) = self.field_mut() {
            *c = caret;
        }
    }

    fn input(&mut self, value: Typed) {
        if let Some((v, c)) = self.field_mut() {
            v.zeroize();
            v.push_str(&value);
            *c = v.len();
        }
    }

    fn submit(&mut self, page: LeyPage) -> Task<LeyMsg> {
        match self.typing {
            Some(Typing::Ask) => {
                self.typing = None;
                self.keyboard.close();
                self.answer()
            }
            Some(Typing::Editor(_)) => {
                let t = self.stop_typing(false);
                let _ = page;
                t
            }
            None => Task::none(),
        }
    }

    // ── messages ─────────────────────────────────────────────────────────────────────

    pub fn update(&mut self, page: Option<LeyPage>, msg: LeyMsg) -> Task<LeyMsg> {
        match msg {
            LeyMsg::Net(s) => {
                // the service asks for a password: ask it on the page too
                let ask = s.asking_password.clone().filter(|ssid| {
                    self.net.asking_password.as_ref() != Some(ssid)
                        && page == Some(LeyPage::Wifi)
                        && self.ask.is_none()
                });
                if let Some(e) = &s.error
                    && self.net.error.as_ref() != Some(e)
                {
                    self.say(e.clone(), Ink::Love);
                }
                if let Some(n) = &s.notice
                    && self.net.notice.as_ref() != Some(n)
                {
                    self.say(n.clone(), Ink::Gold);
                }
                // a new profile's editor closes when its own save is done, not another's
                let done = self
                    .editor
                    .as_ref()
                    .is_some_and(|e| e.sent.is_some() && e.sent == s.saved && !s.saving);
                if done {
                    self.close_editor();
                }
                self.keep_cursor(page, |l| l.net = s);
                if let Some(ssid) = ask {
                    return self.ask_for(AskWhat::Password { ssid, again: true }, true);
                }
            }
            LeyMsg::Ts(s) => {
                if let Some(e) = &s.error
                    && self.ts.error.as_ref() != Some(e)
                {
                    self.say(e.clone(), Ink::Love);
                }
                // the machine's traffic leaves somewhere else: "seen as" is out of date
                if self.shown == Some(LeyPage::Wifi) && s.exit_node != self.ts.exit_node {
                    net().send(network::Command::WatchPublicIp(true));
                }
                self.keep_cursor(page, |l| l.ts = s);
            }
            LeyMsg::Bt(s) => {
                if let Some((_, e)) = &s.error
                    && self.bt.error.as_ref().map(|(_, e)| e) != Some(e)
                {
                    self.say(e.clone(), Ink::Love);
                }
                self.keep_cursor(page, |l| l.bt = s);
            }
            LeyMsg::Audio(s) => self.audio = s,
            LeyMsg::Click(i) => {
                let Some(page) = page else { return Task::none() };
                if self.row(page) == i && self.typing.is_none() {
                    return self.run(page, '\n');
                }
                self.set_row(page, i);
            }
            LeyMsg::Act(c) => {
                if let Some(page) = page {
                    return self.run(page, c);
                }
            }
            LeyMsg::OnNetwork(ssid, c) => {
                if c != 'D' {
                    self.confirm = None;
                }
                // gone or no longer in use: the card that was clicked is gone too
                let ap = self.net.access_points.iter().find(|a| a.active && a.ssid == ssid);
                if let Some(ap) = ap.cloned() {
                    return self.wifi_act_on(Some(ap), c);
                }
            }
            LeyMsg::SetProfile(uuid, on) => {
                self.confirm = None;
                net().send(if on {
                    network::Command::Activate(uuid)
                } else {
                    network::Command::Deactivate(uuid)
                });
            }
            LeyMsg::SetWifi(on) => net().send(network::Command::SetWifiEnabled(on)),
            LeyMsg::SetTailscale(on) => ts().send(tailscale::Command::SetRunning(on)),
            LeyMsg::SetLanAccess(on) => ts().send(tailscale::Command::SetAllowLan(on)),
            LeyMsg::Input(v) => self.input(v),
            LeyMsg::Submit => {
                if let Some(page) = page {
                    return self.submit(page);
                }
            }
            LeyMsg::EdFocus(col, i) => {
                if let Some(e) = &mut self.editor {
                    e.focus = (col, i);
                    if let Some(f) = e.focused()
                        && e.is_text(f)
                    {
                        return self.start_typing(Typing::Editor(f));
                    }
                }
            }
            LeyMsg::EdStep(col, i, d) => {
                if let Some(e) = &mut self.editor {
                    e.focus = (col, i);
                    e.change(d, &self.net);
                }
            }
            LeyMsg::EdPick(col, i, v) => {
                if let Some(e) = &mut self.editor {
                    e.focus = (col, i);
                    e.pick(v, &self.net);
                }
            }
            LeyMsg::Secrets(uuid, want, r) => self.got_secrets(uuid, want, r),
            LeyMsg::Pad(input) => {
                if let Some(page) = page {
                    return self.pad_input(page, input);
                }
            }
            LeyMsg::PadTick(now) => {
                if let Some(page) = page {
                    let cmds = self.pad.tick(now);
                    return Task::batch(
                        cmds.into_iter()
                            .map(|c| self.pad_cmd(page, c))
                            .collect::<Vec<_>>(),
                    );
                }
            }
            LeyMsg::MenuPick(i) => {
                if let Some(page) = page {
                    self.menu = None;
                    if let Some(a) = self.actions(page).get(i) {
                        let c = a.key;
                        return self.run(page, c);
                    }
                }
            }
            LeyMsg::Back | LeyMsg::Nothing => {}
        }
        Task::none()
    }

    /// The page shown changed (or the panel opened or closed): Bluetooth looks for devices only
    /// while its page is up, Wi-Fi scans when its page comes up.
    pub fn shown(&mut self, page: Option<LeyPage>) {
        if self.shown == page {
            return;
        }
        if self.shown == Some(LeyPage::Bluetooth) {
            bt().send(bluetooth::Command::StopDiscovery);
        }
        // the public address is asked for only while the page that shows it is up
        if self.shown == Some(LeyPage::Wifi) {
            net().send(network::Command::WatchPublicIp(false));
        }
        self.typing = None;
        self.keyboard.close();
        self.ask = None;
        self.share = None;
        self.editor = None;
        self.confirm = None;
        self.menu = None;
        self.said = None;
        match page {
            Some(LeyPage::Bluetooth) => bt().send(bluetooth::Command::StartDiscovery),
            Some(LeyPage::Wifi) => {
                net().send(network::Command::Rescan);
                net().send(network::Command::WatchPublicIp(true));
            }
            Some(LeyPage::Vpn) => ts().send(tailscale::Command::Refresh),
            _ => {}
        }
        self.shown = page;
    }

    // ── the pad ──────────────────────────────────────────────────────────────────────

    fn pad_input(&mut self, page: LeyPage, input: pad::Input) -> Task<LeyMsg> {
        if self.keyboard.is_open() {
            let mut tasks = Vec::new();
            for key in self.keyboard.input(input) {
                let Some((v, c)) = self.field_mut() else { break };
                match osk::apply(&key, v, c) {
                    osk::Applied::Edited => {
                        let caret = *c;
                        tasks.push(osk::caret_task(FIELD_ID, caret));
                    }
                    osk::Applied::Submit => tasks.push(self.submit(page)),
                    osk::Applied::Close => tasks.push(self.stop_typing(false)),
                    osk::Applied::Nothing => {}
                }
            }
            return Task::batch(tasks);
        }
        let cmds = self.pad.input(input, Instant::now());
        Task::batch(
            cmds.into_iter()
                .map(|c| self.pad_cmd(page, c))
                .collect::<Vec<_>>(),
        )
    }

    pub(super) fn pad_cmd(&mut self, page: LeyPage, cmd: pad::Cmd) -> Task<LeyMsg> {
        use pad::{Cmd, Dir};
        if let Some(i) = self.menu {
            let n = self.actions(page).len();
            match cmd {
                Cmd::Move(Dir::Down) => self.menu = Some((i + 1).min(n.saturating_sub(1))),
                Cmd::Move(Dir::Up) => self.menu = Some(i.saturating_sub(1)),
                Cmd::A => return Task::done(LeyMsg::MenuPick(i)),
                Cmd::B | Cmd::Menu => self.menu = None,
                _ => {}
            }
            return Task::none();
        }
        let named = |n: Named| Key::Named(n);
        let ch = |c: &str| Key::Character(c.into());
        let k = match cmd {
            Cmd::Move(Dir::Up) => named(Named::ArrowUp),
            Cmd::Move(Dir::Down) => named(Named::ArrowDown),
            Cmd::Move(Dir::Left) if self.editor.is_some() => ch("h"),
            Cmd::Move(Dir::Right) if self.editor.is_some() => ch("l"),
            Cmd::Step(d) if self.editor.is_some() => ch(if d < 0 { "h" } else { "l" }),
            Cmd::Move(Dir::Left) => named(Named::ArrowLeft),
            Cmd::A => named(Named::Enter),
            Cmd::B => named(Named::Escape),
            Cmd::X => ch(if page == LeyPage::Bluetooth { "t" } else { "e" }),
            Cmd::Y => ch(if page == LeyPage::Bluetooth { "v" } else { "r" }),
            Cmd::Tab(_) if self.editor.is_some() => named(Named::Tab),
            Cmd::Menu => {
                self.menu = Some(0);
                return Task::none();
            }
            Cmd::Scroll(_) | Cmd::HoldDone(_) | Cmd::Move(Dir::Right) | Cmd::Step(_) | Cmd::Tab(_) => {
                return Task::none();
            }
        };
        match self.key(page, &k, Modifiers::empty(), false) {
            Outcome::Done(t) => t,
            Outcome::Back => Task::done(LeyMsg::Back),
            Outcome::Pass => Task::none(),
        }
    }

    // ── the editor ───────────────────────────────────────────────────────────────────

    fn edit_profile(&mut self, p: &Profile) -> Task<LeyMsg> {
        if matches!(p.kind, PKind::Other(_)) {
            self.say(
                format!("{} is not a kind of connection Ley edits", p.id),
                Ink::Gold,
            );
            return Task::none();
        }
        if matches!(p.kind, PKind::WireGuard { .. }) && !self.net.wireguard_keys.contains_key(&p.uuid) {
            net().send(network::Command::WireGuardPublicKey(p.uuid.clone()));
        }
        self.open_editor(Editor::new(p.clone()))
    }

    fn open_editor(&mut self, e: Editor) -> Task<LeyMsg> {
        self.share = None;
        self.ask = None;
        self.editor = Some(e);
        Task::none()
    }

    fn close_editor(&mut self) {
        self.editor = None;
        self.typing = None;
        self.keyboard.close();
    }

    fn save_editor(&mut self, activate: bool) -> Task<LeyMsg> {
        let Some(e) = &self.editor else {
            return Task::none();
        };
        let existing = !e.p.uuid.is_empty();
        match e.build() {
            Ok((mut profile, secrets)) => {
                // named here, so that the editor knows its own save again
                if profile.uuid.is_empty() {
                    profile.uuid = crate::services::network::profiles::new_uuid();
                }
                let uuid = profile.uuid.clone();
                net().send(network::Command::SaveProfile {
                    profile: Box::new(profile),
                    secrets: Box::new(secrets),
                    activate,
                });
                self.say(
                    if activate {
                        "saving and connecting…"
                    } else {
                        "saving…"
                    },
                    Ink::Subtle,
                );
                // a new profile closes when the service says it saved it; an edit closes now
                if existing {
                    self.close_editor();
                } else if let Some(e) = &mut self.editor {
                    e.sent = Some(uuid);
                }
            }
            Err(err) => self.say(err, Ink::Love),
        }
        Task::none()
    }

    fn editor_key(&mut self, page: LeyPage, key: &Key, mods: Modifiers) -> Task<LeyMsg> {
        let net = self.net.clone();
        let Some(e) = &mut self.editor else {
            return Task::none();
        };
        let (left, right) = e.columns();
        let len = |c: u8| if c == 0 { left.len() } else { right.len() };
        let (col, i) = e.focus;
        match key.as_ref() {
            Key::Named(Named::ArrowDown) | Key::Character("j") => {
                e.focus = (col, (i + 1).min(len(col).saturating_sub(1)));
            }
            Key::Named(Named::ArrowUp) | Key::Character("k") => e.focus = (col, i.saturating_sub(1)),
            Key::Named(Named::Tab) => {
                let other = 1 - col;
                if len(other) > 0 {
                    e.focus = (other, i.min(len(other) - 1));
                }
            }
            Key::Named(Named::ArrowLeft) | Key::Character("h") => e.change(-1, &net),
            Key::Named(Named::ArrowRight) | Key::Character("l") => e.change(1, &net),
            Key::Named(Named::Space) => e.change(1, &net),
            Key::Character("s") if mods.control() => return self.save_editor(false),
            Key::Named(Named::Enter) => {
                if let Some(f) = e.focused()
                    && e.is_text(f)
                {
                    return self.start_typing(Typing::Editor(f));
                }
                return self.save_editor(true);
            }
            _ => {}
        }
        let _ = page;
        Task::none()
    }

    // ── drawing ──────────────────────────────────────────────────────────────────────

    /// The page's body inside the settings window.
    pub fn view<'a>(&'a self, page: LeyPage, pad_on: bool, kind: PadKind) -> Element<'a, LeyMsg> {
        let body_: Element<'a, LeyMsg> = match (&self.editor, page) {
            (Some(e), p) if p != LeyPage::Bluetooth => e.view(self),
            (_, LeyPage::Wifi) => self.wifi_view(),
            (_, LeyPage::Ethernet) => self.ethernet_view(),
            (_, LeyPage::Vpn) => self.vpn_view(),
            (_, LeyPage::Saved) => self.saved_view(),
            (_, LeyPage::Bluetooth) => self.bt_view(),
        };
        let main: Element<'a, LeyMsg> = match &self.share {
            Some(s) => row![
                container(body_).width(Length::Fill),
                container(self.share_view(s)).width(Length::Fixed(380.))
            ]
            .spacing(24.)
            .into(),
            None => body_,
        };
        let mut col = Column::new()
            .push(scroll(main).id(SCROLL_ID).height(Length::Fill))
            .width(Length::Fill)
            .height(Length::Fill);
        if let Some(a) = &self.ask {
            col = col.push(self.ask_view(a));
        }
        if let Some((words, ink)) = &self.said {
            col = col.push(container(caption(words.clone()).ink(*ink)).padding([4., 8.]));
        }
        if pad_on {
            col = col.push(container(pad::hints(&self.pad_actions(page), kind)).padding([8., 8.]));
            if self.keyboard.is_open() {
                col = col.push(osk::view(&self.keyboard, kind));
            }
        }
        let base: Element<'a, LeyMsg> = col.into();
        match self.menu {
            Some(lit) => stack![base, container(self.menu_view(page, lit)).center(Length::Fill)].into(),
            None => base,
        }
    }

    fn pad_actions(&self, page: LeyPage) -> Actions {
        if self.keyboard.is_open() {
            return Actions::new();
        }
        if self.menu.is_some() {
            return Actions::new().a("run").b("back");
        }
        let acts = self.actions(page);
        let a = acts.first().map_or("select", |a| a.label);
        let mut out = Actions::new().a(a).b("back").menu("all actions");
        if self.editor.is_some() && page != LeyPage::Bluetooth {
            out = out.triggers("change").tabs("other column");
        } else if page == LeyPage::Bluetooth {
            out = out.x("trust").y("visible");
        } else {
            out = out.x("edit").y("scan again");
        }
        out
    }

    fn menu_view<'a>(&'a self, page: LeyPage, lit: usize) -> Element<'a, LeyMsg> {
        let rows = self.actions(page).into_iter().enumerate().map(|(i, a)| {
            let on = i == lit;
            let r = row![
                text(Role::Body, if on { "»" } else { "" })
                    .ink(Ink::Rose)
                    .width(CH * 2.),
                text(Role::Body, a.label).ink(if on { Ink::Text } else { Ink::Subtle })
            ];
            mouse_area(
                deco(r)
                    .width(Length::Fill)
                    .padding([6., 12.])
                    .under(move |rd, b| {
                        if on {
                            draw::rect(rd, b, Ink::Overlay);
                        }
                    }),
            )
            .on_press(LeyMsg::MenuPick(i))
            .into()
        });
        haiiro_iced::Frame::new()
            .label("actions")
            .width(Length::Fixed(360.))
            .push(Column::with_children(rows))
            .into()
    }

    fn ask_view<'a>(&'a self, a: &'a Ask) -> Element<'a, LeyMsg> {
        let (label, words) = match &a.what {
            AskWhat::Password { ssid, again: false } => ("password", format!("for {}", clean(ssid))),
            AskWhat::Password { ssid, again: true } => {
                ("password", format!("{} needs a password", clean(ssid)))
            }
            AskWhat::Import => ("import", "a .conf or .ovpn file".to_owned()),
            AskWhat::Rename(_) => ("name", "enter renames".to_owned()),
        };
        let mut input = TextInput::new(&a.value)
            .id(FIELD_ID)
            .boxed()
            .show_focus(self.typing == Some(Typing::Ask))
            .on_input(|s| LeyMsg::Input(s.into()))
            .on_submit(LeyMsg::Submit)
            .width(Length::Fill);
        if a.secret && !a.shown {
            input = input.secret();
        }
        if matches!(a.what, AskWhat::Import) {
            input = input.placeholder("~/Downloads/work.ovpn");
        }
        let typed = a.value.chars().count();
        column![
            row![text(Role::Nav, label).ink(Ink::Gold), input,]
                .spacing(24.)
                .align_y(Alignment::Center),
            caption(format!("{typed} typed · {words} · enter sends it · esc drops it")).ink(Ink::InkMuted),
        ]
        .spacing(6.)
        .padding([12., 8.])
        .into()
    }

    fn share_view<'a>(&'a self, s: &'a Share) -> Element<'a, LeyMsg> {
        const CELL: f32 = 5.;
        let code: Element<'a, LeyMsg> = if s.width > 0 {
            let w = s.width;
            let side = (w as f32 + 8.) * CELL;
            let modules = s.modules.clone();
            deco(Space::new().width(side).height(side))
                .width(side)
                .height(side)
                .under(move |r, b| {
                    // a light quiet zone, dark modules: phones want the code dark on light
                    draw::rect(r, b, Ink::Text);
                    for y in 0..w {
                        for x in 0..w {
                            if modules[y * w + x] {
                                let m = Rectangle {
                                    x: b.x + (x as f32 + 4.) * CELL,
                                    y: b.y + (y as f32 + 4.) * CELL,
                                    width: CELL,
                                    height: CELL,
                                };
                                draw::rect(r, m, Ink::Base);
                            }
                        }
                    }
                })
                .into()
        } else {
            caption(s.error.clone().unwrap_or_else(|| "reading the password…".into()))
                .ink(if s.error.is_some() { Ink::Love } else { Ink::Subtle })
                .into()
        };
        haiiro_iced::Frame::new()
            .label(format!("share: {}", clean(&s.ssid)))
            .foam()
            .width(Length::Fill)
            .push(container(code).center_x(Length::Fill))
            .push(
                caption(
                    "A phone's camera joins from this. The password is in it: show it to people you trust.",
                )
                .wrap()
                .center()
                .width(Length::Fill),
            )
            .push(
                row![
                    btn("copy the password y".into(), Ink::HighlightHigh, 'y'),
                    btn("close esc".into(), Ink::HighlightHigh, '\u{1b}'),
                ]
                .spacing(8.),
            )
            .into()
    }

    fn wifi_view<'a>(&'a self) -> Element<'a, LeyMsg> {
        let n = &self.net;
        let mut col = Column::new().spacing(4.).width(Length::Fill);
        if let Status::Unavailable(e) = &n.status {
            return haiiro_iced::shell::narration(format!("NetworkManager can't be reached: {e}"), true);
        }
        // the network in use
        if let Some(ap) = n.access_points.iter().find(|a| a.active) {
            let (band_, ch) = band(ap.frequency);
            let internet = match n.connectivity {
                Connectivity::Full => ("reachable", Ink::Foam),
                Connectivity::Portal => ("behind a sign-in page", Ink::Gold),
                Connectivity::Limited => ("limited", Ink::Gold),
                Connectivity::None => ("not reachable", Ink::Love),
                Connectivity::Unknown => ("not checked", Ink::Subtle),
            };
            let title = row![
                text(Role::Body, "ᯤ").ink(Ink::Foam),
                text(Role::Body, clean(&ap.ssid))
            ]
            .spacing(CH)
            .into();
            let mut details = Column::new().spacing(4.);
            details = details.push(
                row![
                    container(
                        row![
                            text(Role::Body, "signal").ink(Ink::Subtle),
                            bars(ap.strength),
                            body(format!("{}%", ap.strength))
                        ]
                        .spacing(CH)
                        .align_y(Alignment::Center)
                    )
                    .width(Length::FillPortion(1)),
                    container(kv(
                        "band",
                        if ch > 0 {
                            format!("{band_} ch {ch}")
                        } else {
                            band_.to_owned()
                        },
                        Ink::Text
                    ))
                    .width(Length::FillPortion(1)),
                    container(kv("address", n.ip_address.clone(), Ink::Text)).width(Length::FillPortion(1)),
                ]
                .align_y(Alignment::Center),
            );
            details = details.push(row![
                container(kv("security", security_words(&ap.security), Ink::Text))
                    .width(Length::FillPortion(1)),
                container(kv("gateway", n.gateway.clone(), Ink::Text)).width(Length::FillPortion(1)),
                container(
                    row![
                        kv("internet", internet.0, internet.1),
                        if n.public_ip.is_empty() {
                            Element::from(Space::new())
                        } else {
                            kv("· seen as", n.public_ip.clone(), Ink::Text)
                        }
                    ]
                    .spacing(CH)
                )
                .width(Length::FillPortion(1)),
            ]);
            details = details.push(
                row![
                    on_network(&ap.ssid, "edit e", Ink::Pine, 'e'),
                    on_network(&ap.ssid, "share as a code s", Ink::HighlightHigh, 's'),
                    on_network(&ap.ssid, "disconnect d", Ink::HighlightHigh, 'd'),
                    on_network(&ap.ssid, "forget D", Ink::Love, 'D'),
                ]
                .spacing(8.),
            );
            col = col.push(card(title, n.interface.clone(), details.into()));
        }
        // the radio
        let scan = if n.scanning { "scanning…" } else { "" };
        col = col.push(
            row![
                heading("nearby", scan),
                Space::new().width(Length::Fill),
                text(Role::Body, "wi-fi").ink(Ink::Text),
                onoff(n.wifi_enabled, LeyMsg::SetWifi),
            ]
            .spacing(CH)
            .align_y(Alignment::Center),
        );
        if !n.wifi_hardware_enabled {
            col = col.push(caption("The wi-fi switch or airplane mode keeps the radio off.").ink(Ink::Gold));
        }
        col = col.push(
            row![
                Space::new().width(CH * 2.),
                cell(Space::new(), 32.),
                container(haiiro_iced::label("network")).width(Length::Fill),
                cell(haiiro_iced::label("security"), 160.),
                cell(haiiro_iced::label("band"), 80.),
                cell(Space::new(), 170.),
            ]
            .padding([0., 8.]),
        );
        let sel = self.row(LeyPage::Wifi);
        for (i, ap) in n.access_points.iter().enumerate() {
            let profile = self.wifi_profile(&ap.ssid);
            let (status, ink) = if ap.active {
                ("connected".to_owned(), Ink::Foam)
            } else if n.connecting.as_deref() == Some(ap.ssid.as_str()) {
                ("connecting…".to_owned(), Ink::Subtle)
            } else if n.asking_password.as_deref() == Some(ap.ssid.as_str()) {
                ("needs a password".to_owned(), Ink::Gold)
            } else if let Some(p) = profile {
                let mut s = "saved".to_owned();
                if p.metered == Metered::Yes {
                    s.push_str(" · metered");
                }
                (s, Ink::Subtle)
            } else if ap.security == "802.1X" {
                ("needs sign-in".to_owned(), Ink::Gold)
            } else {
                (String::new(), Ink::Subtle)
            };
            let sec = security_words(&ap.security);
            let cells = row![
                cell(bars(ap.strength), 32.),
                container(text(Role::Body, clean(&ap.ssid)).ink(Ink::Text).truncate()).width(Length::Fill),
                cell(
                    text(Role::Body, sec).ink(if sec == "open" { Ink::Love } else { Ink::Subtle }),
                    160.
                ),
                cell(text(Role::Body, band(ap.frequency).0).ink(Ink::Subtle), 80.),
                cell(
                    text(Role::Body, status).ink(ink).right().width(Length::Fill),
                    170.
                ),
            ];
            col = col.push(line(i == sel, i, &ap.ssid, cells));
        }
        let hidden = n.access_points.len();
        col = col.push(line(
            sel == hidden,
            hidden,
            "",
            row![
                cell(bars(0), 32.),
                container(text(Role::Body, "a hidden network…").ink(Ink::Subtle)).width(Length::Fill),
                haiiro_iced::keycap("h"),
            ],
        ));
        col.into()
    }

    fn ethernet_view<'a>(&'a self) -> Element<'a, LeyMsg> {
        let n = &self.net;
        let mut col = Column::new().spacing(4.).width(Length::Fill);
        let status = if n.ethernet {
            card(
                text(Role::Body, "cable").ink(Ink::Foam).into(),
                n.interface.clone(),
                column![
                    kv("address", n.ip_address.clone(), Ink::Text),
                    kv("gateway", n.gateway.clone(), Ink::Text),
                ]
                .spacing(4.)
                .into(),
            )
        } else {
            card(
                text(Role::Body, "no cable").ink(Ink::Subtle).into(),
                String::new(),
                caption("Plug a cable in and the first profile that fits comes up by itself.")
                    .wrap()
                    .into(),
            )
        };
        col = col.push(status);
        col = col.push(heading("profiles", "n makes a new one"));
        let sel = self.row(LeyPage::Ethernet);
        for (i, p) in self.ethernets().into_iter().enumerate() {
            col = col.push(line(i == sel, i, &p.uuid, profile_cells(p)));
        }
        if self.ethernets().is_empty() {
            col = col.push(
                caption("No wired profiles saved. NetworkManager makes one when a cable comes in.")
                    .ink(Ink::InkMuted)
                    .wrap(),
            );
        }
        col.into()
    }

    fn saved_view<'a>(&'a self) -> Element<'a, LeyMsg> {
        let mut col = Column::new().spacing(4.).width(Length::Fill);
        col = col.push(heading(
            "saved connections",
            format!("{} kept by NetworkManager", self.net.profiles.len()),
        ));
        let sel = self.row(LeyPage::Saved);
        for (i, p) in self.saved().into_iter().enumerate() {
            col = col.push(line(i == sel, i, &p.uuid, profile_cells(p)));
        }
        col.into()
    }

    fn vpn_view<'a>(&'a self) -> Element<'a, LeyMsg> {
        let mut col = Column::new().spacing(12.).width(Length::Fill);
        let sel = self.row(LeyPage::Vpn);
        let mut index = 0;
        if self.ts_shown() {
            let t = &self.ts;
            let me_ip =
                t.me.as_ref()
                    .and_then(|m| m.ips.first().cloned())
                    .unwrap_or_default();
            let exit = t.exit_node_peer().map_or("none".to_owned(), |p| p.name.clone());
            let mut lines = Column::new().spacing(2.);
            lines = lines.push(
                row![
                    switch(["down", "up"], t.want_running, LeyMsg::SetTailscale),
                    kv("this pc", me_ip, Ink::Foam),
                    row![kv("exit node", exit, Ink::Text), haiiro_iced::keycap("x")]
                        .spacing(CH)
                        .align_y(Alignment::Center),
                    row![
                        text(Role::Body, "lan access").ink(Ink::Subtle),
                        onoff(t.allow_lan, LeyMsg::SetLanAccess)
                    ]
                    .spacing(CH)
                    .align_y(Alignment::Center),
                    Space::new().width(Length::Fill),
                    row![
                        haiiro_iced::keycap("y"),
                        caption("copies the address ·"),
                        haiiro_iced::keycap("Y"),
                        caption("the name")
                    ]
                    .spacing(4.)
                    .align_y(Alignment::Center),
                ]
                .spacing(CH * 3.)
                .align_y(Alignment::Center),
            );
            if !t.can_change && t.connected() {
                lines = lines.push(
                    caption("Only tailscaled's operator can change these: cakeos sets --operator for you.")
                        .ink(Ink::Gold),
                );
            }
            for p in self.peers() {
                let me = t.me.as_ref().is_some_and(|m| m.id == p.id);
                let is_exit = t.exit_node.as_deref() == Some(p.id.as_str());
                let mut name = Row::new()
                    .spacing(CH)
                    .push(text(Role::Body, clean(&p.name)).ink(Ink::Text));
                if me {
                    name = name.push(text(Role::Body, "this pc").ink(Ink::Subtle));
                }
                if is_exit {
                    name = name.push(text(Role::Body, "exit node").ink(Ink::Gold));
                } else if p.exit_node_option {
                    name = name.push(caption("can be the exit node").ink(Ink::InkMuted));
                }
                let seen = if p.online || me {
                    ("online".to_owned(), Ink::Text)
                } else {
                    (p.last_seen.clone(), Ink::Subtle)
                };
                let cells = row![
                    cell(
                        text(Role::Body, if p.online || me { "■" } else { "□" }).ink(if p.online || me {
                            Ink::Foam
                        } else {
                            Ink::Subtle
                        }),
                        24.
                    ),
                    container(name).width(Length::FillPortion(3)),
                    container(text(Role::Body, p.ips.first().cloned().unwrap_or_default()).ink(Ink::Foam))
                        .width(Length::FillPortion(2)),
                    container(
                        text(Role::Body, clean(p.dns_name.trim_end_matches('.')))
                            .ink(Ink::Subtle)
                            .truncate()
                    )
                    .width(Length::FillPortion(4)),
                    cell(text(Role::Body, clean(&p.os)).ink(Ink::Subtle), 90.),
                    cell(
                        text(Role::Body, seen.0).ink(seen.1).right().width(Length::Fill),
                        100.
                    ),
                ];
                lines = lines.push(line(index == sel, index, &p.id, cells));
                index += 1;
            }
            let state = match &t.backend {
                Backend::Running => String::new(),
                Backend::NeedsLogin => "needs a sign-in".into(),
                Backend::NeedsMachineAuth => "waiting for an admin to approve this machine".into(),
                Backend::Stopped => "down".into(),
                Backend::Starting => "coming up…".into(),
                Backend::InUseOtherUser => "in use by another user".into(),
                Backend::NoState | Backend::Other(_) => String::new(),
            };
            let who = if t.account.is_empty() {
                state
            } else {
                format!("{} · {}", t.account, t.tailnet)
            };
            col = col.push(card(text(Role::Body, "tailscale").into(), who, lines.into()));
        } else if let Status::Unavailable(e) = &self.ts.status {
            col = col.push(card(
                text(Role::Body, "tailscale").into(),
                String::new(),
                caption(format!("tailscaled can't be reached: {e}"))
                    .ink(Ink::Subtle)
                    .into(),
            ));
        }
        // the NetworkManager ones
        let mut lines = Column::new().spacing(2.);
        let vpns: Vec<&Profile> = self.net.vpns().collect();
        for p in &vpns {
            let (kind, detail) = match &p.kind {
                PKind::WireGuard { peers, .. } => {
                    let addr = p
                        .ipv4
                        .addresses
                        .first()
                        .map(|(a, n)| format!(" · {a}/{n}"))
                        .unwrap_or_default();
                    (
                        "wireguard",
                        format!(
                            "{} peer{}{addr}",
                            peers.len(),
                            if peers.len() == 1 { "" } else { "s" }
                        ),
                    )
                }
                PKind::Vpn { service, remote } => {
                    (service.rsplit('.').next().unwrap_or("vpn"), remote.clone())
                }
                _ => ("", String::new()),
            };
            let with: Vec<String> = self
                .net
                .profiles
                .iter()
                .filter(|w| w.secondaries.contains(&p.uuid))
                .map(|w| w.id.clone())
                .collect();
            let detail = if with.is_empty() {
                detail
            } else {
                format!("on with {} · {detail}", with.join(", "))
            };
            let cells = row![
                cell(text(Role::Body, "🔒").ink(Ink::Subtle), 24.),
                container(text(Role::Body, clean(&p.id)).ink(Ink::Text)).width(Length::FillPortion(2)),
                container(text(Role::Body, kind).ink(Ink::Subtle)).width(Length::FillPortion(1)),
                container(text(Role::Body, detail).ink(Ink::Subtle).truncate()).width(Length::FillPortion(4)),
                {
                    let uuid = p.uuid.clone();
                    onoff(p.active, move |on| LeyMsg::SetProfile(uuid.clone(), on))
                },
            ];
            lines = lines.push(line(index == sel, index, &p.uuid, cells));
            index += 1;
        }
        if vpns.is_empty() {
            lines =
                lines.push(caption("None yet: import a file or make a WireGuard tunnel.").ink(Ink::InkMuted));
        }
        let buttons = row![
            btn("import a .conf or .ovpn i".into(), Ink::Pine, 'i'),
            btn("new wireguard tunnel a".into(), Ink::HighlightHigh, 'a'),
        ]
        .spacing(8.);
        let about =
            caption("a new tunnel makes its keys here and shows the public one to copy").ink(Ink::InkMuted);
        // larger text: the buttons wrap and the words go under them
        lines = if haiiro_iced::access::scale() > 1. {
            lines.push(column![buttons.wrap(), about.wrap()].spacing(8.))
        } else {
            lines.push(
                row![buttons, Space::new().width(Length::Fill), about]
                    .spacing(8.)
                    .align_y(Alignment::Center),
            )
        };
        if !self.net.vpn_plugins.is_empty() {
            let names: Vec<String> = self.net.vpn_plugins.iter().map(|p| p.name.clone()).collect();
            lines = lines.push(caption(format!("plugins: {}", names.join(", "))).ink(Ink::InkMuted));
        }
        col = col.push(card(
            text(Role::Body, "wireguard and openvpn").into(),
            "through networkmanager".into(),
            lines.into(),
        ));
        if self.ts.auth_url.is_some() || self.ts.backend == Backend::NeedsLogin {
            let why = match &self.ts.key_expiry {
                Some(e) => format!("its key ran out {e}"),
                None => "it isn't signed in".into(),
            };
            col = col.push(
                deco(
                    row![
                        text(Role::Body, "tailscale needs a sign-in").ink(Ink::Text),
                        caption(why).ink(Ink::Subtle),
                        Space::new().width(Length::Fill),
                        InkButton::new(if self.ts.auth_url.is_some() {
                            "open the login link o"
                        } else {
                            "sign in o"
                        })
                        .foam()
                        .on_press(LeyMsg::Act('o')),
                    ]
                    .spacing(CH * 2.)
                    .align_y(Alignment::Center),
                )
                .width(Length::Fill)
                .padding([8., 16.])
                .under(|r, b| {
                    draw::rect(r, b, Ink::HighlightLow);
                    draw::rect(r, Rectangle { width: 3., ..b }, Ink::Foam);
                }),
            );
        }
        col.into()
    }
}

/// A button of the card of the network in use: it names the network, whatever the cursor is on.
fn on_network<'a>(ssid: &str, words: &str, ink: Ink, key: char) -> Element<'a, LeyMsg> {
    InkButton::new(words.to_owned())
        .ink(ink)
        .on_press(LeyMsg::OnNetwork(ssid.to_owned(), key))
        .into()
}

/// A saved connection as a row: name, kind, how it comes up, whether it is on.
fn profile_cells<'a>(p: &Profile) -> Row<'a, LeyMsg> {
    let kind = match &p.kind {
        PKind::Wifi { security, .. } => match security {
            WifiSecurity::Enterprise(_) => "wi-fi · enterprise",
            WifiSecurity::Open | WifiSecurity::Owe => "wi-fi · open",
            _ => "wi-fi",
        },
        PKind::Ethernet => "ethernet",
        PKind::WireGuard { .. } => "wireguard",
        PKind::Vpn { .. } => "vpn",
        PKind::Other(t) => t.as_str(),
    };
    let how = if p.autoconnect {
        "connects by itself"
    } else {
        "by hand"
    };
    row![
        container(text(Role::Body, clean(&p.id)).ink(Ink::Text).truncate()).width(Length::FillPortion(3)),
        container(text(Role::Body, kind.to_owned()).ink(Ink::Subtle)).width(Length::FillPortion(2)),
        container(text(Role::Body, how).ink(Ink::Subtle)).width(Length::FillPortion(2)),
        cell(
            text(Role::Body, if p.active { "on" } else { "" })
                .ink(Ink::Foam)
                .right()
                .width(Length::Fill),
            60.
        ),
    ]
}

/// How a key is written in the footer.
pub fn key_name(c: char) -> String {
    match c {
        '\n' => "enter".into(),
        '\u{1b}' => "esc".into(),
        'S' => "ctrl s".into(),
        c => c.to_string(),
    }
}

/// Ask the network service for a profile's secrets.
fn secrets(uuid: String, want: Want) -> Task<LeyMsg> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    net().send(network::Command::Secrets {
        uuid: uuid.clone(),
        reply: tx,
    });
    Task::perform(
        async move {
            rx.await
                .unwrap_or_else(|_| Err("the network service went away".into()))
        },
        move |r| LeyMsg::Secrets(uuid.clone(), want, r),
    )
}

/// A secret on the clipboard, marked so no history keeps it.
fn copy_secret(text: &str) {
    use crate::services::clipboard::{Clipboard, Command};
    if Handle::<Clipboard>::is_running() {
        Handle::<Clipboard>::get().send(Command::CopySecret(text.to_owned()));
    } else {
        // wl-copy's `--sensitive` offers the same password-manager hint; the text goes on its
        // stdin, never on a command line
        let mut text = text.to_owned();
        std::thread::spawn(move || {
            use std::io::Write;
            let child = std::process::Command::new("wl-copy")
                .arg("--sensitive")
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn();
            if let Ok(mut child) = child {
                if let Some(mut stdin) = child.stdin.take() {
                    let _ = stdin.write_all(text.as_bytes());
                }
                let _ = child.wait();
            }
            text.zeroize();
        });
    }
}

/// A QR code's dark modules, row by row, and its width.
pub fn qr(data: &str) -> Option<(Vec<bool>, usize)> {
    let code = qrcode::QrCode::with_error_correction_level(data.as_bytes(), qrcode::EcLevel::M).ok()?;
    let w = code.width();
    let modules = code
        .to_colors()
        .into_iter()
        .map(|c| c == qrcode::Color::Dark)
        .collect();
    Some((modules, w))
}

// ── the connection editor (LeyEdit) ──────────────────────────────────────────────────────

/// A row of the editor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum F {
    Name,
    Ssid,
    Hidden,
    Security,
    Password,
    Method,
    Inner,
    Identity,
    Anon,
    EapPassword,
    Ca,
    ServerName,
    ClientCert,
    PrivateKey,
    KeyPassword,
    WgAddress,
    WgPort,
    WgPublic,
    WgPrivate,
    WgPeerKey,
    WgEndpoint,
    WgAllowed,
    WgKeepalive,
    VpnRemote,
    Auto,
    Priority,
    Metered,
    Mac,
    With,
    Ip4,
    Ip4Address,
    Ip4Gateway,
    Dns4,
    Ip6,
    Ip6Address,
    Ip6Gateway,
    Dns6,
    Proxy,
    PacUrl,
    ProxyHost,
    ProxyPort,
}

const SECURITY: [&str; 5] = [
    "open",
    "wpa2 personal",
    "wpa3 personal",
    "wpa2 enterprise (802.1x)",
    "wep",
];
const INNER: [&str; 4] = ["mschapv2", "pap", "gtc", "md5"];

/// A control as the editor draws it.
enum Ctl {
    Choice(Vec<&'static str>, usize),
    Spin(String),
    Toggle(bool),
    Text { placeholder: &'static str, secret: bool },
    Info(String),
}

/// The connection editor: a profile being changed, its typed texts and new secrets.
pub struct Editor {
    pub p: Profile,
    /// Typed values, by row (addresses, DNS, names...), parsed into the profile on save.
    texts: std::collections::BTreeMap<F, (String, usize)>,
    /// (column, row).
    pub focus: (u8, usize),
    /// The uuid of the new profile this editor sent and waits to see saved.
    sent: Option<String>,
}

impl Drop for Editor {
    fn drop(&mut self) {
        for (v, _) in self.texts.values_mut() {
            v.zeroize();
        }
    }
}

fn ip_text(ip: &Ip) -> (String, String, String) {
    let addr = ip
        .addresses
        .iter()
        .map(|(a, n)| format!("{a}/{n}"))
        .collect::<Vec<_>>()
        .join(", ");
    (addr, ip.gateway.clone(), ip.dns.join(", "))
}

fn list(s: &str) -> Vec<String> {
    s.split([',', ' '])
        .map(str::trim)
        .filter(|x| !x.is_empty())
        .map(str::to_owned)
        .collect()
}

fn ip_method_index(m: IpMethod) -> usize {
    match m {
        IpMethod::Auto | IpMethod::LinkLocal | IpMethod::Shared => 0,
        IpMethod::Manual => 1,
        IpMethod::Off => 2,
    }
}

impl Editor {
    /// An editor on a saved (or new) profile.
    pub fn new(p: Profile) -> Editor {
        let mut e = Editor {
            texts: Default::default(),
            focus: (0, 0),
            p,
            sent: None,
        };
        e.load();
        e
    }

    /// A new Wi-Fi profile; `hidden` asks for its name.
    pub fn new_wifi(ssid: String, hidden: bool) -> Editor {
        Editor::new(Profile {
            id: ssid.clone(),
            kind: PKind::Wifi {
                ssid,
                hidden,
                security: WifiSecurity::Personal,
            },
            autoconnect: true,
            ..Profile::default()
        })
    }

    /// The same, signing in with 802.1X.
    pub fn enterprise(mut self) -> Editor {
        if let PKind::Wifi { security, .. } = &mut self.p.kind {
            *security = WifiSecurity::Enterprise(Eap {
                inner: "mschapv2".into(),
                ..Eap::default()
            });
        }
        self
    }

    /// A new WireGuard tunnel: keys are made when it is saved.
    pub fn new_wireguard() -> Editor {
        Editor::new(Profile {
            id: "wg0".into(),
            interface: "wg0".into(),
            kind: PKind::WireGuard {
                listen_port: 0,
                mtu: 0,
                peers: vec![WgPeer {
                    allowed_ips: vec!["0.0.0.0/0".into(), "::/0".into()],
                    keepalive: 25,
                    ..WgPeer::default()
                }],
            },
            ipv4: Ip {
                method: IpMethod::Manual,
                ..Ip::default()
            },
            ..Profile::default()
        })
    }

    fn load(&mut self) {
        let p = &self.p;
        let mut t: Vec<(F, String)> = vec![(F::Name, p.id.clone())];
        let (a4, g4, d4) = ip_text(&p.ipv4);
        let (a6, g6, d6) = ip_text(&p.ipv6);
        t.extend([
            (F::Ip4Address, a4.clone()),
            (F::Ip4Gateway, g4),
            (F::Dns4, d4),
            (F::Ip6Address, a6),
            (F::Ip6Gateway, g6),
            (F::Dns6, d6),
        ]);
        match &p.proxy {
            Proxy::Auto { pac_url } => t.push((F::PacUrl, pac_url.clone())),
            Proxy::Manual { host, port } => {
                t.push((F::ProxyHost, host.clone()));
                t.push((F::ProxyPort, port.to_string()));
            }
            Proxy::None => {}
        }
        match &p.kind {
            PKind::Wifi { ssid, security, .. } => {
                t.push((F::Ssid, ssid.clone()));
                if let WifiSecurity::Enterprise(e) = security {
                    t.extend([
                        (F::Identity, e.identity.clone()),
                        (F::Anon, e.anonymous_identity.clone()),
                        (F::Ca, e.ca_cert.clone()),
                        (F::ServerName, e.server_name.clone()),
                        (F::ClientCert, e.client_cert.clone()),
                        (F::PrivateKey, e.private_key.clone()),
                    ]);
                }
            }
            PKind::WireGuard {
                listen_port, peers, ..
            } => {
                t.push((F::WgAddress, a4));
                t.push((
                    F::WgPort,
                    if *listen_port == 0 {
                        String::new()
                    } else {
                        listen_port.to_string()
                    },
                ));
                if let Some(peer) = peers.first() {
                    t.extend([
                        (F::WgPeerKey, peer.public_key.clone()),
                        (F::WgEndpoint, peer.endpoint.clone()),
                        (F::WgAllowed, peer.allowed_ips.join(", ")),
                        (
                            F::WgKeepalive,
                            if peer.keepalive == 0 {
                                String::new()
                            } else {
                                peer.keepalive.to_string()
                            },
                        ),
                    ]);
                }
            }
            _ => {}
        }
        for (f, v) in t {
            let n = v.len();
            self.texts.insert(f, (v, n));
        }
    }

    /// The name in the window's label.
    pub fn title(&self) -> String {
        clean(&self.raw_title())
    }

    fn raw_title(&self) -> String {
        if self.p.uuid.is_empty() {
            match &self.p.kind {
                PKind::Wifi { hidden: true, .. } => "a hidden network".into(),
                PKind::WireGuard { .. } => "a new tunnel".into(),
                _ => format!("{} (new)", self.text(F::Name)),
            }
        } else {
            self.p.id.clone()
        }
    }

    pub fn text(&self, f: F) -> &str {
        self.texts.get(&f).map_or("", |(v, _)| v.as_str())
    }

    fn text_mut(&mut self, f: F) -> (&mut String, &mut usize) {
        let e = self.texts.entry(f).or_default();
        (&mut e.0, &mut e.1)
    }

    fn security(&self) -> Option<&WifiSecurity> {
        match &self.p.kind {
            PKind::Wifi { security, .. } => Some(security),
            _ => None,
        }
    }

    fn eap(&self) -> Option<&Eap> {
        match self.security()? {
            WifiSecurity::Enterprise(e) => Some(e),
            _ => None,
        }
    }

    /// The rows of the two columns, as the profile is now.
    pub fn columns(&self) -> (Vec<F>, Vec<F>) {
        let mut left = vec![F::Name];
        match &self.p.kind {
            PKind::Wifi { hidden, .. } => {
                if self.p.uuid.is_empty() || *hidden {
                    left.push(F::Ssid);
                }
                left.push(F::Hidden);
                left.push(F::Security);
                match self.security() {
                    Some(WifiSecurity::Personal | WifiSecurity::Wpa3 | WifiSecurity::Wep) => {
                        left.push(F::Password)
                    }
                    Some(WifiSecurity::Enterprise(e)) => {
                        left.push(F::Method);
                        if e.method != EapMethod::Tls {
                            left.push(F::Inner);
                        }
                        left.extend([F::Identity, F::Anon]);
                        if e.method == EapMethod::Tls {
                            left.extend([F::ClientCert, F::PrivateKey, F::KeyPassword]);
                        } else {
                            left.push(F::EapPassword);
                        }
                        left.extend([F::Ca, F::ServerName]);
                    }
                    _ => {}
                }
            }
            PKind::WireGuard { .. } => left.extend([
                F::WgAddress,
                F::WgPort,
                F::WgPublic,
                F::WgPrivate,
                F::WgPeerKey,
                F::WgEndpoint,
                F::WgAllowed,
                F::WgKeepalive,
            ]),
            PKind::Vpn { .. } => left.push(F::VpnRemote),
            _ => {}
        }
        let mut right = vec![F::Auto, F::Priority];
        let is_vpn = self.p.kind.is_vpn();
        if !is_vpn {
            right.extend([F::Metered, F::Mac, F::With]);
        }
        if !matches!(self.p.kind, PKind::WireGuard { .. }) {
            right.push(F::Ip4);
            if self.p.ipv4.method == IpMethod::Manual {
                right.extend([F::Ip4Address, F::Ip4Gateway]);
            }
        }
        right.push(F::Dns4);
        right.push(F::Ip6);
        if self.p.ipv6.method == IpMethod::Manual {
            right.extend([F::Ip6Address, F::Ip6Gateway]);
        }
        right.push(F::Dns6);
        if !is_vpn {
            right.push(F::Proxy);
            match self.p.proxy {
                Proxy::Auto { .. } => right.push(F::PacUrl),
                Proxy::Manual { .. } => right.extend([F::ProxyHost, F::ProxyPort]),
                Proxy::None => {}
            }
        }
        (left, right)
    }

    pub fn focused(&self) -> Option<F> {
        let (l, r) = self.columns();
        let (c, i) = self.focus;
        if c == 0 {
            l.get(i).copied()
        } else {
            r.get(i).copied()
        }
    }

    fn is_text(&self, f: F) -> bool {
        matches!(self.ctl(f, &network::State::default()), Ctl::Text { .. })
    }

    fn name(f: F) -> (&'static str, &'static str) {
        match f {
            F::Name => ("name", ""),
            F::Ssid => ("network name", "the ssid, as the network calls itself"),
            F::Hidden => ("hidden", "it doesn't say its name: look for it by name"),
            F::Security => ("security", ""),
            F::Password => ("password", "kept by NetworkManager, readable by root only"),
            F::Method => (
                "method",
                "tls asks for a certificate and key instead of a password",
            ),
            F::Inner => ("inner method", ""),
            F::Identity => ("identity", ""),
            F::Anon => (
                "anonymous identity",
                "what the network sees before the tunnel is up",
            ),
            F::EapPassword => ("password", "kept by NetworkManager, readable by root only"),
            F::Ca => ("ca certificate", ""),
            F::ServerName => ("server name", ""),
            F::ClientCert => ("certificate", "a file"),
            F::PrivateKey => ("private key", "a file"),
            F::KeyPassword => ("key password", ""),
            F::WgAddress => ("address", "this end's address in the tunnel"),
            F::WgPort => ("listen port", "empty: any"),
            F::WgPublic => ("public key", "give this one to the other side"),
            F::WgPrivate => ("private key", "empty keeps it; a new tunnel makes one"),
            F::WgPeerKey => ("peer's key", "the other side's public key"),
            F::WgEndpoint => ("endpoint", "host:port"),
            F::WgAllowed => ("allowed ips", "what goes through: 0.0.0.0/0 is everything"),
            F::WgKeepalive => ("keepalive", "seconds; through NAT, 25"),
            F::VpnRemote => ("server", "from the imported file"),
            F::Auto => ("connect by itself", ""),
            F::Priority => ("priority", "higher wins when several are in reach"),
            F::Metered => ("metered", "updates wait on metered networks"),
            F::Mac => ("mac address", ""),
            F::With => ("vpn with it", "comes up whenever this does"),
            F::Ip4 => ("ipv4", ""),
            F::Ip4Address => ("address", "a.b.c.d/prefix, comma separated"),
            F::Ip4Gateway => ("gateway", ""),
            F::Dns4 => ("dns", "comma separated to set your own"),
            F::Ip6 => ("ipv6", ""),
            F::Ip6Address => ("address", "addr/prefix, comma separated"),
            F::Ip6Gateway => ("gateway", ""),
            F::Dns6 => ("dns (ipv6)", ""),
            F::Proxy => ("proxy", ""),
            F::PacUrl => ("pac url", "empty: ask the network (wpad)"),
            F::ProxyHost => ("proxy host", ""),
            F::ProxyPort => ("proxy port", ""),
        }
    }

    fn ctl(&self, f: F, net: &network::State) -> Ctl {
        let text = |placeholder, secret| Ctl::Text { placeholder, secret };
        match f {
            F::Name
            | F::Ssid
            | F::Identity
            | F::Anon
            | F::ServerName
            | F::Ip4Gateway
            | F::Ip6Gateway
            | F::PacUrl
            | F::ProxyHost => text("", false),
            F::Ca => text("~/documents/ca.pem", false),
            F::ClientCert | F::PrivateKey => text("~/documents/me.pem", false),
            F::Ip4Address => text("192.168.1.20/24", false),
            F::Ip6Address => text("fd00::20/64", false),
            F::Dns4 => text("auto", false),
            F::Dns6 => text("auto", false),
            F::ProxyPort => text("8080", false),
            F::WgAddress => text("10.8.0.2/24", false),
            F::WgPort => text("any", false),
            F::WgPeerKey => text("base64, 44 characters", false),
            F::WgEndpoint => text("vpn.example.org:51820", false),
            F::WgAllowed => text("0.0.0.0/0, ::/0", false),
            F::WgKeepalive => text("off", false),
            F::Password | F::EapPassword | F::KeyPassword | F::WgPrivate => text(
                if self.p.uuid.is_empty() {
                    ""
                } else {
                    "•••• unchanged"
                },
                true,
            ),
            F::Hidden => Ctl::Toggle(matches!(self.p.kind, PKind::Wifi { hidden: true, .. })),
            F::Auto => Ctl::Toggle(self.p.autoconnect),
            F::Security => Ctl::Spin(
                SECURITY[match self.security() {
                    Some(WifiSecurity::Open | WifiSecurity::Owe) | None => 0,
                    Some(WifiSecurity::Personal) => 1,
                    Some(WifiSecurity::Wpa3) => 2,
                    Some(WifiSecurity::Enterprise(_)) => 3,
                    Some(WifiSecurity::Wep) => 4,
                }]
                .to_owned(),
            ),
            F::Method => Ctl::Choice(
                vec!["peap", "ttls", "tls"],
                match self.eap().map(|e| e.method) {
                    Some(EapMethod::Ttls) => 1,
                    Some(EapMethod::Tls) => 2,
                    _ => 0,
                },
            ),
            F::Inner => Ctl::Spin(self.eap().map_or("mschapv2".into(), |e| {
                if e.inner.is_empty() {
                    "mschapv2".into()
                } else {
                    e.inner.clone()
                }
            })),
            F::Priority => Ctl::Spin(self.p.priority.to_string()),
            F::Metered => Ctl::Choice(
                vec!["no", "yes", "guess"],
                match self.p.metered {
                    Metered::No => 0,
                    Metered::Yes => 1,
                    Metered::Guess => 2,
                },
            ),
            F::Mac => Ctl::Choice(
                vec!["default", "real", "random", "stable"],
                match self.p.mac {
                    Mac::Default => 0,
                    Mac::Real => 1,
                    Mac::Random => 2,
                    Mac::Stable => 3,
                },
            ),
            F::With => Ctl::Spin(
                self.p
                    .secondaries
                    .first()
                    .and_then(|u| net.profile(u))
                    .map_or("none".into(), |p| p.id.clone()),
            ),
            F::Ip4 => Ctl::Choice(vec!["auto", "manual", "off"], ip_method_index(self.p.ipv4.method)),
            F::Ip6 => Ctl::Choice(vec!["auto", "manual", "off"], ip_method_index(self.p.ipv6.method)),
            F::Proxy => Ctl::Choice(
                vec!["none", "auto", "manual"],
                match self.p.proxy {
                    Proxy::None => 0,
                    Proxy::Auto { .. } => 1,
                    Proxy::Manual { .. } => 2,
                },
            ),
            F::WgPublic => Ctl::Info(net.wireguard_keys.get(&self.p.uuid).cloned().unwrap_or_else(|| {
                if self.p.uuid.is_empty() {
                    "made when saved".into()
                } else {
                    "…".into()
                }
            })),
            F::VpnRemote => Ctl::Info(match &self.p.kind {
                PKind::Vpn { remote, .. } => remote.clone(),
                _ => String::new(),
            }),
        }
    }

    /// h / l (or a click on a spin's arrow) on the focused row.
    fn change(&mut self, d: i32, net: &network::State) {
        let Some(f) = self.focused() else { return };
        let step = |i: usize, n: usize| ((i as i32 + d).rem_euclid(n as i32)) as usize;
        match self.ctl(f, net) {
            Ctl::Choice(v, i) => self.pick(step(i, v.len()), net),
            Ctl::Toggle(on) => self.set_toggle(f, !on),
            Ctl::Spin(_) => match f {
                F::Security => {
                    let now = SECURITY
                        .iter()
                        .position(|s| *s == self.ctl_text(f, net))
                        .unwrap_or(0);
                    self.set_security(step(now, SECURITY.len()));
                }
                F::Inner => {
                    let cur = self.eap().map(|e| e.inner.clone()).unwrap_or_default();
                    let now = INNER.iter().position(|s| *s == cur).unwrap_or(0);
                    if let PKind::Wifi {
                        security: WifiSecurity::Enterprise(e),
                        ..
                    } = &mut self.p.kind
                    {
                        e.inner = INNER[step(now, INNER.len())].into();
                    }
                }
                F::Priority => self.p.priority = (self.p.priority + d).clamp(-999, 999),
                F::With => {
                    let vpns: Vec<String> = net.vpns().map(|p| p.uuid.clone()).collect();
                    let now = self
                        .p
                        .secondaries
                        .first()
                        .and_then(|u| vpns.iter().position(|v| v == u))
                        .map_or(0, |i| i + 1);
                    let next = step(now, vpns.len() + 1);
                    self.p.secondaries = if next == 0 {
                        vec![]
                    } else {
                        vec![vpns[next - 1].clone()]
                    };
                }
                _ => {}
            },
            Ctl::Text { .. } | Ctl::Info(_) => {}
        }
    }

    fn ctl_text(&self, f: F, net: &network::State) -> String {
        match self.ctl(f, net) {
            Ctl::Spin(s) => s,
            _ => String::new(),
        }
    }

    fn set_toggle(&mut self, f: F, on: bool) {
        match f {
            F::Auto => self.p.autoconnect = on,
            F::Hidden => {
                if let PKind::Wifi { hidden, .. } = &mut self.p.kind {
                    *hidden = on;
                }
            }
            _ => {}
        }
    }

    fn set_security(&mut self, i: usize) {
        if let PKind::Wifi { security, .. } = &mut self.p.kind {
            *security = match i {
                0 => WifiSecurity::Open,
                1 => WifiSecurity::Personal,
                2 => WifiSecurity::Wpa3,
                3 => WifiSecurity::Enterprise(Eap {
                    inner: "mschapv2".into(),
                    ..Eap::default()
                }),
                _ => WifiSecurity::Wep,
            };
        }
    }

    /// A choice picked (keys or the mouse) on the focused row.
    fn pick(&mut self, v: usize, net: &network::State) {
        let Some(f) = self.focused() else { return };
        let _ = net;
        let ip = |v: usize| match v {
            1 => IpMethod::Manual,
            2 => IpMethod::Off,
            _ => IpMethod::Auto,
        };
        match f {
            F::Method => {
                if let PKind::Wifi {
                    security: WifiSecurity::Enterprise(e),
                    ..
                } = &mut self.p.kind
                {
                    e.method = match v {
                        1 => EapMethod::Ttls,
                        2 => EapMethod::Tls,
                        _ => EapMethod::Peap,
                    };
                }
            }
            F::Metered => {
                self.p.metered = match v {
                    0 => Metered::No,
                    1 => Metered::Yes,
                    _ => Metered::Guess,
                }
            }
            F::Mac => {
                self.p.mac = match v {
                    1 => Mac::Real,
                    2 => Mac::Random,
                    3 => Mac::Stable,
                    _ => Mac::Default,
                }
            }
            F::Ip4 => self.p.ipv4.method = ip(v),
            F::Ip6 => self.p.ipv6.method = ip(v),
            F::Proxy => {
                self.p.proxy = match v {
                    1 => Proxy::Auto {
                        pac_url: self.text(F::PacUrl).to_owned(),
                    },
                    2 => Proxy::Manual {
                        host: self.text(F::ProxyHost).to_owned(),
                        port: self.text(F::ProxyPort).parse().unwrap_or(8080),
                    },
                    _ => Proxy::None,
                }
            }
            _ => {}
        }
    }

    /// The profile and secrets to save, from the rows. Errors are in words for the page.
    pub fn build(&self) -> Result<(Profile, Secrets), String> {
        let mut p = self.p.clone();
        let mut sec = Secrets::default();
        let t = |f: F| self.text(f).trim().to_owned();
        let opt = |f: F| Some(self.text(f).to_owned()).filter(|s| !s.is_empty());
        p.id = t(F::Name);
        let addresses = |s: &str, what: &str| -> Result<Vec<(String, u32)>, String> {
            list(s)
                .into_iter()
                .map(|a| {
                    let (addr, n) = a.split_once('/').ok_or(format!("{what}: {a} needs a /prefix"))?;
                    let n: u32 = n.parse().map_err(|_| format!("{what}: {n} is not a prefix"))?;
                    Ok((addr.to_owned(), n))
                })
                .collect()
        };
        p.ipv4.dns = list(&t(F::Dns4)).into_iter().filter(|d| d != "auto").collect();
        p.ipv6.dns = list(&t(F::Dns6)).into_iter().filter(|d| d != "auto").collect();
        if p.ipv4.method == IpMethod::Manual && !matches!(p.kind, PKind::WireGuard { .. }) {
            p.ipv4.addresses = addresses(&t(F::Ip4Address), "ipv4")?;
            p.ipv4.gateway = t(F::Ip4Gateway);
            if p.ipv4.addresses.is_empty() {
                return Err("a manual ipv4 needs an address".into());
            }
        }
        if p.ipv6.method == IpMethod::Manual {
            p.ipv6.addresses = addresses(&t(F::Ip6Address), "ipv6")?;
            p.ipv6.gateway = t(F::Ip6Gateway);
            if p.ipv6.addresses.is_empty() {
                return Err("a manual ipv6 needs an address".into());
            }
        }
        match &mut p.proxy {
            Proxy::Auto { pac_url } => *pac_url = t(F::PacUrl),
            Proxy::Manual { host, port } => {
                *host = t(F::ProxyHost);
                *port = t(F::ProxyPort)
                    .parse()
                    .map_err(|_| "the proxy port is a number".to_owned())?;
            }
            Proxy::None => {}
        }
        let new = p.uuid.is_empty();
        match &mut p.kind {
            PKind::Wifi { ssid, security, .. } => {
                // unchanged, it stays as it is: trimming would name another network
                if new || (!t(F::Ssid).is_empty() && t(F::Ssid) != ssid.trim()) {
                    *ssid = t(F::Ssid);
                }
                if ssid.is_empty() {
                    return Err("the network needs its name".into());
                }
                if p.id.is_empty() {
                    p.id = ssid.clone();
                }
                match security {
                    WifiSecurity::Personal | WifiSecurity::Wpa3 | WifiSecurity::Wep => {
                        sec.psk = opt(F::Password);
                        if new && sec.psk.is_none() {
                            return Err("this network needs its password".into());
                        }
                    }
                    WifiSecurity::Enterprise(e) => {
                        e.identity = t(F::Identity);
                        e.anonymous_identity = t(F::Anon);
                        e.ca_cert = expand(&t(F::Ca)).to_string_lossy().into_owned();
                        if t(F::Ca).is_empty() {
                            e.ca_cert.clear();
                        }
                        e.server_name = t(F::ServerName);
                        e.client_cert = if t(F::ClientCert).is_empty() {
                            String::new()
                        } else {
                            expand(&t(F::ClientCert)).to_string_lossy().into_owned()
                        };
                        e.private_key = if t(F::PrivateKey).is_empty() {
                            String::new()
                        } else {
                            expand(&t(F::PrivateKey)).to_string_lossy().into_owned()
                        };
                        if e.identity.is_empty() {
                            return Err("802.1x needs an identity".into());
                        }
                        sec.eap_password = opt(F::EapPassword);
                        sec.private_key_password = opt(F::KeyPassword);
                    }
                    WifiSecurity::Open | WifiSecurity::Owe => {}
                }
            }
            PKind::WireGuard {
                listen_port, peers, ..
            } => {
                p.ipv4.method = IpMethod::Manual;
                p.ipv4.addresses = addresses(&t(F::WgAddress), "address")?;
                *listen_port = if t(F::WgPort).is_empty() {
                    0
                } else {
                    t(F::WgPort)
                        .parse()
                        .map_err(|_| "the listen port is a number".to_owned())?
                };
                if p.interface.is_empty() {
                    p.interface =
                        p.id.chars()
                            .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
                            .take(15)
                            .collect();
                }
                let peer = WgPeer {
                    public_key: t(F::WgPeerKey),
                    endpoint: t(F::WgEndpoint),
                    allowed_ips: list(&t(F::WgAllowed)),
                    keepalive: if t(F::WgKeepalive).is_empty() {
                        0
                    } else {
                        t(F::WgKeepalive)
                            .parse()
                            .map_err(|_| "keepalive is seconds".to_owned())?
                    },
                };
                if peers.is_empty() {
                    peers.push(peer);
                } else {
                    peers[0] = peer;
                }
                sec.wireguard_private_key = opt(F::WgPrivate);
            }
            _ => {}
        }
        if p.id.is_empty() {
            return Err("the connection needs a name".into());
        }
        Ok((p, sec))
    }

    fn view<'a>(&'a self, ley: &'a Ley) -> Element<'a, LeyMsg> {
        let (left, right) = self.columns();
        let column_of = |c: u8, rows: Vec<F>, head: &'static str| -> Element<'a, LeyMsg> {
            let mut col = Column::new().width(Length::FillPortion(1));
            col = col.push(text(Role::Body, head).ink(Ink::Foam));
            let mut section_gap = false;
            for (i, f) in rows.into_iter().enumerate() {
                if c == 1 && f == F::Ip4 && !section_gap {
                    col =
                        col.push(container(text(Role::Body, "addresses").ink(Ink::Foam)).padding([12., 0.]));
                    section_gap = true;
                }
                col = col.push(self.row_view(ley, c, i, f));
            }
            col.into()
        };
        let sign_in = match &self.p.kind {
            PKind::WireGuard { .. } => "tunnel",
            PKind::Vpn { .. } => "vpn",
            PKind::Ethernet => "wired",
            _ => "sign-in",
        };
        let foot = row![
            InkButton::new("save and connect enter")
                .gold()
                .on_press(LeyMsg::Act('\n')),
            InkButton::new("save ctrl s")
                .ink(Ink::HighlightHigh)
                .on_press(LeyMsg::Act('S')),
            InkButton::new("cancel esc")
                .ink(Ink::HighlightHigh)
                .on_press(LeyMsg::Act('\u{1b}')),
            Space::new().width(Length::Fill),
            caption("tab: the other column · h l: change · enter: type").ink(Ink::InkMuted),
        ]
        .spacing(8.)
        .align_y(Alignment::Center);
        column![
            crate::panels::common::sides(
                vec![
                    (column_of(0, left, sign_in), 1),
                    (column_of(1, right, "connection"), 1),
                ],
                40.,
            ),
            container(foot).padding([16., 0.]),
        ]
        .into()
    }

    fn row_view<'a>(&'a self, ley: &'a Ley, c: u8, i: usize, f: F) -> Element<'a, LeyMsg> {
        let selected = self.focus == (c, i);
        let (name, mut desc) = Editor::name(f);
        let mut desc_ink = Ink::Subtle;
        let embedded = self.eap().is_some_and(|e| e.ca_embedded);
        if f == F::Ca && embedded && self.text(F::Ca).is_empty() {
            desc = "one is stored with the connection and stays";
        } else if f == F::Ca && self.text(F::Ca).trim().is_empty() {
            desc = "without one, anyone can pretend to be this network";
            desc_ink = Ink::Gold;
        }
        let typing = ley.typing == Some(Typing::Editor(f));
        let ctl: Element<'a, LeyMsg> = match self.ctl(f, &ley.net) {
            Ctl::Choice(v, sel) => segmented(v, sel, move |x| LeyMsg::EdPick(c, i, x)),
            Ctl::Spin(s) => spin(s, 10, move |d| LeyMsg::EdStep(c, i, d)),
            Ctl::Toggle(on) => segmented(["off", "on"], usize::from(on), move |_| LeyMsg::EdStep(c, i, 1)),
            Ctl::Info(s) => text(Role::Body, s).ink(Ink::Foam).truncate().into(),
            Ctl::Text { placeholder, secret } => {
                let mut t = TextInput::new(self.text(f))
                    .boxed()
                    .placeholder(placeholder)
                    .show_focus(typing)
                    .on_input(|s| LeyMsg::Input(s.into()))
                    .on_submit(LeyMsg::Submit)
                    .width(Length::Fixed(CH * 34.));
                if typing {
                    t = t.id(FIELD_ID);
                }
                if secret {
                    t = t.secret();
                }
                let field: Element<'a, LeyMsg> = t.into();
                if typing {
                    field
                } else {
                    // a click starts typing in it
                    mouse_area(field).on_press(LeyMsg::EdFocus(c, i)).into()
                }
            }
        };
        let mut left = Column::new()
            .spacing(2.)
            .width(Length::Fill)
            .push(text(Role::Body, name).ink(Ink::Text));
        if !desc.is_empty() {
            left = left.push(caption(desc).ink(desc_ink).wrap().width(Length::Fill));
        }
        let r = row![left, ctl].spacing(16.).align_y(Alignment::Center);
        let band = deco(r).width(Length::Fill).padding([8., 8.]).under(move |rd, b| {
            if selected {
                draw::rect(rd, b, Ink::Overlay);
            }
            draw::hline(rd, b.x, b.y, b.width, Ink::InkHairline);
        });
        haiiro_iced::card((c, i), band)
            .on_press(LeyMsg::EdFocus(c, i))
            .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn ssh_goes_to_the_magicdns_name_of_another_online_machine() {
        let peer = |id: &str, name: &str, dns: &str, online: bool| tailscale::Peer {
            id: id.into(),
            name: name.into(),
            dns_name: dns.into(),
            online,
            ..Default::default()
        };
        let ley = Ley {
            ts: Arc::new(tailscale::State {
                me: Some(peer("n1", "laptop", "laptop.tail1.ts.net.", true)),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(
            ley.ssh_target(&peer("n2", "universe", "universe.tail1.ts.net.", true)),
            Ok("universe.tail1.ts.net".into())
        );
        assert_eq!(ley.ssh_target(&peer("n3", "nas", "", true)), Ok("nas".into()));
        assert!(
            ley.ssh_target(&peer("n4", "-oProxyCommand=touch$IFS/tmp/x", "", true))
                .is_err(),
            "a peer-chosen name that ssh would read as an option is refused"
        );
        assert!(
            ley.ssh_target(&peer("n2", "universe", "universe.tail1.ts.net.", false))
                .is_err()
        );
        assert!(
            ley.ssh_target(&peer("n1", "laptop", "laptop.tail1.ts.net.", true))
                .is_err()
        );
    }

    #[test]
    fn bands_and_channels() {
        assert_eq!(band(2412), ("2.4 GHz", 1));
        assert_eq!(band(5220), ("5 GHz", 44));
        assert_eq!(band(5975), ("6 GHz", 5));
        assert_eq!(band(5935), ("6 GHz", 0));
        assert_eq!(band(0), ("", 0));
    }

    #[test]
    fn security_in_words() {
        assert_eq!(security_words("802.1X"), "wpa2 enterprise");
        assert_eq!(security_words(""), "open");
        assert_eq!(security_words("WPA3"), "wpa3");
    }

    #[test]
    fn qr_of_a_network() {
        let text = wifi_qr("home-5g", &WifiSecurity::Personal, Some("moonlake-21l"), false).unwrap();
        let (m, w) = qr(&text).unwrap();
        assert_eq!(m.len(), w * w);
        // the finder pattern's corner is dark
        assert!(m[0]);
    }

    #[test]
    fn editor_rows_follow_the_security() {
        let mut e = Editor::new_wifi("eduroam".into(), false);
        let (l, _) = e.columns();
        assert!(l.contains(&F::Password));
        e = e.enterprise();
        let (l, r) = e.columns();
        assert!(l.contains(&F::Identity) && l.contains(&F::Ca) && l.contains(&F::EapPassword));
        assert!(!l.contains(&F::Password));
        assert!(r.contains(&F::Metered) && r.contains(&F::Ip4));
        assert!(!r.contains(&F::Ip4Address));
        let wg = Editor::new_wireguard();
        let (l, r) = wg.columns();
        assert!(l.contains(&F::WgPeerKey));
        assert!(!r.contains(&F::Metered) && !r.contains(&F::Ip4));
    }

    #[test]
    fn editor_builds_a_profile() {
        let mut e = Editor::new_wifi(String::new(), true);
        *e.text_mut(F::Ssid).0 = "attic-guest".into();
        let err = e.build().unwrap_err();
        assert!(err.contains("password"), "{err}");
        *e.text_mut(F::Password).0 = "moonlake-21l".into();
        e.p.ipv4.method = IpMethod::Manual;
        *e.text_mut(F::Ip4Address).0 = "192.168.1.20".into();
        assert!(e.build().unwrap_err().contains("prefix"));
        *e.text_mut(F::Ip4Address).0 = "192.168.1.20/24".into();
        *e.text_mut(F::Dns4).0 = "1.1.1.1, 9.9.9.9".into();
        let (p, s) = e.build().unwrap();
        assert_eq!(p.id, "attic-guest");
        assert_eq!(p.ipv4.addresses, vec![("192.168.1.20".to_owned(), 24)]);
        assert_eq!(p.ipv4.dns, vec!["1.1.1.1".to_owned(), "9.9.9.9".to_owned()]);
        assert_eq!(s.psk.as_deref(), Some("moonlake-21l"));
        assert!(matches!(p.kind, PKind::Wifi { hidden: true, .. }));
    }

    #[test]
    fn editor_changes_choices() {
        let net = network::State::default();
        let mut e = Editor::new_wifi("x".into(), false);
        let (l, _) = e.columns();
        e.focus = (0, l.iter().position(|f| *f == F::Security).unwrap());
        e.change(1, &net);
        assert!(matches!(e.security(), Some(WifiSecurity::Wpa3)));
        e.change(1, &net);
        assert!(e.eap().is_some());
        let (_, r) = e.columns();
        e.focus = (1, r.iter().position(|f| *f == F::Ip4).unwrap());
        e.change(1, &net);
        assert_eq!(e.p.ipv4.method, IpMethod::Manual);
        assert!(e.columns().1.contains(&F::Ip4Address));
    }

    #[test]
    fn a_wireguard_tunnel_builds() {
        let mut e = Editor::new_wireguard();
        *e.text_mut(F::WgAddress).0 = "10.8.0.2/24".into();
        *e.text_mut(F::WgPeerKey).0 = "k".repeat(43) + "=";
        *e.text_mut(F::WgEndpoint).0 = "vpn.example.org:51820".into();
        let (p, s) = e.build().unwrap();
        let PKind::WireGuard { peers, .. } = &p.kind else {
            panic!()
        };
        assert_eq!(
            peers[0].allowed_ips,
            vec!["0.0.0.0/0".to_owned(), "::/0".to_owned()]
        );
        assert_eq!(peers[0].keepalive, 25);
        assert_eq!(p.interface, "wg0");
        assert!(s.wireguard_private_key.is_none());
    }

    #[test]
    fn forget_needs_d_twice() {
        let mut l = Ley::default();
        let later = |l: &mut Ley| {
            l.confirm_at = l
                .confirm_at
                .map(|t| t - crate::core::arm::DELAY - Duration::from_millis(100));
        };
        assert!(!l.arm("u1", "home"));
        assert!(!l.arm("u1", "home"), "at once: nobody has read it");
        assert_eq!(l.confirm.as_deref(), Some("u1"), "still armed");
        later(&mut l);
        assert!(!l.arm("u2", "work"), "another one starts over");
        later(&mut l);
        assert!(l.arm("u2", "work"));
        assert!(!l.arm("u2", "work"));
    }

    fn said(page: LeyPage, ley: &Ley) -> Vec<String> {
        let size = iced::Size::new(1400., 900.);
        haiiro_iced::testing::held(
            size,
            || ley.view(page, false, PadKind::default()),
            || ley.view(page, false, PadKind::default()),
        )
        .into_iter()
        .flat_map(|(was, _)| was)
        .map(|m| format!("{m:?}"))
        .collect()
    }

    fn tunnel(uuid: &str, name: &str, active: bool) -> Profile {
        Profile {
            uuid: uuid.into(),
            id: name.into(),
            kind: PKind::Vpn {
                service: "org.freedesktop.NetworkManager.openvpn".into(),
                remote: String::new(),
            },
            active,
            ..Profile::default()
        }
    }

    fn ap(ssid: &str, strength: u8, active: bool) -> network::AccessPoint {
        network::AccessPoint {
            ssid: ssid.into(),
            strength,
            active,
            ..Default::default()
        }
    }

    fn nearby(aps: Vec<network::AccessPoint>) -> Arc<network::State> {
        Arc::new(network::State {
            wifi_enabled: true,
            wifi_status: WifiStatus::Connected,
            access_points: aps,
            ..Default::default()
        })
    }

    #[test]
    fn the_switch_of_a_row_names_its_row() {
        let ley = Ley {
            net: Arc::new(network::State {
                profiles: vec![tunnel("u-work", "work", false), tunnel("u-lab", "lab", true)],
                ..Default::default()
            }),
            ts: Arc::new(tailscale::State {
                status: Status::Ready,
                me: Some(tailscale::Peer {
                    id: "n1".into(),
                    name: "laptop".into(),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Ley::default()
        };
        let said = said(LeyPage::Vpn, &ley);
        for uuid in ["u-work", "u-lab"] {
            assert!(
                said.iter().any(|m| !m.starts_with("Click") && m.contains(uuid)),
                "{uuid} has no switch of its own: {said:?}"
            );
        }
        for key in ["Act('\\n')", "Act('u')", "Act('l')"] {
            assert!(
                !said.iter().any(|m| m == key),
                "{key} goes to the cursor's row: {said:?}"
            );
        }
    }

    #[test]
    fn the_buttons_of_the_network_in_use_name_it() {
        let ley = Ley {
            net: nearby(vec![ap("Home", 80, true), ap("Cafe", 40, false)]),
            rows: [1, 0, 0, 0, 0],
            ..Ley::default()
        };
        let said = said(LeyPage::Wifi, &ley);
        for key in ["Act('e')", "Act('s')", "Act('d')", "Act('D')", "Act('w')"] {
            assert!(
                !said.iter().any(|m| m == key),
                "{key} goes to the cursor's row: {said:?}"
            );
        }
        assert!(
            said.iter().any(|m| m.contains("Home") && m.contains("'D'")),
            "{said:?}"
        );
    }

    #[test]
    fn the_cursor_stays_with_its_network_when_the_list_is_sorted_again() {
        let mut l = Ley {
            net: nearby(vec![ap("Home", 80, false), ap("Cafe", 40, false)]),
            rows: [1, 0, 0, 0, 0],
            ..Ley::default()
        };
        let sorted = nearby(vec![ap("Cafe", 90, false), ap("Home", 80, false)]);
        let _ = l.update(Some(LeyPage::Wifi), LeyMsg::Net(sorted));
        assert_eq!(l.row(LeyPage::Wifi), 0, "still on Cafe");
    }

    #[test]
    fn an_armed_forget_ends_with_its_words_and_with_time() {
        let mut l = Ley::default();
        let age = |l: &mut Ley, by: Duration| l.confirm_at = l.confirm_at.map(|t| t - by);
        let read = crate::core::arm::DELAY + Duration::from_millis(100);
        assert!(!l.arm("u1", "home"));
        l.say("something else", Ink::Love);
        age(&mut l, read);
        assert!(!l.arm("u1", "home"), "its question was replaced");
        age(&mut l, Duration::from_secs(60));
        assert!(!l.arm("u1", "home"), "a minute later");
        age(&mut l, read);
        assert!(l.arm("u1", "home"));
    }

    #[test]
    fn another_save_leaves_a_new_editor_open() {
        let mut l = Ley {
            editor: Some(Editor::new_wireguard()),
            ..Ley::default()
        };
        let imported = network::State {
            saved: Some("u-imported".into()),
            ..Default::default()
        };
        let _ = l.update(Some(LeyPage::Vpn), LeyMsg::Net(Arc::new(imported)));
        assert!(l.editor.is_some());
        // its own save does close it
        l.editor.as_mut().unwrap().sent = Some("u-new".into());
        let own = network::State {
            saved: Some("u-new".into()),
            ..Default::default()
        };
        let _ = l.update(Some(LeyPage::Vpn), LeyMsg::Net(Arc::new(own)));
        assert!(l.editor.is_none() && l.typing.is_none());
    }

    #[test]
    fn only_a_web_address_is_a_login_link() {
        assert!(login_link("https://login.tailscale.com/a/1").is_some());
        for bad in [
            "file:///etc/passwd",
            "-a",
            "http://x",
            "https://",
            "javascript:alert(1)",
        ] {
            assert!(login_link(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn hidden_characters_of_a_name_are_shown_as_marks() {
        assert_eq!(clean("Home"), "Home");
        assert_eq!(clean("Home\u{200b}"), "Home·");
        assert_eq!(clean("a\u{202e}b\nc"), "a·b·c");
        assert!(clean(&"x".repeat(500)).chars().count() <= 65);
    }

    #[test]
    fn rail_meta() {
        let l = Ley {
            net: Arc::new(network::State {
                network_name: "home-5g".into(),
                wifi_enabled: true,
                ..Default::default()
            }),
            ..Ley::default()
        };
        assert_eq!(l.meta("network"), "home-5g");
        assert_eq!(l.meta("ethernet"), "no cable");
        assert_eq!(l.meta("saved"), "0");
    }
}
