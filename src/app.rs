//! Estado del visor. No llama a Windows: devuelve efectos que ejecuta la ventana.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::cache::{Cache, Key, wanted};
use crate::decode::{DecodeError, Detail, Picture};
use crate::folder::{Entry, Folder, same_path};
use crate::focus_point::FocusPoint;
use crate::metadata::Info;
use crate::shell::{Action, RecycleError};
use crate::store::{Shared, Store};
use crate::text;
use crate::view::View;
use crate::worker::Done;

const CACHE_BYTES: usize = 64 << 20;
/// Ventanas que se abren de una vez como mucho. Es también el límite del Explorador.
const MAX_WINDOWS: usize = 15;
/// Las fotos mayores no se conservan completas al dejarlas (unos 240 MB).
const KEEP_PIXELS: u64 = 60_000_000;
const ZOOM_TIME: Duration = Duration::from_millis(120);
pub const UNDO_TIME: Duration = Duration::from_secs(6);
const NOTICE_TIME: Duration = Duration::from_secs(4);
/// Cuánto se ve cada foto de la presentación.
const SLIDE_TIME: Duration = Duration::from_secs(5);
const BUTTON_FACTOR: f32 = 1.25;

/// Posición en píxeles de la ventana.
pub type Point = (f32, f32);

pub enum Command {
    Next,
    Prev,
    Open(PathBuf),
    /// Abre fotos elegidas en esta ventana, sin reemplazar la que ya se ve.
    OpenAll(Vec<PathBuf>),
    /// Otra ventana pudo cambiar favoritas o giros.
    Adopt(Shared),
    /// Resultado de `Effect::List`.
    Listed(PathBuf, io::Result<Folder>),
    /// Vuelve a leer la carpeta por si cambió.
    Recheck,
    /// Resultado de `Effect::Refresh`.
    Refreshed(Folder),
    /// La foto en la nube lleva 500 ms en pantalla.
    CloudReady(PathBuf),
    Resized(Point),
    /// Multiplica el zoom sin mover el punto bajo el cursor.
    ZoomBy(f32, Point),
    ZoomIn,
    ZoomOut,
    ZoomTo(f32),
    Fit,
    ToggleZoom(Point),
    Pan(Point),
    Fullscreen,
    /// Muestra u oculta el panel de información.
    ToggleInfo,
    /// Gira la vista 90° en sentido horario. No cambia el archivo.
    Rotate,
    Favorite,
    /// Muestra solo las favoritas de la carpeta, o vuelve a mostrar todas.
    ToggleFavorites(Instant),
    /// Resalta las zonas enfocadas, o deja de hacerlo.
    ToggleFocus(Instant),
    /// Empieza la presentación a pantalla completa, o la termina.
    Slideshow(Instant),
    /// Venció el plazo de `Effect::WaitSlide`.
    NextSlide,
    /// Ordena la carpeta por fecha, o de nuevo por nombre.
    ToggleOrder(Instant),
    ToggleLanguage(Instant),
    /// Marca las luces quemadas y las sombras sin detalle, o deja de hacerlo.
    ToggleClipping(Instant),
    /// Copia las favoritas de la carpeta a otra que elige el usuario.
    CopyFavorites(Instant),
    /// Quita la foto visible. Irá a la Papelera si no se deshace.
    Delete(Instant),
    Undo,
    /// Resultado de `Effect::Recycle`.
    Recycled(PathBuf, Result<(), RecycleError>, Instant),
    /// Venció el plazo de `Effect::WaitNotice`.
    Expire(Instant),
    /// Muestra un aviso breve.
    Notify(&'static str, Instant),
    /// Acción de Windows sobre la foto visible.
    Do(Action),
    /// Muestra u oculta la tira de miniaturas.
    ToggleStrip,
    /// Va a una foto por su posición en la carpeta.
    GoTo(usize),
    /// Primera y última foto de la carpeta.
    First,
    Last,
    /// Sale de pantalla completa o cierra.
    Escape,
    Close,
}

#[derive(Debug, PartialEq)]
pub enum Effect {
    /// Va antes de redibujar.
    Language(text::Language),
    SetWanted(Vec<Key>),
    List(PathBuf),
    Refresh,
    WaitCloud(PathBuf),
    Redraw,
    /// Cambiaron los ajustes: hay que guardarlos.
    Save,
    /// Hay que leer los datos de esta foto. Responde con `on_info`.
    /// Con el histograma, si va a verse.
    Inspect(PathBuf, Arc<Picture>, bool),
    /// Hay que llamar a `tick` en cada fotograma.
    Animate,
    SetFullscreen(bool),
    /// Mover el archivo a la Papelera. Responde con `Recycled`.
    Recycle(PathBuf),
    /// Llamar a `Expire` cuando pase este tiempo. Reemplaza al anterior.
    WaitNotice(Duration),
    /// Mandar `NextSlide` cuando pase este tiempo. Reemplaza al anterior.
    WaitSlide(Duration),
    /// Abrir este archivo en otra ventana.
    Launch(PathBuf),
    /// Impedir o permitir que se apague la pantalla.
    KeepAwake(bool),
    /// Preguntar una carpeta y copiar allí estas fotos.
    CopyTo(Vec<PathBuf>),
    /// Acción, foto y cuartos de vuelta.
    Do(Action, PathBuf, u8),
    Quit,
}

pub enum Canvas {
    Empty,
    Loading,
    Photo(Arc<Picture>),
    Message(&'static str),
}

struct Zooming {
    from: View,
    to: f32,
    cursor: Point,
    start: Option<Instant>,
}

pub struct App {
    pub folder: Option<Folder>,
    pub canvas: Canvas,
    pub view: View,
    pub fullscreen: bool,
    pub store: Store,
    /// El panel de información está abierto.
    pub panel: bool,
    /// La tira de miniaturas está fijada.
    pub strip: bool,
    /// Solo se recorren las favoritas.
    pub filtered: bool,
    /// Se marcan las luces quemadas y las sombras sin detalle.
    pub clipping: bool,
    /// Se resaltan las zonas enfocadas.
    pub focus: bool,
    /// Presentación en marcha, y si ya se estaba a pantalla completa al empezarla.
    slides: Option<bool>,
    /// Últimos datos recibidos, que pueden ser de una foto anterior.
    info: Option<(PathBuf, Info)>,
    /// Foto cuyos datos ya se pidieron.
    asked: Option<(PathBuf, bool)>,
    win: Point,
    zooming: Option<Zooming>,
    /// Zoom y parte de la foto que se llevan a la siguiente.
    carried: Option<(f32, Point)>,
    /// Última foto que se dejó ampliada: se conserva completa para volver a ella al instante.
    last: Option<PathBuf>,
    /// Clave de la foto que está en el lienzo.
    shown: Option<Key>,
    fit: Detail,
    cache: Cache,
    /// El archivo visible cambió: lo que se ve es de antes.
    stale: bool,
    /// Archivo abierto a mano mientras llega la lista de su carpeta.
    opening: Option<PathBuf>,
    /// Foto en la nube cuya descarga ya se aceptó.
    accepted: Option<PathBuf>,
    /// Foto eliminada que aún se puede recuperar, y cuándo se eliminó.
    pending: Option<(Entry, Instant)>,
    /// Fotos que Windows está moviendo a la Papelera.
    recycling: Vec<Entry>,
    /// Aviso y hasta cuándo se muestra.
    notice: Option<(&'static str, Instant)>,
}

impl App {
    /// `fit` es el tamaño de la pantalla: así cambiar la ventana no obliga a decodificar de nuevo.
    pub fn new(fit: Detail) -> App {
        App {
            folder: None,
            canvas: Canvas::Empty,
            view: View::fitted((1, 1), (1.0, 1.0)),
            fullscreen: false,
            store: Store::default(),
            panel: false,
            strip: false,
            filtered: false,
            clipping: false,
            focus: false,
            slides: None,
            info: None,
            asked: None,
            win: (1.0, 1.0),
            zooming: None,
            carried: None,
            last: None,
            shown: None,
            fit,
            cache: Cache::new(CACHE_BYTES),
            stale: false,
            opening: None,
            accepted: None,
            pending: None,
            recycling: Vec::new(),
            notice: None,
        }
    }

    pub fn current_path(&self) -> Option<&std::path::Path> {
        self.opening.as_deref().or_else(|| Some(self.folder.as_ref()?.current()?.path.as_path()))
    }

    /// La foto `delta` posiciones más allá está lista para mostrarse al instante.
    pub fn is_ready(&self, delta: isize) -> bool {
        self.neighbor(delta).is_some_and(|path| {
            let detail = self.fit_for(&path);
            self.cache.get(&Key { path, detail }).is_some()
        })
    }

    /// No quedan fotos por delante.
    pub fn at_end(&self) -> bool {
        self.folder.as_ref().is_some_and(|f| f.index + 1 >= f.entries.len())
    }

    fn neighbor(&self, delta: isize) -> Option<PathBuf> {
        let f = self.folder.as_ref()?;
        Some(f.entries.get(f.index.checked_add_signed(delta)?)?.path.clone())
    }

