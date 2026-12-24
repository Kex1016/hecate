//! The night light's hours: the configured ones, or with `sunset.follow` from sunset to sunrise
//! where the weather's city is (no GPS). The city is sent out, to the weather's own service, only
//! while the weather is on; its place is kept, so that happens once per city.
//!
//! Nothing ticks: it sleeps until the next of the two times, a set clock or a new time zone, and
//! says so by [`State::turn`], at which the quick panel looks at the night light.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use futures::future::BoxFuture;
use futures::{Stream, StreamExt};
use iced::{Element, Task};
use tokio::sync::watch;
use tokio::time::Instant;

use crate::config::Config as Shell;
use crate::config::schema::section;
use crate::core::panel::{Ctx, Event, Panel};
use crate::core::surfaces::SurfaceKey;
use crate::panels::quick::toggles::minutes;
use crate::panels::widgets::sky::{self, Location};
use crate::panels::widgets::sources;
use crate::panels::widgets::state::state_dir;
use crate::panels::widgets::time::{Local, Ms};
use crate::services::hub::{Handle, Io, Publisher, Service};
use crate::services::notifications::wake;

#[cfg(test)]
mod tests;

section! {
    /// Sunset (`sunset`).
    pub struct Config {
        /// Night light from sunset to sunrise instead of the two times of `light.night`.
        follow: bool = false,
    }
}

pub struct Sunset;

#[derive(Debug)]
pub enum Command {}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {
    /// When night light starts and ends today, as "HH:mm". Empty until first worked out.
    pub from: String,
    pub to: String,
    /// They are the sun's times, not the configured ones.
    pub by_sun: bool,
    /// Counts the reasons to look at the night light: each of the two times, a set clock, a new
    /// time zone.
    pub turn: u64,
}

/// How a city is found, and where its place is kept.
struct Look {
    find: Arc<dyn Fn(String) -> BoxFuture<'static, Option<Location>> + Send + Sync>,
    cache: PathBuf,
}

/// How long after a failed look-up the next one is tried; after the last, not again until the
/// next moment or another city.
const RETRIES: [Duration; 4] = [
    Duration::from_secs(30),
    Duration::from_secs(2 * 60),
    Duration::from_secs(10 * 60),
    Duration::from_secs(60 * 60),
];

/// The city to follow the sun at, if the configuration asks for that and the night light runs by
/// itself. The weather has to be on: looking a city up sends it out.
fn city(config: &Shell) -> Option<String> {
    let weather = &config.bar.weather;
    let wanted = config.sunset.follow && config.light.night.automatic && weather.enable;
    let city = weather.city.trim();
    (wanted && !city.is_empty()).then(|| city.to_owned())
}

/// The hours on the day of `now`, for the sun at `place`, or the configured ones.
fn times(config: &Shell, place: Option<Location>, now: &Local) -> (String, String, bool) {
    let hm = |ms| {
        let t = Local::at(ms);
        format!("{:02}:{:02}", t.hour, t.minute)
    };
    match place.and_then(|p| sky::sun(&Local::at(now.day_at(0, 12)), p)) {
        Some((rise, set)) => (hm(set), hm(rise), true),
        None => (
            config.light.night.from.clone(),
            config.light.night.to.clone(),
            false,
        ),
    }
}

