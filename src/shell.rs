//! Acciones de Windows sobre una foto. Ninguna escribe en ella.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::*;
use windows::ApplicationModel::DataTransfer::{DataRequestedEventArgs, DataTransferManager};
use windows::Foundation::TypedEventHandler;
use windows::Storage::{IStorageItem, StorageFile};
use windows::Win32::System::DataExchange::*;
use windows_collections::{IIterable, IIterable_Impl, IIterator, IIterator_Impl};
use windows::Win32::System::Memory::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{AgileReference, HRESULT, Interface, HSTRING, PCWSTR, Ref, Result, implement, w};

use crate::decode::{ColorSource, Detail, Picture, decode, orient, with_factory};
use crate::folder::same_path;
use crate::metadata::is_rgb;
use crate::store::data_dir;
use crate::text;

/// Formatos estándar del portapapeles.
const CF_UNICODETEXT: u32 = 13;
const CF_HDROP: u32 = 15;
const CF_DIBV5: u32 = 17;
const LCS_SRGB: u32 = 0x7352_4742;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Ofrece el archivo a otras aplicaciones con el panel de Windows.
    Share,
    CopyImage,
    CopyPath,
    Reveal,
    Wallpaper,
    DefaultApps,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecycleError {
    NoRecycleBin,
    InUse,
    Other,
}

