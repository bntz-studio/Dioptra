//! Dibuja el lienzo con Direct2D. Trabaja en píxeles reales.

use std::sync::Arc;

use windows::Win32::Foundation::{D2DERR_RECREATE_TARGET, HMODULE, HWND, RECT};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
use windows::core::{Interface, Result};
use windows_numerics::Matrix3x2;

use crate::app::Canvas;
use crate::color::{self, Screen};
use crate::decode::Picture;
use crate::focus_point::FocusPoint;
use crate::overlay::{self, Fonts, Overlay, SECONDARY, Uploaded};
use crate::text;
use crate::view::View;

const fn gray(v: u8) -> D2D1_COLOR_F {
    let c = v as f32 / 255.0;
    D2D1_COLOR_F { r: c, g: c, b: c, a: 1.0 }
}
/// Foto a tamaño completo: más de 32 MB.
const LARGE: usize = 32 << 20;
const BACKGROUND: D2D1_COLOR_F = D2D1_COLOR_F { b: 0x16 as f32 / 255.0, g: 0x13 as f32 / 255.0, ..gray(0x12) };
/// A partir de este zoom no se suavizan los píxeles.
const PIXELATED: f32 = 4.0;

/// Lo que se marca sobre la foto.
#[derive(Clone, Copy, Default, PartialEq)]
pub struct Marks {
    pub clipping: bool,
    pub focus: bool,
}

pub struct Renderer {
    hwnd: HWND,
    dxgi: IDXGIDevice3,
    gpu: ID3D11DeviceContext,
    d2d: ID2D1Device,
    context: ID2D1DeviceContext,
    swap: IDXGISwapChain1,
    size: (u32, u32),
    /// Foto ya copiada a la gráfica. Solo se guarda la visible.
    photo: Option<(Arc<Picture>, ID2D1Bitmap1)>,
    /// Marcas activadas y su dibujo para esa foto.
    marks: (Marks, Vec<ID2D1Image>),
    thumbs: Uploaded,
    /// Colores de la pantalla en la que está la ventana.
    screen: Screen,
    /// Fuentes para una resolución concreta. Se crean al primer uso.
    fonts: Option<(u32, Fonts)>,
}

fn create_device(kind: D3D_DRIVER_TYPE) -> Result<ID3D11Device> {
        let mut device = None;
        // SAFETY: `device` es una salida válida durante la llamada.
        unsafe {
            D3D11CreateDevice(
                None,
                kind,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                None,
            )
        }
        .map(|()| device.expect("dispositivo creado"))
}

fn device() -> Result<ID3D11Device> {
    create_device(D3D_DRIVER_TYPE_HARDWARE).or_else(|_| create_device(D3D_DRIVER_TYPE_WARP))
}

/// Contexto por software y sin ventana.
#[cfg(test)]
pub fn offscreen() -> Result<ID2D1DeviceContext> {
    // SAFETY: creación de objetos sin punteros externos.
    unsafe {
        let dxgi: IDXGIDevice = create_device(D3D_DRIVER_TYPE_WARP)?.cast()?;
        let d2d: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
        d2d.CreateDevice(&dxgi)?.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)
    }
}

