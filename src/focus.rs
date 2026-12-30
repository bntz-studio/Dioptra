//! Resalta en la foto las zonas enfocadas: los bordes muy definidos. Lo calcula la gráfica al dibujar.

use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::core::Result;

use crate::render::bitmap_props;

/// Diferencia con los píxeles vecinos (suma de los 8, de 0 a 255) desde la que un borde cuenta como enfocado.
/// Por debajo quedan el ruido y los bordes suaves.
const SHARP: f32 = 90.0;
/// Cuánto debe pasarse de ese valor para que la marca sea opaca.
const SOLID: f32 = 40.0;
/// Tamaño al que se analiza. A tamaño completo, el grano parecería enfocado.
const BOX: (f32, f32) = (1920.0, 1200.0);
const COLOR: [f32; 3] = [0.1, 1.0, 0.25];

/// Efecto que aplica una matriz de color.
unsafe fn recolor(ctx: &ID2D1DeviceContext, matrix: &[f32; 20]) -> Result<ID2D1Effect> {
    let matrix: Vec<u8> = matrix.iter().flat_map(|v| v.to_ne_bytes()).collect();
    unsafe {
        let e = ctx.CreateEffect(&CLSID_D2D1ColorMatrix)?;
        e.SetValue(D2D1_COLORMATRIX_PROP_COLOR_MATRIX.0 as u32, D2D1_PROPERTY_TYPE_MATRIX_5X4, &matrix)?;
        e.SetValue(D2D1_COLORMATRIX_PROP_CLAMP_OUTPUT.0 as u32, D2D1_PROPERTY_TYPE_BOOL, &1u32.to_ne_bytes())?;
        Ok(e)
    }
}

/// Dibuja en una imagen nueva. Se usa fuera de `BeginDraw`/`EndDraw`.
unsafe fn drawn(ctx: &ID2D1DeviceContext, size: D2D_SIZE_U, draw: impl FnOnce()) -> Result<ID2D1Bitmap1> {
    unsafe {
        let props = bitmap_props(D2D1_BITMAP_OPTIONS_TARGET, D2D1_ALPHA_MODE_PREMULTIPLIED);
        let result = ctx.CreateBitmap(size, None, 0, &props)?;
        let before = ctx.GetTarget().ok();
        ctx.SetTarget(&result);
        ctx.BeginDraw();
        ctx.Clear(None);
        draw();
        let ended = ctx.EndDraw(None, None);
        ctx.SetTarget(before.as_ref());
        ended.map(|()| result)
    }
}

/// Marcas de `photo`, en su tamaño. No la retiene.
pub fn marks(ctx: &ID2D1DeviceContext, photo: &ID2D1Bitmap1) -> Result<Vec<ID2D1Image>> {
    // SAFETY: los objetos pertenecen a este contexto y viven durante las llamadas.
    unsafe {
        let full = photo.GetPixelSize();
        let fit = (BOX.0 / full.width as f32).min(BOX.1 / full.height as f32).min(1.0);
        let small = |v: u32| ((v as f32 * fit).round() as u32).max(1);
        let size = D2D_SIZE_U { width: small(full.width), height: small(full.height) };
        let area = D2D_RECT_F { left: 0.0, top: 0.0, right: size.width as f32, bottom: size.height as f32 };
        let mode = D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC;
        let reduced = drawn(ctx, size, || ctx.DrawBitmap(photo, Some(&area), 1.0, mode, None, None))?;
        let edges = edges(ctx, &reduced)?;
        let copy = D2D1_COMPOSITE_MODE_SOURCE_COPY;
        let found = drawn(ctx, size, || ctx.DrawImage(&edges, None, None, D2D1_INTERPOLATION_MODE_LINEAR, copy))?;
        let grow = ctx.CreateEffect(&CLSID_D2D1Scale)?;
        grow.SetInput(0, &found, true);
        let by = [full.width as f32 / area.right, full.height as f32 / area.bottom].map(f32::to_ne_bytes).concat();
        grow.SetValue(D2D1_SCALE_PROP_SCALE.0 as u32, D2D1_PROPERTY_TYPE_VECTOR2, &by)?;
        Ok(vec![grow.GetOutput()?])
    }
}

