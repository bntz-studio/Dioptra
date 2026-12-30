//! Datos de la foto: EXIF, perfil de color e histograma.

use std::fs::File;
use std::io::{BufReader, Cursor, Read, Seek, SeekFrom};
use std::path::Path;

use exif::{In, Tag, Value};

use crate::decode::{ColorSource, Picture};
use crate::focus_point::{self, FocusPoint};

/// Un RAW guarda sus datos al principio; así no se leen los 50 MB del archivo.
const RAW_HEAD: u64 = 2 << 20;

/// Datos ya listos para mostrar. `None` si la foto no los tiene.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Exif {
    pub camera: Option<String>,
    pub lens: Option<String>,
    pub focal: Option<String>,
    pub aperture: Option<String>,
    pub shutter: Option<String>,
    pub iso: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Histogram {
    pub r: [u32; 256],
    pub g: [u32; 256],
    pub b: [u32; 256],
    pub luma: [u32; 256],
}

#[derive(Clone, Debug, PartialEq)]
pub struct Info {
    pub exif: Exif,
    /// Dónde enfocó la cámara, si se sabe y la foto no está recortada.
    pub focus: Option<FocusPoint>,
    pub space: String,
    /// `None` si no se pidió: contar todos los puntos cuesta más que leer el resto.
    pub histogram: Option<Histogram>,
}

fn trimmed(v: f64) -> String {
    let s = format!("{v:.1}");
    s.strip_suffix(".0").unwrap_or(&s).to_string()
}

fn describe(e: &exif::Exif) -> Exif {
    let value = |tag| e.get_field(tag, In::PRIMARY).map(|f| &f.value);
    let text = |tag| match value(tag)? {
        Value::Ascii(parts) => {
            let s = String::from_utf8_lossy(parts.first()?);
            let s = s.trim_matches(|c: char| c == '\0' || c.is_whitespace());
            (!s.is_empty()).then(|| s.to_string())
        }
        _ => None,
    };
    let number = |tag| match value(tag)? {
        Value::Rational(v) => v.first().map(|r| r.to_f64()).filter(|v| v.is_finite() && *v > 0.0),
        _ => None,
    };
    let camera = match (text(Tag::Make), text(Tag::Model)) {
        (Some(make), Some(model)) if !model.to_lowercase().starts_with(&make.to_lowercase()) => {
            Some(format!("{make} {model}"))
        }
        (make, model) => model.or(make),
    };
    Exif {
        camera,
        lens: text(Tag::LensModel),
        focal: number(Tag::FocalLength).map(|v| format!("{} mm", trimmed(v).replace('.', ","))),
        aperture: number(Tag::FNumber).map(|v| format!("f/{}", trimmed(v))),
        shutter: number(Tag::ExposureTime).map(|t| {
            if t < 0.3 { format!("1/{:.0} s", 1.0 / t) } else { format!("{} s", trimmed(t).replace('.', ",")) }
        }),
        iso: value(Tag::PhotographicSensitivity)
            .and_then(|v| v.get_uint(0))
            .filter(|v| *v > 0)
            .map(|v| format!("ISO {v}")),
    }
}

fn read(path: &Path) -> (Exif, Option<FocusPoint>) {
    let Ok(file) = File::open(path) else { return Default::default() };
    let mut file = BufReader::new(file);
    let mut reader = exif::Reader::new();
    reader.continue_on_error(true);
    // Un dato ilegible no debe ocultar los demás.
    let partial = |r: Result<exif::Exif, exif::Error>| r.or_else(|e| e.distill_partial_result(|_| {})).ok();

    let mut head = Vec::new();
    let _ = file.by_ref().take(RAW_HEAD).read_to_end(&mut head);
    if head.get(4..12) == Some(b"ftypcrx ") {
        return (Exif::default(), focus_point::read_cr3(&head));
    }
    // El RAW de Fujifilm guarda sus datos en el JPEG que lleva dentro.
    if head.starts_with(b"FUJIFILMCCD-RAW ") {
        let mut jpeg = Vec::new();
        let start = be32(&head, 84).unwrap_or(0) as u64;
        let _ = file.seek(SeekFrom::Start(start)).and_then(|_| file.take(RAW_HEAD).read_to_end(&mut jpeg));
        let found = partial(reader.read_from_container(&mut Cursor::new(jpeg)));
        return found.map(|e| (describe(&e), focus_point::read(&e))).unwrap_or_default();
    }
    if head.starts_with(b"II*\0") || head.starts_with(b"MM\0*") {
        let found = partial(reader.read_raw(head)).map(|e| (describe(&e), focus_point::read(&e))).unwrap_or_default();
        if found.0.camera.is_some() && found.0.shutter.is_some() {
            return found;
        }
    }
    if file.seek(SeekFrom::Start(0)).is_err() {
        return Default::default();
    }
    partial(reader.read_from_container(&mut file)).map(|e| (describe(&e), focus_point::read(&e))).unwrap_or_default()
}

