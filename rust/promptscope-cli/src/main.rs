use promptscope_core::{
    log, log_debug, log_error, log_info, run_watch, Action, LogConfig, PromptscopeDispatch,
    PromptscopeEnvironment,
};
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// `task release:build` stamps PROMPTSCOPE_RELEASE_VERSION from VERSION.
const RELEASE_VERSION: &str = match option_env!("PROMPTSCOPE_RELEASE_VERSION") {
    Some(version) => version,
    None => "0.0.0-dev",
};

fn main() {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let env = |key: &str| std::env::var(key).ok();
    let arguments = match LogConfig::resolve(&raw, &env) {
        Ok((config, rest)) => {
            log::init(&config);
            log_debug!(
                "main",
                "promptscope {RELEASE_VERSION} level={} (from {}) file={} args={}",
                config.level.label(),
                config.source,
                config
                    .file
                    .as_ref()
                    .map_or("none".to_string(), |p| p.display().to_string()),
                rest.join(" ")
            );
            rest
        }
        Err(message) => {
            let json = raw.iter().any(|arg| arg == "--json");
            let Action::Exit {
                code,
                stdout,
                stderr,
            } = PromptscopeDispatch::usage(&message, "run: promptscope --help", json)
            else {
                unreachable!("usage is an exit action")
            };
            emit(&stdout, &stderr);
            std::process::exit(code);
        }
    };
    if arguments.first().map(String::as_str) != Some("update") {
        window_notice();
    }
    let started = std::time::Instant::now();
    let environment = PromptscopeEnvironment::live();
    match PromptscopeDispatch::dispatch(&arguments, RELEASE_VERSION, &environment) {
        Action::Exit {
            code,
            stdout,
            stderr,
        } => {
            emit(&stdout, &stderr);
            log_debug!(
                "main",
                "exit code={code} stdout_bytes={} elapsed_ms={}",
                stdout.len(),
                started.elapsed().as_millis()
            );
            std::process::exit(code);
        }
        Action::Update(args) => run_update(&args),
        Action::Watch(options) => {
            let stdout = std::io::stdout();
            let mut out = stdout.lock();
            let code = run_watch(&options, &mut out);
            let _ = out.flush();
            log_debug!("main", "exit code={code}");
            std::process::exit(code);
        }
    }
}

/// `print!` panics when the reader has gone, as in `promptscope … | head`.
/// There is nobody left to tell, so the exit code stays the command's own.
fn emit(stdout: &str, stderr: &str) {
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(stdout.as_bytes()).and_then(|()| out.flush());
    let _ = std::io::stderr().write_all(stderr.as_bytes());
}

const WINDOW_NOTICE: &str = "The Promptscope window app is not installed. To add it: curl -fsSL https://raw.githubusercontent.com/ngosangns/promptscope/main/install.sh | bash";

/// Says once, in a terminal, how to add the window app. It covers the users
/// whose older updater replaced the command and could not say so.
fn window_notice() {
    if !cfg!(all(target_os = "macos", target_arch = "aarch64")) || !std::io::stderr().is_terminal()
    {
        return;
    }
    let (Ok(exe), Some(home)) = (std::env::current_exe(), std::env::var_os("HOME")) else {
        return;
    };
    if let Some(notice) = window_notice_text(&exe, Path::new(&home)) {
        eprintln!("{notice}");
    }
}

/// The notice text the first time an installed copy runs without the app; None
/// when the binary is elsewhere, the app exists, or the marker already exists.
fn window_notice_text(exe: &Path, home: &Path) -> Option<&'static str> {
    let share = home.join(".local/share/promptscope");
    let installed = matches!(
        (exe.canonicalize(), share.join("bin").canonicalize()),
        (Ok(exe), Ok(bin)) if exe.starts_with(&bin)
    );
    if !installed || home.join("Applications/Promptscope.app").exists() {
        return None;
    }
    let marker = share.join("window-notice");
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(marker)
        .ok()?;
    Some(WINDOW_NOTICE)
}

