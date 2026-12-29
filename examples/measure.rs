//! Mide la decodificación: `cargo run --release --example measure -- <archivo>...`
//! No imprime rutas y omite archivos que solo están en la nube.

use std::os::windows::fs::MetadataExt;
use std::path::PathBuf;
use std::time::Instant;

use dioptra::decode::{Detail, decode};
use dioptra::folder::is_cloud_only;
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::Threading::GetCurrentProcess;

fn main() {
    for path in std::env::args_os().skip(1).map(PathBuf::from) {
        let ext = path.extension().unwrap_or_default().to_string_lossy().into_owned();
        match std::fs::metadata(&path) {
            Ok(m) if !is_cloud_only(m.file_attributes()) => {}
            _ => {
                println!("{ext}: omitido");
                continue;
            }
        }
        for (name, detail) in [("pantalla", Detail::Fit { w: 1920, h: 1200 }), ("completa", Detail::Full)] {
            let mut times = Vec::new();
            let mut size = String::new();
            for _ in 0..5 {
                let start = Instant::now();
                match decode(&path, detail, 16384) {
                    Ok(p) => size = format!("{}x{} de {}x{} reducida={}", p.w, p.h, p.full_w, p.full_h, p.reduced),
                    Err(e) => size = format!("{e:?}"),
                }
                times.push(start.elapsed().as_millis());
            }
            let first = times[0];
            times.sort();
            println!("{ext} {name}: {size} | mediana {} ms, primera {first} ms", times[2]);
        }
    }
    let mut m = PROCESS_MEMORY_COUNTERS::default();
    // SAFETY: `m` vive durante la llamada y se pasa su tamaño real.
    let _ = unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut m, size_of_val(&m) as u32) };
    println!("memoria máxima: {} MB", m.PeakWorkingSetSize / 1_000_000);
}
