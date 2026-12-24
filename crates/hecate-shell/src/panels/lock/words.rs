//! What the authenticator asks and says, in the screen's words: the same on the lock and the
//! login screen.

use super::auth::{Ask, Auth};
use super::view::Shown;

/// Shown while the password has to be changed.
pub const EXPIRED: &str = "Your password has expired. Choose a new one.";
const EXPIRED_OLD: &str = "Your password has expired. Type it once more first.";
const STATUS: &str = "It wants a new word.";

/// The parts of the screen the conversation decides. The rest is the screen's own.
pub fn of(auth: &Auth) -> Shown {
    let (mut prompt, secret) = auth.prompt();
    let changes = if auth.ahead() {
        Some(Ask::Again)
    } else {
        auth.ask.filter(|a| a.changes())
    };
    if let Some(ask) = changes {
        // also while the answer is checked
        prompt = match ask {
            Ask::New => "new password",
            Ask::Again => "again",
            Ask::Old | Ask::Other => "current password",
        }
        .into();
    }
    let mut shown = Shown {
        prompt,
        secret,
        typed: if secret {
            "*".repeat(auth.typed.chars())
        } else {
            auth.typed.as_str().to_owned()
        },
        before: (changes == Some(Ask::Again)).then(|| "new password".into()),
        after: (changes == Some(Ask::New)).then(|| "again".into()),
        asks: auth.ask.is_some(),
        busy: auth.busy(),
        info: auth.info.clone(),
        failed: auth.failed,
        failure: auth.failure.clone(),
        ..Shown::default()
    };
    if let Some(ask) = changes {
        let said = shown.info.take().filter(|_| auth.info_is_error);
        shown.info = Some(if ask == Ask::Old { EXPIRED_OLD } else { EXPIRED }.into());
        shown.status = STATUS.into();
        if let Some(said) = said.filter(|s| !announces(s)) {
            shown.failed = true;
            (shown.failure, shown.advice) = if differ(&said) {
                (
                    Some("They differ.".into()),
                    Some("Type the new one again, twice.".into()),
                )
            } else {
                (Some(said), None)
            };
        }
    }
    shown
}

/// `pam_unix` saying why it asks ("You are required to change your password immediately …").
fn announces(said: &str) -> bool {
    let said = said.to_lowercase();
    said.contains("required to change") || said.contains("has expired")
}

/// The two new ones ("Sorry, passwords do not match.").
fn differ(said: &str) -> bool {
    let said = said.to_lowercase();
    said.contains("not match") || said.contains("don't match")
}

#[cfg(test)]
mod tests {
    use super::super::auth::{Effect, Event};
    use super::*;

    fn asked(what: &[Event]) -> Auth {
        let mut a = Auth::default();
        a.type_text("old");
        let Effect::Start(serial) = a.submit(false) else {
            panic!()
        };
        for e in what {
            let _ = a.event(serial, e.clone());
        }
        a
    }

    fn ask(text: &str) -> Event {
        Event::Prompt {
            text: text.into(),
            secret: true,
        }
    }

    #[test]
    fn an_expired_password_is_asked_for_in_two_lines() {
        let expired = Event::Error(
            "You are required to change your password immediately (administrator enforced).".into(),
        );
        let first = [ask("Password: "), expired];
        let now = of(&asked(&[&first[..], &[ask("New password: ")]].concat()));
        assert_eq!(
            (now.prompt.as_str(), now.before, now.after.as_deref()),
            ("new password", None, Some("again"))
        );
        assert!(now.asks && !now.failed, "being told why is no failure");
        assert_eq!(now.info.as_deref(), Some(EXPIRED));
        assert_eq!(now.status, STATUS);

        let now = of(&asked(&[&first[..], &[ask("Retype new password: ")]].concat()));
        assert_eq!(
            (now.prompt.as_str(), now.before.as_deref(), now.after),
            ("again", Some("new password"), None)
        );
    }

    #[test]
    fn what_was_wrong_with_the_new_one_is_said_in_the_system_s_words() {
        for (said, shown) in [
            (
                "Sorry, passwords do not match.",
                ("They differ.", Some("Type the new one again, twice.")),
            ),
            (
                "BAD PASSWORD: it is shorter than 8 characters",
                ("BAD PASSWORD: it is shorter than 8 characters", None),
            ),
        ] {
            let now = of(&asked(&[
                ask("Password: "),
                Event::Error(said.into()),
                ask("New password: "),
            ]));
            assert!(now.failed, "{said}");
            assert_eq!((now.failure.as_deref().unwrap(), now.advice.as_deref()), shown);
            assert_eq!(now.info.as_deref(), Some(EXPIRED));
        }
    }

    #[test]
    fn any_other_question_keeps_its_words() {
        let code = Event::Prompt {
            text: "Verification code:".into(),
            secret: false,
        };
        let now = of(&asked(&[
            ask("Password: "),
            Event::Info("Look at the app".into()),
            code,
        ]));
        assert_eq!(now.prompt, "verification code");
        assert_eq!(now.info.as_deref(), Some("Look at the app"));
        assert!(now.asks && !now.secret && !now.failed && now.after.is_none());
        assert!(!of(&Auth::default()).asks);
    }

    #[test]
    fn only_a_new_password_is_asked_for_as_one() {
        for (text, what) in [
            ("New password: ", Ask::New),
            ("Enter new UNIX password: ", Ask::New),
            ("Re-enter new password: ", Ask::Again),
            ("Retype new password: ", Ask::Again),
            ("(current) UNIX password: ", Ask::Old),
            ("New password for harold: ", Ask::New),
            ("One-time password (OATH) for `harold': ", Ask::Other),
            ("Password for newton: ", Ask::Other),
            ("Password for new: ", Ask::Other),
            ("Verification code: ", Ask::Other),
        ] {
            let a = asked(&[ask("Password: "), ask(text)]);
            assert_eq!(a.ask, Some(what), "{text}");
        }
        let code = of(&asked(&[
            ask("Password: "),
            ask("One-time password (OATH) for `harold': "),
        ]));
        assert_eq!(code.prompt, "one-time password (oath) for `harold'");
        assert_eq!((code.info, code.status.as_str()), (None, ""));
    }
}
