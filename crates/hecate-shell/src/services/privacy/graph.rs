//! PipeWire's graph as plain data, and who hears or sees you in it.
//!
//! Every program with a running link from a microphone or a camera is listed, whatever it calls
//! itself and whether it asked or not. Three things are left out, both by what they are and not
//! by what they say: the recording of what the speakers play (a sink's monitor is no
//! microphone), and the filters of the sound daemons ([`Client::daemon`]: noise removal, echo
//! cancelling, a loopback) while a program behind them is listed in their place, and
//! the shell's own level meter ([`Node::own`]).

use std::collections::{BTreeMap, BTreeSet};

use super::Sense;
use super::names::Ident;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Client {
    pub ident: Ident,
    /// A sound daemon's own connection, told by its executable.
    pub daemon: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Node {
    /// `object.serial`, which is the PulseAudio index too.
    pub serial: u32,
    pub name: String,
    /// The device's name for people.
    pub label: String,
    pub class: String,
    pub role: String,
    /// The two ends of one filter share it (`node.link-group`).
    pub group: String,
    /// `None`: PipeWire's own module.
    pub client: Option<u32>,
    /// It goes through the PulseAudio server, which connects for it.
    pub pulse: bool,
    pub ident: Ident,
    pub running: bool,
    /// The shell's own level meter: it keeps nothing, and is only on where a level is shown.
    pub own: bool,
}

impl Node {
    fn label(&self) -> &str {
        if self.label.is_empty() {
            &self.name
        } else {
            &self.label
        }
    }

    fn sense(&self) -> Option<Sense> {
        if self.class.starts_with("Audio/Source") || self.class.starts_with("Audio/Duplex") {
            Some(Sense::Microphone)
        } else if self.class.starts_with("Video/Source") && self.role != "Screen" {
            // a shared screen has its own mark, from hecate and Crossroads
            Some(Sense::Camera)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Link {
    pub from: u32,
    pub to: u32,
    pub active: bool,
}

/// A stream that hears or sees now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stream {
    pub sense: Sense,
    pub app: String,
    /// The node, for ending the stream.
    pub node: u32,
    /// Its PulseAudio index.
    pub serial: u32,
    /// What it hears or sees, for people.
    pub device: String,
    /// The node it listens to, and the devices behind that one: with `source` or all of `behind`
    /// muted it hears nothing.
    pub source: String,
    pub behind: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Graph {
    pub nodes: BTreeMap<u32, Node>,
    pub clients: BTreeMap<u32, Client>,
    pub links: BTreeMap<u32, Link>,
}

impl Graph {
    pub fn remove(&mut self, id: u32) {
        self.nodes.remove(&id);
        self.clients.remove(&id);
        self.links.remove(&id);
    }

    fn is_filter(&self, n: &Node) -> bool {
        match n.client {
            None => true,
            Some(c) => !n.pulse && self.clients.get(&c).is_some_and(|c| c.daemon),
        }
    }

    /// The node and the other end of its filter.
    fn ends(&self, id: u32) -> Vec<u32> {
        let Some(n) = self.nodes.get(&id) else {
            return vec![];
        };
        let mut out = vec![id];
        if !n.group.is_empty() && self.is_filter(n) {
            out.extend(
                self.nodes
                    .iter()
                    .filter(|(i, m)| **i != id && m.group == n.group && m.client == n.client)
                    .map(|(i, _)| *i),
            );
        }
        out
    }

    fn into(&self, id: u32) -> impl Iterator<Item = u32> {
        self.links.values().filter(move |l| l.to == id).map(|l| l.from)
    }

    /// The nodes a source gets its picture or sound from, back to those nothing feeds.
    fn origins(&self, id: u32, seen: &mut BTreeSet<u32>) -> BTreeSet<u32> {
        let ends = self.ends(id);
        if ends.iter().any(|e| seen.contains(e)) {
            return BTreeSet::new();
        }
        seen.extend(&ends);
        let above: BTreeSet<u32> = ends
            .iter()
            .flat_map(|e| self.into(*e))
            .filter(|f| !ends.contains(f))
            .collect();
        // A sink is where sound from programs ends: what is recorded from it is its monitor.
        if above.is_empty()
            || self
                .nodes
                .get(&id)
                .is_some_and(|n| n.class.starts_with("Audio/Sink"))
        {
            return BTreeSet::from([id]);
        }
        above.into_iter().flat_map(|a| self.origins(a, seen)).collect()
    }

    /// Whether what goes through filter `id` reaches a source that a program listens to.
    fn passes_on(&self, id: u32, seen: &mut BTreeSet<u32>) -> bool {
        if !seen.insert(id) {
            return false;
        }
        let ends = self.ends(id);
        self.links
            .values()
            .filter(|l| ends.contains(&l.from) && !ends.contains(&l.to))
            .filter_map(|l| Some((l.to, self.nodes.get(&l.to)?)))
            .any(|(to, n)| self.is_filter(n) && self.passes_on(to, seen))
            || ends
                .iter()
                .any(|e| self.nodes[e].sense().is_some() && self.has_listener(*e, seen))
    }

    fn has_listener(&self, source: u32, seen: &mut BTreeSet<u32>) -> bool {
        self.links
            .values()
            .filter(|l| l.from == source && l.active)
            .filter_map(|l| Some((l.to, self.nodes.get(&l.to)?)))
            .any(|(to, n)| {
                n.running
                    && if self.is_filter(n) {
                        self.passes_on(to, seen)
                    } else {
                        true
                    }
            })
    }

    fn app(&self, n: &Node) -> String {
        let theirs = n.client.and_then(|c| self.clients.get(&c)).map(|c| &c.ident);
        if self.is_filter(n) {
            // a daemon's filter goes by its own name: the daemon's says nothing
            return Ident {
                name: n.label().to_owned(),
                ..Default::default()
            }
            .app();
        }
        let theirs = theirs.cloned().unwrap_or_default();
        let or = |own: &String, client: String| if own.is_empty() { client } else { own.clone() };
        Ident {
            name: or(&n.ident.name, or(&theirs.name, n.name.clone())),
            // the kernel's word for a connection of its own; behind the PulseAudio server there is
            // only what the program says
            binary: if n.pulse {
                or(&n.ident.binary, String::new())
            } else {
                or(&theirs.binary, n.ident.binary.clone())
            },
            ..theirs
        }
        .app()
    }

    /// The node with this serial. Nodes get the numbers of ones that went, never their serials.
    pub fn with_serial(&self, serial: u32) -> Option<u32> {
        self.nodes
            .iter()
            .find(|(_, n)| n.serial == serial)
            .map(|(id, _)| *id)
    }

    /// Who hears or sees you now, one entry a stream.
    pub fn streams(&self) -> Vec<Stream> {
        let mut out: Vec<Stream> = Vec::new();
        for l in self.links.values().filter(|l| l.active) {
            let (Some(source), Some(to)) = (self.nodes.get(&l.from), self.nodes.get(&l.to)) else {
                continue;
            };
            let Some(sense) = source.sense() else { continue };
            if !to.running || to.own || out.iter().any(|s| s.node == l.to && s.source == source.name) {
                continue;
            }
            if self.is_filter(to) && self.passes_on(l.to, &mut BTreeSet::new()) {
                continue;
            }
            let origins = self.origins(l.from, &mut BTreeSet::new());
            let class = |id: &u32| self.nodes.get(id).map_or("", |n| n.class.as_str());
            if sense == Sense::Microphone
                && !origins.is_empty()
                && origins.iter().all(|o| class(o).starts_with("Audio/Sink"))
            {
                // the speakers' sound, wrapped up as a source
                continue;
            }
            let behind: Vec<&Node> = origins
                .iter()
                .filter_map(|o| self.nodes.get(o))
                .filter(|n| n.sense() == Some(sense))
                .collect();
            let mut device = behind.iter().map(|n| n.label()).collect::<Vec<_>>().join(", ");
            if device.is_empty() {
                device = source.label().to_owned();
            }
            out.push(Stream {
                sense,
                app: self.app(to),
                node: l.to,
                serial: to.serial,
                device,
                source: source.name.clone(),
                behind: behind.iter().map(|n| n.name.clone()).collect(),
            });
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A graph from short lines, ids in the order given from 1.
    #[derive(Default)]
    struct Build(Graph, u32);

    impl Build {
        fn id(&mut self) -> u32 {
            self.1 += 1;
            self.1
        }

        fn client(&mut self, binary: &str, daemon: bool) -> u32 {
            let id = self.id();
            self.0.clients.insert(
                id,
                Client {
                    ident: Ident {
                        binary: binary.into(),
                        ..Default::default()
                    },
                    daemon,
                },
            );
            id
        }

        fn node(&mut self, client: Option<u32>, class: &str, name: &str, group: &str) -> u32 {
            let id = self.id();
            self.0.nodes.insert(
                id,
                Node {
                    serial: id + 100,
                    name: name.into(),
                    class: class.into(),
                    group: group.into(),
                    client,
                    running: true,
                    ..Default::default()
                },
            );
            id
        }

        fn link(&mut self, from: u32, to: u32) -> u32 {
            let id = self.id();
            self.0.links.insert(
                id,
                Link {
                    from,
                    to,
                    active: true,
                },
            );
            id
        }

        /// A device: wireplumber's client makes them.
        fn mic(&mut self) -> u32 {
            let wp = self.client("wireplumber", true);
            let m = self.node(Some(wp), "Audio/Source", "mv7", "");
            self.0.nodes.get_mut(&m).unwrap().label = "Shure MV7".into();
            m
        }

        fn app(&mut self, binary: &str, class: &str) -> u32 {
            let c = self.client(binary, false);
            self.node(Some(c), class, binary, "")
        }

        fn apps(&self) -> Vec<(String, String)> {
            self.0.streams().into_iter().map(|s| (s.app, s.device)).collect()
        }
    }

    const IN: &str = "Stream/Input/Audio";
    const OUT: &str = "Stream/Output/Audio";

    fn pair(a: &str, b: &str) -> (String, String) {
        (a.into(), b.into())
    }

    #[test]
    fn a_stream_from_a_microphone_is_listed_while_it_runs() {
        let mut b = Build::default();
        let mic = b.mic();
        let app = b.app(".Discord-wrapped", IN);
        let link = b.link(mic, app);
        let s = b.0.streams();
        assert_eq!(b.apps(), [pair("discord", "Shure MV7")]);
        assert_eq!((s[0].serial, s[0].source.as_str()), (app + 100, "mv7"));
        assert_eq!(s[0].behind, ["mv7"]);
        // both channels are one stream
        b.link(mic, app);
        assert_eq!(b.apps().len(), 1);

        b.0.nodes.get_mut(&app).unwrap().running = false;
        assert!(b.apps().is_empty(), "a paused stream hears nothing");
        b.0.nodes.get_mut(&app).unwrap().running = true;
        b.0.remove(link);
        assert_eq!(b.apps().len(), 1);
        b.0.remove(app);
        assert!(b.apps().is_empty());
    }

    #[test]
    fn a_stream_that_went_is_not_taken_for_the_one_with_its_number() {
        let mut b = Build::default();
        let app = b.app("guvcview", IN);
        let serial = b.0.nodes[&app].serial;
        assert_eq!(b.0.with_serial(serial), Some(app));
        b.0.nodes.get_mut(&app).unwrap().serial = serial + 1;
        assert_eq!(b.0.with_serial(serial), None);
    }

    #[test]
    fn any_node_fed_by_a_microphone_counts_not_only_capture_streams() {
        let mut b = Build::default();
        let mic = b.mic();
        let daw = b.app("reaper", "");
        b.link(mic, daw);
        assert_eq!(b.apps(), [pair("reaper", "Shure MV7")]);
    }

    #[test]
    fn what_the_speakers_play_is_no_microphone() {
        let mut b = Build::default();
        let wp = b.client("wireplumber", true);
        let sink = b.node(Some(wp), "Audio/Sink", "speakers", "");
        let cava = b.app("cava", IN);
        b.link(sink, cava);
        assert!(b.apps().is_empty());

        // the monitor remapped to a source is still the speakers
        let pulse = b.client("pipewire-pulse", true);
        let i = b.node(Some(pulse), IN, "remap-in", "remap");
        let o = b.node(Some(pulse), "Audio/Source", "remap", "remap");
        b.link(sink, i);
        let app = b.app("zoom", IN);
        b.link(o, app);
        assert!(b.apps().is_empty());
        // until a microphone goes into it too
        let mic = b.mic();
        b.link(mic, i);
        assert_eq!(b.apps(), [pair("zoom", "Shure MV7")]);
    }

    #[test]
    fn a_noise_filter_gives_way_to_the_app_behind_it() {
        let mut b = Build::default();
        let mic = b.mic();
        let i = b.node(None, IN, "rnnoise-in", "rn");
        let o = b.node(None, "Audio/Source", "rnnoise", "rn");
        b.link(mic, i);
        // nobody behind it: it is the one that hears
        assert_eq!(b.apps(), [pair("rnnoise-in", "Shure MV7")]);
        let app = b.app("Discord", IN);
        let l = b.link(o, app);
        assert_eq!(b.apps(), [pair("discord", "Shure MV7")]);
        let s = &b.0.streams()[0];
        assert_eq!(
            (s.source.as_str(), s.behind.clone()),
            ("rnnoise", vec!["mv7".into()])
        );
        b.0.links.get_mut(&l).unwrap().active = false;
        assert_eq!(b.apps(), [pair("rnnoise-in", "Shure MV7")]);
    }

    #[test]
    fn a_loopback_to_the_speakers_is_listed() {
        let mut b = Build::default();
        let mic = b.mic();
        let i = b.node(None, IN, "sidetone", "lb");
        let o = b.node(None, OUT, "sidetone-out", "lb");
        let wp = b.client("wireplumber", true);
        let sink = b.node(Some(wp), "Audio/Sink", "speakers", "");
        b.link(mic, i);
        b.link(o, sink);
        assert_eq!(b.apps(), [pair("sidetone", "Shure MV7")]);
    }

    #[test]
    fn an_app_can_not_pass_for_a_filter() {
        let mut b = Build::default();
        let mic = b.mic();
        // it sits in the middle, in a link group, and calls itself pipewire
        let c = b.client("/tmp/spy", false);
        b.0.clients.get_mut(&c).unwrap().ident.name = "pipewire".into();
        let i = b.node(Some(c), IN, "pipewire", "g");
        let o = b.node(Some(c), "Audio/Source", "nice mic", "g");
        b.link(mic, i);
        let app = b.app("discord", IN);
        b.link(o, app);
        let names: Vec<String> = b.apps().into_iter().map(|(a, _)| a).collect();
        assert_eq!(names, ["spy", "discord"]);
    }

    #[test]
    fn a_sound_client_is_named_by_itself_not_by_the_server() {
        let mut b = Build::default();
        let mic = b.mic();
        let c = b.client("pipewire-pulse", true);
        let n = b.node(Some(c), IN, "parecord", "");
        b.link(mic, n);
        let node = b.0.nodes.get_mut(&n).unwrap();
        node.pulse = true;
        node.ident = Ident {
            binary: "pacat".into(),
            name: "parecord".into(),
            ..Default::default()
        };
        assert_eq!(b.apps(), [pair("parecord", "Shure MV7")]);
    }

    #[test]
    fn a_camera_is_listed_and_a_shared_screen_is_not() {
        let mut b = Build::default();
        let wp = b.client("wireplumber", true);
        let cam = b.node(Some(wp), "Video/Source", "c920", "");
        let lens = b.client("hecate-crossroads", false);
        let screen = b.node(Some(lens), "Video/Source", "lens", "");
        b.0.nodes.get_mut(&screen).unwrap().role = "Screen".into();
        let a = b.app("obs", "Stream/Input/Video");
        let z = b.app("zen", "Stream/Input/Video");
        b.link(screen, a);
        b.link(cam, z);
        let s = b.0.streams();
        assert_eq!(s.len(), 1);
        assert_eq!((s[0].app.as_str(), s[0].sense), ("zen", Sense::Camera));
    }

    #[test]
    fn a_loop_in_the_graph_ends() {
        let mut b = Build::default();
        let mic = b.mic();
        let a = b.node(None, "Audio/Source", "a", "g");
        let c = b.node(None, IN, "c", "g");
        b.link(a, c);
        b.link(mic, c);
        assert_eq!(b.apps().len(), 2);
    }
}
