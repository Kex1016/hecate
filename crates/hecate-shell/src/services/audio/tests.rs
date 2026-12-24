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
    assert_eq!(model::step(0.05, true, 1.0), 0.06);
    assert_eq!(model::step(0.5, true, 1.0), 0.52);
    assert_eq!(model::step(0.99, true, 1.0), 1.0);
    assert_eq!(model::step(0.01, false, 1.0), 0.0);
    assert_eq!(model::step(0.0, false, 1.0), 0.0);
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

fn device(index: u32, name: &str) -> Node {
    Node {
        index,
        name: name.into(),
        description: name.to_uppercase(),
        bus: Bus::Usb,
        ..Default::default()
    }
}

fn app(index: u32, key: &str, device: u32) -> Stream {
    Stream {
        index,
        key: key.into(),
        device,
        ..Default::default()
    }
}

/// `modi` (1) and `tv` (2), `modi` the default.
fn two(streams: &[Stream]) -> State {
    State {
        sinks: vec![device(1, "modi"), device(2, "tv")],
        default_sink: "modi".into(),
        configured_sink: "modi".into(),
        sink_inputs: streams.to_vec(),
        ..Default::default()
    }
}

fn routed(key: &str, to: &str) -> Memory {
    Memory {
        routes: [(key.to_owned(), to.to_owned())].into(),
        ..Default::default()
    }
}

fn to(playing: bool, stream: u32, to: &str) -> Move {
    Move {
        playing,
        stream,
        to: Some(to.into()),
    }
}

/// WirePlumber drops a move now and then: it is asked for again, but not for ever.
#[tokio::test(start_paused = true)]
async fn a_lost_move_is_made_again() {
    let back = Move {
        playing: true,
        stream: 9,
        to: None,
    };
    let lost = two(&[app(9, "zen", 2)]);
    let mut again = Again::default();
    assert_eq!(again.due(&lost), None);
    again.add(vec![back.clone()]);
    assert_eq!(again.due(&lost), None, "not yet");
    tokio::time::advance(AGAIN.1).await;
    assert_eq!(again.due(&lost), Some(vec![back.clone()]));
    let mut tries = 1;
    while again.at().is_some() {
        tokio::time::advance(AGAIN.1).await;
        tries += usize::from(again.due(&lost).is_some_and(|m| !m.is_empty()));
    }
    assert_eq!(tries, 3);
    // done after the first look
    again.add(vec![back]);
    tokio::time::advance(AGAIN.1).await;
    assert_eq!(again.due(&two(&[app(9, "zen", 1)])), Some(vec![]));
    assert_eq!(again.at(), None);
}

#[test]
fn an_app_goes_back_when_its_output_does() {
    let mut m = routed("steam", "tv");
    let there = two(&[app(9, "steam", 2)]);
    let gone = State {
        sinks: vec![device(1, "modi")],
        sink_inputs: vec![app(9, "steam", 1)],
        ..there.clone()
    };
    assert_eq!(m.moves(&there, &gone), []);
    assert_eq!(m, routed("steam", "tv"), "kept while the device is away");
    // the device comes back under a new index, and the default was changed meanwhile
    let mut back = two(&[app(9, "steam", 1)]);
    back.sinks[1].index = 5;
    assert_eq!(m.moves(&gone, &back), [to(true, 9, "tv")]);
    // done: nothing more to do, and it isn't tried again and again either
    let done = State {
        sink_inputs: vec![app(9, "steam", 5)],
        ..back.clone()
    };
    assert_eq!(m.moves(&back, &done), []);
    assert_eq!(m.moves(&back, &back), []);
    // the move didn't take
    let lost = State {
        memory: m.clone(),
        ..back
    };
    let moves = [to(true, 9, "tv")];
    assert_eq!(memory::unmet(&lost, &moves), moves);
    assert_eq!(memory::unmet(&State { memory: m, ..done }, &moves), []);
    // the user wants it on the default since
    let off = State {
        memory: Memory::default(),
        ..lost
    };
    assert_eq!(memory::unmet(&off, &moves), []);
}

