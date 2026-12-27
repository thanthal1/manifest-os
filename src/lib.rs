//! Manifest OS: a metadistribution built on the `manifest` engine, with
//! Bedrock Linux as its base.
//!
//! This crate owns only what a manifest can't: the disk, bringing up the base
//! system, and the boot order. [`installer::execute`] takes an
//! [`plan::InstallPlan`] (a disk and a manifest), partitions and formats the
//! disk, bootstraps Arch, writes the person's choices into the manifest, runs
//! `manifest install` inside the new root, and finally converts that root into
//! Bedrock Linux ([`bedrock`]). Everything about what the installed system *is*
//! comes from the manifest.

pub mod alongside;
pub mod bedrock;
pub mod events;
pub mod installer;
pub mod live;
pub mod log;
pub mod plan;
pub mod screens;
pub mod storage;
#[cfg(feature = "gui")]
pub mod form;
#[cfg(feature = "gui")]
pub mod ui;
