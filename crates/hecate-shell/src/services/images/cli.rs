//! The old scripts' command lines, so the QML shell can call `hecate-shell images <tool>`
//! where it called the `*-venv.sh` wrappers. Output matches the scripts: `thumbgen` prints
//! `PROGRESS i/total FILE path` lines with `--machine_progress` and a closing line, `regions`
//! prints a JSON array, `color` reads an image on stdin and prints `{"background","text"}`.

use std::io::{Read, Write};
use std::path::PathBuf;

use super::{color, regions, thumbs};

const DEFAULT_IMAGE_PATH: &str = "/tmp/quickshell/media/screenshot/image";

/// Run `tool` (`thumbgen`, `regions` or `color`) with the script's arguments. Returns the
/// process exit code.
pub fn run(
    tool: &str,
    args: &[String],
    stdin: &mut dyn Read,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    let result = match tool {
        "thumbgen" => thumbgen(args, out),
        "regions" => find(args, out),
        "color" => text_color(stdin, out),
        other => Err(format!("unknown image tool '{other}' (thumbgen, regions, color)")),
    };
    match result {
        Ok(()) => 0,
        Err(e) => {
            let _ = writeln!(err, "{e}");
            1
        }
    }
}

/// `--flag value`, `--flag=value` and `-f value` over a flat argument list.
struct Args<'a> {
    args: &'a [String],
}

impl Args<'_> {
    fn value(&self, names: &[&str]) -> Result<Option<String>, String> {
        let mut i = 0;
        let mut found = None;
        while i < self.args.len() {
            let a = &self.args[i];
            for n in names {
                if a == n {
                    found = Some(
                        self.args
                            .get(i + 1)
                            .cloned()
                            .ok_or(format!("{n} needs a value"))?,
                    );
                    i += 1;
                    break;
                } else if let Some(v) = a.strip_prefix(&format!("{n}=")) {
                    found = Some(v.to_string());
                    break;
                }
            }
            i += 1;
        }
        Ok(found)
    }
    fn flag(&self, names: &[&str]) -> bool {
        self.args.iter().any(|a| names.contains(&a.as_str()))
    }
    fn parsed<T: std::str::FromStr>(&self, names: &[&str]) -> Result<Option<T>, String> {
        self.value(names)?
            .map(|v| {
                v.parse::<T>()
                    .map_err(|_| format!("{}: '{v}' is not a valid value", names[0]))
            })
            .transpose()
    }
}

fn thumbgen(args: &[String], out: &mut dyn Write) -> Result<(), String> {
    let a = Args { args };
    let dir = a
        .value(&["-d", "--img_dirs"])?
        .ok_or("Missing option '-d' / '--img_dirs'")?;
    let size = a.value(&["-s", "--size"])?.unwrap_or_else(|| "normal".into());
    let size = thumbs::Size::parse(&size).ok_or(format!("invalid size '{size}'"))?;
    let workers = a.parsed::<usize>(&["-w", "--workers"])?.unwrap_or(1);
    let (only_images, recursive, machine) = (
        a.flag(&["-i", "--only_images"]),
        a.flag(&["-r", "--recursive"]),
        a.flag(&["--machine_progress"]),
    );
    let root = thumbs::cache_root();
    let w = |e: std::io::Error| e.to_string();

    // one path: a folder's name may have spaces
    for dir in [PathBuf::from(dir)] {
        if !dir.is_dir() {
            return Err(format!(
                "{} doesn't exist or isn't a valid directory!",
                dir.display()
            ));
        }
        let mut files = thumbs::list_files(&dir, recursive).map_err(w)?;
        writeln!(
            out,
            "Found {} files in the directory: {}",
            files.len(),
            dir.display()
        )
        .map_err(w)?;
        if only_images {
            files = thumbs::only_images(files);
            writeln!(out, "Found {} images", files.len()).map_err(w)?;
        }
        let mut write_err = None;
        thumbs::thumbnail_files(&root, size, &files, workers, |done, total, file| {
            if machine {
                write_err =
                    write_err
                        .take()
                        .or(writeln!(out, "PROGRESS {done}/{total} FILE {}", file.display())
                            .and_then(|_| out.flush())
                            .err());
            }
        });
        if let Some(e) = write_err {
            return Err(e.to_string());
        }
    }
    writeln!(out, "Thumbnail Generation Completed!").map_err(w)
}

