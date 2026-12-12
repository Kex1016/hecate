//! `hecate-sysinfo`: what the machine is doing, read once for everyone who asks.
//!
//! The bar's resources window, the system widgets (meters, network, disks) and the Wisp process
//! monitor all want some of the same numbers (CPU, memory, GPU, network, disks). They share one
//! [`Sampler`], so a number means the same thing wherever it is drawn, and the shell reads
//! `/proc` once a second rather than once per widget. Ask for what you need with [`Want`]; the
//! process-wide [`shared()`] handle hands out the last [`Snapshot`] again to callers that arrive
//! within `max_age` of it.
//!
//! Nothing here draws or talks to D-Bus: it reads `/proc`, `/sys` and (for the file systems)
//! `statvfs`. The parsers are plain functions over text so they can be tested on fixtures, and
//! [`Roots`] points the sampler at a fixture tree.

pub mod amdgpu;
pub mod cgroup;
pub mod cpu;
pub mod disk;
pub mod drm;
mod fs;
pub mod gpu;
pub mod hwmon;
pub mod mem;
pub mod net;
pub mod proc;
mod sampler;

pub use cgroup::{Unit, UnitKind};
pub use cpu::{Core, Cpu, CpuTimes, Pressure, PressureLine, Pressures};
pub use disk::{DiskIo, Mount};
pub use fs::Roots;
pub use gpu::{Gpu, GpuInfo};
pub use hwmon::{Fan, Hwmon, Temp};
pub use mem::{Memory, Zram};
pub use net::{Iface, IfaceKind};
pub use proc::{Details, ProcGpu, ProcIo, ProcOptions, Process, Users};
pub use sampler::{Sampler, Shared, Snapshot, Want, shared};

/// kB as GiB with one decimal (`3.2`, `16`): what the bar's window shows.
pub fn gib(kb: u64) -> String {
    let g = kb as f64 / 1024.0 / 1024.0;
    let s = format!("{g:.1}");
    s.strip_suffix(".0").map(str::to_owned).unwrap_or(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gib_text() {
        assert_eq!(gib(16_777_216), "16");
        assert_eq!(gib(3_355_443), "3.2");
    }
}
