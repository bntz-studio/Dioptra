//! Decodifica una imagen a BGRA ya orientada y del tamaño pedido.

use std::fs::{self, File};
use std::io::{self, BufReader, Cursor, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::Arc;

use windows::Win32::Foundation::{WINCODEC_ERR_COMPONENTNOTFOUND, WINCODEC_ERR_UNKNOWNIMAGEFORMAT};
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoIncrementMTAUsage};
use windows::core::Interface;

use crate::{metadata, tiff};

/// Límite de píxeles en memoria (unos 480 MB).
const MAX_PIXELS: u64 = 120_000_000;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Detail {
    Fit { w: u32, h: u32 },
    Full,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ColorSource {
    Srgb,
    AdobeRgb,
    Icc(Arc<[u8]>),
}

/// Píxeles premultiplicados. `full_*` es el tamaño original, ya orientado.
#[derive(Debug, PartialEq)]
pub struct Picture {
    pub w: u32,
    pub h: u32,
    pub bgra: Vec<u8>,
    pub full_w: u32,
    pub full_h: u32,
    pub color: ColorSource,
    /// El RAW solo contenía una vista previa pequeña.
    pub reduced: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodeError {
    Missing,
    Unsupported,
    Corrupt,
}

thread_local! {
    static FACTORY: windows::core::Result<IWICImagingFactory> = unsafe {
        // COM queda activo todo el proceso. Si se apagara al terminar el último hilo,
        // soltar después esta fábrica cerraría el programa de golpe.
        static COM: std::sync::Once = std::sync::Once::new();
        COM.call_once(|| drop(CoIncrementMTAUsage()));
        CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
    };
}

pub fn with_factory<T>(f: impl FnOnce(&IWICImagingFactory) -> windows::core::Result<T>) -> windows::core::Result<T> {
    FACTORY.with(|x| f(x.as_ref().map_err(|e| e.clone())?))
}

/// Tamaño que cabe en `bounds` sin deformar ni ampliar.
pub fn fit_size(src: (u32, u32), bounds: (u32, u32)) -> (u32, u32) {
    let scale = (bounds.0 as f64 / src.0 as f64).min(bounds.1 as f64 / src.1 as f64).min(1.0);
    let side = |v: u32| ((v as f64 * scale).round() as u32).max(1);
    (side(src.0), side(src.1))
}

fn target_size(src: (u32, u32), detail: Detail, max_side: u32) -> (u32, u32) {
    let (w, h) = match detail {
        Detail::Fit { w, h } => fit_size(src, (w.min(max_side), h.min(max_side))),
        Detail::Full => fit_size(src, (max_side, max_side)),
    };
    let pixels = w as u64 * h as u64;
    if pixels <= MAX_PIXELS {
        return (w, h);
    }
    let k = (MAX_PIXELS as f64 / pixels as f64).sqrt();
    (((w as f64 * k) as u32).max(1), ((h as f64 * k) as u32).max(1))
}

/// Aplica una orientación EXIF (1 a 8).
pub fn orient(src: Vec<u8>, w: u32, h: u32, orientation: u16) -> (Vec<u8>, u32, u32) {
    if !(2..=8).contains(&orientation) {
        return (src, w, h);
    }
    const BLOCK: usize = 32;
    let (sw, sh) = (w as usize, h as usize);
    let (dw, dh) = if orientation >= 5 { (sh, sw) } else { (sw, sh) };
    let mut out = vec![0u8; src.len()];
    let (from, _) = src.as_chunks::<4>();
    let (to, _) = out.as_chunks_mut::<4>();
    // Por bloques, para que girar 90° no salte por toda la memoria.
    for by in (0..dh).step_by(BLOCK) {
        for bx in (0..dw).step_by(BLOCK) {
            for y in by..(by + BLOCK).min(dh) {
                for x in bx..(bx + BLOCK).min(dw) {
                    let (sx, sy) = match orientation {
                        2 => (sw - 1 - x, y),
                        3 => (sw - 1 - x, sh - 1 - y),
                        4 => (x, sh - 1 - y),
                        5 => (y, x),
                        6 => (y, sh - 1 - x),
                        7 => (sw - 1 - y, sh - 1 - x),
                        _ => (sw - 1 - y, x),
                    };
                    to[y * dw + x] = from[sy * sw + sx];
                }
            }
        }
    }
    (out, dw as u32, dh as u32)
}

/// Orientación y si el EXIF indica Adobe RGB.
fn exif_hints(bytes: &[u8]) -> (u16, bool) {
    let Ok(e) = exif::Reader::new().read_from_container(&mut Cursor::new(bytes)) else { return (1, false) };
    let orientation = e
        .get_field(exif::Tag::Orientation, exif::In::PRIMARY)
        .and_then(|f| f.value.get_uint(0))
        .filter(|o| (1..=8).contains(o))
        .unwrap_or(1) as u16;
    (orientation, metadata::is_adobe(&e))
}

unsafe fn color_of(f: &IWICImagingFactory, frame: &IWICBitmapFrameDecode) -> windows::core::Result<ColorSource> {
    unsafe {
        let mut count = 0;
        frame.GetColorContexts(&mut [], &mut count)?;
        let mut contexts = Vec::new();
        for _ in 0..count.min(8) {
            contexts.push(Some(f.CreateColorContext()?));
        }
        if contexts.is_empty() {
            return Ok(ColorSource::Srgb);
        }
        frame.GetColorContexts(&mut contexts, &mut count)?;
        let mut color = ColorSource::Srgb;
        for c in contexts.iter().flatten() {
            let kind = c.GetType()?;
            if kind == WICColorContextProfile {
                let mut len = 0;
                // Preguntar el tamaño devuelve "búfer insuficiente", pero lo deja en `len`.
                let _ = c.GetProfileBytes(&mut [], &mut len);
                let mut data = vec![0; len as usize];
                c.GetProfileBytes(&mut data, &mut len)?;
                return Ok(if metadata::is_rgb(&data) { ColorSource::Icc(data.into()) } else { ColorSource::Srgb });
            }
            if kind == WICColorContextExifColorSpace && c.GetExifColorSpace()? == 2 {
                color = ColorSource::AdobeRgb;
            }
        }
        Ok(color)
    }
}

fn wic(bytes: &[u8], orientation: u16, detail: Detail, max_side: u32) -> Result<Picture, DecodeError> {
    with_factory(|f| unsafe {
        let stream = f.CreateStream()?;
        stream.InitializeFromMemory(bytes)?;
        let decoder = f.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?;
        let frame = decoder.GetFrame(0)?;
        let (mut sw, mut sh) = (0, 0);
        frame.GetSize(&mut sw, &mut sh)?;
        if sw == 0 || sh == 0 {
            return Err(WINCODEC_ERR_UNKNOWNIMAGEFORMAT.into());
        }
        let turned = orientation >= 5;
        let detail = match detail {
            Detail::Fit { w, h } if turned => Detail::Fit { w: h, h: w },
            d => d,
        };
        let (w, h) = target_size((sw, sh), detail, max_side);
        // Escalar directamente el marco permite a JPEG decodificar ya reducido.
        let source: IWICBitmapSource = if (w, h) == (sw, sh) {
            frame.cast()?
        } else {
            let scaler = f.CreateBitmapScaler()?;
            scaler.Initialize(&frame, w, h, WICBitmapInterpolationModeFant)?;
            scaler.cast()?
        };
        let converter = f.CreateFormatConverter()?;
        converter.Initialize(
            &source,
            &GUID_WICPixelFormat32bppPBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )?;
        let mut bgra = vec![0; w as usize * h as usize * 4];
        converter.CopyPixels(std::ptr::null(), w * 4, &mut bgra)?;
        let color = color_of(f, &frame).unwrap_or(ColorSource::Srgb);
        let (bgra, w, h) = orient(bgra, w, h, orientation);
        let (full_w, full_h) = if turned { (sh, sw) } else { (sw, sh) };
        Ok(Picture { w, h, bgra, full_w, full_h, color, reduced: false })
    })
    .map_err(|e| match e.code() {
        WINCODEC_ERR_COMPONENTNOTFOUND | WINCODEC_ERR_UNKNOWNIMAGEFORMAT => DecodeError::Unsupported,
        _ => DecodeError::Corrupt,
    })
}

/// RAW con estructura TIFF, cuya vista previa se lee sin los códecs de Windows.
pub fn is_tiff_raw(ext: &str) -> bool {
    ["arw", "srf", "sr2", "cr2", "dng", "nef"].iter().any(|e| ext.eq_ignore_ascii_case(e))
}

fn decode_from<R: Read + Seek>(mut r: R, ext: &str, detail: Detail, max_side: u32) -> Result<Picture, DecodeError> {
    let io = |e: io::Error| if e.kind() == io::ErrorKind::NotFound { DecodeError::Missing } else { DecodeError::Corrupt };
    let ext = ext.to_ascii_lowercase();
    if is_tiff_raw(&ext)
        && let Ok(info) = tiff::inspect(&mut r)
        && let Some(p) = info.preview
    {
        let mut bytes = vec![0; p.len as usize];
        r.seek(SeekFrom::Start(p.offset)).map_err(io)?;
        r.read_exact(&mut bytes).map_err(io)?;
        let mut pic = wic(&bytes, info.orientation, detail, max_side)?;
        if info.adobe_rgb && pic.color == ColorSource::Srgb {
            pic.color = ColorSource::AdobeRgb;
        }
        pic.reduced = p.width.max(p.height) as u64 * 5 < info.sensor_long_side as u64 * 4;
        return Ok(pic);
    }
    let mut bytes = Vec::new();
    r.seek(SeekFrom::Start(0)).map_err(io)?;
    r.read_to_end(&mut bytes).map_err(io)?;
    // Los códecs HEIF, AVIF y RAW de Windows ya entregan la imagen orientada.
    let (orientation, adobe) = if needs_orientation(&bytes, &ext) { exif_hints(&bytes) } else { (1, false) };
    let mut pic = wic(&bytes, orientation, detail, max_side)?;
    if adobe && pic.color == ColorSource::Srgb {
        pic.color = ColorSource::AdobeRgb;
    }
    if matches!(ext.as_str(), "heic" | "heif" | "avif")
        && let Some(icc) = metadata::heif_profile(&bytes).filter(|p| metadata::is_rgb(p))
    {
        pic.color = ColorSource::Icc(icc.into());
    }
    Ok(pic)
}

pub fn decode(path: &Path, detail: Detail, max_side: u32) -> Result<Picture, DecodeError> {
    let file = File::open(path).map_err(|_| match fs::exists(path) {
        Ok(true) => DecodeError::Corrupt,
        _ => DecodeError::Missing,
    })?;
    let ext = path.extension().unwrap_or_default().to_string_lossy();
    decode_from(BufReader::new(file), &ext, detail, max_side)
}

#[cfg(test)]
fn decode_bytes(bytes: Vec<u8>, ext: &str, detail: Detail, max_side: u32) -> Result<Picture, DecodeError> {
    decode_from(Cursor::new(bytes), ext, detail, max_side)
}

/// Codifica imágenes reales con WIC para las pruebas.
#[cfg(test)]
pub mod sample {
    use super::*;
    use windows::Win32::System::Com::STREAM_SEEK_SET;
    use windows::Win32::UI::Shell::SHCreateMemStream;
    use windows::core::GUID;

    /// `pixel(x, y)` devuelve BGR.
    pub fn encode(format: &GUID, w: u32, h: u32, pixel: impl Fn(u32, u32) -> [u8; 3]) -> Vec<u8> {
        let data: Vec<u8> = (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).flat_map(|(x, y)| pixel(x, y)).collect();
        with_factory(|f| unsafe {
            let stream = SHCreateMemStream(None).unwrap();
            let enc = f.CreateEncoder(format, std::ptr::null())?;
            enc.Initialize(&stream, WICBitmapEncoderNoCache)?;
            let mut frame = None;
            enc.CreateNewFrame(&mut frame, std::ptr::null_mut())?;
            let frame = frame.unwrap();
            frame.Initialize(None)?;
            frame.SetSize(w, h)?;
            let mut pf = GUID_WICPixelFormat24bppBGR;
            frame.SetPixelFormat(&mut pf)?;
            assert_eq!(pf, GUID_WICPixelFormat24bppBGR);
            // Las filas de este formato no necesitan relleno al pasar el paso explícito.
            frame.WritePixels(h, w * 3, &data)?;
            frame.Commit()?;
            enc.Commit()?;
            stream.Seek(0, STREAM_SEEK_SET, None)?;
            let mut out = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                let mut n = 0;
                stream.Read(buf.as_mut_ptr().cast(), buf.len() as u32, Some(&mut n)).ok()?;
                if n == 0 {
                    return Ok(out);
                }
                out.extend(&buf[..n as usize]);
            }
        })
        .unwrap()
    }

    /// Inserta un bloque EXIF con la orientación tras el inicio del JPEG.
    pub fn with_orientation(jpeg: &[u8], o: u8) -> Vec<u8> {
        let mut out = vec![0xFF, 0xD8, 0xFF, 0xE1, 0, 34];
        out.extend(b"Exif\0\0II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0");
        out.extend([o, 0, 0, 0, 0, 0, 0, 0]);
        out.extend(&jpeg[2..]);
        out
    }
}

/// El códec de Windows entrega la imagen sin girar y hay que aplicar la orientación.
fn needs_orientation(bytes: &[u8], ext: &str) -> bool {
    // La extensión puede mentir: HEIC y AVIF empiezan por `ftyp`, y Windows ya los gira.
    if bytes.get(4..8) == Some(b"ftyp") {
        return false;
    }
    bytes.starts_with(&[0xFF, 0xD8]) || matches!(ext, "jpg" | "jpeg" | "jfif" | "jpe" | "tif" | "tiff" | "png" | "webp")
}

#[cfg(test)]
mod tests {
    use super::sample::{encode, with_orientation};
    use super::*;
    use crate::tiff::sample::Tiff;

    const FIT: Detail = Detail::Fit { w: 1920, h: 1200 };
    const RED: [u8; 3] = [0, 0, 255];
    const BLUE: [u8; 3] = [255, 0, 0];

    fn at(p: &Picture, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * p.w + x) * 4) as usize;
        p.bgra[i..i + 4].try_into().unwrap()
    }
    fn near(a: [u8; 4], b: [u8; 3]) -> bool {
        a[3] == 255 && (0..3).all(|i| a[i].abs_diff(b[i]) <= 3)
    }
    /// Mitad izquierda roja, derecha azul.
    fn halves(w: u32) -> impl Fn(u32, u32) -> [u8; 3] {
        move |x, _| if x < w / 2 { RED } else { BLUE }
    }
    fn go(bytes: Vec<u8>, ext: &str, d: Detail, max: u32) -> Result<Picture, DecodeError> {
        decode_bytes(bytes, ext, d, max)
    }

    #[test]
    fn fit_keeps_ratio() {
        assert_eq!(fit_size((6000, 4000), (1920, 1200)), (1800, 1200));
        assert_eq!(fit_size((100, 50), (1920, 1200)), (100, 50));
        assert_eq!(fit_size((50000, 2), (1000, 1000)), (1000, 1));
    }

    #[test]
    fn decodes_jpeg_png_bmp_tiff() {
        let all = [
            (GUID_ContainerFormatJpeg, "jpg"),
            (GUID_ContainerFormatPng, "png"),
            (GUID_ContainerFormatBmp, "bmp"),
            (GUID_ContainerFormatTiff, "tif"),
        ];
        for (format, ext) in all {
            let p = go(encode(&format, 64, 32, halves(64)), ext, FIT, 16384).unwrap();
            assert_eq!((p.w, p.h, p.full_w, p.full_h, p.reduced), (64, 32, 64, 32, false), "{ext}");
            assert!(near(at(&p, 4, 4), RED) && near(at(&p, 60, 28), BLUE), "{ext}");
        }
    }

    #[test]
    fn scales_down_to_fit() {
        let j = encode(&GUID_ContainerFormatJpeg, 1600, 800, halves(1600));
        let p = go(j, "jpg", Detail::Fit { w: 400, h: 400 }, 16384).unwrap();
        assert_eq!((p.w, p.h, p.full_w, p.full_h), (400, 200, 1600, 800));
        assert!(near(at(&p, 10, 10), RED) && near(at(&p, 390, 190), BLUE));
    }

    #[test]
    fn applies_exif_orientation() {
        let j = encode(&GUID_ContainerFormatJpeg, 48, 16, halves(48));
        // Orientación, dimensiones y dónde queda la mitad roja (arriba-izquierda del original).
        for (o, size, red, blue) in [
            (1, (48, 16), (2, 2), (45, 2)),
            (3, (48, 16), (45, 13), (2, 2)),
            (6, (16, 48), (2, 2), (2, 45)),
            (8, (16, 48), (2, 45), (2, 2)),
        ] {
            let p = go(with_orientation(&j, o), if o == 6 { "jfif" } else { "jpg" }, FIT, 16384).unwrap();
            assert_eq!((p.w, p.h), size, "orientación {o}");
            assert_eq!((p.full_w, p.full_h), size);
            assert!(near(at(&p, red.0, red.1), RED) && near(at(&p, blue.0, blue.1), BLUE), "orientación {o}");
        }
    }

    #[test]
    fn orientation_depends_on_the_content() {
        let heic = b"\0\0\0\x18ftypheic\0\0\0\0";
        assert!(!needs_orientation(heic, "jpg"), "HEIC renombrado: Windows ya lo gira");
        assert!(!needs_orientation(heic, "heic"));
        assert!(needs_orientation(b"\xFF\xD8\xFF\xE1", "heic"), "JPEG renombrado");
        assert!(needs_orientation(b"\xFF\xD8\xFF\xE1", "jfif"));
        assert!(needs_orientation(b"II*\0", "tif") && !needs_orientation(b"II*\0", "nef"));
    }

    #[test]
    fn orientation_table_is_exact() {
        // 1 2 3 / 4 5 6
        let src: Vec<u8> = (1..=6u8).flat_map(|v| [v; 4]).collect();
        for (o, want) in [
            (1, [1, 2, 3, 4, 5, 6]),
            (2, [3, 2, 1, 6, 5, 4]),
            (3, [6, 5, 4, 3, 2, 1]),
            (4, [4, 5, 6, 1, 2, 3]),
            (5, [1, 4, 2, 5, 3, 6]),
            (6, [4, 1, 5, 2, 6, 3]),
            (7, [6, 3, 5, 2, 4, 1]),
            (8, [3, 6, 2, 5, 1, 4]),
        ] {
            let (px, w, h) = orient(src.clone(), 3, 2, o);
            assert_eq!((w, h), if o >= 5 { (2, 3) } else { (3, 2) });
            assert_eq!(px.chunks(4).map(|c| c[0]).collect::<Vec<_>>(), want, "orientación {o}");
        }
    }

    #[test]
    fn rotated_photo_fits_rotated_bounds() {
        let j = with_orientation(&encode(&GUID_ContainerFormatJpeg, 800, 400, halves(800)), 6);
        let p = go(j, "jpg", Detail::Fit { w: 1000, h: 400 }, 16384).unwrap();
        assert_eq!((p.w, p.h), (200, 400));
    }

    #[test]
    fn limits_to_max_side() {
        let b = encode(&GUID_ContainerFormatBmp, 5000, 100, |_, _| RED);
        let p = go(b, "bmp", Detail::Full, 1000).unwrap();
        assert_eq!((p.w, p.h, p.full_w, p.full_h), (1000, 20, 5000, 100));
    }

    fn raw(jpeg: &[u8], orientation: u32, sensor: u32) -> Vec<u8> {
        let mut t = Tiff::new(true);
        let o = t.blob(jpeg);
        let sub = t.ifd(&[(259, &[7]), (273, &[o]), (279, &[jpeg.len() as u32])], 0);
        let i = t.ifd(&[(256, &[sensor]), (257, &[10]), (274, &[orientation]), (330, &[sub])], 0);
        t.finish(i)
    }

    #[test]
    fn raw_uses_embedded_jpeg_and_raw_orientation_once() {
        // El JPEG interior también declara la orientación: no debe girarse dos veces.
        let j = with_orientation(&encode(&GUID_ContainerFormatJpeg, 48, 16, halves(48)), 6);
        let p = go(raw(&j, 6, 48), "ARW", FIT, 16384).unwrap();
        assert_eq!((p.w, p.h, p.reduced), (16, 48, false));
        assert!(near(at(&p, 2, 2), RED) && near(at(&p, 2, 45), BLUE));
    }

    #[test]
    fn small_preview_is_reduced() {
        let j = encode(&GUID_ContainerFormatJpeg, 1024, 683, |_, _| RED);
        assert!(go(raw(&j, 1, 6096), "dng", FIT, 16384).unwrap().reduced);
    }

    /// JPEG cuyo EXIF solo indica el índice de interoperabilidad `R03`.
    fn adobe_jpeg() -> Vec<u8> {
        let jpeg = encode(&GUID_ContainerFormatJpeg, 16, 16, |_, _| RED);
        let mut t = Tiff::new(true);
        let interop = t.ifd(&[(1, &[u32::from_le_bytes(*b"R03\0")])], 0);
        let exif = t.ifd(&[(0xA005, &[interop])], 0);
        let main = t.ifd(&[(0x8769, &[exif])], 0);
        let mut tiff = t.finish(main);
        // El índice es texto, no un número.
        tiff[interop as usize + 4] = 2;
        tiff[interop as usize + 6] = 4;
        let mut out = vec![0xFF, 0xD8, 0xFF, 0xE1];
        out.extend((tiff.len() as u16 + 8).to_be_bytes());
        out.extend(b"Exif\0\0");
        out.extend(tiff);
        out.extend(&jpeg[2..]);
        out
    }

    #[test]
    fn adobe_rgb_without_icc() {
        assert_eq!(go(adobe_jpeg(), "jpg", FIT, 16384).unwrap().color, ColorSource::AdobeRgb);
        let plain = encode(&GUID_ContainerFormatJpeg, 16, 16, |_, _| RED);
        assert_eq!(go(plain, "jpg", FIT, 16384).unwrap().color, ColorSource::Srgb);
    }

    #[test]
    fn embedded_profile_is_used() {
        let jpeg = encode(&GUID_ContainerFormatJpeg, 16, 16, |_, _| RED);
        let with = |icc: &[u8]| {
            let mut out = vec![0xFF, 0xD8, 0xFF, 0xE2];
            out.extend((icc.len() as u16 + 16).to_be_bytes());
            out.extend(b"ICC_PROFILE\0\x01\x01");
            out.extend(icc);
            out.extend(&jpeg[2..]);
            go(out, "jpg", FIT, 16384).unwrap().color
        };
        let rgb = metadata::sample::profile(b"RGB ", b"");
        assert_eq!(with(&rgb), ColorSource::Icc(rgb.into()));
        assert_eq!(with(&metadata::sample::profile(b"CMYK", b"")), ColorSource::Srgb);
    }

    /// La vista previa de un RAW no lleva EXIF: el espacio de color está en el propio RAW.
    #[test]
    fn raw_color_space_comes_from_the_raw() {
        let jpeg = encode(&GUID_ContainerFormatJpeg, 32, 16, |_, _| RED);
        for by_index in [true, false] {
            let mut t = Tiff::new(true);
            let at = t.blob(&jpeg);
            let interop = t.ifd(&[(1, &[u32::from_le_bytes(*b"R03\0")])], 0);
            let exif = if by_index { t.ifd(&[(0xA005, &[interop])], 0) } else { t.ifd(&[(0xA001, &[2])], 0) };
            let main = t.ifd(&[(273, &[at]), (279, &[jpeg.len() as u32]), (0x8769, &[exif])], 0);
            assert_eq!(go(t.finish(main), "cr2", FIT, 16384).unwrap().color, ColorSource::AdobeRgb, "{by_index}");
        }
    }

    #[test]
    fn garbage_and_truncated_are_errors() {
        assert!(go(b"no soy una foto".to_vec(), "jpg", FIT, 16384).is_err());
        assert!(go(b"no soy una foto".to_vec(), "arw", FIT, 16384).is_err());
        assert!(go(Vec::new(), "jpg", FIT, 16384).is_err());
        let png = encode(&GUID_ContainerFormatPng, 64, 64, |x, y| [x as u8 * 3, y as u8 * 3, (x * y) as u8]);
        assert!(go(png[..60].to_vec(), "png", FIT, 16384).is_err());
    }

    #[test]
    fn missing_is_missing() {
        assert_eq!(decode(Path::new("Z:/no/existe.jpg"), FIT, 16384).err(), Some(DecodeError::Missing));
    }
}
