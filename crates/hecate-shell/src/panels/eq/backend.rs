//! `scripts/eq/equalizer.sh`, which does the EasyEffects plumbing: every call is
//! `bash equalizer.sh <state dir> <command> [args]`. It reads and rewrites one state file, so
//! the writes go through one queue and run one after the other (the QML shell ran each as its
//! own detached process and could race itself while a band was dragged).

use std::path::PathBuf;
use std::process::Stdio;
use std::sync::OnceLock;

use tokio::sync::mpsc;

use crate::panels::quick::support;

pub fn state_dir() -> PathBuf {
    support::state_dir().join("eq")
}

async fn invoke(args: Vec<String>) -> Option<String> {
    let dir = state_dir();
    let _ = std::fs::create_dir_all(&dir);
    let fut = tokio::process::Command::new("bash")
        .arg(support::script("eq/equalizer.sh"))
        .arg(&dir)
        .args(&args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    let out = match fut.await {
        Ok(o) => o,
        Err(e) => {
            tracing::warn!(
                "eq: equalizer.sh {}: {e}",
                args.first().map(String::as_str).unwrap_or("")
            );
            return None;
        }
    };
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Ask the script and wait for what it prints. Not queued: reads don't change the state file.
pub async fn read(args: &[&str]) -> Option<String> {
    let args: Vec<String> = args.iter().map(|s| (*s).to_owned()).collect();
    crate::services::hub::runtime()
        .spawn(invoke(args))
        .await
        .ok()
        .flatten()
}

fn queue() -> &'static mpsc::UnboundedSender<Vec<String>> {
    static TX: OnceLock<mpsc::UnboundedSender<Vec<String>>> = OnceLock::new();
    TX.get_or_init(|| {
        let (tx, mut rx) = mpsc::unbounded_channel::<Vec<String>>();
        crate::services::hub::runtime().spawn(async move {
            while let Some(args) = rx.recv().await {
                invoke(args).await;
            }
        });
        tx
    })
}

/// Run a command that changes things, after the ones before it.
pub fn write(args: &[&str]) {
    let _ = queue().send(args.iter().map(|s| (*s).to_owned()).collect());
}

/// Like [`write`], for arguments that aren't all literals.
pub fn write_owned(args: Vec<String>) {
    let _ = queue().send(args);
}

/// `eq_state.json`: band gains are strings or numbers (`jq --arg` writes strings).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Snapshot {
    pub bands: [f32; 10],
    pub preset: String,
    pub preamp: f32,
    pub pending: bool,
}

fn number(v: Option<&serde_json::Value>) -> f32 {
    match v {
        Some(serde_json::Value::Number(n)) => n.as_f64().unwrap_or(0.) as f32,
        Some(serde_json::Value::String(s)) => s.trim().parse().unwrap_or(0.),
        _ => 0.,
    }
}

pub fn parse_snapshot(json: &str) -> Option<Snapshot> {
    let v: serde_json::Value = serde_json::from_str(json.trim()).ok()?;
    let mut bands = [0.; 10];
    for (i, b) in bands.iter_mut().enumerate() {
        *b = number(v.get(format!("b{}", i + 1)));
    }
    Some(Snapshot {
        bands,
        preset: v
            .get("preset")
            .and_then(|p| p.as_str())
            .unwrap_or("Custom")
            .to_owned(),
        preamp: number(v.get("preamp")),
        pending: v.get("pending").and_then(|p| p.as_bool()).unwrap_or(false),
    })
}

/// `custom_presets.json`: name to bands.
pub fn parse_custom(json: &str) -> Vec<(String, [f32; 10])> {
    let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(json.trim()) else {
        return Vec::new();
    };
    map.into_iter()
        .map(|(name, v)| {
            let mut bands = [0.; 10];
            for (i, b) in bands.iter_mut().enumerate() {
                *b = number(v.get(format!("b{}", i + 1)));
            }
            (name, bands)
        })
        .collect()
}

pub fn parse_list(json: &str) -> Vec<String> {
    serde_json::from_str(json.trim()).unwrap_or_default()
}

pub fn truthy(text: &str) -> bool {
    matches!(text.trim(), "true" | "1")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_state_file_has_strings_and_numbers() {
        let s = parse_snapshot(
            r#"{"b1":"5","b2":7,"b3":"-2","b4":0,"b5":0,"b6":0,"b7":0,"b8":0,"b9":0,"b10":"12","preset":"Bass","preamp":"3","dim":0.3,"pending":true}"#,
        )
        .unwrap();
        assert_eq!(s.bands, [5., 7., -2., 0., 0., 0., 0., 0., 0., 12.]);
        assert_eq!((s.preset.as_str(), s.preamp, s.pending), ("Bass", 3., true));
    }

    #[test]
    fn a_state_file_that_is_not_there_yet_is_left_alone() {
        assert_eq!(parse_snapshot(""), None);
        assert_eq!(parse_snapshot("not json"), None);
    }

    #[test]
    fn custom_presets_and_lists() {
        let c = parse_custom(
            r#"{"night":{"b1":1,"b2":2,"b3":3,"b4":4,"b5":5,"b6":6,"b7":7,"b8":8,"b9":9,"b10":10}}"#,
        );
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].0, "night");
        assert_eq!(c[0].1[9], 10.);
        assert_eq!(parse_list(r#"["output","game"]"#), vec!["output", "game"]);
        assert!(parse_list("oops").is_empty());
        assert!(truthy("true\n") && truthy("1") && !truthy("false") && !truthy(""));
    }
}
