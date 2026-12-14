//! M3-M6 on the large file, native release (PLAN 4.2). `bench <docx> [all|m3|m4|m5|m6]`.
use std::alloc::{GlobalAlloc, Layout, System};
use std::io::Write;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::time::Instant;

use serde_json::json;
use wordcraft_doc::{Document, Pos, StoryRef};
use wordcraft_engine::{Selection, Session};

use crate::cands;
use crate::fixtures;
use crate::rng::Rng;
use crate::sim;

/// Live heap bytes (M5): every allocation counted.
pub struct Counting;
pub static LIVE: AtomicIsize = AtomicIsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        LIVE.fetch_add(l.size() as isize, Ordering::Relaxed);
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        LIVE.fetch_sub(l.size() as isize, Ordering::Relaxed);
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        LIVE.fetch_add(n as isize - l.size() as isize, Ordering::Relaxed);
        unsafe { System.realloc(p, l, n) }
    }
}

pub fn live() -> isize {
    LIVE.load(Ordering::Relaxed)
}

fn pct(v: &mut [f64], p: f64) -> f64 {
    if v.is_empty() {
        return f64::NAN;
    }
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[((v.len() - 1) as f64 * p).round() as usize]
}

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

fn report(name: &str, v: &mut [f64]) {
    let (p50, p95, max) = (pct(v, 0.5), pct(v, 0.95), pct(v, 1.0));
    println!("{name}: n={} p50={p50:.3} ms p95={p95:.3} ms max={max:.3} ms", v.len());
}

/// A random body paragraph position with some text.
fn pos(d: &Document, r: &mut Rng) -> Pos {
    let ps = d.para_paths(StoryRef::Body);
    loop {
        let p = ps[r.below(ps.len())].clone();
        let para = d.para(StoryRef::Body, &p).unwrap();
        if para.len() > 10 {
            let off = para.clamp(r.below(para.len()));
            return Pos::new(StoryRef::Body, p, off);
        }
    }
}

pub fn bench(path: &str, what: &str) {
    let all = what == "all";
    let t = Instant::now();
    let l0 = live();
    let base = fixtures::load(path);
    let model_bytes = live() - l0;
    println!(
        "file {path}: load {:.1} ms, body blocks {}, paragraphs {}, text bytes {}, model heap {} B",
        ms(t),
        base.body.len(),
        base.paragraph_count(),
        base.para_paths(StoryRef::Body).iter().filter_map(|p| base.para(StoryRef::Body, p)).map(|p| p.text.len()).sum::<usize>(),
        model_bytes
    );
    if all || what == "m4" {
        m4(&base);
    }
    if all || what == "m5" || what == "m6" {
        m5m6(&base, model_bytes);
    }
    if all || what == "m3" {
        m3(&base);
    }
}

