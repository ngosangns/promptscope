//! The real binary: log flags and variables, stderr/file output, and a stdout
//! that stays byte-identical with logging on. HOME is a temp directory.

use std::process::{Command, Output};

fn run(home: &std::path::Path, args: &[&str], env: &[(&str, &str)]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_promptscope"));
    command
        .args(args)
        .env_clear()
        .env("HOME", home)
        .env("PATH", "/usr/bin:/bin");
    for (key, value) in env {
        command.env(key, value);
    }
    command.output().expect("run promptscope")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn default_run_writes_no_log() {
    let home = tempfile::tempdir().unwrap();
    let out = run(home.path(), &["scan", "--json"], &[]);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(text(&out.stderr), "");
}

#[test]
fn debug_goes_to_stderr_and_stdout_is_unchanged() {
    let home = tempfile::tempdir().unwrap();
    let plain = run(home.path(), &["scan", "--json"], &[]);
    for args in [
        &["scan", "--json", "--debug"][..],
        &["--debug", "scan", "--json"][..],
        &["scan", "--json", "-vvv"][..],
    ] {
        let out = run(home.path(), args, &[]);
        assert_eq!(out.stdout, plain.stdout, "{args:?}");
        let err = text(&out.stderr);
        assert!(err.contains("DEBUG scan: done sessions=0"), "{err}");
        assert!(err.contains("DEBUG main: exit code=0"), "{err}");
    }
    let json: serde_json::Value = serde_json::from_slice(&plain.stdout).unwrap();
    assert_eq!(json["sessions"], 0);
}

#[test]
fn environment_selects_level_and_flag_wins() {
    let home = tempfile::tempdir().unwrap();
    let debug = run(home.path(), &["scan"], &[("PROMPTSCOPE_DEBUG", "1")]);
    assert!(text(&debug.stderr).contains("DEBUG scan"));
    let quiet = run(
        home.path(),
        &["scan"],
        &[("PROMPTSCOPE_DEBUG", "1"), ("PROMPTSCOPE_LOG", "error")],
    );
    assert_eq!(text(&quiet.stderr), "");
    let flag = run(
        home.path(),
        &["scan", "--log-level", "debug"],
        &[("PROMPTSCOPE_LOG", "error")],
    );
    assert!(text(&flag.stderr).contains("DEBUG scan"));
}

#[test]
fn warn_records_the_error_branch_without_changing_the_error() {
    let home = tempfile::tempdir().unwrap();
    let plain = run(home.path(), &["report", "codex:nope", "--json"], &[]);
    let logged = run(
        home.path(),
        &["report", "codex:nope", "--json", "--log-level", "warn"],
        &[],
    );
    assert_eq!(plain.status.code(), Some(3));
    assert_eq!(logged.status.code(), Some(3));
    assert_eq!(plain.stdout, logged.stdout);
    let err = text(&logged.stderr);
    assert!(
        err.contains("WARN  report: session id not in the library scan: codex:nope"),
        "{err}"
    );
    assert!(err.contains("WARN  exit: code=3 kind=unavailable"), "{err}");
}

#[test]
fn log_file_gets_the_same_records_and_masks_secrets() {
    let home = tempfile::tempdir().unwrap();
    let file = home.path().join("logs/promptscope.log");
    let out = run(
        home.path(),
        &[
            "report",
            "codex:token=sk-abcdefgh12345678",
            "--debug",
            "--log-file",
            file.to_str().unwrap(),
        ],
        &[],
    );
    assert_eq!(out.status.code(), Some(3));
    let logged = std::fs::read_to_string(&file).unwrap();
    assert!(logged.contains("WARN  report:"), "{logged}");
    assert!(!logged.contains("sk-abcdefgh12345678"), "{logged}");
    assert!(
        !text(&out.stderr).contains("sk-abcdefgh12345678")
            || text(&out.stderr).contains("promptscope:")
    );
    let from_env = home.path().join("env.log");
    run(
        home.path(),
        &["scan"],
        &[
            ("PROMPTSCOPE_LOG", "debug"),
            ("PROMPTSCOPE_LOG_FILE", from_env.to_str().unwrap()),
        ],
    );
    assert!(std::fs::read_to_string(from_env)
        .unwrap()
        .contains("scan: done"));
}

#[test]
fn bad_level_is_a_usage_error_in_text_and_json() {
    let home = tempfile::tempdir().unwrap();
    let text_out = run(home.path(), &["scan", "--log-level", "loud"], &[]);
    assert_eq!(text_out.status.code(), Some(2));
    assert!(text(&text_out.stderr).contains("--log-level needs"));
    let json_out = run(home.path(), &["scan", "--json", "--log-level", "loud"], &[]);
    assert_eq!(json_out.status.code(), Some(2));
    let value: serde_json::Value = serde_json::from_slice(&json_out.stdout).unwrap();
    assert_eq!(value["error"]["exit"], 2);
    let env_out = run(home.path(), &["scan"], &[("PROMPTSCOPE_LOG", "loud")]);
    assert_eq!(env_out.status.code(), Some(2));
}
