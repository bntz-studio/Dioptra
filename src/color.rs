//! Convierte los colores de una foto a los de la pantalla.

use std::sync::Arc;

use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::ColorSystem::GetICMProfileW;
use windows::core::{HSTRING, Interface, PCWSTR, PWSTR, Result};

use crate::decode::{ColorSource, with_factory};
use crate::metadata::{is_rgb, profile_name};

/// Perfil ICC de la pantalla. `None` equivale a sRGB.
pub type Screen = Option<Arc<[u8]>>;

fn is_srgb(icc: &[u8]) -> bool {
    profile_name(icc).is_some_and(|n| matches!(n.as_str(), "sRGB" | "sRGB IEC61966-2.1" | "sRGB built-in"))
}

unsafe fn icc_context(ctx: &ID2D1DeviceContext, icc: &[u8]) -> Result<ID2D1ColorContext> {
    unsafe { ctx.CreateColorContext(D2D1_COLOR_SPACE_CUSTOM, Some(icc)) }
}

/// Como `convert_to`, pero con un perfil de pantalla dañado la trata como sRGB en vez de no dibujar.
pub fn convert(
    ctx: &ID2D1DeviceContext,
    photo: &ID2D1Bitmap1,
    size: D2D_SIZE_U,
    source: &ColorSource,
    screen: &Screen,
) -> Result<Option<ID2D1Bitmap1>> {
    match convert_to(ctx, photo, size, source, screen) {
        Err(e) if screen.is_some() && !crate::render::is_lost(&e) => convert_to(ctx, photo, size, source, &None),
        r => r,
    }
}

/// Devuelve la foto con los colores de la pantalla, o `None` si no hay nada que convertir.
/// Se hace una vez por foto, fuera de `BeginDraw`/`EndDraw`.
fn convert_to(
    ctx: &ID2D1DeviceContext,
    photo: &ID2D1Bitmap1,
    size: D2D_SIZE_U,
    source: &ColorSource,
    screen: &Screen,
) -> Result<Option<ID2D1Bitmap1>> {
    let plain = match source {
        ColorSource::Srgb => true,
        ColorSource::AdobeRgb => false,
        ColorSource::Icc(p) => is_srgb(p),
    };
    if plain && screen.is_none() {
        return Ok(None);
    }
    // SAFETY: los objetos pertenecen a este contexto y viven durante la llamada.
    unsafe {
        let srgb = || ctx.CreateColorContext(D2D1_COLOR_SPACE_SRGB, None);
        let from = match source {
            ColorSource::AdobeRgb => with_factory(|f| {
                let c = f.CreateColorContext()?;
                c.InitializeFromExifColorSpace(2)?;
                ctx.CreateColorContextFromWicColorContext(&c)
            }),
            ColorSource::Icc(p) if !plain => icc_context(ctx, p),
            _ => srgb(),
        };
        // Con un perfil dañado se asume sRGB.
        let from = match from {
            Ok(c) => c,
            Err(_) if screen.is_none() => return Ok(None),
            Err(_) => srgb()?,
        };
        let to = match screen {
            Some(p) => icc_context(ctx, p)?,
            None => srgb()?,
        };
        let effect = ctx.CreateEffect(&CLSID_D2D1ColorManagement)?;
        effect.SetInput(0, photo, true);
        for (index, context) in [
            (D2D1_COLORMANAGEMENT_PROP_SOURCE_COLOR_CONTEXT, &from),
            (D2D1_COLORMANAGEMENT_PROP_DESTINATION_COLOR_CONTEXT, &to),
        ] {
            let pointer = (context.as_raw() as usize).to_ne_bytes();
            effect.SetValue(index.0 as u32, D2D1_PROPERTY_TYPE_COLOR_CONTEXT, &pointer)?;
        }
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET,
            ..Default::default()
        };
        let result = ctx.CreateBitmap(size, None, 0, &props)?;
        let before = ctx.GetTarget().ok();
        ctx.SetTarget(&result);
        ctx.BeginDraw();
        ctx.Clear(None);
        ctx.DrawImage(
            &effect.GetOutput()?,
            None,
            None,
            D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
            D2D1_COMPOSITE_MODE_SOURCE_COPY,
        );
        let drawn = ctx.EndDraw(None, None);
        ctx.SetTarget(before.as_ref());
        match drawn {
            Ok(()) => Ok(Some(result)),
            Err(e) if crate::render::is_lost(&e) => Err(e),
            Err(_) => Ok(None),
        }
    }
}

