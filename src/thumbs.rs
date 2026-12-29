//! Miniaturas de la tira. Las de archivos en la nube salen solo de la caché de Windows.

use std::ops::Range;
use std::os::windows::fs::MetadataExt;
use std::path::Path;
use std::sync::Arc;

use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::{DeleteObject, HPALETTE};
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::UI::Shell::*;
use windows::core::{HSTRING, Result};

use crate::decode::{ColorSource, Detail, Picture, decode, is_tiff_raw, with_factory};
use crate::folder::{Entry, is_cloud_only};
use crate::worker::MAX_SIDE;

const KEEP: usize = 200;

/// Miniaturas ya creadas. Las que fallaron se recuerdan para no repetirlas.
#[derive(Default)]
pub struct Thumbs {
    /// De la más antigua a la más reciente.
    items: Vec<(Entry, Option<Arc<Picture>>)>,
}

impl Thumbs {
    pub fn get(&self, e: &Entry) -> Option<Arc<Picture>> {
        self.items.iter().find(|(k, _)| k == e)?.1.clone()
    }

    pub fn insert(&mut self, e: Entry, pic: Option<Arc<Picture>>) {
        self.items.retain(|(k, _)| k.path != e.path);
        self.items.push((e, pic));
        if self.items.len() > KEEP {
            self.items.remove(0);
        }
    }

    /// Las que faltan de `range`, primero las más cercanas a la foto actual.
    pub fn missing(&self, entries: &[Entry], range: Range<usize>, index: usize) -> Vec<Entry> {
        let mut ids: Vec<usize> = range.collect();
        ids.sort_by_key(|i| i.abs_diff(index));
        ids.into_iter()
            .filter_map(|i| entries.get(i))
            .filter(|e| !self.items.iter().any(|(k, _)| k == *e))
            .cloned()
            .collect()
    }
}

/// `shell(ruta, solo_caché)` pide la miniatura a Windows; `open` decodifica el archivo.
fn thumbnail_with(
    e: &Entry,
    shell: impl Fn(&Path, bool) -> Option<Picture>,
    open: impl Fn(&Path) -> Option<Picture>,
) -> Option<Picture> {
    if e.cloud_only {
        return shell(&e.path, true);
    }
    // Windows entrega sin girar las miniaturas de los RAW verticales.
    if e.path.extension().is_some_and(|x| is_tiff_raw(&x.to_string_lossy())) {
        open(&e.path).or_else(|| shell(&e.path, false))
    } else {
        shell(&e.path, false).or_else(|| open(&e.path))
    }
}

pub fn thumbnail(e: &Entry, side: u32) -> Option<Picture> {
    // La foto pudo quedarse solo en la nube después de leer la carpeta.
    let cloud_only = e.cloud_only || is_cloud_only(std::fs::metadata(&e.path).ok()?.file_attributes());
    thumbnail_with(
        &Entry { cloud_only, ..e.clone() },
        |path, only_cache| shell_thumbnail(path, side, only_cache).ok(),
        |path| decode(path, Detail::Fit { w: side, h: side }, MAX_SIDE).ok(),
    )
}

