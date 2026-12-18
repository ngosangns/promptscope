use promptscope_core::{
    log, log_debug, log_error, log_info, run_watch, Action, LogConfig, PromptscopeDispatch,
    PromptscopeEnvironment,
};
use std::io::Write;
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
            print!("{stdout}");
            eprint!("{stderr}");
            std::process::exit(code);
        }
    };
    let started = std::time::Instant::now();
    let environment = PromptscopeEnvironment::live();
    match PromptscopeDispatch::dispatch(&arguments, RELEASE_VERSION, &environment) {
        Action::Exit {
            code,
            stdout,
            stderr,
        } => {
            if !stdout.is_empty() {
                print!("{stdout}");
            }
            if !stderr.is_empty() {
                eprint!("{stderr}");
            }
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
