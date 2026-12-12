//! Shared bits of the P0 capture spike: clocks, the timestamp code drawn into frames, memfds.

use std::os::fd::OwnedFd;

/// CLOCK_MONOTONIC in nanoseconds (the clock PipeWire and Wayland presentation use).
pub fn now_ns() -> u64 {
    let t = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
    t.tv_sec as u64 * 1_000_000_000 + t.tv_nsec as u64
}

/// Side of one bit cell of the timestamp code, in pixels.
pub const CELL: usize = 16;
/// Bits in the code: a 64-bit monotonic nanosecond timestamp.
pub const BITS: usize = 64;

/// Draw `ts` as 64 black/white cells in the top-left row of an XRGB8888 image.
pub fn encode_ts(pixels: &mut [u32], stride_px: usize, ts: u64) {
    for bit in 0..BITS {
        let on = (ts >> (63 - bit)) & 1 == 1;
        let color = if on { 0xffff_ffff } else { 0xff00_0000 };
        for y in 0..CELL {
            let row = y * stride_px + bit * CELL;
            pixels[row..row + CELL].fill(color);
        }
    }
}

/// Read the timestamp back from an XRGB8888 (BGRx in memory) frame, sampling each cell's centre.
pub fn decode_ts(bytes: &[u8], stride: usize, x0: usize, y0: usize) -> Option<u64> {
    let mut ts = 0u64;
    for bit in 0..BITS {
        let x = x0 + bit * CELL + CELL / 2;
        let y = y0 + CELL / 2;
        let off = y * stride + x * 4;
        let px = bytes.get(off..off + 4)?;
        // Anything between black and white means a scaled or blended frame: no reading.
        let g = px[1];
        if g > 64 && g < 192 {
            return None;
        }
        ts = (ts << 1) | u64::from(g >= 192);
    }
    Some(ts)
}

/// An anonymous shared-memory file of `size` bytes.
pub fn memfd(name: &str, size: usize) -> std::io::Result<OwnedFd> {
    let fd = rustix::fs::memfd_create(
        name,
        rustix::fs::MemfdFlags::CLOEXEC | rustix::fs::MemfdFlags::ALLOW_SEALING,
    )?;
    rustix::fs::ftruncate(&fd, size as u64)?;
    Ok(fd)
}

/// Percentiles of a sample, in the sample's unit.
pub fn percentiles(v: &mut [f64]) -> (f64, f64, f64, f64) {
    if v.is_empty() {
        return (f64::NAN, f64::NAN, f64::NAN, f64::NAN);
    }
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let p = |q: f64| v[((v.len() - 1) as f64 * q).round() as usize];
    (p(0.5), p(0.95), p(0.99), v[v.len() - 1])
}

/// Process CPU time (user + system) in nanoseconds, from /proc/self/stat.
pub fn self_cpu_ns() -> u64 {
    let s = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
    let rest = s.rsplit_once(')').map(|(_, r)| r).unwrap_or("");
    let f: Vec<&str> = rest.split_whitespace().collect();
    let tick = 100u64; // CLK_TCK on Linux
    let ut: u64 = f.get(11).and_then(|v| v.parse().ok()).unwrap_or(0);
    let st: u64 = f.get(12).and_then(|v| v.parse().ok()).unwrap_or(0);
    (ut + st) * 1_000_000_000 / tick
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ts_round_trip() {
        let (w, h) = (1100usize, 20usize);
        let mut px = vec![0u32; w * h];
        let ts = 0x0123_4567_89ab_cdef;
        encode_ts(&mut px, w, ts);
        let bytes: Vec<u8> = px.iter().flat_map(|p| p.to_le_bytes()).collect();
        assert_eq!(decode_ts(&bytes, w * 4, 0, 0), Some(ts));
    }
}
