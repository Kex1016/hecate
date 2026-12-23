//! Screenshots of Ley (Settings › network and bluetooth) with made-up networks, tunnels and
//! devices, for haiiro-iced's harness:
//!
//! ```sh
//! cargo build -p hecate-shell --example ley_shots
//! crates/haiiro-iced/harness/shot.sh target/debug/examples/ley_shots <out> 1
//! ```
//!
//! Each page is the settings panel after a few keys. The services are never asked for
//! anything that would reach the screen: their states are set by hand, and the tasks the keys
//! start are dropped. `pad-` pages draw with the pad on (run them with `HECATE_SHELL_PAD=one`).

use std::sync::Arc;

use haiiro_iced::iced;
use hecate_shell::config::Config;
use hecate_shell::core::panel::{Ctx, Panel};
use hecate_shell::core::surfaces::SurfaceKey;
use hecate_shell::panels::settings::network::{LeyMsg, Want};
use hecate_shell::panels::settings::{Message, Settings, Zone};
use hecate_shell::services::audio::{self, model::Card};
use hecate_shell::services::bluetooth::{self, Adapter, Device};
use hecate_shell::services::network::profiles::{IpMethod, Kind, WgPeer, WifiSecurity};
use hecate_shell::services::network::tailscale::{self, Backend, Peer};
use hecate_shell::services::network::{self, AccessPoint, Connectivity, Profile, Secrets, WifiStatus};
use iced::keyboard::{Key, Modifiers, key::Named};
use iced::{Element, Task};

const PAGES: &[&str] = &[
    "wifi",
    "wifi-password",
    "wifi-enterprise",
    "wifi-share",
    "ethernet",
    "vpn",
    "saved",
    "saved-edit",
    "bluetooth",
    "pad-wifi",
    "pad-keyboard",
    "pad-menu",
    "pad-bluetooth",
];

fn ap(ssid: &str, strength: u8, freq: u32, security: &str, active: bool, known: bool) -> AccessPoint {
    AccessPoint {
        path: format!("/ap/{ssid}"),
        ssid: ssid.into(),
        bssid: "a4:2b:b0:11:22:33".into(),
        strength,
        frequency: freq,
        security: security.into(),
        active,
        known,
    }
}

fn wifi_profile(uuid: &str, ssid: &str, active: bool) -> Profile {
    Profile {
        uuid: uuid.into(),
        id: ssid.into(),
        kind: Kind::Wifi {
            ssid: ssid.into(),
            hidden: false,
            security: WifiSecurity::Personal,
        },
        autoconnect: true,
        active,
        ..Profile::default()
    }
}

fn net() -> network::State {
    let mut wired = Profile {
        uuid: "e-1".into(),
        id: "Wired connection 1".into(),
        kind: Kind::Ethernet,
        interface: "enp5s0".into(),
        autoconnect: true,
        active: true,
        ..Profile::default()
    };
    wired.ipv4.method = IpMethod::Auto;
    let mut lab = Profile {
        uuid: "e-2".into(),
        id: "lab bench".into(),
        kind: Kind::Ethernet,
        interface: "enp5s0".into(),
        ..Profile::default()
    };
    lab.ipv4.method = IpMethod::Manual;
    lab.ipv4.addresses = vec![("10.0.7.20".into(), 24)];
    lab.ipv4.gateway = "10.0.7.1".into();
    lab.ipv4.dns = vec!["10.0.7.1".into(), "9.9.9.9".into()];
    let wg = Profile {
        uuid: "v-wg".into(),
        id: "home tunnel".into(),
        kind: Kind::WireGuard {
            listen_port: 51820,
            mtu: 1420,
            peers: vec![WgPeer {
                public_key: "xTIBA5rboUvnH4htodjb6e697QjLERt1NAB4mZqp8Dg=".into(),
                endpoint: "moonwell.example:51820".into(),
                allowed_ips: vec!["10.8.0.0/24".into()],
                keepalive: 25,
            }],
        },
        ..Profile::default()
    };
    let ovpn = Profile {
        uuid: "v-ovpn".into(),
        id: "work".into(),
        kind: Kind::Vpn {
            service: "org.freedesktop.NetworkManager.openvpn".into(),
            remote: "vpn.coven.example".into(),
        },
        ..Profile::default()
    };
    network::State {
        wifi_enabled: true,
        wifi_hardware_enabled: true,
        wifi_status: WifiStatus::Connected,
        ethernet: true,
        connectivity: Connectivity::Full,
        network_name: "Moonwell".into(),
        strength: 82,
        interface: "wlp4s0".into(),
        ip_address: "192.168.1.42".into(),
        gateway: "192.168.1.1".into(),
        mac_address: "a4:2b:b0:de:ad:01".into(),
        public_ip: "203.0.113.7".into(),
        access_points: vec![
            ap("Moonwell", 82, 5180, "WPA3", true, true),
            ap("Moonwell 2.4", 64, 2437, "WPA2", false, true),
            ap("Crossroads Café", 58, 2412, "", false, false),
            ap("eduroam", 47, 5500, "802.1X", false, false),
            ap("Hollow Oak", 33, 2462, "WPA2", false, false),
            ap("DIRECT-printer", 18, 2437, "WPA2", false, false),
        ],
        profiles: vec![
            wifi_profile("w-1", "Moonwell", true),
            wifi_profile("w-2", "Moonwell 2.4", false),
            wifi_profile("w-3", "Grandmother's house", false),
            wired,
            lab,
            wg,
            ovpn,
        ],
        vpn_plugins: vec![network::vpn::Plugin {
            name: "openvpn".into(),
            service: "org.freedesktop.NetworkManager.openvpn".into(),
        }],
        ..network::State::default()
    }
}

