//! p9-harness: the Phase 9 spike's measurements. Subcommands:
//!   roundtrip [docx...]               A: model -> Y -> model is exact on the fixtures
//!   s0 [--per-cmd N]                  S0 property test and per-command coverage table
//!   fuzz a|b N [seed]                 fast-forward sessions (M1, drops, bytes)
//!   one a|b i                         one fast-forward session, verbose
//!   suite a|b                         the conflict suite C1-C14 (M2)
//!   bench <108.docx>                  M3-M6 on the large file (native)
//!   rt a|b <ws url> <client> <minutes> [seed]   a real-time client against the socket server
mod cands;
mod editor;
mod fixtures;
mod metrics;
mod rng;
mod rt;
mod s0;
mod sim;
mod suite;

use std::time::Instant;

use rayon::prelude::*;

use crate::sim::{Cfg, Res};

#[global_allocator]
static ALLOC: metrics::Counting = metrics::Counting;

fn arg(a: &[String], i: usize) -> Option<&str> {
    a.get(i).map(|s| s.as_str())
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    match arg(&a, 1) {
        Some("roundtrip") => roundtrip(&a[2..]),
        Some("s0") => s0::run(a.iter().position(|x| x == "--per-cmd").and_then(|i| a.get(i + 1)).and_then(|x| x.parse().ok()).unwrap_or(20)),
        Some("fuzz") => fuzz(arg(&a, 2).unwrap_or("b"), arg(&a, 3).and_then(|x| x.parse().ok()).unwrap_or(100), arg(&a, 4).and_then(|x| x.parse().ok()).unwrap_or(1)),
        Some("one") => one(arg(&a, 2).unwrap_or("b"), arg(&a, 3).and_then(|x| x.parse().ok()).unwrap_or(1)),
        Some("suite") => suite::run(arg(&a, 2).unwrap_or("b")),
        Some("bench") => metrics::bench(arg(&a, 2).expect("108-page docx"), arg(&a, 3).unwrap_or("all")),
        Some("rt") => rt::main(&a[2..]),
        Some("case") => case(arg(&a, 2).expect("case file")),
        Some("rtcheck") => rt::check(&a[2..]),
        Some("watch") => {
            // replay a case's pending steps on its base and print a paragraph whenever it changes
            let v: serde_json::Value = serde_json::from_slice(&std::fs::read(arg(&a, 2).unwrap()).unwrap()).unwrap();
            let mut d: wordcraft_doc::Document = serde_json::from_value(v["base"].clone()).unwrap();
            let path: Vec<u32> = arg(&a, 3).unwrap().split(',').map(|x| x.parse().unwrap()).collect();
            let groups: Vec<p9_core::collab::Group> = serde_json::from_value(v["pending"].clone()).unwrap();
            let mut last = String::new();
            let mut k = 0;
            for g in groups {
                for st in &g.steps {
                    let _ = p9_core::apply(&mut d, st);
                    let now = format!("{:?}", d.para(wordcraft_doc::StoryRef::Body, &wordcraft_doc::Path(path.clone())).map(|p| p.text.clone()));
                    if now != last {
                        println!("#{k} {} -> {now}", serde_json::to_string(st).unwrap().chars().take(150).collect::<String>());
                        last = now;
                    }
                    k += 1;
                }
                d.ensure_nonempty();
            }
        }
        Some("dumpbase") => {
            let d = match arg(&a, 2).unwrap_or("text") {
                "table" => fixtures::table_doc(),
                "comments" => fixtures::comments_doc(),
                "text" => fixtures::text_doc(),
                f => fixtures::load(f),
            };
            std::fs::write(arg(&a, 3).expect("out.json"), serde_json::to_vec(&d).unwrap()).unwrap();
        }
        _ => eprintln!("usage: see the module doc"),
    }
}

fn roundtrip(files: &[String]) {
    let mut docs = fixtures::small();
    for f in files {
        docs.push(("file", fixtures::load(f)));
    }
    for (name, d) in docs {
        let t = Instant::now();
        let r = p9_crdt::Replica::from_doc(1, &d);
        let build = t.elapsed();
        let back = r.to_doc();
        println!("{name}: equal={} build={:?} blocks={} diff={}", back == d, build, d.body.len(), if back == d { String::new() } else { sim::first_diff(&d, &back) });
    }
}

pub fn cfg(i: u64, seed: u64) -> Cfg {
    let s = seed.wrapping_mul(1_000_003).wrapping_add(i);
    let mut r = rng::Rng::new(s ^ 0xABCD);
    let off = r.below(3);
    let start = r.range(20_000, 60_000); // ms
    Cfg { clients: 3, edits: 200, lat_ms: (10, 200), jitter: 0.3, offline: Some((off, start, 300_000)), seed: s, typist: None, others: None }
}

