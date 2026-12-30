//! Lista ordenada de las imágenes de una carpeta. Nunca abre los archivos.

use std::cmp::Ordering as Order;
use std::fs;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};

use windows::Win32::UI::Shell::StrCmpLogicalW;
use windows::core::PCWSTR;

pub const EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "jfif", "jpe", "png", "webp", "gif", "bmp", "tif", "tiff", "avif", "heic", "heif", "arw", "srf", "sr2", "cr2",
    "cr3", "dng", "nef", "raf",
];

/// OFFLINE | RECALL_ON_OPEN | RECALL_ON_DATA_ACCESS
const CLOUD_MASK: u32 = 0x441000;

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub path: PathBuf,
    pub size: u64,
    /// Última modificación, en la unidad de Windows.
    pub modified: u64,
    pub cloud_only: bool,
}

#[derive(Clone)]
pub struct Folder {
    pub entries: Vec<Entry>,
    pub index: usize,
    pub(crate) dir: PathBuf,
    /// Última modificación de la carpeta al leerla. Cambia al añadir, quitar o renombrar archivos.
    pub(crate) modified: u64,
    /// De la más antigua a la más reciente, en lugar de por nombre.
    pub(crate) by_date: bool,
}

pub fn is_supported(path: &Path) -> bool {
    path.extension().is_some_and(|e| EXTENSIONS.iter().any(|s| e.eq_ignore_ascii_case(s)))
}

pub fn is_cloud_only(attributes: u32) -> bool {
    attributes & CLOUD_MASK != 0
}

/// Windows no distingue mayúsculas en las rutas.
pub fn same_path(a: &Path, b: &Path) -> bool {
    a == b || a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

fn wide(path: &Path) -> Vec<u16> {
    path.file_name().unwrap_or_default().encode_wide().chain([0]).collect()
}

fn natural(a: &[u16], b: &[u16]) -> Order {
    // SAFETY: `wide` termina ambas cadenas en cero.
    unsafe { StrCmpLogicalW(PCWSTR(a.as_ptr()), PCWSTR(b.as_ptr())) }.cmp(&0).then_with(|| a.cmp(b))
}

fn entry(path: PathBuf, meta: &fs::Metadata) -> Entry {
    let cloud_only = is_cloud_only(meta.file_attributes());
    Entry { path, size: meta.len(), modified: meta.last_write_time(), cloud_only }
}

/// `true` si la carpeta ganó o perdió archivos desde `modified`. No la lee ni la deja abierta.
pub fn has_changed(dir: &Path, modified: u64) -> bool {
    let now = dir_time(dir);
    now != 0 && now != modified
}

/// 0 si no se puede saber.
fn dir_time(dir: &Path) -> u64 {
    fs::metadata(dir).map_or(0, |m| m.last_write_time())
}

fn list(dir: &Path) -> io::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for item in fs::read_dir(dir)? {
        let item = item?;
        let path = item.path();
        if !is_supported(&path) {
            continue;
        }
        // En Windows estos datos vienen del propio listado, sin tocar el archivo.
        let Ok(meta) = item.metadata() else { continue };
        if !meta.is_dir() {
            entries.push(entry(path, &meta));
        }
    }
    Ok(entries)
}

fn by_name(entries: Vec<Entry>) -> Vec<Entry> {
    let mut keyed: Vec<_> = entries.into_iter().map(|e| (wide(&e.path), e)).collect();
    // Con algunos signos (², ½) el orden de Windows es incoherente y `sort_by` puede abortar.
    let sorted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| keyed.sort_by(|a, b| natural(&a.0, &b.0))));
    if sorted.is_err() {
        keyed.sort_by_cached_key(|(_, e)| e.path.to_string_lossy().to_lowercase());
    }
    keyed.into_iter().map(|(_, e)| e).collect()
}

impl Folder {
    /// Abre la carpeta de una foto, o una carpeta por su primera foto.
    pub fn open(file: &Path) -> io::Result<Folder> {
        let file = std::path::absolute(file)?;
        let meta = fs::metadata(&file)?;
        if meta.is_dir() {
            let modified = dir_time(&file);
            return Ok(Folder { modified, ..Folder::from_entries(list(&file)?, &file.join("_")) });
        }
        // Antes de listar: lo que llegue mientras tanto contará como cambio.
        let modified = file.parent().map_or(0, dir_time);
        let mut entries = file.parent().map(list).transpose().unwrap_or_default().unwrap_or_default();
        // Un archivo elegido a mano se muestra aunque no esté en la lista.
        if !entries.iter().any(|e| same_path(&e.path, &file)) {
            entries.push(entry(file.clone(), &meta));
        }
        Ok(Folder { modified, ..Folder::from_entries(entries, &file) })
    }

