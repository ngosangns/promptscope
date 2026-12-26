//! `promptscope … | head` closes the pipe before the output is written.

use std::process::{Command, Stdio};

#[test]
fn a_closed_output_pipe_is_not_a_crash() {
    let home = tempfile::tempdir().unwrap();
    for args in [&["api", "--json"][..], &["scan"], &["nonsense"]] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_promptscope"))
            .args(args)
            .env_clear()
            .env("HOME", home.path())
            .env("PATH", "/usr/bin:/bin")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("run promptscope");
        // Closed before the command has had time to write.
        drop(child.stdout.take());
        let done = child.wait_with_output().expect("wait");
        let errors = String::from_utf8_lossy(&done.stderr);
        assert!(!errors.contains("panicked"), "{args:?}: {errors}");
        assert!(
            matches!(done.status.code(), Some(0 | 2)),
            "{args:?}: {:?} {errors}",
            done.status
        );
    }
}
