//! # camoufox
//!
//! Facade crate for launching the Camoufox anti-detect browser.
//!
//! The main entry points are:
//!
//! - [`LaunchOptions`]: the full launch configuration
//! - [`prepare`]: resolves everything (fingerprint, fonts, geoip, webgl, env
//!   vars, executable path) into a [`PreparedLaunch`]
//! - [`launch`]: starts the browser process directly with the prepared
//!   environment
//!
//! The [`PreparedLaunch`] is serializable and integration-friendly: hand its
//! env vars, user prefs and executable path to any Playwright driver to launch
//! through the standard automation stack.
//!
//! For a fully native automation loop (no Playwright at all), see the
//! `camoufox-juggler` crate: a Rust client for Firefox's Juggler protocol
//! that drives the browser over its pipe transport.

pub mod builder;
pub mod launch;
pub mod proxy;
pub mod proxyauth;

pub use builder::{prepare, LaunchOptions, LaunchOptionsBuilder, PreparedLaunch};
pub use launch::launch;
pub use proxy::{ProxyConfig, ProxyEndpoint, ProxyScheme};