    /// Ordena por nombre.
    pub fn from_entries(entries: Vec<Entry>, current: &Path) -> Folder {
        let entries = by_name(entries);
        let index = entries.iter().position(|e| same_path(&e.path, current)).unwrap_or(0);
        Folder { entries, index, dir: current.parent().unwrap_or(Path::new("")).to_path_buf(), modified: 0, by_date: false }
    }

    /// Ordena por fecha o por nombre sin cambiar de foto.
    pub fn arrange(&mut self, by_date: bool) {
        if by_date == self.by_date {
            return;
        }
        self.by_date = by_date;
        let current = self.current().map(|e| e.path.clone());
        // Las de la misma fecha quedan por nombre: ese es el orden anterior.
        if by_date {
            self.entries.sort_by_key(|e| e.modified);
        } else {
            self.entries = by_name(std::mem::take(&mut self.entries));
        }
        self.index = self.entries.iter().position(|e| Some(&e.path) == current.as_ref()).unwrap_or(0);
    }

    pub fn current(&self) -> Option<&Entry> {
        self.entries.get(self.index)
    }

    /// Quita la foto actual y pasa a la siguiente, o a la anterior si era la última.
    pub fn take(&mut self) -> Option<Entry> {
        self.current()?;
        let e = self.entries.remove(self.index);
        self.index = self.index.min(self.entries.len().saturating_sub(1));
        Some(e)
    }

    /// Devuelve una foto a su sitio sin cambiar la actual. Da su posición, o `None` si es de otra carpeta.
    pub fn put_back(&mut self, e: Entry) -> Option<usize> {
        if !e.path.parent().is_some_and(|d| same_path(d, &self.dir)) {
            return None;
        }
        let name = wide(&e.path);
        let at = self.entries.partition_point(|o| {
            let date = if self.by_date { o.modified.cmp(&e.modified) } else { Order::Equal };
            date.then_with(|| natural(&wide(&o.path), &name)).is_lt()
        });
        if self.entries.get(at).is_some_and(|o| same_path(&o.path, &e.path)) {
            return Some(at);
        }
        if at <= self.index && !self.entries.is_empty() {
            self.index += 1;
        }
        self.entries.insert(at, e);
        Some(at)
    }

    /// Quita fotos que ya no deben verse.
    pub fn hide(&mut self, gone: impl Fn(&Path) -> bool) {
        let before = self.entries.iter().take(self.index).filter(|e| !gone(&e.path)).count();
        self.entries.retain(|e| !gone(&e.path));
        self.index = before.min(self.entries.len().saturating_sub(1));
    }

    /// Devuelve `false` si ya está en el extremo.
    pub fn step(&mut self, delta: isize) -> bool {
        let last = self.entries.len().saturating_sub(1);
        let next = self.index.saturating_add_signed(delta).min(last);
        let moved = next != self.index;
        self.index = next;
        moved
    }

