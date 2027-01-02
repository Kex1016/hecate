//! What the tools do with a region: the commands of `ScreenshotAction`, `RegionSelection`
//! and `RegionSelector`, run on the capture.

use super::geometry::Rect;
use crate::panels::launcher::apps;

/// `'…'` for bash.
pub fn q(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

pub fn crop(path: &str, px: &Rect) -> String {
    format!("magick {} -crop {} +repage", q(&format!("png:{path}")), px.crop())
}

/// Sets `$cap` to the capture and takes it, the crop (`$cap.crop`) and the error text
/// (`$cap.err`) away whichever way the script ends. All three are in the capture's folder,
/// which only the user can open.
fn taking(path: &str) -> String {
    format!(
        "cap={}; trap 'rm -f \"$cap\" \"$cap.crop\" \"$cap.err\"' EXIT; ",
        q(path)
    )
}

fn notify_failed(what: &str) -> String {
    format!(
        "{{ notify-send -a \"Screen Snip\" -i image-x-generic \"Screenshot failed\" \"{what}: $(tr '\\n' ' ' < \"$cap.err\")\"; exit 1; }}"
    )
}

/// shot: to the clipboard, and into `save_dir` when it is set.
pub fn copy(path: &str, px: &Rect, save_dir: &str) -> String {
    let taking = taking(path);
    let crop = crop(path, px);
    let failed = notify_failed("could not crop the capture");
    if save_dir.is_empty() {
        return format!(
            "{taking}{crop} png:- 2>\"$cap.err\" > \"$cap.crop\" && [ -s \"$cap.crop\" ] && wl-copy < \"$cap.crop\" || {failed}"
        );
    }
    let dir = q(save_dir);
    format!(
        "{taking}mkdir -p {dir} && f={dir}/\"screenshot-$(date '+%Y-%m-%d_%H.%M.%S').png\" && \
         {{ {crop} png:- 2>\"$cap.err\" > \"$f.part\" && [ -s \"$f.part\" ] || {{ rm -f \"$f.part\"; {failed}; }}; }} && \
         mv \"$f.part\" \"$f\" && wl-copy < \"$f\""
    )
}

/// shot with copy off: save only, the clipboard left alone.
pub fn save_only(path: &str, px: &Rect, dir: &str) -> String {
    let dir = q(dir);
    format!(
        "mkdir -p {dir} && f={dir}/\"screenshot-$(date '+%Y-%m-%d_%H.%M.%S').png\" && \
         if {} \"png:$f.part\" && mv \"$f.part\" \"$f\"; \
         then notify-send -a \"Screen Snip\" -i image-x-generic \"Screenshot saved\" \"$f\"; \
         else rm -f \"$f.part\"; notify-send -a \"Screen Snip\" -i image-x-generic \"Screenshot failed\" \"could not crop the capture\"; fi; \
         rm -f {}",
        crop(path, px),
        q(path)
    )
}

/// shot + edit: into satty or swappy. The capture goes as soon as it is cropped, not when the
/// editor closes.
pub fn edit(path: &str, px: &Rect, satty: bool) -> String {
    let tool = if satty { "satty" } else { "swappy" };
    format!("{{ {} png:-; rm -f {}; }} | {tool} -f -", crop(path, px), q(path))
}

/// Where search puts the picture, for the image search to fetch: a public host that keeps a
/// file for some hours. `Action::note` names it.
pub const SEARCH_HOST: &str = "uguu.se";

/// search: upload the region and print its address. `$1` is the capture, `$2` the crop, `$3`
/// the host.
const SEARCH: &str = r#"set -o pipefail
trap 'rm -f "$1"' EXIT
magick "png:$1" -crop "$2" +repage png:- |
    curl -sf --connect-timeout 10 --max-time 120 -F 'files[]=@-;filename=region.png' "https://$3/upload" |
    jq -r '.files[0].url'"#;

/// The image search for the region, to open in the browser; nothing when the upload failed.
pub async fn search(path: String, px: Rect, engine: String) -> Option<String> {
    let (ok, out) = run_args(SEARCH, &[&path, &px.crop(), SEARCH_HOST]).await;
    search_page(&engine, ok, &out)
}

fn search_page(engine: &str, ok: bool, out: &str) -> Option<String> {
    let picture = out.trim();
    (ok && picture.starts_with("https://")).then(|| format!("{engine}{picture}"))
}

/// Open the search, as the user's own browser with their own `PATH`, or say that there is none.
pub fn searched(page: Option<String>) {
    match page {
        Some(url) => apps::open(&url),
        None => notify(
            "Image search failed",
            &format!("could not upload the region to {SEARCH_HOST}"),
        ),
    }
}

/// A notification of the tool's, sent with the shell's own `notify-send`.
pub fn notify(title: &str, body: &str) {
    apps::sh_args(
        "exec notify-send -a 'Screen Snip' -i image-x-generic -- \"$1\" \"$2\"",
        &[title, body],
    );
}

/// record: Memento on the region, in global logical pixels (the output under its centre is
/// recorded, cropped to it).
pub fn record(global: &Rect, output: &str, sound: bool, mic: bool) -> crate::services::recorder::Request {
    let rect = hecate_memento_model::Rect {
        x: global.x.round() as i32,
        y: global.y.round() as i32,
        width: global.w.round().max(2.) as u32,
        height: global.h.round().max(2.) as u32,
    };
    crate::services::recorder::Request {
        target: hecate_memento_model::Target::Region(rect),
        label: format!("a region of {output}"),
        system_audio: Some(sound),
        microphone: Some(mic),
    }
}

/// ocr (and translate): `hecate-ocr` (PaddleOCR) on the region, as text to copy. `lang` is the
/// translator's source language, which picks the recognizer it tries first.
pub fn ocr(path: &str, px: &Rect, lang: &str) -> String {
    format!(
        "set -o pipefail; {} png:- | hecate-ocr --text --lang {} - 2>/dev/null; status=$?; rm -f {}; exit $status",
        crop(path, px),
        q(lang),
        q(path)
    )
}

/// pick: the one pixel as `#rrggbb`.
pub fn pick(path: &str, px: &Rect) -> String {
    format!(
        "{} -format '#%[hex:u.p{{0,0}}]' info: | cut -c1-7; rm -f {}",
        crop(path, px),
        q(path)
    )
}

/// ask: the region as a PNG where the ask panel takes it (`ClaudeAsk.regionPath`).
pub fn ask_path() -> String {
    let run = std::env::var("XDG_RUNTIME_DIR")
        .unwrap_or_else(|_| format!("{}/.cache", std::env::var("HOME").unwrap_or_default()));
    format!("{run}/hecate-claude-ask/region.png")
}

pub fn ask(path: &str, px: &Rect, to: &str) -> String {
    format!(
        "mkdir -p \"$(dirname {})\" && {} {}; status=$?; rm -f {}; exit $status",
        q(to),
        crop(path, px),
        q(&format!("png:{to}")),
        q(path)
    )
}

/// Run `bash -c script` on the services' runtime: its status and stdout.
pub async fn run(script: String) -> (bool, String) {
    run_args(&script, &[]).await
}

/// [`run`], with what the script gets as `$1`.. without any quoting.
async fn run_args(script: &str, args: &[&str]) -> (bool, String) {
    let fut = tokio::process::Command::new("bash")
        .args(["-c", script, "_"])
        .args(args)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output();
    match crate::services::hub::runtime().spawn(fut).await {
        Ok(Ok(o)) => (
            o.status.success(),
            String::from_utf8_lossy(&o.stdout).into_owned(),
        ),
        _ => (false, String::new()),
    }
}

/// Run a script detached.
pub fn detach(script: &str) {
    apps::sh(script);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands() {
        let px = Rect::new(10., 20., 30., 40.);
        assert_eq!(
            crop("/t/a b.png", &px),
            "magick 'png:/t/a b.png' -crop 30x40+10+20 +repage"
        );
        assert_eq!(q("it's"), "'it'\\''s'");
        assert!(copy("/t/a.png", &px, "").contains("wl-copy < \"$cap.crop\""));
        assert!(copy("/t/a.png", &px, "/p").contains("mkdir -p '/p'"));
        let r = record(&Rect::new(1920., 0., 100.4, 50.), "DP-1", true, false);
        assert_eq!(
            r.target,
            hecate_memento_model::Target::Region(hecate_memento_model::Rect {
                x: 1920,
                y: 0,
                width: 100,
                height: 50
            })
        );
        assert_eq!((r.system_audio, r.microphone), (Some(true), Some(false)));
        assert_eq!(r.label, "a region of DP-1");
        assert!(pick("/t/a.png", &Rect::new(5., 6., 1., 1.)).contains("-crop 1x1+5+6"));
    }

    /// The scripts, run with stand-ins for the tools: what each was given is in `<tool>.log`.
    struct Bench(std::path::PathBuf);

    impl Bench {
        fn new(name: &str, tools: &[(&str, &str)]) -> Self {
            use std::os::unix::fs::PermissionsExt;
            let dir = std::env::temp_dir().join(format!("region-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            for d in ["bin", "capture", "tmp"] {
                std::fs::create_dir_all(dir.join(d)).unwrap();
            }
            let bash = std::env::split_paths(&std::env::var_os("PATH").unwrap())
                .map(|d| d.join("bash"))
                .find(|p| p.exists())
                .unwrap();
            for (tool, script) in tools {
                let at = dir.join("bin").join(tool);
                let log = dir.join(format!("{tool}.log"));
                let log = q(&log.display().to_string());
                std::fs::write(
                    &at,
                    format!("#!{}\nprintf '%s\\n' \"$@\" >> {log}\n{script}\n", bash.display()),
                )
                .unwrap();
                std::fs::set_permissions(&at, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            std::fs::write(dir.join("capture/cap.png"), "the whole screen").unwrap();
            Self(dir)
        }

        fn cap(&self) -> String {
            self.0.join("capture/cap.png").display().to_string()
        }

        fn run(&self, script: &str, args: &[&str]) -> (bool, String) {
            let path = format!(
                "{}:{}",
                self.0.join("bin").display(),
                std::env::var("PATH").unwrap()
            );
            let out = std::process::Command::new("bash")
                .args(["-c", script, "_"])
                .args(args)
                .env("PATH", path)
                .env("TMPDIR", self.0.join("tmp"))
                .current_dir(&self.0)
                .output()
                .unwrap();
            (out.status.success(), String::from_utf8(out.stdout).unwrap())
        }

        fn log(&self, tool: &str) -> String {
            std::fs::read_to_string(self.0.join(format!("{tool}.log"))).unwrap_or_default()
        }

        fn left(&self, dir: &str) -> usize {
            std::fs::read_dir(self.0.join(dir)).unwrap().count()
        }
    }

    impl Drop for Bench {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const PX: Rect = Rect {
        x: 1.,
        y: 2.,
        w: 3.,
        h: 4.,
    };

    /// `ls` as the crop runs: where the script keeps its files meanwhile.
    const LIST: &str = "ls -A \"$TMPDIR\" >&2; ls -A \"$TMPDIR\" >> shared; echo crop";

    #[test]
    fn a_shot_keeps_its_files_out_of_the_shared_temp_dir() {
        let b = Bench::new("copy", &[("magick", LIST), ("wl-copy", "cat >> wl-copy.log")]);
        b.run(&copy(&b.cap(), &PX, ""), &[]);
        assert_eq!(b.log("wl-copy"), "\ncrop\n", "copied");
        assert_eq!(std::fs::read_to_string(b.0.join("shared")).unwrap(), "");
        assert_eq!((b.left("capture"), b.left("tmp")), (0, 0));
    }

    #[test]
    fn a_capture_goes_when_the_action_fails() {
        let save = |b: &Bench| b.0.join("shots").display().to_string();
        type Script<'a> = &'a dyn Fn(&Bench) -> String;
        let scripts: [(&str, Script); 4] = [
            ("copy", &|b| copy(&b.cap(), &PX, "")),
            ("copy and save", &|b| copy(&b.cap(), &PX, &save(b))),
            ("save", &|b| save_only(&b.cap(), &PX, &save(b))),
            ("edit", &|b| edit(&b.cap(), &PX, true)),
        ];
        for (name, script) in scripts {
            let b = Bench::new(
                "fails",
                &[
                    ("magick", "echo no such picture >&2; exit 1"),
                    ("notify-send", ""),
                    ("wl-copy", ""),
                    ("satty", "cat > /dev/null"),
                ],
            );
            b.run(&script(&b), &[]);
            assert_eq!((b.left("capture"), b.left("tmp")), (0, 0), "{name}");
            assert_eq!(b.log("wl-copy"), "", "{name}");
            if name.starts_with("copy") {
                assert!(b.log("notify-send").contains("no such picture"), "{name}");
            }
        }
    }

    #[test]
    fn the_capture_is_gone_while_the_editor_is_open() {
        let b = Bench::new(
            "edit",
            &[
                ("magick", "echo crop"),
                ("satty", "cat > /dev/null; ls -A capture > left"),
            ],
        );
        b.run(&edit(&b.cap(), &PX, true), &[]);
        assert_eq!(std::fs::read_to_string(b.0.join("left")).unwrap(), "");
    }

    #[test]
    fn a_search_finds_the_uploaded_picture_and_runs_nothing_from_the_config() {
        let b = Bench::new(
            "search",
            &[
                ("magick", "echo crop"),
                ("curl", "cat > uploaded; echo answer"),
                ("jq", "cat > /dev/null; echo https://a.uguu.se/x.png"),
            ],
        );
        let (ok, out) = b.run(SEARCH, &[&b.cap(), &PX.crop(), SEARCH_HOST]);
        let engine = "https://lens/$(touch ran)\"?url=";
        assert_eq!(
            search_page(engine, ok, &out),
            Some(format!("{engine}https://a.uguu.se/x.png"))
        );
        assert_eq!(std::fs::read_to_string(b.0.join("uploaded")).unwrap(), "crop\n");
        assert!(b.log("curl").contains("--max-time"));
        assert!(b.log("curl").contains("https://uguu.se/upload"));
        assert_eq!(b.left("capture"), 0);
    }

    #[test]
    fn a_failed_upload_has_no_page_to_open() {
        for (magick, curl) in [
            ("exit 1", "cat > /dev/null; echo '{}'"),
            ("echo crop", "cat > /dev/null; exit 7"),
            ("echo crop", "cat > /dev/null; echo '{}'"),
        ] {
            let b = Bench::new(
                "search-fails",
                &[
                    ("magick", magick),
                    ("curl", curl),
                    ("jq", "cat > /dev/null; echo null"),
                ],
            );
            let (ok, out) = b.run(SEARCH, &[&b.cap(), &PX.crop(), SEARCH_HOST]);
            assert_eq!(
                search_page("https://lens/?url=", ok, &out),
                None,
                "{magick} / {curl}"
            );
            assert_eq!(b.left("capture"), 0);
        }
    }
}
