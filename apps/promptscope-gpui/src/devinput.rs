//! Dev builds only: input made inside this process, for checking what a
//! screenshot cannot. Nothing here moves the real pointer or sends an OS event.

use gpui::{
    AnyWindowHandle, App, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Pixels, PlatformInput, Point, ScrollDelta, ScrollEvent, TouchPhase, point, px,
};
use serde_json::Value;

/// Steps a drag takes between its ends.
const DRAG_STEPS: u16 = 8;

/// The events for `{"kind":"click","x":10,"y":20}`; also `move`, `drag` (with
/// `to_x`, `to_y`) and `wheel` (with `dy`, and `cmd` for a modified wheel).
fn events(args: &Value) -> Result<Vec<PlatformInput>, String> {
    let number = |key: &str| args.get(key).and_then(Value::as_f64).map(|n| n as f32);
    let at = |x: &str, y: &str| -> Result<Point<Pixels>, String> {
        match (number(x), number(y)) {
            (Some(x), Some(y)) => Ok(point(px(x), px(y))),
            _ => Err(format!("{x} and {y} are required")),
        }
    };
    let from = at("x", "y")?;
    let modifiers = Modifiers {
        platform: args.get("cmd").and_then(Value::as_bool).unwrap_or(false),
        ..Default::default()
    };
    let moved = |position, pressed_button| {
        PlatformInput::MouseMove(MouseMoveEvent {
            position,
            pressed_button,
            modifiers,
        })
    };
    let down = PlatformInput::MouseDown(MouseDownEvent {
        button: MouseButton::Left,
        position: from,
        modifiers,
        click_count: 1,
        first_mouse: false,
    });
    let up = |position| {
        PlatformInput::MouseUp(MouseUpEvent {
            button: MouseButton::Left,
            position,
            modifiers,
            click_count: 1,
        })
    };
    Ok(match args.get("kind").and_then(Value::as_str) {
        Some("move") => vec![moved(from, None)],
        Some("click") => vec![moved(from, None), down, up(from)],
        Some("drag") => {
            let to = at("to_x", "to_y")?;
            let mut events = vec![moved(from, None), down];
            for step in 1..=DRAG_STEPS {
                let share = f32::from(step) / f32::from(DRAG_STEPS);
                let position = from + (to - from) * share;
                events.push(moved(position, Some(MouseButton::Left)));
            }
            events.push(up(to));
            events
        }
        Some("wheel") => vec![
            moved(from, None),
            PlatformInput::Scroll(ScrollEvent {
                position: from,
                delta: ScrollDelta::Pixels(point(
                    px(0.),
                    px(number("dy").ok_or("dy is required")?),
                )),
                modifiers,
                touch_phase: TouchPhase::Moved,
                source: Default::default(),
            }),
        ],
        _ => return Err("kind is move, click, drag, or wheel".into()),
    })
}

/// Sends the events to `handle`, drawing a frame before each so it lands on
/// what the one before changed.
pub(crate) fn mouse(handle: AnyWindowHandle, args: &Value, cx: &mut App) -> Result<(), String> {
    let events = events(args)?;
    // Deferred: the command runs inside the view the events will reach.
    cx.defer(move |cx| {
        let _ = handle.update(cx, |_, window, cx| {
            for event in events {
                window.draw(cx).clear(cx);
                window.dispatch_event(event, cx);
            }
        });
    });
    Ok(())
}

/// Presses the main window's close button, on the next turn of the run loop.
#[cfg(target_os = "macos")]
pub(crate) fn close_button() -> Result<(), String> {
    use objc2::runtime::AnyObject;
    use objc2::{MainThreadMarker, msg_send, sel};
    use objc2_app_kit::NSApplication;

    let mtm = MainThreadMarker::new().ok_or("not on the main thread")?;
    let window = NSApplication::sharedApplication(mtm)
        .windows()
        .iter()
        .find(|window| window.isVisible() && window.title().to_string().contains("Promptscope"))
        .ok_or("no visible main window")?;
    let nothing: *const AnyObject = std::ptr::null();
    // SAFETY: `performClose:` takes a sender, which may be nil.
    unsafe {
        let _: () = msg_send![
            &*window,
            performSelector: sel!(performClose:),
            withObject: nothing,
            afterDelay: 0.0f64
        ];
    }
    Ok(())
}

/// Makes the main window key while the popover is key, which is what a click
/// outside the popover does to it. Fails when the popover is not key.
#[cfg(target_os = "macos")]
pub(crate) fn blur_popover() -> Result<(), String> {
    use objc2::runtime::AnyObject;
    use objc2::{MainThreadMarker, msg_send, sel};
    use objc2_app_kit::NSApplication;

    let mtm = MainThreadMarker::new().ok_or("not on the main thread")?;
    let windows = NSApplication::sharedApplication(mtm).windows();
    let visible = || windows.iter().filter(|window| window.isVisible());
    let main = visible()
        .find(|window| window.title().to_string().contains("Promptscope"))
        .ok_or("no visible main window")?;
    if !visible().any(|window| window.isKeyWindow() && window != main) {
        return Err("the popover is not the key window".into());
    }
    let nothing: *const AnyObject = std::ptr::null();
    // SAFETY: `makeKeyWindow` takes no argument, so the object is ignored.
    unsafe {
        let _: () = msg_send![
            &*main,
            performSelector: sel!(makeKeyWindow),
            withObject: nothing,
            afterDelay: 0.0f64
        ];
    }
    Ok(())
}
