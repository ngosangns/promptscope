//! The installed binary itself: argv, environment, exit codes, logging, the
//! updater hand-off and the live watch stream. Every home is a temp folder.

use serde_json::Value;
use std::io::{BufRead, BufReader};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use tempfile::TempDir;

fn bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_promptscope"))
}

fn home() -> TempDir {
    tempfile::tempdir().expect("temp home")
}

fn write_pi(home: &Path) {
    let path = home.join(".pi/agent/sessions/proj/p1.jsonl");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let rows = [
        serde_json::json!({"type": "session", "id": "p1", "timestamp": "2026-10-19T00:00:00Z", "cwd": "/work/pi"}),
        serde_json::json!({"type": "title", "title": "Binary test", "updatedAt": "2026-10-19T00:00:02Z"}),
        serde_json::json!({"type": "message", "timestamp": "2026-10-19T00:00:01Z", "message": {"role": "user", "content": [{"type": "text", "text": "zz-secret"}]}}),
    ];
    let text = rows
        .iter()
        .map(|row| serde_json::to_string(row).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(path, text).unwrap();
}

fn run(home: &Path, args: &[&str]) -> (i32, String, String) {
    let output = Command::new(bin())
        .args(args)
        .env("HOME", home)
        .env_remove("PROMPTSCOPE_LOG")
        .env_remove("PROMPTSCOPE_DEBUG")
        .env_remove("PROMPTSCOPE_LOG_FILE")
        .output()
        .expect("run promptscope");
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn object(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|error| panic!("not JSON ({error}): {text}"))
}

#[test]
fn argv_version_help_and_usage_errors() {
    let home = home();
    let (code, stdout, stderr) = run(home.path(), &["--version"]);
    assert_eq!(
        (code, stdout.as_str(), stderr.as_str()),
        (0, "promptscope 0.0.0-dev\n", "")
    );

    let (code, stdout, _) = run(home.path(), &["--help"]);
    assert_eq!(code, 0);
    assert!(stdout.starts_with("promptscope — measures the prompt"));

    let (code, _, stderr) = run(home.path(), &["nope"]);
    assert_eq!(code, 2);
    assert!(stderr.contains("promptscope: unknown command: nope"));

    let (code, stdout, stderr) = run(home.path(), &["version", "--nope"]);
    assert_eq!(code, 2);
    assert!(stdout.is_empty());
    assert!(stderr.contains("unknown flag: --nope"));

    let (code, stdout, stderr) = run(home.path(), &["--log-level", "loud", "scan", "--json"]);
    assert_eq!(code, 2);
    assert!(stderr.is_empty());
    let error = object(&stdout);
    assert_eq!(error["error"]["code"], "usage");
    assert!(error["error"]["message"]
        .as_str()
        .unwrap()
        .contains("--log-level needs off"));
}

#[test]
fn live_home_scan_logging_and_missing_home() {
    let home = home();
    write_pi(home.path());

    let (code, stdout, stderr) = run(home.path(), &["scan", "--json"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stderr.is_empty());
    let scan = object(&stdout);
    assert_eq!(scan["bySource"]["pi"], 1);
    assert!(scan["sessions"].as_i64().unwrap() >= 1);
    assert!(!scan["notes"].as_array().unwrap().is_empty());
    assert!(!stdout.contains("zz-secret"));

    let (code, listed, _) = run(home.path(), &["sessions", "list", "--source", "pi"]);
    assert_eq!(code, 0);
    assert!(listed.contains("Binary test"));

    // Debug flags and environment variables go to stderr and a file, never stdout.
    let log_file = home.path().join("logs/ps.log");
    let (code, stdout, stderr) = run(
        home.path(),
        &[
            "--debug",
            "--log-file",
            log_file.to_str().unwrap(),
            "scan",
            "--json",
        ],
    );
    assert_eq!(code, 0);
    let _ = object(&stdout);
    assert!(stderr.contains("DEBUG main:"), "{stderr}");
    assert!(stderr.contains("DEBUG scan:"), "{stderr}");
    assert!(!stderr.contains("zz-secret"));
    let on_disk = std::fs::read_to_string(&log_file).unwrap();
    assert!(on_disk.contains("DEBUG scan:"));
    let mode = std::fs::metadata(&log_file).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);

    let output = Command::new(bin())
        .args(["--debug", "scan", "--json"])
        .env("HOME", home.path())
        .env("PROMPTSCOPE_LOG", "debug")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&output.stderr).contains("DEBUG main:"));

    let output = Command::new(bin())
        .args(["scan", "--json"])
        .env("HOME", home.path())
        .env("PROMPTSCOPE_DEBUG", "1")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&output.stderr).contains("DEBUG main:"));

    let (code, stdout, stderr) = run(
        home.path(),
        &[
            "--log-level",
            "error",
            "--log-file",
            log_file.to_str().unwrap(),
            "scan",
            "--json",
        ],
    );
    assert_eq!(code, 0);
    assert!(stderr.is_empty(), "{stderr}");
    let _ = object(&stdout);

    // No HOME: the library roots sit under `/`, with no crash.
    let output = Command::new(bin())
        .args(["scan", "--json"])
        .env_remove("HOME")
        .env_remove("PROMPTSCOPE_LOG")
        .env_remove("PROMPTSCOPE_DEBUG")
        .env_remove("PROMPTSCOPE_LOG_FILE")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    let scan = object(&String::from_utf8_lossy(&output.stdout));
    assert!(!scan["notes"].as_array().unwrap().is_empty());
}

