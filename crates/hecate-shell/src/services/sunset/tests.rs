use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::{mpsc, watch};
use tokio::time::Instant;

use super::*;
use crate::config::Config;
use crate::panels::widgets::sky::{self, Location};
use crate::panels::widgets::time::Local;

const LONDON: Location = Location {
    lat: 51.5,
    lon: -0.13,
};

fn hm(ms: i64) -> String {
    let t = Local::at(ms);
    format!("{:02}:{:02}", t.hour, t.minute)
}

#[test]
fn the_suns_times_stand_for_the_configured_ones() {
    let config = Config::default();
    let now = Local::at(Local::make(2026, 2, 10, 9, 0));
    assert_eq!(
        times(&config, None, &now),
        ("19:00".into(), "06:30".into(), false)
    );
    let (rise, set) = sky::sun(&Local::at(now.day_at(0, 12)), LONDON).unwrap();
    assert_eq!(times(&config, Some(LONDON), &now), (hm(set), hm(rise), true));
    // where the sun doesn't set, the configured times stand
    let north = Location { lat: 89.0, lon: 0.0 };
    let june = Local::at(Local::make(2026, 5, 21, 9, 0));
    assert!(!times(&config, Some(north), &june).2);
}

#[test]
fn it_wakes_at_the_next_of_the_two_times() {
    let at = |h, m| Local::make(2026, 2, 10, h, m);
    // on from 19:00, and on through 06:30: off the minute after
    assert_eq!(next_moment(at(12, 0), "19:00", "06:30"), Some(at(19, 0)));
    assert_eq!(
        next_moment(at(19, 0), "19:00", "06:30"),
        Some(Local::make(2026, 2, 11, 6, 31))
    );
    assert_eq!(next_moment(at(3, 0), "19:00", "06:30"), Some(at(6, 31)));
    assert_eq!(
        next_moment(at(23, 59), "19:00", "23:59"),
        Some(Local::make(2026, 2, 11, 0, 0))
    );
    assert_eq!(next_moment(at(12, 0), "late", "06:30"), None);
}

struct Rig {
    state: watch::Receiver<Arc<State>>,
    config: watch::Sender<Arc<Config>>,
    zone: mpsc::UnboundedSender<()>,
    asked: Arc<Mutex<Vec<(String, Instant)>>>,
    task: tokio::task::JoinHandle<()>,
}

/// The service with a stand-in for the city's look-up, which knows London only.
fn start(cache: std::path::PathBuf, f: impl FnOnce(&mut Config)) -> Rig {
    let mut config = Config::default();
    f(&mut config);
    let (config, seen) = watch::channel(Arc::new(config));
    let (tx, state) = watch::channel(Arc::new(State::default()));
    let (zone, mut zones) = mpsc::unbounded_channel();
    let asked: Arc<Mutex<Vec<(String, Instant)>>> = Default::default();
    let log = asked.clone();
    let look = Look {
        find: Arc::new(move |city: String| {
            log.lock().unwrap().push((city.clone(), Instant::now()));
            let found = (city == "London").then_some(LONDON);
            Box::pin(async move { found })
        }),
        cache,
    };
    let zones = futures::stream::poll_fn(move |cx| zones.poll_recv(cx));
    let task = tokio::spawn(follow(Publisher::new(tx), seen, look, zones));
    Rig {
        state,
        config,
        zone,
        asked,
        task,
    }
}

impl Rig {
    async fn until(&mut self, f: impl Fn(&State) -> bool) -> State {
        let found = tokio::time::timeout(Duration::from_secs(5), self.state.wait_for(|s| f(s))).await;
        State::clone(&found.expect("state").unwrap())
    }

    fn change(&self, f: impl FnOnce(&mut Config)) {
        self.config.send_modify(|c| f(Arc::make_mut(c)));
    }

    fn lookups(&self) -> usize {
        self.asked.lock().unwrap().len()
    }
}

fn following(c: &mut Config) {
    c.sunset.follow = true;
    c.bar.weather.enable = true;
    c.bar.weather.city = "London".into();
}

