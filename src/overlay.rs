//! Dibuja los controles flotantes sobre la foto.

use std::mem::ManuallyDrop;
use std::sync::Arc;

use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::core::{HSTRING, Interface, PCWSTR, Result, w};
use windows_numerics::{Matrix3x2, Vector2};

use crate::decode::Picture;
use crate::metadata::Histogram;
use crate::text::{self, tr};
use crate::ui::{Control, Hit, Layout, Menu, Rect, Title, labels, shortcut};

/// Todo lo que hace falta para dibujar un fotograma de los controles.
pub struct Overlay {
    pub layout: Layout,
    pub opacity: f32,
    /// Opacidad propia de las flechas anterior y siguiente.
    pub arrows: [f32; 2],
    pub scale: f32,
    pub hover: Option<Hit>,
    pub title: Title,
    pub counter: String,
    pub zoom: String,
    pub menu: Option<Menu>,
    /// Texto del aviso.
    pub notice: &'static str,
    /// La foto se ve entera.
    pub fit: bool,
    /// Fila del menú de zoom que corresponde al zoom actual.
    pub level: Option<usize>,
    pub maximized: bool,
    pub fullscreen: bool,
    pub favorite: bool,
    /// Solo se ven favoritas.
    pub filtered: bool,
    /// Se marcan luces y sombras.
    pub clipping: bool,
    /// Se resalta lo enfocado.
    pub focus: bool,
    /// Se ordena por fecha.
    pub by_date: bool,
    /// Hay una presentación en marcha.
    pub playing: bool,
    /// Líneas bajo el histograma.
    pub rows: Vec<String>,
    pub histogram: Option<Histogram>,
    pub thumbs: Vec<Thumb>,
}

impl Overlay {
    /// El botón corresponde a algo que está activado.
    fn active(&self, c: Control) -> bool {
        match c {
            Control::Fit => self.fit,
            Control::Focus => self.focus,
            Control::Clipping => self.clipping,
            Control::Info => self.layout.panel.is_some(),
            _ => false,
        }
    }
    fn level(&self, c: Control) -> f32 {
        match c {
            Control::Prev => self.arrows[0],
            Control::Next => self.arrows[1],
            c if self.layout.off.contains(&c) => 0.35,
            _ => 1.0,
        }
    }
}

/// Miniatura de la tira, en el orden de `layout.strip`.
pub struct Thumb {
    pub pic: Option<Arc<Picture>>,
    pub cloud: bool,
    pub current: bool,
}

/// Miniaturas ya copiadas a la gráfica: solo las visibles.
pub type Uploaded = Vec<(Arc<Picture>, ID2D1Bitmap1)>;

const fn color(rgb: u32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: ((rgb >> 16) & 255) as f32 / 255.0,
        g: ((rgb >> 8) & 255) as f32 / 255.0,
        b: (rgb & 255) as f32 / 255.0,
        a,
    }
}
const SURFACE: D2D1_COLOR_F = color(0x18191D, 0.80);
const BORDER: D2D1_COLOR_F = color(0xFFFFFF, 0.11);
const HOVER: D2D1_COLOR_F = color(0xFFFFFF, 0.10);
const PRESSABLE_HOVER: D2D1_COLOR_F = color(0xFFFFFF, 0.20);
const CLOSE_HOVER: D2D1_COLOR_F = color(0xC42B1C, 1.0);
const ACTIVE: D2D1_COLOR_F = color(0xF3F3F3, 1.0);
pub const SECONDARY: D2D1_COLOR_F = color(0x9E9E9E, 1.0);
/// Texto de lo que no se deshace a la ligera.
const WARNING: D2D1_COLOR_F = color(0xFF8A80, 1.0);
const BADGE: D2D1_COLOR_F = color(0xFFFFFF, 0.14);
const RED: D2D1_COLOR_F = color(0xE5484D, 0.42);
const GREEN: D2D1_COLOR_F = color(0x46A758, 0.42);
const BLUE: D2D1_COLOR_F = color(0x3E82F7, 0.42);
const LUMA: D2D1_COLOR_F = color(0xF3F3F3, 0.6);
const BLUR: f32 = 16.0;

