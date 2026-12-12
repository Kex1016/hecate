//! Temperatures, fans and power from hwmon (`/sys/class/hwmon`).

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::fs::{Roots, list, read_num, read_trim, suffix_number};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Temp {
    /// The driver's label (`Tctl`, `Composite`, `edge`), or `temp1`.
    pub label: String,
    pub celsius: f32,
    /// Where the driver says it gets critical.
    pub crit: Option<f32>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Fan {
    pub label: String,
    pub rpm: u32,
}

/// One hwmon chip.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Hwmon {
    /// The driver: `k10temp`, `nvme`, `coretemp`, `amdgpu`.
    pub name: String,
    pub temps: Vec<Temp>,
    pub fans: Vec<Fan>,
    /// Watts, from `powerN_average` or `powerN_input`, by label.
    pub power: Vec<(String, f32)>,
}

/// The numbered files of one kind: `temp1_input`, `temp2_input` give `[1, 2]`.
fn numbered(dir: &Path, prefix: &str, suffix: &str) -> Vec<u32> {
    let mut v: Vec<u32> = list(dir)
        .iter()
        .filter_map(|n| {
            let mid = n.strip_suffix(suffix)?;
            suffix_number(mid, prefix)
        })
        .collect();
    v.sort_unstable();
    v
}

/// Reads one chip's directory.
pub fn read_chip(dir: &Path) -> Hwmon {
    let label = |kind: &str, i: u32| {
        read_trim(dir.join(format!("{kind}{i}_label"))).unwrap_or_else(|| format!("{kind}{i}"))
    };
    Hwmon {
        name: read_trim(dir.join("name")).unwrap_or_default(),
        temps: numbered(dir, "temp", "_input")
            .into_iter()
            .filter_map(|i| {
                let milli: i64 = read_num(dir.join(format!("temp{i}_input")))?;
                Some(Temp {
                    label: label("temp", i),
                    celsius: milli as f32 / 1000.,
                    crit: read_num::<i64>(dir.join(format!("temp{i}_crit")))
                        .filter(|c| *c > 0)
                        .map(|c| c as f32 / 1000.),
                })
            })
            .collect(),
        fans: numbered(dir, "fan", "_input")
            .into_iter()
            .filter_map(|i| {
                Some(Fan {
                    label: label("fan", i),
                    rpm: read_num(dir.join(format!("fan{i}_input")))?,
                })
            })
            .collect(),
        power: numbered(dir, "power", "_average")
            .into_iter()
            .chain(numbered(dir, "power", "_input"))
            .filter_map(|i| {
                let micro: u64 = read_num(dir.join(format!("power{i}_average")))
                    .or_else(|| read_num(dir.join(format!("power{i}_input"))))?;
                Some((label("power", i), micro as f32 / 1_000_000.))
            })
            .collect(),
    }
}

/// Every chip that isn't a GPU (those are read with the GPU).
pub(crate) fn read_all(roots: &Roots) -> Vec<Hwmon> {
    let dir = roots.sys.join("class/hwmon");
    list(&dir)
        .into_iter()
        .map(|n| dir.join(n))
        .filter(|p| !p.join("device/drm").exists())
        .map(|p| read_chip(&p))
        .filter(|h| !h.temps.is_empty() || !h.fans.is_empty() || !h.power.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(dir: &Path, name: &str, text: &str) {
        std::fs::write(dir.join(name), text).unwrap();
    }

    #[test]
    fn reads_a_chip() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        put(p, "name", "k10temp\n");
        put(p, "temp1_input", "61250\n");
        put(p, "temp1_label", "Tctl\n");
        put(p, "temp1_crit", "95000\n");
        put(p, "temp2_input", "40000\n");
        put(p, "fan1_input", "1200\n");
        put(p, "power1_average", "12000000\n");
        put(p, "power1_label", "PPT\n");
        let h = read_chip(p);
        assert_eq!(h.name, "k10temp");
        assert_eq!(h.temps.len(), 2);
        assert_eq!(
            h.temps[0],
            Temp {
                label: "Tctl".into(),
                celsius: 61.25,
                crit: Some(95.)
            }
        );
        assert_eq!(h.temps[1].label, "temp2");
        assert_eq!(h.fans[0].rpm, 1200);
        assert_eq!(h.power, vec![("PPT".to_owned(), 12.)]);
    }

    #[test]
    fn files_of_other_kinds_are_not_numbered_ones() {
        let d = tempfile::tempdir().unwrap();
        put(d.path(), "temp1_input", "1000");
        put(d.path(), "temp1_max", "9");
        put(d.path(), "tempx_input", "1");
        assert_eq!(numbered(d.path(), "temp", "_input"), vec![1]);
    }

    #[test]
    fn a_negative_crit_hyst_is_not_a_crit() {
        let d = tempfile::tempdir().unwrap();
        put(d.path(), "temp1_input", "50000");
        put(d.path(), "temp1_crit", "-273150");
        assert_eq!(read_chip(d.path()).temps[0].crit, None);
    }
}
