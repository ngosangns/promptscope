use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The text of a log, and whether all of it is there.
pub struct LogText {
    pub text: String,
    /// The log goes on past the cap.
    pub truncated: bool,
    /// The compressed data stops in the middle.
    pub partial: bool,
}

impl LogText {
    pub fn notes(&self, cap: i64) -> Vec<String> {
        let mut notes = Vec::new();
        if self.truncated {
            notes.push(format!(
                "The log is longer than {} MB and was not read in full.",
                cap / 1024 / 1024
            ));
        }
        if self.partial {
            notes.push(
                "The compressed log ends in the middle: it is still being written, or damaged. Only the finished part is counted."
                    .to_string(),
            );
        }
        notes
    }
}

/// Shells out to `zstd -dc`. The logs are annotated with `.zstd` (DSH) or
/// `.zst` (Codex), and both are single-frame streams.
pub struct ZstdCommand;

impl ZstdCommand {
    /// At most `cap` bytes of text, ending on a whole line when it is cut. None
    /// when nothing can be read.
    pub fn inflate(path: &Path, cap: i64) -> Option<LogText> {
        let cap = cap.max(0) as u64;
        let mut child = Command::new(Self::locate()?)
            .arg("-dc")
            .arg("--")
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let mut buffer: Vec<u8> = Vec::new();
        // One byte more than the cap tells a longer log from one that fits.
        let read = child.stdout.take()?.take(cap + 1).read_to_end(&mut buffer);
        let truncated = buffer.len() as u64 > cap;
        if truncated || read.is_err() {
            let _ = child.kill();
        }
        let whole = child.wait().is_ok_and(|status| status.success());
        let partial = !truncated && !whole;
        if truncated || partial {
            buffer.truncate(buffer.len().min(cap as usize));
            let end = buffer.iter().rposition(|byte| *byte == b'\n');
            buffer.truncate(end.map_or(0, |at| at + 1));
        }
        if buffer.is_empty() {
            return None;
        }
        Some(LogText {
            text: String::from_utf8_lossy(&buffer).into_owned(),
            truncated,
            partial,
        })
    }

    fn locate() -> Option<PathBuf> {
        if let Some(found) = which("zstd") {
            return Some(found);
        }
        for candidate in ["/opt/homebrew/bin/zstd", "/usr/local/bin/zstd"] {
            let path = PathBuf::from(candidate);
            if is_executable(&path) {
                return Some(path);
            }
        }
        None
    }
}

fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join(name);
        if is_executable(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path)
            .map(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}
