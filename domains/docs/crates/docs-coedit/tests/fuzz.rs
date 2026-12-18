//! M1 fuzz (PLAN 4.2, WP3 done-check): fast-forward sessions of 3 editors x 200 edits with one 5-minute disconnect, through
//! the real engine and the Session seam. Fails on any divergence, any silent text loss and any capture miss. Rebased steps
//! that did not apply are classified by kind (F26); one that carried text is told to its user (a dropped edit, O6), so it is
//! counted, not lost.
//!
//!   COEDIT_FUZZ_SESSIONS (default 120: the CI quick run), COEDIT_FUZZ_SEED (default 2026), COEDIT_FUZZ_THREADS (default 4),
//!   COEDIT_FUZZ_XML=1 also compares each session's saved document.xml (editor vs server replay).
mod common;

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

fn env(name: &str, default: u64) -> u64 {
    std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}

fn main() {
    // nextest lists every test binary first (`--list`): a `harness = false` binary that runs instead breaks the list (test-ours).
    // List nothing: the fuzz runs in the `coedit` job (`cargo test --test fuzz`), not twice.
    if std::env::args().any(|a| a == "--list") {
        return;
    }
    if let Ok(one) = std::env::var("COEDIT_FUZZ_ONE") {
        let i: u64 = one.parse().unwrap_or(0);
        let cfg = common::cfg(i, env("COEDIT_FUZZ_SEED", 2026));
        let (r, _) = common::simulate(&common::small()[cfg.base].1, &cfg, false);
        println!("session {i}: converged={} {} lost={:?}", r.converged, r.detail.chars().take(300).collect::<String>(), r.lost_silently);
        return;
    }
    let n = env("COEDIT_FUZZ_SESSIONS", 120);
    let seed = env("COEDIT_FUZZ_SEED", 2026);
    let threads = env("COEDIT_FUZZ_THREADS", 4).max(1);
    let xml = std::env::var("COEDIT_FUZZ_XML").is_ok_and(|v| v == "1");
    let bases = common::small();
    let next = Arc::new(AtomicU64::new(0));
    let all: Arc<Mutex<Vec<(u64, common::Res)>>> = Arc::new(Mutex::new(Vec::new()));
    let t = Instant::now();
    std::thread::scope(|sc| {
        for _ in 0..threads {
            let (next, all, bases) = (next.clone(), all.clone(), &bases);
            std::thread::Builder::new()
                .stack_size(64 << 20)
                .spawn_scoped(sc, move || {
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        if i >= n {
                            break;
                        }
                        let cfg = common::cfg(i, seed);
                        let (r, _) = common::simulate(&bases[cfg.base].1, &cfg, xml);
                        if !r.converged || !r.lost_silently.is_empty() || r.capture_misses > 0 {
                            eprintln!(
                                "session {i} ({}): {} lost={:?} failed_with_text={} misses={}",
                                bases[cfg.base].0, r.detail, r.lost_silently, r.failed_with_text, r.capture_misses
                            );
                        }
                        all.lock().map(|mut v| v.push((i, r))).ok();
                    }
                })
                .map(|_| ())
                .unwrap_or_default();
        }
    });
    let all = all.lock().map(|v| v.clone()).unwrap_or_default();
    let sum = |f: fn(&common::Res) -> u64| all.iter().map(|(_, r)| f(r)).sum::<u64>();
    let diverged = all.iter().filter(|(_, r)| !r.converged || !r.xml_equal).count();
    let lost: usize = all.iter().map(|(_, r)| r.lost_silently.len()).sum();
    let mut failed: BTreeMap<String, u64> = BTreeMap::new();
    let mut kinds: BTreeMap<&str, u64> = BTreeMap::new();
    for (_, r) in &all {
        for (k, v) in &r.failed {
            *failed.entry(k.clone()).or_default() += v;
        }
        for (k, v) in &r.kinds {
            *kinds.entry(k).or_default() += v;
        }
    }
    println!(
        "coedit fuzz: sessions={} seed={seed} diverged={diverged} lost_silently={lost} typed={} edits={} groups={} steps={} dropped={} dropped_with_text={} notices={} failed_rebased={} failed_with_text_told={} capture_misses={} coarse_blocks={} resyncs={} bytes_up={} msgs_up={} xml={xml} wall={:.1}s",
        all.len(),
        sum(|r| r.typed),
        sum(|r| r.edits),
        sum(|r| r.groups),
        sum(|r| r.steps),
        sum(|r| r.dropped),
        sum(|r| r.dropped_text),
        sum(|r| r.notices),
        failed.values().sum::<u64>(),
        sum(|r| r.failed_with_text),
        sum(|r| r.capture_misses),
        sum(|r| r.coarse),
        sum(|r| r.resyncs),
        sum(|r| r.bytes_up),
        sum(|r| r.msgs_up),
        t.elapsed().as_secs_f64()
    );
    println!("failed rebased steps by kind: {failed:?}");
    println!("edit kinds: {kinds:?}");
    let bad = diverged > 0 || lost > 0 || sum(|r| r.capture_misses) > 0 || all.len() as u64 != n;
    if bad {
        eprintln!("FAIL");
        std::process::exit(1);
    }
}
