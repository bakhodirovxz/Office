//! Phase 9 spike (throwaway): the Docs step layer shared by both candidates (S0) and candidate B's rebase.
//!
//! - [`step::Step`]: what a command did, as explicit, deterministic edits addressed by index paths (PLAN 5.1).
//! - [`capture::capture`]: the steps that turn `before` into `after` (a generic model diff, PLAN 5.2, D2).
//! - [`apply::apply`]: apply one step through the `Document` / `Paragraph` primitives (never a command, never the layout).
//! - [`rebase`]: position mapping of pending steps through remote ones (candidate B, PLAN 5.3).
pub mod apply;
pub mod capture;
pub mod collab;
pub mod delta;
pub mod rebase;
pub mod step;

pub use apply::{apply, apply_all};
pub use capture::{Capture, capture};
pub use step::Step;

/// Spike debugging switches (native only; compiled out of the wasm size probes).
pub fn debug(name: &str) -> bool {
    cfg!(not(target_arch = "wasm32")) && std::env::var(name).is_ok()
}
