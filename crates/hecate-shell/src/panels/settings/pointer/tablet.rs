//! Settings › tablet and touchscreen: which screen each one covers, and its calibration.

use haiiro_iced::Ink;
use haiiro_iced::iced::Task;
use serde_json::{Value, json};

use super::super::Settings;
use super::super::hecate;
use super::super::items::{Column, Entry, fmt_num, json_num};
use super::super::slot::{Slot, Use};
use super::devices::{self, Device, Kind};
use super::edit;
use crate::core::panel::Ctx;

const COVERS: &str = "map_to_output";
const MATRIX: &str = "calibration_matrix";
const LEFT: &str = "left_handed";

/// libinput's calibration matrix: two rows of three.
type Matrix = [f64; 6];

const TURNS: [(&str, Matrix); 4] = [
    ("normal", [1., 0., 0., 0., 1., 0.]),
    ("90°", [0., -1., 1., 1., 0., 0.]),
    ("180°", [-1., 0., 1., 0., -1., 1.]),
    ("270°", [0., 1., 0., -1., 0., 1.]),
];

/// The turn, then left and right swapped.
fn matrix_of(turn: usize, mirrored: bool) -> Matrix {
    let [a, b, c, d, e, f] = TURNS[turn.min(TURNS.len() - 1)].1;
    if mirrored {
        [-a, -b, 1. - c, d, e, f]
    } else {
        [a, b, c, d, e, f]
    }
}

/// The turn and mirroring a matrix is, unless it is a calibration of its own.
fn preset(m: &Matrix) -> Option<(usize, bool)> {
    (0..TURNS.len())
        .flat_map(|t| [(t, false), (t, true)])
        .find(|(t, mirrored)| {
            matrix_of(*t, *mirrored)
                .iter()
                .zip(m)
                .all(|(a, b)| (a - b).abs() < 1e-4)
        })
}

fn parse(text: &str) -> Option<Matrix> {
    let all: Vec<f64> = text
        .split([' ', ','])
        .filter(|p| !p.is_empty())
        .map(str::parse)
        .collect::<Result<_, _>>()
        .ok()?;
    let m: Matrix = all.try_into().ok()?;
    m.iter().all(|v| v.is_finite() && v.abs() <= 100.0).then_some(m)
}

fn shown(m: &Matrix) -> String {
    m.iter().map(|v| fmt_num(*v)).collect::<Vec<_>>().join(" ")
}

fn kind_section(kind: Kind) -> &'static str {
    if kind == Kind::Tablet {
        "type:tablet"
    } else {
        "type:touch"
    }
}

fn path(device: &Device, key: &str) -> String {
    format!("input.{}.{key}", hecate::segment(&device.name))
}

/// Where a device's value comes from, first set wins.
fn chain(device: &Device, key: &str) -> [String; 3] {
    [
        path(device, key),
        format!("input.{}.{key}", kind_section(device.kind)),
        format!("input.*.{key}"),
    ]
}

fn value(settings: &Settings, device: &Device, key: &str) -> Value {
    edit::first(settings, &chain(device, key), Value::Null)
}

fn matrix(settings: &Settings, device: &Device) -> Matrix {
    value(settings, device, MATRIX)
        .as_array()
        .and_then(|a| {
            let all: Vec<f64> = a.iter().filter_map(Value::as_f64).collect();
            Matrix::try_from(all).ok()
        })
        .unwrap_or(TURNS[0].1)
}

#[derive(Default)]
pub struct Tablet {
    devices: Vec<Device>,
    error: Option<String>,
    reload: edit::Reload,
}

#[derive(Debug, Clone)]
pub enum TabletMsg {
    Reload(edit::Msg),
}

impl Tablet {
    /// The screens to pick from, "" being the one in use, with a name the config has even when
    /// that screen isn't plugged in.
    fn screens(settings: &Settings, current: &str) -> (Vec<String>, usize) {
        let mut all = vec![String::new()];
        all.extend(settings.monitor_names());
        if !all.iter().any(|n| n == current) {
            all.push(current.to_owned());
        }
        let at = all.iter().position(|n| n == current).unwrap_or(0);
        (all, at)
    }

