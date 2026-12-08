//! The pomodoro, stopwatch and countdown of `TimerService.qml`. Plain state and the clock passed
//! in, so the rules are tested without waiting. The panel keeps it ticking while the quick panel
//! is closed.

use crate::config::schema::Pomodoro;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Timers {
    pub pomodoro: PomodoroState,
    pub stopwatch: Stopwatch,
    pub countdown: Countdown,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PomodoroState {
    pub running: bool,
    pub is_break: bool,
    /// Seconds since the epoch the current lap started (moved on resume so `left` carries over).
    pub start: i64,
    pub cycle: i64,
    pub left: i64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Stopwatch {
    pub running: bool,
    /// 10 ms ticks since the epoch at which time 0 was.
    pub start: i64,
    /// Elapsed, in 10 ms.
    pub time: i64,
    pub laps: Vec<i64>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Countdown {
    pub running: bool,
    /// Total seconds.
    pub duration: i64,
    pub start: i64,
    pub left: i64,
}

/// What a tick wants said: a notification (and, with `sounds.pomodoro`, the alarm).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Alert {
    pub title: &'static str,
    pub message: String,
}

impl PomodoroState {
    pub fn long_break(&self, cfg: &Pomodoro) -> bool {
        self.is_break && self.cycle + 1 == cfg.cycles_before_long_break
    }

    pub fn lap(&self, cfg: &Pomodoro) -> i64 {
        if self.long_break(cfg) {
            cfg.long_break
        } else if self.is_break {
            cfg.break_time
        } else {
            cfg.focus
        }
    }

    /// `"focus"`, `"break"`, `"long break"`.
    pub fn phase(&self, cfg: &Pomodoro) -> &'static str {
        if self.long_break(cfg) {
            "long break"
        } else if self.is_break {
            "break"
        } else {
            "focus"
        }
    }
}

impl Timers {
    pub fn new(cfg: &Pomodoro) -> Timers {
        let mut t = Timers::default();
        t.pomodoro.left = cfg.focus;
        t
    }

    /// `refreshPomodoro`: move to the next lap when this one is over.
    pub fn refresh_pomodoro(&mut self, now_s: i64, cfg: &Pomodoro) -> Option<Alert> {
        let p = &mut self.pomodoro;
        let mut alert = None;
        if now_s >= p.start + p.lap(cfg) {
            p.is_break = !p.is_break;
            p.start = now_s;
            let message = if p.long_break(cfg) {
                format!("🌿 Long break: {} minutes", cfg.long_break / 60)
            } else if p.is_break {
                format!("☕ Break: {} minutes", cfg.break_time / 60)
            } else {
                format!("🔴 Focus: {} minutes", cfg.focus / 60)
            };
            alert = Some(Alert {
                title: "Pomodoro",
                message,
            });
            if !p.is_break {
                p.cycle = (p.cycle + 1) % cfg.cycles_before_long_break.max(1);
            }
        }
        p.left = p.lap(cfg) - (now_s - p.start);
        alert
    }

    pub fn toggle_pomodoro(&mut self, now_s: i64, cfg: &Pomodoro) {
        let p = &mut self.pomodoro;
        p.running = !p.running;
        if p.running {
            p.start = now_s + p.left - p.lap(cfg);
        }
    }

    pub fn reset_pomodoro(&mut self, now_s: i64, cfg: &Pomodoro) {
        let p = &mut self.pomodoro;
        p.running = false;
        p.is_break = false;
        p.start = now_s;
        p.cycle = 0;
        self.refresh_pomodoro(now_s, cfg);
    }

    pub fn refresh_stopwatch(&mut self, now_cs: i64) {
        self.stopwatch.time = now_cs - self.stopwatch.start;
    }

    pub fn toggle_stopwatch(&mut self, now_cs: i64) {
        let s = &mut self.stopwatch;
        if s.running {
            s.running = false;
        } else {
            if s.time == 0 {
                s.laps.clear();
            }
            s.running = true;
            s.start = now_cs - s.time;
        }
    }

    pub fn reset_stopwatch(&mut self) {
        self.stopwatch = Stopwatch::default();
    }

    pub fn lap(&mut self) {
        let t = self.stopwatch.time;
        self.stopwatch.laps.push(t);
    }

    pub fn refresh_countdown(&mut self, now_s: i64) -> Option<Alert> {
        let c = &mut self.countdown;
        if !c.running {
            return None;
        }
        let mut left = c.duration - (now_s - c.start);
        let mut alert = None;
        if left <= 0 {
            left = 0;
            c.running = false;
            c.duration = 0;
            alert = Some(Alert {
                title: "Timers",
                message: "⏰ Countdown finished".into(),
            });
        }
        c.left = left;
        alert
    }

    pub fn add_countdown_minutes(&mut self, minutes: i64) {
        let c = &mut self.countdown;
        c.duration += minutes * 60;
        if !c.running {
            c.left = c.duration;
        }
    }

    pub fn toggle_countdown(&mut self, now_s: i64) {
        let c = &mut self.countdown;
        if c.duration <= 0 {
            return;
        }
        c.running = !c.running;
        if c.running {
            c.start = now_s - (c.duration - c.left);
        }
    }

    pub fn reset_countdown(&mut self) {
        self.countdown = Countdown::default();
    }

    /// Something needs a one second tick.
    pub fn ticking(&self) -> bool {
        self.pomodoro.running || self.countdown.running
    }
}

/// `m:ss`, `TimerService.formatSeconds`.
pub fn format_seconds(total: i64) -> String {
    let s = total.max(0);
    format!("{}:{:02}", s / 60, s % 60)
}

/// `mm:ss.cc` for a time in 10 ms.
pub fn stopwatch_text(t: i64) -> String {
    let t = t.max(0);
    let (cs, s) = (t % 100, t / 100);
    format!("{:02}:{:02}.{:02}", s / 60, s % 60, cs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> Pomodoro {
        Pomodoro::default()
    }

    #[test]
    fn pomodoro_runs_focus_then_break() {
        let c = cfg();
        let mut t = Timers::new(&c);
        t.toggle_pomodoro(1000, &c);
        assert!(t.pomodoro.running);
        assert_eq!(t.refresh_pomodoro(1000, &c), None);
        assert_eq!(t.pomodoro.left, 1500);
        // 1500 s later the focus lap is over
        let alert = t.refresh_pomodoro(2500, &c).unwrap();
        assert_eq!(alert.message, "☕ Break: 5 minutes");
        assert!(t.pomodoro.is_break);
        assert_eq!(t.pomodoro.left, 300);
        // the break ends: focus again, and the cycle moved on
        let alert = t.refresh_pomodoro(2800, &c).unwrap();
        assert_eq!(alert.message, "🔴 Focus: 25 minutes");
        assert_eq!(t.pomodoro.cycle, 1);
    }

    #[test]
    fn the_last_cycle_ends_in_a_long_break() {
        let c = cfg();
        let mut t = Timers::new(&c);
        t.pomodoro.cycle = 3;
        t.pomodoro.start = 0;
        let alert = t.refresh_pomodoro(1500, &c).unwrap();
        assert_eq!(alert.message, "🌿 Long break: 15 minutes");
        assert_eq!(t.pomodoro.phase(&c), "long break");
    }

    #[test]
    fn pausing_keeps_the_time_left() {
        let c = cfg();
        let mut t = Timers::new(&c);
        t.toggle_pomodoro(0, &c);
        t.refresh_pomodoro(100, &c);
        t.toggle_pomodoro(100, &c);
        assert!(!t.pomodoro.running);
        assert_eq!(t.pomodoro.left, 1400);
        t.toggle_pomodoro(5000, &c);
        t.refresh_pomodoro(5000, &c);
        assert_eq!(t.pomodoro.left, 1400);
    }

    #[test]
    fn stopwatch_resumes_where_it_stopped() {
        let mut t = Timers::default();
        t.toggle_stopwatch(1000);
        t.refresh_stopwatch(1250);
        assert_eq!(t.stopwatch.time, 250);
        t.lap();
        t.toggle_stopwatch(1250);
        t.toggle_stopwatch(9000);
        t.refresh_stopwatch(9100);
        assert_eq!(t.stopwatch.time, 350);
        assert_eq!(t.stopwatch.laps, vec![250]);
        t.reset_stopwatch();
        assert_eq!(t.stopwatch, Stopwatch::default());
    }

    #[test]
    fn countdown_adds_minutes_and_finishes() {
        let mut t = Timers::default();
        t.toggle_countdown(0);
        assert!(!t.countdown.running, "nothing to count down");
        t.add_countdown_minutes(1);
        t.add_countdown_minutes(5);
        assert_eq!((t.countdown.duration, t.countdown.left), (360, 360));
        t.toggle_countdown(100);
        assert_eq!(t.refresh_countdown(160), None);
        assert_eq!(t.countdown.left, 300);
        let alert = t.refresh_countdown(500).unwrap();
        assert_eq!(alert.title, "Timers");
        assert!(!t.countdown.running);
        assert_eq!(t.countdown.duration, 0);
    }

    #[test]
    fn text_forms() {
        assert_eq!(format_seconds(65), "1:05");
        assert_eq!(format_seconds(-3), "0:00");
        assert_eq!(stopwatch_text(6150), "01:01.50");
    }
}
