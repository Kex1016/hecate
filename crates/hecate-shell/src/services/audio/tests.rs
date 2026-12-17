use std::time::Duration;

use super::model::{self, Protection};
use super::*;
use crate::config::schema::AudioProtection;
use crate::services::hub::Handle;
use crate::services::testing;

// Real `pactl -f json` output (PipeWire 1.6.9, pulseaudio 17 pactl, a null sink "Speakers").
const SINKS: &str = r#"[{"index":53,"state":"SUSPENDED","name":"test","description":"Speakers","driver":"PipeWire","sample_specification":"float32le 2ch 48000Hz","channel_map":"front-left,front-right","owner_module":536870916,"mute":false,"volume":{"front-left":{"value":65536,"value_percent":"100%","db":"0.00 dB"},"front-right":{"value":65536,"value_percent":"100%","db":"0.00 dB"}},"balance":0.00,"base_volume":{"value":65536,"value_percent":"100%","db":"0.00 dB"},"monitor_source":"test.monitor","latency":{"actual":0.00,"configured":0.00},"flags":["HARDWARE","DECIBEL_VOLUME","LATENCY"],"properties":{"node.name":"test","device.description":"Speakers","audio.channels":"2","audio.position":"[ FL, FR ]","media.class":"Audio/Sink","factory.name":"support.null-audio-sink","monitor.channel-volumes":"true","monitor.passthrough":"true","pulse.module.id":"536870916","factory.id":"19","clock.quantum-limit":"8192","client.id":"50","node.driver":"true","port.group":"stream.0","node.loop.name":"data-loop.0","library.name":"audioconvert/libspa-audioconvert","object.id":"51","object.serial":"53"},"ports":[],"active_port":null,"formats":["pcm"]}]"#;
const SOURCES: &str = r#"[{"index":53,"state":"SUSPENDED","name":"test.monitor","description":"Monitor of Speakers","driver":"PipeWire","sample_specification":"float32le 2ch 48000Hz","channel_map":"front-left,front-right","owner_module":536870916,"mute":false,"volume":{"front-left":{"value":65536,"value_percent":"100%","db":"0.00 dB"},"front-right":{"value":65536,"value_percent":"100%","db":"0.00 dB"}},"balance":0.00,"base_volume":{"value":65536,"value_percent":"100%","db":"0.00 dB"},"monitor_source":"test","latency":{"actual":0.00,"configured":0.00},"flags":["HARDWARE","DECIBEL_VOLUME","LATENCY"],"properties":{"node.name":"test","device.description":"Speakers","audio.channels":"2","audio.position":"[ FL, FR ]","media.class":"Audio/Sink","factory.name":"support.null-audio-sink","monitor.channel-volumes":"true","monitor.passthrough":"true","pulse.module.id":"536870916","factory.id":"19","clock.quantum-limit":"8192","client.id":"50","node.driver":"true","port.group":"stream.0","node.loop.name":"data-loop.0","library.name":"audioconvert/libspa-audioconvert","object.id":"51","object.serial":"53","device.class":"monitor"},"ports":[],"active_port":null,"formats":["pcm"]},{"index":60,"state":"SUSPENDED","name":"mic","description":"mic Audio/Source/Virtual sink","driver":"PipeWire","sample_specification":"float32le 2ch 48000Hz","channel_map":"front-left,front-right","owner_module":536870917,"mute":false,"volume":{"front-left":{"value":65536,"value_percent":"100%","db":"0.00 dB"},"front-right":{"value":65536,"value_percent":"100%","db":"0.00 dB"}},"balance":0.00,"base_volume":{"value":65536,"value_percent":"100%","db":"0.00 dB"},"monitor_source":"","latency":{"actual":0.00,"configured":0.00},"flags":["HARDWARE","DECIBEL_VOLUME","LATENCY"],"properties":{"media.class":"Audio/Source/Virtual","node.name":"mic","audio.channels":"2","audio.position":"[ FL, FR ]","device.description":"mic Audio/Source/Virtual sink","factory.name":"support.null-audio-sink","monitor.channel-volumes":"true","monitor.passthrough":"true","pulse.module.id":"536870917","factory.id":"19","clock.quantum-limit":"8192","client.id":"45","node.driver":"true","port.group":"stream.0","node.loop.name":"data-loop.0","library.name":"audioconvert/libspa-audioconvert","object.id":"52","object.serial":"60"},"ports":[],"active_port":null,"formats":["pcm"]}]"#;
const INFO: &str = r#"{"server_string":"/tmp/pwrt/pulse/native","library_protocol_version":35,"server_protocol_version":35,"is_local":"yes","client_index":67,"tile_size":"65472","user_name":"root","host_name":"vm","server_name":"PulseAudio (on PipeWire 1.6.9)","server_version":"15.0.0","default_sample_specification":"float32le 2ch 48000Hz","default_channel_map":"front-left,front-right","default_sink_name":"test","default_source_name":"mic","cookie":"af59:d3a0"}"#;

