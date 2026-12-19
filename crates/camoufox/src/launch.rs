//! Direct browser process launching.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use camoufox_core::error::{CamoufoxError, Result};
use serde_json::Value;

use crate::builder::{prepare, HeadlessMode, LaunchOptions, PreparedLaunch};

/// A running Camoufox browser process.
pub struct LaunchedBrowser {
    /// The underlying child process.
    pub child: tokio::process::Child,
    /// The prepared launch artifacts used to start it.
    pub prepared: PreparedLaunch,
    /// The virtual display backing the process, when one was started.
    pub virtual_display: Option<camoufox_virtdisplay::VirtualDisplay>,
    /// The profile directory (temporary or persistent).
    pub profile_dir: PathBuf,
    /// Owns the temporary profile (deleted when the browser is dropped).
    profile: ProfileDir,
}

impl LaunchedBrowser {
    /// The browser process id.
    pub fn id(&self) -> Option<u32> {
        self.child.id()
    }

    /// Waits for the browser process to exit.
    pub async fn wait(&mut self) -> Result<std::process::ExitStatus> {
        self.child
            .wait()
            .await
            .map_err(|e| CamoufoxError::Io(e.to_string()))
    }

    /// Terminates the browser (and the virtual display, if any) and removes
    /// the temporary profile directory.
    pub async fn kill(&mut self) -> Result<()> {
        if let Some(vd) = self.virtual_display.as_mut() {
            vd.kill();
            vd.wait().await;
        }
        self.child
            .kill()
            .await
            .map_err(|e| CamoufoxError::Io(e.to_string()))?;
        self.profile.cleanup();
        Ok(())
    }
}

/// A launch's profile directory.
///
/// A persistent directory is caller-managed and never removed. A temporary
/// one is deleted by [`ProfileDir::cleanup`] or when the value is dropped,
/// so fresh profiles don't pile up in the temp directory.
#[derive(Debug)]
pub struct ProfileDir {
    path: PathBuf,
    temp: Option<tempfile::TempDir>,
}

impl ProfileDir {
    /// Uses `persistent` (created when missing) or a fresh temp directory.
    pub fn resolve(persistent: Option<&Path>) -> Result<Self> {
        match persistent {
            Some(dir) => {
                std::fs::create_dir_all(dir)?;
                Ok(Self {
                    path: dir.to_path_buf(),
                    temp: None,
                })
            }
            None => {
                let temp = tempfile::Builder::new()
                    .prefix("camoufox-profile-")
                    .tempdir()
                    .map_err(|e| CamoufoxError::Io(e.to_string()))?;
                Ok(Self {
                    path: temp.path().to_path_buf(),
                    temp: Some(temp),
                })
            }
        }
    }

    /// The directory path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Whether the directory is temporary (removed on cleanup/drop).
    pub fn is_temporary(&self) -> bool {
        self.temp.is_some()
    }

    /// Removes a temporary directory now (no-op for persistent ones).
    ///
    /// Call after the browser exited; errors are logged, not returned.
    pub fn cleanup(&mut self) {
        if let Some(temp) = self.temp.take() {
            let path = temp.path().to_path_buf();
            if let Err(e) = temp.close() {
                log::debug!("could not remove profile {}: {e}", path.display());
            }
        }
    }
}

/// Normalizes `HeadlessMode::Virtual` into headful + Xvfb (Linux only).
///
/// Shared by the direct launcher and the Juggler driver.
pub async fn resolve_headless(
    options: &LaunchOptions,
) -> Result<(LaunchOptions, Option<camoufox_virtdisplay::VirtualDisplay>)> {
    let mut options = options.clone();
    if options.headless == HeadlessMode::Virtual {
        let mut display = camoufox_virtdisplay::VirtualDisplay::new(options.debug);
        let display_value = display.get().await?;
        options.env.insert("DISPLAY".into(), display_value);
        options.headless = HeadlessMode::Off;
        Ok((options, Some(display)))
    } else {
        Ok((options, None))
    }
}

/// Renders Firefox user prefs into `<profile_dir>/user.js`.
///
/// The browser re-reads `user.js` at every startup, so both fresh and
/// persistent profiles get the same prefs on each launch.
pub fn materialize_user_js(profile_dir: &Path, prefs: &BTreeMap<String, Value>) -> Result<()> {
    let mut contents = String::new();
    for (key, value) in prefs {
        // JSON string/number/bool literals are valid JavaScript, so
        // serde_json escapes quotes, backslashes and control characters.
        // Prefs only hold scalars: anything else is stored as its JSON text.
        let rendered = match value {
            Value::Bool(_) | Value::Number(_) | Value::String(_) => value.to_string(),
            other => Value::String(other.to_string()).to_string(),
        };
        let key = Value::String(key.clone()).to_string();
        contents.push_str(&format!("user_pref({key}, {rendered});\n"));
    }
    std::fs::create_dir_all(profile_dir)?;
    std::fs::write(profile_dir.join("user.js"), contents)?;
    Ok(())
}

