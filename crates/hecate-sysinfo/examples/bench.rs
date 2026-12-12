//! How much CPU one sample costs: `cargo run --release -p hecate-sysinfo --example bench -- [samples] [interval ms]`.
//!
//! Prints the process CPU time per sample and what that is as a share of one core at the given
//! interval, for the usage sample the bar reads, the meters sample the widgets read, and the
//! monitor's (everything, with 500 processes if you start them: `for i in $(seq 500); do sleep
//! 600 & done`).

use std::time::{Duration, Instant};

use hecate_sysinfo::{Sampler, Want};

fn cpu_now() -> Duration {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: ts is a valid out pointer.
    unsafe { libc::clock_gettime(libc::CLOCK_PROCESS_CPUTIME_ID, &mut ts) };
    Duration::new(ts.tv_sec as u64, ts.tv_nsec as u32)
}

fn main() {
    let mut args = std::env::args().skip(1);
    let n: u32 = args.next().and_then(|a| a.parse().ok()).unwrap_or(50);
    let interval: u64 = args.next().and_then(|a| a.parse().ok()).unwrap_or(1000);
    for (name, want) in [
        ("usage (bar)", Want::usage()),
        ("meters (widgets)", Want::meters()),
        ("system", Want::system()),
        ("monitor", Want::monitor()),
    ] {
        let mut s = Sampler::new();
        s.sample(want); // the first sample has no earlier one to measure against
        let (c0, t0) = (cpu_now(), Instant::now());
        let mut procs = 0;
        for _ in 0..n {
            procs = s.sample(want).processes.len();
        }
        let per = (cpu_now() - c0) / n;
        println!(
            "{name:18} {:>8.3} ms per sample = {:.3}% of one core at {interval} ms ({procs} processes, wall {:.1} ms/sample)",
            per.as_secs_f64() * 1000.,
            per.as_secs_f64() * 1000. / interval as f64 * 100.,
            t0.elapsed().as_secs_f64() * 1000. / n as f64,
        );
    }
}