fn copy_binary(dest: &Path) -> PathBuf {
    std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
    std::fs::copy(bin(), dest).unwrap();
    std::fs::set_permissions(dest, std::fs::Permissions::from_mode(0o755)).unwrap();
    dest.to_path_buf()
}

fn sibling_updater(binary: &Path, body: &str) -> PathBuf {
    let updater = binary
        .parent()
        .unwrap()
        .join("promptscope-update-0.0.0-dev");
    std::fs::write(&updater, body).unwrap();
    std::fs::set_permissions(&updater, std::fs::Permissions::from_mode(0o755)).unwrap();
    updater
}

#[test]
fn update_hands_off_to_the_sibling_updater() {
    let home = home();
    let share = home.path().join(".local/share/promptscope/bin");
    let binary = copy_binary(&share.join("promptscope-0.0.0-dev"));
    sibling_updater(&binary, "#!/bin/sh\necho \"fake updater $@\"\nexit 7\n");
    let output = Command::new(&binary)
        .args(["update", "--check", "--json"])
        .env("HOME", home.path())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(7));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "fake updater update --check --json\n"
    );
    assert!(output.stderr.is_empty());

    // The symlink under ~/.local/bin resolves to the real sibling.
    let link = home.path().join(".local/bin/promptscope");
    std::fs::create_dir_all(link.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink("../share/promptscope/bin/promptscope-0.0.0-dev", &link).unwrap();
    let output = Command::new(&link)
        .args(["update", "--check"])
        .env("HOME", home.path())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(7));
    assert!(String::from_utf8_lossy(&output.stdout).contains("fake updater update --check"));

    // A signal death has no exit code; report 1.
    sibling_updater(&binary, "#!/bin/sh\nkill -9 $$\n");
    let output = Command::new(&binary)
        .args(["update"])
        .env("HOME", home.path())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));

    // Help for update stays in the CLI and never execs the updater.
    let output = Command::new(&binary)
        .args(["update", "--help"])
        .env("HOME", home.path())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&output.stdout).contains("promptscope update"));
}

#[test]
fn update_without_a_usable_updater_exits_one() {
    let home = home();
    let alone = copy_binary(&home.path().join("alone/promptscope-0.0.0-dev"));
    let output = Command::new(&alone)
        .args(["update", "--check"])
        .env("HOME", home.path())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("promptscope-update not found"), "{stderr}");
    assert!(output.stdout.is_empty());

    let broken = copy_binary(&home.path().join("broken/promptscope-0.0.0-dev"));
    sibling_updater(&broken, "#!/nonexistent/interpreter\n");
    let output = Command::new(&broken)
        .args(["update"])
        .env("HOME", home.path())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("could not run"), "{stderr}");
}