    pub fn run(&mut self, cmd: Command) -> Vec<Effect> {
        match cmd {
            Command::Next => self.step(1),
            Command::Prev => self.step(-1),
            Command::First => self.step(isize::MIN),
            Command::Last => self.step(isize::MAX),
            Command::Open(path) => {
                // Si se vuelve a abrir la foto eliminada, es que se quiere conservar.
                self.pending.take_if(|(e, _)| same_path(&e.path, &path));
                self.folder = None;
                self.filtered = false;
                // Sin la lista anterior no se sabría si alguna cambió entretanto.
                self.cache = Cache::new(CACHE_BYTES);
                self.stale = false;
                self.canvas = Canvas::Loading;
                self.shown = None;
                self.zooming = None;
                self.carried = None;
                self.last = None;
                self.asked = None;
                self.info = None;
                self.accepted = Some(path.clone());
                self.opening = Some(path.clone());
                let key = Key { path: path.clone(), detail: self.fit_for(&path) };
                vec![Effect::SetWanted(vec![key]), Effect::List(path), Effect::Redraw]
            }
            Command::Listed(path, result) => {
                if self.opening.as_ref() != Some(&path) {
                    return Vec::new();
                }
                // Si falla, la decodificación ya informa del problema.
                let Ok(mut folder) = result else { return vec![Effect::Redraw] };
                folder.arrange(self.store.by_date());
                // Una carpeta se abre por su primera foto.
                if same_path(&folder.dir, &path) {
                    folder.index = 0;
                }
                self.hide_deleted(&mut folder);
                self.opening = None;
                self.accepted = folder.current().map(|e| e.path.clone());
                let hidden = folder.current().is_none_or(|e| !same_path(&e.path, &path));
                self.folder = Some(folder);
                // Se abrió una carpeta, o la foto se está yendo a la Papelera: se muestra la que toca.
                if hidden {
                    return self.show();
                }
                let mut effects = self.request();
                if matches!(self.canvas, Canvas::Message(_)) {
                    effects.push(Effect::Redraw);
                }
                effects
            }
            Command::Recheck if self.folder.is_some() => vec![Effect::Refresh],
            Command::Recheck => Vec::new(),
            Command::Refreshed(fresh) => self.refreshed(fresh),
            Command::CloudReady(path) => {
                if self.current_path() != Some(&path) {
                    return Vec::new();
                }
                self.accepted = Some(path);
                self.request()
            }
            Command::Resized(win) => {
                self.win = win;
                if let Some(img) = self.photo_size() {
                    self.view.resize(img, win);
                }
                Vec::new()
            }
            Command::ZoomBy(factor, at) => self.zoom_to(self.zoom_target() * factor, at),
            Command::ZoomIn => self.zoom_to(self.zoom_target() * BUTTON_FACTOR, self.middle()),
            Command::ZoomOut => self.zoom_to(self.zoom_target() / BUTTON_FACTOR, self.middle()),
            Command::ZoomTo(zoom) => self.zoom_to(zoom, self.middle()),
            Command::Fit => self.zoom_to(0.0, self.middle()),
            Command::ToggleZoom(at) => self.zoom_to(self.view.toggle_target().unwrap_or(0.0), at),
            Command::Pan(delta) => {
                let Some(img) = self.photo_size() else { return Vec::new() };
                let before = self.view.center;
                self.view.pan(delta, img, self.win);
                if self.view.center == before { Vec::new() } else { vec![Effect::Redraw] }
            }
            Command::Fullscreen if self.playing() => self.end_slides(false),
            Command::Fullscreen => {
                self.fullscreen = !self.fullscreen;
                vec![Effect::SetFullscreen(self.fullscreen)]
            }
            Command::Rotate => {
                let (Some(k), true) = (&self.shown, self.photo_size().is_some()) else { return Vec::new() };
                self.store.rotate(&k.path);
                self.zooming = None;
                self.refit();
                let mut effects = self.request();
                effects.extend([Effect::Redraw, Effect::Save]);
                effects
            }
            Command::Favorite => {
                let (Some(k), true) = (&self.shown, self.photo_size().is_some()) else { return Vec::new() };
                self.store.toggle_favorite(&k.path);
                vec![Effect::Save, Effect::Redraw]
            }
            Command::ToggleFavorites(_) if self.filtered => {
                // Las demás ya no están en la lista: hay que volver a leerla.
                self.filtered = false;
                vec![Effect::Refresh, Effect::Redraw]
            }
            Command::ToggleFavorites(now) => {
                if self.favorites().is_empty() {
                    return self.run(Command::Notify(text::NO_FAVORITES, now));
                }
                let before = self.current_path().map(Path::to_path_buf);
                let Some(f) = self.folder.as_mut() else { return Vec::new() };
                f.hide(|p| !self.store.favorite(p));
                self.filtered = true;
                if self.current_path() != before.as_deref() {
                    return self.show();
                }
                let mut effects = self.request();
                effects.push(Effect::Redraw);
                effects
            }
            Command::Slideshow(now) => {
                if let Some(before) = self.slides {
                    return self.end_slides(before);
                }
                if self.opening.is_some() || self.folder.as_ref().is_none_or(|f| f.entries.is_empty()) {
                    return Vec::new();
                }
                self.slides = Some(self.fullscreen);
                let mut effects = vec![Effect::KeepAwake(true)];
                if !self.fullscreen {
                    self.fullscreen = true;
                    effects.push(Effect::SetFullscreen(true));
                }
                self.zooming = None;
                self.carried = None;
                self.refit();
                effects.extend(self.request());
                effects.extend(self.slide());
                effects.extend(self.run(Command::Notify(text::PLAYING, now)));
                effects
            }
            Command::NextSlide => {
                let (Some(wait), Some(f)) = (self.slide(), &self.folder) else { return Vec::new() };
                // Da la vuelta al llegar al final. No descarga nada de la nube.
                let count = f.entries.len();
                let next = (1..count).map(|i| (f.index + i) % count).find(|i| !f.entries[*i].cloud_only);
                next.map_or_else(|| vec![wait], |i| self.run(Command::GoTo(i)))
            }
            Command::OpenAll(files) => {
                let mut files = files.into_iter().take(MAX_WINDOWS);
                let free = self.opening.is_none() && self.folder.as_ref().is_none_or(|f| f.entries.is_empty());
                let here = if free { files.next() } else { None };
                let mut effects = here.map_or_else(Vec::new, |p| self.run(Command::Open(p)));
                effects.extend(files.map(Effect::Launch));
                effects
            }
            Command::Adopt(shared) => {
                let before = self.turns();
                if !self.store.adopt(shared) {
                    return Vec::new();
                }
                let mut effects = Vec::new();
                if self.turns() != before {
                    self.zooming = None;
                    self.refit();
                    effects = self.request();
                }
                effects.push(Effect::Redraw);
                effects
            }
            Command::ToggleOrder(now) => {
                let by_date = !self.store.by_date();
                self.store.set_by_date(by_date);
                let mut effects = vec![Effect::Save];
                if let Some(f) = self.folder.as_mut() {
                    f.arrange(by_date);
                    // Las vecinas son otras.
                    effects.extend(self.request());
                }
                let text = if by_date { text::SORTED_BY_DATE } else { text::SORTED_BY_NAME };
                effects.extend(self.run(Command::Notify(text, now)));
                effects
            }
            Command::ToggleLanguage(now) => {
                let language = self.store.language().other();
                self.store.set_language(language);
                let mut effects = vec![Effect::Language(language), Effect::Save];
                effects.extend(self.run(Command::Notify(text::LANGUAGE_CHANGED, now)));
                effects
            }
            Command::ToggleFocus(now) => {
                self.focus = !self.focus;
                if self.focus {
                    let known = self.focus_point().is_some();
                    return self.run(Command::Notify(if known { text::FOCUS_POINT } else { text::FOCUS }, now));
                }
                self.notice.take_if(|(t, _)| [text::FOCUS, text::FOCUS_POINT].contains(t));
                vec![Effect::Redraw]
            }
            Command::ToggleClipping(now) => {
                self.clipping = !self.clipping;
                if self.clipping {
                    return self.run(Command::Notify(text::CLIPPING, now));
                }
                self.notice.take_if(|(t, _)| *t == text::CLIPPING);
                vec![Effect::Redraw]
            }
            Command::CopyFavorites(now) => match self.favorites() {
                none if none.is_empty() => self.run(Command::Notify(text::NO_FAVORITES, now)),
                files => vec![Effect::CopyTo(files)],
            },
            Command::Delete(now) => {
                // Solo se elimina lo que se está viendo.
                let current = self.folder.as_ref().and_then(Folder::current);
                let visible = self.photo_size().is_some()
                    && self.shown.as_ref().zip(current).is_some_and(|(k, e)| same_path(&k.path, &e.path));
                let Some(entry) = self.folder.as_mut().filter(|_| visible).and_then(Folder::take) else {
                    return Vec::new();
                };
                let mut effects = self.commit();
                self.pending = Some((entry, now));
                effects.extend(self.show());
                effects.extend(self.wait(now));
                effects
            }
            Command::Undo => {
                let Some((entry, _)) = self.pending.take() else { return Vec::new() };
                let Some(f) = self.folder.as_mut() else { return vec![Effect::Redraw] };
                let Some(i) = f.put_back(entry) else { return vec![Effect::Redraw] };
                f.index = i;
                self.show()
            }
            Command::Recycled(path, result, now) => {
                let Some(i) = self.recycling.iter().position(|e| e.path == path) else { return Vec::new() };
                let entry = self.recycling.remove(i);
                let Err(e) = result else {
                    self.store.forget(&path);
                    return vec![Effect::Save];
                };
                let text = match e {
                    RecycleError::NoRecycleBin => text::NO_BIN,
                    RecycleError::InUse => text::IN_USE,
                    RecycleError::Other => text::NOT_DELETED,
                };
                self.notice = Some((text, now + NOTICE_TIME));
                let back = self.folder.as_mut().and_then(|f| f.put_back(entry));
                let mut effects = match back {
                    // Era la única foto de la carpeta.
                    Some(_) if self.shown.is_none() && matches!(self.canvas, Canvas::Empty) => self.show(),
                    Some(_) => self.request(),
                    None => Vec::new(),
                };
                effects.push(Effect::Redraw);
                effects.extend(self.wait(now));
                effects
            }
            Command::Expire(now) => {
                let mut effects = Vec::new();
                if self.pending.as_ref().is_some_and(|(_, at)| now >= *at + UNDO_TIME) {
                    effects = self.commit();
                    effects.push(Effect::Redraw);
                    // Este aviso esperaba a que se fuera el de deshacer.
                    if let Some((_, until)) = &mut self.notice {
                        *until = now + NOTICE_TIME;
                    }
                } else if self.pending.is_none() && self.notice.take_if(|(_, until)| now >= *until).is_some() {
                    effects.push(Effect::Redraw);
                }
                effects.extend(self.wait(now));
                effects
            }
            Command::Notify(text, now) => {
                self.notice = Some((text, now + NOTICE_TIME));
                let mut effects = vec![Effect::Redraw];
                effects.extend(self.wait(now));
                effects
            }
            Command::Do(action) => match &self.shown {
                Some(k) if self.photo_size().is_some() => vec![Effect::Do(action, k.path.clone(), self.turns())],
                _ => Vec::new(),
            },
            Command::ToggleStrip => {
                self.strip = !self.strip;
                self.store.set_strip_visible(self.strip);
                vec![Effect::Redraw, Effect::Save]
            }
            Command::GoTo(i) => {
                let Some(f) = self.folder.as_mut().filter(|f| i < f.entries.len() && i != f.index) else {
                    return Vec::new();
                };
                let from = std::mem::replace(&mut f.index, i);
                self.leave(from);
                self.show()
            }
            Command::ToggleInfo => {
                self.panel = !self.panel;
                self.store.set_info_visible(self.panel);
                let mut effects = vec![Effect::Redraw, Effect::Save];
                effects.extend(self.inspect());
                effects
            }
            Command::Escape if let Some(before) = self.slides => self.end_slides(before),
            Command::Escape if self.fullscreen => self.run(Command::Fullscreen),
            Command::Escape | Command::Close => {
                let mut effects = self.commit();
                effects.push(Effect::Quit);
                effects
            }
        }
    }

    fn middle(&self) -> Point {
        (self.win.0 / 2.0, self.win.1 / 2.0)
    }

    /// Cuartos de vuelta de la foto visible.
    pub fn turns(&self) -> u8 {
        self.shown.as_ref().map_or(0, |k| self.store.rotation(&k.path))
    }

    /// Tamaño de pantalla en la orientación del archivo: girada, los lados se intercambian.
    fn fit_for(&self, path: &Path) -> Detail {
        match self.fit {
            Detail::Fit { w, h } if self.store.rotation(path) % 2 == 1 => Detail::Fit { w: h, h: w },
            d => d,
        }
    }

    fn refit(&mut self) {
        if let Some(img) = self.photo_size() {
            self.view = View::fitted(img, self.win);
        }
    }

    /// Aviso visible y si ofrece deshacer.
    pub fn notice(&self) -> Option<(&'static str, bool)> {
        match &self.pending {
            Some(_) => Some((text::DELETED, true)),
            None => self.notice.map(|(t, _)| (t, false)),
        }
    }

    /// Ya no se puede deshacer: la foto eliminada va a la Papelera.
    fn commit(&mut self) -> Vec<Effect> {
        let Some((entry, _)) = self.pending.take() else { return Vec::new() };
        let path = entry.path.clone();
        self.recycling.push(entry);
        vec![Effect::Recycle(path)]
    }