fn peer(name: &str, ip: &str, os: &str, online: bool, exit: bool) -> Peer {
    Peer {
        id: format!("n{name}"),
        name: name.into(),
        dns_name: format!("{name}.tail1c0ven.ts.net"),
        ips: vec![ip.into(), "fd7a:115c:a1e0::4201".into()],
        os: os.into(),
        online,
        exit_node_option: exit,
        ..Peer::default()
    }
}

fn ts() -> tailscale::State {
    let peers = vec![
        peer("attic", "100.101.7.3", "linux", true, true),
        peer("phone", "100.88.12.40", "iOS", true, false),
        peer("study-pc", "100.64.9.10", "windows", false, false),
    ];
    tailscale::State {
        status: Default::default(),
        backend: Backend::Running,
        want_running: true,
        tailnet: "coven.example".into(),
        magic_dns_suffix: "tail1c0ven.ts.net".into(),
        account: "kex".into(),
        me: Some(peer("hecate-desk", "100.70.1.2", "linux", true, false)),
        exit_node: Some(peers[0].id.clone()),
        peers,
        allow_lan: true,
        can_change: true,
        ..tailscale::State::default()
    }
}

fn bt() -> bluetooth::State {
    let dev =
        |name: &str, addr: &str, icon: &str, paired: bool, connected: bool, battery: Option<u8>| Device {
            path: format!("/org/bluez/hci0/dev_{}", addr.replace(':', "_")),
            adapter: "/org/bluez/hci0".into(),
            address: addr.into(),
            name: name.into(),
            icon: icon.into(),
            paired,
            bonded: paired,
            trusted: paired,
            connected,
            battery,
            rssi: (!paired).then_some(-61),
            ..Device::default()
        };
    bluetooth::State {
        adapters: vec![Adapter {
            path: "/org/bluez/hci0".into(),
            address: "00:1a:7d:da:71:13".into(),
            name: "hecate-desk".into(),
            powered: true,
            discovering: true,
            pairable: true,
            ..Adapter::default()
        }],
        devices: vec![
            dev(
                "Moth headphones",
                "AC:80:0A:11:22:33",
                "audio-headset",
                true,
                true,
                Some(70),
            ),
            dev(
                "Xbox Wireless Controller",
                "98:7A:14:44:55:66",
                "input-gaming",
                true,
                true,
                Some(40),
            ),
            dev(
                "Raven keyboard",
                "D2:11:5C:77:88:99",
                "input-keyboard",
                true,
                false,
                None,
            ),
            dev(
                "Kitchen speaker",
                "40:EF:4C:0A:0B:0C",
                "audio-card",
                false,
                false,
                None,
            ),
            dev("Pixel 9", "3C:28:6D:1D:2E:3F", "phone", false, false, None),
        ],
        agent: Ok(()),
        ..bluetooth::State::default()
    }
}

