use super::*;

const ANSWER: &str = "The build imports `gen/cakeos.nix`, and `gen/` is gitignored.\n\nCopy a preset in as a stand-in, then build again:\n\n```sh\nmkdir -p gen\ncp gen-presets/hecate.nix gen/cakeos.nix\ngit add -N gen/cakeos.nix\n```\n\n```nix\nimports = [ ./gen/cakeos.nix ];\n```";

fn code(b: &Block) -> &Code {
    match b {
        Block::Code(c) => c,
        Block::Text(t) => panic!("text: {t}"),
    }
}

#[test]
fn text_and_code_blocks() {
    let b = blocks(ANSWER);
    assert_eq!(b.len(), 4);
    assert!(matches!(&b[0], Block::Text(_)));
    assert_eq!(
        b[1],
        Block::Text("Copy a preset in as a stand-in, then build again:".into())
    );
    let c = code(&b[2]);
    assert_eq!(c.lang, "sh");
    assert_eq!(
        c.lines,
        [
            "mkdir -p gen",
            "cp gen-presets/hecate.nix gen/cakeos.nix",
            "git add -N gen/cakeos.nix"
        ]
    );
    assert!(c.runnable && !c.open);
    assert_eq!(c.command, Some(0));
    assert_eq!(
        c.script(),
        "mkdir -p gen\ncp gen-presets/hecate.nix gen/cakeos.nix\ngit add -N gen/cakeos.nix"
    );
    let n = code(&b[3]);
    assert!(!n.runnable);
    assert_eq!(n.command, None);
}

#[test]
fn a_fence_still_being_written_is_open_and_still_runs_only_when_closed_by_the_caller() {
    let b = blocks("Try:\n\n```bash\nnix flake check");
    let c = code(&b[1]);
    assert!(c.open);
    assert_eq!(c.lines, ["nix flake check"]);
}

#[test]
fn console_transcripts_keep_only_the_commands() {
    let b = blocks("```console\n$ ls -la\ntotal 0\n$ pwd\n/home\n```");
    assert_eq!(code(&b[0]).lines, ["ls -la", "pwd"]);
}

#[test]
fn blank_lines_at_the_ends_of_code_go() {
    let b = blocks("```sh\n\nls\n\n```");
    assert_eq!(code(&b[0]).lines, ["ls"]);
    let empty = blocks("```sh\n```");
    assert!(!code(&empty[0]).runnable);
}

#[test]
fn paragraphs_split_on_blank_lines() {
    let b = blocks("one\ntwo\n\n\nthree\r\nfour");
    assert_eq!(
        b,
        [Block::Text("one\ntwo".into()), Block::Text("three\nfour".into())]
    );
}

#[test]
fn inline_code_and_bold() {
    assert_eq!(
        inline("use `a<b` and **this**"),
        [
            Piece {
                text: "use ".into(),
                code: false
            },
            Piece {
                text: "a<b".into(),
                code: true
            },
            Piece {
                text: " and this".into(),
                code: false
            },
        ]
    );
    // an unclosed tick stays as typed
    assert_eq!(
        inline("an `open tick"),
        [
            Piece {
                text: "an ".into(),
                code: false
            },
            Piece {
                text: "`open tick".into(),
                code: false
            }
        ]
    );
    assert_eq!(inline("## Heading\ntext")[0].text, "Heading\ntext");
    assert_eq!(inline("a * b ** c")[0].text, "a * b ** c");
}

#[test]
fn working_directory_from_a_title() {
    assert_eq!(path_from_title("~/src/cakeos"), "~/src/cakeos");
    assert_eq!(path_from_title("cakes@universe: ~/src"), "~/src");
    assert_eq!(path_from_title("nvim /etc/nixos"), "/etc/nixos");
    assert_eq!(path_from_title("Firefox"), "");
    assert_eq!(path_from_title("a~b"), "");
}

fn chip(id: &'static str) -> Chip {
    Chip::new(id, id, true)
}

#[test]
fn the_footer_says_what_goes() {
    let (window, mut selection) = (chip("window"), chip("selection"));
    selection.lines = 6;
    assert_eq!(summary(&[&window, &selection]), "window title + 6 lines");
    assert_eq!(summary(&[]), "question only");
    let mut region = chip("region");
    region.width = 520;
    region.height = 300;
    assert_eq!(
        summary(&[&region, &chip("screenshot")]),
        "520×300 region + screenshot"
    );
    let mut one = chip("clipboard");
    one.lines = 1;
    assert_eq!(summary(&[&one]), "clipboard");
    one.image = true;
    assert_eq!(summary(&[&one]), "clipboard image");
    selection.lines = 1;
    assert_eq!(summary(&[&selection]), "1 line");
}

#[test]
fn the_prompt_holds_only_what_was_let_through() {
    assert_eq!(prompt("  why  ", &Sent::default()), "why");
    let sent = Sent {
        window: Some(("kitty".into(), "~/src/cakeos".into())),
        selection: Some("error: x".into()),
        ..Sent::default()
    };
    let p = prompt("why does this fail", &sent);
    assert_eq!(
        p,
        "Focused window: kitty - ~/src/cakeos\n\nSelected text in that window:\n<selection>\nerror: x\n</selection>\n\nQuestion: why does this fail"
    );
    assert!(!p.to_lowercase().contains("clipboard") && !p.contains("screenshot"));
    let region = Sent {
        region: Some((520, 300)),
        ..Sent::default()
    };
    assert_eq!(
        prompt("", &region),
        "A 520×300 region the user selected on screen is attached.\n\nQuestion: What is this?"
    );
}

#[test]
fn stream_json_events() {
    let e = event(r#"{"type":"system","subtype":"init","session_id":"s1","model":"m"}"#).unwrap();
    assert_eq!(
        (e.session.as_deref(), e.model.as_deref()),
        (Some("s1"), Some("m"))
    );
    let e = event(r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Hi"}},"session_id":"s1"}"#).unwrap();
    assert_eq!(e.delta.as_deref(), Some("Hi"));
    let e = event(
        r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Hello"}]},"session_id":"s1"}"#,
    )
    .unwrap();
    assert_eq!(e.full.as_deref(), Some("Hello"));
    let e =
        event(r#"{"type":"result","subtype":"success","is_error":false,"result":"Hello","session_id":"s1"}"#)
            .unwrap();
    assert!(e.done);
    assert_eq!(e.result.as_deref(), Some("Hello"));
    assert!(e.error.is_none());
    let e = event(r#"{"type":"result","subtype":"success","is_error":true,"result":"Not logged in · Please run /login"}"#).unwrap();
    assert_eq!(e.error.as_deref(), Some("Not logged in · Please run /login"));
    assert!(explain(e.error.as_deref().unwrap()).contains("not logged in"));
    let e = event(r#"{"type":"result","subtype":"error_max_turns","errors":["a","b"]}"#).unwrap();
    assert_eq!(e.error.as_deref(), Some("a\nb"));
    assert!(event("not json").is_none());
    assert!(event("[1]").is_none());
}

#[test]
fn explanations() {
    assert!(explain("401 Unauthorized").contains("not logged in"));
    assert!(explain("rate limit").contains("busy"));
    assert!(explain("getaddrinfo ENOTFOUND").contains("could not be reached"));
    assert_eq!(explain("weird"), "");
}
