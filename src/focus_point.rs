//! Dónde enfocó la cámara, según los datos que guardó en la foto.

use exif::{In, Tag, Value};
use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D1_COLOR_F};
use windows::Win32::Graphics::Direct2D::ID2D1DeviceContext;
use windows::core::Result;

const MAX_TAGS: usize = 1024;
/// Diferencia de proporciones que se admite. La vista previa de un RAW se redondea; un recorte difiere más.
const SAME_SHAPE: f32 = 0.01;
/// Lado del recuadro si no se conoce el tamaño del área, y el mínimo si se conoce.
const SIDE: f32 = 32.0;
const MIN_SIDE: f32 = 12.0;

/// Centro y tamaño como fracción de la foto ya orientada.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FocusPoint {
    pub center: (f32, f32),
    pub size: Option<(f32, f32)>,
    /// Ancho entre alto de la imagen que registró la cámara, ya orientada.
    shape: f32,
}

impl FocusPoint {
    #[cfg(test)]
    pub fn sample() -> FocusPoint {
        FocusPoint { center: (0.25, 0.25), size: None, shape: 1.5 }
    }

    /// Medidas en píxeles de la imagen sin orientar.
    fn new(image: (u32, u32), at: (u32, u32), size: Option<(u32, u32)>, orientation: u32) -> Option<FocusPoint> {
        if at == (0, 0) || at.0 >= image.0 || at.1 >= image.1 {
            return None;
        }
        let (w, h) = (image.0 as f32, image.1 as f32);
        let (x, y) = (at.0 as f32 / w, at.1 as f32 / h);
        let center = match orientation {
            2 => (1.0 - x, y),
            3 => (1.0 - x, 1.0 - y),
            4 => (x, 1.0 - y),
            5 => (y, x),
            6 => (1.0 - y, x),
            7 => (1.0 - y, 1.0 - x),
            8 => (y, 1.0 - x),
            _ => (x, y),
        };
        let turned = (5..=8).contains(&orientation);
        let size = size.map(|(sw, sh)| (sw as f32 / w, sh as f32 / h)).map(|(a, b)| if turned { (b, a) } else { (a, b) });
        Some(FocusPoint { center, size, shape: if turned { h / w } else { w / h } })
    }

    /// `false` si la foto, de `w` por `h`, se recortó: el punto ya no estaría en su sitio.
    pub fn fits(&self, w: u32, h: u32) -> bool {
        (w as f32 / h as f32 / self.shape - 1.0).abs() < SAME_SHAPE
    }

    /// Recuadro sobre la foto dibujada en `photo`. `dip` es la escala de la pantalla.
    fn frame(&self, photo: &D2D_RECT_F, dip: f32) -> D2D_RECT_F {
        let (w, h) = (photo.right - photo.left, photo.bottom - photo.top);
        let (x, y) = (photo.left + self.center.0 * w, photo.top + self.center.1 * h);
        let (fw, fh) = match self.size {
            Some((a, b)) => ((a * w).max(MIN_SIDE * dip), (b * h).max(MIN_SIDE * dip)),
            None => (SIDE * dip, SIDE * dip),
        };
        D2D_RECT_F { left: x - fw / 2.0, top: y - fh / 2.0, right: x + fw / 2.0, bottom: y + fh / 2.0 }
    }

    /// Se usa entre `BeginDraw` y `EndDraw`.
    pub fn draw(&self, ctx: &ID2D1DeviceContext, photo: &D2D_RECT_F, dip: f32) -> Result<()> {
        let frame = self.frame(photo, dip);
        // El borde oscuro la hace visible sobre fondos claros.
        for (gray, alpha, width) in [(0.0, 0.7, 4.0), (1.0, 1.0, 2.0)] {
            // SAFETY: objetos de este contexto que viven durante las llamadas.
            unsafe {
                let brush = ctx.CreateSolidColorBrush(&D2D1_COLOR_F { r: gray, g: gray, b: gray, a: alpha }, None)?;
                ctx.DrawRectangle(&frame, &brush, width * dip, None);
            }
        }
        Ok(())
    }
}

