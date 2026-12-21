//! What an install needs, and nothing more: a **disk** to build on and a
//! **manifest** that says what the system is.
//!
//! Everything the person chooses about the installed system (their account,
//! hostname, answers to the manifest's survey) is written *into* the staged
//! manifest as ordinary fields, and the `manifest` engine applies it. The
//! installer never configures the installed system itself. See the build
//! philosophy in README.md: fix the engine, not the OS.

use serde::Deserialize;

/// One install, as every front-end hands it to [`crate::installer::execute`].
#[derive(Debug, Clone, Deserialize)]
pub struct InstallPlan {
    /// The whole disk to erase, e.g. `/dev/sda`.
    pub disk: String,
    /// The manifest to apply: a local path, an http(s) URL, or the name of one
    /// bundled on the ISO (`/usr/share/manifest-os/examples/<name>.json`).
    pub manifest: String,
    /// The person's account, merged into the manifest's `users` as its first
    /// (primary) user.
    #[serde(default)]
    pub account: Option<Account>,
    /// Overrides the manifest's `system.hostname`.
    #[serde(default)]
    pub hostname: Option<String>,
    /// Answers to the manifest's survey questions, by question id.
    #[serde(default)]
    pub answers: Vec<(String, String)>,
}

/// The primary account. Lands in the manifest as
/// `{ "name", "password", "groups": ["wheel"], "sudo": true }`.
#[derive(Debug, Clone, Deserialize)]
pub struct Account {
    pub username: String,
    pub password: String,
}
