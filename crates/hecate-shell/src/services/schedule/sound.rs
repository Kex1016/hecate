//! The two sounds reminders and alarms make.

/// `bell` or `chime`, as the freedesktop sound theme names them.
pub const SOUNDS: [&str; 2] = ["bell", "chime"];

fn theme_name(name: &str) -> &'static str {
    match name {
        "chime" => "message-new-instant",
        _ => "alarm-clock-elapsed",
    }
}

/// Plays `name` once, without waiting for it.
pub fn play(name: &str) {
    let event = theme_name(name);
    // the names are ours: nothing from a calendar or a label reaches this line
    let line = format!(
        "canberra-gtk-play -i {event} 2>/dev/null || paplay /usr/share/sounds/freedesktop/stereo/{event}.oga 2>/dev/null"
    );
    crate::services::hub::runtime().spawn(async move {
        let _ = tokio::process::Command::new("sh")
            .args(["-c", &line])
            .status()
            .await;
    });
}
