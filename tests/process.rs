//! Arranca el visor de verdad, con ventana, sobre fotos generadas.

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible};

fn bmp(w: u32, h: u32) -> Vec<u8> {
    let data = w * 3 * h;
    let mut b = b"BM".to_vec();
    for v in [54 + data, 0, 54, 40, w, h, 1 | 24 << 16, 0, data, 0, 0, 0, 0] {
        b.extend(v.to_le_bytes());
    }
    b.resize(b.len() + data as usize, 120);
    b
}

/// Ventana visible de un proceso.
fn window_of(pid: u32) -> Option<HWND> {
    let mut hwnd = HWND::default();
    // SAFETY: consultas sin efectos.
    unsafe {
        loop {
            hwnd = FindWindowExW(None, Some(hwnd), None, None).ok()?;
            let mut owner = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut owner));
            if owner == pid && IsWindowVisible(hwnd).as_bool() {
                return Some(hwnd);
            }
        }
    }
}

#[test]
fn second_instance_sends_unicode_path() {
    let dir = std::env::temp_dir().join(format!("dioptra-segunda-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let start = |name: &str| {
        let path = dir.join(name);
        std::fs::write(&path, bmp(300, 200)).unwrap();
        let mut c = Command::new(env!("CARGO_BIN_EXE_dioptra"));
        c.env("LOCALAPPDATA", &dir).env("DIOPTRA_INSTANCIA", format!("segunda-{}", std::process::id()));
        c.arg(path).spawn().unwrap()
    };
    // Arrancan casi a la vez, como al abrir varias fotos juntas en el Explorador.
    let mut first = start("a.bmp");
    std::thread::sleep(Duration::from_millis(30));
    let mut second = start("Ñandú 📷.bmp");
    let limit = Instant::now() + Duration::from_secs(5);
    let mut title = String::new();
    let mut ended = None;
    while Instant::now() < limit && !(ended.is_some() && title.starts_with("Ñandú 📷.bmp")) {
        std::thread::sleep(Duration::from_millis(20));
        ended = ended.or(second.try_wait().unwrap());
        if let Some(h) = window_of(first.id()) {
            let mut buf = [0u16; 200];
            // SAFETY: el búfer es local y se pasa con su tamaño.
            let n = unsafe { GetWindowTextW(h, &mut buf) } as usize;
            title = String::from_utf16_lossy(&buf[..n]);
        }
    }
    let alive = first.try_wait().unwrap().is_none();
    let _ = (first.kill(), first.wait(), second.kill(), second.wait());
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(alive && ended.is_some_and(|s| s.success()), "{ended:?}");
    assert!(title.starts_with("Ñandú 📷.bmp"), "{title}");
}

#[test]
fn opens_steps_and_exits_promptly() {
    let dir = std::env::temp_dir().join(format!("dioptra-process-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for i in 0..3 {
        std::fs::write(dir.join(format!("{i}.bmp")), bmp(1600, 1200)).unwrap();
    }
    let mut child = Command::new(env!("CARGO_BIN_EXE_dioptra"))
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
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::System::Diagnostics::Debug::{SetErrorMode, THREAD_ERROR_MODE};
    use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_KEYDOWN};

    let path = std::env::temp_dir().join(format!("dioptra-idle-{}.bmp", std::process::id()));
    std::fs::write(&path, bmp(1600, 1200)).unwrap();
    // Con los informes de error activos, un fallo al cerrar retiene el proceso más de 2 s.
    // `cargo` los desactiva y el fallo pasaría inadvertido: el código de salida es 0 igualmente.
    // SAFETY: solo cambia un ajuste de este proceso de prueba y sus hijos.
    unsafe { SetErrorMode(THREAD_ERROR_MODE(0)) };
    let mut child = Command::new(env!("CARGO_BIN_EXE_dioptra")).env("LOCALAPPDATA", std::env::temp_dir().join("dioptra-idle-datos")).env("DIOPTRA_INSTANCIA", format!("reposo-{}", std::process::id())).arg(&path).spawn().unwrap();
    std::thread::sleep(Duration::from_millis(1200));
    let hwnd = window_of(child.id()).expect("ventana del visor");
    // SAFETY: solo se escribe a la ventana del proceso creado aquí.
    unsafe {
        PostMessageW(Some(hwnd), WM_KEYDOWN, WPARAM(0x1B), LPARAM(0)).unwrap();
    }
    let start = Instant::now();
    let status = child.wait().unwrap();
    std::fs::remove_file(&path).unwrap();
    assert!(status.success(), "{status:?}");
    assert!(start.elapsed() < Duration::from_millis(1000), "tardó {:?} en cerrar", start.elapsed());
}

/// Maximizada, Windows recorta un borde de la ventana. En pantalla completa no debe hacerlo.
#[test]
fn fullscreen_from_maximized_covers_the_screen() {
    use windows::Win32::Foundation::{LPARAM, RECT, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::*;

    let dir = std::env::temp_dir().join(format!("dioptra-completa-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.bmp"), bmp(300, 200)).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_dioptra"))
        .env("LOCALAPPDATA", &dir)
        .env("DIOPTRA_INSTANCIA", format!("completa-{}", std::process::id()))
        .arg(dir.join("a.bmp"))
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(900));
    let size = |h, client| {
        let mut r = RECT::default();
        // SAFETY: `r` es una salida local.
        unsafe { if client { GetClientRect(h, &mut r) } else { GetWindowRect(h, &mut r) } }.unwrap();
        (r.right - r.left, r.bottom - r.top)
    };
    let hwnd = window_of(child.id());
    let sizes = hwnd.map(|h| {
        // SAFETY: solo se escribe a la ventana del proceso creado aquí.
        let step = |k: usize| unsafe {
            let _ = PostMessageW(Some(h), WM_KEYDOWN, WPARAM(k), LPARAM(0));
            std::thread::sleep(Duration::from_millis(300));
        };
        let _ = unsafe { ShowWindowAsync(h, SW_MAXIMIZE) };
        std::thread::sleep(Duration::from_millis(300));
        let before = (size(h, false), size(h, true));
        step(0x7A);
        let full = (size(h, false), size(h, true));
        step(0x7A);
        (before, full, (size(h, false), size(h, true)))
    });
    let _ = (child.kill(), child.wait());
    std::fs::remove_dir_all(&dir).unwrap();
    let (before, full, after) = sizes.expect("ventana del visor");
    assert!(before.1.0 < before.0.0, "maximizada tiene borde: {before:?}");
    assert_eq!(full.0, full.1, "en pantalla completa todo es lienzo");
    assert_eq!(after, before, "al salir vuelve a estar maximizada");
}

/// Se abre una carpeta y, sin tocar la ventana, aparece una foto nueva.
#[test]
fn opens_a_folder_and_notices_new_photos() {
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_KEYDOWN};

    let dir = std::env::temp_dir().join(format!("dioptra-carpeta-{}", std::process::id()));
    let photos = dir.join("fotos ñ");
    std::fs::create_dir_all(&photos).unwrap();
    std::fs::write(photos.join("a.bmp"), bmp(300, 200)).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_dioptra"))
        .env("LOCALAPPDATA", &dir)
        .env("DIOPTRA_INSTANCIA", format!("carpeta-{}", std::process::id()))
        .arg(&photos)
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(900));
    let hwnd = window_of(child.id());
    let title = || {
        let mut buf = [0u16; 200];
        // SAFETY: el búfer es local y se pasa con su tamaño.
        let n = hwnd.map_or(0, |h| unsafe { GetWindowTextW(h, &mut buf) }) as usize;
        String::from_utf16_lossy(&buf[..n])
    };
    let first = title();
    std::fs::write(photos.join("b.bmp"), bmp(300, 200)).unwrap();
    std::thread::sleep(Duration::from_millis(3200));
    // SAFETY: solo se escribe a la ventana del proceso creado aquí.
    let _ = unsafe { PostMessageW(hwnd, WM_KEYDOWN, WPARAM(0x27), LPARAM(0)) };
    std::thread::sleep(Duration::from_millis(300));
    let second = title();
    let _ = (child.kill(), child.wait());
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(first.starts_with("a.bmp"), "{first}");
    assert!(second.starts_with("b.bmp"), "{second}");
}

