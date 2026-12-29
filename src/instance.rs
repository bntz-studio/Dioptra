//! Una sola ventana: el segundo visor entrega su foto al primero y termina.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::*;
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::HSTRING;

/// Distingue nuestros mensajes de los de otros programas.
const MAGIC: usize = 0x5649_534F;
const PATIENCE: Duration = Duration::from_secs(3);

/// Nombre de la clase de ventana y del cerrojo. Las pruebas añaden un sufijo para no hablar con el visor del usuario.
pub fn name() -> HSTRING {
    match std::env::var("DIOPTRA_INSTANCIA") {
        Ok(suffix) => format!("Dioptra.{suffix}").into(),
        Err(_) => "Dioptra.Ventana".into(),
    }
}

/// Entrega la foto al visor que ya está abierto. Devuelve `false` si este debe abrir su propia ventana.
pub fn hand_over(path: Option<&Path>) -> bool {
    let name = name();
    let data = encode(path);
    let message = COPYDATASTRUCT { dwData: MAGIC, cbData: size_of_val(&*data) as u32, lpData: data.as_ptr() as _ };
    let start = Instant::now();
    // El primero puede estar aún creando su ventana, o terminando de cerrarse.
    while start.elapsed() < PATIENCE {
        // SAFETY: `data` y `message` viven durante el envío, que espera la respuesta.
        unsafe {
            let Ok(lock) = CreateMutexW(None, false, &name) else { return false };
            if GetLastError() != ERROR_ALREADY_EXISTS {
                // Somos el primero. El cerrojo dura hasta que termine el proceso.
                return false;
            }
            let _ = CloseHandle(lock);
            if let Ok(hwnd) = FindWindowW(&name, None) {
                let mut pid = 0;
                GetWindowThreadProcessId(hwnd, Some(&mut pid));
                let _ = AllowSetForegroundWindow(pid);
                let mut accepted = 0;
                let l = LPARAM(&raw const message as isize);
                SendMessageTimeoutW(hwnd, WM_COPYDATA, WPARAM(0), l, SMTO_ABORTIFHUNG, 2000, Some(&mut accepted));
                if accepted == 1 {
                    return true;
                }
            }
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    false
}

/// Foto recibida de otro visor. `Some(None)`: solo pide mostrar la ventana.
pub fn receive(message: &COPYDATASTRUCT) -> Option<Option<PathBuf>> {
    if message.dwData != MAGIC {
        return None;
    }
    if message.lpData.is_null() || message.cbData < 2 {
        return Some(None);
    }
    // SAFETY: Windows copia `cbData` bytes en nuestro proceso mientras dura el mensaje.
    let bytes = unsafe { std::slice::from_raw_parts(message.lpData.cast::<u8>(), message.cbData as usize) };
    let text: Vec<u16> = bytes.chunks_exact(2).map(|b| u16::from_ne_bytes([b[0], b[1]])).collect();
    Some(decode(&text))
}

fn encode(path: Option<&Path>) -> Vec<u16> {
    path.map(|p| HSTRING::from(p).to_vec()).unwrap_or_default()
}

fn decode(text: &[u16]) -> Option<PathBuf> {
    (!text.is_empty()).then(|| HSTRING::from_wide(text).to_os_string().into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_survives_the_trip() {
        let p = Path::new("C:\\Fotos\\Ñandú 📷.CR2");
        assert_eq!(decode(&encode(Some(p))).as_deref(), Some(p));
        assert_eq!(decode(&encode(None)), None);
    }
}
