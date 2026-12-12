//! The system widgets' sampling (meters, network, disks), read from `hecate-sysinfo`. It runs as its own stream and sends a
//! reading only when it changes what those widgets draw: every message redraws the whole desk,
//! so an idle machine should not wake it every few seconds.

use std::time::Duration;

use haiiro_iced::iced;
use hecate_sysinfo::{Snapshot, Want, shared};

use super::sources::{self, Disk, Sample};
use super::time::Ms;
use super::views::tail;

/// What the system widgets show.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Reading {
    pub cpu: f32,
    pub mem: f32,
    pub gpu: Option<f32>,
    pub iface: String,
    pub rx: f64,
    pub tx: f64,
    pub rx_hist: Vec<f64>,
    pub tx_hist: Vec<f64>,
    pub disks: Option<Vec<Disk>>,
}

/// How often to sample, and which of the widgets are shown.
#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq)]
pub struct Probe {
    pub ms: u64,
    pub meters: bool,
    pub network: bool,
    pub disks: bool,
}

/// What is drawn from a reading, as far as it can be told apart.
#[derive(Debug, PartialEq)]
struct Look {
    meters: Vec<i64>,
    net: Option<(String, String, String, Vec<i64>)>,
    disks: Option<Vec<(String, String, i64)>>,
}

/// Samples in, readings out when they look different.
#[derive(Debug, Default)]
pub struct Sampler {
    counters: (u64, u64),
    net_last: Option<(String, u64, u64, Ms)>,
    reading: Reading,
    shown: Option<Look>,
}

impl Sampler {
    pub fn take(&mut self, s: Sample, probe: &Probe) -> Option<Reading> {
        let r = &mut self.reading;
        self.counters = s.usage.counters;
        r.cpu = s.usage.cpu as f32;
        r.mem = if s.usage.mem_total > 0 {
            s.usage.mem_used as f32 / s.usage.mem_total as f32
        } else {
            0.
        };
        r.gpu = s.gpu;
        if s.disks.is_some() {
            r.disks = s.disks;
        }
        match (&s.net, &self.net_last) {
            (Some((iface, rx, tx)), Some((last_iface, lrx, ltx, lt))) if iface == last_iface => {
                let dt = (s.at - lt).max(1) as f64 / 1000.;
                r.rx = rx.saturating_sub(*lrx) as f64 / dt;
                r.tx = tx.saturating_sub(*ltx) as f64 / dt;
            }
            _ => {
                r.rx = 0.;
                r.tx = 0.;
            }
        }
        let iface = s.net.as_ref().map(|n| n.0.clone()).unwrap_or_default();
        if iface != r.iface {
            r.iface = iface;
            r.rx_hist.clear();
            r.tx_hist.clear();
        }
        self.net_last = s.net.map(|(i, rx, tx)| (i, rx, tx, s.at));
        r.rx_hist.push(r.rx);
        r.tx_hist.push(r.tx);
        let len = (120_000 / probe.ms.max(1)).max(10) as usize;
        for v in [&mut r.rx_hist, &mut r.tx_hist] {
            if v.len() > len {
                v.drain(..v.len() - len);
            }
        }
        let look = look(r, probe);
        if self.shown.as_ref() == Some(&look) {
            return None;
        }
        self.shown = Some(look);
        Some(r.clone())
    }
}

fn look(r: &Reading, probe: &Probe) -> Look {
    let pct = |v: f32| (v.clamp(0., 1.) * 100.).round() as i64;
    let meters = if probe.meters {
        let mut m = vec![pct(r.cpu), pct(r.mem)];
        m.extend(r.gpu.map(pct));
        m
    } else {
        Vec::new()
    };
    // the sparks in pixels: the window's 42 columns, 40px high, and the free mirror's 30 by 48
    let px = |v: Vec<f32>, h: f32| v.into_iter().map(move |x| (x.clamp(0., 1.) * h).round() as i64);
    let net = probe.network.then(|| {
        let bars = px(tail(&r.rx_hist, 42), 40.)
            .chain(px(tail(&r.rx_hist, 30), 48.))
            .chain(px(tail(&r.tx_hist, 30), 48.))
            .collect();
        (
            r.iface.clone(),
            sources::format_rate(r.rx),
            sources::format_rate(r.tx),
            bars,
        )
    });
    let disks = probe.disks.then(|| {
        r.disks
            .iter()
            .flatten()
            .map(|d| {
                (
                    d.mount.clone(),
                    sources::disk_usage(d),
                    (d.fraction * 1000.).round() as i64,
                )
            })
            .collect()
    });
    Look { meters, net, disks }
}