/// Bordes muy definidos de `photo`, ya con su color.
fn edges(ctx: &ID2D1DeviceContext, photo: &ID2D1Bitmap1) -> Result<ID2D1Image> {
    // SAFETY: los objetos pertenecen a este contexto y los datos viven durante las llamadas.
    unsafe {
        #[rustfmt::skip]
        let gray = recolor(ctx, &[
            0.21, 0.21, 0.21, 0.0,
            0.72, 0.72, 0.72, 0.0,
            0.07, 0.07, 0.07, 0.0,
            0.0,  0.0,  0.0,  1.0,
            0.0,  0.0,  0.0,  0.0,
        ])?;
        gray.SetInput(0, photo, true);
        // Resta a cada píxel sus vecinos: solo queda lo que cambia de golpe.
        let edges = ctx.CreateEffect(&CLSID_D2D1ConvolveMatrix)?;
        edges.SetInput(0, &gray.GetOutput()?, true);
        let kernel = [-1.0f32, -1.0, -1.0, -1.0, 8.0, -1.0, -1.0, -1.0, -1.0].map(f32::to_ne_bytes).concat();
        edges.SetValue(D2D1_CONVOLVEMATRIX_PROP_KERNEL_MATRIX.0 as u32, D2D1_PROPERTY_TYPE_BLOB, &kernel)?;
        let on = 1u32.to_ne_bytes();
        edges.SetValue(D2D1_CONVOLVEMATRIX_PROP_PRESERVE_ALPHA.0 as u32, D2D1_PROPERTY_TYPE_BOOL, &on)?;
        edges.SetValue(D2D1_CONVOLVEMATRIX_PROP_CLAMP_OUTPUT.0 as u32, D2D1_PROPERTY_TYPE_BOOL, &on)?;
        // Sin esto, el contorno de la foto contaría como un borde.
        let hard = D2D1_BORDER_MODE_HARD.0.to_ne_bytes();
        edges.SetValue(D2D1_CONVOLVEMATRIX_PROP_BORDER_MODE.0 as u32, D2D1_PROPERTY_TYPE_ENUM, &hard)?;
        let [r, g, b] = COLOR;
        #[rustfmt::skip]
        let mark = recolor(ctx, &[
            0.0, 0.0, 0.0, 255.0 / SOLID,
            0.0, 0.0, 0.0, 0.0,
            0.0, 0.0, 0.0, 0.0,
            0.0, 0.0, 0.0, 0.0,
            r,   g,   b,   -SHARP / SOLID,
        ])?;
        mark.SetInput(0, &edges.GetOutput()?, true);
        mark.GetOutput()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::composited;


    /// Columnas marcadas de una foto gris cuyo brillo depende de la posición.
    fn marked(gray: impl Fn(usize, usize) -> u8) -> Vec<usize> {
        marked_in::<48, 8>(gray)
    }
    fn marked_in<const W: usize, const H: usize>(gray: impl Fn(usize, usize) -> u8) -> Vec<usize> {
        let pixels: Vec<_> = (0..W * H).map(|i| gray(i % W, i / W)).map(|g| [g, g, g, 255]).collect();
        let out = composited(&pixels, W, marks);
        // El fondo es negro: cualquier verde es una marca.
        (0..W).filter(|x| (0..H).any(|y| out[y * W + x][1] > 100)).collect()
    }

    #[test]
    fn sharp_edges_are_marked_where_they_are() {
        let got = marked(|x, _| if x < 24 { 60 } else { 200 });
        assert!(!got.is_empty() && got.iter().all(|x| (22..=25).contains(x)), "{got:?}");
    }

    #[test]
    fn soft_edges_noise_and_borders_are_not_marked() {
        assert!(marked(|x, _| (40 + x * 4) as u8).is_empty(), "borde desenfocado");
        assert!(marked(|x, y| 120 + ((x * 7 + y * 13) % 5) as u8).is_empty(), "ruido");
        assert!(marked(|_, _| 255).is_empty(), "liso: tampoco el contorno de la foto");
    }

    #[test]
    fn grain_of_a_full_size_photo_is_not_marked() {
        let grain = |x: usize, y: usize| ((x * 7 + y * 13) % 5 * 12) as u8;
        assert!(marked_in::<7680, 32>(|x, y| 100 + grain(x, y)).is_empty());
        let got = marked_in::<7680, 32>(|x, y| if x < 3840 { 40 } else { 180 } + grain(x, y));
        assert!(!got.is_empty() && got.iter().all(|x| (3826..3854).contains(x)), "{got:?}");
    }
}