/// La ventana maximizada empieza unos píxeles dentro de su rectángulo.
#[test]
fn whole_titlebar_drags_when_maximized() {
    use windows::Win32::Foundation::{LPARAM, POINT, WPARAM};
    use windows::Win32::Graphics::Gdi::ClientToScreen;
    use windows::Win32::UI::HiDpi::*;
    use windows::Win32::UI::WindowsAndMessaging::*;

    // SAFETY: afecta solo a este hilo de prueba.
    unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let dir = std::env::temp_dir().join(format!("dioptra-barra-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.bmp"), bmp(300, 200)).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_dioptra"))
        .env("LOCALAPPDATA", &dir)
        .env("DIOPTRA_INSTANCIA", format!("barra-{}", std::process::id()))
        .arg(dir.join("a.bmp"))
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(900));
    // SAFETY: solo se consulta y maximiza la ventana del proceso creado aquí.
    let hits = window_of(child.id()).map(|h| unsafe {
        let _ = ShowWindowAsync(h, SW_MAXIMIZE);
        std::thread::sleep(Duration::from_millis(400));
        let bar = 32 * GetDpiForWindow(h) as i32 / 96;
        [2, bar - 2, bar + 2].map(|y| {
            let mut p = POINT { x: 300, y };
            let _ = ClientToScreen(h, &mut p);
            SendMessageW(h, WM_NCHITTEST, Some(WPARAM(0)), Some(LPARAM(((p.y << 16) | (p.x & 0xFFFF)) as isize))).0 as u32
        })
    });
    let _ = (child.kill(), child.wait());
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(hits, Some([HTCAPTION, HTCAPTION, HTCLIENT]));
}
