//! Varias ventanas a la vez: cada foto se abre en su propio visor.

use std::path::Path;

use windows::Win32::Foundation::*;
use windows::Win32::System::Threading::CreateMutexW;
use windows::core::HSTRING;

/// Nombre de la clase de ventana. Las pruebas añaden un sufijo para no mezclarse con los visores del usuario.
pub fn name() -> HSTRING {
    match std::env::var("DIOPTRA_INSTANCIA") {
        Ok(suffix) => format!("Dioptra.{suffix}").into(),
        Err(_) => "Dioptra.Ventana".into(),
    }
}

/// Abre una foto en otra ventana.
pub fn launch(file: &Path) -> std::io::Result<()> {
    std::process::Command::new(std::env::current_exe()?).arg(file).spawn().map(drop)
}

/// Primer puesto libre entre los visores abiertos. Queda ocupado hasta que termine este proceso.
pub fn slot() -> i32 {
    let name = name();
    for n in 0..64 {
        // SAFETY: el nombre vive durante la llamada. El cerrojo ganado no se cierra: lo suelta Windows al terminar.
        unsafe {
            let Ok(lock) = CreateMutexW(None, false, &HSTRING::from(format!("{}.{n}", name.to_string_lossy()))) else { continue };
            if GetLastError() != ERROR_ALREADY_EXISTS {
                return n;
            }
            let _ = CloseHandle(lock);
        }
    }
    0
}

/// Cuánto se aparta del centro la ventana de un puesto, sin salirse de `margin`.
pub fn cascade(slot: i32, step: i32, margin: (i32, i32)) -> (i32, i32) {
    let along = |room: i32| slot * step % room.max(1);
    (along(margin.0), along(margin.1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_never_cover_each_other_exactly() {
        let all: Vec<_> = (0..12).map(|s| cascade(s, 48, (240, 144))).collect();
        assert_eq!(all[0], (0, 0));
        assert!(all.iter().all(|(x, y)| (0..240).contains(x) && (0..144).contains(y)), "{all:?}");
        let distinct: std::collections::HashSet<_> = all.iter().collect();
        assert_eq!(distinct.len(), 12, "{all:?}");
        assert_eq!(cascade(3, 48, (0, 0)), (0, 0), "sin margen no se mueve");
    }
}