    fn device_rows(&self, settings: &Settings, i: usize, device: &Device) -> Column {
        let edited = |key: &str| settings.hecate.edits.contains_key(&path(device, key));
        let kind = if device.kind == Kind::Tablet {
            "tablet"
        } else {
            "touchscreen"
        };
        let mut out = vec![Entry::Section(format!("{kind}: {}", device.name))];

        let current = value(settings, device, COVERS);
        let current = current.as_str().unwrap_or_default();
        let (all, at) = Self::screens(settings, current);
        let text = match all[at].as_str() {
            "" => "the screen in use".to_owned(),
            n => n.to_owned(),
        };
        let s = edit::spin(
            &format!("tablet:{i}:covers"),
            "covers",
            &format!("covers:{i}"),
            text,
        );
        out.push(edit::row(settings, s, &chain(device, COVERS)));

        // libinput turns a tablet on the desk by `left_handed`, and only a screen by a matrix
        if device.kind == Kind::Tablet && !device.direct {
            let on = value(settings, device, LEFT) == json!(true);
            let s = edit::toggle(
                &format!("tablet:{i}:left"),
                "left handed",
                &format!("left:{i}"),
                on,
            );
            let s = edit::described(s, "Turns the tablet half round.");
            out.push(edit::row(settings, s, &chain(device, LEFT)));
            if edited(COVERS) || edited(LEFT) {
                out.push(edit::reset_row(
                    &format!("tablet:{i}:reset"),
                    &format!("reset:{i}"),
                ));
            }
            return out;
        }

        let m = matrix(settings, device);
        let now = preset(&m);
        let mut labels: Vec<&str> = TURNS.iter().map(|(l, _)| *l).collect();
        if now.is_none() {
            labels.push("custom");
        }
        let turn = now.map_or(TURNS.len(), |(t, _)| t);
        let s = edit::segments(
            &format!("tablet:{i}:turned"),
            "turned",
            &format!("turned:{i}"),
            &labels,
            turn,
        );
        let s = edit::described(s, "When what you touch is turned from what you see.");
        out.push(edit::row(settings, s, &chain(device, MATRIX)));
        let mut s = edit::toggle(
            &format!("tablet:{i}:mirrored"),
            "mirrored",
            &format!("mirrored:{i}"),
            now.is_some_and(|(_, m)| m),
        );
        s.enabled = now.is_some();
        out.push(edit::row(settings, s, &chain(device, MATRIX)));
        let s = edit::field(
            &format!("tablet:{i}:matrix"),
            "calibration",
            &format!("matrix:{i}"),
            &shown(&m),
            "1 0 0 0 1 0",
            false,
        );
        let s = edit::described(s, "libinput's six numbers, for a panel that needs its own.");
        out.push(edit::row(settings, s, &chain(device, MATRIX)));
        if edited(COVERS) || edited(MATRIX) {
            out.push(edit::reset_row(
                &format!("tablet:{i}:reset"),
                &format!("reset:{i}"),
            ));
        }
        out
    }

    fn put(&mut self, settings: &mut Settings, paths: &[String], value: Value) -> Task<TabletMsg> {
        let changed = settings.hecate.set_first(paths, value);
        self.reload.after(changed).map(TabletMsg::Reload)
    }

    fn put_matrix(&mut self, settings: &mut Settings, device: &Device, m: Matrix) -> Task<TabletMsg> {
        let m: Vec<Value> = m.iter().map(|v| json_num(*v)).collect();
        self.put(settings, &chain(device, MATRIX), Value::Array(m))
    }
}

impl Slot for Tablet {
    type Msg = TabletMsg;

