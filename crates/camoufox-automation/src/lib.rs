//! Scheduled browser automations for camoufox-rust.
pub mod config;
pub mod duration;
pub mod model;
pub mod os_service;
pub mod runner;
pub mod schedule;
pub mod scheduler;
pub mod script;
pub mod secrets;
pub mod service;

pub use service::{AddOutcome, AutomationService};
pub mod store;
pub mod templates;
pub mod webhook;
