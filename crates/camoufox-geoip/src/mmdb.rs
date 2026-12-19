//! MaxMind GeoLite2-City database management and geolocation lookup.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use camoufox_core::error::{CamoufoxError, Result};
use camoufox_core::locale::{from_region, Geolocation};

use crate::public_ip::validate_ip;

/// The GeoLite2 database mirror repository.
pub const MMDB_REPO: &str = "P3TERX/GeoLite.mmdb";

/// Path of the GeoLite2-City database inside the install directory.
pub fn mmdb_path() -> PathBuf {
    camoufox_pkgman::install_dir().join("GeoLite2-City.mmdb")
}

type Reader = maxminddb::Reader<Vec<u8>>;

/// The open database, keyed by path and modification time so a re-download
/// (or a relocated install dir) is picked up on the next lookup.
static READER_CACHE: Mutex<Option<CachedReader>> = Mutex::new(None);

/// (database path, its modification time, the open reader).
type CachedReader = (PathBuf, Option<SystemTime>, Arc<Reader>);

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// Returns the cached reader for `path`, (re)opening it off the async
/// runtime when the file changed or was never read.
async fn cached_reader(path: PathBuf) -> Result<Arc<Reader>> {
    let stamp = modified(&path);
    if let Some((cached_path, cached_stamp, reader)) = READER_CACHE.lock().unwrap().as_ref() {
        if *cached_path == path && *cached_stamp == stamp {
            return Ok(reader.clone());
        }
    }
    let open_path = path.clone();
    let reader = tokio::task::spawn_blocking(move || Reader::open_readfile(&open_path))
        .await
        .map_err(|e| CamoufoxError::MaxMind(format!("GeoIP reader task failed: {e}")))?
        .map_err(|e| CamoufoxError::MaxMind(format!("could not open GeoIP database: {e}")))?;
    let reader = Arc::new(reader);
    *READER_CACHE.lock().unwrap() = Some((path, stamp, reader.clone()));
    Ok(reader)
}

/// Drops the cached reader (after the database is removed).
fn clear_reader_cache() {
    *READER_CACHE.lock().unwrap() = None;
}

/// Downloads the GeoLite2-City database.
///
/// The download is staged in a temp file and moved into place only once it
/// completes, so a failed download never leaves a truncated database behind.
pub async fn download_mmdb() -> Result<()> {
    if camoufox_core::env_utils::skip_browser_download() {
        tracing::info!(
            "Skipping GeoIP database download due to PLAYWRIGHT_SKIP_BROWSER_DOWNLOAD set!"
        );
        return Ok(());
    }

    let downloader = camoufox_pkgman::GitHubDownloader::new(MMDB_REPO);
    let asset = downloader
        .get_asset(
            |asset| {
                if asset.name.ends_with("-City.mmdb") {
                    Some((
                        camoufox_pkgman::CamoufoxVersion::new("0", None),
                        asset.browser_download_url.clone(),
                    ))
                } else {
                    None
                }
            },
            5,
        )
        .await
        .map_err(|_| {
            CamoufoxError::MissingRelease("Failed to find GeoIP database release asset".into())
        })?;

    let target = mmdb_path();
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let temp_file = target.with_extension(format!("mmdb.{}.download", std::process::id()));

    let result: Result<()> = async {
        let mut file = std::fs::File::create(&temp_file)?;
        camoufox_pkgman::webdl(
            &asset.url,
            "Downloading GeoIP database",
            true,
            Some(&mut file),
            5,
        )
        .await?;
        drop(file);
        std::fs::rename(&temp_file, &target)?;
        Ok(())
    }
    .await;

    match result {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = std::fs::remove_file(&temp_file);
            Err(e)
        }
    }
}

/// Removes the GeoLite2-City database.
pub fn remove_mmdb() {
    let path = mmdb_path();
    if !path.exists() {
        tracing::info!("GeoIP database not found.");
        return;
    }
    clear_reader_cache();
    match std::fs::remove_file(&path) {
        Ok(()) => tracing::info!("GeoIP database removed."),
        Err(e) => tracing::warn!("Failed to remove GeoIP database: {e}"),
    }
}

/// Looks up the geolocation for an IP, downloading the database when missing.
pub async fn get_geolocation(ip: &str) -> Result<Geolocation> {
    if !mmdb_path().exists() {
        download_mmdb().await?;
    }

    validate_ip(ip)?;

    let reader = cached_reader(mmdb_path()).await?;

    let response: maxminddb::geoip2::City = reader
        .lookup(
            ip.parse()
                .map_err(|_| CamoufoxError::InvalidIp(ip.to_string()))?,
        )
        .and_then(|result| result.decode())
        .map_err(|e| CamoufoxError::MaxMind(format!("lookup failed: {e}")))?
        .ok_or_else(|| CamoufoxError::UnknownIpLocation(format!("Unknown IP location: {ip}")))?;

    let iso_code = response.country.iso_code.map(str::to_uppercase);
    let location = response.location;

    let (Some(longitude), Some(latitude), Some(time_zone), Some(iso_code)) = (
        location.longitude,
        location.latitude,
        location.time_zone,
        iso_code,
    ) else {
        return Err(CamoufoxError::UnknownIpLocation(format!(
            "Unknown IP location: {ip}"
        )));
    };

    let locale = from_region(&iso_code)?;

    Ok(Geolocation {
        locale,
        longitude,
        latitude,
        timezone: time_zone.to_string(),
        accuracy: location.accuracy_radius.map(u32::from),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mmdb_path_is_in_install_dir() {
        let path = mmdb_path();
        assert!(path.to_string_lossy().contains("GeoLite2-City.mmdb"));
    }

    #[tokio::test]
    async fn invalid_databases_are_reported_and_not_cached() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("broken.mmdb");
        std::fs::write(&path, b"not a maxmind database").unwrap();
        let err = cached_reader(path.clone()).await.unwrap_err();
        assert!(err.to_string().contains("GeoIP"));
        let cached = READER_CACHE.lock().unwrap();
        assert!(cached.as_ref().is_none_or(|(p, _, _)| *p != path));
    }
}