#[test]
fn a_new_stream_goes_where_the_app_belongs() {
    let mut m = routed("steam", "tv");
    let now = two(&[app(9, "steam", 1), app(10, "zen", 1)]);
    assert_eq!(m.moves(&two(&[]), &now), [to(true, 9, "tv")]);
    // the shell starts while it plays
    assert_eq!(m.moves(&State::default(), &now), [to(true, 9, "tv")]);
}

#[test]
fn a_move_made_elsewhere_is_taken_over() {
    let mut m = Memory::default();
    let a = two(&[app(9, "zen", 1)]);
    let b = two(&[app(9, "zen", 2)]);
    assert_eq!(m.moves(&a, &b), []);
    assert_eq!(m, routed("zen", "tv"));
    // back to the default, elsewhere again
    assert_eq!(m.moves(&b, &a), []);
    assert_eq!(m, Memory::default());
    // put on the device that is the default right now: that stays a choice
    let mut m = routed("zen", "modi");
    assert_eq!(m.moves(&b, &a), []);
    assert_eq!(m, routed("zen", "modi"));
}

#[test]
fn following_the_default_is_no_choice() {
    let mut m = Memory::default();
    let a = two(&[app(9, "zen", 1)]);
    let b = State {
        default_sink: "tv".into(),
        ..two(&[app(9, "zen", 2)])
    };
    assert_eq!(m.moves(&a, &b), []);
    assert_eq!(m, Memory::default());
    // the default first, the stream a moment later
    let between = State {
        sink_inputs: a.sink_inputs.clone(),
        ..b.clone()
    };
    m.moves(&a, &between);
    m.moves(&between, &b);
    assert_eq!(m, Memory::default());
}

#[test]
fn a_microphone_has_its_own_choice() {
    let mut m = routed("rec", "cam");
    let old = State {
        sources: vec![device(1, "mic")],
        default_source: "mic".into(),
        source_outputs: vec![app(4, "rec", 1)],
        ..Default::default()
    };
    let new = State {
        sources: vec![device(1, "mic"), device(2, "cam")],
        ..old.clone()
    };
    assert_eq!(m.moves(&old, &new), [to(false, 4, "cam")]);
}

#[test]
fn names_of_chosen_devices_are_kept() {
    let mut m = routed("steam", "tv");
    let s = two(&[]);
    m.learn(&s);
    assert_eq!(m.known.keys().collect::<Vec<_>>(), ["modi", "tv"]);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("deep/audio.json");
    m.save(&path).unwrap();
    assert_eq!(Memory::load(&path), m);
    // unplugged it still has a name; one nobody points at is forgotten
    let mut m = Memory::load(&path);
    m.routes.clear();
    let gone = State {
        sinks: vec![],
        memory: m.clone(),
        ..s
    };
    m.learn(&gone);
    assert_eq!(m.known.keys().collect::<Vec<_>>(), ["modi"]);
    assert_eq!(gone.known("modi").unwrap().description, "MODI");
    std::fs::write(&path, "{ not json").unwrap();
    assert_eq!(Memory::load(&path), Memory::default());
}

#[tokio::test(start_paused = true)]
async fn an_app_that_stops_stays_a_minute() {
    let playing = two(&[app(9, "zen", 1)]);
    let mut quiet = two(&[]);
    quiet.recent = recent(&playing, &quiet);
    assert_eq!(quiet.recent.len(), 1);
    tokio::time::advance(RECENT / 2).await;
    assert_eq!(recent(&quiet, &quiet).len(), 1);
    // plays again: out of the list, under any index
    let again = State {
        sink_inputs: vec![app(12, "zen", 1)],
        ..quiet.clone()
    };
    assert!(recent(&quiet, &again).is_empty());
    tokio::time::advance(RECENT / 2).await;
    assert!(recent(&quiet, &quiet).is_empty());
}

