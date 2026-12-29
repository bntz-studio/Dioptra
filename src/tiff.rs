//! Busca el mayor JPEG incrustado en un RAW con estructura TIFF (CR2, ARW, DNG, NEF).

use std::collections::HashSet;
use std::io::{self, Read, Seek, SeekFrom};

const MAX_IFDS: usize = 32;
const MAX_TAGS: u16 = 1024;
const MAX_VALUES: u32 = 4096;
const MAX_SEGMENTS: usize = 256;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preview {
    pub offset: u64,
    pub len: u64,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug)]
pub struct RawInfo {
    pub preview: Option<Preview>,
    pub orientation: u16,
    pub sensor_long_side: u32,
    pub adobe_rgb: bool,
}

struct Source<'a, R> {
    r: &'a mut R,
    size: u64,
    le: bool,
}

impl<R: Read + Seek> Source<'_, R> {
    fn bytes(&mut self, at: u64, len: usize) -> io::Result<Vec<u8>> {
        if at.checked_add(len as u64).is_none_or(|end| end > self.size) {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let mut b = vec![0; len];
        self.r.seek(SeekFrom::Start(at))?;
        self.r.read_exact(&mut b)?;
        Ok(b)
    }
    fn u16(&self, b: &[u8]) -> u16 {
        let b = [b[0], b[1]];
        if self.le { u16::from_le_bytes(b) } else { u16::from_be_bytes(b) }
    }
    fn u32(&self, b: &[u8]) -> u32 {
        let b = [b[0], b[1], b[2], b[3]];
        if self.le { u32::from_le_bytes(b) } else { u32::from_be_bytes(b) }
    }

    /// Valores SHORT o LONG de una entrada de 12 bytes; vacío si no lo son.
    fn values(&mut self, entry: &[u8]) -> Vec<u32> {
        let size = match self.u16(&entry[2..]) {
            3 => 2,
            4 | 13 => 4,
            _ => return Vec::new(),
        };
        let count = self.u32(&entry[4..]);
        if count > MAX_VALUES {
            return Vec::new();
        }
        let len = size * count as usize;
        let data = if len <= 4 {
            entry[8..8 + len].to_vec()
        } else {
            let at = self.u32(&entry[8..]) as u64;
            self.bytes(at, len).unwrap_or_default()
        };
        data.chunks_exact(size).map(|c| if size == 2 { self.u16(c) as u32 } else { self.u32(c) }).collect()
    }

    /// Dimensiones de un JPEG normal; `None` si es sin pérdida (datos del sensor) o no es JPEG.
    fn jpeg(&mut self, offset: u64, len: u64) -> Option<Preview> {
        let end = offset.checked_add(len).filter(|e| *e <= self.size)?;
        if self.bytes(offset, 2).ok()? != [0xFF, 0xD8] {
            return None;
        }
        let mut at = offset + 2;
        for _ in 0..MAX_SEGMENTS {
            if at + 9 > end {
                return None;
            }
            let b = self.bytes(at, 9).ok()?;
            if b[0] != 0xFF {
                return None;
            }
            match b[1] {
                0xFF => at += 1,
                0xC0..=0xC2 => {
                    let height = u16::from_be_bytes([b[5], b[6]]) as u32;
                    let width = u16::from_be_bytes([b[7], b[8]]) as u32;
                    return (width > 0 && height > 0).then_some(Preview { offset, len, width, height });
                }
                // Otros SOF (sin pérdida o aritméticos), inicio de datos o fin.
                0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF | 0xD9 | 0xDA => return None,
                _ => at += 2 + u16::from_be_bytes([b[2], b[3]]) as u64,
            }
        }
        None
    }
}

