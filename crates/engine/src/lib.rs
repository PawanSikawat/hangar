//! Hangar's engine: the service layer both the HTTP server and the CLI use.
//!
//! [`Engine`] owns the loaded definitions, the store, the executors and the
//! change bus. Each area of behaviour lives in its own module as an
//! `impl Engine` block:
//!
//! | Module | Does |
//! |---|---|
//! | [`runner`] | starts, executes, cancels and retries runs; ingests results |
//! | [`items`] | creates, edits and triages action items; derives run closure |
//! | [`drafts`] | approves and rejects drafts; carries out outward actions |
//! | [`triggers`] | the scheduler: schedules, event polling, knowledge refresh |
//! | [`health`] | health checks derived from definitions |
//! | [`overview`] | the counts the overview and sidebar show |

pub mod agents;
pub mod alerts;
// The confinement crate (#6), under its old paths so callers stay the same.
pub use hangar_confine::{approver, confinement, executor, links, probe, process, tools};
pub mod analyse;
pub mod answers;
pub mod app;
pub mod authority;
pub mod auto;
pub mod autopilot;
pub mod autoretry;
pub mod autoverify;
pub mod away;
pub mod batch;
pub mod budget;
pub mod bundle;
pub mod bus;
pub mod cap_tune;
pub mod cases;
pub mod catalog;
pub mod change;
pub mod chat;
pub mod clock;
pub mod compose;
mod context;
pub mod contract_tune;
pub mod definitions;
pub mod deliver;
pub mod derive;
pub mod describe;
pub mod desktop;
pub mod disk;
pub mod drafts;
pub mod drops;
mod engine;
pub mod error;
pub mod evals;
pub mod example;
pub mod fix;
pub mod fixall;
pub mod friction;
pub mod gaps;
pub mod health;
pub mod history;
pub mod hold;
pub mod import;
pub mod items;
pub mod kconfluence;
pub mod kdrive;
pub mod kentity;
pub mod kindex;
pub mod klinks;
pub mod knotion;
pub mod knowledge;
pub mod kremote;
pub mod limits;
pub mod manifest;
pub mod modelcheck;
pub mod modeltrial;
pub mod needs;
pub mod netcheck;
pub mod notify;
#[cfg(target_os = "linux")]
mod notify_dbus;
pub mod notion_pages;
pub mod opener;
pub mod oswords;
pub mod overview;
pub mod overview_run;
pub mod pages;
pub mod pinned;
pub mod profile;
pub mod prompt;
pub mod question;
pub mod quiet;
pub mod reads;
pub mod reads_scan;
pub mod recap;
pub mod remote;
pub mod resolve;
pub mod rhythm;
pub mod routine;
pub mod runner;
pub mod scope;
pub mod seen;
pub mod send_after;
pub mod setup;
pub mod share;
pub mod snooze;
pub mod sources;
pub mod steps;
pub mod talk;
pub mod today;
pub mod triage;
pub mod triggers;
pub mod tripwire;
pub mod tune;
pub mod why;
pub mod windows;
pub mod workspace;

#[cfg(test)]
mod away_tests;
#[cfg(test)]
mod quiet_tests;
#[cfg(test)]
mod recap_tests;
#[cfg(test)]
mod rhythm_tests;
#[cfg(test)]
mod sweep_tests;

pub use clock::{Clock, Elapsed, Mono};
pub use context::RunContext;
pub use engine::{Engine, EngineBuilder, Live, LiveFeed, LiveWork, OwnerFiles, OwnerPolicy, Scope};
pub use error::EngineError;

pub type Result<T> = std::result::Result<T, EngineError>;