fn shell_thumbnail(path: &Path, side: u32, only_cache: bool) -> Result<Picture> {
    with_factory(|f| unsafe {
        let item: IShellItemImageFactory = SHCreateItemFromParsingName(&HSTRING::from(path), None)?;
        let flags = if only_cache { SIIGBF_THUMBNAILONLY | SIIGBF_INCACHEONLY } else { SIIGBF_THUMBNAILONLY };
        let handle = item.GetImage(SIZE { cx: side as i32, cy: side as i32 }, flags)?;
        let source = f.CreateBitmapFromHBITMAP(handle, HPALETTE::default(), WICBitmapIgnoreAlpha);
        let _ = DeleteObject(handle.into());
        let source = source?;
        let (mut w, mut h) = (0, 0);
        source.GetSize(&mut w, &mut h)?;
        let c = f.CreateFormatConverter()?;
        c.Initialize(
            &source,
            &GUID_WICPixelFormat32bppPBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )?;
        let mut bgra = vec![0; w as usize * h as usize * 4];
        c.CopyPixels(std::ptr::null(), w * 4, &mut bgra)?;
        Ok(Picture { w, h, bgra, full_w: w, full_h: h, color: ColorSource::Srgb, reduced: false })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn entry(i: usize, cloud_only: bool) -> Entry {
        Entry { path: format!("C:/fotos/{i}.jpg").into(), size: 1, modified: 0, cloud_only }
    }
    fn pic() -> Picture {
        Picture { w: 1, h: 1, bgra: vec![0; 4], full_w: 1, full_h: 1, color: ColorSource::Srgb, reduced: false }
    }

    #[test]
    fn cloud_thumbnail_never_opens_file() {
        let (opened, cache_only) = (Cell::new(0), Cell::new(None));
        let shell = |_: &Path, only: bool| {
            cache_only.set(Some(only));
            None
        };
        let open = |_: &Path| {
            opened.set(opened.get() + 1);
            Some(pic())
        };
        assert_eq!(thumbnail_with(&entry(0, true), shell, open), None);
        assert_eq!((opened.get(), cache_only.get()), (0, Some(true)));
        // Un archivo local sin miniatura en Windows sí se abre.
        assert!(thumbnail_with(&entry(0, false), shell, open).is_some());
        assert_eq!((opened.get(), cache_only.get()), (1, Some(false)));
    }

    /// Windows entrega sin girar las miniaturas de los RAW verticales.
    #[test]
    fn raw_uses_its_own_preview_first() {
        let asked = Cell::new(false);
        let shell = |_: &Path, _: bool| {
            asked.set(true);
            Some(pic())
        };
        let raw = Entry { path: "C:/fotos/a.CR2".into(), size: 1, modified: 0, cloud_only: false };
        assert!(thumbnail_with(&raw, shell, |_| Some(pic())).is_some());
        assert!(!asked.get());
        assert!(thumbnail_with(&raw, shell, |_| None).is_some(), "si no se puede, vale la de Windows");
    }

    #[test]
    fn strip_of_6000_requests_only_visible() {
        let entries: Vec<Entry> = (0..6000).map(|i| entry(i, false)).collect();
        let t = Thumbs::default();
        let missing = t.missing(&entries, 2990..3010, 3000);
        assert_eq!(missing.len(), 20);
        assert_eq!(missing[0], entries[3000], "primero la foto actual");
        assert!(missing[1..3].contains(&entries[2999]) && missing[1..3].contains(&entries[3001]));
    }

    #[test]
    fn known_thumbnails_are_not_requested_again() {
        let mut entries: Vec<Entry> = (0..3).map(|i| entry(i, i == 1)).collect();
        let mut t = Thumbs::default();
        t.insert(entries[0].clone(), Some(Arc::new(pic())));
        t.insert(entries[1].clone(), None);
        assert_eq!(t.missing(&entries, 0..3, 0), [entries[2].clone()]);
        assert!(t.get(&entries[0]).is_some() && t.get(&entries[1]).is_none());
        // Al descargarse la foto ya se puede crear su miniatura.
        entries[1].cloud_only = false;
        assert_eq!(t.missing(&entries, 0..2, 0), [entries[1].clone()]);
    }

    #[test]
    fn keeps_the_last_200() {
        let mut t = Thumbs::default();
        for i in 0..250 {
            t.insert(entry(i, false), Some(Arc::new(pic())));
        }
        assert!(t.get(&entry(49, false)).is_none());
        assert!(t.get(&entry(50, false)).is_some() && t.get(&entry(249, false)).is_some());
    }

    #[test]
    fn makes_a_real_thumbnail() {
        let path = std::env::temp_dir().join(format!("dioptra-mini-{}.jpg", std::process::id()));
        let jpeg =
            crate::decode::sample::encode(&GUID_ContainerFormatJpeg, 600, 400, |_, _| [0, 0, 255]);
        std::fs::write(&path, jpeg).unwrap();
        let t = thumbnail(&Entry { path: path.clone(), size: 1, modified: 0, cloud_only: false }, 120);
        std::fs::remove_file(&path).unwrap();
        let t = t.unwrap();
        assert!(t.w <= 120 && t.h <= 120 && t.w > t.h, "{}x{}", t.w, t.h);
        assert_eq!(t.bgra.len(), (t.w * t.h * 4) as usize);
        let px = &t.bgra[..4];
        assert!(px[0] < 10 && px[2] > 245 && px[3] == 255, "{px:?}");
    }
}
