//! Marca en la foto las luces quemadas y las sombras sin detalle. Lo calcula la gráfica al dibujar.

use windows::Win32::Graphics::Direct2D::*;
use windows::core::Result;

/// Desde aquí un canal cuenta como blanco, y hasta aquí como negro. El margen absorbe el ruido del JPEG.
const WHITE: u8 = 252;
const BLACK: u8 = 3;
const HIGHLIGHT: [f32; 3] = [1.0, 0.15, 0.15];
const SHADOW: [f32; 3] = [0.15, 0.35, 1.0];

/// Marcas de `photo`, en su tamaño: primero las luces y luego las sombras.
/// `photo` debe tener los colores del archivo, sin convertir a los de la pantalla.
pub fn marks(ctx: &ID2D1DeviceContext, photo: &ID2D1Bitmap1) -> Result<Vec<ID2D1Image>> {
    // Cada canal pasa a 0 (negro), 1 (blanco) o 0,5 (con detalle).
    let table: Vec<u8> = (0..=255u8)
        .map(|v| if v >= WHITE { 1.0f32 } else if v <= BLACK { 0.0 } else { 0.5 })
        .flat_map(f32::to_ne_bytes)
        .collect();
    // SAFETY: los objetos pertenecen a este contexto y los datos viven durante las llamadas.
    unsafe {
        let levels = ctx.CreateEffect(&CLSID_D2D1DiscreteTransfer)?;
        levels.SetInput(0, photo, true);
        for channel in [
            D2D1_DISCRETETRANSFER_PROP_RED_TABLE,
            D2D1_DISCRETETRANSFER_PROP_GREEN_TABLE,
            D2D1_DISCRETETRANSFER_PROP_BLUE_TABLE,
        ] {
            levels.SetValue(channel.0 as u32, D2D1_PROPERTY_TYPE_BLOB, &table)?;
        }
        let levels = levels.GetOutput()?;
        // La opacidad solo es 1 si los tres canales suman 3 (luces) o 0 (sombras) y el píxel es opaco.
        [(HIGHLIGHT, 4.0, -12.0), (SHADOW, -4.0, 0.0)]
            .into_iter()
            .map(|([r, g, b], slope, offset): ([f32; 3], f32, f32)| {
                #[rustfmt::skip]
                let matrix = [
                    0.0, 0.0, 0.0, slope,
                    0.0, 0.0, 0.0, slope,
                    0.0, 0.0, 0.0, slope,
                    0.0, 0.0, 0.0, 1.0,
                    r,   g,   b,   offset,
                ];
                let matrix: Vec<u8> = matrix.iter().flat_map(|v: &f32| v.to_ne_bytes()).collect();
                let mark = ctx.CreateEffect(&CLSID_D2D1ColorMatrix)?;
                mark.SetInput(0, &levels, true);
                mark.SetValue(D2D1_COLORMATRIX_PROP_COLOR_MATRIX.0 as u32, D2D1_PROPERTY_TYPE_MATRIX_5X4, &matrix)?;
                mark.SetValue(D2D1_COLORMATRIX_PROP_CLAMP_OUTPUT.0 as u32, D2D1_PROPERTY_TYPE_BOOL, &1u32.to_ne_bytes())?;
                mark.GetOutput()
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Direct2D::Common::*;
    use crate::render::{bitmap_props, offscreen};

    /// Color BGR con el que se ve cada píxel BGRA con las marcas encima, sobre fondo verde.
    fn marked(pixels: &[[u8; 4]]) -> Vec<[u8; 3]> {
        let ctx = offscreen().unwrap();
        let size = D2D_SIZE_U { width: pixels.len() as u32, height: 1 };
        let alpha = D2D1_ALPHA_MODE_PREMULTIPLIED;
        // SAFETY: todos los búferes viven durante las llamadas.
        unsafe {
            let from = bitmap_props(D2D1_BITMAP_OPTIONS_NONE, alpha);
            let photo = ctx.CreateBitmap(size, Some(pixels.as_ptr().cast()), size.width * 4, &from).unwrap();
            let target = ctx.CreateBitmap(size, None, 0, &bitmap_props(D2D1_BITMAP_OPTIONS_TARGET, alpha)).unwrap();
            ctx.SetTarget(&target);
            ctx.BeginDraw();
            ctx.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 1.0, b: 0.0, a: 1.0 }));
            for m in marks(&ctx, &photo).unwrap() {
                ctx.DrawImage(&m, None, None, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_COMPOSITE_MODE_SOURCE_OVER);
            }
            ctx.EndDraw(None, None).unwrap();
            let options = D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW;
            let read = ctx.CreateBitmap(size, None, 0, &bitmap_props(options, alpha)).unwrap();
            read.CopyFromBitmap(None, &target, None).unwrap();
            let map = read.Map(D2D1_MAP_OPTIONS_READ).unwrap();
            let row = std::slice::from_raw_parts(map.bits, pixels.len() * 4);
            row.as_chunks::<4>().0.iter().map(|p| [p[0], p[1], p[2]]).collect()
        }
    }

    #[test]
    fn marks_only_pixels_without_detail() {
        let got = marked(&[
            [255, 255, 255, 255],
            [252, 253, 252, 255],
            [0, 0, 0, 255],
            [3, 2, 3, 255],
            // Con detalle en algún canal, o transparentes.
            [251, 255, 255, 255],
            [4, 0, 0, 255],
            [0, 0, 255, 255],
            [255, 255, 0, 255],
            [128, 128, 128, 255],
            [0, 0, 0, 0],
        ]);
        let red = |p: &[u8; 3]| p[2] > 200 && p[1] < 100;
        let blue = |p: &[u8; 3]| p[0] > 200 && p[2] < 100;
        assert!(got[..2].iter().all(red), "luces: {got:?}");
        assert!(got[2..4].iter().all(blue), "sombras: {got:?}");
        assert!(got[4..].iter().all(|p| p[1] >= 250 && p[0] <= 5 && p[2] <= 5), "sin marcar: {got:?}");
    }
}
