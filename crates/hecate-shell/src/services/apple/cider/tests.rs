use super::*;

const TTML: &str = r#"<tt><body><div>
<p begin="0:12.500" end="0:15">Hello &amp; <span ttm:role="x-bg">(ooh)</span>welcome<br/>home</p>
<p begin="1:02.250" end="1:05">Second &#39;line&#39;</p>
<p begin="1:10">  </p>
</div></body></tt>"#;

#[test]
fn ttml_lines_carry_their_start_times_and_lose_background_vocals() {
    let (lines, timed) = parse_ttml(TTML);
    assert!(timed);
    assert_eq!(lines.len(), 2, "an empty paragraph is no line");
    assert_eq!(
        lines[0],
        Line {
            time: 12.5,
            text: "Hello & welcome home".into()
        }
    );
    assert_eq!(
        lines[1],
        Line {
            time: 62.25,
            text: "Second 'line'".into()
        }
    );
}

#[test]
fn one_line_without_a_time_makes_the_whole_thing_unsynced() {
    let (lines, timed) = parse_ttml(r#"<p begin="0:01">a</p><p>b</p>"#);
    assert_eq!(lines.len(), 2);
    assert!(!timed);
    assert_eq!(parse_ttml("").0.len(), 0);
    assert!(!parse_ttml("").1);
}

#[test]
fn times_read_as_seconds_minutes_or_hours() {
    assert_eq!(ttml_time("12.5s"), Some(12.5));
    assert_eq!(ttml_time("1:02.5"), Some(62.5));
    assert_eq!(ttml_time("1:00:01"), Some(3601.));
    assert_eq!(ttml_time("x"), None);
    assert_eq!(ttml_time(""), None);
}

#[test]
fn the_line_follows_the_position_with_a_small_lead() {
    let lines = vec![
        Line {
            time: 1.,
            text: "a".into(),
        },
        Line {
            time: 5.,
            text: "b".into(),
        },
        Line {
            time: 9.,
            text: "c".into(),
        },
    ];
    assert_eq!(index_at(&lines, 0.5), -1);
    assert_eq!(index_at(&lines, 5.), 1);
    assert_eq!(index_at(&lines, 100.), 2);
    let s = State {
        lyrics_status: "ok".into(),
        lines,
        ..State::default()
    };
    assert_eq!(s.line_index(4.9), 1, "0.15 s ahead");
    assert_eq!(s.line_at(1), "b");
    assert_eq!(s.line_at(-1), "");
    assert_eq!(s.line_at(9), "");
    let unsynced = State {
        lyrics_status: "unsynced".into(),
        ..s.clone()
    };
    assert_eq!(unsynced.line_index(0.), 0);
    let none = State {
        lyrics_status: "loading".into(),
        ..s
    };
    assert_eq!(none.line_index(5.), -1);
}

#[test]
fn the_position_advances_only_while_playing() {
    let mut s = State {
        position: 10.,
        position_at: 1_000,
        ..State::default()
    };
    assert_eq!(s.current_position(5_000), 10.);
    s.playing = true;
    assert_eq!(s.current_position(5_000), 14.);
}

#[test]
fn now_playing_gives_the_track_and_where_it_is() {
    let v = json!({"info": {"name": "Song", "artistName": "Band", "albumName": "LP", "durationInMillis": 200000,
        "inLibrary": true, "playParams": {"id": "123"}, "currentPlaybackTime": 42.5, "shuffleMode": 1}});
    let (t, pos, shuffle) = parse_now_playing(&v).unwrap();
    assert_eq!(
        (t.id.as_str(), t.name.as_str(), t.in_library, t.has_lyrics),
        ("123", "Song", true, true)
    );
    assert_eq!((pos, shuffle), (42.5, Some(true)));
    assert!(parse_now_playing(&json!({"info": null})).is_none());
    assert!(parse_now_playing(&json!({})).is_none());
    let v = json!({"info": {"name": "x", "hasLyrics": false, "playParams": {"catalogId": "9"}}});
    let (t, _, shuffle) = parse_now_playing(&v).unwrap();
    assert_eq!((t.id.as_str(), t.has_lyrics, shuffle), ("9", false, None));
    assert_eq!(
        (t.kind.as_str(), t.in_favorites, t.synced),
        ("song", false, false)
    );
    // the fields the QML track carried besides (R5 #12), and a numeric id
    let v = json!({"info": {"name": "x", "inFavorites": true, "hasTimeSyncedLyrics": true,
        "playParams": {"id": 1440, "kind": "musicVideo"}}});
    let (t, _, _) = parse_now_playing(&v).unwrap();
    assert_eq!(
        (t.id.as_str(), t.kind.as_str(), t.in_favorites, t.synced),
        ("1440", "musicVideo", true, true)
    );
}

#[test]
fn the_queue_after_the_current_item_keeps_its_indexes() {
    let v = json!([
        {"id": "a", "type": "songs", "attributes": {"name": "Past"}},
        {"id": "b", "type": "songs", "_state": {"current": 2}, "attributes": {"name": "Now"}},
        {"id": "c", "type": "songs", "attributes": {"name": "Next", "artistName": "X", "durationInMillis": 1000, "playParams": {"id": "cc"}}},
        {"id": "d", "type": "library-songs", "attributes": {"name": "Later"}},
    ]);
    let q = parse_queue(&v);
    assert_eq!(q.len(), 2);
    assert_eq!(
        (
            q[0].index,
            q[0].id.as_str(),
            q[0].name.as_str(),
            q[0].artist.as_str()
        ),
        (3, "cc", "Next", "X")
    );
    assert_eq!(
        (q[1].index, q[1].id.as_str(), q[1].kind.as_str()),
        (4, "d", "library-songs")
    );
    assert_eq!(parse_queue(&json!({"queue": []})).len(), 0);
    assert_eq!(
        parse_queue(&json!({"queue": [{"id": "z"}]})).len(),
        1,
        "with no current item the whole queue is up next"
    );
}

#[test]
fn entities_decode_without_eating_a_bare_ampersand() {
    assert_eq!(
        decode_entities("a &amp; b &lt;3 &#33; AT&T &bogus;"),
        "a & b <3 ! AT&T &bogus;"
    );
}

#[test]
fn library_pages_take_the_catalogue_id_when_there_is_one() {
    let page = serde_json::json!({
        "data": [
            {"id": "i.abc", "type": "library-songs", "attributes": {
                "name": "Song", "artistName": "Artist", "albumName": "Album",
                "durationInMillis": 201500, "playParams": {"catalogId": "123"}}},
            {"id": "i.def", "type": "library-songs", "attributes": {"name": "Upload"}}
        ],
        "next": "/v1/me/library/songs?offset=100"
    });
    let (songs, more) = parse_library(&page);
    assert!(!more, "a short page is the last");
    assert_eq!(songs[0].id, "123");
    assert_eq!(songs[0].kind, "songs");
    assert_eq!(songs[0].seconds, 202);
    assert_eq!(songs[1].id, "i.def");
    assert_eq!(songs[1].kind, "library-songs");
    let full: Vec<_> = (0..100)
        .map(|i| serde_json::json!({"id": format!("i.{i}"), "attributes": {}}))
        .collect();
    let (_, more) = parse_library(&serde_json::json!({"data": full, "next": "x"}));
    assert!(more);
}

/// The token and a request with quotes in it, as curl's own config file syntax has them.
#[test]
fn a_request_goes_to_curl_on_stdin() {
    let c = Client {
        base: "http://localhost:1".into(),
        token: "se\"cret".into(),
    };
    let input = curl_input(&c, "POST", "/x", Some(&json!({ "path": "/v1?a=\\b" })));
    for line in [
        r#"url = "http://localhost:1/x""#,
        r#"header = "apptoken: se\"cret""#,
        r#"data = "{\"path\":\"/v1?a=\\\\b\"}""#,
        r#"write-out = "\n%{http_code}""#,
    ] {
        assert!(input.lines().any(|l| l == line), "{line}\n{input}");
    }
    let none = Client {
        token: String::new(),
        ..c
    };
    assert!(!curl_input(&none, "GET", "/x", None).contains("header"));
}