pub struct Fonts {
    factory: IDWriteFactory,
    pub message: IDWriteTextFormat,
    title: IDWriteTextFormat,
    small: IDWriteTextFormat,
    /// Atajos del menú.
    trailing: IDWriteTextFormat,
    icons: IDWriteTextFormat,
}

impl Fonts {
    pub fn new(scale: f32) -> Result<Fonts> {
        // SAFETY: creación de objetos sin punteros externos.
        unsafe {
            let factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let format = |family: PCWSTR, size: f32| {
                let f = factory.CreateTextFormat(
                    family,
                    None,
                    DWRITE_FONT_WEIGHT_NORMAL,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size * scale,
                    w!("es"),
                )?;
                f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
                f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                Result::Ok(f)
            };
            let text = w!("Segoe UI Variable Text");
            let (message, title, small) = (format(text, 14.0)?, format(text, 12.0)?, format(text, 12.0)?);
            let trailing = format(text, 12.0)?;
            trailing.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING)?;
            let icons = format(w!("Segoe Fluent Icons"), 14.0)?;
            title.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING)?;
            let dots = factory.CreateEllipsisTrimmingSign(&title)?;
            let trim = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() };
            title.SetTrimming(&trim, &dots)?;
            Ok(Fonts { factory, message, title, small, trailing, icons })
        }
    }
}

/// Trazos de cada icono en una cuadrícula de 16x16.
fn strokes(c: Control, o: &Overlay) -> &'static [&'static [(f32, f32)]] {
    match c {
        Control::Minimize => &[&[(3.5, 8.5), (12.5, 8.5)]],
        Control::Maximize if o.maximized => &[
            &[(3.5, 5.5), (10.5, 5.5), (10.5, 12.5), (3.5, 12.5), (3.5, 5.5)],
            &[(5.5, 5.5), (5.5, 3.5), (12.5, 3.5), (12.5, 10.5), (10.5, 10.5)],
        ],
        Control::Maximize => &[&[(3.5, 3.5), (12.5, 3.5), (12.5, 12.5), (3.5, 12.5), (3.5, 3.5)]],
        Control::CloseWindow => &[&[(3.5, 3.5), (12.5, 12.5)], &[(12.5, 3.5), (3.5, 12.5)]],
        Control::Prev | Control::Back => &[&[(10.0, 2.5), (4.5, 8.0), (10.0, 13.5)]],
        Control::Next | Control::Forward => &[&[(6.0, 2.5), (11.5, 8.0), (6.0, 13.5)]],
        Control::ZoomOut => &[&[(3.0, 8.0), (13.0, 8.0)]],
        Control::ZoomIn => &[&[(3.0, 8.0), (13.0, 8.0)], &[(8.0, 3.0), (8.0, 13.0)]],
        Control::Focus => &[
            &[(2.5, 6.0), (2.5, 2.5), (6.0, 2.5)],
            &[(10.0, 2.5), (13.5, 2.5), (13.5, 6.0)],
            &[(13.5, 10.0), (13.5, 13.5), (10.0, 13.5)],
            &[(6.0, 13.5), (2.5, 13.5), (2.5, 10.0)],
        ],
        // Media esfera oscura y media clara: las líneas la rellenan.
        Control::Clipping => &[
            &[(8.0, 1.8), (8.0, 14.2)],
            &[(9.0, 1.9), (9.0, 14.1)],
            &[(10.0, 2.3), (10.0, 13.7)],
            &[(11.0, 2.8), (11.0, 13.2)],
            &[(12.0, 3.6), (12.0, 12.4)],
            &[(13.0, 4.8), (13.0, 11.2)],
        ],
        Control::Info => &[&[(8.0, 7.0), (8.0, 11.5)], &[(8.0, 4.5), (8.0, 4.6)]],
        Control::ZoomMenu | Control::Fit | Control::Share | Control::Rotate | Control::Favorite | Control::More => &[],
    }
}

fn rectf(r: Rect) -> D2D_RECT_F {
    D2D_RECT_F { left: r.x, top: r.y, right: r.x + r.w, bottom: r.y + r.h }
}
fn rounded(r: Rect, radius: f32) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT { rect: rectf(r), radiusX: radius, radiusY: radius }
}