/// Dibuja sobre negro solo las marcas de una foto de `width` columnas. Da el resultado en BGRA.
#[cfg(test)]
pub fn composited(
    pixels: &[[u8; 4]],
    width: usize,
    marks: impl Fn(&ID2D1DeviceContext, &ID2D1Bitmap1) -> Result<Vec<ID2D1Image>>,
) -> Vec<[u8; 4]> {
    let ctx = offscreen().unwrap();
    let size = D2D_SIZE_U { width: width as u32, height: (pixels.len() / width) as u32 };
    let alpha = D2D1_ALPHA_MODE_PREMULTIPLIED;
    // SAFETY: todos los búferes viven durante las llamadas.
    unsafe {
        let from = bitmap_props(D2D1_BITMAP_OPTIONS_NONE, alpha);
        let photo = ctx.CreateBitmap(size, Some(pixels.as_ptr().cast()), size.width * 4, &from).unwrap();
        let target = ctx.CreateBitmap(size, None, 0, &bitmap_props(D2D1_BITMAP_OPTIONS_TARGET, alpha)).unwrap();
        let marks = marks(&ctx, &photo).unwrap();
        ctx.SetTarget(&target);
        ctx.BeginDraw();
        ctx.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }));
        for m in marks {
            ctx.DrawImage(&m, None, None, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_COMPOSITE_MODE_SOURCE_OVER);
        }
        ctx.EndDraw(None, None).unwrap();
        let options = D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW;
        let read = ctx.CreateBitmap(size, None, 0, &bitmap_props(options, alpha)).unwrap();
        read.CopyFromBitmap(None, &target, None).unwrap();
        let map = read.Map(D2D1_MAP_OPTIONS_READ).unwrap();
        let rows = (0..size.height).map(|y| map.bits.add((y * map.pitch) as usize));
        rows.flat_map(|r| std::slice::from_raw_parts(r, width * 4).as_chunks::<4>().0.to_vec()).collect()
    }
}

pub fn bitmap_props(options: D2D1_BITMAP_OPTIONS, alpha: D2D1_ALPHA_MODE) -> D2D1_BITMAP_PROPERTIES1 {
    D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: alpha },
        dpiX: 96.0,
        dpiY: 96.0,
        bitmapOptions: options,
        ..Default::default()
    }
}

/// El dispositivo gráfico se perdió y hay que crear otro `Renderer`.
pub fn is_lost(e: &windows::core::Error) -> bool {
    [D2DERR_RECREATE_TARGET, DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET].contains(&e.code())
}

/// Giro de `turns` cuartos en sentido horario alrededor de `c`.
fn rotation(turns: u8, c: (f32, f32)) -> Matrix3x2 {
    let (cos, sin) = [(1.0, 0.0), (0.0, 1.0), (-1.0, 0.0), (0.0, -1.0)][turns as usize % 4];
    Matrix3x2 {
        m11: cos,
        m12: sin,
        m21: -sin,
        m22: cos,
        m31: c.0 - c.0 * cos + c.1 * sin,
        m32: c.1 - c.0 * sin - c.1 * cos,
    }
}