#[tokio::test(flavor = "multi_thread")]
async fn the_city_is_looked_up_only_when_following_the_sun_with_the_weather_on() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("sunset.json");
    let mut rig = start(cache.clone(), |c| {
        c.bar.weather.enable = true;
        c.bar.weather.city = "London".into();
    });
    let s = rig.until(|s| !s.from.is_empty()).await;
    assert_eq!(
        (s.from.as_str(), s.to.as_str(), s.by_sun),
        ("19:00", "06:30", false)
    );
    // following, but the weather (which sends the city out) is off
    rig.change(|c| {
        c.sunset.follow = true;
        c.bar.weather.enable = false;
    });
    rig.change(|c| c.light.night.from = "20:00".into());
    rig.until(|s| s.from == "20:00").await;
    assert_eq!(rig.lookups(), 0);
    rig.change(|c| c.bar.weather.enable = true);
    let s = rig.until(|s| s.by_sun).await;
    assert_ne!(s.from, "20:00");
    assert_eq!(rig.lookups(), 1);
    rig.task.abort();

    // the place is kept: the next run asks nobody
    let mut rig = start(cache, following);
    rig.until(|s| s.by_sun).await;
    assert_eq!(rig.lookups(), 0);
    // another city is looked up; not knowing it, the configured times stand
    rig.change(|c| c.bar.weather.city = "Atlantis".into());
    rig.until(|s| !s.by_sun).await;
    assert_eq!(rig.lookups(), 1);
    rig.task.abort();
}

#[tokio::test(start_paused = true)]
async fn a_look_up_that_fails_is_tried_less_and_less_and_then_left() {
    let dir = tempfile::tempdir().unwrap();
    let rig = start(dir.path().join("sunset.json"), |c| {
        following(c);
        c.bar.weather.city = "Atlantis".into();
    });
    let start = Instant::now();
    tokio::time::sleep(Duration::from_secs(48 * 3600)).await;
    let at: Vec<u64> = rig
        .asked
        .lock()
        .unwrap()
        .iter()
        .map(|(_, t)| t.duration_since(start).as_secs())
        .collect();
    assert_eq!(at, [0, 30, 150, 750, 4350]);
    rig.task.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_zone_is_a_reason_to_look_again() {
    let dir = tempfile::tempdir().unwrap();
    let mut rig = start(dir.path().join("sunset.json"), |_| {});
    let before = rig.until(|s| !s.from.is_empty()).await.turn;
    rig.zone.send(()).unwrap();
    rig.until(|s| s.turn > before).await;
    rig.task.abort();
}

#[test]
fn a_night_light_turned_off_in_the_evening_stays_off_at_sunrise() {
    use crate::panels::quick::toggles::Schedule;
    // a year of real sun times, sunrise a minute later than the day before on many of them
    let config = Config::default();
    let budapest = Location {
        lat: 47.5,
        lon: 19.04,
    };
    let mut now = Local::make(2026, 0, 1, 12, 0);
    let end = Local::make(2027, 0, 1, 12, 0);
    let mut schedule = Schedule::default();
    let mut on = false;
    let mut turned_off = false;
    while now < end {
        let day = Local::at(now);
        let (from, to, _) = times(&config, Some(budapest), &day);
        let minute = day.hour * 60 + day.minute;
        if let Some(want) = schedule.tick(minute, on, true, &from, &to) {
            assert!(
                !(turned_off && want),
                "back on at {}-{:02} {}, from {from} to {to}",
                day.month + 1,
                day.day,
                hm(now)
            );
            on = want;
        }
        turned_off = false;
        let next = next_moment(now, &from, &to).unwrap();
        // turned off by hand at 23:00, every evening it is on
        let evening = Local::make(day.year, day.month as i32, day.day as i32, 23, 0);
        if on && now < evening && evening < next {
            schedule.manual(23 * 60);
            on = false;
            turned_off = true;
        }
        now = next;
    }
}