/// The widgets' numbers out of a snapshot of the shared sampler.
fn sample_of(snap: &Snapshot, disks: bool) -> Sample {
    Sample {
        usage: crate::panels::bar::resources::usage(snap),
        // the first GPU that says how busy it is: an iGPU that doesn't doesn't hide a dGPU that does
        gpu: snap.gpus.iter().find_map(|g| g.busy),
        net: snap
            .main_iface()
            .map(|i| (i.name.clone(), i.rx_total, i.tx_total)),
        at: snap.at_ms as Ms,
        disks: disks.then(|| {
            snap.mounts
                .iter()
                .map(|m| Disk {
                    mount: m.path.clone(),
                    total: m.total,
                    used: m.used,
                    fraction: m.fraction(),
                })
                .collect()
        }),
    }
}

/// One reading from the shared sampler, which the bar's resources window reads from too: a
/// snapshot younger than half the interval is the one the bar just took, and is used again.
async fn read(last: (u64, u64), disks: bool, ms: u64) -> Sample {
    let want = Want {
        mounts: disks,
        ..Want::meters()
    };
    let max_age = Duration::from_millis(ms / 2);
    let job = move || sample_of(&shared().sample_seeded(want, max_age, Some(last)), disks);
    tokio::task::spawn_blocking(job).await.unwrap_or_default()
}

/// Samples every `probe.ms`, the file systems every tenth time (and the first), and sends what
/// changed.
pub fn run(probe: &Probe) -> impl futures::Stream<Item = Reading> + use<> {
    let probe = *probe;
    iced::stream::channel(
        1,
        async move |mut out: futures::channel::mpsc::Sender<Reading>| {
            use futures::SinkExt;
            let mut sampler = Sampler::default();
            let mut n = 0u64;
            let mut seen: Option<Ms> = None;
            loop {
                let disks = probe.disks && n.is_multiple_of(10);
                n += 1;
                let s = read(sampler.counters, disks, probe.ms).await;
                // the same snapshot twice (the bar read none between) would show a rate of zero
                if seen.replace(s.at) != Some(s.at)
                    && let Some(r) = sampler.take(s, &probe)
                    && out.send(r).await.is_err()
                {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(probe.ms)).await;
            }
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(cpu: f64, rx: u64, at: Ms) -> Sample {
        Sample {
            usage: crate::panels::bar::resources::Usage {
                cpu,
                mem_used: 1,
                mem_total: 4,
                ..Default::default()
            },
            gpu: None,
            net: Some(("eth0".into(), rx, 0)),
            at,
            disks: None,
        }
    }

    const ALL: Probe = Probe {
        ms: 1000,
        meters: true,
        network: true,
        disks: false,
    };

    #[test]
    fn sends_only_what_looks_different() {
        let mut s = Sampler::default();
        assert!(
            s.take(sample(0.10, 0, 0), &ALL).is_some(),
            "the first always goes"
        );
        // idle: same percent, no traffic
        assert!(s.take(sample(0.101, 0, 1000), &ALL).is_none());
        assert!(s.take(sample(0.104, 0, 2000), &ALL).is_none());
        // the cpu figure moves
        assert!(s.take(sample(0.12, 0, 3000), &ALL).is_some());
        // traffic: the rate and the spark move
        let r = s.take(sample(0.12, 500_000, 4000), &ALL).unwrap();
        assert_eq!(r.rx, 500_000.);
        assert_eq!(r.rx_hist.len(), 5);
        // the burst scrolls along the spark, so it keeps going while it is in view
        assert!(s.take(sample(0.12, 500_000, 5000), &ALL).is_some());
    }

    #[test]
    fn hidden_widgets_do_not_count() {
        let probe = Probe {
            meters: false,
            network: false,
            ..ALL
        };
        let mut s = Sampler::default();
        assert!(s.take(sample(0.10, 0, 0), &probe).is_some());
        assert!(s.take(sample(0.90, 9_000_000, 1000), &probe).is_none());
    }
}
