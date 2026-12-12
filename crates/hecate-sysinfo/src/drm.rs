//! What a process says about its use of a GPU in `/proc/<pid>/fdinfo/<fd>` (the DRM fdinfo
//! keys, `Documentation/gpu/drm-usage-stats.rst`). amdgpu was checked against the real files of
//! an RX 7600 (H0 run: `drm-engine-gfx`, `-compute`, `-enc` in ns; `drm-resident-vram` and
//! `drm-memory-vram` in KiB); i915 (`drm-engine-render` in ns) and xe (`drm-cycles-rcs` against
//! `drm-total-cycles-rcs`) were written from the kernel's document.

use std::collections::BTreeMap;

/// One DRM file description of a process.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DrmClient {
    pub driver: String,
    /// The PCI address of the device (`0000:03:00.0`), which ties the client to a GPU.
    pub pdev: String,
    pub client_id: u64,
    /// Nanoseconds of busy time per engine, since the client opened the device.
    pub engines: BTreeMap<String, u64>,
    /// Engine cycles and the cycles that passed, per engine (xe).
    pub cycles: BTreeMap<String, (u64, u64)>,
    /// KiB resident in video memory.
    pub vram: u64,
    /// KiB resident in system memory the GPU maps.
    pub gtt: u64,
}

/// A size as the document gives it: a number with `KiB`, `MiB` or `GiB`, or bytes with none.
/// KiB.
pub fn parse_size(v: &str) -> Option<u64> {
    let mut it = v.split_whitespace();
    let n: u64 = it.next()?.parse().ok()?;
    Some(match it.next() {
        Some("KiB") => n,
        Some("MiB") => n * 1024,
        Some("GiB") => n * 1024 * 1024,
        Some("B") | None => n / 1024,
        Some(_) => return None,
    })
}

/// A nanosecond or cycle count: `1234 ns` or `1234`.
fn parse_count(v: &str) -> Option<u64> {
    v.split_whitespace().next()?.parse().ok()
}

