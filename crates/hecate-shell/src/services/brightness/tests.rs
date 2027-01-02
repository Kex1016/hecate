use std::path::PathBuf;
use std::time::Duration;

use zbus::interface;
use zbus::zvariant::OwnedObjectPath;

use super::*;
use crate::services::hub::Handle;
use crate::services::testing;

#[test]
fn parses_ddcutil() {
    let detect = "Display 1\n   I2C bus:  /dev/i2c-5\n   DRM connector:  card1-DP-1\n   Monitor: X\n\n\
                  Invalid display\n   I2C bus: /dev/i2c-6\n\n\
                  Display 2\n   I2C bus:  /dev/i2c-9\n   DRM connector:  card0-HDMI-A-1\n";
    assert_eq!(
        parse_detect(detect),
        vec![("DP-1".into(), "5".into()), ("HDMI-A-1".into(), "9".into())]
    );
    assert_eq!(parse_vcp("VCP 10 C 50 100"), Some((50, 100)));
    assert_eq!(parse_vcp("VCP 10 ERR"), None);
    assert_eq!(connector("card1-eDP-1").as_deref(), Some("eDP-1"));
    assert_eq!(connector("acpi_video0"), None);
    assert_eq!(raw(0.0, 100), 1, "never fully black");
}

#[test]
fn small_steps_add_up_on_a_backlight_with_few_levels() {
    let at = |brightness: f64| Monitor {
        output: "eDP-1".into(),
        kind: Kind::Backlight {
            device: "acpi_video0".into(),
        },
        brightness,
        max_raw: 15,
    };
    // put at 58 %, which is level 8 of 15: nothing else changed it
    assert!(!moved(&at(0.583), &at(8. / 15.)));
    assert!(moved(&at(0.583), &at(3. / 15.)));
}

struct Login;

#[interface(name = "org.freedesktop.login1.Manager")]
impl Login {
    #[zbus(name = "GetSessionByPID")]
    fn get_session_by_pid(&self, _pid: u32) -> OwnedObjectPath {
        OwnedObjectPath::try_from("/org/freedesktop/login1/session/test").unwrap()
    }
}

struct Session {
    dir: PathBuf,
}

#[interface(name = "org.freedesktop.login1.Session")]
impl Session {
    fn set_brightness(&self, subsystem: &str, name: &str, value: u32) -> zbus::fdo::Result<()> {
        if subsystem != "backlight" {
            return Err(zbus::fdo::Error::InvalidArgs(subsystem.into()));
        }
        std::fs::write(self.dir.join(name).join("brightness"), value.to_string())
            .map_err(|e| zbus::fdo::Error::Failed(e.to_string()))
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn backlight_and_ddc() {
    let Some(bus) = testing::bus() else { return };
    let t = Duration::from_secs(5);
    let dir = PathBuf::from(std::env::var_os("HECATE_SHELL_BACKLIGHT_DIR").unwrap());
    let ddc_value = dir
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("ddc-value");
    let conn = testing::client(bus).await;
    conn.object_server()
        .at("/org/freedesktop/login1", Login)
        .await
        .unwrap();
    conn.object_server()
        .at(
            "/org/freedesktop/login1/session/test",
            Session { dir: dir.clone() },
        )
        .await
        .unwrap();
    conn.request_name("org.freedesktop.login1").await.unwrap();

    let h = Handle::<Brightness>::get();
    let s = h
        .wait_for(t, |s| s.monitors.len() == 2)
        .await
        .expect("backlight and the DDC display");
    let edp = s.monitor("eDP-1").expect("backlight placed on its connector");
    assert_eq!(edp.brightness, 0.5);
    assert_eq!(s.monitor("DP-2").unwrap().brightness, 0.3);

    // The keys step the focused output by 5 %.
    h.send(Command::Step {
        output: Some("eDP-1".into()),
        up: true,
    });
    assert!(
        h.wait_for(t, |s| s.monitor("eDP-1").is_some_and(|m| m.brightness == 0.55))
            .await
            .is_some()
    );
    let mut written = String::new();
    for _ in 0..50 {
        written = std::fs::read_to_string(dir.join("intel_backlight/brightness")).unwrap();
        if written.trim() == "660" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(written.trim(), "660", "set through logind");

    // Something else dims it: the next step starts there.
    std::fs::write(dir.join("intel_backlight/brightness"), "240").unwrap();
    h.send(Command::Step {
        output: Some("eDP-1".into()),
        up: true,
    });
    let s = h
        .wait_for(t, |s| s.monitor("eDP-1").is_some_and(|m| m.brightness != 0.55))
        .await
        .unwrap();
    assert_eq!(s.monitor("eDP-1").unwrap().brightness, 0.25);

    // DDC writes are debounced: a burst ends in one write of the last value.
    for v in [0.4, 0.5, 0.6] {
        h.send(Command::Set {
            output: "DP-2".into(),
            value: v,
        });
    }
    assert!(
        h.wait_for(t, |s| s.monitor("DP-2").is_some_and(|m| m.brightness == 0.6))
            .await
            .is_some()
    );
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!(std::fs::read_to_string(&ddc_value).unwrap().trim(), "60");
    let log = std::fs::read_to_string(ddc_value.with_extension("log")).unwrap();
    assert_eq!(log.lines().count(), 1, "one write: {log}");

    // The `brightnessDecrease` shortcut, through the service panel, steps the focused output.
    use crate::core::panel::{Ctx, Panel};
    let mut ctx = Ctx::new(Default::default());
    ctx.compositor.focused_output = Some("DP-2".into());
    let mut panel = crate::services::targets::BrightnessTarget::default();
    let _ = panel.shortcut("brightnessDecrease", true, &ctx);
    let _ = panel.shortcut("brightnessDecrease", false, &ctx);
    assert!(
        h.wait_for(t, |s| s.monitor("DP-2").is_some_and(|m| m.brightness == 0.55))
            .await
            .is_some(),
        "one step down on press only"
    );
}
