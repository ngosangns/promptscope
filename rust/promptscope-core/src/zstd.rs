use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Shells out to `zstd -dc`. The logs are annotated with `.zstd` (DSH) or
/// `.zst` (Codex), and both are single-frame streams.
pub struct ZstdCommand;

impl ZstdCommand {
    pub fn inflate(path: &Path, first_line_only: bool) -> Option<String> {
        let binary = Self::locate()?;
        let mut child = Command::new(binary)
            .arg("-dc")
            .arg("--")
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let mut stdout = child.stdout.take()?;
        let mut buffer: Vec<u8> = Vec::new();
        if first_line_only {
            // Listing needs the session row plus the first turn, which land in the first
            // frames. 256 KB covers that and stops before a long transcript.
            let mut chunk = [0u8; 16 * 1024];
            while buffer.len() < 256 * 1024 {
                match stdout.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(read) => buffer.extend_from_slice(&chunk[..read]),
                    Err(_) => break,
                }
            }
            let _ = child.kill();
            let _ = child.wait();
        } else {
            let mut chunk = [0u8; 64 * 1024];
            loop {
                match stdout.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(read) => buffer.extend_from_slice(&chunk[..read]),
                    Err(_) => {
                        let _ = child.kill();
                        let _ = child.wait();
                        return None;
                    }
                }
            }
            let status = child.wait().ok()?;
            if !status.success() {
                return None;
            }
        }
        if buffer.is_empty() {
            return None;
        }
        Some(String::from_utf8_lossy(&buffer).into_owned())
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
