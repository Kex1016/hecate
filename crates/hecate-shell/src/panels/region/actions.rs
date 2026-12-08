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

/// The record script the QML shell ships (`Directories.recordScriptPath`): `$HECATE_SHELL_SCRIPTS`,
/// the linked config, next to the QML IPC wrapper of the package, else the checkout.
pub fn record_script() -> String {
    let rel = "videos/record.sh";
    let mut candidates = Vec::new();
    if let Ok(dir) = std::env::var("HECATE_SHELL_SCRIPTS") {
        candidates.push(format!("{dir}/{rel}"));
    }
    let config = std::env::var("XDG_CONFIG_HOME")
        .unwrap_or_else(|_| format!("{}/.config", std::env::var("HOME").unwrap_or_default()));
    candidates.push(format!("{config}/quickshell/end4-pC/scripts/{rel}"));
    if let Ok(ipc) = std::env::var(crate::ipc::client::QML_IPC_ENV)
        && let Some(bin) = std::path::Path::new(&ipc).parent()
    {
        candidates.push(format!(
            "{}/share/hecate-shell/end4-pC/scripts/{rel}",
            bin.parent().unwrap_or(bin).display()
        ));
    }
    candidates.push(format!(
        "{}/../../shell/end4-pC/scripts/{rel}",
        env!("CARGO_MANIFEST_DIR")
    ));
    candidates
        .iter()
        .find(|c| std::path::Path::new(c).exists())
        .cloned()
        .unwrap_or_else(|| candidates[0].clone())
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

/// record: the record script on the region, in global logical pixels (wf-recorder's `-g`).
pub fn record(script: &str, global: &Rect, sound: bool, mic: bool) -> Vec<String> {
    let mut argv = vec![
        script.to_owned(),
        "--region".into(),
        format!(
            "{},{} {}x{}",
            global.x.round(),
            global.y.round(),
            global.w.round(),
            global.h.round()
        ),
    ];
    if sound {
        argv.push("--sound".into());
    }
    if mic {
        argv.push("--mic".into());
    }
    argv
}

/// ocr (and translate): every installed tesseract language at once.
pub fn ocr(path: &str, px: &Rect) -> String {
    format!(
        "set -o pipefail; {} png:- | tesseract stdin stdout -l \"$(tesseract --list-langs | awk 'NR>1 && $1 != \"osd\" {{print $1}}' | tr '\\n' '+' | sed 's/+$//')\" 2>/dev/null; rm -f {}",
        crop(path, px),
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
        assert_eq!(
            record("rec.sh", &Rect::new(1920., 0., 100.4, 50.), true, false),
            vec!["rec.sh", "--region", "1920,0 100x50", "--sound"]
        );
        assert!(pick("/t/a.png", &Rect::new(5., 6., 1., 1.)).contains("-crop 1x1+5+6"));
    }
}
