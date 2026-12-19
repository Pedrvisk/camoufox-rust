//! Helpers shared by the live (ignored) tests.

use std::path::PathBuf;

/// Whether the Camoufox browser is installed where the launcher looks for
/// it (`CAMOUFOX_INSTALL_DIR` or the per-user cache directory), without
/// downloading anything.
pub fn browser_installed() -> bool {
    executable(camoufox_pkgman::install_dir()).exists()
}

#[cfg(target_os = "macos")]
fn executable(root: PathBuf) -> PathBuf {
    root.join("Camoufox.app")
        .join("Contents")
        .join("MacOS")
        .join("camoufox")
}

#[cfg(windows)]
fn executable(root: PathBuf) -> PathBuf {
    root.join("camoufox.exe")
}

#[cfg(not(any(target_os = "macos", windows)))]
fn executable(root: PathBuf) -> PathBuf {
    root.join("camoufox-bin")
}
