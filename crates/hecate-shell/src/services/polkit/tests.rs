use std::sync::{Arc, Mutex};
use std::time::Duration;

use zbus::message::Header;

use super::*;
use crate::services::hub::Handle;
use crate::services::testing;

fn secret(text: &str) -> Secret {
    let mut s = Secret::new();
    s.push_str(text);
    s
}

#[test]
fn parses_the_helper() {
    assert_eq!(
        parse("PAM_PROMPT_ECHO_OFF Password: "),
        Some(Line::Prompt(Prompt {
            text: "Password: ".into(),
            echo: false
        }))
    );
    assert_eq!(
        parse("PAM_PROMPT_ECHO_ON Login\\072"),
        Some(Line::Prompt(Prompt {
            text: "Login:".into(),
            echo: true
        }))
    );
    assert_eq!(
        parse("PAM_TEXT_INFO a\\tb\\\\c\\\"d"),
        Some(Line::Info("a\tb\\c\"d".into()))
    );
    assert_eq!(parse("PAM_ERROR_MSG Sorry"), Some(Line::Error("Sorry".into())));
    assert_eq!(parse("SUCCESS"), Some(Line::Done(true)));
    assert_eq!(parse("FAILURE"), Some(Line::Done(false)));
    assert_eq!(parse("WHAT"), None);
    assert_eq!(unescape("caf\\303\\251"), "café");
}

#[test]
fn identities_become_users_me_first() {
    let me = unsafe { libc::getuid() };
    let id = |kind: &str, key: &str, v: u32| {
        (
            kind.to_string(),
            HashMap::from([(key.to_string(), OwnedValue::from(v))]),
        )
    };
    let u = users(&[
        id("unix-user", "uid", 0),
        id("unix-user", "uid", me),
        id("unix-user", "uid", me),
    ]);
    assert_eq!(u[0].uid, me);
    assert_eq!(u.iter().filter(|x| x.uid == me).count(), 1, "no duplicates");
    assert!(users(&[id("unix-netgroup", "name", 1)]).is_empty());
}

#[derive(Default)]
struct Registered {
    agents: Vec<(String, String, String, String)>, // sender, subject kind, session id, path
}

struct FakeAuthority(Arc<Mutex<Registered>>);

#[interface(name = "org.freedesktop.PolicyKit1.Authority")]
impl FakeAuthority {
    fn register_authentication_agent(
        &self,
        #[zbus(header)] header: Header<'_>,
        subject: (String, HashMap<String, OwnedValue>),
        _locale: String,
        path: String,
    ) {
        let session = subject
            .1
            .get("session-id")
            .and_then(|v| String::try_from(v.try_clone().ok()?).ok())
            .unwrap_or_default();
        let sender = header.sender().map(|s| s.to_string()).unwrap_or_default();
        self.0
            .lock()
            .unwrap()
            .agents
            .push((sender, subject.0, session, path));
    }
}

