use crate::models::LibraryScan;
use crate::scanner::LibraryScanner;
use chrono::{DateTime, Utc};
use std::path::{Path, PathBuf};

/// Homes the scanner reads. Tests pass a fixture. The CLI uses `live`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LibraryRoots {
    pub grok: PathBuf,
    pub kiro: PathBuf,
    pub omp: PathBuf,
    pub pi: PathBuf,
    pub devin: PathBuf,
    pub dsh: PathBuf,
    pub claude: PathBuf,
    pub codex: PathBuf,
    pub cursor: PathBuf,
    pub qoder: PathBuf,
    pub qoder_ide: PathBuf,
}

impl LibraryRoots {
    pub fn live() -> Self {
        Self::under(&home_directory())
    }

    /// Every agent's folder under one home.
    pub fn under(home: &Path) -> Self {
        LibraryRoots {
            grok: home.join(".grok"),
            kiro: home.join(".kiro"),
            omp: home.join(".omp"),
            pi: home.join(".pi"),
            devin: home.join(".local/share/devin"),
            dsh: home.join(".dsh"),
            claude: home.join(".claude"),
            codex: home.join(".codex"),
            cursor: home.join(".cursor"),
            qoder: home.join(".qoder"),
            qoder_ide: home.join("Library/Application Support/com.qoder.app.stable"),
        }
    }

    pub fn scan(&self) -> LibraryScan {
        LibraryScanner::scan(self)
    }
}

/// Where commands read and write. `now` is the clock for `--since 7d`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PromptscopeEnvironment {
    pub roots: LibraryRoots,
    pub skill_directory: PathBuf,
    pub now: DateTime<Utc>,
}

impl PromptscopeEnvironment {
    pub fn new(roots: LibraryRoots, skill_directory: PathBuf) -> Self {
        PromptscopeEnvironment {
            roots,
            skill_directory,
            now: Utc::now(),
        }
    }

    pub fn live() -> Self {
        let home = home_directory();
        PromptscopeEnvironment {
            roots: LibraryRoots::live(),
            skill_directory: home.join(".agents/skills/promptscope"),
            now: Utc::now(),
        }
    }
}

pub fn home_directory() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"))
}
