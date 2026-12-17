//! The last few minutes of the numbers the graphs draw, one value per sample.

use std::collections::VecDeque;

use hecate_sysinfo::Snapshot;

/// Samples kept: four minutes at one a second.
pub const KEEP: usize = 240;

#[derive(Debug, Clone, Default)]
pub struct History {
    /// 0..1 each.
    pub cpu: VecDeque<f32>,
    pub mem: VecDeque<f32>,
    pub gpu: VecDeque<f32>,
    /// Bytes per second on the main interface.
    pub rx: VecDeque<f64>,
    pub tx: VecDeque<f64>,
    /// Frames per second of the focused window, for the overlay's graph.
    pub fps: VecDeque<f32>,
}

fn push<T>(q: &mut VecDeque<T>, v: T) {
    if q.len() == KEEP {
        q.pop_front();
    }
    q.push_back(v);
}

impl History {
    pub fn push(&mut self, s: &Snapshot) {
        if let Some(c) = &s.cpu {
            push(&mut self.cpu, c.load as f32);
        }
        if let Some(m) = &s.memory {
            push(&mut self.mem, m.used as f32 / m.total.max(1) as f32);
        }
        if let Some(g) = s.gpus.first().and_then(|g| g.busy) {
            push(&mut self.gpu, g);
        }
        if let Some(i) = s.main_iface() {
            push(&mut self.rx, i.rx_bps);
            push(&mut self.tx, i.tx_bps);
        }
    }

    pub fn push_fps(&mut self, fps: f32) {
        push(&mut self.fps, fps);
    }
}

/// The last `n` of a series, as fractions of `max`, zeros in front when it is shorter.
pub fn tail(values: &VecDeque<f64>, n: usize, max: f64) -> Vec<f32> {
    let skip = values.len().saturating_sub(n);
    let mut out = vec![0.; n.saturating_sub(values.len())];
    out.extend(
        values
            .iter()
            .skip(skip)
            .map(|v| (*v / max.max(1.)).clamp(0., 1.) as f32),
    );
    out
}

/// The largest of a series, never below `floor` (so a quiet link doesn't fill the graph).
pub fn peak(values: &VecDeque<f64>, floor: f64) -> f64 {
    values.iter().copied().fold(floor, f64::max)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hecate_sysinfo::{Cpu, Memory};

    #[test]
    fn keeps_a_window() {
        let mut h = History::default();
        for i in 0..(KEEP + 10) {
            h.push(&Snapshot {
                cpu: Some(Cpu {
                    load: (i % 2) as f64,
                    ..Default::default()
                }),
                memory: Some(Memory {
                    total: 100,
                    used: 25,
                    ..Default::default()
                }),
                ..Default::default()
            });
        }
        assert_eq!(h.cpu.len(), KEEP);
        assert_eq!(h.mem.back(), Some(&0.25));
        assert!(h.gpu.is_empty());
    }

    #[test]
    fn tails_pad_with_zeros() {
        let v: VecDeque<f64> = [10., 20.].into_iter().collect();
        assert_eq!(tail(&v, 4, 20.), [0., 0., 0.5, 1.]);
        assert_eq!(tail(&v, 1, 20.), [1.]);
        assert_eq!(peak(&v, 32.), 32.);
        assert_eq!(peak(&v, 1.), 20.);
    }
}