/// Parses one fdinfo. `None` when the file isn't a DRM client's.
pub fn parse(text: &str) -> Option<DrmClient> {
    let mut c = DrmClient::default();
    let (mut resident_vram, mut resident_gtt) = (None::<u64>, None::<u64>);
    let (mut memory_vram, mut memory_gtt) = (None::<u64>, None::<u64>);
    let mut seen_driver = false;
    for line in text.lines() {
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let v = v.trim();
        match k {
            "drm-driver" => {
                c.driver = v.to_owned();
                seen_driver = true;
            }
            "drm-pdev" => c.pdev = v.to_owned(),
            "drm-client-id" => c.client_id = v.parse().unwrap_or(0),
            // the older amdgpu names
            "drm-memory-vram" => memory_vram = parse_size(v),
            "drm-memory-gtt" => memory_gtt = parse_size(v),
            _ => {
                if let Some(e) = k.strip_prefix("drm-engine-") {
                    if !e.starts_with("capacity-")
                        && let Some(ns) = parse_count(v)
                    {
                        c.engines.insert(e.to_owned(), ns);
                    }
                } else if let Some(e) = k.strip_prefix("drm-total-cycles-") {
                    if let Some(n) = parse_count(v) {
                        c.cycles.entry(e.to_owned()).or_default().1 = n;
                    }
                } else if let Some(e) = k.strip_prefix("drm-cycles-") {
                    if let Some(n) = parse_count(v) {
                        c.cycles.entry(e.to_owned()).or_default().0 = n;
                    }
                } else if let Some(r) = k.strip_prefix("drm-resident-") {
                    // vram (amdgpu), vram0 (xe), local0 (i915 on a discrete card)
                    let size = parse_size(v).unwrap_or(0);
                    if r.starts_with("vram") || r.starts_with("local") {
                        *resident_vram.get_or_insert(0) += size;
                    } else if r.starts_with("gtt") || r.starts_with("system") {
                        *resident_gtt.get_or_insert(0) += size;
                    }
                }
            }
        }
    }
    // an amdgpu with only `drm-memory-*` (older kernels) still gets its memory
    c.vram = resident_vram.or(memory_vram).unwrap_or(0);
    c.gtt = resident_gtt.or(memory_gtt).unwrap_or(0);
    // a cycle counter that has no partner says nothing
    c.cycles.retain(|_, (_, total)| *total > 0);
    seen_driver.then_some(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shell's own fdinfo from David's idle desktop (H0, `02-gpu.txt`).
    const SHELL: &str = "pos:\t0
flags:\t02100002
drm-driver:\tamdgpu
drm-client-id:\t18
drm-pdev:\t0000:03:00.0
drm-total-gtt:\t20488 KiB
drm-shared-gtt:\t0
drm-resident-gtt:\t20488 KiB
drm-purgeable-gtt:\t0
drm-total-vram:\t129328 KiB
drm-shared-vram:\t40404 KiB
drm-resident-vram:\t129328 KiB
drm-purgeable-vram:\t5632 KiB
drm-total-doorbell:\t0
drm-memory-vram:\t129328 KiB
drm-memory-gtt: \t20488 KiB
drm-engine-gfx:\t4020899702 ns
";

    #[test]
    fn amdgpu_from_the_real_file() {
        let c = parse(SHELL).unwrap();
        assert_eq!(c.driver, "amdgpu");
        assert_eq!(c.pdev, "0000:03:00.0");
        assert_eq!(c.client_id, 18);
        assert_eq!(c.vram, 129328);
        assert_eq!(c.gtt, 20488);
        assert_eq!(c.engines.get("gfx"), Some(&4_020_899_702));
        assert_eq!(c.engines.len(), 1);
    }

    #[test]
    fn mib_sizes_and_the_memory_keys_of_older_kernels() {
        let c = parse(
            "drm-driver: amdgpu\ndrm-client-id: 1\ndrm-memory-vram:\t12 MiB\ndrm-memory-gtt: 2048 KiB\n",
        )
        .unwrap();
        assert_eq!((c.vram, c.gtt), (12 * 1024, 2048));
        // the two-megabyte gtt of a client that only maps a framebuffer
        let c = parse("drm-driver: amdgpu\ndrm-resident-gtt: 2 MiB\n").unwrap();
        assert_eq!(c.gtt, 2048);
    }

    #[test]
    fn i915_and_xe() {
        let c = parse("drm-driver: i915\ndrm-client-id: 4\ndrm-engine-render: 9000 ns\ndrm-engine-capacity-render: 1\ndrm-resident-local0: 4096 KiB\ndrm-resident-system0: 8 MiB\n").unwrap();
        assert_eq!(c.engines.len(), 1);
        assert_eq!((c.vram, c.gtt), (4096, 8192));
        let c = parse("drm-driver: xe\ndrm-cycles-rcs: 50\ndrm-total-cycles-rcs: 200\ndrm-cycles-ccs: 5\ndrm-resident-vram0: 100 KiB\n").unwrap();
        assert_eq!(c.cycles.get("rcs"), Some(&(50, 200)));
        assert!(!c.cycles.contains_key("ccs"), "no total, no share");
        assert_eq!(c.vram, 100);
    }

    #[test]
    fn a_file_that_is_not_drm() {
        assert!(parse("pos:\t0\nflags:\t02\nmnt_id:\t5\n").is_none());
    }

    #[test]
    fn sizes() {
        assert_eq!(parse_size("2 MiB"), Some(2048));
        assert_eq!(parse_size("4096"), Some(4));
        assert_eq!(parse_size("1 GiB"), Some(1024 * 1024));
        assert_eq!(parse_size("x KiB"), None);
        assert_eq!(parse_size("5 furlongs"), None);
    }
}
