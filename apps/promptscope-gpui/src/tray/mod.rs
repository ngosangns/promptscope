//! The menu bar item. A left click toggles the live panel; a right click shows
//! a menu with the same sessions. The AppKit half is macOS only.

use std::sync::mpsc::Receiver;

use crate::live::LiveTarget;

#[derive(Clone, Debug)]
pub struct TrayRow {
    pub source: String,
    pub title: String,
    pub state: String,
    pub target: LiveTarget,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrayAction {
    TogglePopover,
    OpenApp,
    OpenSettings,
    OpenSession(LiveTarget),
    Quit,
}

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::Tray;

/// Creates the status item and the channel its clicks arrive on. Call this on
/// the main thread, before the first window.
pub fn install() -> (Option<Tray>, Option<Receiver<TrayAction>>) {
    #[cfg(target_os = "macos")]
    {
        macos::install()
    }
    #[cfg(not(target_os = "macos"))]
    {
        (None, None)
    }
}

/// A tray that draws nothing, so the crate still builds away from AppKit.
#[cfg(not(target_os = "macos"))]
pub struct Tray;

#[cfg(not(target_os = "macos"))]
impl Tray {
    #[cfg(feature = "devtools")]
    pub fn click(&self) -> Option<()> {
        None
    }

    /// Top-left corner for the popover just under the item.
    pub fn anchor(&self, _width: f32, _height: f32) -> Option<(f32, f32)> {
        None
    }

    pub fn update(
        &mut self,
        _title: &str,
        _warning: bool,
        _tooltip: &str,
        _header: String,
        _rows: Vec<TrayRow>,
    ) {
    }
}
