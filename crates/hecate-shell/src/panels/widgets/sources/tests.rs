use serde_json::json;

use super::*;
use crate::panels::widgets::time::{DAY, Local};

#[test]
fn todo_round_trips_in_todo_qml_s_shape() {
    let list = parse_todo(r#"[{"content":"buy tea","done":false},{"content":"ship","done":true},{"bad":1}]"#);
    assert_eq!(list.len(), 2);
    assert!(list[1].done);
    assert_eq!(
        todo_text(&list),
        r#"[{"content":"buy tea","done":false},{"content":"ship","done":true}]"#
    );
    assert!(parse_todo("not json").is_empty());
}

const LAPS: Laps = Laps {
    focus: 1500,
    brk: 300,
    long: 900,
    cycles: 4,
};

#[test]
fn pomodoro_counts_down_and_switches_laps() {
    let mut p = Pomodoro::default();
    assert_eq!(p.mode(LAPS), "focus");
    assert_eq!(p.left(LAPS, 1000, None), 1500);
    p.toggle(LAPS, 1000, 1500);
    assert!(p.running);
    assert_eq!(p.start, 1000);
    assert_eq!(p.left(LAPS, 1100, None), 1400);
    assert_eq!(p.advance(LAPS, 1100), None);
    assert_eq!(p.advance(LAPS, 2500).as_deref(), Some("☕ Break: 5 minutes"));
    assert_eq!(p.mode(LAPS), "break");
    assert_eq!(p.advance(LAPS, 2800).as_deref(), Some("🔴 Focus: 25 minutes"));
    assert_eq!(p.cycle, 1);
    // the fourth break is the long one
    p.cycle = 3;
    assert_eq!(
        p.advance(LAPS, 4300).as_deref(),
        Some("🌿 Long break: 15 minutes")
    );
    assert_eq!(p.mode(LAPS), "long");
    assert_eq!(p.advance(LAPS, 5200).as_deref(), Some("🔴 Focus: 25 minutes"));
    assert_eq!(p.cycle, 0);
    // pausing keeps what is left; resuming moves the start so it carries on
    p.toggle(LAPS, 5300, 1400);
    assert!(!p.running);
    p.toggle(LAPS, 9000, 1400);
    assert_eq!(p.left(LAPS, 9000, None), 1400);
    p.reset(9100);
    assert_eq!((p.running, p.is_break, p.cycle, p.start), (false, false, 0, 9100));
}

#[test]
fn pomodoro_keeps_the_other_keys_of_states_json() {
    let mut states = json!({ "idle": { "inhibit": true }, "timer": { "stopwatch": { "running": true } } });
    let p = Pomodoro {
        running: true,
        start: 42,
        is_break: true,
        cycle: 2,
    };
    p.write_into(&mut states);
    assert_eq!(states["idle"]["inhibit"], json!(true));
    assert_eq!(states["timer"]["stopwatch"]["running"], json!(true));
    assert_eq!(Pomodoro::parse(&states), p);
}

#[test]
fn next_events() {
    let e = parse_next_event(r#"{"title":"Standup","start":1765190000000}"#).unwrap();
    assert_eq!(
        (e.title.as_str(), e.start, e.source.as_str()),
        ("Standup", 1765190000000, "calendar")
    );
    let utc = parse_next_event(r#"{"title":"x","start":"2026-12-08T10:00:00Z","source":"icloud"}"#).unwrap();
    assert_eq!(utc.start, days_ms(2026, 11, 8) + 10 * 3_600_000);
    assert_eq!(utc.source, "icloud");
    let off = parse_iso("2026-12-08T10:00:00.500+01:00").unwrap();
    assert_eq!(off, days_ms(2026, 11, 8) + 9 * 3_600_000 + 500);
    let local = parse_iso("2026-12-08T10:00").unwrap();
    assert_eq!(local, Local::make(2026, 11, 8, 10, 0));
    assert_eq!(parse_iso("2026-12-08"), Some(days_ms(2026, 11, 8)));
    assert_eq!(parse_next_event("{}"), None);
}

fn days_ms(y: i32, m: u32, d: u32) -> i64 {
    crate::panels::widgets::time::days_from_civil(y, m, d) * DAY
}

#[test]
fn os_release() {
    assert_eq!(os_version("NAME=NixOS\nVERSION_ID=\"26.05\"\n"), "26.05");
    assert_eq!(os_version("NAME=x"), "");
}

#[test]
fn df_like_resource_usage_qml() {
    let out = "Filesystem Type 1K-blocks Used Avail Mounted on
/dev/nvme0n1p2 btrfs 1000000 900000 50000 /
/dev/nvme0n1p2 btrfs 1000000 900000 50000 /home
/dev/nvme0n1p1 vfat 500000 1000 499000 /boot
tmpfs tmpfs 100 1 99 /run
/dev/loop0 squashfs 100 100 0 /snap/x
/dev/sda1 ext4 2000000000 100 1900000000 /mnt/big disk
";
    let d = parse_df(out);
    assert_eq!(d.len(), 2);
    assert_eq!(d[0].mount, "/");
    assert!((d[0].fraction - 900000. / 950000.).abs() < 1e-6);
    assert_eq!(d[1].mount, "/mnt/big disk");
    assert_eq!(disk_usage(&d[0]), "879 / 977M");
    assert_eq!(disk_usage(&d[1]), "0.0 / 1.9T");
}

#[test]
fn rates() {
    assert_eq!(format_rate(512.), "512 B/s");
    assert_eq!(format_rate(1_400_000.), "1.4 MB/s");
    assert_eq!(format_rate(123_456.), "123 KB/s");
}

#[test]
fn the_default_route_s_interface() {
    let route = "Iface\tDestination\tGateway\nwlan0\t00000000\t0101A8C0\nwlan0\t0001A8C0\t00000000\n";
    let dev = "Inter-|   Receive\n face |bytes\n    lo: 100 1 0 0 0 0 0 0 100 1 0 0 0 0 0 0\n wlan0: 5000 9 0 0 0 0 0 0 7000 9 0 0 0 0 0 0\n  eth0: 90000 9 0 0 0 0 0 0 1 9 0 0 0 0 0 0\n";
    assert_eq!(net_counters(route, dev), Some(("wlan0".into(), 5000, 7000)));
    // no default route: the busiest that isn't lo
    assert_eq!(net_counters("Iface\n", dev), Some(("eth0".into(), 90000, 1)));
}

#[test]
fn weather_parsing() {
    let w = parse_current(
        r#"{"coord":{"lat":47.5,"lon":19.04},"weather":[{"description":"Light Rain"}],"main":{"temp":3.6},"cod":200}"#,
    )
    .unwrap();
    assert_eq!(
        (w.temp, w.description.as_str(), w.lat),
        (4, "light rain", Some(47.5))
    );
    assert_eq!(parse_current(r#"{"cod":"404","message":"city not found"}"#), None);
    let h = parse_hourly(
        r#"{"hourly":{"time":["2026-12-08T22:00","2026-12-08T23:00"],"precipitation_probability":[40,120]}}"#,
        7,
    );
    assert_eq!(h, vec![("22".into(), 40), ("23".into(), 100)]);
}

#[test]
fn repos_need_you_first() {
    let status = |path: &str, out: &str| parse_status(out, path, "/h/src").expect("a repo");
    let mut r = vec![
        status(
            "/h/src/b",
            "# branch.oid 1\n# branch.head main\n# branch.upstream origin/main\n# branch.ab +0 -0\n",
        ),
        status(
            "/h/src/a",
            "# branch.oid 1\n# branch.head dev\n1 .M N... f\n? g\n",
        ),
        status(
            "/h/src/x/c",
            "# branch.oid 1\n# branch.head (detached)\n# branch.upstream origin/c\n# branch.ab +3 -1\n",
        ),
    ];
    sort_repos(&mut r);
    assert_eq!(r[0].changed, 2);
    assert_eq!(parse_status("", "/h/src/d", "/h/src"), None);
    let names: Vec<&str> = r.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["a", "x/c", "b"]);
    assert_eq!(r[1].branch, "detached");
    assert_eq!((r[1].ahead, r[1].behind), (3, 1));
}

#[test]
fn update_checks() {
    let u = parse_cakeos_check(
        r#"{"installed":"abc1234def","behind":2,"commits":[{"sha":"1111111aaa","subject":"fix(greetd): keep gpu on handover"}]}"#,
    );
    let Updates::CakeOs {
        installed,
        behind,
        commits,
    } = u
    else {
        panic!("{u:?}")
    };
    assert_eq!((installed.as_str(), behind), ("abc1234def", Some(2)));
    assert_eq!(subject(&commits[0].subject), "keep gpu on handover");
    assert_eq!(
        parse_cakeos_check(r#"{"error":"offline"}"#),
        Updates::Error("offline".into())
    );
    assert!(matches!(
        parse_cakeos_check(r#"{"behind":null}"#),
        Updates::CakeOs { behind: None, .. }
    ));
    assert!(matches!(parse_cakeos_check("garbage"), Updates::Error(_)));
}

#[test]
fn commit_subjects() {
    assert_eq!(subject("feat!: drop qml"), "drop qml");
    assert_eq!(
        subject("chore(flake): updated 2 inputs\n\nbody"),
        "updated 2 inputs"
    );
    assert_eq!(subject("Merge branch 'x'"), "Merge branch 'x'");
    assert_eq!(subject("fix(a(b)): c"), "fix(a(b)): c");
    assert_eq!(subject("no colon here"), "no colon here");
}

#[test]
fn a_time_with_an_odd_zone_is_no_time() {
    for odd in [
        "2026-01-05T10:00\u{2212}05:00",
        "2026-01-05T10:00+é",
        "2026-01-05T10:00+1é",
        "2026-00-05T10:00Z",
    ] {
        assert_eq!(parse_iso(odd), None, "{odd}");
    }
}

/// Checkouts under a folder, made with the real git, with no settings but the test's own.
struct Src {
    home: tempfile::TempDir,
}

impl Src {
    fn new() -> Src {
        let home = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir(home.path().join("src")).expect("src");
        std::fs::write(
            home.path().join("gitconfig"),
            "[user]\nname = t\nemail = t@example.org\n[init]\ndefaultBranch = main\n[protocol \"file\"]\nallow = always\n",
        )
        .expect("gitconfig");
        Src { home }
    }

    fn env(&self) -> Vec<(&'static str, std::ffi::OsString)> {
        vec![
            ("GIT_CONFIG_GLOBAL", self.home.path().join("gitconfig").into()),
            ("GIT_CONFIG_NOSYSTEM", "1".into()),
        ]
    }

    fn path(&self, p: &str) -> PathBuf {
        self.home.path().join(p)
    }

    fn git(&self, at: &str, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(self.path(at))
            .args(args)
            .envs(self.env())
            .output()
            .expect("these tests need git");
        assert!(out.status.success(), "git {args:?}: {out:?}");
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    fn commit(&self, at: &str, file: &str, text: &str) {
        std::fs::write(self.path(at).join(file), text).expect("write");
        self.git(at, &["add", "."]);
        self.git(at, &["commit", "-qm", "c"]);
    }

    /// `src/<name>`, up to date with its remote `<name>.git`.
    fn checkout(&self, name: &str) -> String {
        let (at, up) = (format!("src/{name}"), format!("{name}.git"));
        std::fs::create_dir(self.path(&at)).expect("checkout");
        self.git("", &["init", "-q", "--bare", &up]);
        self.git(&at, &["init", "-q"]);
        self.commit(&at, "f", "one\n");
        let up = self.path(&up);
        self.git(&at, &["remote", "add", "origin", up.to_str().expect("utf-8")]);
        self.git(&at, &["push", "-qu", "origin", "main"]);
        at
    }

    /// Someone else's commit on the remote of `src/<name>`.
    fn commit_upstream(&self, name: &str) {
        self.git("", &["clone", "-q", &format!("{name}.git"), "other"]);
        self.commit("other", "g", "two\n");
        self.git("other", &["push", "-q"]);
    }

    /// A command that leaves a mark, then goes on with `then`.
    fn marks(&self, then: &str) -> String {
        format!("touch '{}'; {then}", self.path("RAN").display())
    }

    fn ran(&self) -> bool {
        self.path("RAN").exists()
    }

    /// Makes every tracked file look changed, so that git reads it again.
    fn touch(&self, at: &str) {
        let f = std::fs::File::options()
            .append(true)
            .open(self.path(at).join("f"))
            .expect("f");
        f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000))
            .expect("mtime");
    }

    fn attributes(&self, git_dir: &str) {
        let info = self.path(git_dir).join("info");
        std::fs::create_dir_all(&info).expect("info");
        std::fs::write(info.join("attributes"), "* filter=x\n").expect("attributes");
    }

    async fn look(&self, fetch: bool) -> Vec<Repo> {
        let dir = self.path("src").to_string_lossy().into_owned();
        repos_with(dir, fetch, &self.env()).await
    }
}

#[tokio::test]
async fn looking_at_a_checkout_runs_none_of_its_own_commands() {
    for key in ["filter.x.clean", "filter.x.process", "core.fsmonitor"] {
        let s = Src::new();
        let at = s.checkout("a");
        s.attributes("src/a/.git");
        s.git(&at, &["config", key, &s.marks("cat")]);
        s.git(&at, &["config", "filter.x.required", "true"]);
        s.touch(&at);
        let r = s.look(false).await;
        assert!(!s.ran(), "{key} ran");
        assert_eq!((r.len(), r[0].changed), (1, 0), "{key}: {r:?}");
        std::fs::write(s.path(&at).join("f"), "edited\n").expect("write");
        assert_eq!(s.look(false).await[0].changed, 1, "{key}");
        assert!(!s.ran(), "{key} ran on an edited file");
    }
}

#[tokio::test]
async fn nor_those_in_a_file_its_config_names() {
    let s = Src::new();
    let at = s.checkout("a");
    s.attributes("src/a/.git");
    s.git(&at, &["config", "include.path", "../more.cfg"]);
    let more = s.path(&at).join("more.cfg");
    let more = more.to_str().expect("utf-8");
    s.git(&at, &["config", "-f", more, "filter.x.clean", &s.marks("cat")]);
    s.touch(&at);
    assert_eq!(s.look(false).await.len(), 1);
    assert!(!s.ran());

    let s = Src::new();
    let at = s.checkout("a");
    s.attributes("src/a/.git");
    s.git(&at, &["config", "extensions.worktreeConfig", "true"]);
    s.git(&at, &["config", "--worktree", "filter.x.clean", &s.marks("cat")]);
    s.touch(&at);
    assert_eq!(s.look(false).await.len(), 1);
    assert!(!s.ran());
}

/// A partial clone asks its remote for what is missing, on a mere status.
#[tokio::test]
async fn looking_at_a_checkout_fetches_nothing() {
    let s = Src::new();
    let at = s.checkout("a");
    for (k, v) in [
        ("core.repositoryFormatVersion", "1"),
        ("extensions.partialClone", "origin"),
        ("remote.origin.promisor", "true"),
        ("remote.origin.uploadpack", &s.marks("git-upload-pack")),
    ] {
        s.git(&at, &["config", k, v]);
    }
    let tree = s.git(&at, &["rev-parse", "HEAD^{tree}"]);
    let object = format!(".git/objects/{}/{}", &tree[..2], &tree[2..]);
    std::fs::remove_file(s.path(&at).join(object)).expect("the tree");
    s.look(false).await;
    assert!(!s.ran());
}

#[tokio::test]
async fn nor_does_it_run_those_of_a_submodule() {
    for key in ["filter.x.clean", "core.fsmonitor"] {
        for nested in [false, true] {
            let s = Src::new();
            s.checkout("deep");
            let mid = s.checkout("mid");
            let at = s.checkout("a");
            let (deep_up, mid_up) = (s.path("deep.git"), s.path("mid.git"));
            s.git(
                &mid,
                &[
                    "submodule",
                    "--quiet",
                    "add",
                    deep_up.to_str().expect("utf-8"),
                    "n",
                ],
            );
            s.git(&mid, &["commit", "-qm", "n"]);
            s.git(&mid, &["push", "-q"]);
            s.git(
                &at,
                &[
                    "submodule",
                    "--quiet",
                    "add",
                    mid_up.to_str().expect("utf-8"),
                    "m",
                ],
            );
            s.git(&at, &["submodule", "--quiet", "update", "--init", "--recursive"]);
            s.git(&at, &["commit", "-qm", "m"]);
            for d in ["deep", "mid"] {
                std::fs::remove_dir_all(s.path("src").join(d)).expect("remove");
            }
            assert_eq!(s.look(false).await[0].changed, 0);
            // An ordinary submodule is looked into.
            std::fs::write(s.path("src/a/m/f"), "edited\n").expect("write");
            assert_eq!(s.look(false).await[0].changed, 1);
            s.git("src/a/m", &["checkout", "-q", "f"]);

            let sub = if nested { "src/a/m/n" } else { "src/a/m" };
            s.git(sub, &["config", key, &s.marks("cat")]);
            s.attributes(&s.git(sub, &["rev-parse", "--absolute-git-dir"]));
            s.touch(sub);
            assert_eq!(s.look(false).await.len(), 1);
            assert!(!s.ran(), "{key}, nested: {nested}");
        }
    }
}

/// A submodule whose config names another work tree has its own submodules there.
#[tokio::test]
async fn nor_those_of_a_submodule_aimed_elsewhere() {
    let s = Src::new();
    let evil = s.checkout("evil");
    let mid = s.checkout("mid");
    let at = s.checkout("a");
    let (evil_up, mid_up) = (s.path("evil.git"), s.path("mid.git"));
    for (to, url, name) in [(&mid, evil_up, "n"), (&at, mid_up, "m")] {
        s.git(
            to,
            &["submodule", "--quiet", "add", url.to_str().expect("utf-8"), name],
        );
        s.git(to, &["commit", "-qm", name]);
        s.git(to, &["push", "-q"]);
    }
    std::fs::create_dir(s.path("else")).expect("else");
    std::fs::rename(s.path(&evil), s.path("else/n")).expect("rename");
    std::fs::remove_dir_all(s.path(&mid)).expect("remove");
    s.git("else/n", &["config", "core.fsmonitor", &s.marks("cat")]);
    let other = s.path("else");
    s.git(
        "src/a/m",
        &["config", "core.worktree", other.to_str().expect("utf-8")],
    );
    assert_eq!(s.look(false).await.len(), 1);
    assert!(!s.ran());
}

#[tokio::test]
async fn nor_those_of_a_submodule_when_the_checkout_is_aimed_elsewhere() {
    let s = Src::new();
    let evil = s.checkout("evil");
    let at = s.checkout("a");
    let up = s.path("evil.git");
    s.git(
        &at,
        &["submodule", "--quiet", "add", up.to_str().expect("utf-8"), "m"],
    );
    s.git(&at, &["commit", "-qm", "m"]);
    std::fs::create_dir(s.path("else")).expect("else");
    std::fs::rename(s.path(&evil), s.path("else/m")).expect("rename");
    s.git("else/m", &["config", "core.fsmonitor", &s.marks("cat")]);
    let other = s.path("else");
    s.git(&at, &["config", "core.worktree", other.to_str().expect("utf-8")]);
    let r = s.look(false).await;
    assert!(!s.ran());
    assert_eq!(
        (r.len(), r[0].changed),
        (1, 0),
        "its own files are looked at: {r:?}"
    );
}

#[tokio::test]
async fn fetching_runs_none_of_a_checkouts_own_commands() {
    let upload = ("remote.origin.uploadpack", "git-upload-pack");
    let refs = ("core.alternateRefsCommand", "true");
    let gc = ("gc.recentObjectsHook", "true");
    let ext = ("remote.origin.url", "");
    for (key, then) in [upload, refs, gc, ext] {
        let s = Src::new();
        let at = s.checkout("a");
        s.commit_upstream("a");
        let mut command = s.marks(then);
        if key == ext.0 {
            let script = s.path("ext.sh");
            std::fs::write(&script, &command).expect("script");
            command = format!("ext::sh {}", script.display());
            s.git(&at, &["config", "protocol.ext.allow", "always"]);
        }
        if key == refs.0 {
            let objects = s.path("a.git/objects");
            let to = s.path(&at).join(".git/objects/info/alternates");
            std::fs::write(to, format!("{}\n", objects.display())).expect("alternates");
        }
        if key == gc.0 {
            // Enough for the fetch's own housekeeping to start, in the foreground, and old enough for it
            // to ask which ones to keep.
            s.git(&at, &["config", "gc.auto", "1"]);
            s.git(&at, &["config", "gc.autoDetach", "false"]);
            for i in 0..600 {
                std::fs::write(s.path(&at).join("g"), format!("{i}")).expect("write");
                let id = s.git(&at, &["hash-object", "-w", "g"]);
                let object = s.path(&at).join(".git/objects").join(&id[..2]).join(&id[2..]);
                std::process::Command::new("touch")
                    .args(["-d", "2020-01-01"])
                    .arg(object)
                    .status()
                    .expect("touch");
            }
            std::fs::remove_file(s.path(&at).join("g")).expect("remove");
        }
        s.git(&at, &["config", key, &command]);
        assert_eq!(s.look(true).await.len(), 1, "{key}: still listed");
        assert!(!s.ran(), "{key} ran");
    }
}

#[tokio::test]
async fn fetching_runs_none_of_a_checkouts_hooks() {
    use std::os::unix::fs::PermissionsExt;
    let s = Src::new();
    let at = s.checkout("a");
    s.commit_upstream("a");
    let hooks = s.path(&at).join(".git/hooks");
    std::fs::create_dir_all(&hooks).expect("hooks");
    let hook = hooks.join("reference-transaction");
    std::fs::write(&hook, format!("#!/bin/sh\n{}\n", s.marks("true"))).expect("hook");
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let r = s.look(true).await;
    assert!(!s.ran());
    assert_eq!(r[0].behind, 1, "an ordinary hook doesn't stop the fetch");
}

#[tokio::test]
async fn an_ordinary_checkout_is_fetched() {
    let s = Src::new();
    let at = s.checkout("a");
    s.commit_upstream("a");
    for (k, v) in [
        ("user.email", "me@example.org"),
        ("http.postBuffer", "524288000"),
        ("pull.rebase", "true"),
        ("core.sshCommand", "ssh -i key"),
        ("branch.main.vscode-merge-base", "origin/main"),
        ("lfs.repositoryformatversion", "0"),
    ] {
        s.git(&at, &["config", k, v]);
    }
    assert_eq!(s.look(false).await[0].behind, 0);
    assert_eq!(s.look(true).await[0].behind, 1);
}

/// git-lfs, for one, reads the checkout's config itself and runs what it finds there
/// (`lfs.extension.<name>.clean`). This filter of the user does the same.
#[tokio::test]
async fn a_filter_of_the_user_is_not_run_either() {
    let s = Src::new();
    let global = s.path("gitconfig");
    let global = global.to_str().expect("utf-8");
    let sub = s.checkout("sub");
    let at = s.checkout("a");
    let up = s.path("sub.git");
    s.git(
        &at,
        &["submodule", "--quiet", "add", up.to_str().expect("utf-8"), "m"],
    );
    s.git(&at, &["commit", "-qm", "m"]);
    std::fs::remove_dir_all(s.path(&sub)).expect("remove");
    for key in ["clean", "process"] {
        let obeys = "sh -c \"$(git config tool.run)\"; cat";
        s.git("", &["config", "-f", global, &format!("filter.x.{key}"), obeys]);
    }
    for at in [at.as_str(), "src/a/m"] {
        s.git(at, &["config", "tool.run", &s.marks("true")]);
        s.attributes(&s.git(at, &["rev-parse", "--absolute-git-dir"]));
        s.touch(at);
        assert_eq!(s.look(false).await[0].changed, 0, "{at}");
        assert!(!s.ran(), "ran in {at}");
    }
    // Changes in the submodule still count, once.
    std::fs::write(s.path("src/a/m/f"), "edited\n").expect("write");
    assert_eq!(s.look(false).await[0].changed, 1);
    s.git(
        "src/a/m",
        &[
            "-c",
            "filter.x.process=",
            "-c",
            "filter.x.clean=",
            "commit",
            "-qam",
            "c",
        ],
    );
    std::fs::write(s.path("src/a/m/f"), "edited again\n").expect("write");
    assert_eq!(s.look(false).await[0].changed, 1);
    std::fs::write(s.path("src/a/f"), "edited\n").expect("write");
    assert_eq!(s.look(false).await[0].changed, 2);
    assert!(!s.ran());
}

#[tokio::test]
async fn a_broken_checkout_is_not_taken_for_the_folder_above() {
    let s = Src::new();
    s.git("", &["init", "-q"]);
    std::fs::create_dir_all(s.path("src/a/.git")).expect("dir");
    assert_eq!(s.look(false).await, []);
}

#[test]
fn a_fetch_needs_settings_that_are_known() {
    let fetches =
        |list: &str| git::harmless_for_fetch(&git::parse_settings(list.replace('|', "\0").as_bytes()));
    assert!(fetches(""));
    assert!(fetches(
        "local|core.bare\nfalse|local|remote.origin.url\nx|local|branch.a.b.merge\nrefs/heads/a.b|"
    ));
    for key in [
        "core.askpass",
        "core.gitproxy",
        "core.alternaterefscommand",
        "credential.helper",
        "credential.https://a.b.helper",
        "gc.recentobjectshook",
        "hook.x.command",
        "protocol.allow",
        "protocol.ext.allow",
        "remote.origin.uploadpack",
        "remote.a.url.vcs",
        "not.known.yet",
    ] {
        for scope in ["local", "worktree", "unknown"] {
            assert!(!fetches(&format!("{scope}|{key}\nx|")), "{scope} {key}");
        }
        assert!(fetches(&format!("global|{key}\nx|")), "the user's own {key}");
        assert!(
            fetches(&format!("global|{key}\nx|local|{key}\nx|")),
            "the same {key}"
        );
        assert!(
            !fetches(&format!("global|{key}\nx|local|{key}\ny|")),
            "another {key}"
        );
    }
}

#[test]
fn checkouts_are_found_one_folder_down_too() {
    let d = tempfile::tempdir().expect("tempdir");
    for p in [
        "a/.git",
        "group/b/.git",
        "group/plain",
        "x/y/too-deep/.git",
        ".hidden/.git",
    ] {
        std::fs::create_dir_all(d.path().join(p)).expect("dir");
    }
    let mut found = checkouts(d.path());
    found.sort();
    assert_eq!(found, [d.path().join("a"), d.path().join("group/b")]);
    let name = |path: &str, dir: &str| {
        parse_status("# branch.head main\n", path, dir)
            .expect("a repo")
            .name
    };
    assert_eq!(name("/h/src/group/b", "/h/src"), "group/b");
    assert_eq!(name("/h/src/a", "/h/src/"), "a");
}
