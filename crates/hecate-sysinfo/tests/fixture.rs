//! The whole sampler over a fixture tree shaped like David's machine (RX 7600, H0 run).

use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;

use hecate_sysinfo::{ProcOptions, Roots, Sampler, UnitKind, Want};

fn put(path: impl AsRef<Path>, text: &str) {
    let p = path.as_ref();
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
}

fn fdinfo(client: u64, gfx_ns: u64, vram: u64) -> String {
    format!(
        "pos:\t0\nflags:\t02100002\ndrm-driver:\tamdgpu\ndrm-client-id:\t{client}\ndrm-pdev:\t0000:03:00.0\n\
         drm-resident-vram:\t{vram} KiB\ndrm-resident-gtt:\t2 MiB\ndrm-memory-vram:\t{vram} KiB\n\
         drm-engine-gfx:\t{gfx_ns} ns\ndrm-engine-enc:\t0 ns\n"
    )
}

fn pid_stat(pid: u32, name: &str, ppid: u32, ticks: u64) -> String {
    format!(
        "{pid} ({name}) S {ppid} {pid} {pid} 0 -1 4194560 100 0 0 0 {ticks} 0 0 0 20 0 3 0 5000 1000000 2560 18446744073709551615 1 1 0 0 0 0 0 0 0 0 0 0 17 0 0 0 0 0 0\n"
    )
}

fn tree(dir: &Path, cpu_busy: u64, game_ticks: u64, game_gfx_ns: u64) {
    let p = dir.join("proc");
    put(
        p.join("stat"),
        &format!(
            "cpu  {cpu_busy} 0 0 {} 0 0 0 0 0 0\ncpu0 {cpu_busy} 0 0 100 0 0 0 0\n",
            1000 - cpu_busy
        ),
    );
    put(
        p.join("meminfo"),
        "MemTotal: 16000000 kB\nMemFree: 1000 kB\nMemAvailable: 8000000 kB\nSwapTotal: 0 kB\nSwapFree: 0 kB\n",
    );
    put(p.join("loadavg"), "0.50 0.25 0.10 1/100 77\n");
    put(
        p.join("net/dev"),
        "h\nh\n  eth0: 1000 1 0 0 0 0 0 0 500 1 0 0 0 0 0 0\n",
    );
    put(
        p.join("net/route"),
        "Iface\tDestination\tGateway\neth0\t00000000\t0100A8C0\n",
    );
    put(p.join("self/mounts"), "");
    // pid 10: the game, with a GPU fd; pid 11: its child
    put(p.join("10/stat"), &pid_stat(10, "game (v2)", 1, game_ticks));
    put(p.join("10/status"), "Name:\tgame\nUid:\t1000\t1000\t1000\t1000\n");
    put(p.join("10/cmdline"), "/games/run\0--fullscreen\0");
    put(
        p.join("10/cgroup"),
        "0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-steam\\x2dgame-10.scope\n",
    );
    put(
        p.join("10/io"),
        &format!(
            "rchar: 1\nwchar: 1\nread_bytes: {}\nwrite_bytes: 0\n",
            game_ticks * 1024
        ),
    );
    put(p.join("10/fdinfo/7"), &fdinfo(41, game_gfx_ns, 4000));
    put(p.join("10/fdinfo/8"), &fdinfo(41, game_gfx_ns, 4000)); // the same client, dup'd
    put(p.join("10/fdinfo/9"), "pos:\t0\nflags:\t0\nmnt_id:\t3\n");
    let fd = p.join("10/fd");
    fs::create_dir_all(&fd).unwrap();
    for (n, target) in [(7, "/dev/dri/card1"), (8, "/dev/dri/card1"), (9, "/home/me/file")] {
        let l = fd.join(n.to_string());
        let _ = fs::remove_file(&l);
        symlink(target, l).unwrap();
    }
    put(p.join("11/stat"), &pid_stat(11, "helper", 10, 5));
    put(p.join("11/status"), "Uid:\t1000\t1000\t1000\t1000\n");
    put(p.join("11/cgroup"), "0::/system.slice/helper.service\n");
    fs::create_dir_all(p.join("11/fd")).unwrap();
    // a kernel thread
    put(
        p.join("2/stat"),
        "2 (kthreadd) S 0 0 0 0 -1 2129984 0 0 0 0 0 0 0 0 20 0 1 0 1 0 0 18446744073709551615 0 0 0 0 0 0 0 0 0 0 0 0 17 0 0 0 0 0 0\n",
    );
    put(p.join("2/status"), "Uid:\t0\t0\t0\t0\n");
    put(p.join("2/cgroup"), "0::/\n");

    let sys = dir.join("sys");
    let card = sys.join("class/drm/card1/device");
    put(card.join("uevent"), "DRIVER=amdgpu\nPCI_SLOT_NAME=0000:03:00.0\n");
    put(card.join("vendor"), "0x1002\n");
    put(card.join("device"), "0x7480\n");
    put(card.join("gpu_busy_percent"), "37\n");
    put(card.join("mem_info_vram_total"), "8573157376\n");
    put(card.join("mem_info_vram_used"), "898199552\n");
    put(sys.join("class/hwmon/hwmon1/name"), "k10temp\n");
    put(sys.join("class/hwmon/hwmon1/temp1_input"), "61000\n");
    put(sys.join("class/hwmon/hwmon1/temp1_label"), "Tctl\n");
    put(dir.join("etc/passwd"), "me:x:1000:100::/home/me:/bin/nu\n");
}

