//! wasm32 probe: `load` the .docx, then per-operation exports the Chromium bench times one call at a time (M4), and that
//! keep each candidate's code linked for the size measurement (M7).
use std::cell::RefCell;

use wasm_bindgen::prelude::*;
use wordcraft_doc::{Document, Pos, StoryRef};

thread_local! {
    static DOC: RefCell<Option<Document>> = const { RefCell::new(None) };
    static RNG: RefCell<u64> = const { RefCell::new(0x1234_5678) };
}

fn next() -> u64 {
    RNG.with(|r| {
        let mut x = *r.borrow();
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        *r.borrow_mut() = x;
        x
    })
}

/// A random body paragraph position with text.
fn pos(d: &Document) -> Pos {
    let ps = d.para_paths(StoryRef::Body);
    loop {
        let p = ps[(next() % ps.len() as u64) as usize].clone();
        let para = d.para(StoryRef::Body, &p).unwrap();
        if para.len() > 10 {
            let off = para.clamp((next() % para.len() as u64) as usize);
            return Pos::new(StoryRef::Body, p, off);
        }
    }
}

/// Load a .docx; returns the number of body blocks (the base probe's whole job: the Docs wasm already does this).
#[wasm_bindgen]
pub fn load(bytes: &[u8]) -> usize {
    let mut d = wordcraft_docx::read(bytes).expect("docx");
    d.normalize_runs();
    d.ensure_nonempty();
    let n = d.body.len();
    DOC.with(|x| *x.borrow_mut() = Some(d));
    n
}

/// What the Docs wasm already links of serde for the model (the engine opens a JSON model, `io.rs:222`, and its
/// commands take `CharProps` / `ParaProps` as JSON values, `cmd/format.rs:653`, `cmd/para.rs:356`), so the candidates'
/// deltas count only what they add.
#[wasm_bindgen]
pub fn model_json_roundtrip() -> usize {
    DOC.with(|x| {
        let g = x.borrow();
        let d = g.as_ref().unwrap();
        let v = serde_json::to_vec(d).unwrap_or_default();
        let back: Option<Document> = serde_json::from_slice(&v).ok();
        let cp: Option<wordcraft_doc::CharProps> = serde_json::to_value(wordcraft_doc::CharProps::default()).ok().and_then(|v| serde_json::from_value(v).ok());
        let pp: Option<wordcraft_doc::ParaProps> = serde_json::to_value(wordcraft_doc::ParaProps::default()).ok().and_then(|v| serde_json::from_value(v).ok());
        v.len() + back.map(|b| b.body.len()).unwrap_or(0) + cp.is_some() as usize + pp.is_some() as usize
    })
}

/// One keystroke as the engine would make it (insert one char at a random place), returning the before/after pair's
/// before in a slot; used by the capture benches below.
fn keystroke(d: &mut Document) -> Document {
    let before = d.clone();
    let p = pos(d);
    let props = d.para_at(&p).map(|x| x.props_at(p.off).clone()).unwrap_or_default();
    let _ = d.insert_text(&p, "o", &props);
    before
}

/// The keystroke itself (in every variant, so the size deltas hold only co-editing code).
#[wasm_bindgen]
pub fn base_keystroke() -> usize {
    DOC.with(|x| {
        let mut g = x.borrow_mut();
        let d = g.as_mut().unwrap();
        keystroke(d).body.len()
    })
}

#[cfg(feature = "b")]
mod b {
    use super::*;
    use p9_core::collab::{Client, Server, dec};

    thread_local! {
        static ST: RefCell<Option<(Client, Client, Server, Document, Document, Document)>> = const { RefCell::new(None) };
    }

    /// S0 on a keystroke: clone + insert (the engine's part, not timed separately here) and the capture.
    #[wasm_bindgen]
    pub fn b_capture_keystroke() -> usize {
        DOC.with(|x| {
            let mut g = x.borrow_mut();
            let d = g.as_mut().unwrap();
            let before = keystroke(d);
            p9_core::capture(&before, d).steps.len()
        })
    }

    /// Set up two clients (a typist and a receiver with `pending` own steps) on the loaded model.
    #[wasm_bindgen]
    pub fn b_setup() {
        let base = DOC.with(|x| x.borrow().clone().unwrap());
        ST.with(|s| *s.borrow_mut() = Some((Client::new(0, &base), Client::new(1, &base), Server::default(), base.clone(), base.clone(), base)));
    }

