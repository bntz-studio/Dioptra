//! Dónde enfocó la cámara, según los datos que guardó en la foto.

use exif::{In, Tag, Value};
use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D1_COLOR_F};
use windows::Win32::Graphics::Direct2D::ID2D1DeviceContext;
use windows::core::Result;

use crate::metadata::{boxes, child};

const MAX_TAGS: usize = 1024;
/// Diferencia de proporciones que se admite. La vista previa de un RAW se redondea; un recorte difiere más.
const SAME_SHAPE: f32 = 0.01;
/// Lado del recuadro si no se conoce el tamaño del área, y el mínimo si se conoce.
const SIDE: f32 = 32.0;
const MIN_SIDE: f32 = 12.0;

/// Zona de enfoque, como fracción de la foto.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Area {
    center: (f32, f32),
    size: Option<(f32, f32)>,
}

/// Zonas en las que enfocó la cámara, ya orientadas. Hay varias si la cámara no eligió una.
#[derive(Clone, Debug, PartialEq)]
pub struct FocusPoint {
    areas: Vec<Area>,
    /// Ancho entre alto de la imagen que registró la cámara, ya orientada.
    shape: f32,
}

/// Tamaño de la imagen que registró la cámara y sus zonas, sin orientar.
type Found = ((u32, u32), Vec<Area>);

impl Area {
    /// Medidas en píxeles de una imagen de tamaño `image`.
    fn pixels(image: (u32, u32), at: (u32, u32), size: Option<(u32, u32)>) -> Area {
        let part = |(x, y): (u32, u32)| (x as f32 / image.0 as f32, y as f32 / image.1 as f32);
        Area { center: part(at), size: size.map(part) }
    }

    fn is_inside(&self) -> bool {
        let (x, y) = self.center;
        (x, y) != (0.0, 0.0) && (0.0..1.0).contains(&x) && (0.0..1.0).contains(&y)
    }

    fn oriented(self, orientation: u32) -> Area {
        let (x, y) = self.center;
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
        Area { center, size: self.size.map(|(w, h)| if is_turned(orientation) { (h, w) } else { (w, h) }) }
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
}

fn is_turned(orientation: u32) -> bool {
    (5..=8).contains(&orientation)
}

impl FocusPoint {
    #[cfg(test)]
    pub fn sample() -> FocusPoint {
        FocusPoint { areas: vec![Area { center: (0.25, 0.25), size: None }], shape: 1.5 }
    }

    fn new(((w, h), areas): Found, orientation: u32) -> Option<FocusPoint> {
        let areas: Vec<_> = areas.into_iter().filter(Area::is_inside).map(|a| a.oriented(orientation)).collect();
        let (w, h) = if is_turned(orientation) { (h, w) } else { (w, h) };
        (!areas.is_empty()).then(|| FocusPoint { areas, shape: w as f32 / h as f32 })
    }

    /// `false` si la foto, de `w` por `h`, se recortó: el punto ya no estaría en su sitio.
    pub fn fits(&self, w: u32, h: u32) -> bool {
        (w as f32 / h as f32 / self.shape - 1.0).abs() < SAME_SHAPE
    }

