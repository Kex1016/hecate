//! GPUs: what `/sys/class/drm/card*/device` and its hwmon say, amdgpu's `gpu_metrics` first.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::amdgpu;
use crate::fs::{Roots, list, read, read_num, read_trim, suffix_number};
use crate::hwmon;

/// A GPU the system has.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GpuInfo {
    /// The order the cards were found in, from 0.
    pub index: usize,
    /// `card1`.
    pub card: String,
    /// `0000:03:00.0`, which the processes' `drm-pdev` names.
    pub pci: String,
    pub vendor: u32,
    pub device: u32,
    /// The kernel driver: `amdgpu`, `i915`, `xe`, `nouveau`.
    pub driver: String,
}

impl GpuInfo {
    /// `AMD`, `Intel`, `NVIDIA`, or the id.
    pub fn vendor_name(&self) -> String {
        match self.vendor {
            0x1002 => "AMD".into(),
            0x8086 => "Intel".into(),
            0x10de => "NVIDIA".into(),
            v => format!("{v:04x}"),
        }
    }
}

/// One reading of one GPU. A field is `None` where the driver doesn't say.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Gpu {
    pub info: GpuInfo,
    /// 0..1.
    pub busy: Option<f32>,
    /// The memory controller's activity, 0..1.
    pub mem_busy: Option<f32>,
    /// The video engines' activity, 0..1.
    pub media_busy: Option<f32>,
    /// Bytes.
    pub vram_used: Option<u64>,
    pub vram_total: Option<u64>,
    pub gtt_used: Option<u64>,
    pub gtt_total: Option<u64>,
    /// MHz.
    pub gfx_clock: Option<u32>,
    pub mem_clock: Option<u32>,
    /// Watts.
    pub power: Option<f32>,
    pub power_cap: Option<f32>,
    /// Degrees C.
    pub temp_edge: Option<f32>,
    pub temp_hotspot: Option<f32>,
    pub temp_mem: Option<f32>,
    pub fan_rpm: Option<u32>,
    pub throttle: Option<u64>,
    pub pcie_width: Option<u8>,
    /// GT/s.
    pub pcie_speed: Option<f32>,
}

fn hex(path: PathBuf) -> u32 {
    read_trim(path)
        .and_then(|s| u32::from_str_radix(s.trim_start_matches("0x"), 16).ok())
        .unwrap_or(0)
}

/// The cards, in order of their number. Connectors (`card1-DP-1`) are not cards.
pub fn discover(roots: &Roots) -> Vec<GpuInfo> {
    let dir = roots.sys.join("class/drm");
    let mut cards: Vec<(u32, String)> = list(&dir)
        .into_iter()
        .filter_map(|n| Some((suffix_number(&n, "card")?, n)))
        .filter(|(_, n)| dir.join(n).join("device").exists())
        .collect();
    cards.sort();
    cards
        .into_iter()
        .enumerate()
        .map(|(index, (_, card))| {
            let dev = dir.join(&card).join("device");
            let uevent = read(dev.join("uevent")).unwrap_or_default();
            let key = |k: &str| {
                uevent
                    .lines()
                    .find_map(|l| l.strip_prefix(k).and_then(|v| v.strip_prefix('=')))
                    .map(str::to_owned)
            };
            let link_name = |path: PathBuf| {
                std::fs::read_link(path)
                    .ok()
                    .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            };
            GpuInfo {
                index,
                pci: key("PCI_SLOT_NAME")
                    .or_else(|| link_name(dev.clone()))
                    .unwrap_or_default(),
                vendor: hex(dev.join("vendor")),
                device: hex(dev.join("device")),
                driver: key("DRIVER")
                    .or_else(|| link_name(dev.join("driver")))
                    .unwrap_or_default(),
                card,
            }
        })
        .collect()
}

fn hwmon_dir(dev: &Path) -> Option<PathBuf> {
    list(dev.join("hwmon"))
        .into_iter()
        .next()
        .map(|n| dev.join("hwmon").join(n))
}

