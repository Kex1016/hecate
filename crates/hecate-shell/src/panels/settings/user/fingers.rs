//! Fingerprints, through fprintd (`net.reactivated.Fprint` on the system bus).
//!
//! fprintd asks for your password by itself, with the shell's own password dialog, before a finger
//! is saved or removed. It is only started when the page is shown, and ends by itself when idle.

use std::time::Duration;

use futures::{Stream, StreamExt};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use zbus::proxy::{CacheProperties, MethodFlags};
use zbus::zvariant::OwnedObjectPath;
use zbus::{Connection, Proxy};

use super::picture::gone;
use crate::services::dbus::all_signals;

/// fprintd's names and ours, the likeliest first.
pub const FINGERS: [(&str, &str); 10] = [
    ("right-index-finger", "right index"),
    ("left-index-finger", "left index"),
    ("right-thumb", "right thumb"),
    ("left-thumb", "left thumb"),
    ("right-middle-finger", "right middle"),
    ("left-middle-finger", "left middle"),
    ("right-ring-finger", "right ring"),
    ("left-ring-finger", "left ring"),
    ("right-little-finger", "right little"),
    ("left-little-finger", "left little"),
];

/// Our name for one of fprintd's fingers.
pub fn name(finger: &str) -> &str {
    FINGERS
        .iter()
        .find(|(id, _)| *id == finger)
        .map_or(finger, |(_, n)| *n)
}

/// What there is to log in with.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Reader {
    /// Not asked yet.
    #[default]
    Unknown,
    /// No reader, or no fprintd.
    Missing,
    /// The fingers saved for you (fprintd's names).
    Saved(Vec<String>),
    /// It is there but did not answer.
    Broken(String),
}

const FPRINTD: &str = "net.reactivated.Fprint";
/// Your own account, whoever fprintd sees asking.
const ME: &str = "";
/// How long fprintd gets to let go of the reader.
const LET_GO: Duration = Duration::from_secs(3);
/// How long looking may take: fprintd starts, and may have to wake the reader.
const LOOK: Duration = Duration::from_secs(15);

fn error_name(e: &zbus::Error) -> &str {
    match e {
        zbus::Error::MethodError(name, ..) => name.as_str(),
        zbus::Error::FDO(e) if matches!(**e, zbus::fdo::Error::ServiceUnknown(_)) => {
            "org.freedesktop.DBus.Error.ServiceUnknown"
        }
        _ => "",
    }
}

/// fprintd's errors in words.
fn words(e: &zbus::Error) -> String {
    let name = error_name(e);
    match name.rsplit('.').next().unwrap_or_default() {
        "PermissionDenied" | "AccessDenied" => "it needs your password".into(),
        "AlreadyInUse" => "something else is using the reader".into(),
        "NoSuchDevice" | "ServiceUnknown" | "NameHasNoOwner" => "no reader found".into(),
        _ => match e {
            zbus::Error::MethodError(_, Some(text), _) => text.clone(),
            e => e.to_string(),
        },
    }
}

/// The reader fprintd would use; `None` without one.
async fn device(conn: &Connection) -> zbus::Result<Option<Proxy<'static>>> {
    let manager = Proxy::new(
        conn,
        FPRINTD,
        "/net/reactivated/Fprint/Manager",
        "net.reactivated.Fprint.Manager",
    )
    .await?;
    let path: OwnedObjectPath = match manager.call("GetDefaultDevice", &()).await {
        Ok(p) => p,
        Err(e) if error_name(&e).ends_with(".NoSuchDevice") => return Ok(None),
        // no fprintd on this system
        Err(e) if error_name(&e).ends_with(".ServiceUnknown") => return Ok(None),
        Err(e) => return Err(e),
    };
    zbus::proxy::Builder::new(conn)
        .destination(FPRINTD)?
        .path(path)?
        .interface("net.reactivated.Fprint.Device")?
        .cache_properties(CacheProperties::No)
        .build()
        .await
        .map(Some)
}