/// Registers for the session, relays prompts and answers to the helper, retries a wrong
/// password, cancels from either side, and queues a second request.
#[tokio::test(flavor = "multi_thread")]
async fn authenticates_through_the_helper() {
    let Some(bus) = testing::bus() else { return };
    let registered = Arc::new(Mutex::new(Registered::default()));
    let peer = testing::peer(bus, &[AUTHORITY]).await;
    peer.object_server()
        .at(AUTHORITY_PATH, FakeAuthority(registered.clone()))
        .await
        .unwrap();

    let h = Handle::<Polkit>::get();
    h.wait_for(Duration::from_secs(5), |s| s.status == Status::Ready)
        .await
        .expect("registered");
    let (agent, kind, session, path) = registered.lock().unwrap().agents[0].clone();
    assert_eq!(
        (kind.as_str(), session.as_str(), path.as_str()),
        ("unix-session", "test-session", PATH)
    );

    let me = unsafe { libc::getuid() };
    let name = user_name(me).expect("the test user has a name");
    let client = testing::client(bus).await;
    let begin = |cookie: &'static str| {
        let client = client.clone();
        let agent = agent.clone();
        tokio::spawn(async move {
            let identities = vec![(
                "unix-user".to_string(),
                HashMap::from([("uid".to_string(), Value::from(me))]),
            )];
            client
                .call_method(
                    Some(agent.as_str()),
                    PATH,
                    Some("org.freedesktop.PolicyKit1.AuthenticationAgent"),
                    "BeginAuthentication",
                    &(
                        "org.example.reboot",
                        "Authentication is required to reboot.",
                        "system-reboot",
                        HashMap::<&str, &str>::new(),
                        cookie,
                        identities,
                    ),
                )
                .await
                .map(|_| ())
        })
    };

    // A wrong password, then the right one.
    let first = begin("cookie-1");
    let s = h
        .wait_for(Duration::from_secs(5), |s| {
            s.request
                .as_ref()
                .is_some_and(|r| r.prompt.is_some() && r.info.is_some())
        })
        .await
        .expect("asked for a password");
    let r = s.request.clone().unwrap();
    assert_eq!(r.clean_message(), "Authentication is required to reboot");
    assert_eq!(r.users[r.user].name, name);
    assert_eq!(
        r.prompt,
        Some(Prompt {
            text: "Password: ".into(),
            echo: false
        })
    );
    assert_eq!(r.info.as_deref(), Some("Hello there"));
    let serial = r.serial;
    h.send(Command::Submit(secret("wrong")));
    let s = h
        .wait_for(Duration::from_secs(5), |s| {
            s.request
                .as_ref()
                .is_some_and(|r| r.failures == 1 && r.prompt.is_some())
        })
        .await
        .expect("asked again after a wrong password");
    let r = s.request.clone().unwrap();
    assert_eq!(r.serial, serial, "the same request");
    assert_eq!(r.error.as_deref(), Some("Wrong password"));

    // A second request waits behind the first.
    let second = begin("cookie-2");
    h.wait_for(Duration::from_secs(5), |s| s.queued == 1)
        .await
        .expect("queued");
    h.send(Command::Submit(secret("hunter2")));
    first.await.unwrap().expect("authenticated");

    // The second: cancelled by the user.
    h.wait_for(Duration::from_secs(5), |s| {
        s.request
            .as_ref()
            .is_some_and(|r| r.serial != serial && r.prompt.is_some())
    })
    .await
    .expect("the queued request comes up");
    h.send(Command::Cancel);
    let e = second.await.unwrap().expect_err("cancelled");
    assert!(e.to_string().contains("Cancelled"), "{e}");

    // The third: cancelled by polkit.
    let third = begin("cookie-3");
    h.wait_for(Duration::from_secs(5), |s| s.request.is_some())
        .await
        .expect("third");
    client
        .call_method(
            Some(agent.as_str()),
            PATH,
            Some("org.freedesktop.PolicyKit1.AuthenticationAgent"),
            "CancelAuthentication",
            &("cookie-3",),
        )
        .await
        .unwrap();
    let e = third.await.unwrap().expect_err("cancelled");
    assert!(e.to_string().contains("Cancelled"), "{e}");
    let s = h.wait_for(Duration::from_secs(5), |s| s.request.is_none()).await;
    assert!(s.is_some(), "nothing left");

    // A helper that quits at once is retried after 1 s and 2 s, then the request fails.
    let started = std::time::Instant::now();
    let e = begin("broken").await.unwrap().expect_err("gave up");
    assert!(e.to_string().contains("Failed"), "{e}");
    assert!(
        started.elapsed() >= Duration::from_millis(2900),
        "backed off: {:?}",
        started.elapsed()
    );
    assert!(
        h.wait_for(Duration::from_secs(5), |s| s.request.is_none())
            .await
            .is_some()
    );

    // So is one that fails without asking (an account faillock locked): no run after run.
    let started = std::time::Instant::now();
    let locked = begin("locked");
    let s = h
        .wait_for(Duration::from_secs(5), |s| {
            s.request.as_ref().is_some_and(|r| r.error.is_some())
        })
        .await
        .expect("PAM's words are shown");
    let r = s.request.clone().unwrap();
    assert_eq!(
        (r.error.as_deref(), r.failures),
        (Some("The account is locked"), 0)
    );
    let e = tokio::time::timeout(Duration::from_secs(20), locked)
        .await
        .expect("it gives up")
        .unwrap()
        .expect_err("gave up");
    assert!(e.to_string().contains("The account is locked"), "{e}");
    assert!(started.elapsed() >= Duration::from_millis(2900));

    // The helper got the user and each cookie on stdin (two runs for the first: one retry).
    let log = std::fs::read_to_string(testing::polkit_log()).unwrap();
    let runs: Vec<&str> = log.lines().collect();
    assert_eq!(runs[0], format!("{name} cookie-1"));
    assert_eq!(runs[1], format!("{name} cookie-1"));
    assert_eq!(runs[2], format!("{name} cookie-2"));
    assert_eq!(runs.iter().filter(|r| r.ends_with(" locked")).count(), 3);
}
