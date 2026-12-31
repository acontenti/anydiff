use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use eframe::egui;
use objc2::ffi::class_addMethod;
use objc2::runtime::{AnyObject, Imp, Sel};
use objc2::{MainThreadMarker, sel};
use objc2_app_kit::{NSApplication, NSApplicationTerminateReply};

static CONTEXT: OnceLock<egui::Context> = OnceLock::new();
static AT_ONCE: AtomicBool = AtomicBool::new(false);

type ShouldTerminate =
    unsafe extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject) -> NSApplicationTerminateReply;

/// Answers macOS when it asks if the application can quit, from the menu, the Dock or a log-off.
/// The delegate of winit does not answer, and macOS quits then.
/// Call it when the event loop runs.
pub fn watch(ctx: &egui::Context) {
    let mtm = MainThreadMarker::new().expect("the window is on the main thread");
    let Some(delegate) = NSApplication::sharedApplication(mtm).delegate() else {
        return;
    };
    if CONTEXT.set(ctx.clone()).is_err() {
        return;
    }
    let object: &AnyObject = (*delegate).as_ref();
    let class = std::ptr::from_ref(object.class()).cast_mut();
    // SAFETY: the function has the arguments and the result of `applicationShouldTerminate:`,
    // which the type string describes: NSUInteger, self, the selector and an object.
    unsafe {
        let method = std::mem::transmute::<ShouldTerminate, Imp>(should_terminate);
        class_addMethod(
            class,
            sel!(applicationShouldTerminate:),
            method,
            c"Q@:@".as_ptr(),
        );
    }
}

/// Lets macOS quit at once, if nothing has to happen before.
pub fn set_at_once(at_once: bool) {
    AT_ONCE.store(at_once, Ordering::Relaxed);
}

/// Closes the window in the place of the application, so that it asks its questions first.
unsafe extern "C-unwind" fn should_terminate(
    _delegate: &AnyObject,
    _selector: Sel,
    _application: *mut AnyObject,
) -> NSApplicationTerminateReply {
    if AT_ONCE.load(Ordering::Relaxed) {
        return NSApplicationTerminateReply::TerminateNow;
    }
    if let Some(ctx) = CONTEXT.get() {
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        ctx.request_repaint();
    }
    NSApplicationTerminateReply::TerminateCancel
}
