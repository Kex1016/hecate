//! `[accessibility]`: screen zoom, colour filters and the key helpers. All of it is off until
//! turned on, and works on the lock and login screens too.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// How far in and out the zoom goes. Nothing between 1 and the lower one: that close to full
/// size it only blurs what it is meant to show.
pub const ZOOM_LEVELS: std::ops::RangeInclusive<f64> = 1.5..=8.;
/// How long a key helper may wait: more would look like a broken keyboard.
const MAX_DELAY_MS: u32 = 2000;

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Accessibility {
    pub zoom: ScreenZoom,
    pub color_filter: ColorFilter,
    pub sticky_keys: StickyKeys,
    pub slow_keys: SlowKeys,
    pub bounce_keys: BounceKeys,
    pub mouse_keys: MouseKeys,
}

/// The whole screen, larger. `toggle_zoom`, `zoom_in` and `zoom_out` change it until the next
/// start or the next change here.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct ScreenZoom {
    pub enable: bool,
    /// How much larger, 1.5 to 8.
    pub level: f64,
    pub follow: ZoomFollow,
}

impl Default for ScreenZoom {
    fn default() -> Self {
        ScreenZoom {
            enable: false,
            level: 2.,
            follow: ZoomFollow::default(),
        }
    }
}

impl ScreenZoom {
    pub fn level(&self) -> f64 {
        clamp_level(self.level)
    }
}

pub fn clamp_level(level: f64) -> f64 {
    if level.is_finite() {
        level.clamp(*ZOOM_LEVELS.start(), *ZOOM_LEVELS.end())
    } else {
        *ZOOM_LEVELS.start()
    }
}

/// What the zoomed view moves with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ZoomFollow {
    Pointer,
    /// The text cursor of what is typed into and the window that gets the focus as well.
    #[default]
    PointerAndTyping,
}

/// Colours changed on every screen, last of all: screenshots keep the true ones.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct ColorFilter {
    pub kind: FilterKind,
    /// 0 (the true colours) to 1.
    pub strength: f64,
}

impl Default for ColorFilter {
    fn default() -> Self {
        ColorFilter {
            kind: FilterKind::None,
            strength: 1.,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FilterKind {
    #[default]
    None,
    /// For eyes that miss red.
    Protanopia,
    /// For eyes that miss green.
    Deuteranopia,
    /// For eyes that miss blue.
    Tritanopia,
    Grey,
    Inverted,
}

/// A modifier pressed alone stays down for the next key; pressed twice it stays down until it is
/// pressed again.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct StickyKeys {
    pub enable: bool,
}

/// A key counts once it has been held for `delay_ms`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct SlowKeys {
    pub enable: bool,
    /// At most 2000.
    pub delay_ms: u32,
}

impl Default for SlowKeys {
    fn default() -> Self {
        SlowKeys {
            enable: false,
            delay_ms: 300,
        }
    }
}

impl SlowKeys {
    /// How long to hold a key; None when a press counts at once.
    pub fn delay(&self) -> Option<std::time::Duration> {
        delay(self.enable, self.delay_ms)
    }
}

/// The same key pressed again within `delay_ms` of being let go is dropped.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct BounceKeys {
    pub enable: bool,
    /// At most 2000.
    pub delay_ms: u32,
}

impl Default for BounceKeys {
    fn default() -> Self {
        BounceKeys {
            enable: false,
            delay_ms: 300,
        }
    }
}

impl BounceKeys {
    /// How soon is too soon; None when no press is dropped.
    pub fn delay(&self) -> Option<std::time::Duration> {
        delay(self.enable, self.delay_ms)
    }
}

fn delay(enable: bool, ms: u32) -> Option<std::time::Duration> {
    (enable && ms > 0).then(|| std::time::Duration::from_millis(ms.min(MAX_DELAY_MS) as u64))
}

/// The number pad moves the pointer and clicks while Num Lock is off.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct MouseKeys {
    pub enable: bool,
    pub speed: MouseKeysSpeed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MouseKeysSpeed {
    Slow,
    #[default]
    Normal,
    Fast,
}
