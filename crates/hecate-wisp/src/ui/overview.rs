//! The overview: btop's boxes in haiiro, on the same bars, thresholds and graph cells as the
//! shell's meters.

use haiiro_iced::iced::widget::{Row as IRow, Space, column, container, row};
use haiiro_iced::iced::{Alignment, Element, Length, Padding};
use haiiro_iced::tokens::{Ink, Role};
use haiiro_iced::{Seg, frame, seg, text};

use hecate_sysinfo::{Gpu, Hwmon, Snapshot};

use super::view::{PAD, code};
use super::{App, Message};
use crate::fmt;
use crate::history::{peak, tail};
use crate::widgets::{bar, bar_in, graph, graph_in};

type El<'a> = Element<'a, Message>;

/// The CPU's temperature, fan and power from the sensors, where the machine has them.
pub fn cpu_sensors(s: &Snapshot) -> (Option<f32>, Option<u32>, Option<f32>) {
    let cpu_chip = |h: &&Hwmon| {
        matches!(
            h.name.as_str(),
            "k10temp" | "coretemp" | "zenpower" | "cpu_thermal" | "acpitz"
        )
    };
    let temp = s
        .sensors
        .iter()
        .filter(cpu_chip)
        .flat_map(|h| h.temps.iter())
        .find(|t| {
            ["Tctl", "Package", "CPU", "Tdie"]
                .iter()
                .any(|k| t.label.contains(k))
        })
        .or_else(|| {
            s.sensors
                .iter()
                .filter(cpu_chip)
                .flat_map(|h| h.temps.iter())
                .next()
        })
        .map(|t| t.celsius);
    let fan = s
        .sensors
        .iter()
        .flat_map(|h| h.fans.iter())
        .map(|f| f.rpm)
        .find(|r| *r > 0);
    let power = s
        .sensors
        .iter()
        .filter(cpu_chip)
        .flat_map(|h| h.power.iter())
        .map(|(_, w)| *w)
        .next();
    (temp, fan, power)
}

/// The GPU's temperature, hottest sensor first.
fn gpu_temp(g: &Gpu) -> Option<f32> {
    g.temp_edge.or(g.temp_hotspot)
}

fn box_<'a>(title: &str, meta: Vec<Seg>, body: El<'a>) -> haiiro_iced::Frame<'a, Message> {
    let head = row![Space::new().width(Length::Fill), container(code(meta)),];
    frame(title)
        .padding(Padding::from([8., 10.]))
        .gap(6.)
        .width(Length::Fill)
        .push(head)
        .push(body)
}

fn labelled<'a>(name: &str, bar_el: El<'a>, value: Vec<Seg>, bar_width: f32) -> El<'a> {
    labelled_w(name, 6, bar_el, value, bar_width)
}

/// Like [`labelled`], with a label column of `cells` cells.
fn labelled_w<'a>(name: &str, cells: usize, bar_el: El<'a>, value: Vec<Seg>, bar_width: f32) -> El<'a> {
    row![
        code(vec![seg(fmt::pad(name, cells), Ink::Muted)]),
        container(bar_el).width(bar_width),
        container(code(value))
            .width(Length::Fill)
            .align_right(Length::Fill),
    ]
    .spacing(8.)
    .align_y(Alignment::Center)
    .into()
}

