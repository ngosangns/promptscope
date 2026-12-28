//! Settings the window and the tray share. A missing or unreadable file means
//! the defaults; a failed save is reported to the user but not retried.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

fn yes() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppSettings {
    /// Closing the window hides it to the tray instead of quitting.
    #[serde(default = "yes")]
    pub close_to_tray: bool,
    /// Drop workspace folders that are no longer on disk from the library.
    #[serde(default)]
    pub hide_missing_workspaces: bool,
    /// Use the theme file's light theme instead of the dark one.
    #[serde(default)]
    pub light: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            close_to_tray: true,
            hide_missing_workspaces: false,
            light: false,
        }
    }
}

impl AppSettings {
    pub fn load(path: &Path) -> Self {
        fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let text = serde_json::to_string_pretty(self).map_err(io::Error::other)?;
        fs::write(path, format!("{text}\n"))
    }

    /// `~/Library/Application Support/Promptscope/settings.json`.
    pub fn path() -> PathBuf {
        ns_ui::home_dir()
            .join("Library/Application Support")
            .join(data_dir())
            .join("settings.json")
    }
}

/// The installed app's version from its bundle's Info.plist. Outside an `.app`
/// bundle (or without the key) it is `dev`.
pub fn app_version() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|exe| version_from_exe(&exe))
        .unwrap_or_else(|| "dev".to_string())
}

fn version_from_exe(exe: &Path) -> Option<String> {
    let contents = exe.parent()?.parent()?;
    if contents.file_name()? != "Contents" {
        return None;
    }
    let plist = fs::read_to_string(contents.join("Info.plist")).ok()?;
    plist_value(&plist, "CFBundleShortVersionString")
}

fn plist_value(plist: &str, key: &str) -> Option<String> {
    let marker = format!("<key>{key}</key>");
    let (_, rest) = plist.split_once(&marker)?;
    let (_, after) = rest.split_once("<string>")?;
    let (value, _) = after.split_once("</string>")?;
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// The folder under Application Support. A Dev window keeps its own, so it
/// never rewrites the release app's files.
pub fn data_dir() -> &'static str {
    if ns_ui::is_dev_build() {
        "Promptscope Dev"
    } else {
        "Promptscope"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "promptscope-settings-{}-{name}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir.join("settings.json")
    }

    #[test]
    fn a_missing_file_keeps_the_defaults() {
        let path = temp("missing");
        assert_eq!(AppSettings::load(&path), AppSettings::default());
        assert!(AppSettings::default().close_to_tray);
        assert!(!AppSettings::default().hide_missing_workspaces);
    }

    #[test]
    fn a_saved_file_round_trips() {
        let path = temp("round-trip");
        let settings = AppSettings {
            close_to_tray: false,
            hide_missing_workspaces: true,
            light: true,
        };
        settings.save(&path).unwrap();
        assert_eq!(AppSettings::load(&path), settings);
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"closeToTray\": false"));
        assert!(text.contains("\"hideMissingWorkspaces\": true"));
    }

    #[test]
    fn an_older_file_keeps_missing_workspaces_visible() {
        let path = temp("older");
        fs::write(&path, "{ \"closeToTray\": false }\n").unwrap();
        let settings = AppSettings::load(&path);
        assert!(!settings.close_to_tray);
        assert!(!settings.hide_missing_workspaces);
        assert!(!settings.light);
    }

    #[test]
    fn app_version_reads_the_bundle_plist() {
        let dir = std::env::temp_dir().join(format!(
            "promptscope-version-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let macos = dir.join("Promptscope.app/Contents/MacOS");
        fs::create_dir_all(&macos).unwrap();
        let exe = macos.join("promptscope-gpui");
        fs::write(&exe, "").unwrap();
        fs::write(
            dir.join("Promptscope.app/Contents/Info.plist"),
            "<dict><key>CFBundleShortVersionString</key><string>1.2.3</string></dict>",
        )
        .unwrap();
        assert_eq!(version_from_exe(&exe).as_deref(), Some("1.2.3"));
        assert_eq!(version_from_exe(&dir).as_deref(), None);
        assert_eq!(
            plist_value(
                "<key>CFBundleShortVersionString</key><string>  </string>",
                "CFBundleShortVersionString"
            ),
            None
        );
        assert_eq!(
            plist_value(
                "<key>Other</key><string>1</string>",
                "CFBundleShortVersionString"
            ),
            None
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_broken_file_keeps_the_defaults() {
        let path = temp("broken");
        fs::write(&path, "not json").unwrap();
        assert_eq!(AppSettings::load(&path), AppSettings::default());
    }
}