fn find(args: &[String], out: &mut dyn Write) -> Result<(), String> {
    let a = Args { args };
    let d = regions::Params::default();
    let path = a
        .value(&["-i", "--image"])?
        .unwrap_or_else(|| DEFAULT_IMAGE_PATH.into());
    let p = regions::Params {
        min_width: a.parsed(&["--min-width"])?.unwrap_or(d.min_width),
        min_height: a.parsed(&["--min-height"])?.unwrap_or(d.min_height),
        max_width: a.parsed(&["--max-width"])?,
        max_height: a.parsed(&["--max-height"])?,
        quality: a.flag(&["--quality"]),
        k: a.parsed(&["--k"])?.unwrap_or(d.k),
        min_size: a.parsed(&["--min-size"])?.unwrap_or(d.min_size),
        sigma: a.parsed(&["--sigma"])?.unwrap_or(d.sigma),
        resize_factor: a.parsed(&["--resize-factor"])?.unwrap_or(d.resize_factor),
    };
    let img = image::open(&path)
        .map_err(|_| format!("Error: Could not load image {path}"))?
        .to_rgb8();
    let mut found = regions::find_regions(&img, &p);
    if a.flag(&["--single"]) {
        found.sort_by_key(|r| std::cmp::Reverse(r.width * r.height));
        found.truncate(1);
    }
    let json = if a.flag(&["--hyprctl"]) {
        serde_json::to_string(
            &found
                .iter()
                .map(|r| serde_json::json!({"at": [r.x, r.y], "size": [r.width, r.height]}))
                .collect::<Vec<_>>(),
        )
    } else {
        serde_json::to_string(&found)
    }
    .map_err(|e| e.to_string())?;
    writeln!(out, "{json}").map_err(|e| e.to_string())?;

    if let Some(debug) = a.value(&["-do", "--debug-output"])? {
        let mut canvas = img;
        for r in &found {
            draw_box(&mut canvas, r);
        }
        canvas.save(&debug).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// A 2 px red outline, like `cv2.rectangle(..., (0, 0, 255), 2)`.
fn draw_box(img: &mut image::RgbImage, r: &regions::Region) {
    let red = image::Rgb([255, 0, 0]);
    let (w, h) = (img.width() as i32, img.height() as i32);
    let mut put = |x: i32, y: i32| {
        if (0..w).contains(&x) && (0..h).contains(&y) {
            img.put_pixel(x as u32, y as u32, red);
        }
    };
    for t in 0..2 {
        for x in r.x..=r.x + r.width {
            put(x, r.y + t);
            put(x, r.y + r.height - t);
        }
        for y in r.y..=r.y + r.height {
            put(r.x + t, y);
            put(r.x + r.width - t, y);
        }
    }
}

fn text_color(stdin: &mut dyn Read, out: &mut dyn Write) -> Result<(), String> {
    let mut bytes = Vec::new();
    stdin.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    // The script reports failures as JSON on stdout with a zero exit status.
    let json = match color::detect_bytes(&bytes) {
        Ok(c) => serde_json::to_string(&c),
        Err(e) => serde_json::to_string(&serde_json::json!({ "error": e })),
    }
    .map_err(|e| e.to_string())?;
    writeln!(out, "{json}").map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_tool(tool: &str, args: &[&str], stdin: &[u8]) -> (i32, String, String) {
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = run(tool, &args, &mut &stdin[..], &mut out, &mut err);
        (
            code,
            String::from_utf8(out).unwrap(),
            String::from_utf8(err).unwrap(),
        )
    }

    #[test]
    fn color_reads_stdin_and_reports_errors_as_json() {
        let mut png = Vec::new();
        image::RgbImage::from_pixel(4, 4, image::Rgb([9, 9, 9]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let (code, out, _) = run_tool("color", &[], &png);
        assert_eq!(
            (code, out.trim()),
            (0, r##"{"background":"#090909","text":"#090909"}"##)
        );
        let (code, out, _) = run_tool("color", &[], b"junk");
        assert_eq!(
            (code, out.trim()),
            (0, r#"{"error":"Could not decode image data"}"#)
        );
    }

    #[test]
    fn regions_prints_hyprctl_shape() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("s.png");
        let mut img = image::RgbImage::from_pixel(300, 200, image::Rgb([10, 10, 10]));
        for y in 30..150 {
            for x in 40..240 {
                img.put_pixel(x, y, image::Rgb([250, 250, 250]));
            }
        }
        img.save(&file).unwrap();
        let (code, out, _) = run_tool(
            "regions",
            &[
                "--hyprctl",
                "--image",
                file.to_str().unwrap(),
                "--resize-factor",
                "1.0",
                "--k",
                "150",
                "--min-size",
                "20",
                "--sigma",
                "0.8",
                "--min-width",
                "100",
                "--min-height",
                "60",
            ],
            b"",
        );
        assert_eq!(code, 0);
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert!(
            v.as_array()
                .unwrap()
                .iter()
                .all(|r| r["at"].is_array() && r["size"].is_array()),
            "{out}"
        );
        assert!(!v.as_array().unwrap().is_empty());
        let (code, _, err) = run_tool("regions", &["--image", "/nonexistent.png"], b"");
        assert_eq!(code, 1);
        assert!(err.contains("Could not load image"));
    }

    #[test]
    fn thumbgen_takes_a_folder_with_a_space() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("my walls");
        std::fs::create_dir(&dir).unwrap();
        let (code, out, err) = run_tool("thumbgen", &["-d", dir.to_str().unwrap()], b"");
        assert_eq!((code, err.as_str()), (0, ""));
        assert!(
            out.contains(&format!("Found 0 files in the directory: {}", dir.display())),
            "{out}"
        );
    }

    #[test]
    fn thumbgen_needs_a_directory() {
        let (code, _, err) = run_tool("thumbgen", &["-d", "/definitely/not/here"], b"");
        assert_eq!(code, 1);
        assert!(err.contains("doesn't exist"));
        let (code, _, err) = run_tool("nope", &[], b"");
        assert_eq!(code, 1);
        assert!(err.contains("unknown image tool"));
    }
}
