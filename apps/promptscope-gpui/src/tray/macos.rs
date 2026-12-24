//! The AppKit status item: an SF Symbol with the working count, a left click
//! for the popover, and a native menu on a right click.

use std::cell::RefCell;
use std::sync::mpsc::{self, Receiver, Sender};

use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol};
use objc2::{
    AllocAnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel,
};
use objc2_app_kit::{
    NSCellImagePosition, NSEventMask, NSEventType, NSImage, NSImageScaling, NSMenu, NSMenuItem,
    NSStatusBar, NSStatusBarButton, NSStatusItem, NSVariableStatusItemLength,
};
use objc2_foundation::{NSPoint, NSString};

use crate::tray::{TrayAction, TrayRow};
use crate::ui;

struct Ivars {
    sender: Sender<TrayAction>,
    /// What the menu header says; rebuilt from the latest snapshot.
    header: RefCell<String>,
    /// The rows the menu lists. Replaced on every snapshot.
    rows: RefCell<Vec<TrayRow>>,
    /// The rows the open menu was built from, so a tag still names the
    /// session the user saw even when a snapshot lands while it is open.
    menu_rows: RefCell<Vec<TrayRow>>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "PromptscopeTrayTarget"]
    #[ivars = Ivars]
    struct TrayTarget;

    unsafe impl NSObjectProtocol for TrayTarget {}

    impl TrayTarget {
        #[unsafe(method(statusClicked:))]
        fn status_clicked(&self, sender: &NSStatusBarButton) {
            let left = MainThreadMarker::new()
                .and_then(|mtm| objc2_app_kit::NSApplication::sharedApplication(mtm).currentEvent())
                .is_none_or(|event| event.r#type() != NSEventType::RightMouseUp);
            if left {
                let _ = self.ivars().sender.send(TrayAction::TogglePopover);
            } else {
                self.pop_menu(sender);
            }
        }

        #[unsafe(method(menuAction:))]
        fn menu_action(&self, sender: &NSMenuItem) {
            let action = match sender.tag() {
                -1 => TrayAction::OpenApp,
                -2 => TrayAction::OpenSettings,
                -3 => TrayAction::Quit,
                index if index >= 0 => {
                    match self.ivars().menu_rows.borrow().get(index as usize) {
                        Some(row) => TrayAction::OpenSession(row.target.clone()),
                        None => return,
                    }
                }
                _ => return,
            };
            let _ = self.ivars().sender.send(action);
        }
    }
);

impl TrayTarget {
    fn new(sender: Sender<TrayAction>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(Ivars {
            sender,
            header: RefCell::new(String::new()),
            rows: RefCell::new(Vec::new()),
            menu_rows: RefCell::new(Vec::new()),
        });
        unsafe { msg_send![super(this), init] }
    }

    fn pop_menu(&self, button: &NSStatusBarButton) {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let menu = NSMenu::new(mtm);
        menu.setAutoenablesItems(false);

        let header = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &NSString::from_str(&self.ivars().header.borrow()),
                None,
                &NSString::from_str(""),
            )
        };
        header.setEnabled(false);
        menu.addItem(&header);

        let rows: Vec<TrayRow> = self.ivars().rows.borrow().clone();
        for (index, row) in rows.iter().enumerate() {
            let title = format!("{} · {}", row.state, row.title);
            let item = unsafe {
                NSMenuItem::initWithTitle_action_keyEquivalent(
                    NSMenuItem::alloc(mtm),
                    &NSString::from_str(&ui::clip(&title, 64)),
                    Some(sel!(menuAction:)),
                    &NSString::from_str(""),
                )
            };
            item.setTag(index as isize);
            let hint = format!("{} · {}", row.source, row.target.cwd);
            item.setToolTip(Some(&NSString::from_str(&hint)));
            if let Some(image) = state_image(&row.state) {
                item.setImage(Some(&image));
            }
            unsafe { item.setTarget(Some(&**self)) };
            menu.addItem(&item);
        }
        *self.ivars().menu_rows.borrow_mut() = rows;

        menu.addItem(&NSMenuItem::separatorItem(mtm));
        menu.addItem(&self.action_item("Open Promptscope", -1, mtm));
        menu.addItem(&self.action_item("Settings…", -2, mtm));
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        menu.addItem(&self.action_item("Quit Promptscope", -3, mtm));

        menu.popUpMenuPositioningItem_atLocation_inView(None, NSPoint::new(0., 0.), Some(button));
    }

    fn action_item(&self, title: &str, tag: isize, mtm: MainThreadMarker) -> Retained<NSMenuItem> {
        let item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &NSString::from_str(title),
                Some(sel!(menuAction:)),
                &NSString::from_str(""),
            )
        };
        item.setTag(tag);
        unsafe { item.setTarget(Some(&**self)) };
        item
    }
}