/// A call that may ask for your password first.
async fn call<B>(dev: &Proxy<'_>, method: &str, body: &B) -> zbus::Result<()>
where
    B: serde::Serialize + zbus::zvariant::DynamicType,
{
    dev.call_with_flags::<_, _, ()>(method, MethodFlags::AllowInteractiveAuth.into(), body)
        .await
        .map(|_| ())
}

/// The reader and your saved fingers.
pub async fn list() -> Reader {
    let look = async {
        let conn = Connection::system().await?;
        let Some(dev) = device(&conn).await? else {
            return Ok(Reader::Missing);
        };
        match dev.call::<_, _, Vec<String>>("ListEnrolledFingers", &ME).await {
            Ok(v) => Ok(Reader::Saved(v)),
            Err(e) if error_name(&e).ends_with(".NoEnrolledPrints") => Ok(Reader::Saved(Vec::new())),
            Err(e) => Err(e),
        }
    };
    match tokio::time::timeout(LOOK, look).await {
        Ok(Ok(r)) => r,
        Ok(Err(e)) => {
            tracing::warn!("fingerprints: {e}");
            Reader::Broken(words(&e))
        }
        Err(_) => Reader::Broken("the reader does not answer".into()),
    }
}

/// Forgets one finger.
pub async fn remove(finger: String) -> Result<(), String> {
    let conn = Connection::system().await.map_err(|e| words(&e))?;
    let dev = device(&conn)
        .await
        .map_err(|e| words(&e))?
        .ok_or("no reader found")?;
    call(&dev, "Claim", &ME).await.map_err(|e| words(&e))?;
    let done = call(&dev, "DeleteEnrolledFinger", &finger.as_str()).await;
    let _ = tokio::time::timeout(LET_GO, call(&dev, "Release", &())).await;
    done.map_err(|e| words(&e))
}

/// What happens while a finger is learnt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Touch {
    /// The reader waits for the first of `stages` touches.
    Ready {
        stages: u32,
    },
    /// One touch was good.
    Good,
    /// It was not, and this is what to do.
    Again(&'static str),
    Done,
    Failed(String),
}

/// What one `EnrollStatus` means: the touch, and whether it was the last word.
fn touch(result: &str, done: bool) -> Touch {
    match result {
        "enroll-completed" => Touch::Done,
        "enroll-stage-passed" => Touch::Good,
        "enroll-duplicate" => Touch::Failed("that finger is already saved".into()),
        "enroll-data-full" => Touch::Failed("the reader is full, remove a finger first".into()),
        "enroll-disconnected" => Touch::Failed("the reader was unplugged".into()),
        _ if done => Touch::Failed("the reader could not save it, try again".into()),
        "enroll-finger-not-centered" => Touch::Again("lift, and touch the middle of the reader"),
        "enroll-remove-and-retry" => Touch::Again("lift your finger, then touch again"),
        "enroll-swipe-too-short" => Touch::Again("that was too short, swipe slower"),
        _ => Touch::Again("lift, and touch again"),
    }
}

/// Learns a finger: the stream ends after `Done` or `Failed`. Dropping it stops the reader, and
/// nothing is kept.
pub fn learn(finger: String) -> impl Stream<Item = Touch> + Send + 'static {
    let (tx, rx) = unbounded_channel();
    crate::services::hub::runtime().spawn(async move {
        if let Err(e) = teach(&finger, &tx).await {
            tracing::warn!("fingerprints: {finger}: {e}");
            let _ = tx.send(Touch::Failed(words(&e)));
        }
    });
    futures::stream::unfold(rx, |mut rx| async move { rx.recv().await.map(|t| (t, rx)) })
}

