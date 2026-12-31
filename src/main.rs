#![cfg_attr(windows, windows_subsystem = "windows")]

fn main() {
    if let Err(error) = parchment::app::run() {
        eprintln!("Parchment: {error:#}");
        #[cfg(windows)]
        if !std::env::args_os().any(|arg| arg == "--mcp" || arg == "--watch-reminders") {
            use windows_sys::{
                Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MessageBoxW},
                w,
            };
            let message: Vec<_> = format!("{error:#}").encode_utf16().chain([0]).collect();
            unsafe {
                MessageBoxW(
                    std::ptr::null_mut(),
                    message.as_ptr(),
                    w!("Parchment"),
                    MB_ICONERROR,
                )
            };
        }
        std::process::exit(1);
    }
}
