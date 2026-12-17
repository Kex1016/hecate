//! amdgpu's `gpu_metrics`: the binary table the driver exposes in sysfs
//! (`drivers/gpu/drm/amd/include/kgd_pp_interface.h`).
//!
//! Format 1 is for discrete cards and was checked against a real table (an RX 7600, revision 1.3,
//! 120 bytes, from the H0 run); format 2 is for APUs and was written from the header and has not
//! been seen on hardware. Anything else reads as nothing, and the caller falls back to the plain
//! sysfs files.

use serde::{Deserialize, Serialize};

/// A value the firmware doesn't fill reads as all ones.
fn some16(v: u16) -> Option<u16> {
    (v != u16::MAX).then_some(v)
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// What the table says, in plain units.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GpuMetrics {
    pub format: u8,
    pub content: u8,
    /// Degrees C.
    pub temp_edge: Option<f32>,
    pub temp_hotspot: Option<f32>,
    pub temp_mem: Option<f32>,
    /// 0..1 averaged by the firmware.
    pub gfx_activity: Option<f32>,
    pub mem_activity: Option<f32>,
    /// Video engines (UVD/VCN).
    pub media_activity: Option<f32>,
    /// Watts.
    pub socket_power: Option<f32>,
    /// MHz, current.
    pub gfx_clock: Option<u32>,
    pub mem_clock: Option<u32>,
    pub soc_clock: Option<u32>,
    pub throttle_status: Option<u64>,
    pub fan_rpm: Option<u16>,
    pub pcie_width: Option<u8>,
    /// 0.1 GT/s units turned to GT/s.
    pub pcie_speed: Option<f32>,
}

fn percent(v: u16) -> Option<f32> {
    some16(v).map(|v| (v as f32 / 100.).clamp(0., 1.))
}