async fn teach(finger: &str, tx: &UnboundedSender<Touch>) -> zbus::Result<()> {
    // a connection of its own: should all else fail, fprintd lets go when it closes
    let conn = Connection::system().await?;
    let Some(dev) = device(&conn).await? else {
        let _ = tx.send(Touch::Failed("no reader found".into()));
        return Ok(());
    };
    let mut signals = all_signals(&conn, FPRINTD, "/net/reactivated/Fprint").await?;
    let mut gone = gone(&conn, FPRINTD).await?;
    tokio::select! {
        r = call(&dev, "Claim", &ME) => r?,
        () = tx.closed() => return Ok(()),
    }
    let started = tokio::select! {
        r = call(&dev, "EnrollStart", &finger) => r,
        () = tx.closed() => Ok(()),
    };
    let out = match started {
        Ok(()) => {
            // only known while the reader is claimed
            let stages: i32 = dev.get_property("num-enroll-stages").await.unwrap_or(0);
            let _ = tx.send(Touch::Ready {
                stages: stages.clamp(1, 40) as u32,
            });
            loop {
                let m = tokio::select! {
                    m = signals.next() => m,
                    _ = gone.next() => None,
                    () = tx.closed() => break,
                };
                let Some(m) = m else {
                    let _ = tx.send(Touch::Failed("the fingerprint service went away".into()));
                    return Ok(());
                };
                if m.header().member().is_none_or(|n| n.as_str() != "EnrollStatus") {
                    continue;
                }
                let Ok((result, done)) = m.body().deserialize::<(String, bool)>() else {
                    continue;
                };
                let t = touch(&result, done);
                let last = matches!(t, Touch::Done | Touch::Failed(_));
                let _ = tx.send(t);
                if last {
                    break;
                }
            }
            Ok(())
        }
        Err(e) => Err(e),
    };
    let _ = tokio::time::timeout(LET_GO, async {
        if out.is_ok() {
            let _ = call(&dev, "EnrollStop", &()).await;
        }
        let _ = call(&dev, "Release", &()).await;
    })
    .await;
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::testing;
    use std::sync::{Arc, Mutex};
    use zbus::object_server::SignalEmitter;
    use zbus::zvariant::OwnedObjectPath;

    /// What the stand-in reader does with a call to learn, and what it was asked.
    #[derive(Default)]
    struct World {
        reader: bool,
        saved: Vec<String>,
        /// The results it sends after `EnrollStart`.
        script: Vec<(&'static str, bool)>,
        calls: Vec<String>,
        claimed: bool,
    }

    struct Manager(Arc<Mutex<World>>);
    struct Device(Arc<Mutex<World>>);

    #[derive(Debug, zbus::DBusError)]
    #[zbus(prefix = "net.reactivated.Fprint.Error")]
    enum FpError {
        #[zbus(error)]
        ZBus(zbus::Error),
        NoSuchDevice(String),
        NoEnrolledPrints(String),
        ClaimDevice(String),
    }

    #[zbus::interface(name = "net.reactivated.Fprint.Manager")]
    impl Manager {
        fn get_default_device(&self) -> Result<OwnedObjectPath, FpError> {
            if self.0.lock().unwrap().reader {
                Ok(OwnedObjectPath::try_from("/net/reactivated/Fprint/Device/0").unwrap())
            } else {
                Err(FpError::NoSuchDevice("No devices available".into()))
            }
        }
    }

    impl Device {
        fn need_claim(&self) -> Result<(), FpError> {
            if self.0.lock().unwrap().claimed {
                Ok(())
            } else {
                Err(FpError::ClaimDevice("Device was not claimed before use".into()))
            }
        }
        fn note(&self, what: String) {
            self.0.lock().unwrap().calls.push(what);
        }
    }

    #[zbus::interface(name = "net.reactivated.Fprint.Device")]
    impl Device {
        #[zbus(property, name = "num-enroll-stages")]
        fn num_enroll_stages(&self) -> i32 {
            if self.0.lock().unwrap().claimed { 5 } else { -1 }
        }
        fn list_enrolled_fingers(&self, user: &str) -> Result<Vec<String>, FpError> {
            assert_eq!(user, "", "the caller's own account");
            let w = self.0.lock().unwrap();
            if w.saved.is_empty() {
                return Err(FpError::NoEnrolledPrints("Failed to discover prints".into()));
            }
            Ok(w.saved.clone())
        }
        fn claim(&self, user: &str) {
            self.0.lock().unwrap().claimed = true;
            self.note(format!("claim {user:?}"));
        }
        fn release(&self) -> Result<(), FpError> {
            self.need_claim()?;
            self.0.lock().unwrap().claimed = false;
            self.note("release".into());
            Ok(())
        }
        async fn enroll_start(
            &self,
            finger: &str,
            #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
        ) -> Result<(), FpError> {
            self.need_claim()?;
            self.note(format!("start {finger}"));
            let script = self.0.lock().unwrap().script.clone();
            for (result, done) in script {
                Self::enroll_status(&emitter, result, done).await?;
            }
            Ok(())
        }
        fn enroll_stop(&self) -> Result<(), FpError> {
            self.need_claim()?;
            self.note("stop".into());
            Ok(())
        }
        fn delete_enrolled_finger(&self, finger: &str) -> Result<(), FpError> {
            self.need_claim()?;
            self.note(format!("delete {finger}"));
            self.0.lock().unwrap().saved.retain(|f| f != finger);
            Ok(())
        }
        #[zbus(signal)]
        async fn enroll_status(e: &SignalEmitter<'_>, result: &str, done: bool) -> zbus::Result<()>;
    }

    fn calls(w: &Arc<Mutex<World>>) -> Vec<String> {
        std::mem::take(&mut w.lock().unwrap().calls)
    }

    async fn all(s: impl Stream<Item = Touch>) -> Vec<Touch> {
        tokio::time::timeout(Duration::from_secs(20), s.collect())
            .await
            .expect("it never ended")
    }

    #[test]
    fn a_reader_from_missing_to_forgotten() {
        let Some(bus) = testing::bus() else { return };
        crate::services::hub::runtime().block_on(async {
            assert_eq!(list().await, Reader::Missing, "no fprintd at all");

            let w = Arc::new(Mutex::new(World::default()));
            let conn = testing::client(bus).await;
            let os = conn.object_server();
            os.at("/net/reactivated/Fprint/Manager", Manager(w.clone()))
                .await
                .unwrap();
            os.at("/net/reactivated/Fprint/Device/0", Device(w.clone()))
                .await
                .unwrap();
            conn.request_name("net.reactivated.Fprint").await.unwrap();
            assert_eq!(list().await, Reader::Missing, "fprintd without a reader");
            assert!(matches!(
                all(learn("right-thumb".into())).await[..],
                [Touch::Failed(_)]
            ));

            w.lock().unwrap().reader = true;
            assert_eq!(list().await, Reader::Saved(vec![]));
            assert_eq!(calls(&w), Vec::<String>::new(), "looking claims nothing");

            // learning one: every touch in order, then the reader is let go
            w.lock().unwrap().script = vec![
                ("enroll-stage-passed", false),
                ("enroll-finger-not-centered", false),
                ("enroll-stage-passed", false),
                ("enroll-completed", true),
            ];
            let got = all(learn("right-middle-finger".into())).await;
            assert!(matches!(got[2], Touch::Again(_)), "{got:?}");
            let mut rest = got.clone();
            rest.remove(2);
            assert_eq!(
                rest,
                [Touch::Ready { stages: 5 }, Touch::Good, Touch::Good, Touch::Done]
            );
            assert_eq!(
                calls(&w),
                ["claim \"\"", "start right-middle-finger", "stop", "release"]
            );

            // refused by the reader
            w.lock().unwrap().script = vec![("enroll-duplicate", true)];
            let got = all(learn("left-thumb".into())).await;
            assert!(
                matches!(&got[1], Touch::Failed(m) if m.contains("already")),
                "{got:?}"
            );
            assert_eq!(calls(&w).last().map(String::as_str), Some("release"));

            // walked away from half-way: stopped and let go without being asked
            w.lock().unwrap().script = vec![("enroll-stage-passed", false)];
            let mut s = Box::pin(learn("left-thumb".into()));
            assert_eq!(s.next().await, Some(Touch::Ready { stages: 5 }));
            assert_eq!(s.next().await, Some(Touch::Good));
            drop(s);
            for _ in 0..200 {
                if !w.lock().unwrap().claimed {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            assert_eq!(calls(&w), ["claim \"\"", "start left-thumb", "stop", "release"]);

            // forgetting one
            w.lock().unwrap().saved = vec!["right-thumb".into(), "left-thumb".into()];
            assert_eq!(remove("right-thumb".into()).await, Ok(()));
            assert_eq!(calls(&w), ["claim \"\"", "delete right-thumb", "release"]);
            assert_eq!(list().await, Reader::Saved(vec!["left-thumb".into()]));

            // fprintd goes away while it learns: that is said, not waited out
            w.lock().unwrap().script = vec![];
            let mut s = Box::pin(learn("left-thumb".into()));
            assert_eq!(s.next().await, Some(Touch::Ready { stages: 5 }));
            conn.release_name("net.reactivated.Fprint").await.unwrap();
            assert!(matches!(all(s).await[..], [Touch::Failed(_)]));
        });
    }

    #[test]
    fn fingers_have_words() {
        assert_eq!(name("right-middle-finger"), "right middle");
        assert_eq!(name("sixth-finger"), "sixth-finger");
    }
}
