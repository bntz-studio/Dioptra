//! Dibuja los controles flotantes sobre la foto.

use std::mem::ManuallyDrop;

use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::core::{HSTRING, Interface, Result, w};
use windows_numerics::{Matrix3x2, Vector2};

use crate::ui::{Control, Hit, Layout, Rect, ZOOM_LEVELS};

/// Todo lo que hace falta para dibujar un fotograma de los controles.
pub struct Overlay {
    pub layout: Layout,
    pub opacity: f32,
    pub scale: f32,
    pub hover: Option<Hit>,
    /// Texto y cuántos caracteres del principio son el nombre.
    pub title: (String, usize),
    pub counter: String,
    pub zoom: String,
    /// Fila del menú que corresponde al zoom actual.
    pub level: Option<usize>,
    pub maximized: bool,
    pub fullscreen: bool,
}

const fn color(rgb: u32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: ((rgb >> 16) & 255) as f32 / 255.0,
        g: ((rgb >> 8) & 255) as f32 / 255.0,
        b: (rgb & 255) as f32 / 255.0,
        a,
    }
}
const SURFACE: D2D1_COLOR_F = color(0x1E1E1E, 0.72);
const BORDER: D2D1_COLOR_F = color(0xFFFFFF, 0.08);
const HOVER: D2D1_COLOR_F = color(0xFFFFFF, 0.10);
const CLOSE_HOVER: D2D1_COLOR_F = color(0xC42B1C, 1.0);
const ACTIVE: D2D1_COLOR_F = color(0xF3F3F3, 1.0);
pub const SECONDARY: D2D1_COLOR_F = color(0x9E9E9E, 1.0);
const BLUR: f32 = 16.0;

pub struct Fonts {
    factory: IDWriteFactory,
    pub message: IDWriteTextFormat,
    title: IDWriteTextFormat,
    small: IDWriteTextFormat,
}