/// En HDR Windows convierte el color de la pantalla por su cuenta.
fn is_hdr(device: &[u16]) -> Result<bool> {
    // SAFETY: consulta de las pantallas conectadas.
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
        for a in 0.. {
            let Ok(adapter) = factory.EnumAdapters1(a) else { break };
            for o in 0.. {
                let Ok(output) = adapter.EnumOutputs(o) else { break };
                let desc = output.cast::<IDXGIOutput6>()?.GetDesc1()?;
                if desc.DeviceName.starts_with(device) {
                    return Ok(desc.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020);
                }
            }
        }
    }
    Ok(false)
}

/// Lee el perfil de una pantalla (`\\.\DISPLAY1`). Lee el disco: no llamar desde la ventana.
pub fn monitor_profile(device: &str) -> Screen {
    let name = HSTRING::from(device);
    let mut path = [0u16; 1024];
    // SAFETY: `path` y `len` son locales y el contexto se libera siempre.
    let found = unsafe {
        let dc = CreateDCW(PCWSTR::null(), &name, None, None);
        if dc.is_invalid() {
            return None;
        }
        let mut len = path.len() as u32;
        let ok = GetICMProfileW(dc, &mut len, Some(PWSTR(path.as_mut_ptr()))).as_bool();
        let _ = DeleteDC(dc);
        ok
    };
    if !found || is_hdr(&name).unwrap_or(false) {
        return None;
    }
    let end = path.iter().position(|c| *c == 0)?;
    let icc = std::fs::read(HSTRING::from_wide(&path[..end]).to_os_string()).ok()?;
    (is_rgb(&icc) && !is_srgb(&icc)).then(|| icc.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::offscreen;

    /// Convierte un color BGR y devuelve el resultado.
    fn shown(bgr: [u8; 3], source: &ColorSource) -> [u8; 3] {
        shown_on(bgr, source, &None)
    }
    fn shown_on(bgr: [u8; 3], source: &ColorSource, screen: &Screen) -> [u8; 3] {
        let ctx = offscreen().unwrap();
        let size = D2D_SIZE_U { width: 4, height: 4 };
        let data = [bgr[0], bgr[1], bgr[2], 255].repeat(16);
        let props = |options| D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            bitmapOptions: options,
            ..Default::default()
        };
        // SAFETY: todos los búferes viven durante las llamadas.
        unsafe {
            let photo =
                ctx.CreateBitmap(size, Some(data.as_ptr().cast()), 16, &props(D2D1_BITMAP_OPTIONS_NONE)).unwrap();
            let result = convert(&ctx, &photo, size, source, screen).unwrap().unwrap_or(photo);
            let read = ctx
                .CreateBitmap(size, None, 0, &props(D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW))
                .unwrap();
            read.CopyFromBitmap(None, &result, None).unwrap();
            let map = read.Map(D2D1_MAP_OPTIONS_READ).unwrap();
            let px = std::slice::from_raw_parts(map.bits, 3);
            [px[0], px[1], px[2]]
        }
    }

    #[test]
    fn adobe_red_differs_from_srgb() {
        let red = [50, 100, 200];
        assert_eq!(shown(red, &ColorSource::Srgb), red, "sRGB en una pantalla sRGB no cambia");
        // Calculado con las matrices publicadas de Adobe RGB y sRGB.
        let got = shown(red, &ColorSource::AdobeRgb);
        assert!(got.iter().zip([42u8, 100, 226]).all(|(a, b)| a.abs_diff(b) <= 5), "{got:?}");
    }

    #[test]
    fn broken_profile_is_srgb() {
        let mut fake = vec![7u8; 400];
        fake[16..20].copy_from_slice(b"RGB ");
        assert_eq!(shown([50, 100, 200], &ColorSource::Icc(fake.into())), [50, 100, 200]);
    }

    #[test]
    fn broken_monitor_profile_is_srgb() {
        let mut fake = vec![7u8; 400];
        fake[16..20].copy_from_slice(b"RGB ");
        let screen: Screen = Some(fake.into());
        assert_eq!(shown_on([50, 100, 200], &ColorSource::Srgb, &screen), [50, 100, 200]);
        let adobe = shown([50, 100, 200], &ColorSource::AdobeRgb);
        assert_eq!(shown_on([50, 100, 200], &ColorSource::AdobeRgb, &screen), adobe);
    }

    #[test]
    fn unknown_monitor_is_srgb() {
        assert_eq!(monitor_profile("NOEXISTE"), None);
    }
}
