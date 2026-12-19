//! Browser download, extraction and installation.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use camoufox_core::error::{CamoufoxError, Result};
use camoufox_core::os::{host_os, OsName};
use futures_util::StreamExt;
use indicatif::{ProgressBar, ProgressStyle};

use crate::github::{github_authorization_headers, GitHubDownloader};
use crate::paths::{install_dir, platform_arch};
use crate::version::{CamoufoxVersion, Constraints};

/// Whether a failed HTTP status is worth retrying (server-side or rate
/// limiting); other 4xx answers (404, 403…) will not change on retry.
pub(crate) fn is_retryable_status(status: reqwest::StatusCode) -> bool {
    status.is_server_error()
        || status == reqwest::StatusCode::TOO_MANY_REQUESTS
        || status == reqwest::StatusCode::REQUEST_TIMEOUT
}

/// Downloads `url` with retries and a progress bar.
///
/// With a `sink`, the body is streamed straight into it and the returned
/// buffer is **empty** (nothing is held in memory). Without one, the body
/// is returned. Network errors and retryable statuses (5xx, 408, 429) are
/// retried up to `retries` attempts in total; other statuses fail at once.
pub async fn webdl(
    url: &str,
    desc: &str,
    show_progress: bool,
    mut sink: Option<&mut (dyn Write + Send)>,
    retries: u32,
) -> Result<Vec<u8>> {
    let client = reqwest::Client::builder()
        .user_agent(concat!("camoufox-rust/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(600))
        .build()
        .map_err(|e| CamoufoxError::Http(e.to_string()))?;

    let retries = retries.max(1);
    let mut attempts = 0;
    let response = loop {
        let mut request = client.get(url);
        for (key, value) in github_authorization_headers(url) {
            request = request.header(&key, &value);
        }
        attempts += 1;
        match request.send().await {
            Ok(response) if response.status().is_success() => break response,
            Ok(response) => {
                let status = response.status();
                if !is_retryable_status(status) || attempts >= retries {
                    return Err(CamoufoxError::Download(format!(
                        "Failed to download from {url} (status {status})"
                    )));
                }
                tracing::warn!("download retrying ({attempts}/{retries})...: status {status}");
            }
            Err(e) => {
                if attempts >= retries {
                    return Err(CamoufoxError::Download(format!(
                        "Failed to download from {url}: {e}"
                    )));
                }
                tracing::warn!("download retrying ({attempts}/{retries})...: {e}");
            }
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    };

    let total_size = response.content_length().unwrap_or(0);
    let progress = if show_progress && total_size > 0 {
        let bar = ProgressBar::new(total_size);
        bar.set_style(
            ProgressStyle::with_template(
                "{msg} [{bar:40}] {percent}% | ETA: {eta_precise} | {bytes}/{total_bytes}",
            )
            .unwrap()
            .progress_chars("=>-"),
        );
        bar.set_message(desc.to_string());
        Some(bar)
    } else {
        None
    };

    let mut buffer: Vec<u8> = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| CamoufoxError::Download(format!("stream error: {e}")))?;
        match sink.as_deref_mut() {
            Some(sink) => sink
                .write_all(&chunk)
                .map_err(|e| CamoufoxError::Io(e.to_string()))?,
            None => buffer.extend_from_slice(&chunk),
        }
        if let Some(bar) = &progress {
            bar.inc(chunk.len() as u64);
        }
    }
    if let Some(sink) = sink {
        sink.flush().map_err(|e| CamoufoxError::Io(e.to_string()))?;
    }
    if let Some(bar) = &progress {
        bar.finish();
    }
    Ok(buffer)
}

/// Extracts a zip archive into `dest`.
pub fn extract_zip(zip_file: &[u8], dest: &Path) -> Result<()> {
    extract_zip_reader(std::io::Cursor::new(zip_file), dest)
}

/// Extracts a zip archive file into `dest` without loading it into memory.
pub fn extract_zip_file(zip_path: &Path, dest: &Path) -> Result<()> {
    let file = std::fs::File::open(zip_path)
        .map_err(|e| CamoufoxError::Io(format!("open {}: {e}", zip_path.display())))?;
    extract_zip_reader(std::io::BufReader::new(file), dest)
}

fn extract_zip_reader<R: std::io::Read + std::io::Seek>(reader: R, dest: &Path) -> Result<()> {
    let mut archive =
        zip::ZipArchive::new(reader).map_err(|e| CamoufoxError::Zip(e.to_string()))?;
    archive
        .extract(dest)
        .map_err(|e| CamoufoxError::Zip(e.to_string()))?;
    Ok(())
}

/// Downloads and installs the Camoufox browser from GitHub releases.
pub struct CamoufoxFetcher;

impl Default for CamoufoxFetcher {
    fn default() -> Self {
        Self::new()
    }
}

impl CamoufoxFetcher {
    /// The upstream browser repository.
    pub const REPO: &'static str = "daijro/camoufox";

    /// Creates a fetcher for the current platform.
    pub fn new() -> Self {
        Self
    }

    /// Finds the latest supported release asset for the current platform.
    pub async fn latest_asset(&self) -> Result<(CamoufoxVersion, String)> {
        let os = host_os();
        let arch = platform_arch()?;
        let pattern = regex::Regex::new(&format!(
            "camoufox-(.+)-(.+)-{}\\.{}\\.zip",
            os.as_str(),
            arch
        ))
        .map_err(|e| CamoufoxError::Io(e.to_string()))?;

        let downloader = GitHubDownloader::new(Self::REPO);
        let asset = downloader
            .get_asset(
                |asset| {
                    let captures = pattern.captures(&asset.name)?;
                    let version = CamoufoxVersion::new(
                        captures.get(2)?.as_str().to_string(),
                        Some(captures.get(1)?.as_str().to_string()),
                    );
                    if !version.is_supported() {
                        return None;
                    }
                    Some((version, asset.browser_download_url.clone()))
                },
                5,
            )
            .await
            .map_err(|e| match e {
                CamoufoxError::MissingRelease(msg) => CamoufoxError::MissingRelease(format!(
                    "No matching release found for {os} {arch} in the supported range: ({}). \
                     Please update the library. ({msg})",
                    Constraints::as_range()
                )),
                other => other,
            })?;
        Ok((asset.version, asset.url))
    }

    /// Removes the install directory when present.
    pub fn cleanup() -> Result<bool> {
        let dir = install_dir();
        if dir.exists() {
            std::fs::remove_dir_all(&dir).map_err(|e| {
                CamoufoxError::Io(format!("could not remove {}: {e}", dir.display()))
            })?;
            return Ok(true);
        }
        Ok(false)
    }

    /// Downloads and installs the browser, writing `version.json`.
    ///
    /// The release is downloaded and extracted into a staging directory next
    /// to the install directory and only swapped in once it is complete, so
    /// a failed or interrupted download leaves the current install (if any)
    /// untouched. Addons and the GeoIP database are carried over.
    pub async fn install(&self) -> Result<()> {
        let (version, url) = self.latest_asset().await?;
        let install_dir = install_dir();
        let parent = install_dir
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        std::fs::create_dir_all(&parent)?;

        // Same filesystem as the install dir, so the final swap is a rename.
        let staging = tempfile::Builder::new()
            .prefix(".camoufox-staging-")
            .tempdir_in(&parent)
            .map_err(|e| CamoufoxError::Io(e.to_string()))?;
        let zip_path = staging.path().join("camoufox.zip");
        let new_dir = staging.path().join("browser");
        std::fs::create_dir_all(&new_dir)?;

        let mut file =
            std::fs::File::create(&zip_path).map_err(|e| CamoufoxError::Io(e.to_string()))?;
        webdl(&url, "Downloading Camoufox...", true, Some(&mut file), 5).await?;
        drop(file);

        extract_zip_file(&zip_path, &new_dir)?;
        std::fs::remove_file(&zip_path).ok();
        let version_json = serde_json::json!({
            "version": version.version,
            "release": version.release,
        });
        std::fs::write(
            new_dir.join("version.json"),
            serde_json::to_string_pretty(&version_json)?,
        )?;
        if host_os() != OsName::Win {
            make_executable(&new_dir)?;
        }

        swap_into_place(&new_dir, &install_dir, staging.path())?;
        tracing::info!("Camoufox successfully installed.");
        Ok(())
    }
}

/// Entries of an existing install that survive a browser update.
fn is_preserved_entry(name: &str) -> bool {
    name == "addons" || name.ends_with(".mmdb")
}

/// Replaces `install_dir` with the fully prepared `new_dir`.
///
/// The old install is first renamed aside (inside `scratch`); if moving the
/// new one into place fails, it is renamed back. Preserved entries
/// (addons, GeoIP database) move from the old install into the new one.
pub(crate) fn swap_into_place(new_dir: &Path, install_dir: &Path, scratch: &Path) -> Result<()> {
    let io = |what: &str, e: std::io::Error| CamoufoxError::Io(format!("{what}: {e}"));
    let old_dir = scratch.join("previous");
    let had_old = install_dir.exists();
    if had_old {
        std::fs::rename(install_dir, &old_dir).map_err(|e| io("move old install aside", e))?;
    }
    if let Err(e) = std::fs::rename(new_dir, install_dir) {
        if had_old {
            let _ = std::fs::rename(&old_dir, install_dir);
        }
        return Err(io("move new install into place", e));
    }
    if had_old {
        if let Ok(entries) = std::fs::read_dir(&old_dir) {
            for entry in entries.flatten() {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                let target = install_dir.join(name.as_ref());
                if is_preserved_entry(&name) && !target.exists() {
                    if let Err(e) = std::fs::rename(entry.path(), &target) {
                        tracing::warn!("could not carry over {name}: {e}");
                    }
                }
            }
        }
        // The rest of the old install goes away with the staging dir.
    }
    Ok(())
}

/// `chmod -R 755` equivalent (POSIX only).
#[cfg(unix)]
fn make_executable(dir: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    for entry in walkdir::WalkDir::new(dir) {
        let entry = entry.map_err(|e| CamoufoxError::Io(e.to_string()))?;
        let path: PathBuf = entry.path().to_path_buf();
        let mut perms = std::fs::metadata(&path)
            .map_err(|e| CamoufoxError::Io(e.to_string()))?
            .permissions();
        perms.set_mode(perms.mode() | 0o755);
        std::fs::set_permissions(&path, perms).map_err(|e| CamoufoxError::Io(e.to_string()))?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn make_executable(_dir: &Path) -> Result<()> {
    Ok(())
}

/// Installs the browser and returns the install directory.
pub async fn install() -> Result<PathBuf> {
    CamoufoxFetcher::new().install().await?;
    Ok(install_dir())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asset_pattern_matches() {
        let pattern = regex::Regex::new("camoufox-(.+)-(.+)-lin\\.x86_64\\.zip").unwrap();
        let captures = pattern
            .captures("camoufox-132.0-0.9.9-lin.x86_64.zip")
            .unwrap();
        assert_eq!(captures.get(1).unwrap().as_str(), "132.0");
        assert_eq!(captures.get(2).unwrap().as_str(), "0.9.9");
        assert!(pattern
            .captures("camoufox-132.0-0.9.9-win.x86_64.zip")
            .is_none());
    }

    #[test]
    fn only_server_side_statuses_are_retried() {
        use reqwest::StatusCode;
        assert!(is_retryable_status(StatusCode::BAD_GATEWAY));
        assert!(is_retryable_status(StatusCode::TOO_MANY_REQUESTS));
        assert!(!is_retryable_status(StatusCode::NOT_FOUND));
        assert!(!is_retryable_status(StatusCode::FORBIDDEN));
    }

    #[test]
    fn swap_replaces_install_and_keeps_addons_and_geoip() {
        let root = tempfile::tempdir().unwrap();
        let install = root.path().join("camoufox");
        std::fs::create_dir_all(install.join("addons/UBO")).unwrap();
        std::fs::write(install.join("camoufox-bin"), "old").unwrap();
        std::fs::write(install.join("GeoLite2-City.mmdb"), "db").unwrap();

        let scratch = tempfile::tempdir_in(root.path()).unwrap();
        let new_dir = scratch.path().join("browser");
        std::fs::create_dir_all(&new_dir).unwrap();
        std::fs::write(new_dir.join("camoufox-bin"), "new").unwrap();

        swap_into_place(&new_dir, &install, scratch.path()).unwrap();
        assert_eq!(
            std::fs::read_to_string(install.join("camoufox-bin")).unwrap(),
            "new"
        );
        assert!(install.join("addons/UBO").is_dir());
        assert_eq!(
            std::fs::read_to_string(install.join("GeoLite2-City.mmdb")).unwrap(),
            "db"
        );
        drop(scratch);
        assert!(install.is_dir());
    }

    #[test]
    fn swap_into_empty_location() {
        let root = tempfile::tempdir().unwrap();
        let install = root.path().join("camoufox");
        let scratch = tempfile::tempdir_in(root.path()).unwrap();
        let new_dir = scratch.path().join("browser");
        std::fs::create_dir_all(&new_dir).unwrap();
        std::fs::write(new_dir.join("version.json"), "{}").unwrap();
        swap_into_place(&new_dir, &install, scratch.path()).unwrap();
        assert!(install.join("version.json").is_file());
    }

    #[test]
    fn extract_zip_file_matches_in_memory_extraction() {
        let dir = tempfile::tempdir().unwrap();
        let mut buffer = std::io::Cursor::new(Vec::new());
        let mut writer = zip::ZipWriter::new(&mut buffer);
        writer
            .start_file("a/b.txt", zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(b"hi").unwrap();
        writer.finish().unwrap();
        let zip_path = dir.path().join("x.zip");
        std::fs::write(&zip_path, buffer.get_ref()).unwrap();
        let out = dir.path().join("out");
        extract_zip_file(&zip_path, &out).unwrap();
        assert_eq!(std::fs::read_to_string(out.join("a/b.txt")).unwrap(), "hi");
    }

    #[test]
    fn extract_zip_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("out");
        std::fs::create_dir_all(&out).unwrap();

        let mut buffer = std::io::Cursor::new(Vec::new());
        let mut writer = zip::ZipWriter::new(&mut buffer);
        let options = zip::write::SimpleFileOptions::default();
        writer.start_file("hello.txt", options).unwrap();
        writer.write_all(b"hello").unwrap();
        writer.finish().unwrap();

        extract_zip(buffer.get_ref(), &out).unwrap();
        assert_eq!(
            std::fs::read_to_string(out.join("hello.txt")).unwrap(),
            "hello"
        );
    }
}