/// Las cámaras indican Adobe RGB así cuando no incrustan un perfil.
pub fn is_adobe(e: &exif::Exif) -> bool {
    let index = e.get_field(Tag::InteroperabilityIndex, In::PRIMARY).map(|f| &f.value);
    let space = e.get_field(Tag::ColorSpace, In::PRIMARY).and_then(|f| f.value.get_uint(0));
    space == Some(2) || matches!(index, Some(Value::Ascii(v)) if v.first().is_some_and(|s| s.starts_with(b"R03")))
}

pub fn histogram(pic: &Picture) -> Histogram {
    let mut h = Histogram { r: [0; 256], g: [0; 256], b: [0; 256], luma: [0; 256] };
    for &[b, g, r, a] in pic.bgra.as_chunks::<4>().0 {
        if a == 0 {
            continue;
        }
        let [b, g, r] = [b, g, r].map(|c| if a == 255 { c as u32 } else { (c as u32 * 255 / a as u32).min(255) });
        h.b[b as usize] += 1;
        h.g[g as usize] += 1;
        h.r[r as usize] += 1;
        h.luma[((r * 54 + g * 183 + b * 19) >> 8) as usize] += 1;
    }
    h
}

fn be32(b: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_be_bytes(b.get(at..at.checked_add(4)?)?.try_into().ok()?) as usize)
}

fn slice(b: &[u8], at: usize, len: usize) -> Option<&[u8]> {
    b.get(at..at.checked_add(len)?)
}

/// Nombre de un perfil ICC, como "Display P3".
pub fn profile_name(icc: &[u8]) -> Option<String> {
    let count = be32(icc, 128)?.min(100);
    let tag = (0..count).map(|i| 132 + i * 12).find(|at| slice(icc, *at, 4) == Some(b"desc"))?;
    let data = slice(icc, be32(icc, tag + 4)?, be32(icc, tag + 8)?)?;
    let name = match data.get(..4)? {
        b"desc" => String::from_utf8_lossy(slice(data, 12, be32(data, 8)?)?).into_owned(),
        b"mluc" => {
            let utf16 = slice(data, be32(data, 24)?, be32(data, 20)?)?;
            let units: Vec<u16> = utf16.as_chunks::<2>().0.iter().map(|c| u16::from_be_bytes(*c)).collect();
            String::from_utf16_lossy(&units)
        }
        _ => return None,
    };
    let name = name.trim_matches(|c: char| c == '\0' || c.is_whitespace());
    (!name.is_empty()).then(|| name.to_string())
}

/// Los perfiles CMYK o de grises no describen los píxeles RGB que entrega Windows.
pub fn is_rgb(icc: &[u8]) -> bool {
    icc.get(16..20) == Some(b"RGB ")
}

/// Perfil ICC de un archivo HEIF o AVIF. Los códecs de Windows no lo entregan.
pub fn heif_profile(file: &[u8]) -> Option<&[u8]> {
    // `meta` empieza con 4 bytes de versión.
    let properties = child(child(child(file, b"meta")?.get(4..)?, b"iprp")?, b"ipco")?;
    boxes(properties).filter(|(kind, _)| kind == b"colr").find_map(|(_, b)| b.strip_prefix(b"prof"))
}

pub fn child<'a>(data: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    boxes(data).find(|(k, _)| k == kind).map(|(_, b)| b)
}

/// Recorre las cajas de un archivo ISO BMFF: tamaño, tipo y contenido.
pub fn boxes(mut data: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    std::iter::from_fn(move || {
        let (size, head) = match be32(data, 0)? {
            0 => (data.len(), 8),
            // Tamaño de 64 bits.
            1 if be32(data, 8)? == 0 => (be32(data, 12)?, 16),
            n => (n, 8),
        };
        let item = (data.get(4..8)?, data.get(head..size)?);
        data = &data[size..];
        Some(item)
    })
}

pub fn inspect(path: &Path, pic: &Picture, full: bool) -> Info {
    let space = match &pic.color {
        ColorSource::Srgb => "sRGB".into(),
        ColorSource::AdobeRgb => "Adobe RGB".into(),
        ColorSource::Icc(p) => profile_name(p).unwrap_or_else(|| "ICC".into()),
    };
    let (exif, focus) = read(path);
    let focus = focus.filter(|f| f.fits(pic.full_w, pic.full_h));
    Info { exif, focus, space, histogram: full.then(|| histogram(pic)) }
}