#[test]
fn watch_streams_a_snapshot_and_stops_when_stdin_closes() {
    let home = home();
    write_pi(home.path());
    let mut child = Command::new(bin())
        .args([
            "watch",
            "--interval",
            "250ms",
            "--since",
            "2026-01-01T00:00:00Z",
            "--json",
        ])
        .env("HOME", home.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn watch");
    let stdout = child.stdout.take().unwrap();
    let (sender, receiver) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        let mut line = String::new();
        let mut reader = BufReader::new(stdout);
        let result = reader.read_line(&mut line).map(|_| line);
        let _ = sender.send(result);
        // Drain until the process closes stdout.
        let mut rest = String::new();
        use std::io::Read;
        let mut reader = reader.into_inner();
        let _ = reader.read_to_string(&mut rest);
    });
    let first = match receiver.recv_timeout(Duration::from_secs(15)) {
        Ok(Ok(line)) => line,
        other => {
            let _ = child.kill();
            let _ = child.wait();
            panic!("no snapshot from watch: {other:?}");
        }
    };
    let snapshot = object(&first);
    assert_eq!(snapshot["type"], "snapshot");
    assert_eq!(snapshot["initial"], true);
    assert!(snapshot["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["id"] == "pi:p1"));

    drop(child.stdin.take());
    let deadline = Instant::now() + Duration::from_secs(15);
    let status = loop {
        if let Some(status) = child.try_wait().expect("try_wait") {
            break status;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("watch did not stop when stdin closed");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(status.code(), Some(0));
    let _ = reader.join();
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
extern "C" {
    fn openpty(
        master: *mut i32,
        slave: *mut i32,
        name: *mut i8,
        termios: *mut std::ffi::c_void,
        winsize: *mut std::ffi::c_void,
    ) -> i32;
    fn dup(fd: i32) -> i32;
    fn close(fd: i32) -> i32;
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
#[test]
fn window_notice_appears_once_on_a_terminal_in_the_installed_place() {
    use std::io::Read;
    use std::os::fd::FromRawFd;

    let run_pty = |home: &Path, binary: &Path| -> String {
        unsafe {
            let mut master = 0;
            let mut slave = 0;
            assert_eq!(
                openpty(
                    &mut master,
                    &mut slave,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                ),
                0
            );
            let mut master_file = std::fs::File::from_raw_fd(master);
            let reader = std::thread::spawn(move || {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 512];
                loop {
                    match master_file.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(read) => buf.extend_from_slice(&chunk[..read]),
                    }
                }
                String::from_utf8_lossy(&buf).into_owned()
            });
            let out_fd = dup(slave);
            let err_fd = dup(slave);
            let status = Command::new(binary)
                .args(["version"])
                .env("HOME", home)
                .stdin(Stdio::null())
                .stdout(Stdio::from_raw_fd(out_fd))
                .stderr(Stdio::from_raw_fd(err_fd))
                .status()
                .expect("spawn in pty");
            close(slave);
            let text = reader.join().expect("pty reader");
            assert!(status.success(), "binary failed in pty: {text}");
            text
        }
    };

    let dir = home();
    let share = dir.path().join(".local/share/promptscope/bin");
    let binary = copy_binary(&share.join("promptscope-0.0.0-dev"));
    let first = run_pty(dir.path(), &binary);
    assert!(
        first.contains("The Promptscope window app is not installed"),
        "{first}"
    );
    assert!(dir
        .path()
        .join(".local/share/promptscope/window-notice")
        .exists());
    let second = run_pty(dir.path(), &binary);
    assert!(!second.contains("window app is not installed"), "{second}");

    // With the app installed, nothing is said.
    let with_app = home();
    let share = with_app.path().join(".local/share/promptscope/bin");
    let with_app_binary = copy_binary(&share.join("promptscope-0.0.0-dev"));
    std::fs::create_dir_all(with_app.path().join("Applications/Promptscope.app")).unwrap();
    let output = run_pty(with_app.path(), &with_app_binary);
    assert!(!output.contains("window app is not installed"), "{output}");

    // Running outside the installed folder stays quiet.
    let outside = run_pty(home().path(), &bin());
    assert!(
        !outside.contains("window app is not installed"),
        "{outside}"
    );
}
