//! Entrega datos a un portapapeles aparte, para no tocar el del usuario.

use std::path::Path;

use dioptra::shell::path_clip;
use windows::Win32::Foundation::HGLOBAL;
use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
use windows::Win32::System::Memory::GlobalLock;
use windows::Win32::System::StationsAndDesktops::{CreateWindowStationW, SetProcessWindowStation};
use windows::core::PCWSTR;

#[test]
fn publishes_and_replaces() {
    const ALL_ACCESS: u32 = 0x37F;
    // SAFETY: este proceso solo contiene esta prueba. Cada estación de ventanas tiene su portapapeles.
    unsafe {
        let station = CreateWindowStationW(PCWSTR::null(), 0, ALL_ACCESS, None).expect("estación propia");
        SetProcessWindowStation(station).expect("sin esto se usaría el portapapeles del usuario");
        for text in ["C:\\a.jpg", "C:\\ñ 📷.jpg"] {
            path_clip(Path::new(text)).unwrap().publish(None).unwrap();
            OpenClipboard(None).unwrap();
            let h = GetClipboardData(13).unwrap();
            let read = PCWSTR(GlobalLock(HGLOBAL(h.0)).cast()).to_string().unwrap();
            CloseClipboard().unwrap();
            assert_eq!(read, text);
        }
    }
}
