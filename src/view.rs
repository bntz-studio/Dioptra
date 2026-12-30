//! Zoom y posición de la foto. Medidas en píxeles reales de la pantalla y de la foto.

type Point = (f32, f32);
type Size = (u32, u32);

pub const MAX_ZOOM: f32 = 16.0;

#[derive(Clone, Debug, PartialEq)]
pub struct View {
    /// 1.0 = un píxel de la foto por píxel de pantalla.
    pub zoom: f32,
    /// Punto de la foto en el centro de la ventana.
    pub center: Point,
    /// Ajustada a la ventana: sigue sus cambios de tamaño.
    pub fit: bool,
}

impl View {
    pub fn fitted(img: Size, win: Point) -> View {
        View { zoom: View::fit_zoom(img, win), center: (img.0 as f32 / 2.0, img.1 as f32 / 2.0), fit: true }
    }

    /// Cabe entera y nunca se amplía por encima de su tamaño real.
    pub fn fit_zoom(img: Size, win: Point) -> f32 {
        (win.0 / img.0 as f32).min(win.1 / img.1 as f32).clamp(f32::MIN_POSITIVE, 1.0)
    }

    pub fn clamp_zoom(zoom: f32, img: Size, win: Point) -> f32 {
        zoom.clamp(View::fit_zoom(img, win), MAX_ZOOM)
    }

    /// Izquierda, arriba, ancho y alto de la foto en la ventana, alineados a píxeles.
    pub fn rect(&self, img: Size, win: Point) -> (f32, f32, f32, f32) {
        let x = (win.0 / 2.0 - self.center.0 * self.zoom).round();
        let y = (win.1 / 2.0 - self.center.1 * self.zoom).round();
        (x, y, (img.0 as f32 * self.zoom).round(), (img.1 as f32 * self.zoom).round())
    }

    /// Fija el zoom sin mover el punto de la foto que está bajo el cursor.
    pub fn set_zoom(&mut self, zoom: f32, cursor: Point, img: Size, win: Point) {
        let zoom = View::clamp_zoom(zoom, img, win);
        if zoom <= View::fit_zoom(img, win) {
            *self = View::fitted(img, win);
            return;
        }
        let d = (cursor.0 - win.0 / 2.0, cursor.1 - win.1 / 2.0);
        self.center.0 += d.0 / self.zoom - d.0 / zoom;
        self.center.1 += d.1 / self.zoom - d.1 / zoom;
        self.zoom = zoom;
        self.fit = false;
        self.keep_inside(img, win);
    }

    /// Zoom y parte de la foto (de 0 a 1) traídos de otra.
    pub fn carried(zoom: f32, part: Point, img: Size, win: Point) -> View {
        let mut v = View::fitted(img, win);
        if zoom > v.zoom {
            v = View { zoom, center: (part.0 * img.0 as f32, part.1 * img.1 as f32), fit: false };
            v.keep_inside(img, win);
        }
        v
    }

    pub fn zoom_at(&mut self, factor: f32, cursor: Point, img: Size, win: Point) {
        self.set_zoom(self.zoom * factor, cursor, img, win);
    }

    pub fn toggle_target(&self) -> Option<f32> {
        self.fit.then_some(1.0)
    }

    /// Alterna entre ajustada y tamaño real.
    pub fn toggle(&mut self, cursor: Point, img: Size, win: Point) {
        match self.toggle_target() {
            Some(z) => self.set_zoom(z, cursor, img, win),
            None => *self = View::fitted(img, win),
        }
    }

    pub fn pan(&mut self, delta: Point, img: Size, win: Point) {
        self.center.0 -= delta.0 / self.zoom;
        self.center.1 -= delta.1 / self.zoom;
        self.keep_inside(img, win);
    }

    pub fn resize(&mut self, img: Size, win: Point) {
        if self.fit || self.zoom <= View::fit_zoom(img, win) {
            *self = View::fitted(img, win);
        } else {
            self.keep_inside(img, win);
        }
    }