    const ENTRIES: &'static [(&'static str, &'static str, &'static str)] = &[
        ("tablet and touchscreen", "covers", "Which screen it draws on."),
        ("tablet and touchscreen", "turned", "Rotate its input."),
        ("tablet and touchscreen", "calibration", ""),
    ];

    fn columns(&self, settings: &Settings) -> Vec<Column> {
        if self.devices.is_empty() {
            return vec![
                vec![edit::note(
                    "No tablet or touchscreen is plugged in. Open this page again when one is.",
                    Ink::Muted,
                )],
                Vec::new(),
            ];
        }
        let mut out = vec![Column::new(), Column::new()];
        for (i, device) in self.devices.iter().enumerate() {
            out[i % 2].extend(self.device_rows(settings, i, device));
        }
        if let Some(e) = &self.error {
            out[0].push(edit::note(e, Ink::Love));
        }
        out
    }

    fn used(&mut self, settings: &mut Settings, key: &str, what: Use, _ctx: &Ctx) -> Task<TabletMsg> {
        if let Some(path) = edit::changed_at(key) {
            let changed = edit::drop_edits(settings, |p| p == path);
            return self.reload.after(changed).map(TabletMsg::Reload);
        }
        let Some((what_row, device)) = key.split_once(':').and_then(|(w, i)| {
            let device = self.devices.get(i.parse::<usize>().ok()?)?.clone();
            Some((w, device))
        }) else {
            return Task::none();
        };
        self.error = None;
        match (what_row, what) {
            ("covers", Use::Step(dir, _)) => {
                let current = value(settings, &device, COVERS);
                let (all, at) = Self::screens(settings, current.as_str().unwrap_or_default());
                let next = all[edit::step(at, dir, all.len())].clone();
                self.put(settings, &chain(&device, COVERS), json!(next))
            }
            ("turned", Use::Pick(i)) if i < TURNS.len() => {
                let mirrored = preset(&matrix(settings, &device)).is_some_and(|(_, m)| m);
                self.put_matrix(settings, &device, matrix_of(i, mirrored))
            }
            ("mirrored", Use::Toggle(on)) => {
                let Some((turn, _)) = preset(&matrix(settings, &device)) else {
                    return Task::none();
                };
                self.put_matrix(settings, &device, matrix_of(turn, on))
            }
            ("matrix", Use::Text(text)) => match parse(&text) {
                Some(m) => self.put_matrix(settings, &device, m),
                None => {
                    self.error = Some("A calibration is six numbers, like 1 0 0 0 1 0.".into());
                    Task::none()
                }
            },
            ("left", Use::Toggle(on)) => self.put(settings, &chain(&device, LEFT), json!(on)),
            ("reset", Use::Press(_)) => {
                let all = [COVERS, MATRIX, LEFT].map(|key| path(&device, key));
                let changed = edit::drop_edits(settings, |p| all.iter().any(|a| a == p));
                self.reload.after(changed).map(TabletMsg::Reload)
            }
            _ => Task::none(),
        }
    }

    fn update(&mut self, settings: &mut Settings, msg: TabletMsg, _ctx: &Ctx) -> Task<TabletMsg> {
        let TabletMsg::Reload(m) = msg;
        self.reload.update(settings, m).map(TabletMsg::Reload)
    }

    fn shown(&mut self, _settings: &mut Settings, _ctx: &Ctx) -> Task<TabletMsg> {
        self.error = None;
        self.devices = devices::list(&devices::root())
            .into_iter()
            .filter(|d| matches!(d.kind, Kind::Touch | Kind::Tablet))
            .collect();
        Task::none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_turn_and_mirroring_is_recognised() {
        for t in 0..4 {
            for m in [false, true] {
                assert_eq!(preset(&matrix_of(t, m)), Some((t, m)), "{t} {m}");
            }
        }
        assert_eq!(preset(&[1.1, 0., -0.05, 0., 1.1, -0.05]), None);
    }

    /// Each turn takes a corner of the panel where a turned screen has it.
    #[test]
    fn a_turn_moves_the_corners() {
        let at = |m: Matrix, x: f64, y: f64| (m[0] * x + m[1] * y + m[2], m[3] * x + m[4] * y + m[5]);
        assert_eq!(at(matrix_of(1, false), 0., 0.), (1., 0.));
        assert_eq!(at(matrix_of(2, false), 0., 0.), (1., 1.));
        assert_eq!(at(matrix_of(3, false), 0., 0.), (0., 1.));
        assert_eq!(at(matrix_of(0, true), 0., 0.), (1., 0.));
    }

    #[test]
    fn only_six_numbers_are_a_calibration() {
        assert_eq!(parse("1 0 0 0 1 0"), Some(TURNS[0].1));
        assert_eq!(parse("1.1, 0, -0.05, 0, 1.1, -0.05").map(|m| m[2]), Some(-0.05));
        for bad in ["", "1 0 0 0 1", "1 0 0 0 1 0 0", "a b c d e f", "inf 0 0 0 1 0"] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }
}