    /// The typist types one key and submits; returns the message the receiver will get (as bytes in a JS Uint8Array).
    #[wasm_bindgen]
    pub fn b_remote_message() -> Vec<u8> {
        ST.with(|s| {
            let mut g = s.borrow_mut();
            let (a, _, srv, da, _, _) = g.as_mut().unwrap();
            let before = keystroke(da);
            a.local(p9_core::capture(&before, da).steps);
            let sub = a.outgoing().unwrap();
            let mut remote = Vec::new();
            for (d, m) in srv.on_msg(0, &sub) {
                match d {
                    p9_core::collab::Dest::One(0) => a.on_msg(&m, da),
                    _ => remote = m,
                }
            }
            remote
        })
    }

    /// The receiver makes `n` local keystrokes that stay pending.
    #[wasm_bindgen]
    pub fn b_local_pending(n: usize) {
        ST.with(|s| {
            let mut g = s.borrow_mut();
            let (_, b, _, _, db, _) = g.as_mut().unwrap();
            for _ in 0..n {
                let before = keystroke(db);
                b.local(p9_core::capture(&before, db).steps);
            }
        })
    }

    /// The receiver gets a remote message: apply, rebase pending, rebuild its model (the timed operation).
    #[wasm_bindgen]
    pub fn b_receive(m: &[u8]) -> usize {
        ST.with(|s| {
            let mut g = s.borrow_mut();
            let (_, b, _, _, db, _) = g.as_mut().unwrap();
            b.on_msg(m, db);
            b.pending.len()
        })
    }

    /// The typist makes `n` keystrokes without sending them (an offline stretch).
    #[wasm_bindgen]
    pub fn b_typist_keystrokes(n: usize) {
        ST.with(|s| {
            let mut g = s.borrow_mut();
            let (a, _, _, da, _, _) = g.as_mut().unwrap();
            for _ in 0..n {
                let before = keystroke(da);
                a.local(p9_core::capture(&before, da).steps);
            }
        })
    }

    /// The typist submits everything it has; returns what the receiver gets.
    #[wasm_bindgen]
    pub fn b_submit() -> Vec<u8> {
        ST.with(|s| {
            let mut g = s.borrow_mut();
            let (a, _, srv, da, _, _) = g.as_mut().unwrap();
            let sub = a.outgoing().unwrap();
            let mut remote = Vec::new();
            for (d, m) in srv.on_msg(0, &sub) {
                match d {
                    p9_core::collab::Dest::One(0) => a.on_msg(&m, da),
                    _ => remote = m,
                }
            }
            remote
        })
    }

    /// Keep the wire decoder linked.
    #[wasm_bindgen]
    pub fn b_decode(m: &[u8]) -> bool {
        dec(m).is_some()
    }
}

#[cfg(feature = "a")]
mod a {
    use super::*;
    use yrs_glue::*;

    mod yrs_glue {
        pub use p9_crdt::{Client, Server};
    }

    thread_local! {
        static ST: RefCell<Option<(Client, Client, Document, Document)>> = const { RefCell::new(None) };
    }

    /// Build the room's Y document from the model and two replicas from its state (M6 in the browser).
    #[wasm_bindgen]
    pub fn a_setup() -> usize {
        let base = DOC.with(|x| x.borrow().clone().unwrap());
        let srv = Server::new(&base);
        let st = srv.rep.diff_for(&[0]);
        let n = st.len();
        let ca = Client::new(0, &st);
        let cb = Client::new(1, &st);
        ST.with(|s| *s.borrow_mut() = Some((ca, cb, base.clone(), base)));
        n
    }

    /// Only the Y document build (M6), returning the state size.
    #[wasm_bindgen]
    pub fn a_build() -> usize {
        let base = DOC.with(|x| x.borrow().clone().unwrap());
        Server::new(&base).rep.diff_for(&[0]).len()
    }

    /// The typist's keystroke into its Y document; returns the update to send.
    #[wasm_bindgen]
    pub fn a_local_keystroke() -> Vec<u8> {
        ST.with(|s| {
            let mut g = s.borrow_mut();
            let (ca, _, da, _) = g.as_mut().unwrap();
            let before = keystroke(da);
            let steps = p9_core::capture(&before, da).steps;
            ca.local(&before, &steps);
            ca.out.pop().unwrap_or_default()
        })
    }

    /// The receiver applies an update and rebuilds the touched block (the timed operation).
    #[wasm_bindgen]
    pub fn a_receive(m: &[u8]) -> usize {
        ST.with(|s| {
            let mut g = s.borrow_mut();
            let (_, cb, _, db) = g.as_mut().unwrap();
            cb.on_msg(m, db);
            db.body.len()
        })
    }

    /// Both replicas equal (a correctness check after the bench).
    #[wasm_bindgen]
    pub fn a_equal() -> bool {
        ST.with(|s| {
            let g = s.borrow();
            let (_, _, da, db) = g.as_ref().unwrap();
            da == db
        })
    }
}