/// El centro exacto es lo que se escribe cuando no se conoce el punto.
fn is_center(image: (u32, u32), at: (u32, u32)) -> bool {
    (at.0 * 2).abs_diff(image.0) <= 2 && (at.1 * 2).abs_diff(image.1) <= 2
}

pub fn read(e: &exif::Exif) -> Option<FocusPoint> {
    let value = |tag| e.get_field(tag, In::PRIMARY).map(|f| &f.value);
    let orientation = value(Tag::Orientation).and_then(|v| v.get_uint(0)).unwrap_or(1);
    let sony = matches!(value(Tag::Make), Some(Value::Ascii(v)) if v.first().is_some_and(|m| m.starts_with(b"SONY")));
    if sony
        && let Some(Value::Undefined(data, offset)) = value(Tag::MakerNote)
        // El JPEG lleva delante "SONY DSC " y tres ceros; el ARW, nada.
        && let at = *offset as usize + if data.starts_with(b"SONY") { 12 } else { 0 }
        && let note = (Note { file: e.buf(), at, le: e.little_endian() })
        && let Some([w, h, x, y]) = note.shorts(0x2027)
    {
        let size = note.shorts(0x2037).and_then(|[w, h, valid]| (valid > 0 && w > 0 && h > 0).then_some((w, h)));
        let manual = note.data(0x201B).and_then(|d| d.first()) == Some(&0);
        if manual || size.is_none() && is_center((w, h), (x, y)) {
            return None;
        }
        return FocusPoint::new((w, h), (x, y), size, orientation);
    }
    let area = value(Tag::SubjectArea)?;
    let image = (value(Tag::PixelXDimension)?.get_uint(0)?, value(Tag::PixelYDimension)?.get_uint(0)?);
    let at = (area.get_uint(0)?, area.get_uint(1)?);
    // Punto, círculo o rectángulo, según cuántos valores haya.
    let size = area.get_uint(2).map(|w| (w, area.get_uint(3).unwrap_or(w))).filter(|(w, h)| *w > 0 && *h > 0);
    (!is_center(image, at)).then(|| FocusPoint::new(image, at, size, orientation))?
}

/// Directorio de datos propio de Sony. Sus posiciones cuentan desde el inicio del bloque EXIF.
struct Note<'a> {
    file: &'a [u8],
    at: usize,
    le: bool,
}

