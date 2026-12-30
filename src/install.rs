//! Instalación para el usuario actual, sin permisos de administrador.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, WIN32_ERROR};
use windows::Win32::System::Com::*;
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Shell::*;
use windows::core::{GUID, HSTRING, Interface, PCWSTR};

use crate::folder::{EXTENSIONS, same_path};
use crate::shell::Sta;
use crate::text;

const PROG_ID: &str = "Dioptra.Imagen";
const APP: &str = "Software\\Dioptra";
const REGISTERED: &str = "Software\\RegisteredApplications";
const UNINSTALL: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Dioptra";

/// Valor que se escribe bajo HKEY_CURRENT_USER.
#[derive(Clone, Debug, PartialEq)]
pub struct RegWrite {
    pub key: String,
    /// `None` es el valor predeterminado de la clave.
    pub name: Option<String>,
    pub value: Value,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Text(String),
    Number(u32),
}

/// Carpetas donde se instala.
pub struct Places {
    pub programs: PathBuf,
    pub menu: PathBuf,
}

impl Places {
    fn of_user() -> io::Result<Places> {
        Ok(Places { programs: known_folder(&FOLDERID_UserProgramFiles)?.join("Dioptra"), menu: known_folder(&FOLDERID_Programs)? })
    }
    fn exe(&self) -> PathBuf {
        self.programs.join("dioptra.exe")
    }
    fn shortcut(&self) -> PathBuf {
        self.menu.join("Dioptra.lnk")
    }
}

fn known_folder(id: &GUID) -> io::Result<PathBuf> {
    // SAFETY: la cadena devuelta se libera tras copiarla.
    unsafe {
        let p = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None)?;
        let path = HSTRING::from_wide(p.as_wide()).to_os_string().into();
        CoTaskMemFree(Some(p.0.cast()));
        Ok(path)
    }
}

/// Clave donde cada extensión enumera los programas que la abren. La comparten todos.
fn open_with(ext: &str) -> String {
    format!("Software\\Classes\\.{ext}\\OpenWithProgids")
}

/// Todo lo que se escribe en el registro para que Windows ofrezca el visor.
pub fn plan(exe: &Path) -> Vec<RegWrite> {
    let exe = exe.display();
    let class = format!("Software\\Classes\\{PROG_ID}");
    let capabilities = format!("{APP}\\Capabilities");
    let mut all = Vec::new();
    let mut add = |key: &str, name: &str, value: Value| {
        all.push(RegWrite { key: key.into(), name: (!name.is_empty()).then(|| name.into()), value });
    };
    let text = |s: &str| Value::Text(s.into());
    let icon = format!("\"{exe}\",0");
    add(&class, "", text(text::tr(text::IMAGE)));
    add(&format!("{class}\\DefaultIcon"), "", text(&icon));
    add(&format!("{class}\\shell\\open\\command"), "", text(&format!("\"{exe}\" \"%1\"")));
    add(&capabilities, "ApplicationName", text(text::APP));
    add(&capabilities, "ApplicationDescription", text(text::tr(text::ABOUT)));
    add(&capabilities, "ApplicationIcon", text(&icon));
    for ext in EXTENSIONS {
        add(&format!("{capabilities}\\FileAssociations"), &format!(".{ext}"), text(PROG_ID));
        add(&open_with(ext), PROG_ID, text(""));
    }
    add(REGISTERED, "Dioptra", text(&capabilities));
    add(UNINSTALL, "DisplayName", text(text::APP));
    add(UNINSTALL, "DisplayIcon", text(&icon));
    add(UNINSTALL, "DisplayVersion", text(env!("CARGO_PKG_VERSION")));
    add(UNINSTALL, "UninstallString", text(&format!("\"{exe}\" --uninstall")));
    add(UNINSTALL, "NoModify", Value::Number(1));
    add(UNINSTALL, "NoRepair", Value::Number(1));
    all
}

fn write(w: &RegWrite) -> io::Result<()> {
    let name = w.name.as_ref().map(HSTRING::from);
    let name = name.as_ref().map_or(PCWSTR::null(), |n| PCWSTR(n.as_ptr()));
    let (kind, data) = match &w.value {
        Value::Text(t) => (REG_SZ, t.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()),
        Value::Number(n) => (REG_DWORD, n.to_le_bytes().to_vec()),
    };
    let data: Vec<u8> = data;
    // SAFETY: se pasa el tamaño real de los datos.
    let r = unsafe {
        let from = Some(data.as_ptr().cast());
        RegSetKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(&w.key), name, kind.0, from, data.len() as u32)
    };
    Ok(r.ok()?)
}

fn unregister() -> io::Result<()> {
    let gone = |r: WIN32_ERROR| if r == ERROR_FILE_NOT_FOUND { Ok(()) } else { r.ok() };
    // SAFETY: claves propias, y en las compartidas solo el valor propio.
    unsafe {
        for key in [format!("Software\\Classes\\{PROG_ID}"), APP.into(), UNINSTALL.into()] {
            gone(RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(key)))?;
        }
        gone(RegDeleteKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(REGISTERED), &HSTRING::from("Dioptra")))?;
        for ext in EXTENSIONS {
            gone(RegDeleteKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(open_with(ext)), &HSTRING::from(PROG_ID)))?;
        }
    }
    Ok(())
}

fn refresh_explorer() {
    // SAFETY: aviso sin datos.
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
}