/// The next instant after `now` at which the night light changes: it goes on at `from` and is
/// still on through `to`.
fn next_moment(now: Ms, from: &str, to: &str) -> Option<Ms> {
    let moments = [minutes(from)?, minutes(to)? + 1];
    let day = Local::at(now);
    (0..=2)
        .flat_map(|ahead| {
            moments.map(|m| {
                Local::make(
                    day.year,
                    day.month as i32,
                    day.day as i32 + ahead,
                    (m / 60) as i32,
                    (m % 60) as i32,
                )
            })
        })
        .filter(|at| *at > now)
        .min()
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Kept {
    city: String,
    lat: f64,
    lon: f64,
}

fn kept(cache: &Path, city: &str) -> Option<Location> {
    let kept: Kept = serde_json::from_slice(&std::fs::read(cache).ok()?).ok()?;
    (kept.city == city).then_some(Location {
        lat: kept.lat,
        lon: kept.lon,
    })
}

fn keep(cache: &Path, city: &str, place: Location) {
    let kept = Kept {
        city: city.to_owned(),
        lat: place.lat,
        lon: place.lon,
    };
    let write = || -> std::io::Result<()> {
        if let Some(dir) = cache.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(cache, serde_json::to_vec(&kept)?)
    };
    if let Err(e) = write() {
        tracing::warn!("sunset: keeping the place: {e}");
    }
}

async fn follow(
    state: Publisher<State>,
    mut config: watch::Receiver<Arc<Shell>>,
    look: Look,
    zones: impl Stream<Item = ()>,
) {
    let clock = match wake::Clock::new() {
        Ok(clock) => clock,
        Err(e) => {
            tracing::warn!("sunset: no timer: {e}");
            return;
        }
    };
    let mut zones = std::pin::pin!(zones.fuse());
    let mut asked: Option<String> = None;
    let mut place = None;
    // when to look the city up next, and how often that has failed
    let mut again: Option<Instant> = None;
    let mut failed = 0;
    let mut turn = 0;
    loop {
        let now_config = config.borrow_and_update().clone();
        let wanted = city(&now_config);
        if wanted != asked {
            asked = wanted;
            failed = 0;
            place = asked.as_deref().and_then(|c| kept(&look.cache, c));
            again = (asked.is_some() && place.is_none()).then(Instant::now);
        }
        // say nothing before the first look-up has had its say, or the night light would
        // follow the configured times for a moment
        let waiting = again.is_some() && failed == 0;
        let moment = if waiting {
            None
        } else {
            let (from, to, by_sun) = times(&now_config, place, &Local::now());
            let automatic = now_config.light.night.automatic;
            let moment = next_moment(crate::panels::widgets::time::now_ms(), &from, &to);
            state.set(State {
                from,
                to,
                by_sun,
                turn,
            });
            moment.filter(|_| automatic)
        };
        let retry = async {
            match again {
                Some(at) => tokio::time::sleep_until(at).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            changed = config.changed() => if changed.is_err() { return },
            () = clock.at(moment) => {
                turn += 1;
                // a day has moved on: a look-up given up on is worth another go
                if asked.is_some() && place.is_none() && again.is_none() {
                    failed = 0;
                    again = Some(Instant::now());
                }
            }
            Some(()) = zones.next() => turn += 1,
            () = retry => {
                let Some(city) = asked.clone() else { continue };
                place = (look.find)(city.clone()).await;
                match place {
                    Some(place) => {
                        keep(&look.cache, &city, place);
                        again = None;
                    }
                    None => {
                        again = RETRIES.get(failed).map(|wait| Instant::now() + *wait);
                        failed += 1;
                    }
                }
            }
        }
    }
}

impl Service for Sunset {
    const NAME: &'static str = "sunset";
    type State = State;
    type Command = Command;

    async fn run(io: Io<Self>) {
        let look = Look {
            find: Arc::new(|city| {
                Box::pin(async move {
                    let found = sources::weather(city, None, false).await?;
                    Some(Location {
                        lat: found.lat?,
                        lon: found.lon?,
                    })
                })
            }),
            cache: state_dir().join("user/sunset.json"),
        };
        follow(io.state, io.config, look, wake::zones()).await;
    }
}

/// Holds the service while switched on, so it runs whether or not anything shows it.
#[derive(Default)]
pub struct Target(Option<Handle<Sunset>>);

#[derive(Debug, Clone)]
pub enum Message {}

impl Panel for Target {
    type Message = Message;

    fn name(&self) -> &'static str {
        "sunset"
    }

    fn view<'a>(&'a self, _: &SurfaceKey, _: &'a Ctx) -> Element<'a, Message> {
        iced::widget::Space::new().into()
    }

    fn update(&mut self, message: Message, _: &Ctx) -> Task<Message> {
        match message {}
    }

    fn event(&mut self, event: &Event, _: &Ctx) -> Task<Message> {
        if let Event::Enabled(on) = event {
            self.0 = on.then(Handle::get);
        }
        Task::none()
    }
}
