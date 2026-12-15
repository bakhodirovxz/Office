//! Docs co-editing in the web editor (Phase 9 WP6/WP7, `docs/phase9/wp6-wp7.md`): the editor end of the docserver wrapper's
//! `wordcraft:coedit*` messages. The socket stays in the wrapper (PLAN F13); this crate turns its messages into the
//! `docs_coedit::room` calls (install, receive, outgoing, reject, refused/resume, reconnect, welcomed, take_events), sends the
//! groups and the presence back, and paints the other members' carets.
//!
//! Size rule (owner P9-O13 = a): only the co-edit build of the Docs web app links it (`docs-web --features coedit`, served at
//! `/docs-coedit/`); the default Docs build, the desktop app and the CLI do not.
pub mod app;
pub mod link;
pub mod proto;
#[cfg(target_arch = "wasm32")]
mod web;

#[cfg(target_arch = "wasm32")]
pub use web::frame;
