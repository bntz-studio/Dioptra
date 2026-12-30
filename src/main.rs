#![windows_subsystem = "windows"]

use std::path::PathBuf;

use dioptra::store::{Store, data_dir};
use dioptra::{install, shell, text, window};
use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_ICONINFORMATION, MESSAGEBOX_STYLE, MessageBoxW};
use windows::core::{HSTRING, w};

fn say(message: &str, icon: MESSAGEBOX_STYLE) {
    // SAFETY: cadenas válidas durante la llamada.
    unsafe { MessageBoxW(None, &HSTRING::from(message), w!("Dioptra"), icon) };
}

fn report(action: fn() -> std::io::Result<()>, done: &str, failed: &str) -> bool {
    let language = data_dir().map(|d| Store::load(d.join("dioptra.json")).language());
    text::set_language(language.unwrap_or_else(text::Language::of_windows));
    let result = action();
    match &result {
        Ok(()) => say(text::tr(done), MB_ICONINFORMATION),
        Err(e) => say(&format!("{}: {e}", text::tr(failed)), MB_ICONERROR),
    }
    result.is_ok()
}

fn main() -> windows::core::Result<()> {
    let mut args = std::env::args_os().skip(1).peekable();
    let installer = args.peek().is_none() && std::env::current_exe().is_ok_and(|e| install::is_installer(&e));
    if installer || args.next_if(|a| a == "--install").is_some() {
        if report(install::install, text::INSTALLED, text::INSTALL_FAILED) {
            shell::open_default_apps()?;
        }
        return Ok(());
    }
    if args.next_if(|a| a == "--uninstall").is_some() {
        report(install::uninstall, text::REMOVED, text::REMOVE_FAILED);
        return Ok(());
    }
    let bench = args.next_if(|a| a == "--bench").is_some();
    let file = args.next().map(|f| std::path::absolute(&f).unwrap_or(PathBuf::from(f)));
    window::run(file, bench)
}
