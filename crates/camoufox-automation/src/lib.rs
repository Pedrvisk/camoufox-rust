//! Scheduled browser automations for camoufox-rust.
pub mod config;
pub mod duration;
pub mod export;
pub mod model;
pub mod os_service;
pub mod runner;
pub mod schedule;
pub mod scheduler;
pub mod script;
pub mod secrets;
pub mod service;

pub use service::{AddOutcome, AutomationService, PruneOptions, PruneReport};
pub mod store;
pub mod templates;
pub mod totp;
pub mod webhook;