struct Painter<'a> {
    ctx: &'a ID2D1DeviceContext,
    brush: ID2D1SolidColorBrush,
    round: ID2D1StrokeStyle,
    fonts: &'a Fonts,
    o: &'a Overlay,
}

/// Capa con forma y opacidad. Hay que cerrarla con `PopLayer`.
unsafe fn push_layer(ctx: &ID2D1DeviceContext, bounds: Rect, mask: Option<ID2D1Geometry>, opacity: f32) {
    let mut p = D2D1_LAYER_PARAMETERS1 {
        contentBounds: rectf(bounds),
        geometricMask: ManuallyDrop::new(mask),
        maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
        maskTransform: Matrix3x2::identity(),
        opacity,
        opacityBrush: ManuallyDrop::new(None),
        layerOptions: D2D1_LAYER_OPTIONS1_NONE,
    };
    unsafe {
        ctx.PushLayer(&p, None);
        ManuallyDrop::drop(&mut p.geometricMask);
    }
}

impl Painter<'_> {
    unsafe fn with(&self, c: &D2D1_COLOR_F) -> &ID2D1SolidColorBrush {
        unsafe { self.brush.SetColor(c) };
        &self.brush
    }

    unsafe fn text(&self, s: &str, r: Rect, c: &D2D1_COLOR_F) {
        unsafe { self.text_in(&self.fonts.small, s, r, c) };
    }

    unsafe fn text_in(&self, font: &IDWriteTextFormat, s: &str, r: Rect, c: &D2D1_COLOR_F) {
        let s: Vec<u16> = s.encode_utf16().collect();
        unsafe {
            self.ctx.DrawText(
                &s,
                font,
                &rectf(r),
                self.with(c),
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            )
        };
    }

    /// Nombre, etiqueta RAW y datos, en una línea. Si no cabe, se acortan los datos y luego el nombre.
    unsafe fn title(&self) -> Result<()> {
        let o = self.o;
        let px = |v: f32| (v * o.scale).round();
        let bar = o.layout.titlebar;
        let right = o.layout.items.iter().filter(|(_, r)| r.y == 0.0).map(|(_, r)| r.x).fold(bar.w, f32::min) - px(14.0);
        let line = |s: &str, x: f32, c: &D2D1_COLOR_F| unsafe {
            let l = self.fonts.factory.CreateTextLayout(&HSTRING::from(s), &self.fonts.title, (right - x).max(1.0), bar.h)?;
            let mut m = DWRITE_TEXT_METRICS::default();
            l.GetMetrics(&mut m)?;
            self.ctx.DrawTextLayout(Vector2 { x, y: 0.0 }, &l, self.with(c), D2D1_DRAW_TEXT_OPTIONS_CLIP);
            Result::Ok(x + m.width.ceil())
        };
        unsafe {
            let mut x = line(&o.title.name, px(14.0), &ACTIVE)? + px(10.0);
            let badge = Rect { x, y: ((bar.h - px(17.0)) / 2.0).round(), w: px(36.0), h: px(17.0) };
            if o.title.raw && badge.x + badge.w < right {
                self.ctx.FillRoundedRectangle(&rounded(badge, 4.0 * o.scale), self.with(&BADGE));
                self.text(text::RAW, badge, &ACTIVE);
                x += badge.w + px(10.0);
            }
            if !o.title.rest.is_empty() && x + px(30.0) < right {
                line(&o.title.rest, x, &SECONDARY)?;
            }
        }
        Ok(())
    }

    unsafe fn control(&self, c: Control, r: Rect) {
        let o = self.o;
        let hot = o.hover == Some(Hit::Control(c));
        unsafe {
            if o.active(c) {
                self.ctx.FillRoundedRectangle(&rounded(r, 6.0 * o.scale), self.with(&HOVER));
            }
            if hot {
                let (fill, radius) = match c {
                    Control::CloseWindow => (&CLOSE_HOVER, 0.0),
                    Control::Minimize | Control::Maximize | Control::Share => (&HOVER, 0.0),
                    Control::Prev | Control::Next => (&HOVER, r.w / 2.0),
                    _ => (&HOVER, 6.0 * o.scale),
                };
                self.ctx.FillRoundedRectangle(&rounded(r, radius), self.with(fill));
            }
            if c == Control::ZoomMenu {
                self.text(&o.zoom, r, &ACTIVE);
                return;
            }
            if c == Control::Fit {
                self.text(tr(text::FIT), r, &ACTIVE);
                return;
            }
            let glyph = match c {
                Control::Share => "\u{E72D}",
                Control::Rotate => "\u{E7AD}",
                Control::Favorite if o.favorite => "\u{E735}",
                Control::Favorite => "\u{E734}",
                Control::More => "\u{E712}",
                _ => "",
            };
            if !glyph.is_empty() {
                self.text_in(&self.fonts.icons, glyph, r, &ACTIVE);
                return;
            }
            let window = matches!(c, Control::Minimize | Control::Maximize | Control::CloseWindow);
            let size = if window { 13.0 } else { 16.0 } * o.scale;
            let (x, y) = ((r.x + (r.w - size) / 2.0).round(), (r.y + (r.h - size) / 2.0).round());
            let point = |p: (f32, f32)| Vector2 { x: x + p.0 * size / 16.0, y: y + p.1 * size / 16.0 };
            let brush = self.with(&ACTIVE);
            for line in strokes(c, o) {
                for s in line.windows(2) {
                    self.ctx.DrawLine(point(s[0]), point(s[1]), brush, 1.2 * o.scale, &self.round);
                }
            }
            if c == Control::Focus {
                let dot = D2D1_ELLIPSE { point: point((8.0, 8.0)), radiusX: size * 0.13, radiusY: size * 0.13 };
                self.ctx.FillEllipse(&dot, brush);
            }
            if matches!(c, Control::Info | Control::Clipping) {
                let r = size * 0.42;
                let circle = D2D1_ELLIPSE { point: point((8.0, 8.0)), radiusX: r, radiusY: r };
                self.ctx.DrawEllipse(&circle, brush, 1.2 * o.scale, None);
            }
        }
    }
}