pub fn session(cand: &str, i: u64, seed: u64) -> (Res, &'static str) {
    let docs = fixtures::small();
    let (name, base) = &docs[(i % docs.len() as u64) as usize];
    let c = cfg(i, seed);
    let r = if cand == "a" {
        let (p, h) = cands::a_session(base, 3);
        sim::run(base, p, h, &c).0
    } else {
        let (p, h) = cands::b_session(base, 3);
        sim::run(base, p, h, &c).0
    };
    (r, name)
}

fn one(cand: &str, i: u64) {
    let (r, name) = session(cand, i, 1);
    println!("{cand} session {i} ({name}): converged={} xml={} detail={}", r.converged, r.xml_equal, r.detail);
    let mut r2 = r.clone();
    r2.msg_sizes_up.clear();
    println!("{r2:?}");
}

fn fuzz(cand: &str, n: u64, seed: u64) {
    let t = Instant::now();
    let results: Vec<(u64, Res, &str)> = (0..n)
        .into_par_iter()
        .map(|i| {
            let (mut r, name) = session(cand, i, seed);
            r.msg_sizes_up.clear();
            (i, r, name)
        })
        .collect();
    let bad: Vec<&(u64, Res, &str)> = results.iter().filter(|(_, r, _)| !r.converged || !r.xml_equal).collect();
    let sum = |f: fn(&Res) -> u64| results.iter().map(|(_, r, _)| f(r)).sum::<u64>();
    println!(
        "cand={cand} sessions={n} seed={seed} diverged={} edits={} local_changes={} steps={} dropped={} dropped_with_text={} apply_failures={} normalizations={} capture_misses={} coarse_blocks={} bytes_up={} bytes_down={} msgs_up={} wall={:.1}s",
        bad.len(),
        sum(|r| r.edits),
        sum(|r| r.local_changes),
        sum(|r| r.steps),
        sum(|r| r.dropped),
        sum(|r| r.dropped_text),
        sum(|r| r.apply_failures),
        sum(|r| r.normalizations),
        sum(|r| r.capture_misses),
        sum(|r| r.coarse),
        sum(|r| r.bytes_up),
        sum(|r| r.bytes_down),
        sum(|r| r.msgs_up),
        t.elapsed().as_secs_f64()
    );
    let mut kinds = std::collections::BTreeMap::new();
    for (_, r, _) in &results {
        for (k, v) in &r.kinds {
            *kinds.entry(*k).or_insert(0u64) += v;
        }
    }
    println!("edit kinds: {kinds:?}");
    for (i, r, name) in bad.iter().take(10) {
        println!("  DIVERGED session {i} ({name}): {}", r.detail.chars().take(600).collect::<String>());
    }
}

/// Replay a dumped rebase failure with the client's rebase: the first rebased step that does not apply, with the original's
/// context in the pending-only replay.
fn case(path: &str) {
    use p9_core::collab::{Group, apply_group};
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let base: wordcraft_doc::Document = serde_json::from_value(v["base"].clone()).unwrap();
    let remote: Vec<Group> = serde_json::from_value(v["remote"].clone()).unwrap();
    let pending: Vec<Group> = serde_json::from_value(v["pending"].clone()).unwrap();
    let mut c = base.clone();
    let mut rsteps = Vec::new();
    for g in &remote {
        rsteps.extend(apply_group(&mut c, &g.steps).0);
    }
    let steps: Vec<p9_core::Step> = pending.iter().flat_map(|g| g.steps.clone()).collect();
    let tags: Vec<u64> = pending.iter().flat_map(|g| g.steps.iter().map(move |_| g.g)).collect(); let mut dd = c.clone(); let (kept, dropped, fails) = p9_core::rebase::rebase_apply(&tags, &steps, &rsteps, &mut dd); println!("kept {} failures {fails}", kept.len()); let per: Vec<Vec<p9_core::Step>> = steps.iter().map(|_| Vec::new()).collect();
    println!("{} pending, {} remote, {} dropped", steps.len(), rsteps.len(), dropped.len());
    let mut b0 = base.clone();
    let mut d = c.clone();
    let para = |d: &wordcraft_doc::Document, st: &p9_core::Step| st.loc().and_then(|(s, p)| d.para(s, &wordcraft_doc::Path(p.clone())).map(|x| x.text.clone()));
    for (k, (p, out)) in steps.iter().zip(per.iter()).enumerate() {
        for m in out {
            if let Err(e) = p9_core::apply(&mut d, m) {
                println!("FAIL at pending #{k}: {e}
  original {}
  mapped {}
  original para {:?}
  rebased para {:?}", serde_json::to_string(p).unwrap(), serde_json::to_string(m).unwrap(), para(&b0, p), para(&d, m));
                let prev: Vec<_> = steps[k.saturating_sub(6)..k].iter().zip(per[k.saturating_sub(6)..k].iter()).collect();
                println!("  previous: {}", serde_json::to_string(&prev).unwrap().chars().take(3000).collect::<String>());
                println!("  remote: {}", serde_json::to_string(&rsteps).unwrap().chars().take(1500).collect::<String>());
                return;
            }
        }
        let _ = p9_core::apply(&mut b0, p);
    }
    println!("no failure");
}