impl<'a> Note<'a> {
    fn slice(&self, at: usize, len: usize) -> Option<&'a [u8]> {
        self.file.get(at..at.checked_add(len)?)
    }
    fn u16(&self, b: &[u8]) -> u32 {
        let b = [b[0], b[1]];
        (if self.le { u16::from_le_bytes(b) } else { u16::from_be_bytes(b) }) as u32
    }
    fn u32(&self, b: &[u8]) -> u32 {
        let b = [b[0], b[1], b[2], b[3]];
        if self.le { u32::from_le_bytes(b) } else { u32::from_be_bytes(b) }
    }

    /// Contenido de una etiqueta de bytes o de enteros de 16 bits.
    fn data(&self, tag: u32) -> Option<&'a [u8]> {
        let count = self.u16(self.slice(self.at, 2)?) as usize;
        let entries = (0..count.min(MAX_TAGS)).map_while(|i| self.slice(self.at + 2 + i * 12, 12));
        let entry = entries.into_iter().find(|e| self.u16(e) == tag)?;
        let size = match self.u16(&entry[2..]) {
            1 | 7 => 1,
            3 => 2,
            _ => return None,
        };
        let len = (self.u32(&entry[4..]) as usize).checked_mul(size)?;
        if len <= 4 { entry.get(8..8 + len) } else { self.slice(self.u32(&entry[8..]) as usize, len) }
    }

    fn shorts<const N: usize>(&self, tag: u32) -> Option<[u32; N]> {
        let data = self.data(tag).filter(|d| d.len() >= N * 2)?;
        Some(std::array::from_fn(|i| self.u16(&data[i * 2..])))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Etiqueta, tipo, cantidad y contenido.
    type Entry = (u16, u16, u32, Vec<u8>);

    /// Añade un directorio y sus datos.
    fn ifd(out: &mut Vec<u8>, entries: &[Entry]) {
        let mut data_at = out.len() + 2 + entries.len() * 12 + 4;
        let mut data: Vec<u8> = Vec::new();
        out.extend((entries.len() as u16).to_le_bytes());
        for (tag, kind, count, bytes) in entries {
            out.extend(tag.to_le_bytes());
            out.extend(kind.to_le_bytes());
            out.extend(count.to_le_bytes());
            if bytes.len() <= 4 {
                let mut b = bytes.clone();
                b.resize(4, 0);
                out.extend(b);
            } else {
                out.extend((data_at as u32).to_le_bytes());
                data_at += bytes.len();
                data.extend(bytes);
            }
        }
        out.extend([0; 4]);
        out.extend(data);
    }
    fn shorts(v: &[u16]) -> Vec<u8> {
        v.iter().flat_map(|v| v.to_le_bytes()).collect()
    }
    fn short(tag: u16, v: &[u16]) -> Entry {
        (tag, 3, v.len() as u32, shorts(v))
    }

    fn photo(make: &[u8], orientation: u16, exif: &[Entry], note: Option<(&[u8], &[Entry])>) -> Vec<u8> {
        let mut out = b"II*\0\x08\0\0\0".to_vec();
        // El segundo directorio va tras el primero, cuyo tamaño es fijo.
        let make: Vec<u8> = [make, b"\0"].concat();
        let exif_at = 8 + 2 + 36 + 4 + if make.len() > 4 { make.len() } else { 0 };
        let first = [
            (0x10F, 2, make.len() as u32, make),
            short(0x112, &[orientation]),
            (0x8769, 4, 1, (exif_at as u32).to_le_bytes().to_vec()),
        ];
        ifd(&mut out, &first);
        assert_eq!(out.len(), exif_at);
        let mut entries = exif.to_vec();
        if let Some((head, tags)) = note {
            let note_at = exif_at + 2 + 12 * (exif.len() + 1) + 4 + exif.iter().map(|e| e.3.len()).filter(|n| *n > 4).sum::<usize>();
            let mut whole = vec![0; note_at];
            whole.extend(head);
            ifd(&mut whole, tags);
            let body = whole.split_off(note_at);
            entries.push((0x927C, 7, body.len() as u32, body));
        }
        ifd(&mut out, &entries);
        out
    }
    fn parse(b: Vec<u8>) -> Option<FocusPoint> {
        read(&exif::Reader::new().read_raw(b).unwrap())
    }
    const JPEG: &[u8] = b"SONY DSC \0\0\0";
    fn sony(orientation: u16, tags: &[Entry]) -> Option<FocusPoint> {
        parse(photo(b"SONY", orientation, &[], Some((JPEG, tags))))
    }

    #[test]
    fn reads_sony_from_jpeg_and_raw() {
        let tags = [short(0x2027, &[6000, 4000, 1500, 1000]), short(0x2037, &[600, 200, 257])];
        for head in [JPEG, b""] {
            let p = parse(photo(b"SONY", 1, &[], Some((head, &tags)))).unwrap();
            assert_eq!((p.center, p.size), ((0.25, 0.25), Some((0.1, 0.05))));
        }
        assert_eq!(sony(1, &tags[..1]).unwrap().size, None);
        assert_eq!(parse(photo(b"Canon", 1, &[], Some((JPEG, &tags)))), None, "otra marca usa otros datos");
    }

    #[test]
    fn follows_the_orientation() {
        let tags = [short(0x2027, &[4000, 2000, 1000, 250]), short(0x2037, &[400, 100, 1])];
        let expected = [
            (0.25, 0.125), (0.75, 0.125), (0.75, 0.875), (0.25, 0.875),
            (0.125, 0.25), (0.875, 0.25), (0.875, 0.75), (0.125, 0.75),
        ];
        for (o, center) in (1..).zip(expected) {
            let p = sony(o, &tags).unwrap();
            assert_eq!(p.center, center, "{o}");
            assert_eq!(p.size, Some(if o < 5 { (0.1, 0.05) } else { (0.05, 0.1) }), "{o}");
            assert_eq!((p.fits(4000, 2000), p.fits(2000, 4000)), (o < 5, o >= 5), "{o}");
            // El mismo giro que recibe la imagen: el píxel del punto acaba ahí.
            let mut pixels = vec![0u8; 8 * 4 * 4];
            pixels[2 * 4] = 9;
            let (out, w, h) = crate::decode::orient(pixels, 8, 4, o);
            let at = out.iter().position(|v| *v == 9).unwrap() as u32 / 4;
            let near = |cell: u32, side: u32, v: f32| (cell as f32..=(cell + 1) as f32).contains(&(v * side as f32));
            assert!(near(at % w, w, center.0) && near(at / w, h, center.1), "{o}");
        }
    }

    #[test]
    fn unknown_points_are_not_shown() {
        let at = |x, y| short(0x2027, &[6000, 4000, x, y]);
        assert_eq!(sony(1, &[]), None);
        assert_eq!(sony(1, &[at(0, 0)]), None);
        assert_eq!(sony(1, &[at(6000, 100)]), None, "fuera de la imagen");
        assert_eq!(sony(1, &[(0x201B, 1, 1, vec![0]), at(1500, 1000)]), None, "enfoque manual");
        assert!(sony(1, &[(0x201B, 1, 1, vec![2]), at(1500, 1000)]).is_some());
        assert_eq!(sony(1, &[at(3000, 2000)]), None, "el centro puede ser un relleno");
        assert_eq!(sony(1, &[at(3000, 2000), short(0x2037, &[0, 0, 0])]), None);
        assert!(sony(1, &[at(3000, 2000), short(0x2037, &[300, 300, 257])]).is_some());
    }

    #[test]
    fn reads_the_standard_area() {
        let with = |area: &[u16]| {
            let exif = [short(0x9214, area), short(0xA002, &[4000]), short(0xA003, &[3000])];
            parse(photo(b"Apple", 1, &exif, None)).map(|p| (p.center, p.size))
        };
        assert_eq!(with(&[1000, 750]), Some(((0.25, 0.25), None)));
        assert_eq!(with(&[1000, 750, 400]), Some(((0.25, 0.25), Some((0.1, 400.0 / 3000.0)))));
        assert_eq!(with(&[1000, 750, 400, 300]), Some(((0.25, 0.25), Some((0.1, 0.1)))));
        assert_eq!(with(&[1999, 1499, 2200, 1300]), None, "centro por defecto");
        assert_eq!(parse(photo(b"Apple", 1, &[short(0x9214, &[1000, 750])], None)), None, "sin tamaño de imagen");
    }

    #[test]
    fn cropped_photos_do_not_fit() {
        let p = sony(1, &[short(0x2027, &[6000, 4000, 1500, 1000])]).unwrap();
        assert!(p.fits(6000, 4000) && p.fits(1616, 1080), "la vista previa se redondea");
        assert!(!p.fits(4000, 4000) && !p.fits(6000, 3375));
    }

    #[test]
    fn frame_follows_the_photo() {
        let photo = D2D_RECT_F { left: 100.0, top: 50.0, right: 1100.0, bottom: 550.0 };
        let mut p = FocusPoint { center: (0.5, 0.2), size: Some((0.1, 0.1)), shape: 2.0 };
        let sides = |r: D2D_RECT_F| (r.left, r.top, r.right, r.bottom);
        assert_eq!(sides(p.frame(&photo, 1.0)), (550.0, 125.0, 650.0, 175.0));
        p.size = None;
        assert_eq!(sides(p.frame(&photo, 2.0)), (568.0, 118.0, 632.0, 182.0));
        p.size = Some((0.001, 0.001));
        assert_eq!(sides(p.frame(&photo, 1.0)), (594.0, 144.0, 606.0, 156.0), "nunca demasiado pequeño");
    }

    #[test]
    fn broken_data_never_panics() {
        let tags = [short(0x2027, &[6000, 4000, 1500, 1000]), short(0x2037, &[600, 200, 257])];
        let good = photo(b"SONY", 1, &[], Some((JPEG, &tags)));
        let mut reader = exif::Reader::new();
        reader.continue_on_error(true);
        let look = |b: Vec<u8>| {
            if let Ok(e) = reader.read_raw(b).or_else(|e| e.distill_partial_result(|_| {})) {
                read(&e);
            }
        };
        for n in 0..good.len() {
            look(good[..n].to_vec());
            let mut bad = good.clone();
            bad[n] = 0xFF;
            look(bad);
        }
    }
}
