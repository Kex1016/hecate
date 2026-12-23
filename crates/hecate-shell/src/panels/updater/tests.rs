use super::*;

fn updater() -> Updater {
    Updater {
        probed: true,
        tool: "/bin/update-cakeos".into(),
        ..Updater::default()
    }
}

#[test]
fn a_wrong_password_sends_you_back_to_the_prompt() {
    let mut u = updater();
    u.open = true;
    u.applying = true;
    u.log.push("Sorry, try again.".into());
    assert_eq!(u.page(), Page::Progress);
    let _ = u.exited(1);
    assert_eq!((u.outcome, u.page()), (Outcome::WrongPassword, Page::Password));
}

#[test]
fn a_failure_names_what_went_wrong() {
    let mut u = updater();
    u.applying = true;
    u.log.push("!!! the build broke".into());
    let _ = u.exited(1);
    assert_eq!(u.outcome, Outcome::Failed);
    assert_eq!(u.result_line, "the build broke");
    let mut quiet = updater();
    quiet.applying = true;
    let _ = quiet.exited(3);
    assert_eq!(quiet.result_line, "The update failed (exit code 3)");
}

#[test]
fn a_boot_update_asks_for_a_restart() {
    let mut u = updater();
    u.applying = true;
    u.apply_mode = Mode::Boot;
    let _ = u.exited(0);
    assert_eq!(
        (u.outcome, u.result_line.as_str()),
        (Outcome::Ok, "Restart to finish the update")
    );
    assert_eq!(u.page(), Page::Progress);
}

#[test]
fn escape_goes_back_one_step_then_out() {
    let mut u = updater();
    u.open = true;
    u.mapped = true;
    u.step = Some(Page::Password);
    let _ = u.back();
    assert_eq!(u.page(), Page::Overview);
    assert!(u.open);
    let _ = u.back();
    assert!(!u.open);
}

#[test]
fn the_password_is_not_kept_after_it_is_sent() {
    let mut u = updater();
    u.password = String::from("hunter2").into();
    u.mode = Mode::Switch;
    let _ = u.submit();
    assert!(u.password.is_empty() && u.applying);
    assert_eq!(u.apply_mode, Mode::Switch);
    // an empty password is not sent
    let mut e = updater();
    let _ = e.submit();
    assert!(!e.applying);
}