#[tokio::test]
async fn a_slider_only_sends_where_it_ended() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    for v in [0.2, 0.3, 0.4] {
        tx.send(Command::SetVolume(Target::SinkInput(4), v)).unwrap();
    }
    tx.send(Command::SetVolume(Target::DefaultSink, 0.9)).unwrap();
    tx.send(Command::Increment).unwrap();
    let (v, other) = latest(&mut rx, &Target::SinkInput(4), 0.1);
    assert_eq!(v, 0.4);
    assert!(matches!(other, Some(Command::SetVolume(Target::DefaultSink, v)) if v == 0.9));
    assert!(matches!(rx.try_recv(), Ok(Command::Increment)));
}

#[test]
fn what_a_device_is() {
    let one = |v: &str, source: bool| model::nodes(&format!("[{v}]"), source).remove(0);
    let usb = one(
        r#"{"index":1,"name":"alsa_output.usb-Schiit-00.analog-stereo","channel_map":"front-left,front-right","volume":{},
        "properties":{"device.bus":"usb","node.nick":"Schiit Modi","device.id":"44","device.name":"alsa_card.usb-Schiit-00"},
        "ports":[{"name":"analog-output","type":"Analog"}],"active_port":"analog-output"}"#,
        false,
    );
    assert_eq!((usb.bus, usb.shape), (Bus::Usb, Shape::Speaker));
    assert_eq!(usb.channels, ["front-left", "front-right"]);
    let tv = one(
        r#"{"index":2,"name":"alsa_output.pci-0000_0b.hdmi-stereo","volume":{},"properties":{"device.bus":"pci"},
        "ports":[{"name":"hdmi-output-0","type":"HDMI"}],"active_port":"hdmi-output-0"}"#,
        false,
    );
    assert_eq!((tv.bus, tv.shape), (Bus::Display, Shape::Screen));
    let pods = one(
        r#"{"index":3,"name":"bluez_output.AA","volume":{},"properties":{"api.bluez5.address":"AA:BB"},"ports":[]}"#,
        false,
    );
    assert_eq!((pods.bus, pods.shape), (Bus::Bluetooth, Shape::Headphones));
    let jack = one(
        r#"{"index":4,"name":"alsa_output.pci-1.analog","volume":{},"properties":{"device.bus":"pci"},
        "ports":[{"name":"a","type":"Speaker"},{"name":"b","type":"Headphones"}],"active_port":"b"}"#,
        false,
    );
    assert_eq!((jack.bus, jack.shape), (Bus::BuiltIn, Shape::Headphones));
    let cam = one(
        r#"{"index":5,"name":"alsa_input.usb-046d_C920","description":"HD Pro Webcam C920","volume":{},"properties":{"device.bus":"usb"}}"#,
        true,
    );
    assert_eq!(cam.shape, Shape::Camera);
    assert_eq!(model::nodes(SINKS, false)[0].bus, Bus::Virtual);
}

#[test]
fn profiles_that_can_be_picked() {
    let cards = model::cards(
        r#"[{"index":44,"name":"alsa_card.usb","active_profile":"gone-in-use","profiles":{
        "off":{"description":"Off","sinks":0,"sources":0,"priority":0,"available":true},
        "pro-audio":{"description":"Pro Audio","sinks":1,"sources":1,"priority":1,"available":true},
        "analog":{"description":"Analog Stereo Output","sinks":1,"sources":0,"priority":6500},
        "surround":{"description":"Surround","sinks":1,"sources":0,"priority":9000,"available":false},
        "gone-in-use":{"description":"","sinks":1,"sources":0,"priority":10,"available":false}},
        "properties":{"device.description":"Schiit Modi","object.id":"44","device.bus":"usb"}}]"#,
    );
    let c = &cards[0];
    let names: Vec<_> = c.offered.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["analog", "gone-in-use", "pro-audio", "off"]);
    assert_eq!(c.offered[1].description, "gone-in-use");
    assert_eq!((c.description.as_str(), c.bus), ("Schiit Modi", Bus::Usb));
    assert_eq!(c.profiles.len(), 5, "Ley sees them all");
    let mine = Node {
        card_id: "44".into(),
        ..Default::default()
    };
    assert!(c.has(&mine));
    assert!(!c.has(&Node::default()), "nothing in common is no match");
}