pub fn inspect<R: Read + Seek>(r: &mut R) -> io::Result<RawInfo> {
    let size = r.seek(SeekFrom::End(0))?;
    let mut s = Source { r, size, le: true };
    let head = s.bytes(0, 8)?;
    s.le = match &head[..2] {
        b"II" => true,
        b"MM" => false,
        _ => return Err(io::ErrorKind::InvalidData.into()),
    };
    let mut info = RawInfo { preview: None, orientation: 1, sensor_long_side: 0, adobe_rgb: false };
    let mut pending = vec![s.u32(&head[4..]) as u64];
    let mut seen = HashSet::new();
    let mut interop = None;
    while let Some(at) = pending.pop() {
        if at == 0 || seen.len() >= MAX_IFDS || !seen.insert(at) {
            continue;
        }
        let Ok(count) = s.bytes(at, 2).map(|b| s.u16(&b)) else { continue };
        if count > MAX_TAGS {
            continue;
        }
        let Ok(body) = s.bytes(at + 2, count as usize * 12) else { continue };
        let (mut strips, mut lengths, mut jpeg_at, mut jpeg_len) = (Vec::new(), Vec::new(), None, None);
        for entry in body.chunks_exact(12) {
            let tag = s.u16(entry);
            // Índice de interoperabilidad: Adobe RGB.
            if tag == 1 && interop == Some(at) && entry[8..].starts_with(b"R03") {
                info.adobe_rgb = true;
            }
            if !matches!(tag, 256 | 257 | 273 | 274 | 279 | 330 | 513 | 514 | 0x8769 | 0xA001 | 0xA005) {
                continue;
            }
            let v = s.values(entry);
            let Some(&first) = v.first() else { continue };
            match tag {
                256 | 257 => info.sensor_long_side = info.sensor_long_side.max(first),
                273 => strips = v,
                // La orientación principal es la del primer IFD.
                274 if seen.len() == 1 && (1..=8).contains(&first) => info.orientation = first as u16,
                279 => lengths = v,
                330 => pending.extend(v.iter().map(|o| *o as u64)),
                0x8769 => pending.push(first as u64),
                0xA001 if first == 2 => info.adobe_rgb = true,
                0xA005 => {
                    interop = Some(first as u64);
                    pending.push(first as u64);
                }
                513 => jpeg_at = Some(first as u64),
                514 => jpeg_len = Some(first as u64),
                _ => {}
            }
        }
        if let Ok(b) = s.bytes(at + 2 + body.len() as u64, 4) {
            pending.push(s.u32(&b) as u64);
        }
        let contiguous = strips.len() == lengths.len()
            && (1..strips.len()).all(|i| strips[i - 1] as u64 + lengths[i - 1] as u64 == strips[i] as u64);
        let from_strips = (contiguous && !strips.is_empty())
            .then(|| (strips[0] as u64, lengths.iter().map(|l| *l as u64).sum::<u64>()));
        for (offset, len) in [jpeg_at.zip(jpeg_len), from_strips].into_iter().flatten() {
            if let Some(p) = s.jpeg(offset, len)
                && info.preview.as_ref().is_none_or(|b| p.width as u64 * p.height as u64 > b.width as u64 * b.height as u64)
            {
                info.preview = Some(p);
            }
        }
    }
    Ok(info)
}

/// Genera archivos TIFF y JPEG mínimos para las pruebas.
#[cfg(test)]
pub mod sample {
    pub struct Tiff {
        pub bytes: Vec<u8>,
        le: bool,
    }

    impl Tiff {
        pub fn new(le: bool) -> Tiff {
            let mut t = Tiff { bytes: if le { b"II".to_vec() } else { b"MM".to_vec() }, le };
            t.u16(42);
            t.u32(0);
            t
        }
        fn u16(&mut self, v: u16) {
            self.bytes.extend(if self.le { v.to_le_bytes() } else { v.to_be_bytes() });
        }
        fn u32(&mut self, v: u32) {
            self.bytes.extend(if self.le { v.to_le_bytes() } else { v.to_be_bytes() });
        }
        pub fn blob(&mut self, data: &[u8]) -> u32 {
            let at = self.bytes.len() as u32;
            self.bytes.extend(data);
            at
        }
        /// Todas las etiquetas se escriben como LONG, salvo la orientación (SHORT).
        pub fn ifd(&mut self, tags: &[(u16, &[u32])], next: u32) -> u32 {
            let mut placed = Vec::new();
            for (tag, values) in tags {
                let at = self.bytes.len() as u32;
                if values.len() > 1 {
                    values.iter().for_each(|v| self.u32(*v));
                }
                placed.push((*tag, values, at));
            }
            let start = self.bytes.len() as u32;
            self.u16(tags.len() as u16);
            for (tag, values, at) in placed {
                self.u16(tag);
                if tag == 274 {
                    self.u16(3);
                    self.u32(1);
                    self.u16(values[0] as u16);
                    self.u16(0);
                } else {
                    self.u16(4);
                    self.u32(values.len() as u32);
                    self.u32(if values.len() > 1 { at } else { values[0] });
                }
            }
            self.u32(next);
            start
        }
        pub fn finish(mut self, first: u32) -> Vec<u8> {
            let b = if self.le { first.to_le_bytes() } else { first.to_be_bytes() };
            self.bytes[4..8].copy_from_slice(&b);
            self.bytes
        }
    }

    pub fn jpeg(w: u16, h: u16, sof: u8) -> Vec<u8> {
        let mut j = vec![0xFF, 0xD8, 0xFF, 0xE0, 0, 6, 1, 2, 3, 4, 0xFF, 0xC0 + sof, 0, 11, 8];
        j.extend(h.to_be_bytes());
        j.extend(w.to_be_bytes());
        j.extend([1, 1, 0x11, 0, 0xFF, 0xDA, 0, 2]);
        j.extend([7; 40]);
        j.extend([0xFF, 0xD9]);
        j
    }
}

#[cfg(test)]
mod tests {
    use super::sample::{Tiff, jpeg};
    use super::*;
    use std::io::Cursor;

    fn look(b: Vec<u8>) -> RawInfo {
        inspect(&mut Cursor::new(b)).unwrap()
    }

