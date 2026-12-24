use super::*;

fn outputs(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|s| s.to_string()).collect()
}

fn bar() -> Surface {
    Surface::layer(
        "main",
        On::Each,
        LayerSpec {
            anchor: Anchor::Top | Anchor::Left | Anchor::Right,
            size: LayerSize::fill_width(32),
            exclusive_zone: Some(32),
            ..Default::default()
        },
    )
}

fn keys(m: &BTreeMap<SurfaceKey, Placed>) -> Vec<String> {
    m.keys().map(|k| k.to_string()).collect()
}

#[test]
fn each_follows_the_outputs() {
    let wanted = vec![("bar", vec![bar()])];
    let none = BTreeMap::new();
    let two = expand(&wanted, &outputs(&["DP-1", "HDMI-A-1"]), None, &none);
    assert_eq!(keys(&two), ["bar/main@DP-1", "bar/main@HDMI-A-1"]);
    assert_eq!(two.values().next().unwrap().namespace, "hecate-shell:bar");
    // No output known yet: nothing, or a stray one would open where the compositor puts it.
    let unknown = expand(&wanted, &outputs(&[]), None, &none);
    assert!(unknown.is_empty());
    // Unplugging one closes just its surface.
    let one = expand(&wanted, &outputs(&["DP-1"]), None, &none);
    let to_open: BTreeMap<_, _> = two.clone();
    let steps = plan(&to_open, &one);
    assert_eq!(steps.len(), 1);
    assert!(matches!(&steps[0], Step::Close(k) if k.output.as_deref() == Some("HDMI-A-1")));
}

#[test]
fn named_and_focused() {
    let none = BTreeMap::new();
    let named = vec![(
        "widgets",
        vec![Surface::layer(
            "w",
            On::Named("DP-2".into()),
            LayerSpec::default(),
        )],
    )];
    assert!(expand(&named, &outputs(&["DP-1"]), None, &none).is_empty());
    assert_eq!(
        keys(&expand(&named, &outputs(&["DP-1", "DP-2"]), None, &none)),
        ["widgets/w@DP-2"]
    );

    let launcher = vec![(
        "launcher",
        vec![Surface::layer("main", On::Focused, LayerSpec::default()).namespace("search")],
    )];
    let o = outputs(&["DP-1", "DP-2"]);
    let first = expand(&launcher, &o, Some("DP-2"), &none);
    assert_eq!(keys(&first), ["launcher/main@DP-2"]);
    assert_eq!(first.values().next().unwrap().namespace, "hecate-shell:search");
    // Focus moves while it is open: it stays.
    let pinned = BTreeMap::from([(("launcher", "main".to_owned()), Some("DP-2".to_owned()))]);
    assert_eq!(
        keys(&expand(&launcher, &o, Some("DP-1"), &pinned)),
        ["launcher/main@DP-2"]
    );
    // A focused output that isn't known: the compositor's choice.
    assert_eq!(keys(&expand(&launcher, &o, Some("X"), &none)), ["launcher/main"]);
}

#[test]
fn popups_go_where_their_parent_is() {
    let none = BTreeMap::new();
    let wanted = vec![(
        "bar",
        vec![bar(), Surface::popup("menu", "main", (200, 100), (8, 0, 64, 32))],
    )];
    let m = expand(&wanted, &outputs(&["A", "B"]), None, &none);
    assert_eq!(keys(&m), ["bar/main@A", "bar/main@B", "bar/menu@A", "bar/menu@B"]);
    let orphan = vec![("bar", vec![Surface::popup("menu", "main", (1, 1), (0, 0, 1, 1))])];
    assert!(expand(&orphan, &outputs(&["A"]), None, &none).is_empty());
    // Opens put parents first; closes put popups first.
    let steps = plan(&BTreeMap::new(), &m);
    let kinds: Vec<bool> = steps
        .iter()
        .map(|s| matches!(s, Step::Open(_, p) if matches!(p.kind, Kind::Popup(_))))
        .collect();
    assert_eq!(kinds, [false, false, true, true]);
    let steps = plan(&m, &BTreeMap::new());
    let first: Vec<&str> = steps
        .iter()
        .map(|s| match s {
            Step::Close(k) => k.key.as_str(),
            _ => "",
        })
        .collect();
    assert_eq!(first, ["menu", "menu", "main", "main"]);
}