impl Fonts {
    pub fn new(scale: f32) -> Result<Fonts> {
        // SAFETY: creación de objetos sin punteros externos.
        unsafe {
            let factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let format = |size: f32| {
                let f = factory.CreateTextFormat(
                    w!("Segoe UI Variable Text"),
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
            let (message, title, small) = (format(14.0)?, format(12.0)?, format(12.0)?);
            title.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING)?;
            let dots = factory.CreateEllipsisTrimmingSign(&title)?;
            let trim = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() };
            title.SetTrimming(&trim, &dots)?;
            Ok(Fonts { factory, message, title, small })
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
        Control::Prev => &[&[(10.0, 2.5), (4.5, 8.0), (10.0, 13.5)]],
        Control::Next => &[&[(6.0, 2.5), (11.5, 8.0), (6.0, 13.5)]],
        Control::ZoomOut => &[&[(3.0, 8.0), (13.0, 8.0)]],
        Control::ZoomIn => &[&[(3.0, 8.0), (13.0, 8.0)], &[(8.0, 3.0), (8.0, 13.0)]],
        Control::Fullscreen if o.fullscreen => &[
            &[(6.0, 2.5), (6.0, 6.0), (2.5, 6.0)],
            &[(10.0, 2.5), (10.0, 6.0), (13.5, 6.0)],
            &[(10.0, 13.5), (10.0, 10.0), (13.5, 10.0)],
            &[(6.0, 13.5), (6.0, 10.0), (2.5, 10.0)],
        ],
        Control::Fullscreen => &[
            &[(2.5, 6.0), (2.5, 2.5), (6.0, 2.5)],
            &[(10.0, 2.5), (13.5, 2.5), (13.5, 6.0)],
            &[(13.5, 10.0), (13.5, 13.5), (10.0, 13.5)],
            &[(6.0, 13.5), (2.5, 13.5), (2.5, 10.0)],
        ],
        Control::ZoomMenu => &[],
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
        let s: Vec<u16> = s.encode_utf16().collect();
        unsafe {
            self.ctx.DrawText(
                &s,
                &self.fonts.small,
                &rectf(r),
                self.with(c),
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            )
        };
    }

    unsafe fn title(&self) -> Result<()> {
        let o = self.o;
        let margin = (14.0 * o.scale).round();
        let right = o.layout.items.iter().filter(|(_, r)| r.y == 0.0).map(|(_, r)| r.x).fold(f32::MAX, f32::min);
        let bar = o.layout.titlebar;
        let text = HSTRING::from(o.title.0.as_str());
        let name: usize = o.title.0.chars().take(o.title.1).map(char::len_utf16).sum();
        unsafe {
            let width = (right.min(bar.w) - margin * 2.0).max(1.0);
            let l = self.fonts.factory.CreateTextLayout(&text, &self.fonts.title, width, bar.h)?;
            let bright = self.ctx.CreateSolidColorBrush(&ACTIVE, None)?;
            l.SetDrawingEffect(&bright, DWRITE_TEXT_RANGE { startPosition: 0, length: name as u32 })?;
            let at = Vector2 { x: margin, y: 0.0 };
            self.ctx.DrawTextLayout(at, &l, self.with(&SECONDARY), D2D1_DRAW_TEXT_OPTIONS_CLIP);
        }
        Ok(())
    }

    unsafe fn control(&self, c: Control, r: Rect) {
        let o = self.o;
        let hot = o.hover == Some(Hit::Control(c));
        unsafe {
            if hot {
                let (fill, radius) = match c {
                    Control::CloseWindow => (&CLOSE_HOVER, 0.0),
                    Control::Minimize | Control::Maximize => (&HOVER, 0.0),
                    Control::Prev | Control::Next => (&HOVER, r.w / 2.0),
                    _ => (&HOVER, 6.0 * o.scale),
                };
                self.ctx.FillRoundedRectangle(&rounded(r, radius), self.with(fill));
            }
            if c == Control::ZoomMenu {
                self.text(&o.zoom, r, &ACTIVE);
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
        }
    }
}

/// Se llama entre `BeginDraw` y `EndDraw`, con la foto ya dibujada.
pub fn draw(ctx: &ID2D1DeviceContext, o: &Overlay, fonts: &Fonts) -> Result<()> {
    let l = &o.layout;
    let mut panels = vec![(l.titlebar, 0.0)];
    panels.extend(
        l.items.iter().filter(|(c, _)| matches!(c, Control::Prev | Control::Next)).map(|(_, r)| (*r, r.w / 2.0)),
    );
    if !o.counter.is_empty() {
        panels.push((l.counter, l.counter.h / 2.0));
    }
    if l.dock.w > 0.0 {
        panels.push((l.dock, 10.0 * o.scale));
    }
    if let Some((r, _)) = &l.menu {
        panels.push((*r, 8.0 * o.scale));
    }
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
        let shapes: Vec<_> = panels
            .iter()
            .map(|(r, radius)| factory.CreateRoundedRectangleGeometry(&rounded(*r, *radius))?.cast())
            .collect::<Result<_>>()?;

        let everything = Rect { x: 0.0, y: 0.0, w: l.titlebar.w, h: 1e6 };
        push_layer(ctx, everything, None, o.opacity);
        for (((r, radius), image), shape) in panels.iter().zip(&blurred).zip(shapes) {
            push_layer(ctx, *r, Some(shape), 1.0);
            let at = Vector2 { x: r.x, y: r.y };
            ctx.DrawImage(image, Some(&at), None, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_COMPOSITE_MODE_SOURCE_OVER);
            ctx.FillRectangle(&rectf(*r), p.with(&SURFACE));
            ctx.PopLayer();
            if *radius > 0.0 {
                let line = o.scale.round().max(1.0);
                let half = line / 2.0;
                let inner = Rect { x: r.x + half, y: r.y + half, w: r.w - line, h: r.h - line };
                ctx.DrawRoundedRectangle(&rounded(inner, radius - half), p.with(&BORDER), line, None);
            }
        }
        let title = p.title();
        for (c, r) in &l.items {
            p.control(*c, *r);
        }
        for r in &l.separators {
            ctx.FillRectangle(&rectf(*r), p.with(&BORDER));
        }
        if !o.counter.is_empty() {
            p.text(&o.counter, l.counter, &SECONDARY);
        }
        if let Some((_, rows)) = &l.menu {
            for (i, (r, (label, _))) in rows.iter().zip(ZOOM_LEVELS).enumerate() {
                let hot = o.hover == Some(Hit::MenuItem(i));
                if hot {
                    ctx.FillRoundedRectangle(&rounded(*r, 6.0 * o.scale), p.with(&HOVER));
                }
                p.text(label, *r, if hot || o.level == Some(i) { &ACTIVE } else { &SECONDARY });
            }
        }
        ctx.PopLayer();
        title
    }
}