/// One reading.
pub fn read_gpu(roots: &Roots, info: &GpuInfo) -> Gpu {
    let dev = roots.sys.join("class/drm").join(&info.card).join("device");
    let mut g = Gpu {
        info: info.clone(),
        ..Default::default()
    };
    let pct = |n: &str| read_num::<f32>(dev.join(n)).map(|v| (v / 100.).clamp(0., 1.));
    g.busy = pct("gpu_busy_percent");
    g.mem_busy = pct("mem_busy_percent");
    g.vram_used = read_num(dev.join("mem_info_vram_used"));
    g.vram_total = read_num(dev.join("mem_info_vram_total"));
    g.gtt_used = read_num(dev.join("mem_info_gtt_used"));
    g.gtt_total = read_num(dev.join("mem_info_gtt_total"));

    // the plain sysfs files first, then what the table (a more exact, firmware-averaged view)
    // and hwmon add
    if let Some(dir) = hwmon_dir(&dev) {
        let chip = hwmon::read_chip(&dir);
        let temp = |l: &[&str]| {
            chip.temps
                .iter()
                .find(|t| l.contains(&t.label.as_str()))
                .map(|t| t.celsius)
        };
        g.temp_edge = temp(&["edge"]);
        g.temp_hotspot = temp(&["junction"]);
        g.temp_mem = temp(&["mem"]);
        g.fan_rpm = chip.fans.first().map(|f| f.rpm).filter(|r| *r > 0);
        g.power = chip.power.first().map(|p| p.1);
        g.power_cap = read_num::<u64>(dir.join("power1_cap")).map(|v| v as f32 / 1_000_000.);
        let mhz = |n: &str| read_num::<u64>(dir.join(n)).map(|hz| (hz / 1_000_000) as u32);
        g.gfx_clock = mhz("freq1_input");
        g.mem_clock = mhz("freq2_input");
    }
    if g.gfx_clock.is_none() {
        g.gfx_clock = current_dpm(&dev.join("pp_dpm_sclk"));
    }
    if g.mem_clock.is_none() {
        g.mem_clock = current_dpm(&dev.join("pp_dpm_mclk"));
    }
    if let Ok(table) = std::fs::read(dev.join("gpu_metrics"))
        && let Some(m) = amdgpu::parse(&table)
    {
        // the table's temperatures, power and activity are averaged by the firmware; the hwmon
        // numbers above stay where it has none
        g.temp_edge = m.temp_edge.or(g.temp_edge);
        g.temp_hotspot = m.temp_hotspot.or(g.temp_hotspot);
        g.temp_mem = m.temp_mem.or(g.temp_mem);
        g.busy = m.gfx_activity.or(g.busy);
        g.mem_busy = m.mem_activity.or(g.mem_busy);
        g.media_busy = m.media_activity;
        g.power = m.socket_power.or(g.power);
        g.gfx_clock = m.gfx_clock.filter(|c| *c > 0).or(g.gfx_clock);
        g.mem_clock = m.mem_clock.or(g.mem_clock);
        g.throttle = m.throttle_status;
        g.pcie_width = m.pcie_width;
        g.pcie_speed = m.pcie_speed;
        g.fan_rpm = g.fan_rpm.or(m.fan_rpm.filter(|r| *r > 0).map(u32::from));
    }
    g
}

/// The `*` line of `pp_dpm_sclk`: `1: 868Mhz *`.
pub fn current_dpm(path: &Path) -> Option<u32> {
    parse_dpm(&read(path)?)
}

