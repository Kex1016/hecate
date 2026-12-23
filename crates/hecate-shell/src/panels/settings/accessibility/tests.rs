use std::sync::Arc;

use super::*;
use crate::config::schema::Config;
use crate::panels::settings::hecate;
use crate::panels::settings::source::Nix;

/// The page of a panel whose hecate settings live in a folder of their own.
struct Fixture {
    ctx: Ctx,
    p: Settings,
    dir: std::path::PathBuf,
}

impl Fixture {
    fn new(name: &str) -> Fixture {
        let dir = std::env::temp_dir().join(format!("hecate-a11y-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let ctx = Ctx::new(Arc::new(Config::default()));
        let mut p = Settings::new(ctx.config.clone());
        let _ = p.set_open(true, &ctx);
        p.is_hecate = true;
        p.home = false;
        p.hecate = hecate::Settings::new(dir.clone());
        p.hecate.load();
        p.hecate.effective = json!({ "accessibility": { "zoom": { "enable": false, "level": 2.0 } } });
        let _ = p.select(PAGE.id, &ctx);
        Fixture { ctx, p, dir }
    }

    fn row(&self, key: &str) -> Setting {
        let columns = self.p.columns();
        let found = super::super::items::walk(&columns)
            .into_iter()
            .find(|s| s.id == format!("hecate:{key}"));
        found.unwrap().clone()
    }

    fn on(&self, key: &str) -> bool {
        match self.row(key).ctl {
            Control::Toggle { on, .. } => on,
            other => panic!("{other:?}"),
        }
    }

    fn words(&self, key: &str) -> String {
        match self.row(key).ctl {
            Control::Spin { text } => text,
            other => panic!("{other:?}"),
        }
    }

    fn step(&mut self, key: &str, by: i32) {
        let _ = self.p.step(&format!("hecate:{key}"), 0, by, &self.ctx);
        self.p.is_hecate = true;
    }

    fn toggle(&mut self, key: &str) {
        let _ = self.p.toggle(&format!("hecate:{key}"), &self.ctx);
        self.p.is_hecate = true;
    }

    /// `x` on a row.
    fn back(&mut self, key: &str) {
        let Some(Op::Slot(back)) = self.row(key).reset else {
            panic!("{key} wasn't changed");
        };
        let _ = self.p.use_slot_row(&back, Use::Press(0), &self.ctx);
    }

    /// The zoom changed by its keys.
    fn live(&mut self, level: Option<f64>) {
        self.p.slots.accessibility.live = level;
    }

    fn edit(&self, key: &str) -> Option<serde_json::Value> {
        self.p.hecate.edits.get(key).cloned()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn the_page_is_in_the_rail_and_the_search_finds_its_rows() {
    let f = Fixture::new("search");
    assert_eq!(f.p.current_page().id, "accessibility");
    assert_eq!(COUNT, super::super::items::walk(&f.p.columns()).len());
    assert_eq!(State::ENTRIES[0].1, "screen zoom");
    assert!(State::ENTRIES.contains(&(
        "pointing",
        "mouse keys",
        "The number pad moves the pointer and clicks."
    )));
}

#[test]
fn the_zoom_rows_show_the_live_zoom() {
    let mut f = Fixture::new("live");
    assert!(!f.on(ENABLE));
    assert_eq!(f.words(LEVEL), "2x");
    f.live(Some(3.5));
    assert!(f.on(ENABLE), "turned on with its key");
    assert_eq!(f.words(LEVEL), "3.5x");
    f.toggle(ENABLE);
    assert!(!f.on(ENABLE));
    assert_eq!(f.edit(ENABLE), None, "off is what the config said all along");
}

#[test]
fn turning_the_zoom_on_and_stepping_it_is_kept() {
    let mut f = Fixture::new("kept");
    f.toggle(ENABLE);
    assert!(f.on(ENABLE));
    assert_eq!(f.edit(ENABLE), Some(json!(true)));
    f.step(LEVEL, 1);
    assert_eq!(f.words(LEVEL), "2.5x");
    assert_eq!(f.edit(LEVEL), Some(json!(2.5)));
    for _ in 0..20 {
        f.step(LEVEL, 1);
    }
    assert_eq!(f.words(LEVEL), "8x");
    let toml = std::fs::read_to_string(f.dir.join("shell.toml")).unwrap();
    assert!(
        toml.contains("[accessibility.zoom]\nenable = true\nlevel = 8\n"),
        "{toml}"
    );
}

#[test]
fn rows_of_something_that_is_off_are_off_too() {
    let mut f = Fixture::new("needed");
    for (key, needs) in [(SLOW_MS, SLOW), (BOUNCE_MS, BOUNCE), (SPEED, MOUSE)] {
        assert!(!f.row(key).enabled, "{key}");
        f.toggle(needs);
        assert!(f.row(key).enabled, "{key}");
    }
    assert!(!f.row(STRENGTH).enabled);
    f.step(FILTER, 1);
    assert!(f.row(STRENGTH).enabled);
    assert_eq!(f.words(STRENGTH), "100%");
    f.step(STRENGTH, -1);
    assert_eq!(f.edit(STRENGTH), Some(json!(0.9)));
}

#[test]
fn a_filter_is_stepped_through_and_stops_at_the_ends() {
    let mut f = Fixture::new("filter");
    f.step(FILTER, -1);
    assert_eq!(f.words(FILTER), "none");
    for name in &FILTERS[1..] {
        f.step(FILTER, 1);
        assert_eq!(f.words(FILTER), *name);
        assert_eq!(f.edit(FILTER), Some(json!(name)));
    }
    f.step(FILTER, 1);
    assert_eq!(f.words(FILTER), "inverted");
}

#[test]
fn the_keys_beside_the_rows_are_the_ones_bound() {
    let bind = |key: &str, action: serde_json::Value| hecate_ipc::Bind {
        key: key.into(),
        source: "base".into(),
        action,
        description: None,
    };
    let keys = Keys::of(&[
        bind("Mod+Alt+WheelScrollUp", json!({ "action": "zoom_in" })),
        bind(
            "Mod+Alt+equal",
            json!({ "action": "zoom_in", "allow_when_locked": true }),
        ),
        bind("Mod+F9", json!("toggle_zoom")),
    ]);
    assert_eq!(keys.toggle.as_deref(), Some("Mod+F9"));
    assert_eq!(keys.zoom_in.as_deref(), Some("Mod+Alt+="));
    assert_eq!(keys.zoom_out, None, "unbound");
}

#[test]
fn rows_say_what_comes_from_nix_and_x_takes_a_change_back() {
    let mut f = Fixture::new("nix");
    f.p.hecate.nix = Nix::of("[accessibility.zoom]\nenable = true\nlevel = 3.0\n");
    f.p.hecate.effective = json!({ "accessibility": { "zoom": { "enable": true, "level": 3.0 } } });
    f.live(Some(3.));
    assert_eq!(f.row(MOUSE).mark, None);
    assert_eq!(f.row(ENABLE).mark, Some(Mark::Nix));
    assert_eq!(f.row(LEVEL).mark, Some(Mark::Nix));
    assert_eq!(f.row(LEVEL).reset, None);

    f.step(LEVEL, 1);
    f.toggle(ENABLE);
    for key in [ENABLE, LEVEL] {
        assert_eq!(f.row(key).mark, Some(Mark::Yours), "{key}");
    }
    f.back(LEVEL);
    assert_eq!(f.edit(LEVEL), None);
    assert!(!f.on(ENABLE), "the zoom stays off");
    f.back(ENABLE);
    assert_eq!(f.edit(ENABLE), None);
    assert!(f.on(ENABLE), "on again, as Nix has it");
    assert_eq!(f.words(LEVEL), "3x");

    f.step(LEVEL, 1);
    assert_eq!(f.words(LEVEL), "3.5x");
    f.back(LEVEL);
    assert_eq!(f.words(LEVEL), "3x", "the live zoom goes back too");
}

#[test]
fn a_row_only_nix_can_change_names_its_option() {
    let mut f = Fixture::new("nix-only");
    f.p.hecate.nix = Nix::after("[accessibility.mouse_keys]\nenable = true\n");
    f.p.hecate.effective = json!({ "accessibility": { "mouse_keys": { "enable": true } } });
    let row = f.row(MOUSE);
    assert_eq!(row.option.as_deref(), Some("extraConfigFiles"));
    assert!(!row.enabled && row.focusable());
    assert_eq!(f.row(ENABLE).option, None);
}

/// What the page writes is what hecate reads.
#[test]
fn hecate_has_every_key_the_page_writes() {
    let source = include_str!("../../../../../hecate/src/config/accessibility.rs");
    let page = COLUMNS.iter().flat_map(|c| c.iter());
    for item in page {
        if let Item::Row(row) = item
            && let super::super::model::Src::Hecate(key, _) = row.src
        {
            let field = key.rsplit('.').next().unwrap();
            assert!(source.contains(&format!("pub {field}: ")), "{key}");
        }
    }
}