/// Lo que queda por hacer en la ventana cuando termina una acción.
pub enum Reply {
    Done,
    Notice(&'static str),
    /// Datos para el portapapeles y aviso si se entregan.
    Copy(Clip, &'static str),
    /// Archivo listo para el panel de compartir, que solo puede abrir la ventana.
    Share(AgileReference<StorageFile>),
}

/// Bloques de memoria listos para el portapapeles, con su formato.
#[derive(Default)]
pub struct Clip(Vec<(u32, HGLOBAL)>);

// SAFETY: la memoria global no pertenece a ningún hilo y `Clip` es su único dueño.
unsafe impl Send for Clip {}

impl Drop for Clip {
    fn drop(&mut self) {
        for (_, h) in self.0.drain(..) {
            // SAFETY: el bloque sigue siendo nuestro: Windows no lo aceptó.
            let _ = unsafe { GlobalFree(Some(h)) };
        }
    }
}

impl Clip {
    /// Reserva un bloque y lo llena con `fill`.
    fn add(&mut self, format: u32, len: usize, fill: impl FnOnce(&mut [u8])) -> Result<()> {
        // SAFETY: el bloque mide `len` y queda bloqueado mientras se escribe.
        unsafe {
            let h = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, len)?;
            self.0.push((format, h));
            let p = GlobalLock(h);
            if p.is_null() {
                return Err(windows::core::Error::from_thread());
            }
            fill(std::slice::from_raw_parts_mut(p.cast(), len));
            let _ = GlobalUnlock(h);
        }
        Ok(())
    }

    #[cfg(test)]
    fn bytes(&self, format: u32) -> Option<Vec<u8>> {
        let h = self.0.iter().find(|b| b.0 == format)?.1;
        // SAFETY: bloque propio, bloqueado mientras se copia.
        unsafe {
            let bytes = std::slice::from_raw_parts(GlobalLock(h).cast::<u8>(), GlobalSize(h)).to_vec();
            let _ = GlobalUnlock(h);
            Some(bytes)
        }
    }

    /// Sustituye el contenido del portapapeles.
    pub fn publish(mut self, owner: Option<HWND>) -> Result<()> {
        // SAFETY: cada bloque aceptado pasa a ser de Windows y se quita de la lista.
        unsafe {
            // Otra aplicación puede tenerlo abierto un instante.
            let mut open = OpenClipboard(owner);
            for _ in 0..5 {
                if open.is_ok() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
                open = OpenClipboard(owner);
            }
            open?;
            let mut result = EmptyClipboard();
            while result.is_ok()
                && let Some((format, h)) = self.0.first().copied()
            {
                result = SetClipboardData(format, Some(HANDLE(h.0))).map(drop);
                if result.is_ok() {
                    self.0.remove(0);
                }
            }
            let _ = CloseClipboard();
            result
        }
    }
}

fn wide(path: &Path) -> Vec<u16> {
    HSTRING::from(path).iter().copied().chain([0]).collect()
}

fn fill_wide(to: &mut [u8], from: &[u16]) {
    to.chunks_exact_mut(2).zip(from).for_each(|(b, c)| b.copy_from_slice(&c.to_le_bytes()));
}

pub fn path_clip(path: &Path) -> Result<Clip> {
    let text = wide(path);
    let mut clip = Clip::default();
    clip.add(CF_UNICODETEXT, text.len() * 2, |b| fill_wide(b, &text))?;
    Ok(clip)
}

/// Píxeles convertidos a sRGB. Sin perfil RGB, o si está dañado, quedan igual.
fn to_srgb(px: Vec<u8>, w: u32, h: u32, color: &ColorSource) -> Vec<u8> {
    let icc = match color {
        ColorSource::AdobeRgb => None,
        ColorSource::Icc(p) if is_rgb(p) => Some(p),
        _ => return px,
    };
    let converted = with_factory(|f| unsafe {
        let from = f.CreateColorContext()?;
        match icc {
            Some(p) => from.InitializeFromMemory(p)?,
            None => from.InitializeFromExifColorSpace(2)?,
        }
        let to = f.CreateColorContext()?;
        to.InitializeFromExifColorSpace(1)?;
        let source = f.CreateBitmapFromMemory(w, h, &GUID_WICPixelFormat32bppBGRA, w * 4, &px)?;
        let transform = f.CreateColorTransformer()?;
        transform.Initialize(&source, &from, &to, &GUID_WICPixelFormat32bppBGRA)?;
        let mut out = vec![0; px.len()];
        transform.CopyPixels(std::ptr::null(), w * 4, &mut out)?;
        Ok(out)
    });
    converted.unwrap_or(px)
}

/// Píxeles en sRGB y girados como se ven en pantalla.
fn upright(pic: Picture, turns: u8) -> (Vec<u8>, u32, u32) {
    let px = to_srgb(pic.bgra, pic.w, pic.h, &pic.color);
    orient(px, pic.w, pic.h, [1, 6, 3, 8][turns as usize % 4])
}

/// La imagen a resolución completa y el archivo, para pegar en editores o en carpetas.
pub fn image_clip(mut pic: Picture, turns: u8, path: &Path) -> Result<Clip> {
    // El portapapeles guarda los colores sin multiplicar por la transparencia.
    for p in pic.bgra.as_chunks_mut::<4>().0 {
        let a = p[3] as u32;
        if a != 0 && a != 255 {
            p[..3].iter_mut().for_each(|c| *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8);
        }
    }
    let (px, w, h) = upright(pic, turns);
    let head = BITMAPV5HEADER {
        bV5Size: size_of::<BITMAPV5HEADER>() as u32,
        bV5Width: w as i32,
        bV5Height: h as i32,
        bV5Planes: 1,
        bV5BitCount: 32,
        bV5Compression: BI_BITFIELDS,
        bV5SizeImage: px.len() as u32,
        bV5RedMask: 0x00FF_0000,
        bV5GreenMask: 0x0000_FF00,
        bV5BlueMask: 0x0000_00FF,
        bV5AlphaMask: 0xFF00_0000,
        bV5CSType: LCS_SRGB,
        bV5Intent: LCS_GM_IMAGES as u32,
        ..Default::default()
    };
    let start = size_of_val(&head);
    let mut clip = Clip::default();
    clip.add(CF_DIBV5, start + px.len(), |b| {
        // SAFETY: estructura de enteros sin relleno.
        b[..start].copy_from_slice(unsafe { std::slice::from_raw_parts((&raw const head).cast(), start) });
        let row = w as usize * 4;
        b[start..].chunks_exact_mut(row).zip(px.chunks_exact(row).rev()).for_each(|(to, from)| to.copy_from_slice(from));
    })?;
    let names: Vec<u16> = wide(path).into_iter().chain([0]).collect();
    let head = DROPFILES { pFiles: size_of::<DROPFILES>() as u32, fWide: true.into(), ..Default::default() };
    let start = size_of_val(&head);
    clip.add(CF_HDROP, start + names.len() * 2, |b| {
        // SAFETY: `b` empieza con espacio para la cabecera, que admite cualquier alineación.
        unsafe { b.as_mut_ptr().cast::<DROPFILES>().write_unaligned(head) };
        fill_wide(&mut b[start..], &names);
    })?;
    Ok(clip)
}

/// Guarda una copia JPEG de la foto, como se ve, en `dir`.
fn wallpaper_file(pic: Picture, turns: u8, dir: &Path) -> Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let (px, w, h) = upright(pic, turns);
    let bgr: Vec<u8> = px.as_chunks::<4>().0.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
    drop(px);
    let (temp, file) = (dir.join("fondo.tmp"), dir.join("fondo.jpg"));
    with_factory(|f| unsafe {
        let stream = f.CreateStream()?;
        stream.InitializeFromFilename(&HSTRING::from(temp.as_path()), GENERIC_WRITE.0)?;
        let enc = f.CreateEncoder(&GUID_ContainerFormatJpeg, std::ptr::null())?;
        enc.Initialize(&stream, WICBitmapEncoderNoCache)?;
        let mut frame = None;
        enc.CreateNewFrame(&mut frame, std::ptr::null_mut())?;
        let frame = frame.ok_or(E_FAIL)?;
        frame.Initialize(None)?;
        frame.SetSize(w, h)?;
        frame.SetPixelFormat(&mut GUID_WICPixelFormat24bppBGR.clone())?;
        frame.WritePixels(h, w * 3, &bgr)?;
        frame.Commit()?;
        enc.Commit()
    })?;
    std::fs::rename(&temp, &file)?;
    Ok(file)
}