fn m4(base: &Document) {
    println!("\n== M4 latency (native, release) ==");
    let mut r = Rng::new(4);
    let mut s = Session::new(base.clone());
    for _ in 0..20 {
        s.sel = Selection::caret(pos(&s.doc, &mut r));
        let _ = s.run("text.insert", &json!({"text": "a"}));
    }
    let (mut clone_t, mut cap_t, mut cap_checked_t, mut cmd_t) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for i in 0..1000 {
        if i % 10 == 0 {
            s.sel = Selection::caret(pos(&s.doc, &mut r));
        }
        let t = Instant::now();
        let before = s.doc.clone();
        clone_t.push(ms(t));
        let t = Instant::now();
        let _ = s.run("text.insert", &json!({"text": "o"}));
        cmd_t.push(ms(t));
        let t = Instant::now();
        let c = p9_core::capture(&before, &s.doc);
        cap_t.push(ms(t));
        assert_eq!(c.steps.len(), 1, "a keystroke is one step");
        if i < 100 {
            let t = Instant::now();
            let (_, ok) = p9_core::capture::capture_checked(&before, &s.doc);
            cap_checked_t.push(ms(t));
            assert!(ok);
        }
    }
    report("keystroke: model clone (Session::run already makes it; the seam reuses it)", &mut clone_t);
    report("keystroke: the engine command itself (text.insert, no layout)", &mut cmd_t);
    report("keystroke: capture (S0 diff)", &mut cap_t);
    report("keystroke: capture + full check (test mode only)", &mut cap_checked_t);
    for (name, id, sel_len) in [("bold 10 chars", "format.bold", 10usize), ("Enter (split)", "text.newParagraph", 0), ("delete 15 chars", "text.delete", 15), ("Heading 2", "para.heading2", 0)] {
        let mut v = Vec::new();
        for _ in 0..200 {
            let p = pos(&s.doc, &mut r);
            let para = s.doc.para_at(&p).unwrap();
            let b = para.clamp((p.off + sel_len).min(para.len()));
            s.sel = Selection { anchor: p.clone(), focus: Pos { off: b, ..p } };
            let before = s.doc.clone();
            let _ = s.run(id, &json!({}));
            let t = Instant::now();
            let _ = p9_core::capture(&before, &s.doc);
            v.push(ms(t));
        }
        report(&format!("capture, {name}"), &mut v);
    }

    // B: a remote keystroke arrives (applied to the confirmed model, pending rebased, the editor model rebuilt)
    for npend in [0usize, 5] {
        let mut v = Vec::new();
        let mut a = p9_core::collab::Client::new(0, base);
        let mut b = p9_core::collab::Client::new(1, base);
        let mut sb = Session::new(base.clone());
        let mut srv = p9_core::collab::Server::default();
        let mut sa = Session::new(base.clone());
        for i in 0..300 {
            for _ in 0..npend {
                sb.sel = Selection::caret(pos(&sb.doc, &mut r));
                let before = sb.doc.clone();
                let _ = sb.run("text.insert", &json!({"text": "b"}));
                b.local(p9_core::capture(&before, &sb.doc).steps);
            }
            sa.sel = Selection::caret(pos(&sa.doc, &mut r));
            let before = sa.doc.clone();
            let _ = sa.run("text.insert", &json!({"text": "a"}));
            a.local(p9_core::capture(&before, &sa.doc).steps);
            let sub = a.outgoing().unwrap();
            for (d, m) in srv.on_msg(0, &sub) {
                match d {
                    p9_core::collab::Dest::One(0) => a.on_msg(&m, &mut sa.doc),
                    _ => {
                        let t = Instant::now();
                        b.on_msg(&m, &mut sb.doc);
                        if i >= 10 {
                            v.push(ms(t));
                        }
                    }
                }
            }
            // b catches up: its pending reach the server, the acks come back, a receives them
            for _ in 0..4 {
                let Some(m) = b.outgoing() else { break };
                for (d, x) in srv.on_msg(1, &m) {
                    match d {
                        p9_core::collab::Dest::One(1) => b.on_msg(&x, &mut sb.doc),
                        p9_core::collab::Dest::One(_) => {}
                        _ => a.on_msg(&x, &mut sa.doc),
                    }
                }
            }
        }
        report(&format!("B remote keystroke applied (with {npend} pending local steps)"), &mut v);
    }
    // A: a remote keystroke update applied and the touched block rebuilt
    {
        let s0 = p9_crdt::Server::new(base);
        let u = cands::a_base_update(&s0);
        let mut ca = p9_crdt::Client::new(0, &u);
        let mut cb = p9_crdt::Client::new(1, &u);
        let mut sa = Session::new(base.clone());
        let mut sbd = base.clone();
        let (mut v, mut vl) = (Vec::new(), Vec::new());
        for i in 0..300 {
            sa.sel = Selection::caret(pos(&sa.doc, &mut r));
            let before = sa.doc.clone();
            let _ = sa.run("text.insert", &json!({"text": "a"}));
            let steps = p9_core::capture(&before, &sa.doc).steps;
            let t = Instant::now();
            ca.local(&before, &steps);
            if i >= 10 {
                vl.push(ms(t));
            }
            for m in std::mem::take(&mut ca.out) {
                let t = Instant::now();
                cb.on_msg(&m, &mut sbd);
                if i >= 10 {
                    v.push(ms(t));
                }
            }
        }
        report("A local keystroke into the Y document (encode update)", &mut vl);
        report("A remote keystroke applied (Y update + touched block rebuilt)", &mut v);
        assert!(sbd == sa.doc, "A replicas equal after 300 keystrokes");
    }
    // 300 pending local steps through 300 remote steps (B); A merges the same divergence
    {
        let mut ea = crate::editor::Editor::new(11, 1);
        let mut eb = crate::editor::Editor::new(12, 2);
        let (mut sa, mut sb) = (Session::new(base.clone()), Session::new(base.clone()));
        let mut a = p9_core::collab::Client::new(0, base);
        let mut b = p9_core::collab::Client::new(1, base);
        let s0 = p9_crdt::Server::new(base);
        let u = cands::a_base_update(&s0);
        let mut ya = p9_crdt::Client::new(0, &u);
        let mut yb = p9_crdt::Client::new(1, &u);
        let (mut na, mut nb) = (0, 0);
        while na < 300 || nb < 300 {
            for (e, s, c, y, n) in [(&mut ea, &mut sa, &mut a, &mut ya, &mut na), (&mut eb, &mut sb, &mut b, &mut yb, &mut nb)] {
                if *n >= 300 {
                    continue;
                }
                let before = s.doc.clone();
                e.act(s);
                let steps = p9_core::capture(&before, &s.doc).steps;
                *n += steps.len();
                y.local(&before, &steps);
                c.local(steps);
            }
        }
        let mut srv = p9_core::collab::Server::default();
        let sub = a.outgoing().unwrap();
        let mut bdoc = sb.doc.clone();
        for (d, m) in srv.on_msg(0, &sub) {
            if !matches!(d, p9_core::collab::Dest::One(0)) {
                let t = Instant::now();
                b.on_msg(&m, &mut bdoc);
                println!("B rebase: {nb} pending local steps through {na} remote steps: {:.1} ms (dropped {}, failures {})", ms(t), b.dropped.len(), b.stats.apply_failures);
            }
        }
        let sv = yb.rep.state_vector();
        let diff = ya.rep.diff_for(&sv);
        let mut ydoc = sb.doc.clone();
        let t = Instant::now();
        let _ = yb.rep.apply_remote(&mut ydoc, &diff);
        println!("A merge: the other replica's {na} steps ({} B) applied: {:.1} ms", diff.len(), ms(t));
    }
}

