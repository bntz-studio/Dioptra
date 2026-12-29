#![windows_subsystem = "windows"]

use std::path::PathBuf;

fn main() -> windows::core::Result<()> {
    let mut args: Vec<_> = std::env::args_os().skip(1).collect();
    let bench = args.first().is_some_and(|a| a == "--bench");
    if bench {
        args.remove(0);
    }
    visor::window::run(args.into_iter().next().map(PathBuf::from), bench)
}
