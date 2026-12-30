use std::ffi::c_void;
use std::sync::{Mutex, OnceLock, PoisonError};

use eframe::{EventLoopBuilder, UserEvent};
use winit::platform::windows::EventLoopBuilderExtWindows;

/// Characters typed with Alt and the numeric keypad that egui has not received yet.
static TYPED: Mutex<String> = Mutex::new(String::new());
/// The context to wake up when a character arrives.
static CONTEXT: OnceLock<egui::Context> = OnceLock::new();

const WM_CHAR: u32 = 0x0102;
const WM_SYSKEYDOWN: u32 = 0x0104;
/// Scan code of the Alt key.
const ALT_SCAN_CODE: isize = 0x38;

/// The MSG structure of the Windows API.
#[repr(C)]
struct Message {
    window: *mut c_void,
    message: u32,
    wparam: usize,
    lparam: isize,
    time: u32,
    point: [i32; 2],
}

/// The character that Windows sends when Alt is released after a code on the numeric keypad.
/// It has the scan code of Alt. winit drops it because no key press goes with it.
fn alt_code(message: u32, wparam: usize, lparam: isize) -> Option<char> {
    if message != WM_CHAR || (lparam >> 16) & 0xff != ALT_SCAN_CODE {
        return None;
    }
    char::from_u32(wparam as u32).filter(|c| !c.is_control())
}

/// True for a press of the numeric keypad with Alt while Num Lock is off.
/// Windows reads it as a digit of a code, and winit as an arrow, Home, End or Page key.
fn is_code_digit(message: u32, wparam: usize, lparam: isize) -> bool {
    let alt = lparam & (1 << 29) != 0;
    // The arrows and the other keys outside the numeric keypad are extended keys.
    let extended = lparam & (1 << 24) != 0;
    message == WM_SYSKEYDOWN && alt && !extended && matches!(wparam, 0x0c | 0x21..=0x28 | 0x2d)
}

/// Collects the characters typed with Alt and the numeric keypad.
pub fn watch(builder: &mut EventLoopBuilder<UserEvent>) {
    unsafe extern "system" {
        fn TranslateMessage(message: *const Message) -> i32;
    }
    builder.with_msg_hook(|message| {
        let message = message.cast::<Message>();
        // SAFETY: winit passes a pointer to a valid MSG
        let (kind, wparam, lparam) =
            unsafe { ((*message).message, (*message).wparam, (*message).lparam) };
        if let Some(c) = alt_code(kind, wparam, lparam) {
            TYPED.lock().unwrap_or_else(PoisonError::into_inner).push(c);
            if let Some(ctx) = CONTEXT.get() {
                ctx.request_repaint();
            }
            return true;
        }
        if is_code_digit(kind, wparam, lparam) {
            // SAFETY: the pointer is valid, as above. Windows adds the digit to the code here.
            unsafe { TranslateMessage(message) };
            return true;
        }
        false
    });
}

/// Adds the collected characters to the input of a frame.
pub fn add_to(ctx: &egui::Context, input: &mut egui::RawInput) {
    CONTEXT.get_or_init(|| ctx.clone());
    let typed = std::mem::take(&mut *TYPED.lock().unwrap_or_else(PoisonError::into_inner));
    if !typed.is_empty() {
        input.events.push(egui::Event::Text(typed));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_character_of_the_alt_key_is_an_alt_code() {
        // Alt+96, as Windows sends it when Alt is released
        assert_eq!(alt_code(WM_CHAR, 0x60, 0xc038_0001), Some('`'));
        // The A key
        assert_eq!(alt_code(WM_CHAR, 0x61, 0x001e_0001), None);
        // The release of Alt
        assert_eq!(alt_code(0x0101, 0x12, 0xc038_0001), None);
        // Alt+13
        assert_eq!(alt_code(WM_CHAR, 0x0d, 0xc038_0001), None);
    }

    #[test]
    fn only_the_numeric_keypad_with_alt_gives_digits_of_a_code() {
        // Page Up on the numeric keypad, then the Page Up key
        assert!(is_code_digit(WM_SYSKEYDOWN, 0x21, 0x2049_0001));
        assert!(!is_code_digit(WM_SYSKEYDOWN, 0x21, 0x2149_0001));
        // Without Alt
        assert!(!is_code_digit(0x0100, 0x21, 0x0049_0001));
    }
}