impl Renderer {
    pub fn new(hwnd: HWND) -> Result<Renderer> {
        // SAFETY: `hwnd` pertenece a este hilo y vive más que el `Renderer`.
        unsafe {
            let device = device()?;
            let gpu = device.GetImmediateContext()?;
            let dxgi: IDXGIDevice3 = device.cast()?;
            dxgi.SetMaximumFrameLatency(1)?;
            let factory: IDXGIFactory2 = dxgi.GetAdapter()?.GetParent()?;
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_NONE,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                AlphaMode: DXGI_ALPHA_MODE_IGNORE,
                ..Default::default()
            };
            let swap = factory.CreateSwapChainForHwnd(&dxgi, hwnd, &desc, None, None)?;
            factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER)?;
            let d2d: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let d2d = d2d.CreateDevice(&dxgi)?;
            let context = d2d.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            context.SetUnitMode(D2D1_UNIT_MODE_PIXELS);
            Ok(Renderer { hwnd, dxgi, gpu, d2d, context, swap, size: (0, 0), photo: None, marks: Default::default(), thumbs: Vec::new(), screen: None, fonts: None })
        }
    }

    /// Ajusta el lienzo a la ventana. Devuelve `false` si no hay nada visible.
    fn prepare(&mut self) -> Result<bool> {
        // SAFETY: se suelta la referencia al búfer antes de cambiar su tamaño.
        unsafe {
            let mut r = RECT::default();
            GetClientRect(self.hwnd, &mut r)?;
            let size = (r.right as u32, r.bottom as u32);
            if size.0 == 0 || size.1 == 0 {
                return Ok(false);
            }
            if size != self.size {
                self.context.SetTarget(None);
                self.swap.ResizeBuffers(0, size.0, size.1, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))?;
                let surface: IDXGISurface = self.swap.GetBuffer(0)?;
                let props =
                    bitmap_props(D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_ALPHA_MODE_IGNORE);
                let target = self.context.CreateBitmapFromDxgiSurface(&surface, Some(&props))?;
                self.context.SetTarget(&target);
                self.size = size;
            }
            Ok(true)
        }
    }

    pub fn set_screen(&mut self, screen: &Screen) {
        if self.screen != *screen {
            self.screen = screen.clone();
            self.photo = None;
        }
    }

    /// Pide al controlador que devuelva la memoria de una foto grande ya soltada.
    fn trim(&self) {
        // SAFETY: objetos propios, fuera de BeginDraw/EndDraw.
        unsafe {
            self.d2d.ClearResources(0);
            self.gpu.Flush();
            self.dxgi.Trim();
        }
    }

    pub fn draw(
        &mut self,
        canvas: &Canvas,
        view: &View,
        turns: u8,
        marks: Marks,
        focus: Option<&FocusPoint>,
        overlay: Option<&Overlay>,
    ) -> Result<()> {
        if !self.prepare()? {
            return Ok(());
        }
        let mut spare = false;
        if marks != self.marks.0 {
            if marks == Marks::default() {
                spare = self.photo.as_ref().is_some_and(|(p, _)| p.bgra.len() > LARGE);
            } else {
                // Hacen falta los píxeles sin convertir, que no se guardan.
                self.photo = None;
            }
            self.marks = (marks, Vec::new());
        }
        let before = self.photo.as_ref().map_or(0, |(p, _)| p.bgra.len());
        match canvas {
            Canvas::Photo(p) if self.photo.as_ref().is_none_or(|(old, _)| !Arc::ptr_eq(old, p)) => {
                let props = bitmap_props(D2D1_BITMAP_OPTIONS_NONE, D2D1_ALPHA_MODE_PREMULTIPLIED);
                let size = D2D_SIZE_U { width: p.w, height: p.h };
                self.photo = None;
                self.marks.1.clear();
                // SAFETY: `bgra` contiene `h` filas de `w * 4` bytes.
                let b = unsafe { self.context.CreateBitmap(size, Some(p.bgra.as_ptr().cast()), p.w * 4, &props)? };
                let converted = color::convert(&self.context, &b, size, &p.color, &self.screen)?;
                // La copia sin convertir sobra.
                spare = converted.is_some() && p.bgra.len() > LARGE && !marks.clipping;
                if marks.clipping {
                    self.marks.1.extend(crate::clipping::marks(&self.context, &b)?);
                }
                if marks.focus {
                    self.marks.1.extend(crate::focus::marks(&self.context, &b)?);
                }
                self.photo = Some((p.clone(), converted.unwrap_or(b)));
            }
            Canvas::Photo(_) => {}
            _ => {
                self.photo = None;
                self.marks.1.clear();
            }
        }
        // SAFETY: llamadas de dibujo entre BeginDraw y EndDraw en el hilo de la ventana.
        unsafe {
            self.context.BeginDraw();
            self.context.Clear(Some(&BACKGROUND));
            let drawn = match canvas {
                Canvas::Photo(_) => self.draw_photo(view, turns, focus),
                Canvas::Message(m) => self.draw_text(m),
                Canvas::Empty => self.draw_text(text::EMPTY),
                Canvas::Loading => Ok(()),
            };
            let drawn = drawn.and_then(|()| match overlay {
                Some(o) => {
                    self.load_fonts()?;
                    let Some((_, fonts)) = &self.fonts else { return Ok(()) };
                    overlay::draw(&self.context, o, fonts, &mut self.thumbs)
                }
                None => {
                    self.thumbs.clear();
                    Ok(())
                }
            });
            self.context.EndDraw(None, None)?;
            drawn?;
            self.swap.Present(1, DXGI_PRESENT(0)).ok()?;
        }
        if spare || before > LARGE && self.photo.as_ref().is_none_or(|(p, _)| p.bgra.len() < before) {
            self.trim();
        }
        Ok(())
    }

    unsafe fn draw_photo(&self, view: &View, turns: u8, focus: Option<&FocusPoint>) -> Result<()> {
        let Some((p, bitmap)) = &self.photo else { return Ok(()) };
        let turned = turns % 2 == 1;
        let full = if turned { (p.full_h, p.full_w) } else { (p.full_w, p.full_h) };
        let (x, y, w, h) = view.rect(full, (self.size.0 as f32, self.size.1 as f32));
        let center = (x + w / 2.0, y + h / 2.0);
        // Se dibuja sin girar alrededor del mismo centro y se gira el conjunto.
        let (w, h) = if turned { (h, w) } else { (w, h) };
        let (x, y) = (center.0 - w / 2.0, center.1 - h / 2.0);
        let to = D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h };
        // Al reducir se promedian píxeles; muy ampliada se ven los píxeles reales.
        let scale = w / p.w as f32;
        let mode = if scale < 1.0 {
            D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC
        } else if view.zoom >= PIXELATED {
            D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR
        } else {
            D2D1_INTERPOLATION_MODE_LINEAR
        };
        unsafe {
            self.context.SetTransform(&rotation(turns, center));
            self.context.DrawBitmap(bitmap, Some(&to), 1.0, mode, None, None);
            if !self.marks.1.is_empty() {
                let place = Matrix3x2 { m11: scale, m12: 0.0, m21: 0.0, m22: h / p.h as f32, m31: x, m32: y };
                self.context.SetTransform(&(place * rotation(turns, center)));
                for m in &self.marks.1 {
                    self.context.DrawImage(m, None, None, mode, D2D1_COMPOSITE_MODE_SOURCE_OVER);
                }
            }
            let mut drawn = Ok(());
            if let Some(f) = focus {
                self.context.SetTransform(&rotation(turns, center));
                drawn = f.draw(&self.context, &to, GetDpiForWindow(self.hwnd) as f32 / 96.0);
            }
            self.context.SetTransform(&Matrix3x2::identity());
            drawn
        }
    }

    fn load_fonts(&mut self) -> Result<()> {
        // SAFETY: consulta de una ventana propia.
        let dpi = unsafe { GetDpiForWindow(self.hwnd) };
        if self.fonts.as_ref().is_none_or(|(d, _)| *d != dpi) {
            self.fonts = Some((dpi, Fonts::new(dpi as f32 / 96.0)?));
        }
        Ok(())
    }

    unsafe fn draw_text(&mut self, message: &str) -> Result<()> {
        self.load_fonts()?;
        let Some((_, fonts)) = &self.fonts else { return Ok(()) };
        let area = D2D_RECT_F { left: 0.0, top: 0.0, right: self.size.0 as f32, bottom: self.size.1 as f32 };
        let text: Vec<u16> = text::tr(message).encode_utf16().collect();
        unsafe {
            let brush = self.context.CreateSolidColorBrush(&SECONDARY, None)?;
            self.context.DrawText(
                &text,
                &fonts.message,
                &area,
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quarter_turns_are_clockwise() {
        let c = (10.0, 20.0);
        // Un punto a la derecha del centro baja, pasa a la izquierda y sube.
        for (turns, expected) in [(0, (13.0, 21.0)), (1, (9.0, 23.0)), (2, (7.0, 19.0)), (3, (11.0, 17.0))] {
            let m = rotation(turns, c);
            let (x, y) = (13.0, 21.0);
            assert_eq!((x * m.m11 + y * m.m21 + m.m31, x * m.m12 + y * m.m22 + m.m32), expected, "{turns}");
        }
    }
}
