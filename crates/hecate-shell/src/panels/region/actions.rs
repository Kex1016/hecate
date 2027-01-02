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

fn notify_failed(what: &str) -> String {
    format!(
        "{{ rm -f \"$err.png\"; notify-send -a \"Screen Snip\" -i image-x-generic \"Screenshot failed\" \"{what}: $(tr '\\n' ' ' < \"$err\")\"; rm -f \"$err\"; exit 1; }}"
    )
}

/// shot: to the clipboard, and into `save_dir` when it is set.
pub fn copy(path: &str, px: &Rect, save_dir: &str) -> String {
    let cap = q(path);
    let crop = crop(path, px);
    let failed = notify_failed("could not crop the capture");
    if save_dir.is_empty() {
        return format!(
            "err=$(mktemp) && {crop} png:- 2>\"$err\" > \"$err.png\" && [ -s \"$err.png\" ] && wl-copy < \"$err.png\" && rm -f \"$err\" \"$err.png\" {cap} || {failed}"
        );
    }
    let dir = q(save_dir);
    format!(
        "err=$(mktemp) && mkdir -p {dir} && f={dir}/\"screenshot-$(date '+%Y-%m-%d_%H.%M.%S').png\" && \
         {{ {crop} png:- 2>\"$err\" > \"$f.part\" && [ -s \"$f.part\" ] || {{ rm -f \"$f.part\"; {failed}; }}; }} && \
         rm -f \"$err\" && mv \"$f.part\" \"$f\" && wl-copy < \"$f\" && rm -f {cap}"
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

/// shot + edit: into satty or swappy.
pub fn edit(path: &str, px: &Rect, satty: bool) -> String {
    let tool = if satty { "satty" } else { "swappy" };
    format!("{} png:- | {tool} -f - && rm -f {}", crop(path, px), q(path))
}

/// search: upload the region and open the image search with its URL.
pub fn search(path: &str, px: &Rect, engine: &str) -> String {
    format!(
        "{} {} && xdg-open \"{engine}$(curl -sF files[]=@{} https://uguu.se/upload | jq -r '.files[0].url')\" && rm -f {}",
        crop(path, px),
        q(&format!("png:{path}")),
        q(path),
        q(path)
    )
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
    let fut = tokio::process::Command::new("bash")
        .args(["-c", &script])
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
        assert!(copy("/t/a.png", &px, "").contains("wl-copy < \"$err.png\""));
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
}
