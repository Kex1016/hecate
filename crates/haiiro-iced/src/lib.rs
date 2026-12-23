//! haiiro, CakeOS's design system, as an [iced](https://iced.rs) component kit for the native
//! hecate shell. See the README for the parts and how to use them.

pub use iced;

pub mod blobs;
pub mod button;
pub mod chip;
pub mod choice;
pub mod deco;
pub mod dither;
pub mod draw;
pub mod edit;
pub mod focus;
pub mod fonts;
pub mod frame;
pub mod free;
pub mod gpu;
pub mod held;
pub mod input;
pub mod list;
pub mod overlay;
pub mod pad;
pub mod pixel;
pub mod pixelate;
pub mod press;
pub mod prompt;
pub mod shell;
pub mod slider;
pub mod table;
#[cfg(test)]
mod testing;
pub mod text;
pub mod tokens;
pub mod typed;

pub use blobs::{Blobs, blobs};
pub use button::{InkButton, button_row, ink_block};
pub use chip::{Status, Toggle, badge, chip, keycap, status_badge};
pub use choice::{Choice, Select, segmented, spin, tab_bar};
pub use deco::{Deco, deco};
pub use dither::{Checker, Dith, checker, dith, veil};
pub use edit::Filter;
pub use frame::{Frame, frame, hint};
pub use free::{FreeWidget, free_art};
pub use input::{TextArea, TextInput, area_with_meta, field_with_note};
pub use list::{ListRow, StageState, hr, list, scroll, stage_list};
pub use overlay::{
    Toast, Urgency, done_toast, modal, modal_frame, permission_toast, tip, toast_stack, with_tip,
};
pub use pixel::{Glyph, PixelArt, cells, pixel_art};
pub use pixelate::{Phase, Pixelate};
pub use press::{Press, Ring, press};
pub use prompt::PromptLine;
pub use shell::{Day, Osd, SettingRow, Ws, bar, osd, transport};
pub use slider::{Job, Slider, level, progress, progress_stack, slider_row};
pub use table::{Col, DataTable, col, pager};
pub use text::{Line, Seg, body, caption, display, free, label, plain, rich, rich_role, seg, text};
pub use tokens::{Ink, Role};
pub use typed::Typed;

/// The iced theme the kit's stock widgets (scrollables, containers) are drawn with: haiiro's
/// palette with base as the background.
pub fn theme() -> iced::Theme {
    use tokens::Ink as I;
    iced::Theme::custom(
        "haiiro".to_string(),
        iced::theme::Palette {
            background: I::Base.color(),
            text: I::Text.color(),
            primary: I::Pine.color(),
            success: I::Foam.color(),
            warning: I::Gold.color(),
            danger: I::Love.color(),
        },
    )
}

/// Adds the haiiro fonts, the default face (IBM VGA at 16px) and the theme to an iced
/// application.
pub fn app<P: iced::Program + 'static>(mut application: iced::Application<P>) -> iced::Application<P> {
    gpu::prefer_vulkan();
    for font in fonts::files().fonts {
        application = application.font(font);
    }
    application.default_font(fonts::MONO)
}