    /// Vuelve a leer la carpeta. Si la foto actual ya no está, pasa a la vecina.
    pub fn refresh(&mut self) -> io::Result<()> {
        let modified = dir_time(&self.dir);
        let mut fresh = match list(&self.dir) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            other => other?,
        };
        // Un archivo elegido a mano puede tener una extensión que no se lista.
        if let Some(e) = self.current().filter(|e| !is_supported(&e.path))
            && let Ok(meta) = fs::metadata(&e.path)
        {
            fresh.push(entry(e.path.clone(), &meta));
        }
        let present: std::collections::HashSet<&Path> = fresh.iter().map(|e| e.path.as_path()).collect();
        let after = self.entries.iter().skip(self.index);
        let before = self.entries.iter().take(self.index).rev();
        let keep = after.chain(before).map(|e| &e.path).find(|p| present.contains(p.as_path())).cloned();
        let keep = keep.unwrap_or_else(|| self.dir.join("_"));
        let by_date = self.by_date;
        *self = Folder { modified, ..Folder::from_entries(fresh, &keep) };
        self.arrange(by_date);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU32, Ordering};

    struct TempDir(PathBuf);
    impl TempDir {
        fn new() -> TempDir {
            static N: AtomicU32 = AtomicU32::new(0);
            let n = N.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!("dioptra-folder-{}-{n}", std::process::id()));
            fs::create_dir_all(&dir).unwrap();
            TempDir(dir)
        }
        fn file(&self, name: &str) -> PathBuf {
            let p = self.0.join(name);
            fs::write(&p, b"x").unwrap();
            p
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn names(f: &Folder) -> Vec<String> {
        f.entries.iter().map(|e| e.path.file_name().unwrap().to_string_lossy().into_owned()).collect()
    }
    fn name(f: &Folder) -> String {
        f.current().unwrap().path.file_name().unwrap().to_string_lossy().into_owned()
    }

    #[test]
    fn natural_order() {
        let t = TempDir::new();
        let ten = t.file("foto10.jpg");
        t.file("foto2.jpg");
        t.file("Foto1.jpg");
        t.file("notas.txt");
        let f = Folder::open(&ten).unwrap();
        assert_eq!(names(&f), ["Foto1.jpg", "foto2.jpg", "foto10.jpg"]);
        assert_eq!(f.index, 2);
    }

    #[test]
    fn taken_photo_goes_back_in_order() {
        let t = TempDir::new();
        let two = t.file("foto2.jpg");
        t.file("Foto1.jpg");
        t.file("foto10.jpg");
        let mut f = Folder::open(&two).unwrap();
        let e = f.take().unwrap();
        assert_eq!((names(&f), f.index), (vec!["Foto1.jpg".to_string(), "foto10.jpg".into()], 1));
        assert_eq!(f.put_back(e.clone()), Some(1));
        assert_eq!((names(&f).len(), name(&f)), (3, "foto10.jpg".to_string()));
        assert_eq!(f.put_back(e), Some(1), "no se duplica");
        assert_eq!(names(&f).len(), 3);
        assert_eq!(f.take().unwrap().path.file_name().unwrap(), "foto10.jpg");
        assert_eq!(name(&f), "foto2.jpg");
        assert_eq!(f.put_back(Entry { path: "D:\\otra\\a.jpg".into(), size: 1, modified: 0, cloud_only: false }), None);
        f.hide(|p| p.ends_with("Foto1.jpg"));
        assert_eq!((names(&f).len(), name(&f)), (1, "foto2.jpg".to_string()));
        f.take();
        assert!(f.take().is_none() && f.current().is_none());
    }

    #[test]
    fn step_stops_at_ends() {
        let t = TempDir::new();
        let a = t.file("a.jpg");
        t.file("b.jpg");
        let mut f = Folder::open(&a).unwrap();
        assert!(!f.step(-1));
        assert!(f.step(1));
        assert!(!f.step(1));
        assert_eq!(name(&f), "b.jpg");
    }

    #[test]
    fn cloud_mask() {
        for a in [0x1000, 0x40000, 0x400000, 0x400020] {
            assert!(is_cloud_only(a), "{a:#x}");
        }
        assert!(!is_cloud_only(0x20));
    }

    #[test]
    fn supported_ignores_case() {
        for e in "JPG jpeg jfif jpe cr2 ARW srf sr2 dng heic heif avif webp png gif bmp tif TIFF cr3 nef raf".split(' ') {
            assert!(is_supported(Path::new(&format!("a.{e}"))), "{e}");
        }
        for e in ["a.svg", "a.txt", "a", ".jpg"] {
            assert!(!is_supported(Path::new(e)), "{e}");
        }
    }

    #[test]
    fn opens_when_case_differs() {
        let t = TempDir::new();
        t.file("a.jpg");
        t.file("B.JPG");
        let f = Folder::open(&t.0.join("b.jpg")).unwrap();
        assert_eq!((f.entries.len(), f.index), (2, 1));
    }

    #[test]
    fn missing_file_is_error() {
        let t = TempDir::new();
        assert!(Folder::open(&t.0.join("no.jpg")).is_err());
    }

    #[test]
    fn refresh_moves_to_neighbor() {
        let t = TempDir::new();
        let a = t.file("1.jpg");
        let b = t.file("2.jpg");
        let c = t.file("3.jpg");
        let mut f = Folder::open(&b).unwrap();
        t.file("0.jpg");
        f.refresh().unwrap();
        assert_eq!((name(&f).as_str(), f.index), ("2.jpg", 2));
        fs::remove_file(&b).unwrap();
        f.refresh().unwrap();
        assert_eq!(name(&f), "3.jpg");
        fs::remove_file(&c).unwrap();
        f.refresh().unwrap();
        assert_eq!(name(&f), "1.jpg");
        fs::remove_file(&a).unwrap();
        fs::remove_file(t.0.join("0.jpg")).unwrap();
        f.refresh().unwrap();
        assert!(f.current().is_none());
        assert!(!f.step(1));
    }

    #[test]
    fn opens_unicode_and_long_paths() {
        let t = TempDir::new();
        let mut dir = t.0.clone();
        for _ in 0..3 {
            dir = dir.join("ñ".repeat(100));
        }
        fs::create_dir_all(&dir).unwrap();
        let p = dir.join("niño 🏔️.jpg");
        fs::write(&p, b"x").unwrap();
        assert!(p.to_string_lossy().encode_utf16().count() > 260);
        let f = Folder::open(&p).unwrap();
        assert_eq!(name(&f), "niño 🏔️.jpg");
    }

    #[test]
    fn hand_picked_file_survives_a_refresh() {
        let t = TempDir::new();
        let odd = t.file("m.raro");
        t.file("a.jpg");
        t.file("z.jpg");
        let mut f = Folder::open(&odd).unwrap();
        f.refresh().unwrap();
        assert_eq!((name(&f).as_str(), f.entries.len()), ("m.raro", 3));
        fs::remove_file(&odd).unwrap();
        f.refresh().unwrap();
        assert_eq!(name(&f), "z.jpg");
    }

    #[test]
    fn inconsistent_names_do_not_break_sorting() {
        // Windows no ordena de forma coherente los nombres que mezclan cifras con estos signos.
        let signs = ['1', '2', '0', '²', '½', '³', 'a', '-', '¼'];
        let mut seed = 7u32;
        let mut next = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 16) as usize
        };
        for _ in 0..20 {
            let entries: Vec<Entry> = (0..300)
                .map(|_| {
                    let name: String = (0..1 + next() % 6).map(|_| signs[next() % signs.len()]).collect();
                    Entry { path: format!("C:/f/{name}.jpg").into(), size: 1, modified: 0, cloud_only: false }
                })
                .collect();
            let current = entries[5].path.clone();
            let f = Folder::from_entries(entries, &current);
            assert_eq!(f.entries.len(), 300);
            assert_eq!(f.current().unwrap().path, current);
        }
    }

    #[test]
    fn opens_a_whole_folder() {
        let t = TempDir::new();
        t.file("b10.jpg");
        t.file("b2.jpg");
        t.file("notas.txt");
        let f = Folder::open(&t.0).unwrap();
        assert_eq!((name(&f).as_str(), f.entries.len(), f.dir.as_path()), ("b2.jpg", 2, t.0.as_path()));
        let empty = t.0.join("vacía");
        fs::create_dir(&empty).unwrap();
        assert!(Folder::open(&empty).unwrap().current().is_none());
    }

    #[test]
    fn notices_new_files() {
        let t = TempDir::new();
        let a = t.file("a.jpg");
        let mut f = Folder::open(&a).unwrap();
        assert!(!has_changed(&f.dir, f.modified));
        std::thread::sleep(std::time::Duration::from_millis(20));
        t.file("b.jpg");
        assert!(has_changed(&f.dir, f.modified));
        f.refresh().unwrap();
        assert!(!has_changed(&f.dir, f.modified));
        // Una unidad desconectada no cuenta como cambio.
        assert!(!has_changed(&t.0.join("no"), f.modified));
    }

    /// Fotos con su fecha, en una carpeta que no existe.
    fn dated(photos: &[(&str, u64)], current: &str) -> Folder {
        let path = |n: &str| Path::new("C:\\f").join(n);
        let all = photos.iter().map(|(n, d)| Entry { path: path(n), size: 1, modified: *d, cloud_only: false });
        Folder::from_entries(all.collect(), &path(current))
    }

    #[test]
    fn date_order_keeps_the_photo_and_breaks_ties_by_name() {
        let mut f = dated(&[("a.jpg", 30), ("b10.jpg", 20), ("b2.jpg", 20), ("c.jpg", 10)], "a.jpg");
        f.arrange(true);
        assert_eq!((names(&f).join(" "), name(&f)), ("c.jpg b2.jpg b10.jpg a.jpg".into(), "a.jpg".into()));
        f.arrange(false);
        assert_eq!((names(&f).join(" "), name(&f)), ("a.jpg b2.jpg b10.jpg c.jpg".into(), "a.jpg".into()));
        let mut empty = dated(&[], "a.jpg");
        empty.arrange(true);
        assert!(empty.current().is_none());
    }

    #[test]
    fn taken_photo_goes_back_in_date_order() {
        let mut f = dated(&[("a.jpg", 30), ("b.jpg", 20), ("c.jpg", 10)], "b.jpg");
        f.arrange(true);
        let e = f.take().unwrap();
        assert_eq!(name(&f), "a.jpg", "sigue la siguiente en fecha");
        assert_eq!(f.put_back(e.clone()), Some(1));
        assert_eq!(f.put_back(e), Some(1), "no se duplica");
        assert_eq!((names(&f).join(" "), name(&f)), ("c.jpg b.jpg a.jpg".into(), "a.jpg".into()));
    }

    #[test]
    fn refresh_keeps_the_date_order() {
        let t = TempDir::new();
        let a = t.file("a.jpg");
        let set = |p: &Path, secs| {
            let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs);
            fs::File::options().write(true).open(p).unwrap().set_modified(time).unwrap();
        };
        set(&a, 3_000_000);
        set(&t.file("b.jpg"), 2_000_000);
        let mut f = Folder::open(&a).unwrap();
        f.arrange(true);
        set(&t.file("c.jpg"), 1_000_000);
        f.refresh().unwrap();
        assert_eq!((names(&f).join(" "), name(&f)), ("c.jpg b.jpg a.jpg".into(), "a.jpg".into()));
    }
}
