//! Manifest OS — the metadistribution built on the `manifest` engine.
//!
//! This crate owns what a manifest deliberately doesn't: the disk, the base
//! system and the first boot. Each front-end (the Ratatui TUI, the GTK GUI and
//! headless `manifest-os provision`) collects a [`probe::InstallPlan`] and calls
//! [`installer::execute`], which partitions, bootstraps a base and then runs
//! `manifest install` inside the new root. Everything after that is the engine's.

pub mod installer;
pub mod probe;
pub mod tui;