#[cfg(test)]
pub mod sample {
    /// Perfil ICC mínimo con una sola etiqueta `desc`.
    pub fn profile(space: &[u8; 4], desc: &[u8]) -> Vec<u8> {
        let mut p = vec![0; 128];
        p[..4].copy_from_slice(&(144 + desc.len() as u32).to_be_bytes());
        p[16..20].copy_from_slice(space);
        p[36..40].copy_from_slice(b"acsp");
        p.extend(1u32.to_be_bytes());
        p.extend(b"desc");
        p.extend(144u32.to_be_bytes());
        p.extend((desc.len() as u32).to_be_bytes());
        p.extend(desc);
        p
    }
}

#[cfg(test)]
mod tests {
    use super::sample::profile;
    use super::*;
    use exif::{Field, Rational};

    fn parse(fields: &[(Tag, Value)]) -> exif::Exif {
        let fields: Vec<Field> =
            fields.iter().map(|(tag, value)| Field { tag: *tag, ifd_num: In::PRIMARY, value: value.clone() }).collect();
        let mut w = exif::experimental::Writer::new();
        fields.iter().for_each(|f| w.push_field(f));
        let mut out = std::io::Cursor::new(Vec::new());
        w.write(&mut out, true).unwrap();
        exif::Reader::new().read_raw(out.into_inner()).unwrap()
    }
    fn ratio(num: u32, denom: u32) -> Value {
        Value::Rational(vec![Rational { num, denom }])
    }
    fn ascii(s: &str) -> Value {
        Value::Ascii(vec![s.as_bytes().to_vec()])
    }
    fn some(s: &str) -> Option<String> {
        Some(s.into())
    }
    fn pic(pixels: &[[u8; 4]]) -> Picture {
        let w = pixels.len() as u32;
        Picture { w, h: 1, bgra: pixels.concat(), full_w: w, full_h: 1, color: ColorSource::Srgb, reduced: false }
    }

    #[test]
    fn formats_values() {
        let e = describe(&parse(&[
            (Tag::Make, ascii("SONY")),
            (Tag::Model, ascii("ILCE-7M4")),
            (Tag::LensModel, ascii("FE 35mm F1.8")),
            (Tag::FocalLength, ratio(35, 1)),
            (Tag::FNumber, ratio(4, 1)),
            (Tag::ExposureTime, ratio(1, 250)),
            (Tag::PhotographicSensitivity, Value::Short(vec![100])),
        ]));
        assert_eq!(e.camera, some("SONY ILCE-7M4"));
        assert_eq!(e.lens, some("FE 35mm F1.8"));
        assert_eq!(e.focal, some("35 mm"));
        assert_eq!(e.aperture, some("f/4"));
        assert_eq!(e.shutter, some("1/250 s"));
        assert_eq!(e.iso, some("ISO 100"));
    }

    #[test]
    fn formats_fractions_and_long_exposures() {
        let e = describe(&parse(&[
            (Tag::Make, ascii("Canon")),
            (Tag::Model, ascii("Canon EOS 77D")),
            (Tag::FocalLength, ratio(63, 10)),
            (Tag::FNumber, ratio(28, 10)),
            (Tag::ExposureTime, ratio(2, 1)),
        ]));
        assert_eq!(e.camera, some("Canon EOS 77D"), "la marca no se repite");
        assert_eq!(e.focal, some("6,3 mm"));
        assert_eq!(e.aperture, some("f/2.8"));
        assert_eq!(e.shutter, some("2 s"));
        let shutter = |n, d| describe(&parse(&[(Tag::ExposureTime, ratio(n, d))])).shutter;
        assert_eq!(shutter(10, 4000), some("1/400 s"));
        assert_eq!(shutter(1, 2), some("0,5 s"));
    }

    #[test]
    fn missing_values_are_none() {
        assert_eq!(describe(&parse(&[(Tag::Software, ascii("x"))])), Exif::default());
        // Valores vacíos o imposibles cuentan como ausentes.
        let odd = [
            (Tag::LensModel, ascii("  ")),
            (Tag::FNumber, ratio(0, 0)),
            (Tag::ExposureTime, ratio(1, 0)),
            (Tag::FocalLength, ratio(0, 1)),
            (Tag::PhotographicSensitivity, Value::Short(vec![0])),
        ];
        assert_eq!(describe(&parse(&odd)), Exif::default());
        assert_eq!(read(Path::new("Z:/no/existe.jpg")), Default::default());
    }

