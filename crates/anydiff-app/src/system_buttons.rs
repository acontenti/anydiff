use objc2::MainThreadMarker;
use objc2::runtime::{AnyClass, NSObjectProtocol};
use objc2_app_kit::{NSApplication, NSWindow, NSWindowButton};

const BUTTONS: [NSWindowButton; 3] = [
    NSWindowButton::CloseButton,
    NSWindowButton::MiniaturizeButton,
    NSWindowButton::ZoomButton,
];

/// Puts the close, minimize and zoom buttons of macOS in the middle of a title bar with this
/// height, in points of the screen. Returns the width that they take from the left edge.
/// AppKit puts them back when the window changes its size, so call it for each frame.
pub fn place(height: f64) -> Option<f64> {
    let app = NSApplication::sharedApplication(MainThreadMarker::new()?);
    let windows = app.windows();
    // The other windows are dialogs of the system, as those that choose a file.
    let class = AnyClass::get(c"WinitWindow")?;
    let window = windows.iter().find(|window| window.isKindOfClass(class))?;
    place_in(&window, height)
}

fn place_in(window: &NSWindow, height: f64) -> Option<f64> {
    let buttons = [0, 1, 2].map(|i| window.standardWindowButton(BUTTONS[i]));
    let [Some(close), Some(minimize), Some(zoom)] = buttons else {
        return None;
    };
    // SAFETY: the views belong to the window, which lives longer than this function.
    let bar = unsafe { close.superview()?.superview()? };
    let mut frame = bar.frame();
    let top = window.frame().size.height - height;
    if frame.size.height != height || frame.origin.y != top {
        frame.size.height = height;
        frame.origin.y = top;
        bar.setFrame(frame);
    }
    for button in [&close, &minimize, &zoom] {
        let mut origin = button.frame().origin;
        let middle = ((height - button.frame().size.height) / 2.0).round();
        if origin.y != middle {
            origin.y = middle;
            button.setFrameOrigin(origin);
        }
    }
    let (first, last) = (close.frame(), zoom.frame());
    // The same margin at the right as at the left
    Some(last.origin.x + last.size.width + first.origin.x)
}