/// Parses a table, `None` for a format this doesn't know or a truncated file.
pub fn parse(b: &[u8]) -> Option<GpuMetrics> {
    let size = u16_at(b, 0)? as usize;
    let (format, content) = (*b.get(2)?, *b.get(3)?);
    if size > b.len() || size < 4 {
        return None;
    }
    let b = &b[..size];
    let mut m = GpuMetrics {
        format,
        content,
        ..Default::default()
    };
    let temp = |at: usize| u16_at(b, at).and_then(some16).map(|t| t as f32);
    match format {
        // discrete cards: every revision starts with the same 80 bytes
        1 if size >= 80 => {
            m.temp_edge = temp(4);
            m.temp_hotspot = temp(6);
            m.temp_mem = temp(8);
            m.gfx_activity = percent(u16_at(b, 16)?);
            m.mem_activity = percent(u16_at(b, 18)?);
            m.media_activity = percent(u16_at(b, 20)?);
            m.socket_power = u16_at(b, 22).and_then(some16).map(|w| w as f32);
            // current clocks: gfx, soc, uclk
            m.gfx_clock = u16_at(b, 54).and_then(some16).map(u32::from);
            m.soc_clock = u16_at(b, 56).and_then(some16).map(u32::from);
            m.mem_clock = u16_at(b, 58).and_then(some16).map(u32::from);
            m.throttle_status = u32_at(b, 68).map(u64::from);
            m.fan_rpm = u16_at(b, 72).and_then(some16);
            m.pcie_width = u16_at(b, 74).and_then(some16).map(|w| w as u8);
            m.pcie_speed = u16_at(b, 76).and_then(some16).map(|s| s as f32 / 10.);
            // 1.3 adds the independent throttle status, which says more than the old one
            if content >= 3 && size >= 120 {
                let lo = u32_at(b, 112)? as u64;
                let hi = u32_at(b, 116)? as u64;
                m.throttle_status = Some(lo | hi << 32);
            }
        }
        // APUs: gfx and soc temperature, core temperatures, activity, then the counter and power
        2 if size >= 44 => {
            m.temp_edge = temp(4);
            m.temp_hotspot = temp(6);
            m.gfx_activity = percent(u16_at(b, 28)?);
            m.media_activity = percent(u16_at(b, 30)?);
            // milliwatts in revisions 2.0 to 2.3, the same here
            m.socket_power = u16_at(b, 40).and_then(some16).map(|mw| mw as f32 / 1000.);
        }
        _ => return None,
    }
    Some(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The three tables from David's RX 7600 (H0, `02-gpu.txt`), as `od` printed them.
    fn od(text: &str) -> Vec<u8> {
        text.split_whitespace()
            .map(|h| u8::from_str_radix(h, 16).unwrap())
            .collect()
    }

    const IDLE: &str = "
 78 00 01 03 34 00 37 00 40 00 38 00 00 00 00 00
 00 00 00 00 00 00 0c 00 ff ff ff ff ff ff ff ff
 3c 71 59 c8 d3 0b 00 00 0e 00 ff ff 8d 03 19 00
 19 00 00 00 00 00 b0 04 b0 04 c8 01 19 00 19 00
 00 00 00 00 00 00 00 00 00 00 08 00 50 00 ff ff
 ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff
 ff ff ff ff ff ff ff ff d5 03 96 02 21 03 ff ff
 00 00 00 00 00 00 00 00";
    const SECOND: &str = "
 78 00 01 03 35 00 37 00 40 00 38 00 00 00 00 00
 02 00 00 00 00 00 0e 00 ff ff ff ff ff ff ff ff
 eb 2a 5b 04 d4 0b 00 00 26 00 ff ff ab 04 18 00
 18 00 00 00 00 00 b0 04 b0 04 c8 01 19 00 19 00
 00 00 00 00 02 00 00 00 00 00 08 00 50 00 ff ff
 ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff
 ff ff ff ff ff ff ff ff ca 03 9f 02 37 03 ff ff
 00 00 00 00 10 00 00 00";

    #[test]
    fn rx7600_idle_table() {
        let m = parse(&od(IDLE)).unwrap();
        assert_eq!((m.format, m.content), (1, 3));
        // hwmon read edge 53 C, junction 55 C, mem 64 C at the same time (a second apart)
        assert_eq!(m.temp_edge, Some(52.));
        assert_eq!(m.temp_hotspot, Some(55.));
        assert_eq!(m.temp_mem, Some(64.));
        assert_eq!(m.gfx_activity, Some(0.));
        // hwmon power1_average was 12 W
        assert_eq!(m.socket_power, Some(12.));
        // pp_dpm_mclk marked 456 MHz, pp_dpm_socclk 1200 MHz
        assert_eq!(m.mem_clock, Some(456));
        assert_eq!(m.soc_clock, Some(1200));
        assert_eq!(m.pcie_width, Some(8));
        assert_eq!(m.pcie_speed, Some(8.));
        assert_eq!(m.throttle_status, Some(0));
    }

    #[test]
    fn rx7600_second_table_moves() {
        let m = parse(&od(SECOND)).unwrap();
        // gfx activity 2 %, power 14 W, and a bit set in the upper half of the independent status
        assert_eq!(m.gfx_activity, Some(0.02));
        assert_eq!(m.socket_power, Some(14.));
        assert_eq!(m.throttle_status, Some(0x10 << 32));
        assert_eq!(m.temp_edge, Some(53.));
    }

    #[test]
    fn unknown_or_cut_tables_are_nothing() {
        assert!(parse(&[]).is_none());
        let mut v = od(IDLE);
        v.truncate(60);
        assert!(parse(&v).is_none(), "the header says 120 bytes");
        let mut v = od(IDLE);
        v[2] = 3;
        assert!(parse(&v).is_none(), "format 3 is not known");
    }

    #[test]
    fn a_file_bigger_than_the_table_is_read_by_its_own_size() {
        // sysfs hands out 4096 bytes whatever the table's size
        let mut v = od(IDLE);
        v.resize(4096, 0);
        assert!(parse(&v).is_some());
    }
}