    /// Cuánto falta para que cambie el aviso visible.
    fn wait(&self, now: Instant) -> Option<Effect> {
        let until = match (&self.pending, &self.notice) {
            (Some((_, at)), _) => *at + UNDO_TIME,
            (None, Some((_, until))) => *until,
            _ => return None,
        };
        Some(Effect::WaitNotice(until.saturating_duration_since(now)))
    }

    /// Las fotos eliminadas siguen en el disco un momento, pero no se muestran.
    fn hide_deleted(&self, folder: &mut Folder) {
        let gone: Vec<&Path> = self.pending.iter().map(|(e, _)| e).chain(&self.recycling).map(|e| e.path.as_path()).collect();
        if !gone.is_empty() {
            folder.hide(|p| gone.iter().any(|g| same_path(g, p)));
        }
    }

    /// Hay una presentación en marcha.
    pub fn playing(&self) -> bool {
        self.slides.is_some()
    }

    /// Plazo de la foto actual. Mientras carga no corre: empieza cuando se ve.
    fn slide(&self) -> Option<Effect> {
        let settled = match self.canvas {
            Canvas::Photo(_) => true,
            Canvas::Message(m) => m != text::CLOUD,
            _ => false,
        };
        (self.playing() && settled).then_some(Effect::WaitSlide(SLIDE_TIME))
    }

    fn end_slides(&mut self, fullscreen: bool) -> Vec<Effect> {
        self.slides = None;
        self.notice.take_if(|(t, _)| *t == text::PLAYING);
        let mut effects = vec![Effect::KeepAwake(false)];
        if fullscreen != self.fullscreen {
            self.fullscreen = fullscreen;
            effects.push(Effect::SetFullscreen(fullscreen));
        }
        effects.push(Effect::Redraw);
        effects
    }

    pub fn by_date(&self) -> bool {
        self.store.by_date()
    }

    pub fn set_store(&mut self, store: Store) {
        self.panel = store.info_visible();
        self.strip = store.strip_visible();
        self.store = store;
    }

    /// Tamaño original de la foto tal como se ve, ya girada.
    pub fn photo_size(&self) -> Option<(u32, u32)> {
        let Canvas::Photo(p) = &self.canvas else { return None };
        Some(if self.turns() % 2 == 1 { (p.full_h, p.full_w) } else { (p.full_w, p.full_h) })
    }

    /// Zoom al que se dirige la animación, o el actual.
    pub fn zoom_target(&self) -> f32 {
        self.zooming.as_ref().map_or(self.view.zoom, |z| z.to)
    }

    fn zoom_to(&mut self, zoom: f32, cursor: Point) -> Vec<Effect> {
        let Some(img) = self.photo_size() else { return Vec::new() };
        let to = View::clamp_zoom(zoom, img, self.win);
        if to == self.zoom_target() {
            return Vec::new();
        }
        self.zooming = Some(Zooming { from: self.view.clone(), to, cursor, start: None });
        let mut effects = self.request();
        effects.push(Effect::Animate);
        effects
    }

    /// Avanza la animación. Devuelve `true` mientras no termine.
    pub fn tick(&mut self, now: Instant) -> bool {
        let img = self.photo_size();
        let (Some(z), Some(img)) = (self.zooming.as_mut(), img) else {
            self.zooming = None;
            return false;
        };
        let t = now.duration_since(*z.start.get_or_insert(now)).as_secs_f32() / ZOOM_TIME.as_secs_f32();
        let mut view = z.from.clone();
        let zoom = if t >= 1.0 { z.to } else { z.from.zoom * (z.to / z.from.zoom).powf(1.0 - (1.0 - t).powi(3)) };
        view.set_zoom(zoom, z.cursor, img, self.win);
        self.view = view;
        if t >= 1.0 {
            self.zooming = None;
        }
        t < 1.0
    }

    /// Pone una foto en el lienzo. Si es otra versión de la misma, conserva la vista.
    fn place(&mut self, key: Key, pic: Arc<Picture>) {
        let mut same = self.shown.as_ref().is_some_and(|k| k.path == key.path);
        if std::mem::take(&mut self.stale)
            && let Canvas::Photo(old) = &self.canvas
        {
            same &= (old.full_w, old.full_h) == (pic.full_w, pic.full_h);
        }
        self.shown = Some(key);
        self.canvas = Canvas::Photo(pic);
        if !same {
            self.zooming = None;
            self.refit();
            if let (Some((zoom, part)), Some(img)) = (self.carried.take(), self.photo_size()) {
                self.view = View::carried(zoom, part, img, self.win);
            }
        }
        // La versión completa puede estar guardada de antes.
        let full = self.shown.as_ref().filter(|k| k.detail != Detail::Full && self.needs_full());
        let full = full.map(|k| Key { path: k.path.clone(), detail: Detail::Full });
        if let Some((k, p)) = full.and_then(|k| self.cache.get(&k).map(|p| (k, p))) {
            self.shown = Some(k);
            self.canvas = Canvas::Photo(p);
        }
    }

    /// Recuerda el zoom de la foto que se deja. Si aún estaba cargando, vale el de la anterior.
    fn carry(&mut self) {
        let (Some(img), Some(k)) = (self.photo_size(), &self.shown) else { return };
        let zoom = self.zoom_target();
        let zoomed = zoom > View::fit_zoom(img, self.win);
        let c = self.view.center;
        self.last = (zoomed && img.0 as u64 * img.1 as u64 <= KEEP_PIXELS).then(|| k.path.clone());
        self.carried = zoomed.then_some((zoom, (c.0 / img.0 as f32, c.1 / img.1 as f32)));
    }

    /// El zoom necesita más píxeles de los cargados, o ya se está mostrando la foto completa.
    fn needs_full(&self) -> bool {
        let (Canvas::Photo(p), Some(k), Some(img)) = (&self.canvas, &self.shown, self.photo_size()) else {
            return false;
        };
        // Recién girada, ya viene en camino la versión a la medida de la pantalla.
        let coming = k.detail != self.fit_for(&k.path) && self.zoom_target() <= View::fit_zoom(img, self.win);
        k.detail == Detail::Full
            || !coming && (p.w < p.full_w && self.zoom_target().min(1.0) * p.full_w as f32 > p.w as f32 + 1.0)
    }

    fn step(&mut self, delta: isize) -> Vec<Effect> {
        let Some(f) = self.folder.as_mut() else { return Vec::new() };
        let from = f.index;
        if !f.step(delta) {
            return Vec::new();
        }
        self.leave(from);
        self.show()
    }

    /// Favoritas de la carpeta actual, en orden.
    fn favorites(&self) -> Vec<PathBuf> {
        let entries = self.folder.iter().flat_map(|f| &f.entries);
        entries.filter(|e| self.store.favorite(&e.path)).map(|e| e.path.clone()).collect()
    }

    /// Al ver solo favoritas, la foto a la que se le quitó la estrella sale de la lista cuando se pasa a otra.
    fn leave(&mut self, from: usize) {
        let Some(f) = self.folder.as_mut().filter(|_| self.filtered) else { return };
        if f.entries.get(from).is_some_and(|e| !self.store.favorite(&e.path)) {
            f.entries.remove(from);
            if from < f.index {
                f.index -= 1;
            }
        }
    }

    fn refreshed(&mut self, mut fresh: Folder) -> Vec<Effect> {
        // El orden pudo cambiar mientras se leía.
        fresh.arrange(self.store.by_date());
        self.hide_deleted(&mut fresh);
        // Un archivo recién abierto tiene su propia lista en camino.
        let Some(old) = self.folder.as_ref() else { return Vec::new() };
        if !same_path(&old.dir, &fresh.dir) {
            return Vec::new();
        }
        if self.filtered {
            self.filtered = fresh.entries.iter().any(|e| self.store.favorite(&e.path));
        }
        if self.filtered {
            let visible = old.current().map(|e| e.path.as_path());
            fresh.hide(|p| !self.store.favorite(p) && !visible.is_some_and(|v| same_path(v, p)));
        }
        // Fotos editadas o reemplazadas desde la última lectura.
        let known: std::collections::HashMap<&Path, (u64, u64)> =
            old.entries.iter().map(|e| (e.path.as_path(), (e.size, e.modified))).collect();
        let changed = |e: &&Entry| known.get(e.path.as_path()).is_some_and(|k| *k != (e.size, e.modified));
        let changed: Vec<PathBuf> = fresh.entries.iter().filter(changed).map(|e| e.path.clone()).collect();
        changed.iter().for_each(|p| self.cache.remove(p));
        let before = old.current().map(|e| e.path.clone());
        let edited = before.as_ref().is_some_and(|p| changed.contains(p));
        let index = before.as_ref().and_then(|p| fresh.entries.iter().position(|e| same_path(&e.path, p)));
        let same = index.is_some();
        let fallback = fresh.index;
        let listed = old.entries != fresh.entries;
        self.folder = Some(Folder { index: index.unwrap_or(fallback), ..fresh });
        let message = matches!(self.canvas, Canvas::Message(_));
        if !same || edited && message {
            return self.show();
        }
        if edited {
            self.stale = true;
            self.asked = None;
        }
        let mut effects = if message { Vec::new() } else { self.request() };
        // El contador, la tira y el título dependen de la lista.
        if message || listed {
            effects.push(Effect::Redraw);
        }
        effects
    }

    /// Muestra la foto actual, o el estado de espera si aún no está lista.
    fn show(&mut self) -> Vec<Effect> {
        self.carry();
        self.stale = false;
        self.accepted = None;
        let Some(entry) = self.folder.as_ref().and_then(|f| f.current()) else {
            self.canvas = Canvas::Empty;
            self.shown = None;
            let mut effects = vec![Effect::SetWanted(Vec::new()), Effect::Redraw];
            if let Some(before) = self.slides {
                effects.extend(self.end_slides(before));
            }
            return effects;
        };
        let key = Key { path: entry.path.clone(), detail: self.fit_for(&entry.path) };
        let cloud = entry.cloud_only;
        let mut effects = Vec::new();
        self.shown = None;
        self.zooming = None;
        self.canvas = match self.cache.get(&key) {
            Some(p) => {
                self.place(key, p);
                effects.extend(self.request());
                effects.push(Effect::Redraw);
                effects.extend(self.inspect());
                effects.extend(self.slide());
                return effects;
            }
            None if cloud => {
                effects.push(Effect::WaitCloud(key.path));
                Canvas::Message(text::CLOUD)
            }
            None => Canvas::Loading,
        };
        effects.extend(self.request());
        effects.push(Effect::Redraw);
        effects
    }

    fn wanted(&self) -> Vec<Key> {
        let mut keys = self.needed();
        let zoomed = self.carried.is_some() || self.needs_full();
        keys.extend(self.last.iter().filter(|_| zoomed).map(|p| Key { path: p.clone(), detail: Detail::Full }));
        keys
    }

    fn needed(&self) -> Vec<Key> {
        match (&self.opening, &self.folder) {
            (Some(p), _) => {
                let mut keys = vec![Key { path: p.clone(), detail: self.fit_for(p) }];
                if self.needs_full() {
                    keys.push(Key { path: p.clone(), detail: Detail::Full });
                }
                keys
            }
            (None, Some(f)) => wanted(&f.entries, f.index, |p| self.fit_for(p), self.needs_full()),
            _ => Vec::new(),
        }
    }

