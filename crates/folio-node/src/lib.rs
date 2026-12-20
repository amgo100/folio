//! Folio as a Node.js native addon (SPEC §2.2, §12.4): the core that host
//! applications and Folio Studio load in a utility process of their own.
//!
//! The addon opens a project from sources and files held in memory, with no
//! folder on disk, compiles any build to its output's bytes and diagnostics
//! in memory, and presents a variant's deck: each step's display lists in
//! `folio-render`'s wire format, PNG thumbnails, the deck's outline, and a
//! session of its dynamic elements that takes the host's events (SPEC
//! §10.5, §11.4).
//!
//! [`host`] is that API in safe Rust, which the tests use without Node; the
//! `bindings` module exposes it to JavaScript through napi-rs. It is the
//! crate's one exception to `unsafe_code` (SPEC §14.2), confined to what
//! napi-rs's macros generate.

#![deny(unsafe_code)]

pub mod affordances;
pub mod check;
pub mod choose;
pub mod comments;
pub mod contributions;
pub mod definitions;
pub mod docx_outline;
pub mod drag;
pub mod edit;
pub mod float;
pub mod ghosts;
pub mod glyphs;
pub mod graphic;
pub mod host;
pub mod jobs;
pub mod labels;
pub mod language;
mod manifest;
pub mod math;
pub mod mirror;
pub mod notes;
pub mod pages;
pub mod paint;
pub mod portable;
pub mod present;
pub mod served;
pub mod source_pane;
pub mod spelling;
pub mod step_edit;
pub mod store;
pub mod style_edit;
pub mod tables;
pub mod typing;
pub mod version;

#[cfg(feature = "napi")]
#[allow(unsafe_code)]
mod bindings;
