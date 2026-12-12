//! The sampler on the machine the tests run on.

use std::time::Duration;

use hecate_sysinfo::{Sampler, Want, shared};

#[test]
fn this_process_is_in_the_list() {
    let mut s = Sampler::new();
    let snap = s.sample(Want::monitor());
    let me = std::process::id();
    let p = snap.processes.iter().find(|p| p.pid == me).expect("own pid");
    assert!(!p.name.is_empty());
    assert!(p.rss > 0);
    assert_eq!(p.uid, unsafe { libc_geteuid() });
    assert!(snap.memory.as_ref().unwrap().total > 0);
    assert!(snap.cpu.as_ref().unwrap().load >= 0.);
    // pid 1 is there and is not a kernel thread
    assert!(snap.processes.iter().any(|p| p.pid == 1 && !p.kernel));
    let d = s.details(me);
    assert!(d.exe.is_some());
    assert!(d.files.iter().any(|(fd, _)| *fd == 0));
}

unsafe fn libc_geteuid() -> u32 {
    unsafe extern "C" {
        fn geteuid() -> u32;
    }
    unsafe { geteuid() }
}

#[test]
fn a_busy_loop_shows_as_cpu() {
    let mut s = Sampler::new();
    let want = Want {
        processes: Some(Default::default()),
        ..Want::none()
    };
    s.sample(want);
    let end = std::time::Instant::now() + Duration::from_millis(300);
    let mut x = 0u64;
    while std::time::Instant::now() < end {
        x = x.wrapping_add(1);
        std::hint::black_box(x);
    }
    let me = std::process::id();
    let p = s
        .sample(want)
        .processes
        .into_iter()
        .find(|p| p.pid == me)
        .unwrap();
    // other tests run in this process too; just see that the busy thread is counted
    assert!(p.cpu > 0.5, "cpu was {}", p.cpu);
}

#[test]
fn the_shared_sampler_hands_a_fresh_sample_out_again() {
    let a = shared().sample(Want::meters(), Duration::from_secs(5));
    let b = shared().sample(Want::usage(), Duration::from_secs(5));
    assert!(
        std::sync::Arc::ptr_eq(&a, &b),
        "a smaller ask is served by the bigger sample"
    );
    // a bigger ask needs a new one, and it is read with what was asked for before
    let c = shared().sample(Want::system(), Duration::from_secs(5));
    assert!(!std::sync::Arc::ptr_eq(&a, &c));
    assert!(c.want.covers(Want::meters()));
    assert!(c.cpu.is_some() && c.memory.is_some());
}
