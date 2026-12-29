//! Arranca el visor de verdad, con ventana, sobre fotos generadas.

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn bmp(w: u32, h: u32) -> Vec<u8> {
    let data = w * 3 * h;
    let mut b = b"BM".to_vec();
    for v in [54 + data, 0, 54, 40, w, h, 1 | 24 << 16, 0, data, 0, 0, 0, 0] {
        b.extend(v.to_le_bytes());
    }
    b.resize(b.len() + data as usize, 120);
    b
}

#[test]
fn opens_steps_and_exits_promptly() {
    let dir = std::env::temp_dir().join(format!("visor-process-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for i in 0..3 {
        std::fs::write(dir.join(format!("{i}.bmp")), bmp(1600, 1200)).unwrap();
    }
    let mut child = Command::new(env!("CARGO_BIN_EXE_visor"))
        .env("LOCALAPPDATA", &dir)
        .arg("--bench")
        .arg(dir.join("0.bmp"))
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
    let start = Instant::now();
    while child.try_wait().unwrap().is_none() && start.elapsed() < Duration::from_secs(8) {
        std::thread::sleep(Duration::from_millis(5));
    }
    let took = start.elapsed();
    let status = child.try_wait().unwrap();
    let _ = child.kill();
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(line.contains("pasos=2"), "{line}");
    assert!(status.is_some_and(|s| s.success()), "{status:?}");
    assert!(took < Duration::from_millis(1000), "tardó {took:?} en cerrar");
}

/// Cerrar con los hilos de decodificación en reposo no debe provocar un fallo del programa.
#[test]
fn closing_an_idle_viewer_is_clean() {
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::System::Diagnostics::Debug::{SetErrorMode, THREAD_ERROR_MODE};
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, GetWindowThreadProcessId, PostMessageW, WM_KEYDOWN};
    use windows::core::w;

    let path = std::env::temp_dir().join(format!("visor-idle-{}.bmp", std::process::id()));
    std::fs::write(&path, bmp(1600, 1200)).unwrap();
    // Con los informes de error activos, un fallo al cerrar retiene el proceso más de 2 s.
    // `cargo` los desactiva y el fallo pasaría inadvertido: el código de salida es 0 igualmente.
    // SAFETY: solo cambia un ajuste de este proceso de prueba y sus hijos.
    unsafe { SetErrorMode(THREAD_ERROR_MODE(0)) };
    let mut child = Command::new(env!("CARGO_BIN_EXE_visor")).env("LOCALAPPDATA", std::env::temp_dir().join("visor-idle-datos")).arg(&path).spawn().unwrap();
    std::thread::sleep(Duration::from_millis(1200));
    // SAFETY: solo se escribe a la ventana del proceso creado aquí.
    unsafe {
        let mut hwnd = HWND::default();
        loop {
            hwnd = FindWindowExW(None, Some(hwnd), w!("Visor"), None).expect("ventana del visor");
            let mut pid = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == child.id() {
                break;
            }
        }
        PostMessageW(Some(hwnd), WM_KEYDOWN, WPARAM(0x1B), LPARAM(0)).unwrap();
    }
    let start = Instant::now();
    let status = child.wait().unwrap();
    std::fs::remove_file(&path).unwrap();
    assert!(status.success(), "{status:?}");
    assert!(start.elapsed() < Duration::from_millis(1000), "tardó {:?} en cerrar", start.elapsed());
}