#[test]
fn the_picked_defaults() {
    // `pw-metadata -n default 0` of PipeWire 1.6.9 with the picked output unplugged
    let text = "Found \"default\" metadata 32\n\
        update: id:0 key:'default.audio.source' value:'{\"name\":\"mic\"}' type:'Spa:String:JSON'\n\
        update: id:0 key:'default.configured.audio.sink' value:'{\"name\":\"modi\"}' type:'Spa:String:JSON'\n\
        update: id:0 key:'default.audio.sink' value:'{\"name\":\"tv\"}' type:'Spa:String:JSON'\n";
    assert_eq!(model::configured(text), ("modi".into(), String::new()));
}

#[test]
fn the_shells_own_streams_are_left_out() {
    let s = model::streams(
        r#"[{"index":7,"source":53,"volume":{},"properties":{"application.name":"hecate-shell","hecate.shell":"1"}},
        {"index":8,"source":53,"volume":{},"corked":true,"properties":{"application.name":"mpv","application.process.id":"77"}},
        {"index":9,"source":53,"volume":{},"properties":{"application.name":"Discord",
            "module-stream-restore.id":"source-output-by-application-id:discord"}}]"#,
        "source",
    );
    assert_eq!(s.iter().map(|s| s.index).collect::<Vec<_>>(), [8, 9]);
    assert_eq!(s[0].key, "source-output-by-application-name:mpv");
    assert!(s[0].corked && s[0].pid == 77);
    assert_eq!(s[1].key, "source-output-by-application-id:discord");
}

#[test]
fn presses_count_from_the_volume_asked_for() {
    let now = Instant::now();
    let sink = |name: &str, volume| Node {
        name: name.into(),
        volume,
        ..Default::default()
    };
    let mut asked = model::Asked::default();
    let one = sink("one", 0.2);
    assert_eq!(asked.from(&one, now), 0.2);
    assert!(!asked.covers(&one, now));
    asked.ask(&one, 0.5, now);
    // the server is still at an earlier press
    let behind = sink("one", 0.3);
    assert_eq!(asked.from(&behind, now), 0.5);
    assert!(asked.covers(&behind, now) && asked.covers(&sink("one", 0.5), now));
    // louder than the keys asked for, another output, or later: not theirs
    assert!(!asked.covers(&sink("one", 0.9), now));
    assert_eq!(asked.from(&sink("two", 0.3), now), 0.3);
    let later = now + Duration::from_secs(2);
    assert_eq!(asked.from(&behind, later), 0.3);
    assert!(!asked.covers(&behind, later));
}

#[test]
fn louder_than_full() {
    assert_eq!(model::nudge(0.98, 5, model::ceiling(false)), 1.0);
    assert_eq!(model::nudge(0.98, 5, model::ceiling(true)), 1.03);
    assert_eq!(model::nudge(1.48, 5, model::ceiling(true)), 1.5);
    // over the limit already: louder doesn't make it quieter
    assert_eq!(model::nudge(1.3, 5, 1.0), 1.3);
    assert_eq!(model::step(1.3, true, 1.0), 1.3);
    assert_eq!(model::nudge(1.3, -5, 1.0), 1.25);
    assert_eq!(model::nudge(0.03, -5, 1.0), 0.0);
}

