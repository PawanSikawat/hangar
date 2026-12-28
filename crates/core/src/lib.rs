//! Hangar's domain model.
//!
//! Hangar keeps two kinds of data, and this crate owns the shape of both:
//!
//! - **Definitions** ([`spec`]) are files the user writes and versions: automations,
//!   skills, guidelines, knowledge packs, connectors, outward actions and settings.
//!   [`registry::Registry`] loads a Hangar home directory into memory, validates it
//!   and resolves the links between definitions. Problems never abort a load; they
//!   are collected so the app can show them.
//! - **Runtime records** ([`model`]) are what running automations produce: runs,
//!   cases, action items, drafts awaiting approval and the audit log. They live in
//!   the store (`hangar-store`).
//!
//! The crate is pure: apart from reading the definition files it performs no I/O.

pub mod alerts;
pub mod analyse;
pub mod answers;
pub mod autopilot;
pub mod away;
pub mod batch;
pub mod bundle;
pub mod cap_tune;
pub mod change;
pub mod closure;
pub mod compat;
pub mod compose;
pub mod contract;
pub mod contract_tune;
pub mod deffix;
pub mod endings;
pub mod enums;
pub mod eval;
pub mod example;
pub mod exposed;
pub mod fixall;
pub mod friction;
pub mod hangar_tool;
pub mod history;
pub mod kconfluence;
pub mod kdrive;
pub mod kentity;
pub mod kgap;
pub mod kindex;
pub mod klinks;
pub mod knotion;
pub mod ksplit;
pub mod layout;
pub mod limits;
pub mod model;
pub mod names;
pub mod needs;
pub mod outside;
pub mod page;
pub mod page_diff;
pub mod paths;
pub mod profile;
pub mod question;
pub mod recap;
pub mod reference;
pub mod registry;
pub mod remote;
pub mod reply;
pub mod result;
pub mod rhythm;
pub mod routine;
pub mod scope;
pub mod secrets;
pub mod seen;
pub mod send_after;
pub mod setup;
pub mod share;
pub mod skip_edit;
pub mod slug;
pub mod spec;
pub mod tag_edit;
pub mod talk;
pub mod triage;
pub mod trial;
pub mod tune;
pub mod why;
pub mod windrives;
pub mod wsl;
pub mod yaml;
pub mod yaml_fix;

pub use enums::UnknownVariant;
pub use registry::{Problem, Registry};