impl Painter<'_> {
    /// Dibuja con una opacidad propia. La capa se cierra aunque `draw` falle.
    unsafe fn faded<T>(&self, r: Rect, level: f32, draw: impl FnOnce() -> T) -> T {
        if level >= 1.0 {
            return draw();
        }
        unsafe {
            push_layer(self.ctx, r, None, level);
            let result = draw();
            self.ctx.PopLayer();
            result
        }
    }

    /// Superficie translúcida con desenfoque y borde.
    unsafe fn surface(&self, r: Rect, radius: f32, blurred: &ID2D1Image) -> Result<()> {
        let ctx = self.ctx;
        unsafe {
            let shape = ctx.GetFactory()?.CreateRoundedRectangleGeometry(&rounded(r, radius))?.cast()?;
            push_layer(ctx, r, Some(shape), 1.0);
            let at = Vector2 { x: r.x, y: r.y };
            ctx.DrawImage(blurred, Some(&at), None, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_COMPOSITE_MODE_SOURCE_OVER);
            ctx.FillRectangle(&rectf(r), self.with(&SURFACE));
            ctx.PopLayer();
            if radius > 0.0 {
                let line = self.o.scale.round().max(1.0);
                let half = line / 2.0;
                let inner = Rect { x: r.x + half, y: r.y + half, w: r.w - line, h: r.h - line };
                ctx.DrawRoundedRectangle(&rounded(inner, radius - half), self.with(&BORDER), line, None);
            }
        }
        Ok(())
    }

    unsafe fn histogram(&self, h: &Histogram, r: Rect) -> Result<()> {
        // Los extremos quemados no deben aplastar el resto de la curva.
        let peak = [&h.r, &h.g, &h.b].iter().flat_map(|c| &c[1..255]).max().copied().unwrap_or(0).max(1) as f32;
        let curve = |c: &[u32; 256], closed: bool| unsafe {
            let shape = self.ctx.GetFactory()?.CreatePathGeometry()?;
            let sink = shape.Open()?;
            let bottom = r.y + r.h;
            let points: Vec<Vector2> = c
                .iter()
                .enumerate()
                .map(|(i, v)| Vector2 {
                    x: r.x + r.w * i as f32 / 255.0,
                    y: bottom - r.h * (*v as f32 / peak).min(1.0),
                })
                .collect();
            if closed {
                sink.BeginFigure(Vector2 { x: r.x, y: bottom }, D2D1_FIGURE_BEGIN_FILLED);
                sink.AddLines(&points);
                sink.AddLines(&[Vector2 { x: r.x + r.w, y: bottom }]);
                sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            } else {
                sink.BeginFigure(points[0], D2D1_FIGURE_BEGIN_HOLLOW);
                sink.AddLines(&points[1..]);
                sink.EndFigure(D2D1_FIGURE_END_OPEN);
            }
            sink.Close()?;
            Result::Ok(shape)
        };
        unsafe {
            // Donde coinciden los tres canales el color tiende a gris.
            self.ctx.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_ADD);
            let filled = [(&h.r, RED), (&h.g, GREEN), (&h.b, BLUE)]
                .into_iter()
                .try_for_each(|(c, tint)| {
                    self.ctx.FillGeometry(&curve(c, true)?, self.with(&tint), None);
                    Result::Ok(())
                });
            self.ctx.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_SOURCE_OVER);
            filled?;
            self.ctx.DrawGeometry(&curve(&h.luma, false)?, self.with(&LUMA), self.o.scale, None);
        }
        Ok(())
    }

    unsafe fn strip(&self, uploaded: &mut Uploaded) -> Result<()> {
        let Some(strip) = &self.o.layout.strip else {
            uploaded.clear();
            return Ok(());
        };
        let s = self.o.scale;
        uploaded.retain(|(p, _)| self.o.thumbs.iter().filter_map(|t| t.pic.as_ref()).any(|q| Arc::ptr_eq(p, q)));
        for ((i, r), t) in strip.thumbs.iter().zip(&self.o.thumbs) {
            let shape = rounded(*r, 4.0 * s);
            let bright = t.current || self.o.hover == Some(Hit::Thumb(*i));
            unsafe {
                if let Some(p) = &t.pic {
                    let known = uploaded.iter().find(|(q, _)| Arc::ptr_eq(p, q)).map(|(_, b)| b.clone());
                    let bitmap = match known {
                        Some(b) => b,
                        None => {
                            let b = self.upload(p)?;
                            uploaded.push((p.clone(), b.clone()));
                            b
                        }
                    };
                    // Llena el cuadro y recorta lo que sobra.
                    let k = (r.w / p.w as f32).max(r.h / p.h as f32);
                    let (dx, dy) = (r.x + (r.w - p.w as f32 * k) / 2.0, r.y + (r.h - p.h as f32 * k) / 2.0);
                    let look = D2D1_BRUSH_PROPERTIES {
                        opacity: if bright { 1.0 } else { 0.65 },
                        transform: Matrix3x2 { m11: k, m12: 0.0, m21: 0.0, m22: k, m31: dx, m32: dy },
                    };
                    let how = D2D1_BITMAP_BRUSH_PROPERTIES1 {
                        interpolationMode: D2D1_INTERPOLATION_MODE_LINEAR,
                        ..Default::default()
                    };
                    let brush = self.ctx.CreateBitmapBrush(&bitmap, Some(&how), Some(&look))?;
                    self.ctx.FillRoundedRectangle(&shape, &brush);
                } else {
                    self.ctx.FillRoundedRectangle(&shape, self.with(&HOVER));
                }
                if t.cloud {
                    let side = (22.0 * s).round();
                    let corner = Rect { x: r.x + r.w - side, y: r.y + r.h - side, w: side, h: side };
                    let badge = if t.pic.is_some() { corner } else { *r };
                    if t.pic.is_some() {
                        self.ctx.FillRoundedRectangle(&rounded(badge, 4.0 * s), self.with(&SURFACE));
                    }
                    self.text_in(&self.fonts.icons, "\u{E753}", badge, &ACTIVE);
                }
                if t.current {
                    let line = (2.0 * s).round();
                    let around = Rect { x: r.x - line, y: r.y - line, w: r.w + line * 2.0, h: r.h + line * 2.0 };
                    self.ctx.DrawRoundedRectangle(&rounded(around, 6.0 * s), self.with(&ACTIVE), line, None);
                }
            }
        }
        Ok(())
    }

    unsafe fn toast(&self) {
        let Some(t) = &self.o.layout.toast else { return };
        unsafe {
            self.text(tr(self.o.notice), t.label, &ACTIVE);
            if let Some(r) = t.undo {
                let hot = self.o.hover == Some(Hit::Undo);
                let fill = if hot { &PRESSABLE_HOVER } else { &HOVER };
                self.ctx.FillRoundedRectangle(&rounded(r, 6.0 * self.o.scale), self.with(fill));
                self.text(tr(text::UNDO), r, &ACTIVE);
            }
        }
    }

    unsafe fn upload(&self, p: &Picture) -> Result<ID2D1Bitmap1> {
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            ..Default::default()
        };
        let size = D2D_SIZE_U { width: p.w, height: p.h };
        unsafe { self.ctx.CreateBitmap(size, Some(p.bgra.as_ptr().cast()), p.w * 4, &props) }
    }

    unsafe fn info(&self) -> Result<()> {
        let Some(p) = &self.o.layout.panel else { return Ok(()) };
        unsafe {
            for (i, (r, line)) in p.rows.iter().zip(&self.o.rows).enumerate() {
                self.text_in(&self.fonts.title, line, *r, if i == 0 { &ACTIVE } else { &SECONDARY });
            }
            self.o.histogram.as_ref().map_or(Ok(()), |h| self.histogram(h, p.histogram))
        }
    }
}