pub struct Tray {
    item: Retained<NSStatusItem>,
    delegate: Retained<TrayTarget>,
}

impl Tray {
    /// Top-left corner in GPUI points for a popover just under the item.
    pub fn anchor(&self, width: f32, height: f32) -> Option<(f32, f32)> {
        let mtm = MainThreadMarker::new()?;
        let button = self.item.button(mtm)?;
        let window = button.window()?;
        let rect = window.convertRectToScreen(button.bounds());
        let frame = objc2_app_kit::NSScreen::mainScreen(mtm)?.frame();

        let width = width as f64;
        let height = height as f64;
        let left = frame.origin.x + 8.;
        let right = (frame.origin.x + frame.size.width - width - 8.).max(left);
        let x = (rect.origin.x + rect.size.width / 2. - width / 2.).clamp(left, right);
        // Cocoa counts up from the bottom of the display; GPUI counts down.
        let below = frame.size.height - rect.origin.y + 5.;
        let y = below.min(frame.size.height - height - 8.).max(8.);
        Some((x as f32, y as f32))
    }

    /// What a left click does, without the pointer.
    #[cfg(feature = "devtools")]
    pub fn click(&self) -> Option<()> {
        let button = self.item.button(MainThreadMarker::new()?)?;
        // SAFETY: the button's action takes the button itself.
        unsafe { button.performClick(None) };
        Some(())
    }

    pub fn update(
        &mut self,
        title: &str,
        warning: bool,
        tooltip: &str,
        header: String,
        rows: Vec<TrayRow>,
    ) {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let Some(button) = self.item.button(mtm) else {
            return;
        };
        let symbol = if warning {
            "exclamationmark.triangle.fill"
        } else {
            "chart.bar.xaxis"
        };
        if let Some(image) = symbol_image(symbol) {
            button.setImage(Some(&image));
            button.setImagePosition(NSCellImagePosition::ImageLeading);
            button.setImageScaling(NSImageScaling::ScaleProportionallyDown);
        }
        button.setTitle(&NSString::from_str(title));
        button.setToolTip(Some(&NSString::from_str(tooltip)));
        *self.delegate.ivars().header.borrow_mut() = header;
        *self.delegate.ivars().rows.borrow_mut() = rows;
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        if let Some(button) = self.item.button(mtm) {
            unsafe { button.setTarget(None) };
        }
        if let Some(bar) = self.item.statusBar() {
            bar.removeStatusItem(&self.item);
        }
    }
}

/// Creates the item. The caller keeps the returned `Tray` alive; dropping it
/// removes the icon.
pub fn install() -> (Option<Tray>, Option<Receiver<TrayAction>>) {
    let Some(mtm) = MainThreadMarker::new() else {
        return (None, None);
    };
    let (sender, receiver) = mpsc::channel();
    let delegate = TrayTarget::new(sender);
    let bar = NSStatusBar::systemStatusBar();
    let item = bar.statusItemWithLength(NSVariableStatusItemLength);
    let Some(button) = item.button(mtm) else {
        bar.removeStatusItem(&item);
        return (None, None);
    };
    unsafe {
        button.setTarget(Some(&**delegate));
        button.setAction(Some(sel!(statusClicked:)));
    }
    button.sendActionOn(NSEventMask::LeftMouseUp | NSEventMask::RightMouseUp);
    if let Some(image) = symbol_image("chart.bar.xaxis") {
        button.setImage(Some(&image));
        button.setImagePosition(NSCellImagePosition::ImageLeading);
        button.setImageScaling(NSImageScaling::ScaleProportionallyDown);
    }
    button.setTitle(&NSString::from_str(""));
    button.setToolTip(Some(&NSString::from_str("Promptscope · starting")));
    (Some(Tray { item, delegate }), Some(receiver))
}

fn symbol_image(name: &str) -> Option<Retained<NSImage>> {
    let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
        &NSString::from_str(name),
        None,
    )?;
    image.setTemplate(true);
    Some(image)
}

fn state_image(state: &str) -> Option<Retained<NSImage>> {
    let symbol = match state {
        "error" => "exclamationmark.circle.fill",
        "stalled" => "pause.circle.fill",
        "working" => "play.circle.fill",
        "waiting" => "hourglass",
        "starting" => "sparkles",
        _ => return None,
    };
    symbol_image(symbol)
}
