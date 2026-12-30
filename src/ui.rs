//! Controles flotantes: posición, visibilidad y clics. No dibuja ni llama a Windows.

use std::ops::Range;
use std::time::{Duration, Instant};

use crate::app::{Command, Point};
use crate::metadata::Info;
use crate::shell::Action;
use crate::text;

const IDLE: Duration = Duration::from_secs(3);
/// Alto de la tira de miniaturas.
const STRIP: f32 = 76.0;
/// Franja inferior que hace aparecer la tira.
const EDGE: f32 = 4.0;
const FADE: Duration = Duration::from_millis(300);
/// Lo que tarda una flecha en aparecer o irse.
const ARROW_FADE: Duration = Duration::from_millis(150);
/// Datos que puede llegar a mostrar el panel.
const MAX_ROWS: usize = 7;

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
    fn grown(&self, m: f32) -> Rect {
        Rect { x: self.x - m, y: self.y - m, w: self.w + m * 2.0, h: self.h + m * 2.0 }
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
    Rotate,
    Favorite,
    Fullscreen,
    Info,
    /// Menú `…`.
    More,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    Control(Control),
    MenuItem(usize),
    /// Foto de la tira, por su posición en la carpeta.
    Thumb(usize),
    Undo,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Menu {
    Zoom,
    More,
}

/// Aviso breve, con botón si se puede deshacer.
#[derive(Clone, Debug)]
pub struct Toast {
    pub rect: Rect,
    pub label: Rect,
    pub undo: Option<Rect>,
}

/// Lo que hay que colocar en la ventana.
#[derive(Clone, Debug, Default)]
pub struct Parts {
    /// Hay una foto en el lienzo.
    pub photo: bool,
    pub prev: bool,
    pub next: bool,
    pub fullscreen: bool,
    /// Foto actual y total.
    pub strip: Option<(usize, usize)>,
    /// Cuánto se desplazó la tira desde su sitio.
    pub scroll: f32,
    /// Líneas del panel de información.
    pub panel: Option<usize>,
    pub menu: Option<Menu>,
    /// Letras del aviso y si ofrece deshacer.
    pub toast: Option<(usize, bool)>,
}

/// Coloca todo lo visible.
pub fn compose(win: Point, scale: f32, p: &Parts) -> Layout {
    let mut l = layout(win, scale);
    l.items.retain(|(c, _)| match c {
        Control::Prev => p.prev,
        Control::Next => p.next,
        Control::Minimize | Control::Maximize => !p.fullscreen,
        Control::CloseWindow => true,
        _ => p.photo,
    });
    if let Some((index, count)) = p.strip {
        l.add_strip(index, count, p.scroll, scale);
    }
    if let Some((chars, undo)) = p.toast {
        l.add_toast(chars, undo, scale);
    }
    if let Some(rows) = p.panel {
        l.add_panel(rows, scale);
    }
    if let (true, Some(m)) = (p.photo, p.menu) {
        l.add_menu(m, scale);
    }
    // Al final: lo demás se coloca respecto a la barra aunque no se vea.
    if !p.photo {
        l.dock = Default::default();
        l.separators.clear();
    }
    l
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
    pub strip: Option<Strip>,
    pub toast: Option<Toast>,
}

#[derive(Clone, Debug)]
pub struct Strip {
    pub rect: Rect,
    pub thumbs: Vec<(usize, Rect)>,
    /// Desplazamiento hasta la primera y la última foto.
    pub limits: (f32, f32),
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

pub fn labels(menu: Menu) -> Vec<&'static str> {
    match menu {
        Menu::Zoom => ZOOM_LEVELS.iter().map(|l| l.0).collect(),
        Menu::More => vec![
            text::SLIDESHOW,
            text::ONLY_FAVORITES,
            text::COPY_FAVORITES,
            text::SORT_BY_DATE,
            text::SHOW_CLIPPING,
            text::SHOW_FOCUS,
            text::REVEAL,
            text::COPY_PATH,
            text::WALLPAPER,
            text::DELETE,
            text::DEFAULT_APPS,
        ],
    }
}

/// Orden de cada fila del menú `…`.
pub fn more_command(item: usize, now: Instant) -> Option<Command> {
    Some(match labels(Menu::More).get(item).copied()? {
        text::SLIDESHOW => Command::Slideshow(now),
        text::ONLY_FAVORITES => Command::ToggleFavorites(now),
        text::COPY_FAVORITES => Command::CopyFavorites(now),
        text::SORT_BY_DATE => Command::ToggleOrder(now),
        text::SHOW_CLIPPING => Command::ToggleClipping(now),
        text::SHOW_FOCUS => Command::ToggleFocus(now),
        text::REVEAL => Command::Do(Action::Reveal),
        text::COPY_PATH => Command::Do(Action::CopyPath),
        text::WALLPAPER => Command::Do(Action::Wallpaper),
        text::DELETE => Command::Delete(now),
        _ => Command::Do(Action::DefaultApps),
    })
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
        Some((Control::Rotate, 36.0)),
        Some((Control::Favorite, 36.0)),
        Some((Control::Fullscreen, 36.0)),
        Some((Control::Info, 36.0)),
        Some((Control::More, 36.0)),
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
    Layout { items, titlebar, counter, dock, separators, menu: None, panel: None, strip: None, toast: None }
}

impl Layout {
    /// Añade un menú sobre su botón.
    pub fn add_menu(&mut self, menu: Menu, scale: f32) {
        let count = labels(menu).len();
        let px = |v: f32| (v * scale).round();
        let (button, width) = match menu {
            Menu::Zoom => (Control::ZoomMenu, 112.0),
            Menu::More => (Control::More, 216.0),
        };
        let Some((_, anchor)) = self.items.iter().find(|(c, _)| *c == button) else { return };
        let (pad, w) = (px(4.0), px(width));
        // En una ventana muy baja las filas se juntan para que quepan todas.
        let room = self.dock.y - self.titlebar.h - px(8.0) - pad * 2.0;
        let row = px(30.0).min((room / count as f32).floor());
        let h = row * count as f32 + pad * 2.0;
        let x = (anchor.x + (anchor.w - w) / 2.0).round().min(self.titlebar.w - px(8.0) - w);
        let panel = Rect { x, y: self.dock.y - px(8.0) - h, w, h };
        let rows = (0..count).map(|i| Rect { x: x + pad, y: panel.y + pad + row * i as f32, w: w - pad * 2.0, h: row });
        self.menu = Some((panel, rows.collect()));
    }

    /// Añade la tira de miniaturas abajo y sube el resto. Va antes que el panel y el menú.
    pub fn add_strip(&mut self, index: usize, count: usize, scroll: f32, scale: f32) {
        let px = |v: f32| (v * scale).round();
        let bottom = self.dock.y + self.dock.h + px(16.0);
        let rect = Rect { x: 0.0, y: bottom - px(STRIP), w: self.titlebar.w, h: px(STRIP) };
        let (side, pitch) = (px(56.0), px(62.0));
        let range = strip_range(index, count, rect.w - px(16.0), pitch);
        let left = ((rect.w - pitch * range.len() as f32 + pitch - side) / 2.0).round();
        // Posición de la primera foto de la carpeta, quizá muy a la izquierda.
        let limits = (-pitch * range.start as f32, pitch * (count - range.end) as f32);
        let origin = left + limits.0 - scroll.clamp(limits.0, limits.1).round();
        let y = rect.y + px(8.0);
        // También las que asoman por los lados.
        let from = ((-side - origin) / pitch).floor().max(-1.0) as isize + 1;
        let thumbs = (from.max(0) as usize..count)
            .map(|i| (i, Rect { x: origin + pitch * i as f32, y, w: side, h: side }))
            .take_while(|(_, r)| r.x < rect.w)
            .collect();

        let up = px(STRIP - 8.0);
        let dock = self.dock;
        let moved = self.items.iter_mut().filter(|(_, r)| dock.contains((r.x, r.y))).map(|(_, r)| r);
        moved.chain(&mut self.separators).chain([&mut self.counter, &mut self.dock]).for_each(|r| r.y -= up);
        for (c, r) in &mut self.items {
            if matches!(c, Control::Prev | Control::Next) {
                r.y -= (up / 2.0).round();
            }
        }
        self.strip = Some(Strip { rect, thumbs, limits });
    }

    /// Añade un aviso centrado sobre la barra inferior. Va antes que el panel.
    pub fn add_toast(&mut self, chars: usize, undo: bool, scale: f32) {
        let px = |v: f32| (v * scale).round();
        let (h, pad, button) = (px(40.0), px(12.0), px(76.0));
        let extra = if undo { button + px(4.0) } else { 0.0 };
        // Ancho aproximado del texto, sin llegar a las flechas.
        let w = (px(chars as f32 * 7.0) + pad * 2.0 + extra).min(self.titlebar.w - px(60.0) * 2.0);
        let x = ((self.titlebar.w - w) / 2.0).round();
        let above = if self.counter.x + self.counter.w > x { self.counter.y } else { self.dock.y };
        let rect = Rect { x, y: self.dock.y.min(above) - px(8.0) - h, w, h };
        let label = Rect { x: x + pad, w: w - pad * 2.0 - extra, ..rect };
        let side = px(4.0);
        let undo = undo.then_some(Rect { x: x + w - side - button, y: rect.y + side, w: button, h: h - side * 2.0 });
        self.toast = Some(Toast { rect, label, undo });
    }

    /// Añade el panel de información arriba a la derecha y baja las flechas si las taparía.
    pub fn add_panel(&mut self, count: usize, scale: f32) {
        let px = |v: f32| (v * scale).round();
        let (w, pad, row, chart) = (px(280.0), px(14.0), px(22.0), px(72.0));
        let (x, y) = (self.titlebar.w - px(16.0) - w, self.titlebar.h + px(8.0));
        // El contador solo estorba si llega hasta el panel.
        let above = if self.counter.x + self.counter.w > x { self.counter.y } else { self.dock.y };
        let toast = self.toast.as_ref().filter(|t| t.rect.x + t.rect.w > x).map_or(f32::MAX, |t| t.rect.y);
        let free = self.dock.y.min(above) - px(8.0);
        let first = y + pad + chart + px(10.0);
        let fits = |bottom: f32| ((bottom - pad - first) / row).max(0.0) as usize;
        // Como si estuviera lleno, para que las flechas no salten de una foto a otra.
        let full = first + row * count.max(MAX_ROWS).min(fits(free)) as f32 + pad;
        let count = count.min(fits(free.min(toast)));
        let inner = Rect { x: x + pad, y: y + pad, w: w - pad * 2.0, h: chart };
        let rows = (0..count).map(|i| Rect { y: first + row * i as f32, h: row, ..inner }).collect();
        let rect = Rect { x, y, w, h: first + row * count as f32 + pad - y };
        self.panel = Some(Panel { rect, histogram: inner, rows });
        let limit = self.dock.y.min(self.counter.y) - px(8.0);
        for (c, r) in self.items.iter_mut().filter(|(c, _)| matches!(c, Control::Prev | Control::Next)) {
            let below = r.y.max(full + px(12.0));
            if below + r.h <= limit {
                r.y = below;
            } else if *c == Control::Next {
                // En ventanas muy bajas solo cabe al lado del panel.
                r.x = x - px(12.0) - r.w;
            }
        }
    }

    pub fn hit(&self, p: Point) -> Option<Hit> {
        if let Some((panel, rows)) = &self.menu
            && panel.contains(p)
        {
            return rows.iter().position(|r| r.contains(p)).map(Hit::MenuItem);
        }
        if self.toast.as_ref().and_then(|t| t.undo).is_some_and(|r| r.contains(p)) {
            return Some(Hit::Undo);
        }
        if let Some((i, _)) = self.strip.as_ref().and_then(|s| s.thumbs.iter().find(|(_, r)| r.contains(p))) {
            return Some(Hit::Thumb(*i));
        }
        self.items.iter().find(|(_, r)| r.contains(p)).map(|(c, _)| Hit::Control(*c))
    }

    fn on_panel(&self, p: Point) -> bool {
        self.menu.as_ref().is_some_and(|(r, _)| r.contains(p)) || self.dock.contains(p)
            || self.toast.as_ref().is_some_and(|t| t.rect.contains(p))
            || self.strip.as_ref().is_some_and(|s| s.rect.contains(p))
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

/// Fotos que caben en la tira, con la actual en el centro salvo en los extremos.
pub fn strip_range(index: usize, count: usize, width: f32, thumb: f32) -> Range<usize> {
    let fits = ((width / thumb) as usize).max(1).min(count);
    let start = index.saturating_sub(fits / 2).min(count - fits);
    start..start + fits
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Press {
    /// El clic es para la foto.
    Photo,
    /// El clic es para los controles.
    Used,
}

/// Una flecha aparece solo con el ratón cerca.
#[derive(Clone, Copy)]
struct Arrow {
    near: bool,
    /// Opacidad al empezar el último cambio y cuándo fue.
    from: f32,
    since: Instant,
}

impl Arrow {
    fn level(&self, now: Instant) -> f32 {
        let step = now.duration_since(self.since).as_secs_f32() / ARROW_FADE.as_secs_f32();
        if self.near { (self.from + step).min(1.0) } else { (self.from - step).max(0.0) }
    }
    /// Devuelve `true` si cambió.
    fn set(&mut self, near: bool, now: Instant) -> bool {
        let changed = near != self.near;
        if changed {
            *self = Arrow { near, from: self.level(now), since: now };
        }
        changed
    }
}

pub struct Ui {
    pub fader: Fader,
    pub hover: Option<Hit>,
    pub menu: Option<Menu>,
    /// La tira apareció al acercar el ratón al borde inferior.
    pub peek: bool,
    /// Foto que se veía al desplazar la tira y cuánto se desplazó.
    scroll: (usize, f32),
    /// Flechas anterior y siguiente.
    arrows: [Arrow; 2],
    pressed: Option<Hit>,
    mouse: Option<Point>,
}

impl Ui {
    pub fn new(now: Instant) -> Ui {
        Ui { fader: Fader::new(now), hover: None, menu: None, peek: false, scroll: (0, 0.0), arrows: [Arrow { near: false, from: 0.0, since: now }; 2], pressed: None, mouse: None }
    }

    /// Opacidad de las flechas anterior y siguiente, aparte de la de los demás controles.
    pub fn arrows(&self, now: Instant) -> [f32; 2] {
        self.arrows.map(|a| a.level(now))
    }

    /// Alguna flecha está apareciendo o yéndose.
    pub fn arrows_changing(&self, now: Instant) -> bool {
        self.arrows.iter().any(|a| a.level(now) != a.near as u8 as f32)
    }

    /// Marca qué flechas están cerca de `p`. Devuelve `true` si alguna cambió.
    fn approach(&mut self, now: Instant, p: Option<Point>, l: &[(Control, Rect)]) -> bool {
        let near = |c| p.is_some_and(|p| l.iter().any(|(k, r)| *k == c && r.grown(r.w * 2.5).contains(p)));
        let [prev, next] = &mut self.arrows;
        prev.set(near(Control::Prev), now) | next.set(near(Control::Next), now)
    }

    /// Abre un menú, o lo cierra si ya estaba abierto.
    pub fn toggle_menu(&mut self, menu: Menu) {
        self.menu = if self.menu == Some(menu) { None } else { Some(menu) };
    }

    pub fn held(&self) -> bool {
        self.hover.is_some() || self.menu.is_some()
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
        self.approach(now, Some(p), &l.items) || changed || faded
    }

    /// Muestra la tira al tocar el borde inferior y la quita al salir de ella.
    /// Devuelve `true` si cambió.
    pub fn edge(&mut self, p: Point, win: Point, scale: f32) -> bool {
        let height = if self.peek { STRIP } else { EDGE };
        let peek = p.1 >= win.1 - height * scale;
        std::mem::replace(&mut self.peek, peek) != peek
    }

    /// Desplazamiento de la tira. Al cambiar de foto vuelve a su sitio.
    pub fn strip_scroll(&self, index: usize) -> f32 {
        if self.scroll.0 == index { self.scroll.1 } else { 0.0 }
    }

    /// Desplaza la tira sin pasar de los extremos. Devuelve `true` si se movió.
    pub fn scroll_strip(&mut self, by: f32, index: usize, l: &Layout) -> bool {
        let Some(strip) = &l.strip else { return false };
        let before = self.strip_scroll(index);
        let after = (before + by).clamp(strip.limits.0, strip.limits.1);
        self.scroll = (index, after);
        after != before
    }

    /// Lo que hay bajo el ratón cambió sin que se moviera.
    pub fn rehover(&mut self, l: &Layout) {
        self.hover = self.mouse.and_then(|p| l.hit(p));
    }

    /// El ratón salió de la ventana. Devuelve `true` si hay que redibujar.
    pub fn left(&mut self, now: Instant) -> bool {
        self.mouse = None;
        let had = self.hover.take().is_some();
        if had {
            self.fader.activity(now);
        }
        self.approach(now, None, &[]) || had
    }

    pub fn press(&mut self, now: Instant, p: Point, l: &Layout) -> Press {
        let visible = self.visible(now);
        self.fader.activity(now);
        self.pressed = None;
        let hit = l.hit(p);
        // El aviso no se oculta con los controles.
        if !visible && hit != Some(Hit::Undo) {
            return Press::Used;
        }
        if self.menu.is_some() && !matches!(hit, Some(Hit::MenuItem(_) | Hit::Control(Control::ZoomMenu | Control::More))) {
            // Un clic fuera solo cierra el menú.
            self.menu = self.menu.filter(|_| l.menu.as_ref().is_some_and(|(r, _)| r.contains(p)));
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
pub fn title(name: &str, w: u32, h: u32, bytes: u64, reduced: bool) -> String {
    let mp = w as f64 * h as f64 / 1e6;
    let mp = if mp < 9.95 { decimal(mp) } else { format!("{mp:.0}") };
    let mb = bytes as f64 / (1 << 20) as f64;
    let size = if mb < 1.0 { format!("{} KB", bytes.div_ceil(1024)) } else { format!("{} MB", decimal(mb)) };
    let mut t = format!("{name} · {w}×{h} ({mp} MP) · {size}");
    if let Some((_, ext)) = name.rsplit_once('.') {
        t += &format!(" · {}", ext.to_uppercase());
    }
    if reduced {
        t += &format!(" · {}", text::REDUCED);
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
                    [Control::ZoomOut, Control::ZoomMenu, Control::ZoomIn, Control::Rotate, Control::Favorite, Control::Info, Control::Fullscreen, Control::More].map(of).into();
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
    fn strip_range_is_centered_and_clamped() {
        assert_eq!(strip_range(50, 100, 1000.0, 100.0), 45..55);
        assert_eq!(strip_range(0, 100, 1000.0, 100.0), 0..10);
        assert_eq!(strip_range(99, 100, 1000.0, 100.0), 90..100);
        assert_eq!(strip_range(2, 4, 1000.0, 100.0), 0..4);
        assert_eq!(strip_range(3, 6000, 10.0, 100.0), 3..4);
        assert_eq!(strip_range(0, 0, 1000.0, 100.0), 0..0);
    }

    #[test]
    fn strip_pushes_controls_up() {
        for win in [(480.0, 360.0), (960.0, 600.0), (3840.0, 2160.0)] {
            for s in [1.0, 1.5, 2.0] {
                let size = (win.0 * s, win.1 * s);
                let mut l = layout(size, s);
                l.add_strip(3000, 6000, 0.0, s);
                l.add_panel(7, s);
                let strip = l.strip.clone().unwrap();
                assert_eq!(strip.rect.y + strip.rect.h, size.1);
                let of = |c| l.items.iter().find(|(k, _)| *k == c).unwrap().1;
                let panel = l.panel.clone().unwrap().rect;
                let all =
                    [strip.rect, l.titlebar, l.dock, l.counter, panel, of(Control::Prev), of(Control::Next)];
                for (i, a) in all.iter().enumerate() {
                    assert!(all[i + 1..].iter().all(|b| !a.overlaps(b)), "{win:?} {s} {all:?}");
                }
                assert!(l.dock.contains(center(of(Control::ZoomMenu))));
                assert!(strip.thumbs.iter().any(|(i, _)| *i == 3000));
                for (i, (_, r)) in strip.thumbs.iter().enumerate() {
                    assert!(r.x + r.w > 0.0 && r.x < size.0 && r.y >= strip.rect.y);
                    assert!(strip.thumbs[i + 1..].iter().all(|(_, b)| !r.overlaps(b)));
                }
                let (i, r) = strip.thumbs[1];
                assert_eq!(l.hit(center(r)), Some(Hit::Thumb(i)));
            }
        }
    }

    #[test]
    fn bottom_edge_reveals_the_strip_until_the_mouse_leaves_it() {
        let mut u = Ui::new(Instant::now());
        assert!(!u.edge((700.0, 850.0), WIN, 1.0) && !u.peek);
        assert!(u.edge((700.0, 897.0), WIN, 1.0) && u.peek);
        assert!(!u.edge((700.0, 850.0), WIN, 1.0) && u.peek, "sigue mientras está sobre la tira");
        assert!(u.edge((700.0, 700.0), WIN, 1.0) && !u.peek);
    }

    #[test]
    fn title_format() {
        assert_eq!(title("a.ARW", 7008, 4672, 52_324_000, false), "a.ARW · 7008×4672 (33 MP) · 49,9 MB · ARW");
        assert_eq!(title("b.min.png", 800, 600, 2048, false), "b.min.png · 800×600 (0,5 MP) · 2 KB · PNG");
        assert_eq!(title("sin", 4000, 3000, 10, false), "sin · 4000×3000 (12 MP) · 1 KB");
        assert_eq!(title("a.dng", 1024, 683, 2048, true), "a.dng · 1024×683 (0,7 MP) · 2 KB · DNG · vista reducida");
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
        u.menu = Some(Menu::Zoom);
        for (win, s) in [(WIN, 1.0), ((960.0, 720.0), 2.0)] {
            let mut l = layout(win, s);
            l.add_menu(Menu::Zoom, s);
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
        u.menu = Some(Menu::Zoom);
        let mut l = layout(WIN, 1.0);
        l.add_menu(Menu::Zoom, 1.0);
        let next = at(&l, Control::Next);
        assert_eq!(u.press(t, next, &l), Press::Used);
        assert_eq!(u.menu, None);
        assert_eq!(u.release(next, &l), None);
    }

    fn parts() -> Parts {
        Parts { photo: true, prev: true, next: true, ..Default::default() }
    }

    #[test]
    fn strip_and_panel_stay_put_while_loading() {
        for s in [1.0, 1.5] {
            let ready = Parts { strip: Some((5, 20)), panel: Some(7), ..parts() };
            let loading = Parts { photo: false, ..ready.clone() };
            let (a, b) = (compose((960.0 * s, 700.0 * s), s, &ready), compose((960.0 * s, 700.0 * s), s, &loading));
            assert_eq!(a.strip.unwrap().rect, b.strip.unwrap().rect);
            assert_eq!(a.panel.unwrap().rect, b.panel.unwrap().rect);
            assert_eq!(b.dock, Rect::default());
        }
    }

    #[test]
    fn toast_never_covers_anything() {
        for win in [(480.0, 360.0), (960.0, 600.0), (3840.0, 2160.0)] {
            for s in [1.0, 1.5, 2.0] {
                for (photo, strip, panel) in [(true, None, None), (true, Some((3, 90)), Some(7)), (false, None, None), (false, Some((3, 90)), Some(7))] {
                    for (chars, undo) in [(text::DELETED.chars().count(), true), (text::NO_BIN.chars().count(), false)] {
                        let p = Parts { photo, strip, panel, toast: Some((chars, undo)), ..parts() };
                        let l = compose((win.0 * s, win.1 * s), s, &p);
                        let t = l.toast.clone().unwrap();
                        let mut others = vec![l.titlebar, l.counter];
                        others.extend(photo.then_some(l.dock));
                        others.extend(l.panel.iter().map(|p| p.rect));
                        others.extend(l.strip.iter().map(|p| p.rect));
                        others.extend(l.items.iter().filter(|(c, _)| matches!(c, Control::Prev | Control::Next)).map(|i| i.1));
                        // En la ventana mínima no cabe todo: ahí el aviso tapa el panel unos segundos.
                        if win.0 < 500.0 && panel.is_some() {
                            others.clear();
                        }
                        for r in others {
                            assert!(!t.rect.overlaps(&r), "{win:?} {s} {p:?} {t:?} {r:?}");
                        }
                        assert!(t.rect.x >= 0.0 && t.rect.x + t.rect.w <= win.0 * s);
                        assert_eq!(t.undo.is_some(), undo);
                        if let Some(r) = t.undo {
                            assert!(t.rect.contains(center(r)) && !r.overlaps(&t.label));
                            assert_eq!(l.hit(center(r)), Some(Hit::Undo));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn undo_works_even_with_hidden_controls() {
        let t = Instant::now();
        let mut u = Ui::new(t);
        let l = compose(WIN, 1.0, &Parts { toast: Some((14, true)), ..parts() });
        let p = center(l.toast.as_ref().unwrap().undo.unwrap());
        assert_eq!(u.press(t + ms(9000), p, &l), Press::Used);
        assert_eq!(u.release(p, &l), Some(Hit::Undo));
    }

    #[test]
    fn more_menu_stays_inside_and_runs_its_actions() {
        for win in [(480.0, 360.0), (1920.0, 1200.0)] {
            for s in [1.0, 1.5] {
                let l = compose((win.0 * s, win.1 * s), s, &Parts { menu: Some(Menu::More), ..parts() });
                let (r, rows) = l.menu.unwrap();
                assert!(r.x >= 0.0 && r.x + r.w <= win.0 * s && r.y >= l.titlebar.h && r.y + r.h <= l.dock.y);
                assert_eq!(rows.len(), 11);
            }
        }
        let t = Instant::now();
        assert_eq!(
            labels(Menu::More),
            [
                text::SLIDESHOW,
                text::ONLY_FAVORITES,
                text::COPY_FAVORITES,
                text::SORT_BY_DATE,
                text::SHOW_CLIPPING,
                text::SHOW_FOCUS,
                text::REVEAL,
                text::COPY_PATH,
                text::WALLPAPER,
                text::DELETE,
                text::DEFAULT_APPS
            ]
        );
        assert!(matches!(more_command(0, t), Some(Command::Slideshow(_))));
        assert!(matches!(more_command(1, t), Some(Command::ToggleFavorites(_))));
        assert!(matches!(more_command(2, t), Some(Command::CopyFavorites(_))));
        assert!(matches!(more_command(3, t), Some(Command::ToggleOrder(_))));
        assert!(matches!(more_command(4, t), Some(Command::ToggleClipping(_))));
        assert!(matches!(more_command(5, t), Some(Command::ToggleFocus(_))));
        assert!(matches!(more_command(6, t), Some(Command::Do(Action::Reveal))));
        assert!(matches!(more_command(7, t), Some(Command::Do(Action::CopyPath))));
        assert!(matches!(more_command(8, t), Some(Command::Do(Action::Wallpaper))));
        assert!(matches!(more_command(9, t), Some(Command::Delete(_))));
        assert!(matches!(more_command(10, t), Some(Command::Do(Action::DefaultApps))));
        assert!(more_command(11, t).is_none());
    }

    #[test]
    fn more_button_closes_its_menu_and_replaces_the_other() {
        let t = Instant::now();
        let mut u = Ui::new(t);
        u.toggle_menu(Menu::Zoom);
        u.toggle_menu(Menu::More);
        assert_eq!(u.menu, Some(Menu::More));
        let l = compose(WIN, 1.0, &Parts { menu: u.menu, ..parts() });
        let p = at(&l, Control::More);
        u.press(t, p, &l);
        assert_eq!(u.release(p, &l), Some(Hit::Control(Control::More)));
        u.toggle_menu(Menu::More);
        assert_eq!(u.menu, None);
    }

    #[test]
    fn arrows_stay_at_the_edges_with_the_panel_open() {
        for win in [(960.0, 577.0), (1280.0, 760.0), (1920.0, 1200.0)] {
            for s in [1.0, 1.5, 2.0] {
                for strip in [None, Some((5, 20))] {
                    let size = (win.0 * s, win.1 * s);
                    let with = |panel| compose(size, s, &Parts { strip, panel, ..parts() });
                    let of = |l: &Layout, c| l.items.iter().find(|(k, _)| *k == c).unwrap().1;
                    let (l, plain) = (with(Some(7)), with(None));
                    let (prev, next) = (of(&l, Control::Prev), of(&l, Control::Next));
                    assert_eq!((prev.x, next.x), (of(&plain, Control::Prev).x, of(&plain, Control::Next).x));
                    assert_eq!(prev.y, next.y, "a la misma altura");
                    for r in [l.panel.clone().unwrap().rect, l.dock, l.counter, l.titlebar] {
                        assert!(!next.overlaps(&r) && !prev.overlaps(&r), "{win:?} {s} {strip:?} {next:?} {r:?}");
                    }
                    if win.1 == 1200.0 {
                        assert_eq!(next.y, of(&plain, Control::Next).y, "si cabe, no se mueve");
                    }
                    // Al pasar a una foto con menos datos no debe saltar bajo el cursor.
                    assert_eq!(of(&with(Some(1)), Control::Next), next);
                }
            }
        }
    }

    #[test]
    fn each_arrow_appears_when_the_mouse_gets_close() {
        let t = Instant::now();
        let mut u = Ui::new(t);
        let l = layout(WIN, 1.0);
        let (prev, next) = (at(&l, Control::Prev), at(&l, Control::Next));
        assert_eq!(u.arrows(t), [0.0, 0.0]);
        u.moved(t, (700.0, 450.0), &l);
        assert_eq!(u.arrows(t + ms(500)), [0.0, 0.0], "mover el ratón por la foto no las muestra");
        assert!(u.moved(t + ms(500), (next.0 - 90.0, next.1 + 40.0), &l), "hay que redibujar");
        assert!((u.arrows(t + ms(575))[1] - 0.5).abs() < 0.01, "aparece poco a poco");
        assert_eq!(u.arrows(t + ms(700)), [0.0, 1.0]);
        assert!(!u.moved(t + ms(700), (next.0 - 80.0, next.1 + 40.0), &l), "ya estaba cerca");
        u.moved(t + ms(800), (prev.0 + 80.0, prev.1), &l);
        assert_eq!(u.arrows(t + ms(1000)), [1.0, 0.0]);
        assert!(u.left(t + ms(1000)));
        assert_eq!(u.arrows(t + ms(1200)), [0.0, 0.0]);
        // Si cambia de idea a mitad, no da un salto.
        u.moved(t + ms(2000), next, &l);
        u.moved(t + ms(2075), (700.0, 450.0), &l);
        assert!((u.arrows(t + ms(2075))[1] - 0.5).abs() < 0.01);
    }

    #[test]
    fn strip_follows_the_touchpad_and_stops_at_the_ends() {
        for s in [1.0, 1.5] {
            let mut u = Ui::new(Instant::now());
            let at = |u: &Ui, index| {
                let p = Parts { strip: Some((index, 100)), scroll: u.strip_scroll(index), ..parts() };
                compose((960.0 * s, 700.0 * s), s, &p)
            };
            let x = |l: &Layout, i| l.strip.as_ref().unwrap().thumbs.iter().find(|(k, _)| *k == i).map(|t| t.1.x);
            let start = at(&u, 50);
            // El panel táctil envía muchos pasos muy pequeños.
            for _ in 0..40 {
                assert!(u.scroll_strip(0.5, 50, &at(&u, 50)));
            }
            let moved = at(&u, 50);
            assert_eq!(x(&moved, 52).unwrap(), x(&start, 52).unwrap() - 20.0);
            let strip = moved.strip.clone().unwrap();
            let (first, last) = (strip.thumbs.first().unwrap().1, strip.thumbs.last().unwrap().1);
            assert!(first.x <= 8.0 * s && last.x + last.w >= 952.0 * s, "sin huecos a los lados: {first:?} {last:?}");
            for (by, end) in [(1e6, 99), (-1e6, 0)] {
                assert!(u.scroll_strip(by, 50, &at(&u, 50)));
                assert_eq!(x(&at(&u, 50), end), x(&at(&u, end), end), "mismo sitio que al estar en ella");
                assert!(!u.scroll_strip(by, 50, &at(&u, 50)));
            }
            u.scroll_strip(30.0, 50, &at(&u, 50));
            assert_ne!(u.strip_scroll(50), 0.0);
            assert_eq!(u.strip_scroll(51), 0.0, "al cambiar de foto vuelve a centrarse");
        }
    }

    #[test]
    fn strip_that_fits_does_not_scroll() {
        let mut u = Ui::new(Instant::now());
        let l = compose((960.0, 700.0), 1.0, &Parts { strip: Some((1, 4)), ..parts() });
        assert!(!u.scroll_strip(50.0, 1, &l));
        let none = compose((960.0, 700.0), 1.0, &parts());
        assert!(!u.scroll_strip(50.0, 1, &none));
    }
}
