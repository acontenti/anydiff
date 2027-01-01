#![windows_subsystem = "windows"]
//! Starts the `anydiff` of the same folder with the same arguments. Windows opens a console for
//! `anydiff.exe` before 11 24H2, and never for this program.

#[cfg(windows)]
fn main() {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};

    unsafe extern "system" {
        fn AllowSetForegroundWindow(process_id: u32) -> i32;
    }
    const ANY_PROCESS: u32 = u32::MAX;
    const DETACHED_PROCESS: u32 = 0x0000_0008;

    // The window of anydiff comes to the front as if Explorer had started it.
    // SAFETY: AllowSetForegroundWindow takes any process id and has no other preconditions.
    unsafe {
        AllowSetForegroundWindow(ANY_PROCESS);
    }
    // It waits until the window closes, for its errors and its exit code.
    let output = std::env::current_exe().and_then(|program| {
        Command::new(program.with_file_name("anydiff.exe"))
            .arg("--window-process")
            .args(std::env::args_os().skip(1))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .creation_flags(DETACHED_PROCESS)
            .spawn()?
            .wait_with_output()
    });
    let code = match output {
        Ok(output) => {
            let code = output.status.code().unwrap_or(2);
            let error = String::from_utf8_lossy(&output.stderr);
            if code == 2 && !error.trim().is_empty() {
                show_error(error.trim());
            }
            code
        }
        Err(error) => {
            show_error(&format!(
                "Cannot start anydiff.exe from the same folder: {error}"
            ));
            2
        }
    };
    std::process::exit(code);
}

#[cfg(windows)]
fn show_error(text: &str) {
    use std::ffi::c_void;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn MessageBoxW(owner: *mut c_void, text: *const u16, title: *const u16, kind: u32) -> i32;
    }
    const ICON_ERROR: u32 = 0x10;
    let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (text, title) = (wide(text), wide("anydiff"));
    // SAFETY: both texts end with a zero and live until the call returns.
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            title.as_ptr(),
            ICON_ERROR,
        );
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("anydiffw is for Windows. Use anydiff.");
    std::process::exit(2);
}