    /// Pide lo que falta por decodificar.
    fn request(&mut self) -> Vec<Effect> {
        let waiting = self.folder.as_ref().and_then(|f| f.current()).filter(|e| e.cloud_only);
        let waiting = waiting.map(|e| e.path.clone()).filter(|p| self.accepted.as_ref() != Some(p));
        // La última completa se conserva, pero no se vuelve a pedir.
        self.cache.trim(&self.wanted());
        let mut keys = self.needed();
        keys.retain(|k| Some(&k.path) != waiting.as_ref() && self.cache.get(k).is_none());
        vec![Effect::SetWanted(keys)]
    }

    /// Pide los datos de la foto visible: siempre los de la cabecera, y el histograma si se ve.
    fn inspect(&mut self) -> Option<Effect> {
        let (Canvas::Photo(p), Some(k)) = (&self.canvas, &self.shown) else { return None };
        if self.asked.as_ref().is_some_and(|(p, full)| *p == k.path && (*full || !self.panel)) {
            return None;
        }
        self.asked = Some((k.path.clone(), self.panel));
        Some(Effect::Inspect(k.path.clone(), p.clone(), self.panel))
    }

    pub fn on_info(&mut self, path: PathBuf, info: Info) -> Vec<Effect> {
        if self.asked.as_ref().map(|a| &a.0) != Some(&path) {
            return Vec::new();
        }
        self.info = Some((path, info));
        if self.info().is_some() { vec![Effect::Redraw] } else { Vec::new() }
    }

    /// Los últimos datos, aunque sean de otra foto: dan el tamaño del panel mientras llegan los nuevos.
    pub fn last_info(&self) -> Option<&Info> {
        self.info.as_ref().map(|(_, i)| i)
    }

    /// Datos de la foto visible, si ya llegaron.
    pub fn info(&self) -> Option<&Info> {
        let shown = &self.shown.as_ref()?.path;
        self.info.as_ref().filter(|(p, _)| p == shown).map(|(_, i)| i)
    }

    /// Dónde enfocó la cámara, si hay que mostrarlo.
    pub fn focus_point(&self) -> Option<&FocusPoint> {
        self.info().filter(|_| self.focus)?.focus.as_ref()
    }