    #[test]
    fn finds_strip_jpeg_in_ifd0() {
        let j = jpeg(6000, 4000, 0);
        let mut t = Tiff::new(true);
        let at = t.blob(&j);
        let i = t.ifd(&[(256, &[6000]), (257, &[4000]), (259, &[6]), (273, &[at]), (274, &[8]), (279, &[j.len() as u32])], 0);
        let r = look(t.finish(i));
        assert_eq!(r.preview, Some(Preview { offset: at as u64, len: j.len() as u64, width: 6000, height: 4000 }));
        assert_eq!((r.orientation, r.sensor_long_side), (8, 6000));
    }

    #[test]
    fn finds_jpeg_tags_in_chained_ifd() {
        let (small, big) = (jpeg(1616, 1080, 0), jpeg(7008, 4672, 0));
        let mut t = Tiff::new(true);
        let (a, b) = (t.blob(&small), t.blob(&big));
        let last = t.ifd(&[(513, &[b]), (514, &[big.len() as u32])], 0);
        let mid = t.ifd(&[(259, &[6])], last);
        let first = t.ifd(&[(513, &[a]), (514, &[small.len() as u32])], mid);
        let p = look(t.finish(first)).preview.unwrap();
        assert_eq!((p.offset, p.width, p.height), (b as u64, 7008, 4672));
    }

    #[test]
    fn finds_jpeg_in_subifd() {
        let j = jpeg(4080, 3060, 0);
        let mut t = Tiff::new(true);
        let at = t.blob(&j);
        let other = t.ifd(&[(256, &[10])], 0);
        let sub = t.ifd(&[(259, &[7]), (273, &[at]), (279, &[j.len() as u32])], 0);
        let first = t.ifd(&[(256, &[4080]), (257, &[3060]), (330, &[other, sub])], 0);
        let p = look(t.finish(first)).preview.unwrap();
        assert_eq!((p.offset, p.width), (at as u64, 4080));
    }

    #[test]
    fn accepts_contiguous_strips_only() {
        let j = jpeg(800, 600, 0);
        let half = (j.len() / 2) as u32;
        let rest = j.len() as u32 - half;
        for (gap, found) in [(0, true), (5, false)] {
            let mut t = Tiff::new(true);
            let at = t.blob(&j);
            t.blob(&[0; 16]);
            let i = t.ifd(&[(259, &[7]), (273, &[at, at + half + gap]), (279, &[half, rest])], 0);
            let p = look(t.finish(i)).preview;
            assert_eq!(p.map(|p| p.len), found.then_some(j.len() as u64));
        }
    }

    #[test]
    fn picks_largest_baseline_and_skips_lossless_sensor_data() {
        let mut t = Tiff::new(true);
        let mut next = 0;
        for (w, sof) in [(1616, 0), (7008, 2), (160, 0), (9000, 3)] {
            let j = jpeg(w, w / 2, sof);
            let at = t.blob(&j);
            next = t.ifd(&[(259, &[7]), (273, &[at]), (279, &[j.len() as u32])], next);
        }
        assert_eq!(look(t.finish(next)).preview.unwrap().width, 7008);
    }

    #[test]
    fn reads_big_endian() {
        let j = jpeg(300, 200, 0);
        let mut t = Tiff::new(false);
        let at = t.blob(&j);
        let i = t.ifd(&[(259, &[6]), (273, &[at]), (274, &[6]), (279, &[j.len() as u32])], 0);
        let r = look(t.finish(i));
        assert_eq!((r.preview.unwrap().width, r.orientation), (300, 6));
    }

    #[test]
    fn no_preview_keeps_sensor_size() {
        let mut t = Tiff::new(true);
        let i = t.ifd(&[(256, &[6096]), (257, &[4051])], 0);
        let r = look(t.finish(i));
        assert_eq!((r.preview, r.orientation, r.sensor_long_side), (None, 1, 6096));
    }

    #[test]
    fn cyclic_ifd_terminates() {
        let mut t = Tiff::new(true);
        let here = t.bytes.len() as u32;
        let i = t.ifd(&[(256, &[10]), (330, &[here])], here);
        assert_eq!(i, here);
        assert_eq!(look(t.finish(i)).preview, None);
    }

    #[test]
    fn not_a_tiff_is_error() {
        assert!(inspect(&mut Cursor::new(b"hola mundo".to_vec())).is_err());
    }

    #[test]
    fn truncated_or_corrupt_never_panics() {
        let j = jpeg(800, 600, 0);
        let mut t = Tiff::new(true);
        let at = t.blob(&j);
        let sub = t.ifd(&[(513, &[at]), (514, &[j.len() as u32])], 0);
        let i = t.ifd(&[(259, &[7]), (273, &[at, at + 9]), (279, &[9, 9]), (330, &[sub, sub])], sub);
        let whole = t.finish(i);
        for n in 0..whole.len() {
            let _ = inspect(&mut Cursor::new(whole[..n].to_vec()));
            for bad in [0x00, 0x7F, 0xFF] {
                let mut c = whole.clone();
                c[n] = bad;
                let _ = inspect(&mut Cursor::new(c));
            }
        }
    }
}