/// Se llama entre `BeginDraw` y `EndDraw`, con la foto ya dibujada.
pub fn draw(ctx: &ID2D1DeviceContext, o: &Overlay, fonts: &Fonts, uploaded: &mut Uploaded) -> Result<()> {
    let l = &o.layout;
    let mut panels = vec![(l.titlebar, 0.0)];
    panels.extend(
        l.items
            .iter()
            .filter(|(c, _)| matches!(c, Control::Prev | Control::Next) && o.level(*c) > 0.0)
            .map(|(_, r)| (*r, r.w / 2.0)),
    );
    if l.dock.w > 0.0 {
        panels.push((l.dock, 10.0 * o.scale));
    }
    if let Some((r, _)) = &l.menu {
        panels.push((*r, 8.0 * o.scale));
    }
    if o.opacity == 0.0 {
        panels.clear();
    }
    // La tarjeta se desvanece con los controles, pero va debajo del menú.
    let chrome = panels.len();
    panels.extend(l.panel.as_ref().filter(|_| o.opacity > 0.0).map(|p| (p.rect, 10.0 * o.scale)));
    let card = panels.len();
    // Lo que el usuario abrió no se desvanece.
    panels.extend(l.strip.as_ref().map(|s| (s.rect, 0.0)));
    panels.extend(l.toast.as_ref().map(|t| (t.rect, 10.0 * o.scale)));
    // SAFETY: todos los objetos pertenecen al mismo dispositivo y viven durante la llamada.
    unsafe {
        let factory = ctx.GetFactory()?;
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE },
            dpiX: 96.0,
            dpiY: 96.0,
            ..Default::default()
        };
        // Primero se copia lo que hay debajo: no se puede leer el lienzo con una capa abierta.
        let mut blurred = Vec::new();
        for (r, _) in &panels {
            let size = D2D_SIZE_U { width: r.w as u32, height: r.h as u32 };
            let from = D2D_RECT_U {
                left: r.x as u32,
                top: r.y as u32,
                right: r.x as u32 + size.width,
                bottom: r.y as u32 + size.height,
            };
            let copy = ctx.CreateBitmap(size, None, 0, &props)?;
            copy.CopyFromRenderTarget(None, ctx, Some(&from))?;
            let blur = ctx.CreateEffect(&CLSID_D2D1GaussianBlur)?;
            blur.SetInput(0, &copy, true);
            let set = |index: i32, kind, data: [u8; 4]| blur.SetValue(index as u32, kind, &data);
            set(
                D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION.0,
                D2D1_PROPERTY_TYPE_FLOAT,
                (BLUR * o.scale).to_ne_bytes(),
            )?;
            set(
                D2D1_GAUSSIANBLUR_PROP_BORDER_MODE.0,
                D2D1_PROPERTY_TYPE_ENUM,
                D2D1_BORDER_MODE_HARD.0.to_ne_bytes(),
            )?;
            blurred.push(blur.GetOutput()?);
        }
        let style = D2D1_STROKE_STYLE_PROPERTIES {
            startCap: D2D1_CAP_STYLE_ROUND,
            endCap: D2D1_CAP_STYLE_ROUND,
            lineJoin: D2D1_LINE_JOIN_ROUND,
            miterLimit: 1.0,
            ..Default::default()
        };
        let p = Painter {
            ctx,
            brush: ctx.CreateSolidColorBrush(&ACTIVE, None)?,
            round: factory.CreateStrokeStyle(&style, None)?,
            fonts,
            o,
        };
        for ((r, radius), image) in panels.iter().zip(&blurred).take(card).skip(chrome) {
            p.faded(*r, o.opacity, || p.surface(*r, *radius, image).and_then(|()| p.info()))?;
        }
        for ((r, radius), image) in panels.iter().zip(&blurred).skip(card) {
            p.surface(*r, *radius, image)?;
        }
        p.strip(uploaded)?;
        p.toast();
        if chrome == 0 {
            return Ok(());
        }

        let everything = Rect { x: 0.0, y: 0.0, w: l.titlebar.w, h: 1e6 };
        push_layer(ctx, everything, None, o.opacity);
        // La capa se cierra aunque algo falle.
        let surfaces = panels
            .iter()
            .zip(&blurred)
            .take(chrome)
            .try_for_each(|((r, radius), image)| {
                let arrow = l.items.iter().find(|(_, a)| a == r).map_or(1.0, |(c, _)| o.level(*c));
                p.faded(*r, arrow, || p.surface(*r, *radius, image))
            });
        let title = surfaces.and_then(|()| p.title());
        for (c, r) in &l.items {
            p.faded(*r, o.level(*c), || p.control(*c, *r));
        }
        for r in &l.separators {
            ctx.FillRectangle(&rectf(*r), p.with(&BORDER));
        }
        if !o.counter.is_empty() && l.counter.w > 0.0 {
            p.text(&o.counter, l.counter, &ACTIVE);
        }
        for r in &l.menu_lines {
            ctx.FillRectangle(&rectf(*r), p.with(&BORDER));
        }
        if let (Some((_, rows)), Some(menu)) = (&l.menu, o.menu) {
            for (i, (r, label)) in rows.iter().zip(labels(menu)).enumerate() {
                let label = match label {
                    text::FULLSCREEN if o.fullscreen => text::END_FULLSCREEN,
                    text::MARK_FAVORITE if o.favorite => text::UNMARK_FAVORITE,
                    text::ONLY_FAVORITES if o.filtered => text::ALL_PHOTOS,
                    text::SLIDESHOW if o.playing => text::END_SLIDESHOW,
                    text::SORT_BY_DATE if o.by_date => text::SORT_BY_NAME,
                    text::SHOW_CLIPPING if o.clipping => text::HIDE_CLIPPING,
                    text::SHOW_FOCUS if o.focus => text::HIDE_FOCUS,
                    _ => label,
                };
                let hot = o.hover == Some(Hit::MenuItem(i));
                if hot {
                    ctx.FillRoundedRectangle(&rounded(*r, 6.0 * o.scale), p.with(&HOVER));
                }
                if menu == Menu::More {
                    let pad = (10.0 * o.scale).round();
                    let inner = Rect { x: r.x + pad, w: r.w - pad * 2.0, ..*r };
                    p.text_in(&fonts.title, tr(label), inner, if label == text::DELETE { &WARNING } else { &ACTIVE });
                    p.text_in(&fonts.trailing, tr(shortcut(i)), inner, &SECONDARY);
                } else {
                    p.text(&text::figures(tr(label)), *r, if hot || o.level == Some(i) { &ACTIVE } else { &SECONDARY });
                }
            }
        }
        ctx.PopLayer();
        title
    }
}