fn audio() -> audio::State {
    audio::State {
        cards: vec![Card {
            index: 3,
            name: "bluez_card.AC_80_0A_11_22_33".into(),
            active_profile: "a2dp-sink".into(),
            profiles: vec!["a2dp-sink".into(), "headset-head-unit".into(), "off".into()],
            bluez_address: "AC:80:0A:11:22:33".into(),
            ..Card::default()
        }],
        ..audio::State::default()
    }
}

struct Shots {
    s: Settings,
    ctx: Ctx,
    key: SurfaceKey,
}

impl Shots {
    fn new(page: &str) -> Shots {
        let ctx = Ctx::new(Arc::new(Config::default()));
        let mut me = Shots {
            s: Settings::new(ctx.config.clone()),
            ctx,
            key: SurfaceKey {
                panel: "settings",
                key: "main".into(),
                output: None,
            },
        };
        let id = match page.trim_start_matches("pad-") {
            "wifi" | "wifi-password" | "wifi-enterprise" | "wifi-share" | "keyboard" | "menu" => "wi-fi",
            "saved-edit" => "saved",
            p => p,
        };
        let open = hecate_shell::ipc::Call::new("settings", "open", &[id])
            .check()
            .expect("settings open");
        let _ = me.s.ipc(&open, &me.ctx);
        me.s.ley.net = Arc::new(net());
        me.s.ley.ts = Arc::new(ts());
        me.s.ley.bt = Arc::new(bt());
        me.s.ley.audio = Arc::new(audio());
        let pad = page.starts_with("pad-");
        me.s.ley.pad_mode = pad;
        match page {
            "wifi" | "pad-wifi" => me.keys(&[down()]),
            "wifi-password" => me.keys(&[down(), down(), down(), down(), enter(), text("hunter2")]),
            "pad-keyboard" => me.keys(&[down(), down(), down(), down(), enter(), text("moth")]),
            "wifi-enterprise" => me.keys(&[down(), down(), down(), enter()]),
            "wifi-share" => {
                me.keys(&[ch("s")]);
                let secrets = Secrets {
                    psk: Some("ash and lanterns".into()),
                    ..Secrets::default()
                };
                me.call(Message::Ley(LeyMsg::Secrets(
                    "w-1".into(),
                    Want::Share,
                    Ok(secrets),
                )));
            }
            "saved-edit" => me.keys(&[down(), down(), down(), down(), ch("e")]),
            "pad-menu" => me.s.ley.menu = Some(2),
            "vpn" => me.keys(&[down()]),
            "bluetooth" | "pad-bluetooth" => me.keys(&[down()]),
            _ => {}
        }
        assert_eq!(me.s.zone, Zone::Page);
        me
    }

    /// One message, its tasks dropped (they would reach the real services).
    fn call(&mut self, m: Message) {
        let _ = Panel::update(&mut self.s, m, &self.ctx);
    }

    fn keys(&mut self, keys: &[Press]) {
        for k in keys {
            match k {
                Press::Key(k) => self.call(Message::Key(k.clone(), Modifiers::empty(), false)),
                Press::Text(t) => self.call(Message::Ley(LeyMsg::Input(t.to_string()))),
            }
        }
    }

    fn update(&mut self, m: Message) -> Task<Message> {
        Panel::update(&mut self.s, m, &self.ctx)
    }

    fn view(&self) -> Element<'_, Message> {
        Panel::view(&self.s, &self.key, &self.ctx)
    }
}

enum Press {
    Key(Key),
    Text(&'static str),
}

fn down() -> Press {
    Press::Key(Key::Named(Named::ArrowDown))
}

fn enter() -> Press {
    Press::Key(Key::Named(Named::Enter))
}

fn ch(c: &str) -> Press {
    Press::Key(Key::Character(c.into()))
}

fn text(t: &'static str) -> Press {
    Press::Text(t)
}

fn main() -> iced::Result {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--list-pages") {
        for p in PAGES {
            println!("{p}");
        }
        return Ok(());
    }
    let page = args
        .iter()
        .position(|a| a == "--page")
        .and_then(|i| args.get(i + 1))
        .cloned()
        .unwrap_or_else(|| PAGES[0].to_owned());
    let application = iced::application(move || Shots::new(&page), Shots::update, Shots::view)
        .title("ley-shots")
        .theme(|_: &Shots| haiiro_iced::theme())
        .decorations(false)
        .window_size((1280., 800.));
    haiiro_iced::app(application).run()
}