pub fn parse_dpm(text: &str) -> Option<u32> {
    let line = text.lines().find(|l| l.trim_end().ends_with('*'))?;
    let mhz = line.split_whitespace().nth(1)?;
    mhz.to_lowercase().strip_suffix("mhz")?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dpm_line() {
        assert_eq!(parse_dpm("0: 255Mhz \n1: 868Mhz *\n2: 2356Mhz \n"), Some(868));
        assert_eq!(parse_dpm("0: 255Mhz\n"), None);
    }

    fn put(p: &Path, text: &str) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    /// A tree shaped like David's RX 7600 (`02-gpu.txt` of the H0 run).
    pub(crate) fn rx7600(dir: &Path) -> Roots {
        let roots = Roots::under(dir);
        let dev = roots.sys.join("class/drm/card1/device");
        put(
            &dev.join("uevent"),
            "DRIVER=amdgpu\nPCI_ID=1002:7480\nPCI_SLOT_NAME=0000:03:00.0\n",
        );
        put(&dev.join("vendor"), "0x1002\n");
        put(&dev.join("device"), "0x7480\n");
        put(&dev.join("gpu_busy_percent"), "2\n");
        put(&dev.join("mem_busy_percent"), "0\n");
        put(&dev.join("mem_info_vram_used"), "898199552\n");
        put(&dev.join("mem_info_vram_total"), "8573157376\n");
        put(&dev.join("mem_info_gtt_used"), "101457920\n");
        put(&dev.join("mem_info_gtt_total"), "25144422400\n");
        put(&dev.join("pp_dpm_sclk"), "0: 255Mhz \n1: 868Mhz *\n2: 2356Mhz \n");
        put(&dev.join("pp_dpm_mclk"), "0: 96Mhz \n1: 456Mhz *\n2: 772Mhz \n");
        let hw = dev.join("hwmon/hwmon3");
        put(&hw.join("name"), "amdgpu\n");
        put(&hw.join("temp1_input"), "53000\n");
        put(&hw.join("temp1_label"), "edge\n");
        put(&hw.join("temp1_crit"), "110000\n");
        put(&hw.join("temp2_input"), "55000\n");
        put(&hw.join("temp2_label"), "junction\n");
        put(&hw.join("temp3_input"), "64000\n");
        put(&hw.join("temp3_label"), "mem\n");
        put(&hw.join("power1_average"), "12000000\n");
        put(&hw.join("power1_cap"), "145000000\n");
        put(&hw.join("power1_label"), "PPT\n");
        put(&hw.join("fan1_input"), "0\n");
        put(&hw.join("freq1_input"), "828000000\n");
        put(&hw.join("freq2_input"), "772000000\n");
        // a connector next to the card must not count as one
        put(&roots.sys.join("class/drm/card1-DP-1/status"), "connected\n");
        roots
    }

    #[test]
    fn finds_the_card_and_not_its_connectors() {
        let d = tempfile::tempdir().unwrap();
        let roots = rx7600(d.path());
        let g = discover(&roots);
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].card, "card1");
        assert_eq!(
            (g[0].pci.as_str(), g[0].driver.as_str()),
            ("0000:03:00.0", "amdgpu")
        );
        assert_eq!((g[0].vendor, g[0].device), (0x1002, 0x7480));
        assert_eq!(g[0].vendor_name(), "AMD");
    }

    #[test]
    fn reads_sysfs_and_hwmon() {
        let d = tempfile::tempdir().unwrap();
        let roots = rx7600(d.path());
        let info = discover(&roots).remove(0);
        let g = read_gpu(&roots, &info);
        assert_eq!(g.busy, Some(0.02));
        assert_eq!(g.vram_used, Some(898199552));
        assert_eq!(g.temp_edge, Some(53.));
        assert_eq!(g.temp_hotspot, Some(55.));
        assert_eq!(g.temp_mem, Some(64.));
        assert_eq!(g.power, Some(12.));
        assert_eq!(g.power_cap, Some(145.));
        assert_eq!(
            g.fan_rpm, None,
            "a fan that reads 0 rpm is stopped, not a reading"
        );
        assert_eq!((g.gfx_clock, g.mem_clock), (Some(828), Some(772)));
    }

    #[test]
    fn the_table_beats_the_plain_files() {
        let d = tempfile::tempdir().unwrap();
        let roots = rx7600(d.path());
        let table: Vec<u8> = "78 00 01 03 34 00 37 00 40 00 38 00 00 00 00 00 \
            0a 00 00 00 00 00 0e 00 ff ff ff ff ff ff ff ff \
            3c 71 59 c8 d3 0b 00 00 0e 00 ff ff 8d 03 19 00 \
            19 00 00 00 00 00 b0 04 b0 04 c8 01 19 00 19 00 \
            00 00 00 00 00 00 00 00 00 00 08 00 50 00 ff ff \
            ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff \
            ff ff ff ff ff ff ff ff d5 03 96 02 21 03 ff ff \
            00 00 00 00 00 00 00 00"
            .split_whitespace()
            .map(|h| u8::from_str_radix(h, 16).unwrap())
            .collect();
        std::fs::write(roots.sys.join("class/drm/card1/device/gpu_metrics"), table).unwrap();
        let info = discover(&roots).remove(0);
        let g = read_gpu(&roots, &info);
        assert_eq!(g.busy, Some(0.10));
        assert_eq!(g.temp_edge, Some(52.));
        assert_eq!(g.gfx_clock, Some(1200));
        assert_eq!(g.mem_clock, Some(456));
        assert_eq!(g.pcie_width, Some(8));
    }

    #[test]
    fn no_cards_no_gpus() {
        let d = tempfile::tempdir().unwrap();
        assert!(discover(&Roots::under(d.path())).is_empty());
    }
}
