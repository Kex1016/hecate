//! What the tools do with a region: the commands of `ScreenshotAction`, `RegionSelection`
//! and `RegionSelector`, run on the capture.

use std::path::PathBuf;
use std::sync::Once;
use std::time::Duration;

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

/// Who search sends the picture to. `Action::note` names it.
pub const SEARCH_AT: &str = "google lens";

/// search: the region as a PNG in base64. `$1` is the capture, `$2` the crop. Google Lens refuses a
/// picture over about 20 MB, so a region of more than 4 million pixels is shrunk to that many: at
/// 8 bits a channel it can't get past 16 MB.
const SEARCH: &str = r#"set -o pipefail
trap 'rm -f "$1"' EXIT
magick "png:$1" -crop "$2" +repage -resize '4000000@>' -depth 8 png:- | base64 -w0"#;

/// The page that hands the region to Google Lens, to open in the browser; nothing when the crop
/// failed. The browser sends the picture itself: Lens shows a search only to whoever uploaded
/// it, and so no other host gets to see it. The page lies next to the capture, where only the
/// user can read it.
pub async fn search(path: String, px: Rect) -> Option<PathBuf> {
    let (ok, picture) = run_args(SEARCH, &[&path, &px.crop()]).await;
    let page = PathBuf::from(format!("{path}.html"));
    let html = search_page(&picture).filter(|_| ok)?;
    match std::fs::write(&page, html) {
        Ok(()) => Some(page),
        Err(e) => {
            tracing::warn!("region: {}: {e}", page.display());
            None
        }
    }
}

fn search_page(picture: &str) -> Option<String> {
    let base64 = |c: char| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=');
    if picture.is_empty() || !picture.chars().all(base64) {
        return None;
    }
    Some(format!(
        r#"<!doctype html>
<meta charset="utf-8">
<meta name="color-scheme" content="dark light">
<title>region search</title>
<noscript><style>#sending {{ display: none }}</style><p>This page needs JavaScript to send the region to Google Lens.</p></noscript>
<p id="sending">Sending the region to Google Lens…</p>
<form method="post" enctype="multipart/form-data"><input type="file" name="encoded_image" hidden></form>
<script>
const bytes = Uint8Array.from(atob("{picture}"), c => c.charCodeAt(0));
const files = new DataTransfer();
files.items.add(new File([bytes], "region.png", {{ type: "image/png" }}));
const form = document.forms[0];
form.encoded_image.files = files.files;
form.action = "https://lens.google.com/v3/upload?ep=ccm&s=&st=" + Date.now();
form.submit();
</script>
"#
    ))
}

/// How long the browser has to open the page before it is removed.
const SEARCH_PAGE_LASTS: Duration = Duration::from_secs(60);

/// Open the search's page in the user's own browser with their own `PATH`, or say that the crop
/// failed.
pub fn searched(page: Option<PathBuf>) {
    let Some(page) = page else {
        return notify("Image search failed", "could not crop the capture");
    };
    apps::open(&page.display().to_string());
    crate::services::hub::runtime().spawn(remove_after(page, SEARCH_PAGE_LASTS));
}

async fn remove_after(page: PathBuf, delay: Duration) {
    tokio::time::sleep(delay).await;
    let _ = tokio::fs::remove_file(page).await;
}

/// Say, once for each start of the shell, that a search address of the user's own does nothing.
pub fn warn_of_ignored_engine(engine: &str) {
    static SAID: Once = Once::new();
    if ignored_engine(engine) {
        SAID.call_once(|| {
            notify(
                "Image search uses Google Lens",
                "The address in search.imageSearch.imageSearchEngineBaseUrl has no effect any more.",
            );
        });
    }
}

fn default_engine() -> String {
    let search = crate::config::Config::default().search;
    search.image_search.image_search_engine_base_url
}

fn ignored_engine(engine: &str) -> bool {
    let engine = engine.trim();
    !engine.is_empty() && engine != default_engine()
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
    fn a_search_gives_the_browser_the_region_and_leaves_no_capture() {
        let b = Bench::new("search", &[("magick", "printf crop")]);
        let (ok, out) = b.run(SEARCH, &[&b.cap(), &PX.crop()]);
        assert!(ok);
        assert!(b.log("magick").contains("3x4+1+2"));
        let page = search_page(&out).unwrap();
        assert!(page.contains(r#"atob("Y3JvcA==")"#), "{page}");
        // the only place the picture goes
        let hosts: Vec<_> = page.match_indices("://").collect();
        assert_eq!(hosts.len(), 1);
        assert!(page.contains("https://lens.google.com/v3/upload?"));
        assert_eq!(b.left("capture"), 0);
    }

    #[test]
    fn a_failed_crop_has_no_page_to_open() {
        let b = Bench::new("search-fails", &[("magick", "exit 1")]);
        let (ok, out) = b.run(SEARCH, &[&b.cap(), &PX.crop()]);
        assert!(!ok);
        assert_eq!(search_page(&out), None);
        assert_eq!(
            search_page("\");alert(1)//"),
            None,
            "only base64 goes into the page"
        );
        assert_eq!(b.left("capture"), 0);
    }

    #[test]
    fn a_large_region_is_shrunk_for_a_search() {
        let b = Bench::new("search-large", &[("magick", "printf crop")]);
        b.run(SEARCH, &[&b.cap(), &PX.crop()]);
        let log = b.log("magick");
        assert!(log.contains("-resize\n4000000@>\n-depth\n8\n"), "{log}");
    }

    #[test]
    fn the_page_goes_after_its_time() {
        let b = Bench::new("search-page", &[]);
        let page = b.0.join("capture/cap.png.html");
        std::fs::write(&page, "").unwrap();
        let rt = crate::services::hub::runtime();
        let job = rt.spawn(remove_after(page.clone(), Duration::from_millis(300)));
        std::thread::sleep(Duration::from_millis(50));
        assert!(page.exists(), "the browser still has to open it");
        rt.block_on(job).unwrap();
        assert!(!page.exists());
    }

    #[test]
    fn only_an_address_of_the_users_own_is_warned_about() {
        let default = default_engine();
        assert!(!ignored_engine(&default));
        assert!(!ignored_engine(" "));
        assert!(ignored_engine(
            "https://yandex.com/images/search?rpt=imageview&url="
        ));
    }
}