    /// Se usa entre `BeginDraw` y `EndDraw`.
    pub fn draw(&self, ctx: &ID2D1DeviceContext, photo: &D2D_RECT_F, dip: f32) -> Result<()> {
        // El borde oscuro las hace visibles sobre fondos claros.
        for (gray, alpha, width) in [(0.0, 0.7, 4.0), (1.0, 1.0, 2.0)] {
            // SAFETY: objetos de este contexto que viven durante las llamadas.
            unsafe {
                let brush = ctx.CreateSolidColorBrush(&D2D1_COLOR_F { r: gray, g: gray, b: gray, a: alpha }, None)?;
                for area in &self.areas {
                    ctx.DrawRectangle(&area.frame(photo, dip), &brush, width * dip, None);
                }
            }
        }
        Ok(())
    }
}

/// Sony y los celulares escriben el centro exacto cuando no conocen el punto.
fn is_center(image: (u32, u32), at: (u32, u32)) -> bool {
    let near = |at: u32, side: u32| (at as u64 * 2).abs_diff(side as u64) <= 2;
    near(at.0, image.0) && near(at.1, image.1)
}

pub fn read(e: &exif::Exif) -> Option<FocusPoint> {
    let value = |tag| e.get_field(tag, In::PRIMARY).map(|f| &f.value);
    let number = |tag| value(tag)?.get_uint(0);
    let text = |tag| match value(tag) {
        Some(Value::Ascii(v)) => v.first().map_or(&b""[..], |v| v),
        _ => b"",
    };
    let image = number(Tag::PixelXDimension).zip(number(Tag::PixelYDimension));
    let note = match value(Tag::MakerNote) {
        Some(Value::Undefined(data, offset)) => Note::open(e, data, *offset as usize),
        _ => None,
    };
    let make = text(Tag::Make);
    let is = |brand: &[u8]| make.starts_with(brand);
    let found = match note {
        // Los celulares de Sony no tienen esta etiqueta.
        Some(n) if is(b"SONY") && n.data(0x2027).is_some() => sony(&n),
        Some(n) if is(b"Canon") => canon(&n, text(Tag::Model)),
        Some(n) if is(b"NIKON") => nikon(&n),
        Some(n) if is(b"Panasonic") => panasonic(&n, image?),
        Some(n) if is(b"FUJIFILM") => fujifilm(&n, image?),
        _ => subject(value(Tag::SubjectArea)?, image?),
    };
    FocusPoint::new(found?, number(Tag::Orientation).unwrap_or(1))
}

/// Lee un CR3 de Canon. `file` puede ser solo el principio.
pub fn read_cr3(file: &[u8]) -> Option<FocusPoint> {
    const CANON: &[u8] = b"\x85\xc0\xb6\x87\x82\x0f\x11\xe0\x81\x11\xf4\xce\x46\x2b\x6a\x48";
    let data = boxes(child(file, b"moov")?).find_map(|(k, b)| b.strip_prefix(CANON).filter(|_| k == b"uuid"))?;
    let main = Note::tiff(child(data, b"CMT1")?)?;
    let found = canon(&Note::tiff(child(data, b"CMT3")?)?, main.data(0x110)?)?;
    FocusPoint::new(found, main.shorts(0x112).map_or(1, |[o]| o))
}

fn sony(note: &Note) -> Option<Found> {
    let [w, h, x, y] = note.shorts(0x2027)?;
    let size = note.shorts(0x2037).and_then(|[w, h, valid]| (valid > 0 && w > 0 && h > 0).then_some((w, h)));
    let manual = note.data(0x201B).and_then(|d| d.first()) == Some(&0);
    let known = !manual && (size.is_some() || !is_center((w, h), (x, y)));
    known.then(|| ((w, h), vec![Area::pixels((w, h), (x, y), size)]))
}

/// Las posiciones cuentan desde el centro. Solo se usan las zonas que lograron enfocar.
fn canon(note: &Note, model: &[u8]) -> Option<Found> {
    let data = note.data(0x26).or_else(|| note.data(0x3C))?;
    let at = |i: usize| data.get(i * 2..i * 2 + 2).map(|b| note.u16(b));
    let signed = |i| at(i).map(|v| v as u16 as i16 as f32);
    // El modo 0 es enfoque manual.
    let (mode, count, w, h) = (at(1)?, at(2)? as usize, at(6)?, at(7)?);
    // Las EOS miden la altura hacia arriba; las compactas, hacia abajo.
    let down = if model.windows(3).any(|m| m == b"EOS") { -1.0 } else { 1.0 };
    let area = |i: usize| {
        let focused = at(8 + 4 * count + i / 16)? >> (i % 16) & 1 == 1;
        let [aw, ah, x, y] = [signed(8 + i)?, signed(8 + count + i)?, signed(8 + 2 * count + i)?, signed(8 + 3 * count + i)?];
        (focused && aw > 0.0 && ah > 0.0).then(|| Area {
            center: (0.5 + x / w as f32, 0.5 + down * y / h as f32),
            size: Some((aw / w as f32, ah / h as f32)),
        })
    };
    (mode != 0).then(|| ((w, h), (0..count).filter_map(area).collect()))
}

/// Sin espejo, o con réflex en pantalla. Por el visor, las réflex solo guardan el número del punto y no su posición.
fn nikon(note: &Note) -> Option<Found> {
    let data = note.data(0xB7)?;
    let manual = note.data(0x07).is_some_and(|m| m.starts_with(b"M"));
    let (at, known) = match data.get(..4)? {
        b"0100" => (0x10, data.get(4)? == &1),
        b"0101" => (0x46, data.get(4)? == &1),
        b"0300" | b"0301" => (0x2A, data.get(7)? == &1),
        b"0400" | b"0401" | b"0402" => (0x3E, data.get(7)? == &1),
        _ => return None,
    };
    let fields = data.get(at..at + 12)?;
    let [w, h, x, y, aw, ah] = std::array::from_fn(|i| note.u16(&fields[i * 2..]));
    let size = (aw > 0 && ah > 0).then_some((aw, ah));
    (known && !manual).then(|| ((w, h), vec![Area::pixels((w, h), (x, y), size)]))
}

/// Da fracciones. Cuando no conoce el punto escribe valores muy por encima de 1.
fn panasonic(note: &Note, image: (u32, u32)) -> Option<Found> {
    let pair = |tag| {
        let d = note.data(tag).filter(|d| d.len() >= 16)?;
        let part = |i: usize| note.u32(&d[i..]) as f32 / note.u32(&d[i + 4..]) as f32;
        Some((part(0), part(8)))
    };
    let real = |v: f32| v > 0.0 && v <= 1.0;
    let size = pair(0xDE).filter(|(w, h)| real(*w) && real(*h));
    let manual = note.shorts(0x07) == Some([2]);
    let center = pair(0x4D).filter(|_| !manual)?;
    Some((image, vec![Area { center, size }]))
}

fn fujifilm(note: &Note, image: (u32, u32)) -> Option<Found> {
    let manual = note.shorts(0x1021) == Some([1]);
    let [x, y] = note.shorts(0x1023).filter(|_| !manual)?;
    Some((image, vec![Area::pixels(image, (x, y), None)]))
}

/// Zona del sujeto del EXIF estándar, que usan los celulares.
fn subject(area: &Value, image: (u32, u32)) -> Option<Found> {
    let at = (area.get_uint(0)?, area.get_uint(1)?);
    // Punto, círculo o rectángulo, según cuántos valores haya.
    let size = area.get_uint(2).map(|w| (w, area.get_uint(3).unwrap_or(w))).filter(|(w, h)| *w > 0 && *h > 0);
    let area = Area::pixels(image, at, size);
    // El iPhone escribe una zona de media foto, casi centrada, si no se tocó ni reconoció nada.
    let near = |v: f32| (v - 0.5).abs() < 0.02;
    let default = near(area.center.0) && near(area.center.1) && area.size.is_some_and(|(w, _)| w > 0.5);
    (!default && !is_center(image, at)).then(|| (image, vec![area]))
}

/// Directorio de datos propio de cada marca.
struct Note<'a> {
    /// Las posiciones cuentan desde el principio de estos datos.
    file: &'a [u8],
    at: usize,
    le: bool,
}