#[test]
fn changes_in_place_when_the_protocol_allows() {
    let none = BTreeMap::new();
    let o = outputs(&["A"]);
    let before = expand(&[("bar", vec![bar()])], &o, None, &none);
    let mut taller = bar();
    if let Kind::Layer(l) = &mut taller.kind {
        l.size = LayerSize::fill_width(48);
        l.exclusive_zone = Some(48);
    }
    let after = expand(&[("bar", vec![taller])], &o, None, &none);
    let steps = plan(&before, &after);
    assert!(matches!(steps.as_slice(), [Step::Change(..)]), "{steps:?}");
    assert!(plan(&after, &after).is_empty());

    // A new namespace is a new surface.
    let renamed = expand(&[("bar", vec![bar().namespace("top")])], &o, None, &none);
    let steps = plan(&before, &renamed);
    assert!(
        matches!(steps.as_slice(), [Step::Close(_), Step::Open(..)]),
        "{steps:?}"
    );
}

#[test]
fn a_popup_waits_for_the_old_one_to_go() {
    let none = BTreeMap::new();
    let o = outputs(&["A"]);
    let hover = |x| Surface::popup("hover", "main", (200, 100), (x, 0, 1, 1));
    let before = expand(&[("bar", vec![bar(), hover(8)])], &o, None, &none);
    let after = expand(&[("bar", vec![bar(), hover(64)])], &o, None, &none);
    // the hover window moves: a close and an open of the popup
    let steps = plan(&before, &after);
    assert!(
        matches!(steps.as_slice(), [Step::Close(_), Step::Open(..)]),
        "{steps:?}"
    );
    // the open waits: the old popup still has the grab until it is destroyed
    let held = hold_popup_opens(steps, &before, false);
    assert!(matches!(held.as_slice(), [Step::Close(_)]), "{held:?}");
    // the old one closed, not gone yet: still nothing opens
    let open_bar = expand(&[("bar", vec![bar()])], &o, None, &none);
    let steps = plan(&open_bar, &after);
    assert!(hold_popup_opens(steps.clone(), &open_bar, true).is_empty());
    // gone: it opens
    assert_eq!(hold_popup_opens(steps.clone(), &open_bar, false), steps);
    // layer surfaces never wait
    let two = expand(&[("bar", vec![bar()]), ("osd", vec![bar()])], &o, None, &none);
    let steps = plan(&open_bar, &two);
    assert_eq!(hold_popup_opens(steps.clone(), &open_bar, true), steps);
}

/// Larger text draws each surface larger, so the compositor is asked for that much more.
#[test]
fn larger_text_asks_for_larger_surfaces() {
    let toast = Surface::layer(
        "toast",
        On::Each,
        LayerSpec {
            anchor: Anchor::Top | Anchor::Right,
            size: LayerSize::px(421, 90),
            exclusive_zone: Some(-1),
            margin: Some(Margin {
                top: 8,
                right: 3,
                bottom: 0,
                left: -2,
            }),
            ..Default::default()
        },
    );
    let menu = Surface::popup("menu", "main", (200, 100), (10, 31, 1, 1));
    let wanted = vec![("bar", vec![bar(), toast, menu])];
    let none = BTreeMap::new();
    let at_one = expand(&wanted, &outputs(&["DP-1"]), None, &none);

    let mut same = at_one.clone();
    scaled(&mut same, 1.);
    assert_eq!(same, at_one);

    let mut larger = at_one.clone();
    scaled(&mut larger, 1.5);
    let of = |key: &str| {
        larger
            .iter()
            .find(|(k, _)| k.key == key)
            .map(|(_, p)| p.kind.clone())
            .unwrap()
    };
    let Kind::Layer(main) = of("main") else { panic!() };
    assert_eq!(main.size, LayerSize::fill_width(48));
    assert_eq!(main.exclusive_zone, Some(48));
    let Kind::Layer(toast) = of("toast") else { panic!() };
    assert_eq!(toast.size, LayerSize::px(632, 135));
    assert_eq!(toast.exclusive_zone, Some(-1), "not a length");
    let m = toast.margin.unwrap();
    assert_eq!((m.top, m.right, m.bottom, m.left), (12, 5, 0, -3));
    let Kind::Popup(menu) = of("menu") else { panic!() };
    assert_eq!((menu.width, menu.height), (300, 150));
    assert_eq!(menu.anchor_rect, (15, 47, 2, 2));
}
