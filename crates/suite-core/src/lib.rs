//! `suite-core`: the services the four apps and the desktop host share (PLAN phase 4, section 5). No GUI, no network, no unsafe code outside `winsec` (Windows folder trust).
//!
//! - [`settings`]: the per-user `settings.toml` (typed keys, atomic writes, a corrupt file is set aside, never fatal).
//! - [`lang`]: the five UI languages and how `lang = "auto"` resolves.
//! - [`recent`]: the recent files, read from the four apps' own lists (they stay the owners; nothing is written to them).
//! - [`history`]: the local version history (snapshots on save, a hash-chained index, restore, retention).
//! - [`fonts`]: where the shared Noto fallback fonts are.
//! - [`plugins`]: the plugin store (install, enable, grants, machine policy, integrity) and the descriptors of the page host.
//! - [`templates`]: the catalogue of the starter documents (`web/shell/templates.json`).
//!
//! Every name comes from `brand/brand.toml` at build time (`build.rs`); none is written here.
#![deny(unsafe_code)]

pub mod fonts;
pub mod history;
pub mod lang;
// the plugin store (install, verify, policy): native only, like ring for its signatures
#[cfg(not(target_arch = "wasm32"))]
pub mod plugins;
pub mod recent;
pub mod settings;
pub mod templates;
// the machine folder's trust check and the real ProgramData path
#[cfg(all(windows, not(target_arch = "wasm32")))]
#[allow(unsafe_code)]
mod winsec;

/// The product name from `brand/brand.toml`; the folder under the user's settings base is named after it.
pub const PRODUCT: &str = env!("SUITE_PRODUCT");

/// The base folder for per-user settings: `%APPDATA%` on Windows, `~/Library/Application Support` on macOS, else
/// `$XDG_CONFIG_HOME` or `~/.config`.
pub(crate) fn config_base() -> Option<std::path::PathBuf> {
    use std::{env::var_os, path::PathBuf};
    let dir = |k: &str| var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    if cfg!(windows) {
        dir("APPDATA")
    } else if cfg!(target_os = "macos") {
        dir("HOME").map(|h| h.join("Library/Application Support"))
    } else {
        dir("XDG_CONFIG_HOME").or_else(|| dir("HOME").map(|h| h.join(".config")))
    }
}
