//! Instala y desinstala en carpetas temporales y en una rama de prueba del registro.

use std::fs;

use dioptra::install::{Places, install_in, uninstall_in};
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::*;
use windows::core::{HSTRING, PCWSTR};

fn read(key: &str, name: Option<&str>) -> Option<String> {
    let name = name.map(HSTRING::from);
    let name = name.as_ref().map_or(PCWSTR::null(), |n| PCWSTR(n.as_ptr()));
    let mut buf = [0u16; 512];
    let mut len = size_of_val(&buf) as u32;
    // SAFETY: `len` es el tamaño real de `buf`.
    let r = unsafe {
        let to = Some(buf.as_mut_ptr().cast());
        RegGetValueW(HKEY_CURRENT_USER, &HSTRING::from(key), name, RRF_RT_REG_SZ, None, to, Some(&mut len))
    };
    (r == ERROR_SUCCESS).then(|| String::from_utf16_lossy(&buf[..(len as usize / 2).saturating_sub(1)]))
}

fn write(key: &str, name: &str) {
    // SAFETY: escribe una cadena vacía en la rama de prueba.
    let r = unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(key), &HSTRING::from(name), REG_SZ.0, None, 0) };
    assert_eq!(r, ERROR_SUCCESS);
}

/// Mientras exista, HKEY_CURRENT_USER de este proceso apunta a una clave de prueba.
struct Sandbox(HSTRING);
impl Sandbox {
    fn new() -> Sandbox {
        let name = HSTRING::from(format!("Software\\DioptraPrueba-{}", std::process::id()));
        let mut key = HKEY::default();
        // SAFETY: este archivo tiene una sola prueba, así que nadie más usa el registro aquí.
        unsafe {
            assert_eq!(RegCreateKeyW(HKEY_CURRENT_USER, &name, &mut key), ERROR_SUCCESS);
            assert_eq!(RegOverridePredefKey(HKEY_CURRENT_USER, Some(key)), ERROR_SUCCESS);
            let _ = RegCloseKey(key);
        }
        Sandbox(name)
    }
}
impl Drop for Sandbox {
    fn drop(&mut self) {
        // SAFETY: vuelve al registro real y borra solo la clave creada arriba.
        unsafe {
            let _ = RegOverridePredefKey(HKEY_CURRENT_USER, None);
            let _ = RegDeleteTreeW(HKEY_CURRENT_USER, &self.0);
        }
    }
}

#[test]
fn uninstall_removes_only_own_keys() {
    let sandbox = Sandbox::new();
    assert_eq!(read("Environment", Some("TEMP")), None, "debe verse la rama de prueba, no la real");
    let dir = std::env::temp_dir().join(format!("dioptra-install-{} ñ", std::process::id()));
    let places = Places { programs: dir.join("Dioptra"), menu: dir.join("menu") };
    fs::create_dir_all(&places.menu).unwrap();
    let source = dir.join("descargado.exe");
    fs::copy(env!("CARGO_BIN_EXE_dioptra"), &source).unwrap();
    // Lo que otros programas tenían antes.
    let list = "Software\\Classes\\.jpg\\OpenWithProgids";
    write(list, "Otra.App");
    write("Software\\RegisteredApplications", "Otra");
    fs::write(places.menu.join("Otra.lnk"), b"x").unwrap();

    let exe = install_in(&places, &source).unwrap();
    assert_eq!(exe, places.programs.join("dioptra.exe"));
    assert_eq!(fs::read(&exe).unwrap(), fs::read(&source).unwrap());
    assert!(places.menu.join("Dioptra.lnk").exists());
    let command = "Software\\Classes\\Dioptra.Imagen\\shell\\open\\command";
    assert_eq!(read(command, None), Some(format!("\"{}\" \"%1\"", exe.display())));
    assert_eq!(read(list, Some("Dioptra.Imagen")).as_deref(), Some(""));

    // Actualizar con el visor abierto: un programa en marcha no se puede sobrescribir.
    let mut child = std::process::Command::new(&exe)
        .env("LOCALAPPDATA", &dir)
        .env("DIOPTRA_INSTANCIA", format!("instalar-{}", std::process::id()))
        .spawn()
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(400));
    let updated = install_in(&places, &source);
    // Reinstalar desde el propio visor instalado tampoco falla.
    let again = install_in(&places, &exe);
    child.kill().unwrap();
    child.wait().unwrap();
    updated.unwrap();
    again.unwrap();
    assert_eq!(fs::read(&exe).unwrap(), fs::read(&source).unwrap());

    fs::write(places.programs.join("mio.txt"), b"x").unwrap();
    uninstall_in(&places).unwrap();
    assert!(!exe.exists() && !places.menu.join("Dioptra.lnk").exists());
    assert_eq!(read(command, None), None);
    assert_eq!(read(list, Some("Dioptra.Imagen")), None);
    assert_eq!(read("Software\\RegisteredApplications", Some("Dioptra")), None);
    // Lo ajeno sigue intacto.
    assert_eq!(read(list, Some("Otra.App")).as_deref(), Some(""));
    assert_eq!(read("Software\\RegisteredApplications", Some("Otra")).as_deref(), Some(""));
    assert!(places.menu.join("Otra.lnk").exists() && places.programs.join("mio.txt").exists());
    // Desinstalar dos veces no falla.
    uninstall_in(&places).unwrap();
    drop(sandbox);
    fs::remove_dir_all(&dir).unwrap();
}