fn m5m6(base: &Document, model_bytes: isize) {
    println!("\n== M5 memory, M6 open/join (native) ==");
    let l0 = live();
    let t = Instant::now();
    let rep = p9_crdt::Replica::from_doc(1, base);
    let build = ms(t);
    let y_bytes = live() - l0;
    let state = {
        use yrs::{ReadTxn, Transact};
        rep.ydoc.transact().encode_state_as_update_v1(&yrs::StateVector::default())
    };
    let t = Instant::now();
    let j = p9_crdt::Client::new(2, &state);
    let join_apply = ms(t);
    let t = Instant::now();
    let jd = j.rep.to_doc();
    let join_model = ms(t);
    assert!(jd == *base, "A: model -> Y -> model exact on the large file");
    println!("A: Y document heap {} B = {:.0} % of the model's {} B; built from the model in {:.1} ms (M6)", y_bytes, 100.0 * y_bytes as f64 / model_bytes as f64, model_bytes, build);
    println!("A: join: full state {} B; applied on a fresh replica {:.1} ms; model from it {:.1} ms", state.len(), join_apply, join_model);
    drop(j);
    drop(rep);
    let l0 = live();
    let t = Instant::now();
    let c = p9_core::collab::Client::new(1, base);
    let init = ms(t);
    let b_bytes = live() - l0;
    println!("B: client state (the confirmed model, sharing every block with the editor's) {} B = {:.1} % of the model; init {:.3} ms (M6)", b_bytes, 100.0 * b_bytes as f64 / model_bytes as f64, init);
    drop(c);
    let docx = wordcraft_docx::write(base).map(|v| v.len()).unwrap_or(0);
    println!("B: join: the room snapshot (a .docx) {docx} B + the log tail since it");
}