fn create_shortcut(file: &Path, exe: &Path) -> io::Result<()> {
    let _com = Sta::start();
    // SAFETY: objetos de este hilo, soltados antes de cerrar COM.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(&HSTRING::from(exe))?;
        link.SetDescription(&HSTRING::from(text::tr(text::ABOUT)))?;
        link.cast::<IPersistFile>()?.Save(&HSTRING::from(file), true)?;
    }
    Ok(())
}

/// Versiones anteriores que seguían abiertas al actualizar.
fn leftovers(dir: &Path) -> Vec<PathBuf> {
    let files = fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path());
    files.filter(|p| p.extension().is_some_and(|e| e == "old") && p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("dioptra-"))).collect()
}

/// Un nombre libre en `dir` para apartar un ejecutable en marcha.
fn aside(dir: &Path) -> PathBuf {
    let id = std::process::id();
    (0..).map(|i| dir.join(format!("dioptra-{id}-{i}.old"))).find(|p| !p.exists()).unwrap_or_default()
}

/// Windows no deja borrar un programa en marcha, pero sí moverlo.
fn remove_exe(file: &Path) -> io::Result<()> {
    match fs::remove_file(file) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => fs::rename(file, aside(&std::env::temp_dir())),
        _ => Ok(()),
    }
}

pub fn install_in(p: &Places, source: &Path) -> io::Result<PathBuf> {
    fs::create_dir_all(&p.programs)?;
    let exe = p.exe();
    for old in leftovers(&p.programs) {
        let _ = fs::remove_file(old);
    }
    if !same_path(source, &exe) {
        let new = p.programs.join("dioptra.new");
        fs::copy(source, &new)?;
        if exe.exists() {
            fs::rename(&exe, aside(&p.programs))?;
        }
        fs::rename(&new, &exe)?;
    }
    plan(&exe).iter().try_for_each(write)?;
    create_shortcut(&p.shortcut(), &exe)?;
    refresh_explorer();
    Ok(exe)
}

/// Quita el programa. Conserva favoritos y rotaciones, y cualquier archivo que no sea suyo.
pub fn uninstall_in(p: &Places) -> io::Result<()> {
    unregister()?;
    match fs::remove_file(p.shortcut()) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    remove_exe(&p.exe())?;
    leftovers(&p.programs).iter().try_for_each(|f| remove_exe(f))?;
    // Solo se borra si quedó vacía.
    let _ = fs::remove_dir(&p.programs);
    refresh_explorer();
    Ok(())
}

/// El archivo que se descarga se llama `Dioptra-Instalador.exe`: abrirlo instala el visor.
pub fn is_installer(exe: &Path) -> bool {
    exe.file_name().is_some_and(|n| n.to_string_lossy().to_lowercase().starts_with("dioptra-instalador"))
}

pub fn install() -> io::Result<()> {
    install_in(&Places::of_user()?, &std::env::current_exe()?).map(drop)
}

pub fn uninstall() -> io::Result<()> {
    uninstall_in(&Places::of_user()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_downloaded_file_installs_by_itself() {
        for name in ["Dioptra-Instalador.exe", "dioptra-instalador.exe", "Dioptra-Instalador (1).exe"] {
            assert!(is_installer(&Path::new("C:\\Descargas").join(name)), "{name}");
        }
        for path in ["C:\\Programs\\Dioptra\\dioptra.exe", "C:\\Dioptra-Instalador\\dioptra.exe", ""] {
            assert!(!is_installer(Path::new(path)), "{path}");
        }
    }

    const EXE: &str = "C:\\Users\\Ñandú\\Mis programas\\dioptra.exe";

    fn text(key: &str, name: Option<&str>) -> String {
        let all = plan(Path::new(EXE));
        let found = all.iter().find(|w| w.key == key && w.name.as_deref() == name);
        match &found.unwrap_or_else(|| panic!("falta {key} {name:?}")).value {
            Value::Text(t) => t.clone(),
            v => panic!("{v:?}"),
        }
    }

    #[test]
    fn plan_only_touches_own_keys_and_shared_lists() {
        let all = plan(Path::new(EXE));
        assert!(!all.is_empty());
        for w in &all {
            let own = ["Software\\Classes\\Dioptra.Imagen", "Software\\Dioptra\\", UNINSTALL].iter().any(|k| w.key.starts_with(k));
            let shared = w.key == "Software\\RegisteredApplications" && w.name.as_deref() == Some("Dioptra")
                || w.key.starts_with("Software\\Classes\\.")
                    && w.key.ends_with("\\OpenWithProgids")
                    && w.name.as_deref() == Some("Dioptra.Imagen");
            assert!(own || shared, "{w:?}");
            // Nunca se cambia la aplicación predeterminada a espaldas del usuario.
            assert!(!w.key.contains("UserChoice"));
        }
    }

    #[test]
    fn plan_quotes_path() {
        let open = text("Software\\Classes\\Dioptra.Imagen\\shell\\open\\command", None);
        assert_eq!(open, format!("\"{EXE}\" \"%1\""));
        assert_eq!(text(UNINSTALL, Some("UninstallString")), format!("\"{EXE}\" --uninstall"));
    }

    #[test]
    fn plan_lists_all_supported_extensions() {
        for e in EXTENSIONS {
            assert_eq!(text("Software\\Dioptra\\Capabilities\\FileAssociations", Some(&format!(".{e}"))), "Dioptra.Imagen");
            text(&format!("Software\\Classes\\.{e}\\OpenWithProgids"), Some("Dioptra.Imagen"));
        }
    }
}
