//! Estado del visor. No llama a Windows: devuelve efectos que ejecuta la ventana.

use std::io;
use std::path::PathBuf;
use std::sync::Arc;

use crate::cache::{Cache, Key, wanted};
use crate::decode::{DecodeError, Detail, Picture};
use crate::folder::{Folder, same_path};
use crate::text;
use crate::worker::Done;

const CACHE_BYTES: usize = 64 << 20;

pub enum Command {
    Next,
    Prev,
    Open(PathBuf),
    /// Resultado de `Effect::List`.
    Listed(PathBuf, io::Result<Folder>),
    /// Vuelve a leer la carpeta por si cambió.
    Recheck,
    /// Resultado de `Effect::Refresh`.
    Refreshed(Folder),
    /// La foto en la nube lleva 500 ms en pantalla.
    CloudReady(PathBuf),
    Close,
}

#[derive(Debug, PartialEq)]
pub enum Effect {
    SetWanted(Vec<Key>),
    List(PathBuf),
    Refresh,
    WaitCloud(PathBuf),
    Redraw,
    Quit,
}

pub enum Canvas {
    Empty,
    Loading,
    Photo(Arc<Picture>),
    Message(&'static str),
}

pub struct App {
    pub folder: Option<Folder>,
    pub canvas: Canvas,
    fit: Detail,
    cache: Cache,
    /// Archivo abierto a mano mientras llega la lista de su carpeta.
    opening: Option<PathBuf>,
    /// Foto en la nube cuya descarga ya se aceptó.
    accepted: Option<PathBuf>,
}

impl App {
    /// `fit` es el tamaño de la pantalla: así cambiar la ventana no obliga a decodificar de nuevo.
    pub fn new(fit: Detail) -> App {
        App {
            folder: None,
            canvas: Canvas::Empty,
            fit,
            cache: Cache::new(CACHE_BYTES),
            opening: None,
            accepted: None,
        }
    }

    pub fn current_path(&self) -> Option<&std::path::Path> {
        self.opening.as_deref().or_else(|| Some(self.folder.as_ref()?.current()?.path.as_path()))
    }

    /// La foto `delta` posiciones más allá está lista para mostrarse al instante.
    pub fn is_ready(&self, delta: isize) -> bool {
        self.neighbor(delta).is_some_and(|p| self.cache.get(&Key { path: p, detail: self.fit }).is_some())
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
            Command::Open(path) => {
                self.folder = None;
                self.canvas = Canvas::Loading;
                self.accepted = Some(path.clone());
                self.opening = Some(path.clone());
                let key = Key { path: path.clone(), detail: self.fit };
                vec![Effect::SetWanted(vec![key]), Effect::List(path), Effect::Redraw]
            }
            Command::Listed(path, result) => {
                if self.opening.as_ref() != Some(&path) {
                    return Vec::new();
                }
                // Si falla, la decodificación ya informa del problema.
                let Ok(folder) = result else { return Vec::new() };
                self.opening = None;
                self.accepted = folder.current().map(|e| e.path.clone());
                self.folder = Some(folder);
                self.request()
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
            Command::Close => vec![Effect::Quit],
        }
    }

    fn step(&mut self, delta: isize) -> Vec<Effect> {
        if self.folder.as_mut().is_some_and(|f| f.step(delta)) { self.show() } else { Vec::new() }
    }

    fn refreshed(&mut self, fresh: Folder) -> Vec<Effect> {
        // Un archivo recién abierto tiene su propia lista en camino.
        let Some(old) = self.folder.as_ref() else { return Vec::new() };
        let before = old.current().map(|e| e.path.clone());
        let index = before.as_ref().and_then(|p| fresh.entries.iter().position(|e| same_path(&e.path, p)));
        let same = index.is_some();
        let fallback = fresh.index;
        self.folder = Some(Folder { index: index.unwrap_or(fallback), ..fresh });
        if !same {
            return self.show();
        }
        if matches!(self.canvas, Canvas::Message(_)) { vec![Effect::Redraw] } else { self.request() }
    }

    /// Muestra la foto actual, o el estado de espera si aún no está lista.
    fn show(&mut self) -> Vec<Effect> {
        self.accepted = None;
        let Some(entry) = self.folder.as_ref().and_then(|f| f.current()) else {
            self.canvas = Canvas::Empty;
            return vec![Effect::SetWanted(Vec::new()), Effect::Redraw];
        };
        let key = Key { path: entry.path.clone(), detail: self.fit };
        let cloud = entry.cloud_only;
        let mut effects = Vec::new();
        self.canvas = match self.cache.get(&key) {
            Some(p) => Canvas::Photo(p),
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
        match (&self.opening, &self.folder) {
            (Some(p), _) => vec![Key { path: p.clone(), detail: self.fit }],
            (None, Some(f)) => wanted(&f.entries, f.index, self.fit, false),
            _ => Vec::new(),
        }
    }

    /// Pide lo que falta por decodificar.
    fn request(&mut self) -> Vec<Effect> {
        let waiting = self.folder.as_ref().and_then(|f| f.current()).filter(|e| e.cloud_only);
        let waiting = waiting.map(|e| e.path.clone()).filter(|p| self.accepted.as_ref() != Some(p));
        let mut keys = self.wanted();
        keys.retain(|k| Some(&k.path) != waiting.as_ref() && self.cache.get(k).is_none());
        vec![Effect::SetWanted(keys)]
    }

    pub fn on_done(&mut self, done: Done) -> Vec<Effect> {
        let current = self.current_path().is_some_and(|p| same_path(p, &done.key.path));
        match done.result {
            Ok(pic) => {
                let keys = self.wanted();
                self.cache.insert(done.key, pic.clone(), &keys);
                if !current {
                    return Vec::new();
                }
                // Ya se descargó: la próxima vez no hay que esperar.
                if let Some(f) = self.folder.as_mut()
                    && let Some(e) = f.entries.get_mut(f.index)
                {
                    e.cloud_only = false;
                }
                self.canvas = Canvas::Photo(pic);
                vec![Effect::Redraw]
            }
            Err(_) if !current => Vec::new(),
            Err(e) => {
                self.canvas = Canvas::Message(match e {
                    DecodeError::Missing => text::MISSING,
                    DecodeError::Unsupported => text::UNSUPPORTED,
                    DecodeError::Corrupt => text::CORRUPT,
                });
                let mut effects = vec![Effect::Redraw];
                if e == DecodeError::Missing && self.folder.is_some() {
                    effects.push(Effect::Refresh);
                }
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
        let e = ids.map(|i| Entry { path: path(i), size: 1, cloud_only: cloud.contains(&i) }).collect();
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

    #[test]
    fn recheck_without_folder_does_nothing() {
        assert_eq!(App::new(FIT).run(Command::Recheck), []);
        assert_eq!(App::new(FIT).run(Command::Close), [Effect::Quit]);
    }
}