impl App {
    pub fn overview_view(&self) -> El<'_> {
        let l = &self.layout;
        let mut page = column![]
            .spacing(10.)
            .padding(PAD)
            .height(Length::Fill)
            .width(Length::Fill);
        let mut any = false;
        if l.shown("cpu") {
            any = true;
            page = page.push(self.cpu_box().height(Length::FillPortion(5)));
        }
        let mid: Vec<El<'_>> = [
            l.shown("memory")
                .then(|| self.memory_box().height(Length::Fill).into()),
            l.shown("gpu").then(|| self.gpu_box().height(Length::Fill).into()),
            l.shown("network")
                .then(|| self.network_box().height(Length::Fill).into()),
        ]
        .into_iter()
        .flatten()
        .collect();
        if !mid.is_empty() {
            any = true;
            page = page.push(
                IRow::with_children(mid)
                    .spacing(10.)
                    .height(Length::FillPortion(5)),
            );
        }
        let low: Vec<El<'_>> = [
            l.shown("disks").then(|| {
                self.disks_box()
                    .height(Length::Fill)
                    .width(Length::FillPortion(2))
                    .into()
            }),
            l.shown("processes").then(|| {
                self.top_box()
                    .height(Length::Fill)
                    .width(Length::FillPortion(3))
                    .into()
            }),
        ]
        .into_iter()
        .flatten()
        .collect();
        if !low.is_empty() {
            any = true;
            page = page.push(
                IRow::with_children(low)
                    .spacing(10.)
                    .height(Length::FillPortion(5)),
            );
        }
        if !any {
            page = page.push(text(Role::Body, "every box is hidden: b brings them back").ink(Ink::Muted));
        }
        page.into()
    }

    fn cpu_box(&self) -> haiiro_iced::Frame<'_, Message> {
        let s = &self.snap;
        let cpu = s.cpu.clone().unwrap_or_default();
        let freq = cpu.cores.iter().filter_map(|c| c.freq_mhz).max();
        let mut meta = vec![seg(format!("{} threads", cpu.cores.len()), Ink::Muted)];
        if let Some(f) = freq {
            meta.push(seg(format!(" · {}", fmt::ghz(f)), Ink::Muted));
        }
        if let Some(p) = &cpu.pressure {
            meta.push(seg(format!(" · pressure {:.1}%", p.some.avg10), Ink::Muted));
        }
        let (temp, fan, power) = cpu_sensors(s);
        let mut line: Vec<Seg> = Vec::new();
        if let Some(t) = temp {
            line.push(seg("temp ", Ink::Muted));
            line.push(seg(format!("{t:.0}°   "), fmt::temp_ink(t)));
        }
        if let Some(f) = fan {
            line.push(seg("fan ", Ink::Muted));
            line.push(seg(format!("{f} rpm   "), Ink::Text));
        }
        if let Some(w) = power {
            line.push(seg("power ", Ink::Muted));
            line.push(seg(format!("{w:.0} W"), Ink::Text));
        }
        let minutes = self.history.cpu.len() as f64 * self.config.every().as_secs_f64() / 60.;
        let big = row![
            text(Role::Nav, fmt::percent(cpu.load as f32)).ink(fmt::tone(cpu.load as f32)),
            container(code(line)).padding(Padding::from([10., 16.])),
            Space::new().width(Length::Fill),
            code(vec![seg(format!("last {}", minutes_word(minutes)), Ink::Muted)]),
        ]
        .align_y(Alignment::Start);
        let values: Vec<f32> = self.history.cpu.iter().copied().collect();
        let left = column![big, graph(values, 96., fmt::tone)]
            .spacing(6.)
            .width(Length::FillPortion(3));
        let per_row = if cpu.cores.len() > 16 { 4 } else { 2 };
        let mut grid = column![].spacing(6.);
        for chunk in cpu.cores.chunks(per_row) {
            let mut r = IRow::new().spacing(14.);
            for c in chunk {
                r = r.push(
                    row![
                        code(vec![seg(fmt::pad_left(&c.index.to_string(), 2), Ink::Subtle)]),
                        bar(c.load),
                        code(vec![seg(
                            fmt::pad_left(&fmt::percent(c.load), 4),
                            fmt::tone(c.load)
                        )]),
                    ]
                    .spacing(8.)
                    .align_y(Alignment::Center)
                    .width(Length::FillPortion(1)),
                );
            }
            for _ in chunk.len()..per_row {
                r = r.push(Space::new().width(Length::FillPortion(1)));
            }
            grid = grid.push(r);
        }
        box_(
            "cpu",
            meta,
            row![left, container(grid).width(Length::FillPortion(2))]
                .spacing(24.)
                .into(),
        )
    }

    fn memory_box(&self) -> haiiro_iced::Frame<'_, Message> {
        let m = self.snap.memory.clone().unwrap_or_default();
        let total = m.total.max(1) as f32;
        let used = m.used as f32 / total;
        let cache = (m.cached + m.buffers) as f32 / total;
        let swap = m.swap_used as f32 / m.swap_total.max(1) as f32;
        let mut body = column![
            labelled(
                "ram",
                bar(used),
                vec![seg(fmt::kib(m.used), fmt::tone(used))],
                140.,
            ),
            labelled(
                "cache",
                bar_in(cache, Ink::Iris),
                vec![seg(fmt::kib(m.cached + m.buffers), Ink::Text)],
                140.
            ),
            labelled(
                "swap",
                bar(swap),
                vec![seg(
                    format!("{} / {}", fmt::kib(m.swap_used), fmt::kib(m.swap_total)),
                    Ink::Text,
                )],
                140.,
            ),
        ]
        .spacing(6.);
        if let Some(z) = m.zram.first() {
            body = body.push(labelled(
                "zram",
                bar_in(z.original as f32 / z.disksize.max(1) as f32, Ink::Foam),
                vec![seg(
                    format!("{} → {}", fmt::kib(z.original), fmt::kib(z.compressed)),
                    Ink::Text,
                )],
                140.,
            ));
        }
        let values: Vec<f32> = self.history.mem.iter().copied().collect();
        body = body
            .push(Space::new().height(Length::Fill))
            .push(graph_in(values, 44., Ink::Iris));
        box_(
            "memory",
            vec![seg(format!("{} total", fmt::kib(m.total)), Ink::Muted)],
            body.into(),
        )
    }

    fn gpu_box(&self) -> haiiro_iced::Frame<'_, Message> {
        let Some(g) = self.snap.gpus.first() else {
            return box_("gpu", vec![], code(vec![seg("no gpu found", Ink::Muted)]));
        };
        let busy = g.busy.unwrap_or(0.);
        let mut body = column![labelled(
            "busy",
            bar(busy),
            vec![seg(fmt::percent(busy), fmt::tone(busy))],
            140.
        )]
        .spacing(6.);
        if let (Some(u), Some(t)) = (g.vram_used, g.vram_total) {
            let f = u as f32 / t.max(1) as f32;
            body = body.push(labelled(
                "vram",
                bar(f),
                vec![seg(
                    format!("{} / {}", fmt::size(u as f64), fmt::size(t as f64)),
                    Ink::Text,
                )],
                140.,
            ));
        }
        let mut line = Vec::new();
        if let Some(t) = gpu_temp(g) {
            line.push(seg("temp ", Ink::Muted));
            line.push(seg(format!("{t:.0}°   "), fmt::temp_ink(t)));
        }
        if let Some(w) = g.power {
            line.push(seg("power ", Ink::Muted));
            line.push(seg(format!("{w:.0} W   "), Ink::Text));
        }
        if let Some(c) = g.gfx_clock {
            line.push(seg("clock ", Ink::Muted));
            line.push(seg(fmt::ghz(c), Ink::Text));
        }
        if !line.is_empty() {
            body = body.push(code(line));
        }
        let mut by_gpu: Vec<&hecate_sysinfo::Process> = self
            .procs()
            .iter()
            .filter(|p| p.gpu.as_ref().is_some_and(|g| g.busy > 0.005))
            .collect();
        by_gpu.sort_by(|a, b| {
            let (x, y) = (
                a.gpu.as_ref().map_or(0., |g| g.busy),
                b.gpu.as_ref().map_or(0., |g| g.busy),
            );
            y.total_cmp(&x)
        });
        if !by_gpu.is_empty() {
            let mut top = vec![seg(fmt::pad("top", 6), Ink::Muted)];
            for p in by_gpu.iter().take(3) {
                let b = p.gpu.as_ref().map_or(0., |g| g.busy);
                top.push(seg(format!("{} ", fmt::fit(&p.name, 12)), Ink::Text));
                top.push(seg(format!("{}  ", fmt::percent(b)), fmt::tone(b)));
            }
            body = body.push(code(top));
        }
        let values: Vec<f32> = self.history.gpu.iter().copied().collect();
        body = body
            .push(Space::new().height(Length::Fill))
            .push(graph(values, 44., fmt::tone));
        box_(
            "gpu",
            vec![seg(
                format!("{} · {}", g.info.vendor_name(), g.info.driver),
                Ink::Muted,
            )],
            body.into(),
        )
    }

    fn network_box(&self) -> haiiro_iced::Frame<'_, Message> {
        let Some(i) = self.snap.main_iface() else {
            return box_("network", vec![], code(vec![seg("no network", Ink::Muted)]));
        };
        let rx_peak = peak(&self.history.rx, 32. * 1024.);
        let tx_peak = peak(&self.history.tx, 32. * 1024.);
        let rx = tail(&self.history.rx, 120, rx_peak);
        let tx = tail(&self.history.tx, 120, tx_peak);
        let total = |v: u64| fmt::size(v as f64);
        let mut body = column![
            row![
                code(vec![seg(format!("↓ {}", fmt::rate_long(i.rx_bps)), Ink::Foam)]),
                container(code(vec![seg(
                    format!("peak {} · total {}", fmt::size(rx_peak), total(i.rx_total)),
                    Ink::Muted
                )]))
                .width(Length::Fill)
                .align_right(Length::Fill),
            ],
            graph_in(rx, 40., Ink::Foam),
            row![
                code(vec![seg(format!("↑ {}", fmt::rate_long(i.tx_bps)), Ink::Iris)]),
                container(code(vec![seg(
                    format!("peak {} · total {}", fmt::size(tx_peak), total(i.tx_total)),
                    Ink::Muted
                )]))
                .width(Length::Fill)
                .align_right(Length::Fill),
            ],
            graph_in(tx, 40., Ink::Iris),
        ]
        .spacing(4.);
        for other in self
            .snap
            .net
            .iter()
            .filter(|o| o.name != i.name && o.name != "lo" && (o.rx_bps + o.tx_bps) > 1.)
            .take(1)
        {
            body = body.push(code(vec![
                seg(format!("{}  ", other.name), Ink::Subtle),
                seg(
                    format!("↓ {}  ↑ {}", fmt::size(other.rx_bps), fmt::size(other.tx_bps)),
                    Ink::Muted,
                ),
            ]));
        }
        box_("network", vec![seg(i.name.clone(), Ink::Muted)], body.into())
    }

    fn disks_box(&self) -> haiiro_iced::Frame<'_, Message> {
        let s = &self.snap;
        let skip = [
            "tmpfs",
            "devtmpfs",
            "overlay",
            "squashfs",
            "efivarfs",
            "ramfs",
            "fuse.portal",
        ];
        let mounts: Vec<&hecate_sysinfo::Mount> = s
            .mounts
            .iter()
            .filter(|m| !skip.contains(&m.fstype.as_str()) && !m.path.starts_with("/nix/store"))
            .take(5)
            .collect();
        let mut body = column![].spacing(4.);
        for m in &mounts {
            let f = m.fraction();
            let dev = m.source.rsplit('/').next().unwrap_or(&m.source).to_owned();
            let io = s
                .disks
                .iter()
                .find(|d| !d.name.is_empty() && dev.starts_with(&d.name));
            body = body.push(labelled_w(
                &m.path,
                DISK_LABEL,
                bar(f),
                vec![seg(
                    format!("{} / {}", fmt::kib(m.used / 1024), fmt::kib(m.total / 1024)),
                    Ink::Text,
                )],
                140.,
            ));
            let mut line = vec![seg(format!("{dev} · {}", m.fstype), Ink::Subtle)];
            if let Some(d) = io {
                line.push(seg(
                    format!(
                        " · r {} · w {}",
                        fmt::rate_short(d.read_bps),
                        fmt::rate_short(d.write_bps)
                    ),
                    Ink::Subtle,
                ));
            }
            body = body.push(container(code(line)).padding(Padding {
                left: DISK_LABEL as f32 * ch_cells() + 8.,
                bottom: 4.,
                ..Padding::ZERO
            }));
        }
        if mounts.is_empty() {
            body = body.push(code(vec![seg("no disks found", Ink::Muted)]));
        }
        let pressure = s
            .pressure
            .as_ref()
            .and_then(|p| p.io)
            .map(|p| format!("io pressure {:.1}%", p.some.avg10))
            .unwrap_or_default();
        box_("disks", vec![seg(pressure, Ink::Muted)], body.into())
    }

    fn top_box(&self) -> haiiro_iced::Frame<'_, Message> {
        let mut by_cpu: Vec<&hecate_sysinfo::Process> = self.procs().iter().collect();
        by_cpu.sort_by(|a, b| b.cpu.total_cmp(&a.cpu).then(a.pid.cmp(&b.pid)));
        let running = self.procs().iter().filter(|p| p.state == 'R').count();
        let head = code(vec![seg(
            format!(
                "{}  {}{}{}{}{} UNIT",
                fmt::pad_left("PID", 7),
                fmt::pad("NAME", 24),
                fmt::pad("USER", 10),
                fmt::pad_left("CPU", 6),
                fmt::pad_left("MEM", 8),
                fmt::pad_left("GPU", 5),
            ),
            Ink::InkMuted,
        )]);
        let mut body = column![head].spacing(2.);
        for p in by_cpu.iter().take(7) {
            let user = self.users().name(p.uid);
            let gpu = p
                .gpu
                .as_ref()
                .filter(|g| g.busy >= 0.005)
                .map(|g| format!("{:.0}", g.busy * 100.))
                .unwrap_or_default();
            body = body.push(code(vec![
                seg(fmt::pad_left(&p.pid.to_string(), 7), Ink::Subtle),
                seg("  ", Ink::Text),
                seg(fmt::pad(&p.name, 24), Ink::Text),
                seg(
                    fmt::pad(&user, 10),
                    if p.uid == 0 { Ink::Gold } else { Ink::Muted },
                ),
                seg(fmt::pad_left(&fmt::share(p.cpu), 6), fmt::tone(p.cpu)),
                seg(fmt::pad_left(&fmt::kib(p.rss), 8), Ink::Text),
                seg(fmt::pad_left(&gpu, 5), Ink::Text),
                seg(
                    format!(
                        " {}",
                        p.unit.as_ref().map(|u| fmt::fit(&u.name, 22)).unwrap_or_default()
                    ),
                    Ink::Foam,
                ),
            ]));
        }
        box_(
            "processes",
            vec![seg(
                format!("{} · {running} running", self.procs().len()),
                Ink::Muted,
            )],
            body.into(),
        )
    }
}

const DISK_LABEL: usize = 12;

fn ch_cells() -> f32 {
    super::view::ch()
}

/// `4 min`, `40 s`.
fn minutes_word(minutes: f64) -> String {
    if minutes >= 1. {
        format!("{:.0} min", minutes)
    } else {
        format!("{:.0} s", minutes * 60.)
    }
}
