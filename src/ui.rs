//! Controles flotantes: posición, visibilidad y clics. No dibuja ni llama a Windows.

use std::time::{Duration, Instant};

use crate::app::{Command, Point};
use crate::metadata::Info;
use crate::text;

const IDLE: Duration = Duration::from_secs(3);
const FADE: Duration = Duration::from_millis(300);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn contains(&self, p: Point) -> bool {
        p.0 >= self.x && p.0 < self.x + self.w && p.1 >= self.y && p.1 < self.y + self.h
    }
    pub fn overlaps(&self, o: &Rect) -> bool {
        self.x < o.x + o.w && o.x < self.x + self.w && self.y < o.y + o.h && o.y < self.y + self.h
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Control {
    Minimize,
    Maximize,
    CloseWindow,
    Prev,
    Next,
    ZoomOut,
    ZoomMenu,
    ZoomIn,
    Fullscreen,
    Info,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    Control(Control),
    MenuItem(usize),
}

#[derive(Clone, Debug)]
pub struct Layout {
    pub items: Vec<(Control, Rect)>,
    pub titlebar: Rect,
    pub counter: Rect,
    pub dock: Rect,
    /// Líneas verticales entre grupos de la barra inferior.
    pub separators: Vec<Rect>,
    pub menu: Option<(Rect, Vec<Rect>)>,
    pub panel: Option<Panel>,
}

#[derive(Clone, Debug)]
pub struct Panel {
    pub rect: Rect,
    pub histogram: Rect,
    /// Una línea por dato; en ventanas pequeñas caben menos.
    pub rows: Vec<Rect>,
}

pub const ZOOM_LEVELS: [(&str, Option<f32>); 5] =
    [(text::FIT, None), ("50 %", Some(0.5)), ("100 %", Some(1.0)), ("200 %", Some(2.0)), ("400 %", Some(4.0))];

pub fn zoom_command(item: usize) -> Command {
    ZOOM_LEVELS.get(item).and_then(|l| l.1).map_or(Command::Fit, Command::ZoomTo)
}

/// Posición de cada control en píxeles. `scale` es la escala de la pantalla (1.5 = 150 %).
pub fn layout(win: Point, scale: f32) -> Layout {
    let px = |v: f32| (v * scale).round();
    let titlebar = Rect { x: 0.0, y: 0.0, w: win.0, h: px(32.0) };
    let mut items = Vec::new();
    for (i, c) in [Control::CloseWindow, Control::Maximize, Control::Minimize].into_iter().enumerate() {
        items.push((c, Rect { x: win.0 - px(46.0) * (i + 1) as f32, y: 0.0, w: px(46.0), h: titlebar.h }));
    }

    let (round, side) = (px(40.0), px(12.0));
    let y = ((win.1 - round) / 2.0).round();
    items.push((Control::Prev, Rect { x: side, y, w: round, h: round }));
    items.push((Control::Next, Rect { x: win.0 - side - round, y, w: round, h: round }));

    // `None` separa grupos.
    let dock_items = [
        Some((Control::ZoomOut, 36.0)),
        Some((Control::ZoomMenu, 64.0)),
        Some((Control::ZoomIn, 36.0)),
        None,
        Some((Control::Info, 36.0)),
        Some((Control::Fullscreen, 36.0)),
    ];
    let (pad, gap) = (px(4.0), px(9.0));
    let width = dock_items.iter().map(|i| i.map_or(gap, |(_, w)| px(w))).sum::<f32>() + pad * 2.0;
    let h = px(36.0) + pad * 2.0;
    let dock = Rect { x: ((win.0 - width) / 2.0).round(), y: win.1 - px(16.0) - h, w: width, h };
    let mut separators = Vec::new();
    let mut x = dock.x + pad;
    for item in dock_items {
        match item {
            Some((c, w)) => {
                items.push((c, Rect { x, y: dock.y + pad, w: px(w), h: px(36.0) }));
                x += px(w);
            }
            None => {
                let line = px(1.0).max(1.0);
                separators.push(Rect { x: (x + gap / 2.0).floor(), y: dock.y + px(12.0), w: line, h: h - px(24.0) });
                x += gap;
            }
        }
    }

    let size = (px(96.0), px(28.0));
    let mut counter =
        Rect { x: px(16.0), y: (dock.y + (dock.h - size.1) / 2.0).round(), w: size.0, h: size.1 };
    if counter.x + counter.w + px(8.0) > dock.x {
        counter.y = dock.y - size.1 - px(8.0);
    }
    Layout { items, titlebar, counter, dock, separators, menu: None, panel: None }
}

impl Layout {
    /// Añade el menú de zoom sobre su botón.
    pub fn add_menu(&mut self, count: usize, scale: f32) {
        let px = |v: f32| (v * scale).round();
        let Some((_, anchor)) = self.items.iter().find(|(c, _)| *c == Control::ZoomMenu) else { return };
        let (pad, row, w) = (px(4.0), px(32.0), px(112.0));
        let h = row * count as f32 + pad * 2.0;
        let x = (anchor.x + (anchor.w - w) / 2.0).round();
        let panel = Rect { x, y: self.dock.y - px(8.0) - h, w, h };
        let rows = (0..count).map(|i| Rect { x: x + pad, y: panel.y + pad + row * i as f32, w: w - pad * 2.0, h: row });
        self.menu = Some((panel, rows.collect()));
    }

    /// Añade el panel de información arriba a la derecha y aparta la flecha.
    pub fn add_panel(&mut self, count: usize, scale: f32) {
        let px = |v: f32| (v * scale).round();
        let (w, pad, row, chart) = (px(280.0), px(14.0), px(22.0), px(72.0));
        let (x, y) = (self.titlebar.w - px(16.0) - w, self.titlebar.h + px(8.0));
        let bottom = self.dock.y.min(self.counter.y) - px(8.0);
        let first = y + pad + chart + px(10.0);
        let count = count.min(((bottom - pad - first) / row).max(0.0) as usize);
        let inner = Rect { x: x + pad, y: y + pad, w: w - pad * 2.0, h: chart };
        let rows = (0..count).map(|i| Rect { y: first + row * i as f32, h: row, ..inner }).collect();
        let rect = Rect { x, y, w, h: first + row * count as f32 + pad - y };
        self.panel = Some(Panel { rect, histogram: inner, rows });
        if let Some((_, r)) = self.items.iter_mut().find(|(c, _)| *c == Control::Next) {
            r.x = x - px(12.0) - r.w;
        }
    }

    pub fn hit(&self, p: Point) -> Option<Hit> {
        if let Some((panel, rows)) = &self.menu
            && panel.contains(p)
        {
            return rows.iter().position(|r| r.contains(p)).map(Hit::MenuItem);
        }
        self.items.iter().find(|(_, r)| r.contains(p)).map(|(c, _)| Hit::Control(*c))
    }

    fn on_panel(&self, p: Point) -> bool {
        self.menu.as_ref().is_some_and(|(r, _)| r.contains(p)) || self.dock.contains(p)
            || self.panel.as_ref().is_some_and(|i| i.rect.contains(p))
            || self.hit(p).is_some()
    }
}

/// Opacidad según el tiempo sin mover el ratón.
pub struct Fader {
    last: Instant,
}

impl Fader {
    pub fn new(now: Instant) -> Fader {
        Fader { last: now }
    }
    pub fn activity(&mut self, now: Instant) {
        self.last = now;
    }
    pub fn opacity(&self, now: Instant, held: bool) -> f32 {
        let fading = now.duration_since(self.last).saturating_sub(IDLE);
        if held { 1.0 } else { 1.0 - (fading.as_secs_f32() / FADE.as_secs_f32()).min(1.0) }
    }
    pub fn until_fade(&self, now: Instant) -> Duration {
        IDLE.saturating_sub(now.duration_since(self.last))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Press {
    /// El clic es para la foto.
    Photo,
    /// El clic es para los controles.
    Used,
}

pub struct Ui {
    pub fader: Fader,
    pub hover: Option<Hit>,
    pub menu_open: bool,
    pressed: Option<Hit>,
    mouse: Option<Point>,
}

impl Ui {
    pub fn new(now: Instant) -> Ui {
        Ui { fader: Fader::new(now), hover: None, menu_open: false, pressed: None, mouse: None }
    }

    pub fn held(&self) -> bool {
        self.hover.is_some() || self.menu_open
    }

    pub fn opacity(&self, now: Instant) -> f32 {
        self.fader.opacity(now, self.held())
    }

    pub fn visible(&self, now: Instant) -> bool {
        self.opacity(now) > 0.0
    }

    /// Devuelve `true` si hay que redibujar.
    pub fn moved(&mut self, now: Instant, p: Point, l: &Layout) -> bool {
        // Windows repite la posición cuando cambia lo que hay bajo el cursor.
        if self.mouse.replace(p) == Some(p) {
            return false;
        }
        let faded = self.opacity(now) < 1.0;
        self.fader.activity(now);
        let hover = l.hit(p);
        let changed = hover != self.hover;
        self.hover = hover;
        changed || faded
    }

    /// El ratón salió de la ventana. Devuelve `true` si hay que redibujar.
    pub fn left(&mut self, now: Instant) -> bool {
        self.mouse = None;
        let had = self.hover.take().is_some();
        if had {
            self.fader.activity(now);
        }
        had
    }

    pub fn press(&mut self, now: Instant, p: Point, l: &Layout) -> Press {
        let visible = self.visible(now);
        self.fader.activity(now);
        self.pressed = None;
        if !visible {
            return Press::Used;
        }
        let hit = l.hit(p);
        if self.menu_open && !matches!(hit, Some(Hit::MenuItem(_) | Hit::Control(Control::ZoomMenu))) {
            // Un clic fuera solo cierra el menú.
            self.menu_open = l.menu.as_ref().is_some_and(|(r, _)| r.contains(p));
            return Press::Used;
        }
        self.pressed = hit;
        if l.on_panel(p) { Press::Used } else { Press::Photo }
    }

    /// Control sobre el que se pulsó y se soltó.
    pub fn release(&mut self, p: Point, l: &Layout) -> Option<Hit> {
        self.pressed.take().filter(|h| l.hit(p) == Some(*h))
    }
}

fn decimal(v: f64) -> String {
    format!("{v:.1}").replace('.', ",")
}

/// Datos presentes, con su etiqueta.
pub fn info_rows(i: &Info) -> Vec<(&'static str, String)> {
    let e = &i.exif;
    let iso = e.iso.as_ref().map(|s| s.trim_start_matches("ISO ").to_string());
    [
        (text::CAMERA, e.camera.clone()),
        (text::LENS, e.lens.clone()),
        (text::FOCAL, e.focal.clone()),
        (text::APERTURE, e.aperture.clone()),
        (text::SHUTTER, e.shutter.clone()),
        (text::SENSITIVITY, iso),
        (text::SPACE, Some(i.space.clone())),
    ]
    .into_iter()
    .filter_map(|(label, v)| Some((label, v?)))
    .collect()
}

/// `nombre.ext · ancho×alto (MP) · peso · formato`
pub fn title(name: &str, w: u32, h: u32, bytes: u64) -> String {
    let mp = w as f64 * h as f64 / 1e6;
    let mp = if mp < 9.95 { decimal(mp) } else { format!("{mp:.0}") };
    let mb = bytes as f64 / (1 << 20) as f64;
    let size = if mb < 1.0 { format!("{} KB", bytes.div_ceil(1024)) } else { format!("{} MB", decimal(mb)) };
    let mut t = format!("{name} · {w}×{h} ({mp} MP) · {size}");
    if let Some((_, ext)) = name.rsplit_once('.') {
        t += &format!(" · {}", ext.to_uppercase());
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIN: Point = (1440.0, 900.0);

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }
    fn center(r: Rect) -> Point {
        (r.x + r.w / 2.0, r.y + r.h / 2.0)
    }
    fn at(l: &Layout, c: Control) -> Point {
        center(l.items.iter().find(|(k, _)| *k == c).unwrap().1)
    }

    #[test]
    fn fade_timing() {
        let t = Instant::now();
        let f = Fader::new(t);
        assert_eq!(f.opacity(t + ms(2900), false), 1.0);
        assert!((f.opacity(t + ms(3150), false) - 0.5).abs() < 0.01);
        assert_eq!(f.opacity(t + ms(3300), false), 0.0);
        assert_eq!(f.opacity(t + ms(9000), true), 1.0);
    }

    #[test]
    fn activity_shows_again() {
        let t = Instant::now();
        let mut f = Fader::new(t);
        f.activity(t + ms(5000));
        assert_eq!(f.opacity(t + ms(7900), false), 1.0);
        assert_eq!(f.until_fade(t + ms(7000)), ms(1000));
        assert_eq!(f.until_fade(t + ms(9000)), ms(0));
    }

    #[test]
    fn controls_do_not_overlap_and_stay_inside() {
        for win in [(480.0, 360.0), (800.0, 600.0), (1920.0, 1200.0), (3840.0, 2160.0)] {
            for scale in [1.0, 1.25, 1.5, 2.0] {
                let size = (win.0 * scale, win.1 * scale);
                let l = layout(size, scale);
                let of = |c| l.items.iter().find(|(k, _)| *k == c).unwrap().1;
                let window: Vec<Rect> = [Control::Minimize, Control::Maximize, Control::CloseWindow].map(of).into();
                let dock: Vec<Rect> =
                    [Control::ZoomOut, Control::ZoomMenu, Control::ZoomIn, Control::Info, Control::Fullscreen].map(of).into();
                let free = [l.titlebar, l.dock, l.counter, of(Control::Prev), of(Control::Next)];
                for group in [&window[..], &dock[..], &free[..]] {
                    for (i, a) in group.iter().enumerate() {
                        assert!(group[i + 1..].iter().all(|b| !a.overlaps(b)), "{win:?} {scale} {group:?}");
                        assert!(a.x >= 0.0 && a.y >= 0.0 && a.x + a.w <= size.0 && a.y + a.h <= size.1);
                    }
                }
                for (group, panel) in [(&window, l.titlebar), (&dock, l.dock)] {
                    assert!(group.iter().all(|r| panel.contains(center(*r)) && r.y >= panel.y && r.x >= panel.x));
                }
            }
        }
    }

    #[test]
    fn info_panel_never_covers_controls() {
        for win in [(480.0, 360.0), (960.0, 600.0), (3840.0, 2160.0)] {
            for s in [1.0, 1.5, 2.0] {
                let mut l = layout((win.0 * s, win.1 * s), s);
                l.add_panel(7, s);
                let p = l.panel.clone().unwrap();
                let of = |c| l.items.iter().find(|(k, _)| *k == c).unwrap().1;
                for r in [l.titlebar, l.dock, l.counter, of(Control::Prev), of(Control::Next)] {
                    assert!(!p.rect.overlaps(&r), "{win:?} {s} {r:?} {p:?}");
                }
                assert!(!of(Control::Next).overlaps(&of(Control::Prev)));
                assert!(!p.rows.is_empty());
                for r in p.rows.iter().chain([&p.histogram]) {
                    assert!(p.rect.contains((r.x, r.y)) && p.rect.contains((r.x + r.w - 1.0, r.y + r.h - 1.0)));
                }
            }
        }
        let mut l = layout(WIN, 1.0);
        l.add_panel(7, 1.0);
        let p = l.panel.clone().unwrap();
        assert_eq!(p.rows.len(), 7);
        assert_eq!(Ui::new(Instant::now()).press(Instant::now(), center(p.rect), &l), Press::Used);
    }

    #[test]
    fn info_rows_skip_missing_values() {
        use crate::metadata::{Exif, Histogram};
        let zero = [0; 256];
        let histogram = Histogram { r: zero, g: zero, b: zero, luma: zero };
        let exif = Exif { iso: Some("ISO 100".into()), ..Default::default() };
        let rows = info_rows(&Info { exif, space: "sRGB".into(), histogram });
        assert_eq!(rows, [("ISO", "100".to_string()), ("Color", "sRGB".to_string())]);
    }

    #[test]
    fn title_format() {
        assert_eq!(title("a.ARW", 7008, 4672, 52_324_000), "a.ARW · 7008×4672 (33 MP) · 49,9 MB · ARW");
        assert_eq!(title("b.min.png", 800, 600, 2048), "b.min.png · 800×600 (0,5 MP) · 2 KB · PNG");
        assert_eq!(title("sin", 4000, 3000, 10), "sin · 4000×3000 (12 MP) · 1 KB");
    }

    #[test]
    fn hidden_controls_ignore_clicks() {
        let t = Instant::now();
        let mut u = Ui::new(t);
        let l = layout(WIN, 1.0);
        let next = at(&l, Control::Next);
        let late = t + ms(4000);
        assert!(!u.visible(late));
        assert_eq!(u.press(late, next, &l), Press::Used);
        assert_eq!(u.release(next, &l), None);
        assert!(u.visible(late));
        assert_eq!(u.press(late, next, &l), Press::Used);
        assert_eq!(u.release(next, &l), Some(Hit::Control(Control::Next)));
    }

    #[test]
    fn click_needs_press_and_release_on_the_same_control() {
        let t = Instant::now();
        let mut u = Ui::new(t);
        let l = layout(WIN, 1.0);
        u.press(t, at(&l, Control::Next), &l);
        assert_eq!(u.release(at(&l, Control::Prev), &l), None);
        assert_eq!(u.press(t, (700.0, 400.0), &l), Press::Photo);
        assert_eq!(u.release(at(&l, Control::Prev), &l), None);
        // El fondo de la barra no arrastra la foto.
        assert_eq!(u.press(t, (l.dock.x + 1.0, l.dock.y + 1.0), &l), Press::Used);
    }

    #[test]
    fn hover_holds_controls_until_the_mouse_leaves() {
        let t = Instant::now();
        let mut u = Ui::new(t);
        let l = layout(WIN, 1.0);
        assert!(u.moved(t, at(&l, Control::Next), &l), "cambia lo resaltado");
        assert!(!u.moved(t, at(&l, Control::Next), &l));
        assert!(u.visible(t + ms(60_000)));
        assert!(u.left(t + ms(60_000)));
        assert!(u.visible(t + ms(62_000)));
        assert!(!u.visible(t + ms(63_400)));
    }

    #[test]
    fn repeated_position_is_not_activity() {
        let t = Instant::now();
        let mut u = Ui::new(t);
        let l = layout(WIN, 1.0);
        u.moved(t, (700.0, 400.0), &l);
        u.moved(t + ms(4000), (700.0, 400.0), &l);
        assert!(!u.visible(t + ms(4000)));
        u.moved(t + ms(4000), (701.0, 400.0), &l);
        assert!(u.visible(t + ms(4000)));
    }

    #[test]
    fn zoom_menu_opens_above_dock_and_picks() {
        let t = Instant::now();
        let mut u = Ui::new(t);
        u.menu_open = true;
        for (win, s) in [(WIN, 1.0), ((960.0, 720.0), 2.0)] {
            let mut l = layout(win, s);
            l.add_menu(ZOOM_LEVELS.len(), s);
            let (panel, items) = l.menu.clone().unwrap();
            assert!(!panel.overlaps(&l.dock) && !panel.overlaps(&l.titlebar), "{panel:?}");
            assert_eq!(items.len(), ZOOM_LEVELS.len());
            assert!(u.visible(t + ms(60_000)), "un menú abierto no se oculta");
            assert_eq!(u.press(t, center(items[2]), &l), Press::Used);
            assert_eq!(u.release(center(items[2]), &l), Some(Hit::MenuItem(2)));
        }
        assert!(matches!(zoom_command(2), Command::ZoomTo(z) if z == 1.0));
        assert!(matches!(zoom_command(0), Command::Fit));
    }

    #[test]
    fn click_outside_closes_the_menu_only() {
        let t = Instant::now();
        let mut u = Ui::new(t);
        u.menu_open = true;
        let mut l = layout(WIN, 1.0);
        l.add_menu(5, 1.0);
        let next = at(&l, Control::Next);
        assert_eq!(u.press(t, next, &l), Press::Used);
        assert!(!u.menu_open);
        assert_eq!(u.release(next, &l), None);
    }
}