/// `promptscope update` is the Go updater installed beside this binary. A
/// running binary cannot replace its own inode, so the updater does the swap.
fn run_update(args: &[String]) -> ! {
    let executable = current_executable();
    let Some(updater) = updater_locator(&executable) else {
        let searched = searched_path(&executable);
        log_error!("update", "updater not found at {}", searched.display());
        eprintln!(
            "promptscope update: promptscope-update not found next to this binary (searched {}). Install with task cli:install or a release build.",
            searched.display()
        );
        std::process::exit(1);
    };
    log_info!(
        "update",
        "exec {} update {}",
        updater.display(),
        args.join(" ")
    );
    let status = Command::new(&updater)
        .arg("update")
        .args(args)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status();
    match status {
        Ok(status) => {
            log_debug!("update", "updater status={status}");
            std::process::exit(status.code().unwrap_or(1))
        }
        Err(error) => {
            log_error!("update", "spawn failed: {error}");
            eprintln!(
                "promptscope update: could not run {}: {error}",
                updater.display()
            );
            std::process::exit(1);
        }
    }
}

fn current_executable() -> PathBuf {
    std::env::current_exe()
        .ok()
        .or_else(|| std::env::args_os().next().map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("promptscope"))
}

fn updater_locator(executable: &Path) -> Option<PathBuf> {
    let sibling = searched_path(executable);
    is_executable(&sibling).then_some(sibling)
}

/// The shell may have run a symlink such as `~/.local/bin/promptscope`, whose
/// relative target lives under `share/promptscope/bin`. Resolve first.
fn searched_path(executable: &Path) -> PathBuf {
    let resolved = std::fs::canonicalize(executable).unwrap_or_else(|_| executable.to_path_buf());
    resolved
        .parent()
        .map(|parent| parent.join(format!("promptscope-update-{RELEASE_VERSION}")))
        .unwrap_or_else(|| PathBuf::from(format!("promptscope-update-{RELEASE_VERSION}")))
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .map(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    path.is_file()
}

#[cfg(test)]
mod window_notice_tests {
    use super::*;

    #[test]
    fn the_notice_is_shown_once_for_an_installed_copy_without_the_app() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let bin = home.join(".local/share/promptscope/bin");
        std::fs::create_dir_all(&bin).unwrap();
        let exe = bin.join("promptscope-0.0.0-dev");
        std::fs::write(&exe, "binary").unwrap();
        assert_eq!(window_notice_text(&exe, home), Some(WINDOW_NOTICE));
        assert!(home.join(".local/share/promptscope/window-notice").exists());
        assert_eq!(window_notice_text(&exe, home), None);

        // Another binary outside the install folder is left alone.
        let other = home.join("elsewhere/promptscope");
        std::fs::create_dir_all(other.parent().unwrap()).unwrap();
        std::fs::write(&other, "binary").unwrap();
        assert_eq!(window_notice_text(&other, home), None);

        // A missing binary and a missing home are both quiet.
        assert_eq!(window_notice_text(&home.join("missing"), home), None);
        assert_eq!(window_notice_text(&exe, &home.join("no-home")), None);

        // With the app installed there is nothing to say, even on first run.
        let with_app = tempfile::tempdir().unwrap();
        let app_bin = with_app.path().join(".local/share/promptscope/bin");
        std::fs::create_dir_all(&app_bin).unwrap();
        let app_exe = app_bin.join("promptscope-0.0.0-dev");
        std::fs::write(&app_exe, "binary").unwrap();
        std::fs::create_dir_all(with_app.path().join("Applications/Promptscope.app")).unwrap();
        assert_eq!(window_notice_text(&app_exe, with_app.path()), None);
    }

    #[test]
    fn window_notice_is_quiet_when_stderr_is_not_a_terminal() {
        window_notice();
    }
}