#[test]
fn reads_pactl_json() {
    let sinks = model::nodes(SINKS, false);
    assert_eq!(sinks.len(), 1);
    let s = &sinks[0];
    assert_eq!(
        (s.index, s.name.as_str(), s.description.as_str()),
        (53, "test", "Speakers")
    );
    assert_eq!(s.volume, 1.0);
    assert!(!s.mute);
    let sources = model::nodes(SOURCES, true);
    assert!(
        sources.iter().all(|n| !n.name.ends_with(".monitor")),
        "monitors left out"
    );
    assert_eq!(model::defaults(INFO), ("test".into(), "mic".into()));
    assert_eq!(
        model::defaults(r#"{"default_sink_name":"x","default_source_name":"@DEFAULT_SOURCE@"}"#),
        ("x".into(), String::new())
    );
    assert!(model::nodes("garbage", false).is_empty());
}

#[test]
fn streams_and_cards() {
    let inputs = r#"[{"index":7,"sink":53,"mute":true,
        "volume":{"front-left":{"value":32768},"front-right":{"value":32768}},
        "properties":{"application.name":"Zen","media.name":"Video","application.process.binary":"zen"}},
        {"index":8,"sink":53,"mute":false,"volume":{},"properties":{"media.name":"Only media"}}]"#;
    let s = model::streams(inputs, "sink");
    assert_eq!(
        (s[0].app_name.as_str(), s[0].device, s[0].volume, s[0].mute),
        ("Zen", 53, 0.5, true)
    );
    assert_eq!(s[1].app_name, "Only media");
    let cards = r#"[{"index":1,"name":"bluez_card.AA_BB","active_profile":"off",
        "profiles":{"off":{},"a2dp-sink":{}},"properties":{"api.bluez5.address":"AA:BB"}}]"#;
    let c = model::cards(cards);
    assert_eq!(c[0].active_profile, "off");
    assert_eq!(c[0].bluez_address, "AA:BB");
    assert!(c[0].profiles.contains(&"a2dp-sink".to_string()));
}

#[test]
fn volume_keys() {
    assert_eq!(model::step(0.05, true), 0.06);
    assert_eq!(model::step(0.5, true), 0.52);
    assert_eq!(model::step(0.99, true), 1.0);
    assert_eq!(model::step(0.01, false), 0.0);
    assert_eq!(model::step(0.0, false), 0.0);
}

#[test]
fn protection_puts_jumps_back() {
    let on = AudioProtection {
        enable: true,
        max_allowed_increase: 10.0,
        max_allowed: 90.0,
        ..Default::default()
    };
    let mut p = Protection::default();
    p.seen(Some(0.3));
    assert_eq!(p.check(0.35, &on), None);
    assert_eq!(p.check(0.8, &on), Some((0.35, "Illegal increment")));
    // Our own correction comes back as an event: nothing.
    assert_eq!(p.check(0.35, &on), None);
    for v in [0.44, 0.53, 0.62, 0.71, 0.80, 0.89] {
        assert_eq!(p.check(v, &on), None, "{v}");
    }
    assert_eq!(p.check(0.95, &on), Some((0.89, "Exceeded max allowed")));
    let off = AudioProtection::default();
    assert_eq!(p.check(2.0, &off), None);
}

#[test]
fn subscribe_lines() {
    let mut d = Dirty::default();
    d.add("Event 'change' on sink #53");
    d.add("Event 'new' on sink-input #70");
    d.add("Event 'change' on client #69");
    assert!(d.sinks && d.sink_inputs && !d.sources && !d.server);
    d.add("Event 'change' on server #-1");
    assert!(d.server);
}

/// Against a real PipeWire, when `HECATE_TEST_PIPEWIRE` provides one.
#[tokio::test(flavor = "multi_thread")]
async fn drives_pipewire() {
    let Some(bus) = testing::bus() else { return };
    if !bus.pipewire {
        eprintln!("no HECATE_TEST_PIPEWIRE: skipping the PipeWire test");
        return;
    }
    let t = Duration::from_secs(10);
    // Two null sinks to switch between.
    for (name, desc) in [("one", "One"), ("two", "Two")] {
        let ok = tokio::process::Command::new("pactl")
            .args([
                "load-module",
                "module-null-sink",
                &format!("sink_name={name}"),
                &format!("sink_properties=device.description={desc}"),
            ])
            .status()
            .await
            .unwrap()
            .success();
        assert!(ok, "load a null sink");
    }
    let h = Handle::<Audio>::get();
    let s = h
        .wait_for(t, |s| {
            s.sinks
                .iter()
                .filter(|n| n.name == "one" || n.name == "two")
                .count()
                == 2
        })
        .await
        .expect("both sinks listed");
    assert!(s.status.is_ready());

    h.send(Command::SetDefaultSink("two".into()));
    assert!(
        h.wait_for(t, |s| s.default_sink == "two").await.is_some(),
        "default followed"
    );
    h.send(Command::SetVolume(Target::DefaultSink, 0.4));
    assert!(
        h.wait_for(t, |s| s.sink().is_some_and(|n| (n.volume - 0.4).abs() < 0.01))
            .await
            .is_some()
    );
    h.send(Command::Increment);
    assert!(
        h.wait_for(t, |s| (s.value() - 0.42).abs() < 0.005)
            .await
            .is_some(),
        "+2 %"
    );
    h.send(Command::SetMute(Target::DefaultSink, None));
    assert!(
        h.wait_for(t, |s| s.sink().is_some_and(|n| n.mute))
            .await
            .is_some(),
        "muted"
    );
}
