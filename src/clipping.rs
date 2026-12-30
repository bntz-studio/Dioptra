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
    use crate::render::composited;

    #[test]
    fn marks_only_pixels_without_detail() {
        let photo = [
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
        ];
        let got = composited(&photo, photo.len(), marks);
        let red = |p: &[u8; 4]| p[2] > 200 && p[1] < 100;
        let blue = |p: &[u8; 4]| p[0] > 200 && p[2] < 100;
        assert!(got[..2].iter().all(red), "luces: {got:?}");
        assert!(got[2..4].iter().all(blue), "sombras: {got:?}");
        assert!(got[4..].iter().all(|p| *p == [0, 0, 0, 255]), "sin marcar: {got:?}");
    }
}
