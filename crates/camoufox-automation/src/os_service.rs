//! Files and commands for `camoufox auto service install`: keeps
//! `camoufox auto serve` running in the background with systemd (Linux),
//! launchd (macOS) or Task Scheduler (Windows).

use std::path::{Path, PathBuf};

/// Service name used on every platform.
pub const NAME: &str = "camoufox-auto";
/// launchd label.
pub const LAUNCHD_LABEL: &str = "dev.camoufox.auto";

/// What the background service runs.
#[derive(Debug, Clone)]
pub struct ServiceSpec {
    /// Path of the `camoufox` binary.
    pub exe: PathBuf,
    /// Arguments after the binary (`auto serve …`).
    pub args: Vec<String>,
    /// Environment variables to set (`CAMOUFOX_AUTOMATION_*`).
    pub env: Vec<(String, String)>,
    /// Daemon log file (launchd only; systemd uses the journal).
    pub log_file: PathBuf,
}

/// Where the service file goes for the current user.
pub fn unit_path() -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        dirs::home_dir().map(|h| {
            h.join("Library/LaunchAgents")
                .join(format!("{LAUNCHD_LABEL}.plist"))
        })
    } else if cfg!(windows) {
        None
    } else {
        dirs::config_dir().map(|c| c.join("systemd/user").join(format!("{NAME}.service")))
    }
}

fn quote_systemd(arg: &str) -> String {
    if arg
        .chars()
        .any(|c| c.is_whitespace() || c == '"' || c == '\\')
    {
        format!("\"{}\"", arg.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        arg.to_string()
    }
}

/// A systemd user unit.
pub fn systemd_unit(spec: &ServiceSpec) -> String {
    let mut exec = vec![quote_systemd(&spec.exe.to_string_lossy())];
    exec.extend(spec.args.iter().map(|a| quote_systemd(a)));
    let env: String = spec
        .env
        .iter()
        .map(|(k, v)| format!("Environment={}\n", quote_systemd(&format!("{k}={v}"))))
        .collect();
    format!(
        "[Unit]\n\
         Description=Camoufox scheduled automations\n\
         After=network-online.target\n\
         Wants=network-online.target\n\
         \n\
         [Service]\n\
         ExecStart={}\n\
         {env}\
         Restart=on-failure\n\
         RestartSec=10\n\
         KillSignal=SIGINT\n\
         TimeoutStopSec=15min\n\
         \n\
         [Install]\n\
         WantedBy=default.target\n",
        exec.join(" ")
    )
}

fn xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// A launchd agent.
pub fn launchd_plist(spec: &ServiceSpec) -> String {
    let mut args = format!(
        "    <string>{}</string>\n",
        xml(&spec.exe.to_string_lossy())
    );
    for a in &spec.args {
        args.push_str(&format!("    <string>{}</string>\n", xml(a)));
    }
    let env = if spec.env.is_empty() {
        String::new()
    } else {
        let mut e = String::from("  <key>EnvironmentVariables</key>\n  <dict>\n");
        for (k, v) in &spec.env {
            e.push_str(&format!(
                "    <key>{}</key><string>{}</string>\n",
                xml(k),
                xml(v)
            ));
        }
        e.push_str("  </dict>\n");
        e
    };
    let log = xml(&spec.log_file.to_string_lossy());
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n\
         <dict>\n\
         \x20 <key>Label</key><string>{LAUNCHD_LABEL}</string>\n\
         \x20 <key>ProgramArguments</key>\n\
         \x20 <array>\n{args}  </array>\n\
         {env}\
         \x20 <key>RunAtLoad</key><true/>\n\
         \x20 <key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>\n\
         \x20 <key>StandardOutPath</key><string>{log}</string>\n\
         \x20 <key>StandardErrorPath</key><string>{log}</string>\n\
         </dict>\n\
         </plist>\n"
    )
}

fn quote_windows(arg: &str) -> String {
    if arg.contains(' ') || arg.contains('"') {
        format!("\"{}\"", arg.replace('"', "\\\""))
    } else {
        arg.to_string()
    }
}

/// `schtasks` arguments that start the daemon at logon. Windows has no
/// per-task environment, so variables are set through `cmd /c set …`.
pub fn schtasks_create_args(spec: &ServiceSpec) -> Vec<String> {
    let mut command = vec![quote_windows(&spec.exe.to_string_lossy())];
    command.extend(spec.args.iter().map(|a| quote_windows(a)));
    let mut run = command.join(" ");
    if !spec.env.is_empty() {
        let sets: Vec<String> = spec
            .env
            .iter()
            .map(|(k, v)| format!("set \"{k}={v}\""))
            .collect();
        run = format!("cmd /c {} && {run}", sets.join(" && "));
    }
    vec![
        "/Create".into(),
        "/F".into(),
        "/SC".into(),
        "ONLOGON".into(),
        "/RL".into(),
        "LIMITED".into(),
        "/TN".into(),
        NAME.into(),
        "/TR".into(),
        run,
    ]
}

/// The file content for this platform (systemd or launchd), or the
/// `schtasks` command line on Windows.
pub fn render(spec: &ServiceSpec) -> String {
    if cfg!(target_os = "macos") {
        launchd_plist(spec)
    } else if cfg!(windows) {
        format!("schtasks {}", schtasks_create_args(spec).join(" "))
    } else {
        systemd_unit(spec)
    }
}

/// Makes `path` absolute (for `--watch`), without requiring it to exist.
pub fn absolute(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| {
        std::env::current_dir()
            .map(|d| d.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> ServiceSpec {
        ServiceSpec {
            exe: "/opt/my tools/camoufox".into(),
            args: vec![
                "auto".into(),
                "serve".into(),
                "--watch".into(),
                "/srv/a b".into(),
            ],
            env: vec![("CAMOUFOX_AUTOMATION_DIR".into(), "/data".into())],
            log_file: "/data/daemon.log".into(),
        }
    }

    #[test]
    fn systemd_quotes_paths_and_sets_env() {
        let u = systemd_unit(&spec());
        assert!(
            u.contains("ExecStart=\"/opt/my tools/camoufox\" auto serve --watch \"/srv/a b\"\n")
        );
        assert!(u.contains("Environment=CAMOUFOX_AUTOMATION_DIR=/data\n"));
        assert!(u.contains("KillSignal=SIGINT"));
        assert!(u.contains("WantedBy=default.target"));
    }

    #[test]
    fn launchd_lists_each_argument() {
        let p = launchd_plist(&spec());
        assert!(p.contains("<string>/opt/my tools/camoufox</string>"));
        assert!(p.contains("<string>/srv/a b</string>"));
        assert!(p.contains("<key>CAMOUFOX_AUTOMATION_DIR</key><string>/data</string>"));
        assert!(p.contains(LAUNCHD_LABEL));
    }

    #[test]
    fn schtasks_runs_at_logon() {
        let a = schtasks_create_args(&spec());
        assert_eq!(a[3], "ONLOGON");
        assert!(a[9].starts_with(
            "cmd /c set \"CAMOUFOX_AUTOMATION_DIR=/data\" && \"/opt/my tools/camoufox\" auto serve"
        ));
    }
}