/// Load a null sink; its module's number.
async fn null_sink(name: &str, desc: &str) -> String {
    let out = tokio::process::Command::new("pactl")
        .args([
            "load-module",
            "module-null-sink",
            &format!("sink_name={name}"),
            &format!("sink_properties=device.description={desc}"),
        ])
        .output()
        .await
        .unwrap();
    assert!(out.status.success(), "load a null sink");
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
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
    null_sink("one", "One").await;
    let two = null_sink("two", "Two").await;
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
    h.send(Command::SetMute(Target::DefaultSink, None));
    h.send(Command::Key { up: true });
    assert!(
        h.wait_for(t, |s| (s.value() - 0.47).abs() < 0.005)
            .await
            .is_some(),
        "a key goes 5 %"
    );

    // Presses that come faster than the server answers all count.
    h.send(Command::SetVolume(Target::DefaultSink, 0.2));
    h.wait_for(t, |s| (s.value() - 0.2).abs() < 0.005).await.unwrap();
    for _ in 0..10 {
        h.send(Command::Key { up: true });
        tokio::time::sleep(Duration::from_millis(33)).await;
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    let v = h.state().value();
    assert!((v - 0.7).abs() < 0.005, "ten presses of 5 % from 20: {v}");

    // An app put on an output that goes away and comes back.
    let mut app = tokio::process::Command::new("pacat")
        .args(["--playback", "--raw", "--client-name=player", "/dev/zero"])
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let on = |s: &State, name: &str| {
        s.sink_inputs
            .first()
            .is_some_and(|i| s.sinks.iter().any(|n| n.index == i.device && n.name == name))
    };
    h.send(Command::SetDefaultSink("one".into()));
    let s = h
        .wait_for(t, |s| on(s, "one"))
        .await
        .expect("it plays on the default");
    let key = s.sink_inputs[0].key.clone();
    h.send(Command::Route {
        playing: true,
        key: key.clone(),
        to: Some("two".into()),
    });
    h.wait_for(t, |s| on(s, "two")).await.expect("moved");
    run(&["unload-module", &two]).await.unwrap();
    let s = h
        .wait_for(t, |s| on(s, "one") && s.sinks.iter().all(|n| n.name != "two"))
        .await
        .expect("plays on, on the default");
    assert_eq!(s.route(&s.sink_inputs[0]), Some("two"));
    assert_eq!(s.known("two").unwrap().description, "Two");
    let two = null_sink("two", "Two").await;
    h.wait_for(t, |s| on(s, "two")).await.expect("back on its own");
    h.send(Command::Route {
        playing: true,
        key,
        to: None,
    });
    let s = h
        .wait_for(t, |s| on(s, "one"))
        .await
        .expect("on the default again");
    assert_eq!(s.route(&s.sink_inputs[0]), None);

    // The picked default goes and comes back by itself; the stand-in can be made the default.
    h.send(Command::SetDefaultSink("two".into()));
    h.wait_for(t, |s| on(s, "two"))
        .await
        .expect("follows the default");
    run(&["unload-module", &two]).await.unwrap();
    h.wait_for(t, |s| s.default_sink == "one" && s.configured_sink == "two")
        .await
        .expect("for now on the other");
    h.send(Command::SetDefaultSink("one".into()));
    h.wait_for(t, |s| s.configured_sink == "one")
        .await
        .expect("picked for good");

    // The test names both speakers and ends; the shell's own streams are nobody's app.
    h.send(Command::Test(Some("one".into())));
    for channel in [0, 1] {
        let s = h
            .wait_for(t, |s| s.test.as_ref().is_some_and(|t| t.channel == channel))
            .await
            .expect("each speaker in turn");
        assert_eq!(s.sink_inputs.len(), 1);
    }
    h.wait_for(t, |s| s.test.is_none()).await.expect("ends by itself");

    // Silence plays: the meter reads, and says nothing.
    let (tx, mut rx) = mpsc::channel(4);
    let meter = tokio::spawn(meter::run_with("parec".into(), "one.monitor".into(), tx));
    assert!(
        tokio::time::timeout(Duration::from_secs(1), rx.recv())
            .await
            .is_err()
    );
    h.send(Command::Test(Some("one".into())));
    let level = tokio::time::timeout(t, rx.recv()).await.unwrap().unwrap();
    assert!(level.now > 0, "hears the tone");
    assert!(
        h.state().source_outputs.is_empty(),
        "a meter isn't an app that listens"
    );
    h.send(Command::Test(None));
    h.wait_for(t, |s| s.test.is_none()).await.expect("stopped");
    drop(rx);
    meter.await.unwrap();

    app.kill().await.unwrap();
    let s = h
        .wait_for(t, |s| s.sink_inputs.is_empty())
        .await
        .expect("it stopped");
    assert_eq!(s.recent.len(), 1);
}