impl<'a> Note<'a> {
    /// `data` es el contenido de la etiqueta y `offset`, su lugar en el bloque EXIF.
    fn open(e: &'a exif::Exif, data: &[u8], offset: usize) -> Option<Note<'a>> {
        let own = e.buf().get(offset..)?;
        if data.starts_with(b"Nikon\0\x02") {
            return Note::tiff(own.get(10..)?);
        }
        if data.starts_with(b"FUJIFILM") {
            let at = u32::from_le_bytes(own.get(8..12)?.try_into().ok()?) as usize;
            return Some(Note { file: own, at, le: true });
        }
        // Sony solo lleva nombre en el JPEG; Canon, nunca.
        let named = data.starts_with(b"SONY") || data.starts_with(b"Panasonic");
        Some(Note { file: e.buf(), at: offset + if named { 12 } else { 0 }, le: e.little_endian() })
    }

    /// Bloque con su propia cabecera TIFF.
    fn tiff(file: &'a [u8]) -> Option<Note<'a>> {
        let mut note = Note { file, at: 0, le: file.starts_with(b"II") };
        note.at = note.u32(note.slice(4, 4)?) as usize;
        Some(note)
    }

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

    /// Contenido de una etiqueta de bytes, texto, enteros de 16 bits o fracciones.
    fn data(&self, tag: u32) -> Option<&'a [u8]> {
        let count = self.u16(self.slice(self.at, 2)?) as usize;
        let mut entries = (0..count.min(MAX_TAGS)).map_while(|i| self.slice(self.at + 2 + i * 12, 12));
        let entry = entries.find(|e| self.u16(e) == tag)?;
        let size = match self.u16(&entry[2..]) {
            1 | 2 | 7 => 1,
            3 | 8 => 2,
            5 => 8,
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
    /// Centro y tamaño, si solo hay una zona.
    fn only(p: &FocusPoint) -> ((f32, f32), Option<(f32, f32)>) {
        assert_eq!(p.areas.len(), 1);
        (p.areas[0].center, p.areas[0].size)
    }
    fn undef(tag: u16, bytes: &[u8]) -> Entry {
        (tag, 7, bytes.len() as u32, bytes.to_vec())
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
            assert_eq!(only(&p), ((0.25, 0.25), Some((0.1, 0.05))));
        }
        assert_eq!(only(&sony(1, &tags[..1]).unwrap()).1, None);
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
            assert_eq!(only(&p).0, center, "{o}");
            assert_eq!(only(&p).1, Some(if o < 5 { (0.1, 0.05) } else { (0.05, 0.1) }), "{o}");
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

    /// Dos filas de dos zonas de 600 por 400 en una imagen de 6000 por 4000.
    fn canon_areas(mode: u16, in_focus: u16) -> Entry {
        let minus = |v: i16| v as u16;
        let mut v = vec![0, mode, 4, 4, 6000, 4000, 6000, 4000];
        v.extend([600; 4]);
        v.extend([400; 4]);
        v.extend([minus(-1500), 1500, minus(-1500), 1500]);
        v.extend([1000, 1000, minus(-1000), minus(-1000)]);
        v.extend([in_focus, 0]);
        short(0x26, &v)
    }

    fn canon_photo(model: &str, area: Entry) -> Option<FocusPoint> {
        // El modelo no cabe en `photo`: se lee directamente.
        let mut b = b"II*\0\x08\0\0\0".to_vec();
        ifd(&mut b, &[area]);
        FocusPoint::new(super::canon(&Note::tiff(&b)?, model.as_bytes())?, 1)
    }

    #[test]
    fn reads_canon_areas_in_focus() {
        let size = Some((0.1, 0.1));
        assert_eq!(only(&canon_photo("Canon EOS R6", canon_areas(2, 0b0001)).unwrap()), ((0.25, 0.25), size));
        assert_eq!(only(&canon_photo("Canon PowerShot G7", canon_areas(2, 0b0001)).unwrap()), ((0.25, 0.75), size));
        let several = canon_photo("Canon EOS R6", canon_areas(4, 0b1010)).unwrap();
        assert_eq!(several.areas.iter().map(|a| a.center).collect::<Vec<_>>(), [(0.75, 0.25), (0.75, 0.75)]);
        assert_eq!(canon_photo("Canon EOS R6", canon_areas(2, 0)), None, "ninguna enfocó");
        assert_eq!(canon_photo("Canon EOS R6", canon_areas(0, 1)), None, "enfoque manual");
        // Sin modelo cuenta como compacta.
        let p = parse(photo(b"Canon", 6, &[], Some((b"", &[canon_areas(2, 1)])))).unwrap();
        assert_eq!(only(&p), ((0.25, 0.25), size));
        assert!(p.fits(4000, 6000));
    }

    fn cr3() -> Vec<u8> {
        let boxed = |kind: &[u8], body: &[u8]| [&(body.len() as u32 + 8).to_be_bytes()[..], kind, body].concat();
        let tiff = |entries: &[Entry]| {
            let mut b = b"II*\0\x08\0\0\0".to_vec();
            ifd(&mut b, entries);
            b
        };
        let model = b"Canon EOS R6\0";
        let main = tiff(&[(0x110, 2, model.len() as u32, model.to_vec()), short(0x112, &[8])]);
        let id = b"\x85\xc0\xb6\x87\x82\x0f\x11\xe0\x81\x11\xf4\xce\x46\x2b\x6a\x48";
        let canon = [&id[..], &boxed(b"CMT1", &main), &boxed(b"CMT3", &tiff(&[canon_areas(2, 1)]))].concat();
        let moov = boxed(b"moov", &[boxed(b"uuid", &[0; 20]), boxed(b"uuid", &canon)].concat());
        // Los datos de la imagen quedan cortados: solo se lee el principio.
        [&boxed(b"ftyp", b"crx \0\0\0\x01")[..], &moov, b"\0\xff\0\0mdat123"].concat()
    }

    #[test]
    fn reads_canon_cr3() {
        assert_eq!(only(&read_cr3(&cr3()).unwrap()), ((0.25, 0.75), Some((0.1, 0.1))));
        assert_eq!(read_cr3(b""), None);
        let good = cr3();
        for n in 0..good.len() {
            read_cr3(&good[..n]);
            let mut bad = good.clone();
            bad[n] = 0xFF;
            read_cr3(&bad);
        }
    }

    fn nikon(version: &[u8], at: usize, method: u8, known: u8, mode: &[u8]) -> Option<FocusPoint> {
        let mut info = vec![0; 0x60];
        info[..4].copy_from_slice(version);
        (info[4], info[7]) = (method, known);
        info[at..at + 12].copy_from_slice(&shorts(&[8256, 5504, 2064, 1376, 688, 344]));
        let mut own = b"II*\0\x08\0\0\0".to_vec();
        ifd(&mut own, &[(0x07, 2, mode.len() as u32, mode.to_vec()), undef(0xB7, &info)]);
        // Las posiciones cuentan desde su propia cabecera, no desde el EXIF.
        let note = [b"Nikon\0\x02\x10\0\0", &own[..]].concat();
        parse(photo(b"NIKON", 1, &[undef(0x927C, &note)], None))
    }

    #[test]
    fn reads_nikon() {
        let expected = ((0.25, 0.25), Some((688.0 / 8256.0, 344.0 / 5504.0)));
        for (version, at) in [(b"0300", 0x2A), (b"0301", 0x2A), (b"0400", 0x3E), (b"0402", 0x3E)] {
            assert_eq!(only(&nikon(version, at, 2, 1, b"AF-S\0").unwrap()), expected);
            assert_eq!(nikon(version, at, 2, 0, b"AF-S\0"), None, "no guardó la posición");
            assert_eq!(nikon(version, at, 2, 1, b"Manual\0"), None);
        }
        for (version, at) in [(b"0100", 0x10), (b"0101", 0x46)] {
            assert_eq!(only(&nikon(version, at, 1, 0, b"AF-S\0").unwrap()), expected);
            assert_eq!(nikon(version, at, 0, 0, b"AF-S\0"), None, "por el visor");
        }
        assert_eq!(nikon(b"9999", 0x10, 1, 1, b"AF-S\0"), None, "versión desconocida");
    }

    #[test]
    fn reads_panasonic() {
        let pair = |tag, v: [u32; 4]| (tag, 5, 2, v.iter().flat_map(|v| v.to_le_bytes()).collect());
        let exif = [short(0xA002, &[6000]), short(0xA003, &[4000])];
        let with = |tags: &[Entry]| parse(photo(b"Panasonic", 1, &exif, Some((b"Panasonic\0\0\0", tags)))).map(|p| only(&p));
        let point = pair(0x4D, [256, 1024, 512, 1024]);
        assert_eq!(with(std::slice::from_ref(&point)), Some(((0.25, 0.5), None)));
        assert_eq!(with(&[point.clone(), pair(0xDE, [1, 10, 1, 5])]), Some(((0.25, 0.5), Some((0.1, 0.2)))));
        assert_eq!(with(&[point.clone(), pair(0xDE, [u32::MAX, 1024, u32::MAX, 1024])]), Some(((0.25, 0.5), None)));
        assert_eq!(with(&[short(0x07, &[2]), point]), None, "enfoque manual");
        for none in [[1 << 24, 1, 1 << 24, 1], [u32::MAX, 1024, u32::MAX, 1024], [0, 0, 0, 0]] {
            assert_eq!(with(&[pair(0x4D, none)]), None);
        }
    }

    #[test]
    fn reads_fujifilm() {
        let with = |tags: &[Entry]| {
            let mut own = b"FUJIFILM\x0c\0\0\0".to_vec();
            ifd(&mut own, tags);
            let exif = [undef(0x927C, &own), short(0xA002, &[6000]), short(0xA003, &[4000])];
            parse(photo(b"FUJIFILM", 1, &exif, None)).map(|p| only(&p))
        };
        assert_eq!(with(&[short(0x1023, &[1500, 1000])]), Some(((0.25, 0.25), None)));
        assert_eq!(with(&[short(0x1021, &[1]), short(0x1023, &[1500, 1000])]), None, "enfoque manual");
        assert_eq!(with(&[short(0x1023, &[0, 0])]), None);
    }

    #[test]
    fn reads_the_standard_area() {
        let with = |area: &[u16]| {
            let exif = [short(0x9214, area), short(0xA002, &[4000]), short(0xA003, &[3000])];
            parse(photo(b"Apple", 1, &exif, None)).map(|p| only(&p))
        };
        assert_eq!(with(&[1000, 750]), Some(((0.25, 0.25), None)));
        assert_eq!(with(&[1000, 750, 400]), Some(((0.25, 0.25), Some((0.1, 400.0 / 3000.0)))));
        assert_eq!(with(&[1000, 750, 400, 300]), Some(((0.25, 0.25), Some((0.1, 0.1)))));
        assert_eq!(with(&[1999, 1499, 2200, 1300]), None, "centro por defecto");
        assert_eq!(with(&[1986, 1505, 2196, 1324]), None, "iPhone 11 Pro: casi centrado");
        assert!(with(&[1986, 1505, 400, 300]).is_some(), "una zona pequeña sí se eligió");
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
        let mut p = Area { center: (0.5, 0.2), size: Some((0.1, 0.1)) };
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