    pub fn on_done(&mut self, done: Done) -> Vec<Effect> {
        let current = self.current_path().is_some_and(|p| same_path(p, &done.key.path));
        match done.result {
            Ok(pic) => {
                let keys = self.wanted();
                self.cache.insert(done.key.clone(), pic.clone(), &keys);
                if !current {
                    return Vec::new();
                }
                // Ya se descargó: la próxima vez no hay que esperar.
                if let Some(f) = self.folder.as_mut()
                    && let Some(e) = f.entries.get_mut(f.index)
                {
                    e.cloud_only = false;
                }
                let full_shown = self.shown.as_ref().is_some_and(|k| k.detail == Detail::Full);
                // Medida de antes de girar la foto.
                let outdated = self.shown.is_some() && done.key.detail != self.fit_for(&done.key.path);
                if done.key.detail != Detail::Full && (full_shown && !self.stale || outdated) {
                    return Vec::new();
                }
                self.place(done.key, pic);
                // Con el zoom que trae de la anterior pueden faltarle píxeles.
                let blurry = self.shown.as_ref().is_some_and(|k| k.detail != Detail::Full) && self.needs_full();
                let mut effects = if blurry { self.request() } else { Vec::new() };
                effects.push(Effect::Redraw);
                effects.extend(self.inspect());
                effects.extend(self.slide());
                effects
            }
            // Si la foto ya se ve, un fallo al cargar la versión completa no la quita.
            Err(_) if !current || self.shown.is_some() => Vec::new(),
            Err(e) => {
                self.canvas = Canvas::Message(match e {
                    DecodeError::Missing => text::MISSING,
                    DecodeError::Unsupported => text::UNSUPPORTED,
                    DecodeError::Corrupt => text::CORRUPT,
                });
                // Al abrir una carpeta esto falla siempre: se espera a saber qué contiene.
                let mut effects = if self.opening.is_some() { Vec::new() } else { vec![Effect::Redraw] };
                if e == DecodeError::Missing && self.folder.is_some() {
                    effects.push(Effect::Refresh);
                }
                effects.extend(self.slide());
                effects
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::ColorSource;
    use crate::folder::Entry;
    use std::path::Path;

    const FIT: Detail = Detail::Fit { w: 1920, h: 1200 };

    fn path(i: usize) -> PathBuf {
        format!("C:\\f\\{i}.jpg").into()
    }
    fn key(i: usize) -> Key {
        Key { path: path(i), detail: FIT }
    }
    fn folder(ids: std::ops::Range<usize>, current: usize, cloud: &[usize]) -> Folder {
        let e = ids.map(|i| Entry { path: path(i), size: 1, modified: 0, cloud_only: cloud.contains(&i) }).collect();
        Folder::from_entries(e, &path(current))
    }
    fn pic(w: u32) -> Arc<Picture> {
        let bgra = vec![0; 4];
        Arc::new(Picture { w, h: 1, bgra, full_w: w, full_h: 1, color: ColorSource::Srgb, reduced: false })
    }
    /// La anchura identifica la foto.
    fn done(i: usize) -> Done {
        Done { key: key(i), result: Ok(pic(i as u32)) }
    }
    fn shown(a: &App) -> Option<usize> {
        if let Canvas::Photo(p) = &a.canvas { Some(p.w as usize) } else { None }
    }
    fn message(a: &App) -> Option<&'static str> {
        if let Canvas::Message(m) = a.canvas { Some(m) } else { None }
    }
    fn wants(e: &[Effect]) -> Vec<Key> {
        e.iter().find_map(|e| if let Effect::SetWanted(k) = e { Some(k.clone()) } else { None }).unwrap_or_default()
    }
    fn app(current: usize, cloud: &[usize]) -> App {
        let mut a = App::new(FIT);
        a.run(Command::Open(path(current)));
        a.on_done(done(current));
        a.run(Command::Listed(path(current), Ok(folder(0..9, current, cloud))));
        a
    }

    #[test]
    fn open_requests_photo_before_listing_folder() {
        let mut a = App::new(FIT);
        assert!(matches!(a.canvas, Canvas::Empty));
        let e = a.run(Command::Open(path(3)));
        assert_eq!(wants(&e), [key(3)]);
        assert!(e.contains(&Effect::List(path(3))));
        assert!(a.on_done(done(3)).contains(&Effect::Redraw));
        assert_eq!(shown(&a), Some(3));
        let e = a.run(Command::Listed(path(3), Ok(folder(0..9, 3, &[]))));
        assert_eq!(wants(&e), [key(4), key(2), key(5)]);
        assert_eq!(shown(&a), Some(3));
    }

    #[test]
    fn listing_of_a_previous_open_is_ignored() {
        let mut a = App::new(FIT);
        a.run(Command::Open(path(3)));
        a.run(Command::Open("D:\\otra\\7.jpg".into()));
        a.run(Command::Listed(path(3), Ok(folder(0..9, 3, &[]))));
        assert_eq!(a.current_path(), Some(Path::new("D:\\otra\\7.jpg")));
    }

    #[test]
    fn stale_done_is_not_shown() {
        let mut a = app(3, &[]);
        a.run(Command::Next);
        a.run(Command::Next);
        a.on_done(done(4));
        assert_eq!(shown(&a), None);
        a.on_done(done(5));
        assert_eq!(shown(&a), Some(5));
    }

    #[test]
    fn cached_photo_shows_immediately() {
        let mut a = app(3, &[]);
        assert!(!a.on_done(done(4)).contains(&Effect::Redraw));
        assert_eq!(shown(&a), Some(3));
        let e = a.run(Command::Next);
        assert_eq!(shown(&a), Some(4));
        assert!(e.contains(&Effect::Redraw));
        assert!(!wants(&e).contains(&key(4)));
    }

    #[test]
    fn ends_do_nothing() {
        let mut a = app(0, &[]);
        assert_eq!(a.run(Command::Prev), []);
        assert_eq!(shown(&a), Some(0));
    }

    #[test]
    fn cloud_photo_waits_until_the_user_stops() {
        let mut a = app(3, &[4]);
        let e = a.run(Command::Next);
        assert!(e.contains(&Effect::WaitCloud(path(4))));
        assert!(!wants(&e).contains(&key(4)));
        assert_eq!(message(&a), Some(text::CLOUD));
        // Un aviso de una foto que ya se pasó no descarga nada.
        assert_eq!(a.run(Command::CloudReady(path(2))), []);
        let e = a.run(Command::CloudReady(path(4)));
        assert_eq!(wants(&e)[0], key(4));
        a.on_done(done(4));
        assert_eq!(shown(&a), Some(4));
        assert!(!a.folder.as_ref().unwrap().current().unwrap().cloud_only);
    }

    #[test]
    fn opening_a_cloud_photo_directly_requests_it() {
        let mut a = App::new(FIT);
        assert_eq!(wants(&a.run(Command::Open(path(4)))), [key(4)]);
        let e = a.run(Command::Listed(path(4), Ok(folder(0..9, 4, &[4]))));
        assert_eq!(wants(&e)[0], key(4));
        assert!(!e.contains(&Effect::WaitCloud(path(4))));
    }

    #[test]
    fn error_shows_message_and_navigation_continues() {
        let mut a = app(3, &[]);
        a.run(Command::Next);
        a.on_done(Done { key: key(4), result: Err(DecodeError::Corrupt) });
        assert_eq!(message(&a), Some(text::CORRUPT));
        a.run(Command::Next);
        a.on_done(done(5));
        assert_eq!(shown(&a), Some(5));
    }

    #[test]
    fn prefetch_error_is_silent() {
        let mut a = app(3, &[]);
        assert_eq!(a.on_done(Done { key: key(4), result: Err(DecodeError::Corrupt) }), []);
        assert_eq!(shown(&a), Some(3));
    }

    #[test]
    fn missing_photo_refreshes_folder_once() {
        let mut a = app(3, &[]);
        a.run(Command::Next);
        let missing = || Done { key: key(4), result: Err(DecodeError::Missing) };
        assert!(a.on_done(missing()).contains(&Effect::Refresh));
        // Sigue en la lista: se queda el mensaje, sin repetir en bucle.
        let e = a.run(Command::Refreshed(folder(0..9, 4, &[])));
        assert!(!wants(&e).contains(&key(4)));
        assert_eq!(message(&a), Some(text::MISSING));
        // Ya no está: pasa a la vecina que eligió la carpeta.
        let e = a.run(Command::Refreshed(folder(5..9, 5, &[])));
        assert_eq!(wants(&e)[0], key(5));
    }

    #[test]
    fn refresh_keeps_where_the_user_is_now() {
        let mut a = app(3, &[]);
        assert_eq!(a.run(Command::Recheck), [Effect::Refresh]);
        a.on_done(done(4));
        a.run(Command::Next);
        // El resultado se calculó cuando la actual era la 3.
        a.run(Command::Refreshed(folder(2..9, 3, &[])));
        assert_eq!(a.current_path(), Some(path(4).as_path()));
        assert_eq!(shown(&a), Some(4));
    }

    #[test]
    fn emptied_folder_shows_empty_canvas() {
        let mut a = app(3, &[]);
        a.run(Command::Refreshed(folder(0..0, 0, &[])));
        assert!(matches!(a.canvas, Canvas::Empty));
        assert_eq!(a.run(Command::Next), []);
    }

    const WIN: Point = (1500.0, 1000.0);
    const MID: Point = (750.0, 500.0);

    fn photo(full: u32, loaded: u32) -> Arc<Picture> {
        let (w, h) = (loaded, loaded * 2 / 3);
        let bgra = vec![0; 4];
        Arc::new(Picture { w, h, bgra, full_w: full, full_h: full * 2 / 3, color: ColorSource::Srgb, reduced: false })
    }
    fn full_key(i: usize) -> Key {
        Key { path: path(i), detail: Detail::Full }
    }
    /// Foto 3 de 6000x4000 cargada a 1500 px, ajustada a la ventana.
    fn zoomable() -> App {
        let mut a = App::new(FIT);
        a.run(Command::Resized(WIN));
        a.run(Command::Open(path(3)));
        a.on_done(Done { key: key(3), result: Ok(photo(6000, 1500)) });
        a.run(Command::Listed(path(3), Ok(folder(0..9, 3, &[]))));
        a
    }
    /// Termina la animación en curso.
    fn settle(a: &mut App) {
        let t = Instant::now();
        assert!(a.tick(t), "debía estar animando");
        assert!(!a.tick(t + Duration::from_millis(120)));
    }

    #[test]
    fn photo_starts_fitted() {
        let a = zoomable();
        assert_eq!((a.view.zoom, a.view.fit), (0.25, true));
    }

    #[test]
    fn zoom_animates_for_120_ms() {
        let mut a = zoomable();
        assert!(a.run(Command::ToggleZoom(MID)).contains(&Effect::Animate));
        let t = Instant::now();
        assert!(a.tick(t));
        assert_eq!(a.view.zoom, 0.25);
        assert!(a.tick(t + Duration::from_millis(60)));
        assert!(a.view.zoom > 0.25 && a.view.zoom < 1.0);
        assert!(!a.tick(t + Duration::from_millis(120)));
        assert_eq!(a.view.zoom, 1.0);
        assert!(!a.tick(t + Duration::from_millis(200)));
    }

    #[test]
    fn quick_wheel_turns_add_up() {
        let mut a = zoomable();
        for _ in 0..3 {
            a.run(Command::ZoomBy(2.0, MID));
        }
        settle(&mut a);
        assert_eq!(a.view.zoom, 2.0);
    }

    #[test]
    fn zoom_commands() {
        let mut a = zoomable();
        a.run(Command::ZoomTo(2.0));
        settle(&mut a);
        assert_eq!(a.view.zoom, 2.0);
        a.run(Command::ZoomIn);
        settle(&mut a);
        assert_eq!(a.view.zoom, 2.5);
        a.run(Command::ZoomOut);
        settle(&mut a);
        assert!((a.view.zoom - 2.0).abs() < 1e-5);
        a.run(Command::Fit);
        settle(&mut a);
        assert!(a.view.fit);
        assert_eq!(a.run(Command::Fit), []);
    }

    #[test]
    fn zooming_past_loaded_pixels_requests_full_size() {
        let mut a = zoomable();
        let e = a.run(Command::ZoomTo(1.0));
        assert_eq!(wants(&e)[0], full_key(3));
        settle(&mut a);
        let view = a.view.clone();
        a.on_done(Done { key: full_key(3), result: Ok(photo(6000, 6000)) });
        assert_eq!(shown(&a), Some(6000));
        assert_eq!(a.view, view, "la vista no salta al llegar la foto completa");
        // Una versión pequeña que llega tarde no sustituye a la completa.
        a.on_done(Done { key: key(3), result: Ok(photo(6000, 1500)) });
        assert_eq!(shown(&a), Some(6000));
    }

    #[test]
    fn full_size_error_keeps_the_photo() {
        let mut a = zoomable();
        a.run(Command::ZoomTo(1.0));
        a.on_done(Done { key: full_key(3), result: Err(DecodeError::Corrupt) });
        assert_eq!(shown(&a), Some(1500));
    }

    #[test]
    fn photo_already_complete_does_not_request_full_size() {
        let mut a = App::new(FIT);
        a.run(Command::Resized(WIN));
        a.run(Command::Open(path(3)));
        a.on_done(Done { key: key(3), result: Ok(photo(900, 900)) });
        assert!(!wants(&a.run(Command::ZoomTo(4.0))).contains(&full_key(3)));
    }

    /// Foto 3 al 100 %, movida y con todos sus píxeles.
    fn zoomed() -> App {
        let mut a = zoomable();
        a.run(Command::ZoomTo(1.0));
        settle(&mut a);
        a.run(Command::Pan((700.0, -300.0)));
        a.on_done(Done { key: full_key(3), result: Ok(photo(6000, 6000)) });
        a
    }

    #[test]
    fn zoom_and_position_carry_over_to_compare_photos() {
        let mut a = zoomed();
        let view = a.view.clone();
        a.on_done(Done { key: key(4), result: Ok(photo(6000, 1500)) });
        let e = a.run(Command::Next);
        assert_eq!(a.view, view);
        assert_eq!(wants(&e)[0], full_key(4), "hacen falta todos sus píxeles");
        a.on_done(Done { key: full_key(4), result: Ok(photo(6000, 6000)) });
        assert_eq!((shown(&a), &a.view), (Some(6000), &view));
        // Volver a la anterior es inmediato y nítido.
        a.run(Command::Prev);
        assert_eq!((shown(&a), a.current_path(), &a.view), (Some(6000), Some(path(3).as_path()), &view));
    }

    #[test]
    fn zoom_carries_over_while_the_photo_loads() {
        let mut a = zoomed();
        let view = a.view.clone();
        a.run(Command::Next);
        a.run(Command::Next);
        assert!(matches!(a.canvas, Canvas::Loading));
        let e = a.on_done(Done { key: key(5), result: Ok(photo(6000, 1500)) });
        assert_eq!((&a.view, wants(&e).first()), (&view, Some(&full_key(5))));
    }

    #[test]
    fn zoom_carries_over_to_other_sizes() {
        let mut a = zoomed();
        let part = a.view.center.0 / 6000.0;
        a.on_done(Done { key: key(4), result: Ok(photo(3000, 1500)) });
        a.run(Command::Next);
        assert_eq!(a.view.zoom, 1.0);
        assert!((a.view.center.0 / 3000.0 - part).abs() < 0.01, "la misma parte de la foto");
        // Cabe entera: no hay nada que ampliar.
        a.on_done(Done { key: key(5), result: Ok(photo(900, 900)) });
        a.run(Command::Next);
        assert!(a.view.fit);
    }

    #[test]
    fn fitted_photos_stay_fitted_and_free_full_size() {
        let mut a = zoomed();
        a.run(Command::Fit);
        settle(&mut a);
        a.on_done(Done { key: key(4), result: Ok(photo(3000, 1500)) });
        a.run(Command::Next);
        assert_eq!((a.view.zoom, a.view.fit), (0.5, true));
        assert!(a.cache.get(&full_key(3)).is_none());
        a.run(Command::Prev);
        assert_eq!((shown(&a), a.view.zoom), (Some(1500), 0.25));
    }

    #[test]
    fn only_the_last_full_size_photo_is_kept() {
        let mut a = zoomed();
        for i in [4, 5] {
            a.on_done(Done { key: key(i), result: Ok(photo(6000, 1500)) });
            a.run(Command::Next);
            a.on_done(Done { key: full_key(i), result: Ok(photo(6000, 6000)) });
        }
        let kept = [3, 4, 5].map(|i| a.cache.get(&full_key(i)).is_some());
        assert_eq!(kept, [false, true, true]);
    }

    #[test]
    fn opening_another_photo_starts_fitted() {
        let mut a = zoomed();
        a.run(Command::Open(path(7)));
        a.on_done(Done { key: key(7), result: Ok(photo(6000, 1500)) });
        assert!(a.view.fit);
    }

    #[test]
    fn navigating_stops_the_zoom_animation() {
        let mut a = zoomable();
        a.on_done(Done { key: key(4), result: Ok(photo(3000, 1500)) });
        a.run(Command::ZoomTo(1.0));
        a.run(Command::Next);
        assert!(!a.tick(Instant::now()));
        assert_eq!(a.view.zoom, 1.0, "el zoom al que iba");
    }

    #[test]
    fn zoom_without_photo_does_nothing() {
        let mut a = App::new(FIT);
        for c in [Command::ZoomIn, Command::ZoomTo(1.0), Command::ToggleZoom(MID), Command::Pan(MID), Command::Fit] {
            assert_eq!(a.run(c), []);
        }
    }

    #[test]
    fn pan_moves_only_when_zoomed() {
        let mut a = zoomable();
        assert_eq!(a.run(Command::Pan((10.0, 0.0))), []);
        a.run(Command::ZoomTo(1.0));
        settle(&mut a);
        let x = a.view.center.0;
        assert_eq!(a.run(Command::Pan((10.0, 0.0))), [Effect::Redraw]);
        assert_eq!(a.view.center.0, x - 10.0);
    }

    #[test]
    fn resize_refits() {
        let mut a = zoomable();
        a.run(Command::Resized((3000.0, 2000.0)));
        assert_eq!(a.view.zoom, 0.5);
    }

    #[test]
    fn escape_leaves_fullscreen_before_closing() {
        let mut a = zoomable();
        assert_eq!(a.run(Command::Fullscreen), [Effect::SetFullscreen(true)]);
        assert!(a.fullscreen);
        assert_eq!(a.run(Command::Escape), [Effect::SetFullscreen(false)]);
        assert_eq!(a.run(Command::Escape), [Effect::Quit]);
    }

    fn info() -> Info {
        crate::metadata::inspect(std::path::Path::new(""), &pic(1), true)
    }
    fn inspected(e: &[Effect]) -> Option<PathBuf> {
        e.iter().find_map(|x| if let Effect::Inspect(p, ..) = x { Some(p.clone()) } else { None })
    }
    /// Si lo pedido incluye el histograma.
    fn counted(e: &[Effect]) -> Option<bool> {
        e.iter().find_map(|x| if let Effect::Inspect(_, _, full) = x { Some(*full) } else { None })
    }

    #[test]
    fn histogram_is_counted_only_while_visible() {
        let mut a = app(5, &[]);
        a.run(Command::Next);
        let e = a.on_done(done(6));
        assert_eq!((inspected(&e), counted(&e)), (Some(path(6)), Some(false)), "la cabecera siempre los necesita");
        assert_eq!(e[0], Effect::Redraw, "la foto se muestra antes de leer sus datos");
        assert_eq!(counted(&a.run(Command::ToggleInfo)), Some(true));
        a.run(Command::Next);
        assert_eq!(counted(&a.on_done(done(7))), Some(true));
        assert_eq!(counted(&a.run(Command::ToggleInfo)), None, "ya se tenían");
        assert_eq!(counted(&a.run(Command::ToggleInfo)), None);
    }

    #[test]
    fn info_of_a_previous_photo_is_discarded() {
        let mut a = app(5, &[]);
        a.on_done(done(5));
        a.run(Command::ToggleInfo);
        a.run(Command::Next);
        a.on_done(done(6));
        assert!(a.on_info(path(5), info()).is_empty());
        assert!(a.info().is_none());
        assert_eq!(a.on_info(path(6), info()), [Effect::Redraw]);
        assert!(a.info().is_some());
        a.run(Command::Next);
        assert!(a.info().is_none(), "no se muestran datos de otra foto");
    }

    #[test]
    fn full_size_does_not_read_info_again() {
        let mut a = zoomable();
        assert!(inspected(&a.run(Command::ToggleInfo)).is_some());
        a.run(Command::ZoomTo(1.0));
        assert_eq!(inspected(&a.on_done(Done { key: full_key(3), result: Ok(photo(6000, 6000)) })), None);
    }

    #[test]
    fn goes_to_a_photo_of_the_strip() {
        let mut a = app(5, &[8]);
        a.on_done(done(5));
        assert_eq!(wants(&a.run(Command::GoTo(2)))[0], key(2));
        assert_eq!(a.folder.as_ref().unwrap().index, 2);
        assert!(a.run(Command::GoTo(2)).is_empty(), "ya está en ella");
        assert!(a.run(Command::GoTo(99)).is_empty());
        // Una foto en la nube espera igual que al pasar con las flechas.
        assert!(a.run(Command::GoTo(8)).contains(&Effect::WaitCloud(path(8))));
        a.run(Command::ToggleStrip);
        assert!(a.strip);
    }

    fn turned() -> Detail {
        Detail::Fit { w: 1200, h: 1920 }
    }

    #[test]
    fn rotating_swaps_the_size_and_fits_again() {
        let mut a = zoomable();
        a.run(Command::ZoomTo(1.0));
        settle(&mut a);
        let e = a.run(Command::Rotate);
        assert!(e.contains(&Effect::Save) && e.contains(&Effect::Redraw));
        assert_eq!((a.turns(), a.photo_size()), (1, Some((4000, 6000))));
        assert!(a.view.fit);
        assert_eq!(a.view.zoom, View::fit_zoom((4000, 6000), WIN));
        // Se decodifica a la medida de la pantalla girada, no completa.
        assert_eq!(wants(&e)[0], Key { path: path(3), detail: turned() });
        assert!(wants(&e).iter().all(|k| k.detail != Detail::Full));
        for _ in 0..3 {
            a.run(Command::Rotate);
        }
        assert_eq!((a.turns(), a.photo_size()), (0, Some((6000, 4000))));
    }

    #[test]
    fn rotation_is_remembered_per_photo() {
        let mut a = zoomable();
        a.run(Command::Rotate);
        a.run(Command::Next);
        a.on_done(Done { key: key(4), result: Ok(photo(6000, 1500)) });
        assert_eq!((a.turns(), a.photo_size()), (0, Some((6000, 4000))));
        let e = a.run(Command::Prev);
        a.on_done(Done { key: Key { path: path(3), detail: turned() }, result: Ok(photo(6000, 1500)) });
        assert_eq!((a.turns(), a.photo_size()), (1, Some((4000, 6000))), "{e:?}");
        assert_eq!(a.view.zoom, View::fit_zoom((4000, 6000), WIN));
    }

    #[test]
    fn sharper_version_after_rotating_keeps_the_view() {
        let mut a = zoomable();
        a.run(Command::Rotate);
        a.run(Command::ZoomTo(1.0));
        settle(&mut a);
        let view = a.view.clone();
        a.on_done(Done { key: Key { path: path(3), detail: turned() }, result: Ok(photo(6000, 1700)) });
        assert_eq!(a.view, view);
        // Un resultado tardío de la orientación anterior no empeora la foto.
        a.on_done(Done { key: key(3), result: Ok(photo(6000, 1500)) });
        assert!(matches!(&a.canvas, Canvas::Photo(p) if p.w == 1700));
    }

    #[test]
    fn favorite_needs_a_photo() {
        let mut a = zoomable();
        assert_eq!(a.run(Command::Favorite), [Effect::Save, Effect::Redraw]);
        assert!(a.store.favorite(&path(3)));
        let mut empty = App::new(FIT);
        assert!(empty.run(Command::Favorite).is_empty() && empty.run(Command::Rotate).is_empty());
    }

    #[test]
    fn panels_open_as_they_were_left() {
        let mut a = zoomable();
        assert!(a.run(Command::ToggleInfo).contains(&Effect::Save));
        assert!(a.run(Command::ToggleStrip).contains(&Effect::Save));
        let mut b = App::new(FIT);
        b.set_store(a.store.clone());
        assert!(b.panel && b.strip);
    }

    fn index(a: &App) -> usize {
        a.folder.as_ref().unwrap().index
    }
    fn names(a: &App) -> Vec<PathBuf> {
        a.folder.as_ref().unwrap().entries.iter().map(|e| e.path.clone()).collect()
    }
    fn all(ids: &[usize]) -> Vec<PathBuf> {
        ids.iter().map(|i| path(*i)).collect()
    }
    fn secs(t: Instant, s: f32) -> Instant {
        t + Duration::from_secs_f32(s)
    }

    #[test]
    fn delete_hides_the_photo_but_does_not_touch_the_file() {
        let (mut a, t) = (app(3, &[]), Instant::now());
        let e = a.run(Command::Delete(t));
        assert_eq!(names(&a), all(&[0, 1, 2, 4, 5, 6, 7, 8]));
        assert_eq!(a.current_path(), Some(path(4).as_path()));
        assert!(e.contains(&Effect::WaitNotice(UNDO_TIME)));
        assert!(!e.iter().any(|e| matches!(e, Effect::Recycle(_))));
        assert_eq!(a.notice(), Some((text::DELETED, true)));
    }

    #[test]
    fn undo_restores_position() {
        for i in [0, 3, 8] {
            let (mut a, t) = (app(i, &[]), Instant::now());
            a.run(Command::Delete(t));
            a.run(Command::Prev);
            assert!(a.run(Command::Undo).contains(&Effect::Redraw));
            assert_eq!((index(&a), names(&a).len()), (i, 9));
            assert_eq!(a.current_path(), Some(path(i).as_path()));
            assert_eq!(a.notice(), None);
            assert!(a.run(Command::Expire(secs(t, 7.0))).iter().all(|e| !matches!(e, Effect::Recycle(_))));
        }
    }

    #[test]
    fn expires_after_6s() {
        let (mut a, t) = (app(3, &[]), Instant::now());
        a.run(Command::Delete(t));
        let e = a.run(Command::Expire(secs(t, 5.0)));
        assert_eq!(e, [Effect::WaitNotice(Duration::from_secs(1))]);
        let e = a.run(Command::Expire(secs(t, 6.0)));
        assert!(e.contains(&Effect::Recycle(path(3))) && e.contains(&Effect::Redraw));
        assert_eq!(a.notice(), None);
        assert!(a.run(Command::Undo).is_empty());
    }

    #[test]
    fn second_delete_commits_first() {
        let (mut a, t) = (app(3, &[]), Instant::now());
        a.run(Command::Delete(t));
        a.on_done(done(4));
        let e = a.run(Command::Delete(secs(t, 1.0)));
        assert!(e.contains(&Effect::Recycle(path(3))) && !e.contains(&Effect::Recycle(path(4))));
        // El temporizador de la primera no acorta el plazo de la segunda.
        assert_eq!(a.run(Command::Expire(secs(t, 6.0))), [Effect::WaitNotice(Duration::from_secs(1))]);
        a.run(Command::Undo);
        assert_eq!(names(&a), all(&[0, 1, 2, 4, 5, 6, 7, 8]));
    }

    #[test]
    fn close_commits_pending() {
        for cmd in [Command::Close, Command::Escape] {
            let mut a = app(3, &[]);
            a.run(Command::Delete(Instant::now()));
            assert_eq!(a.run(cmd), [Effect::Recycle(path(3)), Effect::Quit]);
        }
    }

    #[test]
    fn failure_returns_photo_and_shows_message() {
        let (mut a, t) = (app(3, &[]), Instant::now());
        a.run(Command::Delete(t));
        a.run(Command::Expire(secs(t, 6.0)));
        let e = a.run(Command::Recycled(path(3), Err(RecycleError::NoRecycleBin), secs(t, 7.0)));
        assert_eq!(names(&a).len(), 9);
        // Vuelve a la lista sin cambiar la foto que se está viendo.
        assert_eq!(a.current_path(), Some(path(4).as_path()));
        assert_eq!(a.notice(), Some((text::NO_BIN, false)));
        assert!(e.contains(&Effect::Redraw) && e.contains(&Effect::WaitNotice(NOTICE_TIME)));
        assert!(a.run(Command::Expire(secs(t, 11.0))).contains(&Effect::Redraw));
        assert_eq!(a.notice(), None);
    }

    #[test]
    fn refresh_does_not_reinsert_pending() {
        let (mut a, t) = (app(3, &[]), Instant::now());
        a.run(Command::Delete(t));
        a.run(Command::Refreshed(folder(0..9, 4, &[])));
        assert_eq!((names(&a).len(), a.current_path()), (8, Some(path(4).as_path())));
        // Tampoco mientras Windows la está moviendo.
        a.run(Command::Expire(secs(t, 6.0)));
        a.run(Command::Refreshed(folder(0..9, 4, &[])));
        assert_eq!((names(&a).len(), a.current_path()), (8, Some(path(4).as_path())));
        a.run(Command::Recycled(path(3), Ok(()), secs(t, 7.0)));
        a.run(Command::Refreshed(folder(0..9, 4, &[])));
        assert_eq!(names(&a).len(), 9, "restaurada desde la Papelera, vuelve a aparecer");
    }

    #[test]
    fn deleting_the_last_photo_goes_back_and_the_only_one_leaves_it_empty() {
        let (mut a, t) = (app(8, &[]), Instant::now());
        a.run(Command::Delete(t));
        assert_eq!(a.current_path(), Some(path(7).as_path()));
        let mut a = App::new(FIT);
        a.run(Command::Open(path(0)));
        a.on_done(done(0));
        a.run(Command::Listed(path(0), Ok(folder(0..1, 0, &[]))));
        a.run(Command::Delete(t));
        assert!(matches!(a.canvas, Canvas::Empty));
        a.run(Command::Undo);
        assert_eq!(a.current_path(), Some(path(0).as_path()));
    }

    #[test]
    fn only_a_visible_photo_can_be_deleted() {
        let (mut a, t) = (app(3, &[]), Instant::now());
        a.run(Command::Next);
        assert!(a.run(Command::Delete(t)).is_empty());
        assert!(App::new(FIT).run(Command::Delete(t)).is_empty());
        assert_eq!(names(&a).len(), 9);
    }

    #[test]
    fn opening_the_deleted_photo_cancels_the_deletion() {
        let (mut a, t) = (app(3, &[]), Instant::now());
        a.run(Command::Delete(t));
        a.run(Command::Open(path(3)));
        a.run(Command::Listed(path(3), Ok(folder(0..9, 3, &[]))));
        assert_eq!((names(&a).len(), a.notice()), (9, None));
        assert!(a.run(Command::Expire(secs(t, 6.0))).iter().all(|e| !matches!(e, Effect::Recycle(_))));
    }

    #[test]
    fn opening_another_photo_keeps_the_pending_one_hidden() {
        let (mut a, t) = (app(3, &[]), Instant::now());
        a.run(Command::Delete(t));
        a.run(Command::Open(path(5)));
        a.run(Command::Listed(path(5), Ok(folder(0..9, 5, &[]))));
        assert_eq!((names(&a).len(), a.current_path()), (8, Some(path(5).as_path())));
        // En otra carpeta, deshacer no la mezcla con la lista.
        a.run(Command::Open("D:\\otra\\7.jpg".into()));
        let other = vec![Entry { path: "D:\\otra\\7.jpg".into(), size: 1, modified: 0, cloud_only: false }];
        a.run(Command::Listed("D:\\otra\\7.jpg".into(), Ok(Folder::from_entries(other, Path::new("D:\\otra\\7.jpg")))));
        assert_eq!(a.run(Command::Undo), [Effect::Redraw]);
        assert_eq!((names(&a).len(), a.notice()), (1, None));
    }

    #[test]
    fn recycled_photo_is_forgotten() {
        let (mut a, t) = (app(3, &[]), Instant::now());
        a.run(Command::Favorite);
        a.run(Command::Delete(t));
        assert!(a.store.favorite(&path(3)), "deshacer conserva el favorito");
        a.run(Command::Expire(secs(t, 6.0)));
        assert_eq!(a.run(Command::Recycled(path(3), Ok(()), secs(t, 7.0))), [Effect::Save]);
        assert!(!a.store.favorite(&path(3)));
    }

    #[test]
    fn notices_wait_for_undo() {
        let (mut a, t) = (app(3, &[]), Instant::now());
        a.run(Command::Notify(text::COPIED, t));
        assert_eq!(a.notice(), Some((text::COPIED, false)));
        a.run(Command::Delete(t));
        a.run(Command::Notify(text::NOT_COPIED, secs(t, 1.0)));
        assert_eq!(a.notice(), Some((text::DELETED, true)));
        let e = a.run(Command::Expire(secs(t, 6.0)));
        assert!(e.contains(&Effect::WaitNotice(NOTICE_TIME)));
        assert_eq!(a.notice(), Some((text::NOT_COPIED, false)));
    }

    #[test]
    fn actions_use_the_visible_photo_as_turned() {
        let mut a = app(3, &[]);
        a.run(Command::Rotate);
        assert_eq!(a.run(Command::Do(Action::CopyImage)), [Effect::Do(Action::CopyImage, path(3), 1)]);
        a.run(Command::Next);
        assert!(a.run(Command::Do(Action::CopyImage)).is_empty(), "aún no se ve");
    }

    #[test]
    fn recheck_without_folder_does_nothing() {
        assert_eq!(App::new(FIT).run(Command::Recheck), []);
        assert_eq!(App::new(FIT).run(Command::Close), [Effect::Quit]);
    }

    /// La misma carpeta, con algunas fotos modificadas después.
    fn edited(current: usize, ids: &[usize]) -> Folder {
        let mut f = folder(0..9, current, &[]);
        ids.iter().for_each(|i| f.entries[*i].modified = 9);
        f
    }

    #[test]
    fn late_refresh_of_another_folder_is_ignored() {
        let mut a = app(3, &[]);
        let other = PathBuf::from("D:\\otra\\7.jpg");
        a.run(Command::Open(other.clone()));
        let e = vec![Entry { path: other.clone(), size: 1, modified: 0, cloud_only: false }];
        a.run(Command::Listed(other.clone(), Ok(Folder::from_entries(e, &other))));
        assert_eq!(a.run(Command::Refreshed(folder(0..9, 3, &[]))), []);
        assert_eq!(a.current_path(), Some(other.as_path()));
    }

    #[test]
    fn edited_photo_is_decoded_again() {
        let mut a = app(3, &[]);
        a.on_done(done(4));
        a.on_done(done(2));
        let e = a.run(Command::Refreshed(edited(3, &[3, 4])));
        assert_eq!(wants(&e), [key(3), key(4), key(5)], "la 2 no cambió");
        assert_eq!(shown(&a), Some(3), "la anterior sigue a la vista mientras tanto");
        assert!(a.on_done(Done { key: key(3), result: Ok(pic(77)) }).contains(&Effect::Redraw));
        assert_eq!(shown(&a), Some(77));
        assert_eq!(a.view.zoom, View::fit_zoom((77, 1), a.win), "el tamaño nuevo se vuelve a ajustar");
        assert!(!wants(&a.run(Command::Refreshed(edited(3, &[3, 4])))).contains(&key(3)));
    }

    #[test]
    fn edited_photo_replaces_the_full_version_and_its_data() {
        let mut a = app(3, &[]);
        a.run(Command::ToggleInfo);
        let full = Key { path: path(3), detail: Detail::Full };
        a.on_done(Done { key: full, result: Ok(pic(3000)) });
        assert_eq!(shown(&a), Some(3000));
        a.run(Command::Refreshed(edited(3, &[3])));
        let e = a.on_done(Done { key: key(3), result: Ok(pic(77)) });
        assert_eq!(shown(&a), Some(77));
        assert!(e.iter().any(|e| matches!(e, Effect::Inspect(..))));
    }

    #[test]
    fn unreadable_photo_is_tried_again_when_it_changes() {
        let mut a = app(3, &[]);
        a.run(Command::Next);
        a.on_done(Done { key: key(4), result: Err(DecodeError::Corrupt) });
        assert_eq!(message(&a), Some(text::CORRUPT));
        assert!(!wants(&a.run(Command::Refreshed(folder(0..9, 4, &[])))).contains(&key(4)));
        assert!(wants(&a.run(Command::Refreshed(edited(4, &[4])))).contains(&key(4)));
    }

    #[test]
    fn opening_forgets_old_versions_of_neighbors() {
        let mut a = app(3, &[]);
        a.on_done(done(4));
        a.run(Command::Open(path(3)));
        a.on_done(done(3));
        let e = a.run(Command::Listed(path(3), Ok(folder(0..9, 3, &[]))));
        assert!(wants(&e).contains(&key(4)));
    }

    #[test]
    fn delete_never_takes_a_photo_that_is_not_visible() {
        let mut a = app(3, &[]);
        let now = Instant::now();
        a.on_done(done(4));
        a.run(Command::Delete(now));
        a.run(Command::Expire(now + UNDO_TIME));
        // Windows aún está moviendo la 3 y se vuelve a abrir desde el Explorador.
        a.run(Command::Open(path(3)));
        a.on_done(done(3));
        a.run(Command::Listed(path(3), Ok(folder(0..9, 3, &[]))));
        let visible = shown(&a);
        let current = a.current_path().map(Path::to_path_buf);
        assert!(visible.is_none_or(|v| Some(path(v)) == current), "se ve {visible:?} y la actual es {current:?}");
        // Aunque no coincidieran, nunca se elimina otra.
        a.shown = Some(key(8));
        a.canvas = Canvas::Photo(pic(8));
        assert_eq!(a.run(Command::Delete(now)), []);
    }

    /// Nueve fotos con las favoritas indicadas.
    fn starred(current: usize, ids: &[usize]) -> App {
        let mut a = app(current, &[]);
        for i in ids {
            a.store.toggle_favorite(&path(*i));
        }
        a
    }

    #[test]
    fn filter_walks_only_favorites() {
        let now = Instant::now();
        let mut a = starred(3, &[1, 5, 8]);
        let e = a.run(Command::ToggleFavorites(now));
        assert!(a.filtered);
        assert_eq!(names(&a), [path(1), path(5), path(8)]);
        assert_eq!(a.current_path(), Some(path(5).as_path()), "la 3 no es favorita: pasa a la siguiente");
        assert_eq!(wants(&e), [key(5), key(8), key(1)]);
        a.run(Command::Next);
        assert_eq!(a.current_path(), Some(path(8).as_path()));
        assert!(a.at_end());
        // Volver a la vista completa relee la carpeta y no cambia de foto.
        assert!(a.run(Command::ToggleFavorites(now)).contains(&Effect::Refresh));
        a.run(Command::Refreshed(folder(0..9, 8, &[])));
        assert_eq!((names(&a).len(), a.current_path()), (9, Some(path(8).as_path())));
    }

    #[test]
    fn filter_keeps_the_visible_favorite() {
        let mut a = starred(3, &[3, 5]);
        a.run(Command::ToggleFavorites(Instant::now()));
        assert_eq!((shown(&a), names(&a)), (Some(3), vec![path(3), path(5)]));
    }

    #[test]
    fn filter_without_favorites_only_tells() {
        let mut a = starred(3, &[]);
        let e = a.run(Command::ToggleFavorites(Instant::now()));
        assert!(!a.filtered && e.contains(&Effect::Redraw));
        assert_eq!(a.notice(), Some((text::NO_FAVORITES, false)));
        assert_eq!((names(&a).len(), shown(&a)), (9, Some(3)));
    }

    #[test]
    fn filter_survives_a_refresh_and_adds_nothing_else() {
        let mut a = starred(5, &[1, 5]);
        a.run(Command::ToggleFavorites(Instant::now()));
        a.run(Command::Refreshed(folder(0..9, 5, &[])));
        assert_eq!((names(&a), shown(&a)), (vec![path(1), path(5)], Some(5)));
        // Si las favoritas desaparecen del disco, se vuelve a ver el resto.
        a.run(Command::Refreshed(folder(6..9, 6, &[])));
        assert_eq!((a.filtered, names(&a).len()), (false, 3));
    }

    #[test]
    fn unstarred_photo_leaves_when_moving_on() {
        let mut a = starred(3, &[1, 3, 5]);
        a.run(Command::ToggleFavorites(Instant::now()));
        a.run(Command::Favorite);
        a.run(Command::Refreshed(folder(0..9, 3, &[])));
        assert_eq!((names(&a).len(), shown(&a)), (3, Some(3)), "se puede rectificar");
        a.run(Command::Next);
        assert_eq!((names(&a), a.current_path()), (vec![path(1), path(5)], Some(path(5).as_path())));
        a.on_done(done(5));
        a.run(Command::Favorite);
        a.run(Command::GoTo(0));
        assert_eq!((names(&a), a.current_path()), (vec![path(1)], Some(path(1).as_path())));
    }

    #[test]
    fn opening_a_photo_shows_the_whole_folder() {
        let mut a = starred(3, &[3]);
        a.run(Command::ToggleFavorites(Instant::now()));
        a.run(Command::Open(path(4)));
        a.run(Command::Listed(path(4), Ok(folder(0..9, 4, &[]))));
        assert_eq!((a.filtered, names(&a).len()), (false, 9));
    }

    #[test]
    fn copies_the_favorites_of_this_folder() {
        let now = Instant::now();
        let mut a = starred(3, &[1, 5]);
        a.store.toggle_favorite(Path::new("D:\\otra\\7.jpg"));
        assert_eq!(a.run(Command::CopyFavorites(now)), [Effect::CopyTo(vec![path(1), path(5)])]);
        a.run(Command::ToggleFavorites(now));
        assert_eq!(a.run(Command::CopyFavorites(now)), [Effect::CopyTo(vec![path(1), path(5)])]);
        let mut none = starred(3, &[]);
        none.run(Command::CopyFavorites(now));
        assert_eq!(none.notice(), Some((text::NO_FAVORITES, false)));
    }

    #[test]
    fn opening_a_folder_shows_its_first_photo() {
        let mut a = App::new(FIT);
        let dir = PathBuf::from("C:\\f");
        a.run(Command::Open(dir.clone()));
        // Leer una carpeta como foto falla enseguida: aún no hay que mostrar el error.
        let e = a.on_done(Done { key: Key { path: dir.clone(), detail: FIT }, result: Err(DecodeError::Corrupt) });
        assert_eq!(e, []);
        let e = a.run(Command::Listed(dir, Ok(folder(0..9, 0, &[]))));
        assert_eq!((wants(&e)[0].clone(), a.current_path()), (key(0), Some(path(0).as_path())));
        a.on_done(done(0));
        assert_eq!(shown(&a), Some(0));
    }

    #[test]
    fn a_bad_photo_is_reported_once_its_folder_is_known() {
        for listing in [Ok(folder(0..9, 3, &[])), Err(io::ErrorKind::PermissionDenied.into())] {
            let mut a = App::new(FIT);
            a.run(Command::Open(path(3)));
            a.on_done(Done { key: key(3), result: Err(DecodeError::Corrupt) });
            assert!(a.run(Command::Listed(path(3), listing)).contains(&Effect::Redraw));
            assert_eq!(message(&a), Some(text::CORRUPT));
        }
    }

    #[test]
    fn new_photos_update_the_counter() {
        let mut a = app(3, &[]);
        assert!(!a.run(Command::Refreshed(folder(0..9, 3, &[]))).contains(&Effect::Redraw));
        assert!(a.run(Command::Refreshed(folder(0..12, 3, &[]))).contains(&Effect::Redraw));
        assert_eq!(names(&a).len(), 12);
    }

    #[test]
    fn clipping_marks_stay_on_between_photos() {
        let mut a = app(3, &[]);
        let t = Instant::now();
        assert!(a.run(Command::ToggleClipping(t)).contains(&Effect::Redraw));
        assert_eq!((a.clipping, a.notice().map(|n| n.0)), (true, Some(text::CLIPPING)));
        a.run(Command::Next);
        a.run(Command::Open(path(7)));
        assert!(a.clipping);
        // Al quitarlas no hace falta explicar nada.
        a.run(Command::Expire(t + NOTICE_TIME));
        assert!(a.run(Command::ToggleClipping(t + NOTICE_TIME)).contains(&Effect::Redraw));
        assert_eq!((a.clipping, a.notice()), (false, None));
    }

    #[test]
    fn jumps_to_both_ends_of_the_folder() {
        let mut a = app(5, &[]);
        let last = a.folder.as_ref().unwrap().entries.len() - 1;
        assert_eq!(wants(&a.run(Command::Last))[0], key(last));
        assert!(a.at_end());
        assert!(a.run(Command::Last).is_empty(), "ya está en ella");
        assert_eq!(wants(&a.run(Command::First))[0], key(0));
        assert!(a.run(Command::First).is_empty());
    }

    /// Carpeta de 9 fotos cuyas fechas van al revés que sus nombres.
    fn backwards(current: &Path) -> Folder {
        let e = (0..9).map(|i| Entry { path: path(i), size: 1, modified: 100 - i as u64, cloud_only: false }).collect();
        Folder::from_entries(e, current)
    }
    fn order(a: &App) -> Vec<PathBuf> {
        a.folder.as_ref().unwrap().entries.iter().map(|e| e.path.clone()).collect()
    }

    #[test]
    fn date_order_keeps_the_photo_and_changes_its_neighbors() {
        let mut a = App::new(FIT);
        a.run(Command::Open(path(2)));
        a.on_done(done(2));
        a.run(Command::Listed(path(2), Ok(backwards(&path(2)))));
        let t = Instant::now();
        let e = a.run(Command::ToggleOrder(t));
        assert_eq!((shown(&a), a.current_path()), (Some(2), Some(path(2).as_path())));
        assert!(e.contains(&Effect::Save) && e.contains(&Effect::Redraw));
        assert_eq!(wants(&e)[0], key(1), "ahora la siguiente es la 1");
        assert_eq!(a.notice().map(|n| n.0), Some(text::SORTED_BY_DATE));
        // Releer la carpeta no lo deshace.
        a.run(Command::Refreshed(backwards(&path(2))));
        assert_eq!(order(&a)[0], path(8));
        a.run(Command::ToggleOrder(t));
        assert_eq!((order(&a)[0].clone(), a.current_path()), (path(0), Some(path(2).as_path())));
        assert_eq!(a.notice().map(|n| n.0), Some(text::SORTED_BY_NAME));
    }

    #[test]
    fn remembered_date_order_applies_when_opening() {
        let mut store = Store::default();
        store.set_by_date(true);
        let mut a = App::new(FIT);
        a.set_store(store);
        a.run(Command::Open(path(2)));
        a.run(Command::Listed(path(2), Ok(backwards(&path(2)))));
        assert_eq!((order(&a)[0].clone(), a.current_path()), (path(8), Some(path(2).as_path())));
        // Una carpeta se abre por la primera en ese orden.
        let dir = PathBuf::from("C:\\f");
        a.run(Command::Open(dir.clone()));
        a.run(Command::Listed(dir.clone(), Ok(backwards(&dir.join("_")))));
        assert_eq!(a.current_path(), Some(path(8).as_path()));
    }

    const WAIT: Effect = Effect::WaitSlide(SLIDE_TIME);

    /// Presentación en marcha en la foto `current` de 9, ya visible.
    fn playing(current: usize, cloud: &[usize]) -> App {
        let mut a = app(current, cloud);
        a.run(Command::Slideshow(Instant::now()));
        a
    }

    #[test]
    fn slideshow_goes_fullscreen_and_advances() {
        let mut a = app(3, &[]);
        let e = a.run(Command::Slideshow(Instant::now()));
        assert!(a.playing() && a.fullscreen);
        assert!([Effect::SetFullscreen(true), Effect::KeepAwake(true), WAIT].iter().all(|x| e.contains(x)), "{e:?}");
        assert_eq!(a.notice().map(|n| n.0), Some(text::PLAYING));
        a.on_done(done(4));
        assert!(a.run(Command::NextSlide).contains(&WAIT));
        assert_eq!(shown(&a), Some(4));
    }

    #[test]
    fn each_slide_counts_from_when_it_is_seen() {
        let mut a = playing(3, &[]);
        assert!(!a.run(Command::NextSlide).contains(&WAIT), "la 4 aún carga");
        assert!(a.run(Command::NextSlide).is_empty(), "un plazo anterior no la salta");
        assert_eq!(a.current_path(), Some(path(4).as_path()));
        assert!(a.on_done(done(4)).contains(&WAIT));
        // Pasar a mano empieza a contar de nuevo, y una foto dañada no la detiene.
        a.run(Command::Next);
        let bad = Done { key: key(5), result: Err(DecodeError::Corrupt) };
        assert!(a.on_done(bad).contains(&WAIT));
        a.run(Command::NextSlide);
        assert_eq!(a.current_path(), Some(path(6).as_path()));
    }

    #[test]
    fn slideshow_loops_and_never_downloads() {
        let mut a = playing(6, &[7, 8, 0]);
        a.run(Command::NextSlide);
        assert_eq!(a.current_path(), Some(path(1).as_path()));
        // Si no hay otra disponible, se queda en ella.
        let mut a = playing(0, &[1, 2, 3, 4, 5, 6, 7, 8]);
        assert!(a.run(Command::NextSlide).contains(&WAIT));
        assert_eq!((shown(&a), a.playing()), (Some(0), true));
    }

    #[test]
    fn leaving_the_slideshow_restores_the_window() {
        for stop in [Command::Escape, Command::Fullscreen, Command::Slideshow(Instant::now())] {
            let mut a = playing(3, &[]);
            let e = a.run(stop);
            assert!(!a.playing() && !a.fullscreen);
            assert!(e.contains(&Effect::SetFullscreen(false)) && e.contains(&Effect::KeepAwake(false)));
            assert!(a.run(Command::NextSlide).is_empty());
            assert_eq!(shown(&a), Some(3));
        }
        // Si ya estaba a pantalla completa, sigue así.
        let mut a = app(3, &[]);
        a.run(Command::Fullscreen);
        a.run(Command::Slideshow(Instant::now()));
        let e = a.run(Command::Escape);
        assert!(a.fullscreen && !a.playing() && e.contains(&Effect::KeepAwake(false)));
    }

    #[test]
    fn slideshow_starts_fitted_and_needs_photos() {
        let mut a = zoomed();
        a.run(Command::Slideshow(Instant::now()));
        assert!(a.view.fit);
        let mut empty = App::new(FIT);
        assert!(empty.run(Command::Slideshow(Instant::now())).is_empty());
        assert!(!empty.playing());
    }

    #[test]
    fn focus_marks_toggle_and_stay_between_photos() {
        let mut a = app(3, &[]);
        let t = Instant::now();
        a.run(Command::ToggleClipping(t));
        assert!(a.run(Command::ToggleFocus(t)).contains(&Effect::Redraw));
        a.run(Command::Next);
        assert_eq!((a.focus, a.clipping, a.notice().map(|n| n.0)), (true, true, Some(text::FOCUS)));
        assert!(a.run(Command::ToggleFocus(t)).contains(&Effect::Redraw));
        assert_eq!((a.focus, a.clipping, a.notice()), (false, true, None));
    }

    #[test]
    fn focus_point_belongs_to_the_visible_photo() {
        let mut a = app(5, &[]);
        a.on_done(done(5));
        let point = FocusPoint::sample();
        a.on_info(path(5), Info { focus: Some(point.clone()), ..info() });
        let t = Instant::now();
        assert!(a.focus_point().is_none(), "apagado");
        a.run(Command::ToggleFocus(t));
        assert_eq!((a.focus_point(), a.notice().map(|n| n.0)), (Some(&point), Some(text::FOCUS_POINT)));
        a.run(Command::Next);
        assert!(a.focus_point().is_none());
        a.run(Command::ToggleFocus(t));
        assert_eq!(a.notice(), None);
    }

    fn launched(e: &[Effect]) -> Vec<PathBuf> {
        e.iter().filter_map(|e| if let Effect::Launch(p) = e { Some(p.clone()) } else { None }).collect()
    }

    #[test]
    fn chosen_photos_never_replace_the_open_one() {
        let mut a = app(3, &[]);
        let e = a.run(Command::OpenAll(vec![path(7), path(8)]));
        assert_eq!(launched(&e), [path(7), path(8)]);
        assert_eq!((shown(&a), a.current_path()), (Some(3), Some(path(3).as_path())));
        // Una ventana vacía se aprovecha para la primera.
        let mut a = App::new(FIT);
        let e = a.run(Command::OpenAll(vec![path(7), path(8)]));
        assert_eq!((wants(&e), launched(&e)), (vec![key(7)], vec![path(8)]));
        assert!(a.run(Command::OpenAll(Vec::new())).is_empty());
        // Soltar cientos de fotos no abre cientos de ventanas.
        assert_eq!(launched(&a.run(Command::OpenAll((0..300).map(path).collect()))).len(), 15);
    }

    #[test]
    fn language_changes_at_once_and_is_saved() {
        let mut a = App::new(Detail::Fit { w: 100, h: 100 });
        let before = a.store.language();
        let e = a.run(Command::ToggleLanguage(Instant::now()));
        let after = a.store.language();
        assert_ne!(before, after);
        assert!(e.iter().any(|e| matches!(e, Effect::Language(l) if *l == after)) && e.iter().any(|e| matches!(e, Effect::Save)));
        assert_eq!(a.notice().map(|n| n.0), Some(text::LANGUAGE_CHANGED));
        a.run(Command::ToggleLanguage(Instant::now()));
        assert_eq!(a.store.language(), before);
    }
}
