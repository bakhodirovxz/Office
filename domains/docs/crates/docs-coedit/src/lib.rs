//! Docs co-editing step layer (Phase 9 WP2/WP3, `docs/phase9/PLAN.md` sections 5.1-5.5, `docs/phase9/steps.md`).
//!
//! - [`step`]: what a command did, as explicit deterministic edits addressed by index paths, and the wire codec.
//! - [`capture`]: the steps that turn `before` into `after` (a generic model diff, D2; minimal Myers alignment, F24).
//! - [`apply`]: apply a step through the `Document`/`Paragraph` primitives (never a command, never the layout).
//! - [`rebase`]: mapping pending steps through remote ones with inverses and mirror maps (F23).
//! - [`client`]: the editor's room state (confirmed model, pending groups, acks, rebase, selective undo).
//! - [`sequencer`]: the server's ordering rule (reference implementation).
//! - `room` (feature `engine`): the `Session` seam (wordcraft/0170) and the calls the web bridge makes.
//! - `cli` (feature `engine`): `docs-cli coedit-apply`, the server's headless apply.
//!
//! Size rule (owner P9-O13 = a): this crate is never linked into the Docs wasm (`docs-web`); only `docs-cli` and the lazily
//! loaded co-edit module (WP6) link it.
pub mod apply;
pub mod capture;
pub mod client;
pub mod delta;
pub mod policy;
pub mod rebase;
pub mod sequencer;
pub mod step;

#[cfg(feature = "engine")]
pub mod cli;
#[cfg(feature = "engine")]
pub mod room;

pub use apply::{apply, apply_all, apply_group};
pub use capture::{Capture, capture, capture_checked};
pub use client::{Client, Entry, Event, Submit};
pub use step::{Step, decode, encode};

use wordcraft_doc::Document;

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct SnapOut<'a> {
    v: u32,
    doc: &'a Document,
    rev_ids: Vec<u32>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct SnapIn {
    v: u32,
    doc: Document,
    #[serde(default)]
    rev_ids: Vec<u32>,
}

/// A snapshot of the model for joiners and log compaction (`steps.md` section 4), lossless: `{"v":1,"doc":<the model's
/// JSON>,"revIds":[...]}` (the model saves its revisions as a list; their stable ids travel beside it).
pub fn snapshot(d: &Document) -> Vec<u8> {
    serde_json::to_vec(&SnapOut { v: step::VERSION, doc: d, rev_ids: d.revisions.ids().map(|(k, _)| k).collect() }).unwrap_or_default()
}

/// Read a [`snapshot`].
pub fn from_snapshot(bytes: &[u8]) -> Result<Document, String> {
    let s: SnapIn = serde_json::from_slice(bytes).map_err(|e| format!("snapshot: {e}"))?;
    if s.v != step::VERSION {
        return Err(format!("snapshot: version {}", s.v));
    }
    let mut doc = s.doc;
    if s.rev_ids.len() != doc.revisions.len() {
        return Err(format!("snapshot: {} revision ids for {} revisions", s.rev_ids.len(), doc.revisions.len()));
    }
    if s.rev_ids.iter().collect::<std::collections::BTreeSet<_>>().len() != s.rev_ids.len() {
        return Err("snapshot: a revision id twice".into()); // one record would silently replace the other
    }
    if !apply::doc_valid(&doc) {
        return Err("snapshot: malformed content".into());
    }
    let revs: Vec<wordcraft_doc::Revision> = doc.revisions.iter().cloned().collect();
    doc.revisions.clear();
    for (id, r) in s.rev_ids.into_iter().zip(revs) {
        doc.revisions.insert(id, r);
    }
    Ok(doc)
}

/// The room's base from the original file's bytes (`steps.md` section 4): the engine's reader with the default region, the
/// same on every replica and in the headless apply.
#[cfg(feature = "engine")]
pub fn base_from_bytes(name: &str, bytes: &[u8]) -> Result<Document, String> {
    wordcraft_engine::io::open_bytes(name, bytes)
}