#[test]
fn a_sample_of_a_fixture_machine() {
    let d = tempfile::tempdir().unwrap();
    tree(d.path(), 100, 100, 1_000_000_000);
    let mut s = Sampler::with_roots(Roots::under(d.path()));
    let want = Want {
        cores: true,
        net: true,
        sensors: true,
        processes: Some(ProcOptions { io: true, gpu: true }),
        ..Want::meters()
    };
    let first = s.sample(want);
    assert_eq!(first.interval, std::time::Duration::ZERO);
    // the first CPU load is the average since boot: 100 of 1000
    assert_eq!(first.cpu.as_ref().unwrap().load, 0.1);
    assert_eq!(first.cpu.as_ref().unwrap().load_avg, Some([0.5, 0.25, 0.1]));
    assert_eq!(first.memory.as_ref().unwrap().used, 8_000_000);
    assert_eq!(first.net.len(), 1);
    assert!(first.net[0].default);
    assert_eq!(first.gpus.len(), 1);
    assert_eq!(first.gpus[0].busy, Some(0.37));
    assert_eq!(first.sensors[0].name, "k10temp");

    let game = first.processes.iter().find(|p| p.pid == 10).unwrap();
    assert_eq!(game.name, "game (v2)");
    assert_eq!(game.cmdline, "/games/run --fullscreen");
    assert_eq!(game.uid, 1000);
    assert_eq!(s.user_name(game.uid), "me");
    let unit = game.unit.as_ref().unwrap();
    assert_eq!(
        (unit.name.as_str(), unit.kind, unit.user),
        ("app-steam-game-10.scope", UnitKind::Scope, Some(1000))
    );
    assert_eq!(game.cpu, 0., "the first sample has nothing to measure against");
    assert_eq!(game.rss, 2560 * 4);
    // two fds of one client count once
    let gpu = game.gpu.as_ref().unwrap();
    assert_eq!(gpu.vram, 4000);
    assert_eq!(gpu.gtt, 2048);
    assert_eq!(gpu.pci, "0000:03:00.0");
    assert!(first.processes.iter().find(|p| p.pid == 2).unwrap().kernel);
    assert!(
        first
            .processes
            .iter()
            .find(|p| p.pid == 11)
            .unwrap()
            .gpu
            .is_none()
    );

    // a second later: the game used 50 more jiffies and 400 ms of gfx; 100 more cpu jiffies in all
    std::thread::sleep(std::time::Duration::from_millis(200));
    tree(d.path(), 150, 150, 1_400_000_000);
    let second = s.sample(want);
    let dt = second.interval.as_secs_f64();
    assert!(dt >= 0.2);
    // the machine went from 100/1000 to 150/1000: 50 busy of 0 new total here, so the load is
    // taken from the total counters (idle shrank in the fixture); only check it is a share
    let load = second.cpu.as_ref().unwrap().load;
    assert!((0.0..=1.0).contains(&load));
    let game = second.processes.iter().find(|p| p.pid == 10).unwrap();
    let hz = 100.; // CLK_TCK is 100 on Linux
    let expected = 50. / hz / dt;
    assert!(
        (game.cpu as f64 / expected - 1.).abs() < 0.03,
        "cpu {} vs {}",
        game.cpu,
        expected
    );
    let g = game.gpu.as_ref().unwrap();
    let want_gfx = 0.4 / dt;
    assert!(
        (g.engines["gfx"] as f64 / want_gfx.min(1.) - 1.).abs() < 0.03,
        "{:?} vs {}",
        g.engines,
        want_gfx
    );
    assert_eq!(g.busy, g.engines["gfx"]);
    let io = game.io.unwrap();
    assert!(
        (io.read_bps / (50. * 1024. / dt) - 1.).abs() < 0.01,
        "{}",
        io.read_bps
    );
}

#[test]
fn a_process_that_vanishes_and_a_pid_that_is_reused() {
    let d = tempfile::tempdir().unwrap();
    tree(d.path(), 100, 100, 1_000_000_000);
    let mut s = Sampler::with_roots(Roots::under(d.path()));
    let want = Want {
        processes: Some(ProcOptions::default()),
        ..Want::none()
    };
    assert_eq!(s.sample(want).processes.len(), 3);
    fs::remove_dir_all(d.path().join("proc/11")).unwrap();
    assert_eq!(s.sample(want).processes.len(), 2);
    // pid 10 comes back as another process (another start time and command)
    put(
        d.path().join("proc/10/stat"),
        "10 (other) S 1 10 10 0 -1 4194560 0 0 0 0 7 0 0 0 20 0 1 0 9999 0 10 18446744073709551615 0 0 0 0 0 0 0 0 0 0 0 0 17 0 0 0 0 0 0\n",
    );
    put(d.path().join("proc/10/cmdline"), "/bin/other\0");
    let p = s
        .sample(want)
        .processes
        .into_iter()
        .find(|p| p.pid == 10)
        .unwrap();
    assert_eq!(
        (p.name.as_str(), p.cmdline.as_str(), p.start_time),
        ("other", "/bin/other", 9999)
    );
    assert_eq!(p.cpu, 0., "a reused pid is not measured against the old process");
}

#[test]
fn nothing_asked_nothing_read() {
    // an empty tree: a sampler that asks for nothing doesn't fail on it
    let d = tempfile::tempdir().unwrap();
    let mut s = Sampler::with_roots(Roots::under(d.path()));
    let snap = s.sample(Want::none());
    assert!(snap.cpu.is_none() && snap.memory.is_none() && snap.processes.is_empty());
    // and one that asks for everything gets empty parts, not a panic
    let snap = s.sample(Want::monitor());
    assert!(snap.processes.is_empty() && snap.gpus.is_empty());
}