    #[test]
    fn reads_fujifilm_raw_from_its_jpeg() {
        let jpeg = crate::decode::sample::with_orientation(b"\xFF\xD8\xFF\xD9", 6);
        // Se cambia la orientación por un modelo de tres letras.
        let at = jpeg.windows(2).position(|w| w == b"\x12\x01").unwrap();
        let mut jpeg = jpeg;
        jpeg[at..at + 12].copy_from_slice(b"\x10\x01\x02\0\x04\0\0\0XT5\0");
        let mut raw = b"FUJIFILMCCD-RAW ".to_vec();
        raw.resize(84, 0);
        raw.extend(200u32.to_be_bytes());
        raw.resize(200, 0);
        raw.extend(jpeg);
        let path = std::env::temp_dir().join(format!("dioptra-raf-{}.raf", std::process::id()));
        std::fs::write(&path, raw).unwrap();
        let found = read(&path);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(found.0.camera, some("XT5"));
    }

    #[test]
    fn interoperability_marks_adobe_rgb() {
        let space = |v| (Tag::ColorSpace, Value::Short(vec![v]));
        let index = |s| (Tag::InteroperabilityIndex, ascii(s));
        assert!(is_adobe(&parse(&[space(65535), index("R03")])));
        assert!(is_adobe(&parse(&[space(2)])));
        assert!(!is_adobe(&parse(&[space(1), index("R98")])));
        assert!(!is_adobe(&parse(&[space(65535)])));
    }

    #[test]
    fn histogram_counts() {
        let h = histogram(&pic(&[[0, 0, 0, 255], [255, 255, 255, 255]]));
        for c in [&h.r, &h.g, &h.b, &h.luma] {
            assert_eq!((c[0], c[255]), (1, 1));
            assert_eq!(c.iter().sum::<u32>(), 2);
        }
        let h = histogram(&pic(&[[10, 20, 30, 255]]));
        assert_eq!((h.b[10], h.g[20], h.r[30]), (1, 1, 1));
    }

    #[test]
    fn transparent_pixels_ignored() {
        let h = histogram(&pic(&[[0, 0, 0, 0], [64, 64, 64, 128]]));
        assert_eq!(h.r.iter().sum::<u32>(), 1);
        assert_eq!(h.r[127] + h.r[128], 1, "se deshace la premultiplicación");
    }

    #[test]
    fn reads_profile_names() {
        let v2 = [b"desc\0\0\0\0\0\0\0\x05".as_slice(), b"sRGB\0"].concat();
        assert_eq!(profile_name(&profile(b"RGB ", &v2)), some("sRGB"));
        let name: Vec<u8> = "Display P3".encode_utf16().flat_map(u16::to_be_bytes).collect();
        let v4 = [b"mluc\0\0\0\0\0\0\0\x01\0\0\0\x0cenUS\0\0\0\x14\0\0\0\x1c".as_slice(), &name].concat();
        assert_eq!(profile_name(&profile(b"RGB ", &v4)), some("Display P3"));
    }

    fn boxed(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        [&(body.len() as u32 + 8).to_be_bytes()[..], kind, body].concat()
    }

    #[test]
    fn finds_profile_in_heif() {
        let icc = profile(b"RGB ", b"");
        let nclx = boxed(b"colr", b"nclx\0\x01\0\x0d\0\x06\x80");
        let color = boxed(b"colr", &[b"prof", &icc[..]].concat());
        let ipco = boxed(b"ipco", &[nclx, color].concat());
        let meta = boxed(b"meta", &[&[0; 4], &boxed(b"hdlr", &[0; 9])[..], &boxed(b"iprp", &ipco)].concat());
        let file = [boxed(b"ftyp", b"heic\0\0\0\0"), meta, boxed(b"mdat", b"colrprof")].concat();
        assert_eq!(heif_profile(&file), Some(&icc[..]));
        assert_eq!(heif_profile(&boxed(b"mdat", b"colrprof")), None);
        for n in 0..file.len() {
            heif_profile(&file[..n]);
            let mut bad = file.clone();
            bad[n] = 0xFF;
            heif_profile(&bad);
        }
    }

    #[test]
    fn broken_profiles_never_panic() {
        let good = profile(b"RGB ", b"desc\0\0\0\0\0\0\0\x05sRGB\0");
        for n in 0..good.len() {
            profile_name(&good[..n]);
            is_rgb(&good[..n]);
            let mut bad = good.clone();
            bad[n] = 0xFF;
            profile_name(&bad);
        }
        assert!(is_rgb(&good));
        assert!(!is_rgb(&profile(b"CMYK", b"")));
        assert!(!is_rgb(b"roto"));
    }
}