/// Resolves the profile directory for a launch.
///
/// `persistent` reuses a caller-managed directory (cookies, storage and
/// history survive across sessions); otherwise a fresh temp directory is
/// created and **leaked** (the caller must remove it). Prefer
/// [`ProfileDir::resolve`], which removes temporary profiles automatically.
pub fn resolve_profile_dir(persistent: Option<&Path>) -> Result<PathBuf> {
    match persistent {
        Some(dir) => {
            std::fs::create_dir_all(dir)?;
            Ok(dir.to_path_buf())
        }
        None => {
            let dir = tempfile::Builder::new()
                .prefix("camoufox-profile-")
                .tempdir()
                .map_err(|e| CamoufoxError::Io(e.to_string()))?;
            // Hand the directory to the browser: `keep` opts out of the
            // TempDir cleanup, keeping it alive for the browser's lifetime.
            Ok(dir.keep())
        }
    }
}

/// Prepares the launch and starts the browser process directly.
///
/// The Firefox user prefs are materialized into `user.js` inside the profile
/// directory (`--profile`), which the browser picks up on startup. When the
/// proxy carries credentials, a proxy-auth WebExtension is provisioned so
/// `--proxy-server user:pass@host:port` works without any automation driver.
pub async fn launch(options: &LaunchOptions) -> Result<LaunchedBrowser> {
    let (options, virtual_display) = resolve_headless(options).await?;

    let profile = ProfileDir::resolve(options.persistent_profile.as_deref())?;
    let profile_dir = profile.path().to_path_buf();

    // Authenticated proxy without a driver: provision the auth extension
    // inside the profile (owner-only permissions), so the credentials are
    // removed with a temporary profile instead of lingering in the shared
    // install directory.
    let mut options = options;
    if let Some(proxy) = options.proxy.clone() {
        if proxy.username.is_some()
            || proxy.password.is_some()
            || crate::proxyauth::server_has_credentials(&proxy.server)
        {
            let extension = crate::proxyauth::provision(proxy, &profile_dir)?;
            options
                .addons
                .push(extension.to_string_lossy().into_owned());
        }
    }

    let prepared = prepare(&options).await?;
    materialize_user_js(&profile_dir, &prepared.firefox_user_prefs)?;

    // Build the command line.
    let mut args: Vec<String> = Vec::new();
    args.push("--profile".into());
    args.push(profile_dir.to_string_lossy().into_owned());
    if options.headless == HeadlessMode::On {
        args.push("--headless".into());
    }
    args.extend(prepared.args.iter().cloned());
    if let Some(proxy) = &prepared.proxy {
        args.push("--proxy-server".into());
        // Credentials embedded in the URL are ignored by Firefox and handled
        // by the auth extension instead.
        args.push(crate::proxyauth::strip_credentials(proxy));
    }

    let mut command = tokio::process::Command::new(&prepared.executable_path);
    command
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        // Never leave an orphaned browser behind when the handle is dropped.
        .kill_on_drop(true);
    for (key, value) in &prepared.env {
        command.env(key, value);
    }

    let child = command.spawn().map_err(|e| {
        CamoufoxError::Io(format!(
            "failed to launch {}: {e}",
            prepared.executable_path.display()
        ))
    })?;

    Ok(LaunchedBrowser {
        child,
        prepared,
        virtual_display,
        profile_dir,
        profile,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_js_escapes_backslashes_quotes_and_newlines() {
        let dir = tempfile::tempdir().unwrap();
        let mut prefs = BTreeMap::new();
        prefs.insert(
            "browser.download.dir".to_string(),
            Value::String(r#"C:\Users\me\"Downloads""#.into()),
        );
        prefs.insert("a.multiline".to_string(), Value::String("one\ntwo".into()));
        prefs.insert("b.bool".to_string(), Value::Bool(true));
        prefs.insert("c.number".to_string(), serde_json::json!(42));
        prefs.insert("d.object".to_string(), serde_json::json!({"k": "v"}));
        materialize_user_js(dir.path(), &prefs).unwrap();

        let contents = std::fs::read_to_string(dir.path().join("user.js")).unwrap();
        let mut parsed = BTreeMap::new();
        for line in contents.lines() {
            // Every line must be `user_pref(<json string>, <json literal>);`
            // and both literals must round-trip as JSON (a JS subset).
            let inner = line
                .strip_prefix("user_pref(")
                .and_then(|rest| rest.strip_suffix(");"))
                .unwrap();
            let array: Vec<Value> = serde_json::from_str(&format!("[{inner}]")).unwrap();
            parsed.insert(array[0].as_str().unwrap().to_string(), array[1].clone());
        }
        assert_eq!(contents.lines().count(), 5);
        assert_eq!(
            parsed["browser.download.dir"],
            prefs["browser.download.dir"]
        );
        assert_eq!(parsed["a.multiline"], prefs["a.multiline"]);
        assert_eq!(parsed["b.bool"], Value::Bool(true));
        assert_eq!(parsed["c.number"], serde_json::json!(42));
        assert_eq!(parsed["d.object"], Value::String(r#"{"k":"v"}"#.into()));
    }

    #[test]
    fn temporary_profiles_are_removed() {
        let mut profile = ProfileDir::resolve(None).unwrap();
        let path = profile.path().to_path_buf();
        assert!(profile.is_temporary());
        assert!(path.is_dir());
        profile.cleanup();
        assert!(!path.exists());

        let profile = ProfileDir::resolve(None).unwrap();
        let path = profile.path().to_path_buf();
        drop(profile);
        assert!(!path.exists());
    }

    #[test]
    fn persistent_profiles_are_kept() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("persona");
        let mut profile = ProfileDir::resolve(Some(&dir)).unwrap();
        assert!(!profile.is_temporary());
        profile.cleanup();
        drop(profile);
        assert!(dir.is_dir());
    }
}
