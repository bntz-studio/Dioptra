#![windows_subsystem = "windows"]

use std::path::PathBuf;

use dioptra::{install, instance, shell, text, window};
use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_ICONINFORMATION, MESSAGEBOX_STYLE, MessageBoxW};
use windows::core::{HSTRING, w};

fn say(message: &str, icon: MESSAGEBOX_STYLE) {
    // SAFETY: cadenas válidas durante la llamada.
    unsafe { MessageBoxW(None, &HSTRING::from(message), w!("Dioptra"), icon) };
}

fn report(result: std::io::Result<()>, done: &str, failed: &str) -> bool {
    match &result {
        Ok(()) => say(done, MB_ICONINFORMATION),
        Err(e) => say(&format!("{failed}: {e}"), MB_ICONERROR),
    }
    result.is_ok()
}

fn main() -> windows::core::Result<()> {
    let mut args = std::env::args_os().skip(1).peekable();
    if args.next_if(|a| a == "--install").is_some() {
        if report(install::install(), text::INSTALLED, text::INSTALL_FAILED) {
            shell::open_default_apps()?;
        }
        return Ok(());
    }
    if args.next_if(|a| a == "--uninstall").is_some() {
        report(install::uninstall(), text::REMOVED, text::REMOVE_FAILED);
        return Ok(());
    }
    let bench = args.next_if(|a| a == "--bench").is_some();
    // Otro visor ya abierto puede tener otra carpeta de trabajo.
    let file = args.next().map(|f| std::path::absolute(&f).unwrap_or(PathBuf::from(f)));
    if !bench && instance::hand_over(file.as_deref()) {
        return Ok(());
    }
    window::run(file, bench)
}
