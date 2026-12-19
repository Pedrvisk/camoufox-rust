//! Scheduled browser automations for camoufox-rust.
pub mod config;
pub mod duration;
pub mod model;
pub mod schedule;
pub mod secrets;
pub mod service;

pub use service::{AddOutcome, AutomationService};
pub mod store;