fn m3(base: &Document) {
    println!("\n== M3 bandwidth (simulated 3 x 200 edits on the large file, the network model without the disconnect) ==");
    for cand in ["b", "a"] {
        let mut sizes: Vec<f64> = Vec::new();
        let (mut up, mut down, mut clients, mut vms) = (0u64, 0u64, 0u64, 0u64);
        for seed in 0..3u64 {
            let mut c = crate::cfg(seed, 99);
            c.offline = None;
            let (r, _) = if cand == "a" {
                let (p, h) = cands::a_session(base, 3);
                sim::run(base, p, h, &c)
            } else {
                let (p, h) = cands::b_session(base, 3);
                sim::run(base, p, h, &c)
            };
            assert!(r.converged, "{cand} large-file session {seed}: {}", r.detail);
            up += r.bytes_up;
            down += r.bytes_down;
            clients += 3;
            vms += r.virtual_ms;
            sizes.extend(r.msg_sizes_up.iter().map(|x| *x as f64));
        }
        let mut c = crate::cfg(0, 99);
        c.offline = None;
        let msgs = capture_messages(base, cand, &c);
        let (mut sent, mut postcard_total, mut deflate_total, mut stream_total) = (0usize, 0usize, 0usize, 0usize);
        let mut z = flate2::Compress::new(flate2::Compression::default(), false);
        for m in &msgs {
            sent += m.len();
            postcard_total += if cand == "b" { p9_core::collab::dec(m).and_then(|x| postcard::to_allocvec(&x).ok()).map(|v| v.len()).unwrap_or(0) } else { m.len() };
            let mut e = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
            e.write_all(m).unwrap();
            deflate_total += e.finish().unwrap().len();
            let mut out = Vec::with_capacity(m.len() + 64);
            z.compress_vec(m, &mut out, flate2::FlushCompress::Sync).unwrap();
            stream_total += out.len();
        }
        let n = msgs.len().max(1) as f64;
        println!(
            "{cand}: client->server message bytes p50 {:.0} p95 {:.0} (n {}); per client per session: up {} B, down {} B; mean session {} s virtual",
            pct(&mut sizes, 0.5),
            pct(&mut sizes, 0.95),
            sizes.len(),
            up / clients,
            down / clients,
            vms / 3000
        );
        println!(
            "{cand}: one session's {} messages re-encoded: as sent {} B ({:.0}/msg); postcard {} B ({:.0}); deflate per message {} B ({:.0}); deflate with context takeover {} B ({:.0})",
            msgs.len(),
            sent,
            sent as f64 / n,
            postcard_total,
            postcard_total as f64 / n,
            deflate_total,
            deflate_total as f64 / n,
            stream_total,
            stream_total as f64 / n
        );
    }
}

/// One session's client -> server messages, raw.
fn capture_messages(base: &Document, cand: &str, c: &sim::Cfg) -> Vec<Vec<u8>> {
    struct Tap<P: sim::Peer>(P, std::rc::Rc<std::cell::RefCell<Vec<Vec<u8>>>>);
    impl<P: sim::Peer> sim::Peer for Tap<P> {
        fn local(&mut self, b: &Document, s: Vec<p9_core::Step>) {
            self.0.local(b, s)
        }
        fn on_msg(&mut self, m: &[u8], d: &mut Document) {
            self.0.on_msg(m, d)
        }
        fn outgoing(&mut self) -> Vec<Vec<u8>> {
            let v = self.0.outgoing();
            self.1.borrow_mut().extend(v.iter().cloned());
            v
        }
        fn connected(&mut self) {
            self.0.connected()
        }
        fn disconnected(&mut self) {
            self.0.disconnected()
        }
        fn idle(&self) -> bool {
            self.0.idle()
        }
        fn counters(&self) -> (u64, u64, u64, u64) {
            self.0.counters()
        }
    }
    let sink = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    if cand == "a" {
        let (p, h) = cands::a_session(base, 3);
        let p: Vec<Tap<cands::APeer>> = p.into_iter().map(|x| Tap(x, sink.clone())).collect();
        sim::run(base, p, h, c);
    } else {
        let (p, h) = cands::b_session(base, 3);
        let p: Vec<Tap<cands::BPeer>> = p.into_iter().map(|x| Tap(x, sink.clone())).collect();
        sim::run(base, p, h, c);
    }
    sink.borrow().clone()
}
