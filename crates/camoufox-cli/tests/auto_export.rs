//! `camoufox auto history --json/--csv`, `show-run --csv` and
//! `auto prune --older-than/--dry-run`, through the binary. The script opens
//! no page, so no browser is launched.

#![cfg(feature = "automation")]

use std::path::Path;
use std::process::Command;

const SCRIPT: &str = r#"config(#{ id: "export_me", keep_runs: 50 });
log("hello, \"world\"");
emit("n", 1);
if vars.fail ?? false { fail("broke, on purpose"); }
42
"#;

fn camoufox(data_dir: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_camoufox"));
    cmd.env("CAMOUFOX_AUTOMATION_DIR", data_dir)
        .env_remove("CAMOUFOX_AUTOMATION_STORE")
        .arg("auto");
    cmd
}

fn stdout(cmd: &mut Command) -> String {
    let out = cmd.output().expect("camoufox binary runs");
    assert!(
        out.status.success(),
        "{cmd:?} failed ({}):\n{}\n{}",
        out.status,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).to_string()
}

#[test]
fn history_exports_and_prune_by_age() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("export_me.rhai");
    std::fs::write(&file, SCRIPT).unwrap();
    let data = dir.path().join("data");

    stdout(camoufox(&data).arg("run").arg(&file));
    let failed = camoufox(&data)
        .arg("run")
        .arg("export_me")
        .args(["--var", "fail=true"])
        .output()
        .unwrap();
    assert_eq!(failed.status.code(), Some(2));

    // JSON: every run, newest first, all fields.
    let json: serde_json::Value = serde_json::from_str(&stdout(
        camoufox(&data).args(["history", "--json", "-n", "0"]),
    ))
    .unwrap();
    let runs = json.as_array().unwrap();
    assert_eq!(runs.len(), 2);
    assert_eq!(runs[0]["status"], "failed");
    assert!(runs[0]["error"]
        .as_str()
        .unwrap()
        .starts_with("broke, on purpose"));
    assert_eq!(runs[1]["status"], "succeeded");
    assert_eq!(runs[1]["result"], 42);
    assert_eq!(runs[1]["outputs"]["n"], 1);
    let ok_id = runs[1]["id"].as_str().unwrap().to_string();

    // CSV: header plus one row per run, cells quoted where needed.
    let csv = stdout(camoufox(&data).args(["history", "export_me", "--csv"]));
    let lines: Vec<&str> = csv.lines().collect();
    assert_eq!(lines.len(), 3, "{csv}");
    assert!(lines[0].starts_with("id,automation_id,status,trigger,attempt,"));
    assert!(lines[1].contains(",failed,manual,"));
    assert!(lines[1].contains("\"broke, on purpose"));
    assert!(lines[2].contains(",succeeded,manual,"));
    assert!(lines[2].contains("\"{\"\"n\"\":1}\""));

    // Filters: --status and --since / --until.
    let only_ok = stdout(camoufox(&data).args(["history", "--status", "succeeded", "--csv"]));
    assert_eq!(only_ok.lines().count(), 2);
    let future = stdout(camoufox(&data).args(["history", "--since", "2999-01-01", "--json"]));
    assert_eq!(future.trim(), "[]");
    let past = stdout(camoufox(&data).args(["history", "--until", "1h", "--json"]));
    assert_eq!(past.trim(), "[]");

    // show-run --csv: the run's timeline.
    let timeline = stdout(camoufox(&data).args(["show-run", &ok_id, "--csv"]));
    assert!(timeline.starts_with("run_id,seq,at,kind,level,message,duration_ms,data"));
    assert!(timeline.contains(",log,info,\"hello, \"\"world\"\"\","));

    // prune --dry-run lists and keeps; the real run deletes.
    let dry = stdout(camoufox(&data).args([
        "prune",
        "--older-than",
        "0s",
        "--status",
        "failed",
        "--dry-run",
    ]));
    assert!(dry.contains("would delete"), "{dry}");
    assert!(dry.contains("dry run: 1 run(s)"), "{dry}");
    let still = stdout(camoufox(&data).args(["history", "--json"]));
    assert_eq!(
        serde_json::from_str::<Vec<serde_json::Value>>(&still)
            .unwrap()
            .len(),
        2
    );

    stdout(camoufox(&data).args(["pin", &ok_id]));
    let pruned = stdout(camoufox(&data).args(["prune", "export_me", "--older-than", "0s"]));
    assert!(pruned.contains("deleted 1 old run(s)"), "{pruned}");
    let left: Vec<serde_json::Value> =
        serde_json::from_str(&stdout(camoufox(&data).args(["history", "--json"]))).unwrap();
    assert_eq!(left.len(), 1, "the pinned run stays");
    assert_eq!(left[0]["id"], ok_id.as_str());

    // Bad input is an error.
    let bad = camoufox(&data)
        .args(["prune", "--older-than", "soon"])
        .output()
        .unwrap();
    assert!(!bad.status.success());
}