/// COM con el modo que piden las funciones del Explorador, mientras exista.
pub struct Sta(bool);

impl Sta {
    pub fn start() -> Sta {
        // SAFETY: se equilibra al soltarlo, solo si se inició.
        Sta(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) }.is_ok())
    }
}

impl Drop for Sta {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: equilibra la llamada de `new` en el mismo hilo.
            unsafe { CoUninitialize() };
        }
    }
}

#[derive(Default)]
struct Outcome {
    refused: bool,
    error: Option<HRESULT>,
    moved: Option<PathBuf>,
}

/// Vigila la operación y la detiene si el archivo no fuera a la Papelera.
#[implement(IFileOperationProgressSink)]
struct Sink(Arc<Mutex<Outcome>>);

/// Sin esta marca, Windows borraría el archivo para siempre.
fn refuses(flags: u32) -> bool {
    flags & TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32 == 0
}

type Item<'a> = Ref<'a, IShellItem>;

impl IFileOperationProgressSink_Impl for Sink_Impl {
    fn PreDeleteItem(&self, flags: u32, _: Item) -> Result<()> {
        if refuses(flags) {
            self.0.lock().unwrap().refused = true;
            return Err(E_ABORT.into());
        }
        Ok(())
    }
    fn PostDeleteItem(&self, _: u32, _: Item, result: HRESULT, created: Item) -> Result<()> {
        let mut o = self.0.lock().unwrap();
        o.error = result.is_err().then_some(result);
        if let Some(item) = created.as_ref() {
            // SAFETY: la cadena devuelta se libera tras copiarla.
            unsafe {
                if let Ok(name) = item.GetDisplayName(SIGDN_FILESYSPATH) {
                    o.moved = Some(HSTRING::from_wide(name.as_wide()).to_os_string().into());
                    CoTaskMemFree(Some(name.0.cast()));
                }
            }
        }
        Ok(())
    }
    fn StartOperations(&self) -> Result<()> {
        Ok(())
    }
    fn FinishOperations(&self, _: HRESULT) -> Result<()> {
        Ok(())
    }
    fn PreRenameItem(&self, _: u32, _: Item, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn PostRenameItem(&self, _: u32, _: Item, _: &PCWSTR, _: HRESULT, _: Item) -> Result<()> {
        Ok(())
    }
    fn PreMoveItem(&self, _: u32, _: Item, _: Item, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn PostMoveItem(&self, _: u32, _: Item, _: Item, _: &PCWSTR, _: HRESULT, _: Item) -> Result<()> {
        Ok(())
    }
    fn PreCopyItem(&self, _: u32, _: Item, _: Item, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn PostCopyItem(&self, _: u32, _: Item, _: Item, _: &PCWSTR, _: HRESULT, _: Item) -> Result<()> {
        Ok(())
    }
    fn PreNewItem(&self, _: u32, _: Item, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn PostNewItem(&self, _: u32, _: Item, _: &PCWSTR, _: &PCWSTR, _: u32, _: HRESULT, _: Item) -> Result<()> {
        Ok(())
    }
    fn UpdateProgress(&self, _: u32, _: u32) -> Result<()> {
        Ok(())
    }
    fn ResetTimer(&self) -> Result<()> {
        Ok(())
    }
    fn PauseTimer(&self) -> Result<()> {
        Ok(())
    }
    fn ResumeTimer(&self) -> Result<()> {
        Ok(())
    }
}

/// Mueve un archivo a la Papelera. Si no se puede, el archivo se queda donde está.
pub fn recycle(path: &Path) -> std::result::Result<(), RecycleError> {
    recycle_to(path).map(drop)
}

/// Devuelve dónde quedó dentro de la Papelera.
fn recycle_to(path: &Path) -> std::result::Result<Option<PathBuf>, RecycleError> {
    if matches!(path.try_exists(), Ok(false)) {
        return Ok(None);
    }
    let outcome = Arc::new(Mutex::new(Outcome::default()));
    let _com = Sta::start();
    // SAFETY: objetos de este hilo, soltados antes de cerrar COM.
    let ran = unsafe {
        (|| -> Result<bool> {
            let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
            // Si algo impidiera usar la Papelera, FOF_WANTNUKEWARNING pide confirmación en vez de borrar.
            op.SetOperationFlags(
                FOFX_RECYCLEONDELETE | FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING | FOF_SILENT | FOF_NOERRORUI,
            )?;
            let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(path), None)?;
            let sink: IFileOperationProgressSink = Sink(outcome.clone()).into();
            op.DeleteItem(&item, &sink)?;
            op.PerformOperations()?;
            Ok(!op.GetAnyOperationsAborted()?.as_bool())
        })()
    };
    let o = std::mem::take(&mut *outcome.lock().unwrap());
    if o.refused {
        return Err(RecycleError::NoRecycleBin);
    }
    let error = o.error.or(ran.as_ref().err().map(|e| e.code()));
    match error {
        Some(e) if e == COPYENGINE_E_SHARING_VIOLATION_SRC || e == ERROR_SHARING_VIOLATION.to_hresult() => {
            Err(RecycleError::InUse)
        }
        None if ran == Ok(true) && !path.exists() => Ok(o.moved),
        _ => Err(RecycleError::Other),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyError {
    SameFolder,
    /// Se canceló, se omitió alguna o alguna falló.
    Partial,
}

/// Copia archivos con la ventana de progreso de Windows. `quiet` la oculta.
pub fn copy_to(files: &[PathBuf], dir: &Path, quiet: bool) -> std::result::Result<(), CopyError> {
    if files.iter().any(|f| f.parent().is_some_and(|p| same_path(p, dir))) {
        return Err(CopyError::SameFolder);
    }
    let _com = Sta::start();
    // SAFETY: objetos de este hilo, soltados antes de cerrar COM.
    let all = unsafe {
        (|| -> Result<bool> {
            let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
            // Sin FOF_NOCONFIRMATION: si ya existe un archivo, Windows pregunta qué hacer.
            let ui = if quiet { FOF_SILENT | FOF_NOERRORUI } else { FOF_ALLOWUNDO };
            op.SetOperationFlags(ui | FOF_NOCONFIRMMKDIR)?;
            let to: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(dir), None)?;
            let mut added = 0;
            for f in files {
                // Una que ya no está no impide copiar las demás.
                let item: Result<IShellItem> = SHCreateItemFromParsingName(&HSTRING::from(f.as_path()), None);
                if let Ok(item) = item {
                    op.CopyItem(&item, &to, None, None)?;
                    added += 1;
                }
            }
            if added > 0 {
                op.PerformOperations()?;
            }
            Ok(added == files.len() && !op.GetAnyOperationsAborted()?.as_bool())
        })()
    };
    if all == Ok(true) { Ok(()) } else { Err(CopyError::Partial) }
}

/// Abre la carpeta de la foto con ella seleccionada.
fn reveal(path: &Path) -> Result<()> {
    let _com = Sta::start();
    // SAFETY: la lista de identificadores se libera tras usarla.
    unsafe {
        let id = ILCreateFromPathW(&HSTRING::from(path));
        if id.is_null() {
            return Err(E_FAIL.into());
        }
        let result = SHOpenFolderAndSelectItems(id, None, 0);
        ILFree(Some(id));
        result
    }
}

fn set_wallpaper(file: &Path) -> Result<()> {
    let _com = Sta::start();
    // SAFETY: objeto de este hilo, soltado antes de cerrar COM.
    unsafe {
        let desktop: IDesktopWallpaper = CoCreateInstance(&DesktopWallpaper, None, CLSCTX_ALL)?;
        desktop.SetWallpaper(PCWSTR::null(), &HSTRING::from(file))
    }
}

/// Página de Windows para elegir el visor como predeterminado.
pub fn open_default_apps() -> Result<()> {
    let _com = Sta::start();
    let page = w!("ms-settings:defaultapps?registeredAppUser=Dioptra");
    // SAFETY: cadenas constantes. Un valor mayor que 32 indica éxito.
    let code = unsafe { ShellExecuteW(None, w!("open"), page, None, None, SW_SHOWNORMAL) };
    if code.0 as isize > 32 { Ok(()) } else { Err(E_FAIL.into()) }
}

/// Ejecuta una acción. Puede tardar: se llama fuera del hilo de la ventana.
pub fn perform(action: Action, path: &Path, turns: u8) -> Reply {
    let full = || decode(path, Detail::Full, u32::MAX).map_err(|_| windows::core::Error::from(E_FAIL));
    let result = match action {
        Action::CopyImage => full().and_then(|p| image_clip(p, turns, path)).map(|c| Reply::Copy(c, text::COPIED)),
        Action::CopyPath => path_clip(path).map(|c| Reply::Copy(c, text::PATH_COPIED)),
        Action::Share => StorageFile::GetFileFromPathAsync(&HSTRING::from(path))
            .and_then(|f| f.join())
            .and_then(|f| AgileReference::new(&f))
            .map(Reply::Share),
        Action::Reveal => reveal(path).map(|()| Reply::Done),
        Action::DefaultApps => open_default_apps().map(|()| Reply::Done),
        Action::Wallpaper => full().and_then(|p| {
            let dir = data_dir().ok_or(E_FAIL)?;
            set_wallpaper(&wallpaper_file(p, turns, &dir)?).map(|()| Reply::Notice(text::WALLPAPER_SET))
        }),
    };
    let failed = matches!(action, Action::CopyImage | Action::CopyPath);
    result.unwrap_or(Reply::Notice(if failed { text::NOT_COPIED } else { text::NOT_DONE }))
}

/// Lista de un solo archivo, como la pide Windows.
#[implement(IIterable<IStorageItem>)]
struct Single(AgileReference<IStorageItem>);

/// Recorrido de esa lista: el archivo y si ya se pasó.
#[implement(IIterator<IStorageItem>)]
struct SingleIter(AgileReference<IStorageItem>, AtomicBool);

impl IIterable_Impl<IStorageItem> for Single_Impl {
    fn First(&self) -> Result<IIterator<IStorageItem>> {
        Ok(SingleIter(self.0.clone(), AtomicBool::new(false)).into())
    }
}

impl IIterator_Impl<IStorageItem> for SingleIter_Impl {
    fn Current(&self) -> Result<IStorageItem> {
        if self.1.load(Ordering::Relaxed) { Err(E_BOUNDS.into()) } else { self.0.resolve() }
    }
    fn HasCurrent(&self) -> Result<bool> {
        Ok(!self.1.load(Ordering::Relaxed))
    }
    fn MoveNext(&self) -> Result<bool> {
        self.1.store(true, Ordering::Relaxed);
        Ok(false)
    }
    fn GetMany(&self, items: &mut [Option<IStorageItem>]) -> Result<u32> {
        let Some(first) = items.first_mut() else { return Ok(0) };
        if self.1.swap(true, Ordering::Relaxed) {
            return Ok(0);
        }
        *first = Some(self.0.resolve()?);
        Ok(1)
    }
}

/// Abre el panel de compartir de Windows. El usuario elige allí con quién; aquí no se envía nada.
pub fn share(hwnd: HWND, file: AgileReference<StorageFile>) -> Result<()> {
    thread_local! {
        /// El aviso de la vez anterior, para no entregar también aquella foto.
        static LAST: Cell<Option<i64>> = const { Cell::new(None) };
    }
    let interop = windows::core::factory::<DataTransferManager, IDataTransferManagerInterop>()?;
    // SAFETY: ventana propia, desde su hilo.
    let manager: DataTransferManager = unsafe { interop.GetForWindow(hwnd)? };
    if let Some(token) = LAST.take() {
        manager.RemoveDataRequested(token)?;
    }
    let give = TypedEventHandler::<DataTransferManager, DataRequestedEventArgs>::new(move |_, args| {
        let file = file.resolve()?;
        let data = args.ok()?.Request()?.Data()?;
        data.Properties()?.SetTitle(&file.Name()?)?;
        let items: IIterable<IStorageItem> = Single(AgileReference::new(&file.cast()?)?).into();
        data.SetStorageItemsReadOnly(&items)
    });
    LAST.set(Some(manager.DataRequested(&give)?));
    // SAFETY: igual que arriba.
    unsafe { interop.ShowShareUIForWindow(hwnd) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn share_hands_over_exactly_one_file() {
        let path = std::env::temp_dir().join(format!("dioptra-share-{}-ñ.jpg", std::process::id()));
        std::fs::write(&path, b"x").unwrap();
        let reply = perform(Action::Share, &path, 0);
        let Reply::Share(file) = reply else { panic!("no se pudo preparar") };
        let item: IStorageItem = file.resolve().unwrap().cast().unwrap();
        let list: IIterable<IStorageItem> = Single(AgileReference::new(&item).unwrap()).into();
        let names: Vec<_> = (0..2)
            .map(|_| {
                let i = list.First().unwrap();
                let name = i.Current().unwrap().Name().unwrap().to_string_lossy();
                assert!(i.HasCurrent().unwrap() && !i.MoveNext().unwrap() && !i.HasCurrent().unwrap() && i.Current().is_err());
                name
            })
            .collect();
        let mut many = [None, None];
        let i = list.First().unwrap();
        assert_eq!((i.GetMany(&mut many).unwrap(), i.GetMany(&mut many).unwrap()), (1, 0));
        std::fs::remove_file(&path).unwrap();
        assert!(names.iter().all(|n| *n == *path.file_name().unwrap().to_string_lossy()));
        assert!(matches!(perform(Action::Share, &path, 0), Reply::Notice(text::NOT_DONE)), "ya no existe");
    }

    use std::fs;
    use std::os::windows::fs::OpenOptionsExt;

    struct Temp(PathBuf);
    impl Temp {
        fn new(name: &str) -> Temp {
            let dir = std::env::temp_dir().join(format!("dioptra-shell-{name}-{}", std::process::id()));
            fs::create_dir_all(&dir).unwrap();
            Temp(dir)
        }
        fn file(&self, name: &str) -> PathBuf {
            let p = self.0.join(name);
            fs::write(&p, b"prueba del visor").unwrap();
            p
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// 2x3, cada píxel con su número en el canal azul.
    fn numbered(color: ColorSource) -> Picture {
        let bgra = (1..=6u8).flat_map(|i| [i * 10, 100, 200, 255]).collect();
        Picture { w: 2, h: 3, bgra, full_w: 2, full_h: 3, color, reduced: false }
    }
    fn u32_at(b: &[u8], i: usize) -> u32 {
        u32::from_le_bytes(b[i..i + 4].try_into().unwrap())
    }

    /// Mueve a la Papelera un archivo creado aquí y luego limpia solo ese elemento.
    #[test]
    fn recycles_temp_file() {
        let t = Temp::new("recycle");
        let file = t.file("Ñandú 📷.jpg");
        let other = t.file("otra.jpg");
        let moved = recycle_to(&file).unwrap().expect("ruta dentro de la Papelera");
        assert!(!file.exists() && other.exists());
        assert!(moved.to_string_lossy().to_lowercase().contains("$recycle.bin"), "{moved:?}");
        assert_eq!(fs::read(&moved).unwrap(), b"prueba del visor");
        let name = moved.file_name().unwrap().to_string_lossy().replacen("$R", "$I", 1);
        fs::remove_file(&moved).unwrap();
        fs::remove_file(moved.with_file_name(name)).unwrap();
    }

    #[test]
    fn never_deletes_for_good() {
        assert!(refuses(0));
        assert!(!refuses(TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32));
    }

    #[test]
    fn file_in_use_stays() {
        let t = Temp::new("busy");
        let file = t.file("a.jpg");
        let _open = fs::OpenOptions::new().read(true).share_mode(1).open(&file).unwrap();
        assert_eq!(recycle(&file), Err(RecycleError::InUse));
        assert!(file.exists());
    }

    #[test]
    fn missing_file_counts_as_deleted() {
        assert_eq!(recycle(&std::env::temp_dir().join("dioptra-no-existe.jpg")), Ok(()));
    }

    #[test]
    fn image_is_copied_upright_with_its_file() {
        let path = Path::new("C:\\Fotos\\Ñandú 📷.CR2");
        for (turns, size, expected) in [
            (0, (2, 3), [10, 20, 30, 40, 50, 60]),
            (1, (3, 2), [50, 30, 10, 60, 40, 20]),
            (2, (2, 3), [60, 50, 40, 30, 20, 10]),
            (3, (3, 2), [20, 40, 60, 10, 30, 50]),
        ] {
            let c = image_clip(numbered(ColorSource::Srgb), turns, path).unwrap();
            let b = c.bytes(CF_DIBV5).unwrap();
            let head = u32_at(&b, 0) as usize;
            assert_eq!((head, u32_at(&b, 4), u32_at(&b, 8)), (124, size.0, size.1));
            // Las filas van de abajo arriba.
            let rows: Vec<_> = b[head..head + 24].chunks(size.0 as usize * 4).rev().flatten().collect();
            let blue: Vec<u8> = rows.chunks(4).map(|p| *p[0]).collect();
            assert_eq!(blue, expected, "{turns}");
            let f = c.bytes(CF_HDROP).unwrap();
            let names: Vec<u16> = f[20..].chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
            let end = names.iter().position(|c| *c == 0).unwrap();
            assert_eq!(String::from_utf16(&names[..end]).unwrap(), path.to_str().unwrap());
            assert_eq!(names[end + 1], 0, "la lista acaba con dos ceros");
        }
    }

    #[test]
    fn copied_colors_are_srgb() {
        let c = image_clip(numbered(ColorSource::AdobeRgb), 0, Path::new("C:\\a.jpg")).unwrap();
        let b = c.bytes(CF_DIBV5).unwrap();
        // Este verde de Adobe RGB es más vivo en sRGB, y el rojo sube.
        assert!(b[124 + 2] > 205, "rojo {}", b[124 + 2]);
        assert_eq!(b[124 + 3], 255);
    }

    #[test]
    fn transparent_pixels_are_not_darkened() {
        let mut p = numbered(ColorSource::Srgb);
        p.bgra[..4].copy_from_slice(&[50, 25, 100, 128]);
        let c = image_clip(p, 2, Path::new("C:\\a.png")).unwrap();
        // Girada 180° y de abajo arriba, el primer píxel acaba al final de la primera fila guardada.
        assert_eq!(c.bytes(CF_DIBV5).unwrap()[124 + 4..124 + 8], [100, 50, 199, 128]);
    }

    #[test]
    fn path_is_copied_as_text() {
        let b = path_clip(Path::new("C:\\ñ 📷.jpg")).unwrap().bytes(CF_UNICODETEXT).unwrap();
        let s: Vec<u16> = b.chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|c| *c != 0).collect();
        assert_eq!(String::from_utf16(&s).unwrap(), "C:\\ñ 📷.jpg");
    }

    #[test]
    fn wallpaper_is_an_upright_copy() {
        let t = Temp::new("wallpaper");
        for turns in [1, 0] {
            let file = wallpaper_file(numbered(ColorSource::Srgb), turns, &t.0.join("Dioptra")).unwrap();
            let p = decode(&file, Detail::Full, 100).unwrap();
            assert_eq!((p.w, p.h), if turns == 1 { (3, 2) } else { (2, 3) });
            assert_eq!(fs::read_dir(t.0.join("Dioptra")).unwrap().count(), 1);
        }
    }

    #[test]
    fn copies_files_and_keeps_the_originals() {
        let t = Temp::new("copy");
        let files = [t.file("Ñandú 📷.CR2"), t.file("b.jpg")];
        let dir = t.0.join("elegidas");
        fs::create_dir(&dir).unwrap();
        assert_eq!(copy_to(&files, &dir, true), Ok(()));
        for f in &files {
            assert_eq!(fs::read(f).unwrap(), b"prueba del visor");
            assert_eq!(fs::read(dir.join(f.file_name().unwrap())).unwrap(), b"prueba del visor");
        }
        assert_eq!(copy_to(&files, &t.0, true), Err(CopyError::SameFolder));
        assert_eq!(fs::read_dir(&t.0).unwrap().count(), 3, "no crea duplicados junto a los originales");
    }

    #[test]
    fn one_missing_file_does_not_stop_the_rest() {
        let t = Temp::new("copy-missing");
        let files = [t.0.join("no.jpg"), t.file("b.jpg")];
        let dir = t.0.join("elegidas");
        fs::create_dir(&dir).unwrap();
        assert_eq!(copy_to(&files, &dir, true), Err(CopyError::Partial));
        assert!(dir.join("b.jpg").exists());
    }
}