    fn keep_inside(&mut self, img: Size, win: Point) {
        let axis = |center: f32, img: f32, win: f32| {
            let half = win / 2.0 / self.zoom;
            if img <= half * 2.0 { img / 2.0 } else { center.clamp(half, img - half) }
        };
        self.center = (axis(self.center.0, img.0 as f32, win.0), axis(self.center.1, img.1 as f32, win.1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const IMG: (u32, u32) = (6000, 4000);
    const WIN: (f32, f32) = (1500.0, 1000.0);

    fn fitted() -> View {
        View::fitted(IMG, WIN)
    }
    /// Punto de la foto bajo un punto de la ventana.
    fn under(v: &View, p: (f32, f32)) -> (f32, f32) {
        let r = v.rect(IMG, WIN);
        ((p.0 - r.0) / v.zoom, (p.1 - r.1) / v.zoom)
    }

    #[test]
    fn fit_never_enlarges() {
        assert_eq!(View::fit_zoom(IMG, WIN), 0.25);
        assert_eq!(View::fit_zoom((100, 50), WIN), 1.0);
    }

    #[test]
    fn cursor_point_stays_fixed() {
        let mut v = fitted();
        for (factor, c) in [(1.2, (400.0, 700.0)), (3.0, (400.0, 700.0)), (0.7, (900.0, 300.0)), (5.0, (750.0, 500.0))] {
            let before = under(&v, c);
            v.zoom_at(factor, c, IMG, WIN);
            let after = under(&v, c);
            let error = ((before.0 - after.0) * v.zoom).abs().max(((before.1 - after.1) * v.zoom).abs());
            assert!(error < 0.5, "{error}");
        }
    }

    #[test]
    fn zoom_limits() {
        let mut v = fitted();
        v.zoom_at(1000.0, (0.0, 0.0), IMG, WIN);
        assert_eq!(v.zoom, 16.0);
        v.zoom_at(0.0001, (0.0, 0.0), IMG, WIN);
        assert_eq!((v.zoom, v.fit), (0.25, true));
    }

    #[test]
    fn pan_never_leaves_photo() {
        let mut v = fitted();
        v.zoom_at(4.0, (750.0, 500.0), IMG, WIN);
        v.pan((1e6, 1e6), IMG, WIN);
        let r = v.rect(IMG, WIN);
        assert_eq!((r.0, r.1), (0.0, 0.0));
        v.pan((-1e6, -1e6), IMG, WIN);
        let r = v.rect(IMG, WIN);
        assert_eq!((r.0 + r.2, r.1 + r.3), WIN);
    }

    #[test]
    fn pan_follows_the_mouse() {
        let mut v = fitted();
        v.zoom_at(4.0, (750.0, 500.0), IMG, WIN);
        let before = v.rect(IMG, WIN);
        v.pan((30.0, -20.0), IMG, WIN);
        let after = v.rect(IMG, WIN);
        assert_eq!((after.0 - before.0, after.1 - before.1), (30.0, -20.0));
    }

    #[test]
    fn small_photo_is_centered() {
        let v = View::fitted((100, 50), WIN);
        assert_eq!(v.rect((100, 50), WIN), (700.0, 475.0, 100.0, 50.0));
    }

    #[test]
    fn narrow_side_stays_centered_when_zoomed() {
        let tall = (1000, 8000);
        let mut v = View::fitted(tall, WIN);
        v.zoom_at(4.0, (10.0, 10.0), tall, WIN);
        let r = v.rect(tall, WIN);
        assert!((r.0 - (WIN.0 - r.2) / 2.0).abs() <= 1.0);
    }

    #[test]
    fn toggle_returns_to_fit() {
        let mut v = fitted();
        v.toggle((750.0, 500.0), IMG, WIN);
        assert_eq!((v.zoom, v.fit), (1.0, false));
        v.toggle((750.0, 500.0), IMG, WIN);
        assert_eq!((v.zoom, v.fit), (0.25, true));
    }

    #[test]
    fn resize_keeps_fit_and_keeps_zoom() {
        let mut v = fitted();
        v.resize(IMG, (3000.0, 2000.0));
        assert_eq!((v.zoom, v.fit), (0.5, true));
        v.toggle((0.0, 0.0), IMG, (3000.0, 2000.0));
        v.resize(IMG, WIN);
        assert_eq!((v.zoom, v.fit), (1.0, false));
    }
}
