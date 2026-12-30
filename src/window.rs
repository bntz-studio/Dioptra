//! Ventana sin bordes: recibe entrada, ejecuta efectos y avisa a los hilos.

use std::cell::RefCell;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::SystemInformation::GetSystemTimePreciseAsFileTime;
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
use windows::Win32::UI::Controls::{MARGINS, WM_MOUSELEAVE};
use windows::Win32::UI::HiDpi::*;
use windows::Win32::System::Power::{ES_CONTINUOUS, ES_DISPLAY_REQUIRED, SetThreadExecutionState};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, Result, w};

use crate::app::{App, Canvas, Command, Effect, Point};
use crate::color::{self, Screen};
use crate::decode::{Detail, Picture};
use crate::folder::{EXTENSIONS, Entry, Folder, has_changed};
use crate::instance;
use crate::metadata::{self, Info};
use crate::overlay::{Overlay, Thumb};
use crate::render::{Marks, Renderer, is_lost};
use crate::shell::{self, Action, CopyError, RecycleError, Reply};
use crate::store::{self, Store};
use crate::text;
use crate::thumbs::{Thumbs, thumbnail};
use crate::ui::{self, Control, Hit, Layout, Menu, Parts, Press, Title, Ui, ZOOM_LEVELS};
use crate::worker::{Done, Pool};

const WM_EVENTS: u32 = WM_APP + 1;
const WM_OPEN_DIALOG: u32 = WM_APP + 2;
const TIMER_CLOUD: usize = 1;
const TIMER_BENCH: usize = 2;
const TIMER_UI: usize = 3;
const TIMER_NOTICE: usize = 4;
/// Puntos que avanza la tira por cada paso de rueda.
const SCROLL: f32 = 100.0;
/// `MK_CONTROL`: la rueda gira con Ctrl pulsado.
const WHEEL_CTRL: u32 = 8;
const TIMER_SLIDE: usize = 6;
const TIMER_WATCH: usize = 5;
/// Cada cuánto se mira si la carpeta cambió. No se deja abierta, para poder expulsar una tarjeta o un disco.
const WATCH_MS: u32 = 2000;
const CLOUD_WAIT_MS: u32 = 500;
const BENCH_STEPS: usize = 10;
/// Datos del panel mientras no se sabe cuántos tiene la foto.
const ALL_ROWS: usize = ui::MAX_ROWS;
/// Al cerrar, lo que puede tardar en terminar una copia recién pedida.
const FINISH_TIME: Duration = Duration::from_secs(10);
const MIN_SIZE: (i32, i32) = (480, 360);
const WHEEL_FACTOR: f32 = 1.2;
/// Bit de WM_KEYDOWN: la tecla ya estaba pulsada.
const KEY_REPEAT: isize = 1 << 30;

enum Event {
    Done(Done),
    Listed(PathBuf, io::Result<Folder>),
    Refreshed(Folder),
    Info(PathBuf, Box<Info>),
    Screen(Screen),
    Thumb(Entry, Option<Arc<Picture>>),
    Recycled(PathBuf, std::result::Result<(), RecycleError>),
    Reply(Reply),
    /// Favoritas y giros guardados, quizá por otra ventana.
    Shared(store::Shared),
    /// La carpeta ganó o perdió archivos.
    Changed,
}

#[derive(Clone)]
struct InfoJob {
    path: PathBuf,
    pic: Arc<Picture>,
    /// Incluir el histograma.
    full: bool,
}

impl PartialEq for InfoJob {
    fn eq(&self, o: &InfoJob) -> bool {
        self.path == o.path && self.full == o.full && Arc::ptr_eq(&self.pic, &o.pic)
    }
}

/// Entrega resultados de otros hilos a la ventana.
#[derive(Clone)]
struct Mailbox {
    tx: Sender<Event>,
    hwnd: Arc<AtomicIsize>,
}

impl Mailbox {
    fn send(&self, e: Event) {
        let _ = self.tx.send(e);
        let hwnd = self.hwnd.load(Ordering::Acquire);
        if hwnd != 0 {
            // SAFETY: si la ventana ya no existe, la llamada solo devuelve un error.
            let _ = unsafe { PostMessageW(Some(HWND(hwnd as _)), WM_EVENTS, WPARAM(0), LPARAM(0)) };
        }
    }
}

#[derive(Default)]
struct Bench {
    open_ms: Option<f64>,
    steps: Vec<f64>,
    ticks: u32,
}

struct Viewer {
    app: App,
    pool: Pool,
    info: Pool<InfoJob>,
    saver: Pool<Store>,
    /// Comprueba si cambió una carpeta desde una fecha.
    watcher: Pool<(PathBuf, u64)>,
    /// Un solo hilo: lo último que se copia es lo que queda.
    actions: Pool<(Action, PathBuf, u8)>,
    /// Hilos que mueven o copian archivos. Se esperan antes de salir.
    recycling: Vec<std::thread::JoinHandle<()>>,
    thumbs: Thumbs,
    thumb_pool: Pool<(Entry, u32)>,
    /// Últimas miniaturas pedidas.
    thumbs_asked: Vec<(Entry, u32)>,
    screen: Screen,
    monitor: HMONITOR,
    mail: Mailbox,
    inbox: Receiver<Event>,
    renderer: Option<Renderer>,
    waiting: Option<PathBuf>,
    ui: Ui,
    /// Hay un temporizador en marcha para ocultar los controles.
    ui_timer: bool,
    /// Windows avisará cuando el ratón salga de la ventana.
    tracking: bool,
    /// El primer fotograma de una foto va sin controles para no retrasarla.
    started: bool,
    /// Última posición del ratón mientras se arrastra la foto.
    drag: Option<Point>,
    /// Dónde volver al salir de pantalla completa.
    placement: Option<WINDOWPLACEMENT>,
    bench: Option<Bench>,
}

impl Viewer {
    fn has_strip(&self) -> bool {
        let some = self.app.folder.as_ref().is_some_and(|f| !f.entries.is_empty());
        some && (self.app.strip && !self.app.playing() || self.ui.peek)
    }

    /// Pide las miniaturas que faltan. Mientras carga la foto, no compite con ella.
    fn request_thumbs(&mut self, l: &Layout, scale: f32) {
        let (Some(strip), Some(f)) = (&l.strip, &self.app.folder) else { return };
        if matches!(self.app.canvas, Canvas::Loading) {
            return;
        }
        let (Some((first, _)), Some((last, _))) = (strip.thumbs.first(), strip.thumbs.last()) else { return };
        // Con fotos 3:2, el lado corto cubre los 56 puntos del cuadro.
        let side = (84.0 * scale).round() as u32;
        let missing = self.thumbs.missing(&f.entries, *first..*last + 1, f.index);
        let jobs: Vec<_> = missing.into_iter().map(|e| (e, side)).collect();
        if jobs != self.thumbs_asked {
            self.thumbs_asked = jobs.clone();
            self.thumb_pool.set_wanted(jobs);
        }
    }

    /// Controles que tienen sentido ahora mismo.
    fn layout(&self, win: Point, scale: f32) -> Layout {
        let folder = self.app.folder.as_ref();
        let panel = self.app.panel && !self.app.playing() && matches!(self.app.canvas, Canvas::Photo(_) | Canvas::Loading);
        let parts = Parts {
            photo: matches!(self.app.canvas, Canvas::Photo(_)),
            folder: folder.is_some_and(|f| !f.entries.is_empty()),
            prev: folder.is_some_and(|f| f.index > 0),
            next: folder.is_some() && !self.app.at_end(),
            fullscreen: self.app.fullscreen,
            strip: folder.filter(|_| self.has_strip()).map(|f| (f.index, f.entries.len())),
            scroll: folder.map_or(0.0, |f| self.ui.strip_scroll(f.index)),
            panel: panel.then(|| self.app.last_info().map_or(ALL_ROWS, |i| ui::info_rows(i).len())),
            menu: self.ui.menu,
            toast: self.app.notice().map(|(t, undo)| (text::tr(t).chars().count(), undo)),
        };
        ui::compose(win, scale, &parts)
    }

    fn overlay(&self, win: Point, scale: f32, maximized: bool, opacity: f32) -> Overlay {
        let app = &self.app;
        let entry = app.folder.as_ref().and_then(Folder::current);
        let name = app.current_path().and_then(Path::file_name).map(|n| n.to_string_lossy().into_owned());
        let title = Title::new(name.unwrap_or_default());
        let title = match (app.photo_size(), entry) {
            (Some((w, h)), Some(e)) => {
                let reduced = matches!(&app.canvas, Canvas::Photo(p) if p.reduced);
                title.describe((w, h), e.size, reduced, app.info().map(|i| &i.exif))
            }
            _ => title,
        };
        let zoom = app.zoom_target();
        let level = if app.view.fit { Some(0) } else { ZOOM_LEVELS.iter().position(|l| l.1 == Some(zoom)) };
        let layout = self.layout(win, scale);
        let thumbs = match (&layout.strip, &app.folder) {
            (Some(s), Some(f)) => s
                .thumbs
                .iter()
                .filter_map(|(i, _)| f.entries.get(*i).map(|e| (*i, e)))
                .map(|(i, e)| Thumb { pic: self.thumbs.get(e), cloud: e.cloud_only, current: i == f.index })
                .collect(),
            _ => Vec::new(),
        };
        Overlay {
            layout,
            thumbs,
            opacity,
            arrows: self.ui.arrows(Instant::now()),
            scale,
            hover: self.ui.hover,
            title,
            fit: app.view.fit,
            counter: app
                .folder
                .as_ref()
                .filter(|f| !f.entries.is_empty())
                .map_or(String::new(), |f| {
                    let star = if app.filtered { "★ " } else { "" };
                    format!("{star}{} / {}", f.index + 1, f.entries.len())
                }),
            zoom: text::figures(&format!("{:.0} %", app.view.zoom * 100.0)),
            menu: self.ui.menu,
            notice: app.notice().map_or("", |n| n.0),
            level,
            maximized,
            fullscreen: app.fullscreen,
            filtered: app.filtered,
            clipping: app.clipping,
            focus: app.focus,
            by_date: app.by_date(),
            playing: app.playing(),
            favorite: app.current_path().is_some_and(|p| app.store.favorite(p)),
            rows: app.info().map(ui::info_rows).unwrap_or_default(),
            histogram: app.info().and_then(|i| i.histogram.clone()),
        }
    }
}

/// Accede al estado. Devuelve `None` en llamadas anidadas de Windows.
fn with<R>(hwnd: HWND, f: impl FnOnce(&mut Viewer) -> R) -> Option<R> {
    // SAFETY: el puntero lo guarda `run`, vive hasta el fin del bucle y solo lo usa este hilo.
    let cell = unsafe { (GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<Viewer>).as_ref()? };
    Some(f(&mut *cell.try_borrow_mut().ok()?))
}

fn send(hwnd: HWND, cmd: Command) {
    if let Some(effects) = with(hwnd, |v| v.app.run(cmd)) {
        perform(hwnd, effects);
    }
}

fn perform(hwnd: HWND, effects: Vec<Effect>) {
    for effect in effects {
        match effect {
            Effect::SetWanted(keys) => drop(with(hwnd, |v| {
                // Solo la foto actual puede descargarse de la nube.
                let current = v.app.current_path();
                let main = keys.iter().take_while(|k| Some(k.path.as_path()) == current).count();
                v.pool.set_wanted_limited(keys, main);
            })),
            Effect::List(path) => {
                let Some(mail) = with(hwnd, |v| v.mail.clone()) else { continue };
                std::thread::spawn(move || {
                    let folder = Folder::open(&path);
                    mail.send(Event::Listed(path, folder));
                });
            }
            Effect::Refresh => {
                let Some(Some((mail, mut folder))) = with(hwnd, |v| Some((v.mail.clone(), v.app.folder.clone()?))) else {
                    continue;
                };
                std::thread::spawn(move || {
                    if folder.refresh().is_ok() {
                        mail.send(Event::Refreshed(folder));
                    }
                });
            }
            Effect::WaitCloud(path) => {
                with(hwnd, |v| v.waiting = Some(path));
                // SAFETY: temporizador de una ventana propia.
                unsafe { SetTimer(Some(hwnd), TIMER_CLOUD, CLOUD_WAIT_MS, None) };
            }
            Effect::Inspect(path, pic, full) => drop(with(hwnd, |v| v.info.set_wanted(vec![InfoJob { path, pic, full }]))),
            Effect::Language(l) => text::set_language(l),
            Effect::Save => drop(with(hwnd, |v| v.saver.set_wanted(vec![v.app.store.clone()]))),
            Effect::Do(action, path, turns) => {
                with(hwnd, |v| v.actions.push((action, path, turns)));
            }
            Effect::Recycle(path) => drop(with(hwnd, |v| {
                let mail = v.mail.clone();
                v.recycling.retain(|t| !t.is_finished());
                v.recycling.push(std::thread::spawn(move || {
                    let result = shell::recycle(&path);
                    mail.send(Event::Recycled(path, result));
                }));
            })),
            Effect::WaitNotice(time) => {
                // SAFETY: temporizador de una ventana propia. Reemplaza al anterior.
                unsafe { SetTimer(Some(hwnd), TIMER_NOTICE, time.as_millis() as u32 + 10, None) };
            }
            Effect::WaitSlide(time) => {
                // SAFETY: temporizador de una ventana propia. Reemplaza al anterior.
                unsafe { SetTimer(Some(hwnd), TIMER_SLIDE, time.as_millis() as u32, None) };
            }
            Effect::Launch(file) => {
                if instance::launch(&file).is_err() {
                    send(hwnd, Command::Notify(text::NOT_DONE, Instant::now()));
                }
            }
            Effect::KeepAwake(on) => {
                let state = if on { ES_CONTINUOUS | ES_DISPLAY_REQUIRED } else { ES_CONTINUOUS };
                // SAFETY: solo afecta a este hilo, y Windows lo anula cuando termina.
                unsafe { SetThreadExecutionState(state) };
            }
            Effect::CopyTo(files) => {
                // El diálogo atiende mensajes de la ventana: no puede haber préstamos activos.
                let Ok(dir) = pick_folder(hwnd) else { continue };
                with(hwnd, |v| {
                    let mail = v.mail.clone();
                    v.recycling.retain(|t| !t.is_finished());
                    v.recycling.push(std::thread::spawn(move || {
                        let notice = match shell::copy_to(&files, &dir, false) {
                            Ok(()) => text::FAVORITES_COPIED,
                            Err(CopyError::SameFolder) => text::SAME_FOLDER,
                            Err(CopyError::Partial) => text::FAVORITES_PARTIAL,
                        };
                        mail.send(Event::Reply(Reply::Notice(notice)));
                    }));
                });
            }
            Effect::Animate => invalidate(hwnd),
            Effect::SetFullscreen(on) => set_fullscreen(hwnd, on),
            Effect::Redraw => {
                paint(hwnd);
                let name = with(hwnd, |v| v.app.current_path().and_then(Path::file_name).map(|n| n.to_owned()));
                let title = match name.flatten() {
                    Some(n) => format!("{} - {}", n.to_string_lossy(), text::APP),
                    None => text::APP.into(),
                };
                // SAFETY: fuera del préstamo del estado, porque envía mensajes a la ventana.
                let _ = unsafe { SetWindowTextW(hwnd, &HSTRING::from(title)) };
            }
            Effect::Quit => {
                // SAFETY: ventana propia y sin préstamos activos.
                let _ = unsafe { ShowWindow(hwnd, SW_HIDE) };
                // Ctrl+C y cerrar enseguida: la copia aún se está preparando, y la entrega esta ventana.
                with(hwnd, |v| v.actions.finish(FINISH_TIME));
                drain(hwnd);
                // SAFETY: igual que arriba.
                let _ = unsafe { DestroyWindow(hwnd) };
            }
        }
    }
}

fn invalidate(hwnd: HWND) {
    // SAFETY: ventana propia. WM_PAINT llega cuando no quedan más mensajes.
    let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
}

fn client_size(hwnd: HWND) -> Point {
    let mut r = RECT::default();
    // SAFETY: `r` es una salida local.
    let _ = unsafe { GetClientRect(hwnd, &mut r) };
    (r.right as f32, r.bottom as f32)
}

fn set_fullscreen(hwnd: HWND, on: bool) {
    let flags = SWP_NOZORDER | SWP_FRAMECHANGED;
    // SAFETY: ventana propia y sin préstamos activos: estas llamadas envían mensajes.
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
        if on {
            let mut old = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
            let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            if GetWindowPlacement(hwnd, &mut old).is_err() || !GetMonitorInfoW(monitor, &mut info).as_bool() {
                return;
            }
            with(hwnd, |v| v.placement = Some(old));
            SetWindowLongPtrW(hwnd, GWL_STYLE, style & !(WS_OVERLAPPEDWINDOW.0 as isize));
            let m = info.rcMonitor;
            let _ = SetWindowPos(hwnd, None, m.left, m.top, m.right - m.left, m.bottom - m.top, flags);
        } else if let Some(Some(old)) = with(hwnd, |v| v.placement.take()) {
            SetWindowLongPtrW(hwnd, GWL_STYLE, style | WS_OVERLAPPEDWINDOW.0 as isize);
            let _ = SetWindowPlacement(hwnd, &old);
            let _ = SetWindowPos(hwnd, None, 0, 0, 0, 0, flags | SWP_NOMOVE | SWP_NOSIZE);
        }
    }
    invalidate(hwnd);
}

fn scale(hwnd: HWND) -> f32 {
    // SAFETY: consulta sin efectos.
    unsafe { GetDpiForWindow(hwnd) as f32 / 96.0 }
}

/// Programa la ocultación de los controles.
fn arm_ui_timer(hwnd: HWND) {
    let wait = with(hwnd, |v| {
        let wait = v.ui.fader.until_fade(Instant::now());
        (!std::mem::replace(&mut v.ui_timer, true)).then_some(wait)
    });
    if let Some(Some(wait)) = wait {
        // SAFETY: temporizador de una ventana propia.
        unsafe { SetTimer(Some(hwnd), TIMER_UI, wait.as_millis() as u32 + 10, None) };
    }
}

/// Muestra los controles, como al mover el ratón. No interrumpe una presentación.
fn wake(hwnd: HWND) {
    let hidden = with(hwnd, |v| {
        let now = Instant::now();
        let hidden = v.ui.opacity(now) < 1.0;
        if !v.app.playing() {
            v.ui.fader.activity(now);
        }
        hidden && !v.app.playing()
    });
    arm_ui_timer(hwnd);
    if hidden == Some(true) {
        invalidate(hwnd);
    }
}

fn ui_timer(hwnd: HWND) {
    // SAFETY: temporizador de una ventana propia.
    let _ = unsafe { KillTimer(Some(hwnd), TIMER_UI) };
    let (win, s) = (client_size(hwnd), scale(hwnd));
    let state = with(hwnd, |v| {
        v.ui_timer = false;
        // Lo que había bajo el ratón pudo cerrarse con el teclado.
        let l = v.layout(win, s);
        v.ui.rehover(&l);
        (v.ui.held(), v.ui.opacity(Instant::now()))
    });
    match state {
        // Al dejar de señalar un control, el movimiento del ratón vuelve a programarlo.
        Some((true, _)) | None => {}
        Some((_, opacity)) if opacity < 1.0 => invalidate(hwnd),
        _ => arm_ui_timer(hwnd),
    }
}

/// Ratón en movimiento, en coordenadas de la ventana.
fn pointer(hwnd: HWND, p: Point, frame: bool) {
    let (win, s) = (client_size(hwnd), scale(hwnd));
    let state = with(hwnd, |v| {
        let l = v.layout(win, s);
        // Al arrastrar la foto hasta abajo no debe aparecer la tira.
        let edge = v.drag.is_none() && v.ui.edge(p, win, s);
        (v.ui.moved(Instant::now(), p, &l) || edge, std::mem::replace(&mut v.tracking, true))
    });
    let Some((changed, tracking)) = state else { return };
    if !tracking {
        let mut t = TRACKMOUSEEVENT {
            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: if frame { TME_LEAVE | TME_NONCLIENT } else { TME_LEAVE },
            hwndTrack: hwnd,
            dwHoverTime: 0,
        };
        // SAFETY: `t` vive durante la llamada.
        let _ = unsafe { TrackMouseEvent(&mut t) };
    }
    arm_ui_timer(hwnd);
    if changed {
        invalidate(hwnd);
    }
}

/// Desplaza la tira si está a la vista. Con `over`, solo si ese punto está sobre ella.
/// Devuelve `true` si el gesto era para la tira.
fn scroll_strip(hwnd: HWND, turns: f32, over: Option<Point>) -> bool {
    let (win, s) = (client_size(hwnd), scale(hwnd));
    let state = with(hwnd, |v| {
        let l = v.layout(win, s);
        let strip = l.strip.as_ref()?;
        if over.is_some_and(|p| !strip.rect.contains(p)) {
            return None;
        }
        let index = v.app.folder.as_ref()?.index;
        let moved = v.ui.scroll_strip(turns * SCROLL * s, index, &l);
        if moved {
            let l = v.layout(win, s);
            v.ui.rehover(&l);
        }
        Some(moved)
    });
    if state == Some(Some(true)) {
        invalidate(hwnd);
    }
    state.flatten().is_some()
}

/// Teclas que cambian de foto.
fn navigation(key: VIRTUAL_KEY, shift: bool) -> Option<Command> {
    Some(match key {
        VK_SPACE if shift => Command::Prev,
        VK_RIGHT | VK_SPACE => Command::Next,
        VK_LEFT => Command::Prev,
        VK_HOME => Command::First,
        VK_END => Command::Last,
        _ => return None,
    })
}

fn press(hwnd: HWND, p: Point) -> Press {
    let (win, s) = (client_size(hwnd), scale(hwnd));
    let press = with(hwnd, |v| {
        let l = v.layout(win, s);
        v.ui.press(Instant::now(), p, &l)
    });
    arm_ui_timer(hwnd);
    invalidate(hwnd);
    press.unwrap_or(Press::Used)
}

fn release(hwnd: HWND, p: Point) {
    let (win, s) = (client_size(hwnd), scale(hwnd));
    let hit = with(hwnd, |v| {
        let l = v.layout(win, s);
        v.ui.release(p, &l)
    });
    let command = match hit.flatten() {
        None => return,
        Some(Hit::MenuItem(i)) => {
            let menu = with(hwnd, |v| {
                v.ui.forget();
                v.ui.menu.take()
            });
            invalidate(hwnd);
            match menu.flatten() {
                Some(Menu::More) => match ui::more_command(i, Instant::now()) {
                    Some(c) => c,
                    None => return,
                },
                _ => ui::zoom_command(i),
            }
        }
        Some(Hit::Undo) => {
            with(hwnd, |v| v.ui.forget());
            Command::Undo
        }
        Some(Hit::Thumb(i)) => Command::GoTo(i),
        Some(Hit::Control(c)) => match c {
            Control::ZoomMenu | Control::More => {
                let menu = if c == Control::More { Menu::More } else { Menu::Zoom };
                with(hwnd, |v| v.ui.toggle_menu(menu));
                invalidate(hwnd);
                return;
            }
            Control::Minimize | Control::Maximize => {
                // SAFETY: ventana propia y sin préstamos activos.
                unsafe {
                    let how = match c {
                        Control::Minimize => SW_MINIMIZE,
                        _ if IsZoomed(hwnd).as_bool() => SW_RESTORE,
                        _ => SW_MAXIMIZE,
                    };
                    let _ = ShowWindow(hwnd, how);
                }
                return;
            }
            Control::CloseWindow => Command::Close,
            Control::Share => Command::Do(Action::Share),
            Control::Prev | Control::Back => Command::Prev,
            Control::Next | Control::Forward => Command::Next,
            Control::ZoomOut => Command::ZoomOut,
            Control::ZoomIn => Command::ZoomIn,
            Control::Fit => match with(hwnd, |v| v.app.view.fit) {
                Some(true) => Command::ZoomTo(1.0),
                _ => Command::Fit,
            },
            Control::Focus => Command::ToggleFocus(Instant::now()),
            Control::Clipping => Command::ToggleClipping(Instant::now()),
            Control::Rotate => Command::Rotate,
            Control::Favorite => Command::Favorite,
            Control::Info => Command::ToggleInfo,
        },
    };
    send(hwnd, command);
}

fn paint(hwnd: HWND) {
    let now = Instant::now();
    let (win, s) = (client_size(hwnd), scale(hwnd));
    // SAFETY: consulta sin efectos.
    let maximized = unsafe { IsZoomed(hwnd).as_bool() };
    let mut animating = with(hwnd, |v| v.app.tick(now)) == Some(true);
    with(hwnd, |v| {
        let opacity = v.ui.opacity(now);
        let first = !v.started && matches!(v.app.canvas, Canvas::Loading | Canvas::Photo(_));
        let overlay = ((opacity > 0.0 || v.has_strip() || v.app.notice().is_some()) && !first).then(|| v.overlay(win, s, maximized, opacity));
        animating |= opacity > 0.0 && opacity < 1.0;
        animating |= opacity > 0.0 && v.ui.arrows_changing(now);
        if matches!(v.app.canvas, Canvas::Photo(_) | Canvas::Message(_)) && !v.started {
            v.started = true;
            animating = true;
        }
        if opacity == 0.0 && v.app.fullscreen {
            // SAFETY: oculta el cursor de este hilo.
            unsafe { SetCursor(None) };
        }
        if let Some(o) = &overlay {
            v.request_thumbs(&o.layout, s);
        }
        for _ in 0..2 {
            if v.renderer.is_none() {
                v.renderer = Renderer::new(hwnd).ok();
            }
            let Some(r) = v.renderer.as_mut() else { return };
            r.set_screen(&v.screen);
            let marks = Marks { clipping: v.app.clipping, focus: v.app.focus };
            match r.draw(&v.app.canvas, &v.app.view, v.app.turns(), marks, v.app.focus_point(), overlay.as_ref()) {
                Err(e) if is_lost(&e) => v.renderer = None,
                _ => break,
            }
        }
        if let (Some(b), Canvas::Photo(_)) = (v.bench.as_mut(), &v.app.canvas)
            && b.open_ms.is_none()
        {
            // SAFETY: espera a que el sistema componga el fotograma.
            let _ = unsafe { DwmFlush() };
            b.open_ms = Some(process_age_ms());
            // SAFETY: temporizador de una ventana propia.
            unsafe { SetTimer(Some(hwnd), TIMER_BENCH, 10, None) };
        }
    });
    // `Present` espera a la pantalla, así que esto avanza un fotograma cada vez.
    if animating {
        invalidate(hwnd);
    }
}

fn device_name(monitor: HMONITOR) -> String {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    // SAFETY: `cbSize` indica que se pasa la estructura ampliada.
    let _ = unsafe { GetMonitorInfoW(monitor, (&raw mut info).cast()) };
    let end = info.szDevice.iter().position(|c| *c == 0).unwrap_or(info.szDevice.len());
    String::from_utf16_lossy(&info.szDevice[..end])
}

/// Lee en otro hilo los colores de una pantalla.
fn read_screen(monitor: HMONITOR, mail: Mailbox) {
    let device = device_name(monitor);
    std::thread::spawn(move || mail.send(Event::Screen(color::monitor_profile(&device))));
}

/// Lee lo que hayan guardado las demás ventanas.
fn read_shared(hwnd: HWND) {
    let Some((store, mail)) = with(hwnd, |v| (v.app.store.clone(), v.mail.clone())) else { return };
    std::thread::spawn(move || {
        if let Some(s) = store.reread() {
            mail.send(Event::Shared(s));
        }
    });
}

fn check_screen(hwnd: HWND, force: bool) {
    // SAFETY: consulta sin efectos.
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    let mail = with(hwnd, |v| {
        let changed = std::mem::replace(&mut v.monitor, monitor) != monitor;
        (changed || force).then(|| v.mail.clone())
    });
    if let Some(Some(mail)) = mail {
        read_screen(monitor, mail);
    }
}

fn process_age_ms() -> f64 {
    let ticks = |t: FILETIME| ((t.dwHighDateTime as u64) << 32) | t.dwLowDateTime as u64;
    let (mut created, mut a, mut b, mut c) = Default::default();
    // SAFETY: todas las salidas son variables locales.
    unsafe {
        let _ = GetProcessTimes(GetCurrentProcess(), &mut created, &mut a, &mut b, &mut c);
        (ticks(GetSystemTimePreciseAsFileTime()) - ticks(created)) as f64 / 10_000.0
    }
}

/// Avanza una foto ya precargada y mide cuánto tarda en presentarse.
fn bench_tick(hwnd: HWND) {
    let Some(Some((ready, finished))) = with(hwnd, |v| {
        let (ready, last) = (v.app.is_ready(1), v.app.at_end());
        let b = v.bench.as_mut()?;
        b.ticks += 1;
        Some((ready, b.steps.len() >= BENCH_STEPS || b.ticks > 1500 || last))
    }) else {
        return;
    };
    if finished {
        with(hwnd, |v| {
            let Some(b) = v.bench.take() else { return };
            let mut steps = b.steps;
            steps.sort_by(f64::total_cmp);
            let mut m = PROCESS_MEMORY_COUNTERS::default();
            // SAFETY: `m` vive durante la llamada y se pasa su tamaño real.
            let _ = unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut m, size_of_val(&m) as u32) };
            println!(
                "abrir={:.0} pasos={} mediana={:.1} peor={:.1} memoria={} pico={}",
                b.open_ms.unwrap_or(-1.0),
                steps.len(),
                steps.get(steps.len() / 2).unwrap_or(&-1.0),
                steps.last().unwrap_or(&-1.0),
                m.WorkingSetSize / 1_000_000,
                m.PeakWorkingSetSize / 1_000_000
            );
        });
        send(hwnd, Command::Close);
    } else if ready {
        let start = Instant::now();
        send(hwnd, Command::Next);
        let ms = start.elapsed().as_secs_f64() * 1000.0;
        with(hwnd, |v| if let Some(b) = v.bench.as_mut() { b.steps.push(ms) });
    }
}

/// Mira si la carpeta cambió, en otro hilo.
fn watch(hwnd: HWND) {
    // SAFETY: consulta sin efectos.
    if unsafe { IsIconic(hwnd) }.as_bool() {
        return;
    }
    let broken = with(hwnd, |v| {
        // Una foto a medio copiar se vuelve a intentar cuando el archivo cambie.
        let broken = matches!(v.app.canvas, Canvas::Message(_));
        if let Some(f) = v.app.folder.as_ref().filter(|_| !broken) {
            v.watcher.set_wanted(vec![(f.dir.clone(), f.modified)]);
        }
        broken
    });
    if broken == Some(true) {
        send(hwnd, Command::Recheck);
    }
}

fn drain(hwnd: HWND) {
    while let Some(Ok(event)) = with(hwnd, |v| v.inbox.try_recv()) {
        match event {
            Event::Done(d) => {
                if let Some(effects) = with(hwnd, |v| v.app.on_done(d)) {
                    perform(hwnd, effects);
                }
            }
            Event::Listed(p, r) => send(hwnd, Command::Listed(p, r)),
            Event::Shared(s) => send(hwnd, Command::Adopt(s)),
            Event::Changed => send(hwnd, Command::Recheck),
            Event::Refreshed(f) => send(hwnd, Command::Refreshed(f)),
            Event::Info(p, i) => {
                if let Some(effects) = with(hwnd, |v| v.app.on_info(p, *i)) {
                    perform(hwnd, effects);
                }
            }
            Event::Thumb(e, p) => {
                with(hwnd, |v| v.thumbs.insert(e, p));
                invalidate(hwnd);
            }
            Event::Recycled(p, r) => send(hwnd, Command::Recycled(p, r, Instant::now())),
            Event::Reply(Reply::Done) => {}
            Event::Reply(Reply::Notice(n)) => send(hwnd, Command::Notify(n, Instant::now())),
            Event::Reply(Reply::Share(file)) => {
                if shell::share(hwnd, file).is_err() {
                    send(hwnd, Command::Notify(text::NOT_DONE, Instant::now()));
                }
            }
            Event::Reply(Reply::Copy(clip, done)) => {
                let n = if clip.publish(Some(hwnd)).is_ok() { done } else { text::NOT_COPIED };
                send(hwnd, Command::Notify(n, Instant::now()));
            }
            Event::Screen(s) => {
                if with(hwnd, |v| std::mem::replace(&mut v.screen, s.clone()) != s) == Some(true) {
                    invalidate(hwnd);
                }
            }
        }
    }
}

fn open_dialog(hwnd: HWND) -> Result<Vec<PathBuf>> {
    // SAFETY: COM se inicia en este hilo.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        let types = HSTRING::from(EXTENSIONS.iter().map(|e| format!("*.{e}")).collect::<Vec<_>>().join(";"));
        let photos = HSTRING::from(text::tr(text::PHOTOS));
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetFileTypes(&[COMDLG_FILTERSPEC {
            pszName: PCWSTR(photos.as_ptr()),
            pszSpec: PCWSTR(types.as_ptr()),
        }])?;
        dialog.SetOptions(dialog.GetOptions()? | FOS_ALLOWMULTISELECT | FOS_FORCEFILESYSTEM)?;
        chosen(hwnd, &dialog)
    }
}

/// Pregunta a qué carpeta copiar.
fn pick_folder(hwnd: HWND) -> Result<PathBuf> {
    // SAFETY: COM se inicia en este hilo.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetOptions(dialog.GetOptions()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM)?;
        dialog.SetTitle(&HSTRING::from(text::tr(text::COPY_FAVORITES)))?;
        chosen(hwnd, &dialog)?.pop().ok_or_else(|| E_FAIL.into())
    }
}

/// Muestra el diálogo y devuelve lo elegido.
unsafe fn chosen(hwnd: HWND, dialog: &IFileOpenDialog) -> Result<Vec<PathBuf>> {
    // SAFETY: cada ruta devuelta se libera tras copiarla.
    unsafe {
        dialog.Show(Some(hwnd))?;
        let items = dialog.GetResults()?;
        (0..items.GetCount()?)
            .map(|i| {
                let name = items.GetItemAt(i)?.GetDisplayName(SIGDN_FILESYSPATH)?;
                let path = PathBuf::from(HSTRING::from_wide(name.as_wide()).to_os_string());
                CoTaskMemFree(Some(name.0 as _));
                Ok(path)
            })
            .collect()
    }
}

fn dropped_files(drop: HDROP) -> Vec<PathBuf> {
    // SAFETY: `drop` viene de WM_DROPFILES y se libera una sola vez.
    unsafe {
        let count = DragQueryFileW(drop, u32::MAX, None);
        let files = (0..count).filter_map(|i| {
            let mut buf = vec![0u16; DragQueryFileW(drop, i, None) as usize + 1];
            let n = DragQueryFileW(drop, i, Some(&mut buf)) as usize;
            (n > 0).then(|| PathBuf::from(HSTRING::from_wide(&buf[..n]).to_os_string()))
        });
        let files = files.collect();
        DragFinish(drop);
        files
    }
}

fn scaled(hwnd: HWND, v: i32) -> i32 {
    // SAFETY: consulta sin efectos.
    v * unsafe { GetDpiForWindow(hwnd) } as i32 / 96
}

/// Coordenadas empaquetadas en un mensaje de ratón.
fn mouse(l: LPARAM) -> (i32, i32) {
    (l.0 as i16 as i32, (l.0 >> 16) as i16 as i32)
}

/// Pasa un punto de la pantalla a la ventana.
fn to_client(hwnd: HWND, l: LPARAM) -> Point {
    let (x, y) = mouse(l);
    let mut p = POINT { x, y };
    // SAFETY: `p` es una variable local.
    let _ = unsafe { ScreenToClient(hwnd, &mut p) };
    (p.x as f32, p.y as f32)
}

fn hit_test(hwnd: HWND, l: LPARAM) -> u32 {
    if with(hwnd, |v| v.app.fullscreen) == Some(true) {
        return HTCLIENT;
    }
    let (x, y) = mouse(l);
    let mut r = RECT::default();
    // SAFETY: `r` es una salida local.
    unsafe {
        let _ = GetWindowRect(hwnd, &mut r);
        if !IsZoomed(hwnd).as_bool() {
            let edge = scaled(hwnd, 8);
            let (left, right) = (x < r.left + edge, x >= r.right - edge);
            let (top, bottom) = (y < r.top + edge, y >= r.bottom - edge);
            match (left, right, top, bottom) {
                (true, _, true, _) => return HTTOPLEFT,
                (_, true, true, _) => return HTTOPRIGHT,
                (true, _, _, true) => return HTBOTTOMLEFT,
                (_, true, _, true) => return HTBOTTOMRIGHT,
                (true, ..) => return HTLEFT,
                (_, true, ..) => return HTRIGHT,
                (_, _, true, _) => return HTTOP,
                (.., true) => return HTBOTTOM,
                _ => {}
            }
        }
    }
    let p = to_client(hwnd, l);
    let (win, s) = (client_size(hwnd), scale(hwnd));
    with(hwnd, |v| {
        let l = v.layout(win, s);
        let visible = v.ui.visible(Instant::now());
        match l.hit(p) {
            // Así Windows 11 muestra su menú de distribución de ventanas.
            Some(Hit::Control(Control::Maximize)) if visible => HTMAXBUTTON,
            Some(_) if visible => HTCLIENT,
            _ if l.titlebar.contains(p) => HTCAPTION,
            _ => HTCLIENT,
        }
    })
    .unwrap_or(HTCLIENT)
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: Windows garantiza los parámetros de cada mensaje.
    unsafe {
        match msg {
            WM_NCCALCSIZE if wp.0 != 0 => {
                // Toda la ventana es lienzo. Maximizada, Windows la extiende fuera de la pantalla.
                // En pantalla completa sigue contando como maximizada, pero ocupa la pantalla exacta.
                let framed = GetWindowLongPtrW(hwnd, GWL_STYLE) & WS_THICKFRAME.0 as isize != 0;
                if framed && IsZoomed(hwnd).as_bool() {
                    let dpi = GetDpiForWindow(hwnd);
                    let pad = GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
                    let (x, y) = (
                        GetSystemMetricsForDpi(SM_CXSIZEFRAME, dpi) + pad,
                        GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi) + pad,
                    );
                    let r = &mut (*(lp.0 as *mut NCCALCSIZE_PARAMS)).rgrc[0];
                    r.left += x;
                    r.right -= x;
                    r.top += y;
                    r.bottom -= y;
                }
                return LRESULT(0);
            }
            WM_NCHITTEST => return LRESULT(hit_test(hwnd, lp) as isize),
            // Evita que Windows dibuje su borde clásico.
            WM_NCACTIVATE => return DefWindowProcW(hwnd, msg, wp, LPARAM(-1)),
            WM_PAINT => {
                let _ = ValidateRect(Some(hwnd), None);
                paint(hwnd);
                return LRESULT(0);
            }
            WM_SIZE => {
                if wp.0 as u32 != SIZE_MINIMIZED {
                    send(hwnd, Command::Resized(client_size(hwnd)));
                }
                paint(hwnd);
                return LRESULT(0);
            }
            WM_GETMINMAXINFO => {
                (*(lp.0 as *mut MINMAXINFO)).ptMinTrackSize =
                    POINT { x: scaled(hwnd, MIN_SIZE.0), y: scaled(hwnd, MIN_SIZE.1) };
                return LRESULT(0);
            }
            WM_MOUSEHWHEEL => {
                // Dos dedos en horizontal. El panel táctil envía pasos muy pequeños, inercia incluida.
                scroll_strip(hwnd, (wp.0 >> 16) as i16 as f32 / WHEEL_DELTA as f32, None);
                return LRESULT(0);
            }
            WM_MOUSEWHEEL => {
                wake(hwnd);
                let turns = (wp.0 >> 16) as i16 as f32 / WHEEL_DELTA as f32;
                // Sobre la tira, la rueda la recorre. Pellizcar llega como Ctrl+rueda y sigue siendo zoom.
                if wp.0 as u32 & WHEEL_CTRL == 0 && scroll_strip(hwnd, -turns, Some(to_client(hwnd, lp))) {
                    return LRESULT(0);
                }
                send(hwnd, Command::ZoomBy(WHEEL_FACTOR.powf(turns), to_client(hwnd, lp)));
                return LRESULT(0);
            }
            WM_LBUTTONDOWN => {
                let (x, y) = mouse(lp);
                let p = (x as f32, y as f32);
                if press(hwnd, p) == Press::Photo {
                    with(hwnd, |v| v.drag = Some(p));
                }
                SetCapture(hwnd);
                return LRESULT(0);
            }
            WM_MOUSEMOVE => {
                let (x, y) = mouse(lp);
                let to = (x as f32, y as f32);
                if let Some(Some(from)) = with(hwnd, |v| v.drag.as_mut().map(|d| std::mem::replace(d, to))) {
                    send(hwnd, Command::Pan((to.0 - from.0, to.1 - from.1)));
                }
                pointer(hwnd, to, false);
                return LRESULT(0);
            }
            WM_LBUTTONUP => {
                let (x, y) = mouse(lp);
                let _ = ReleaseCapture();
                release(hwnd, (x as f32, y as f32));
                return LRESULT(0);
            }
            WM_CAPTURECHANGED => {
                with(hwnd, |v| v.drag = None);
                return LRESULT(0);
            }
            WM_LBUTTONDBLCLK => {
                let (x, y) = mouse(lp);
                let p = (x as f32, y as f32);
                // Dos clics seguidos en un botón cuentan como dos pulsaciones.
                if press(hwnd, p) == Press::Photo {
                    send(hwnd, Command::ToggleZoom(p));
                } else {
                    SetCapture(hwnd);
                }
                return LRESULT(0);
            }
            WM_NCMOUSEMOVE => {
                pointer(hwnd, to_client(hwnd, lp), true);
                if wp.0 as u32 == HTMAXBUTTON {
                    return LRESULT(0);
                }
            }
            WM_MOUSELEAVE | WM_NCMOUSELEAVE => {
                // Pasar del borde al interior también avisa: ahí el ratón no se ha ido.
                let mut at = POINT::default();
                let _ = GetCursorPos(&mut at);
                let inside = WindowFromPoint(at) == hwnd;
                if with(hwnd, |v| {
                    v.tracking = false;
                    let hidden = !inside && std::mem::take(&mut v.ui.peek);
                    v.ui.left(Instant::now()) || hidden
                }) == Some(true)
                {
                    invalidate(hwnd);
                }
                arm_ui_timer(hwnd);
                return LRESULT(0);
            }
            WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK if wp.0 as u32 == HTMAXBUTTON => {
                press(hwnd, to_client(hwnd, lp));
                return LRESULT(0);
            }
            WM_NCLBUTTONUP if wp.0 as u32 == HTMAXBUTTON => {
                release(hwnd, to_client(hwnd, lp));
                return LRESULT(0);
            }
            WM_SETCURSOR if lp.0 as u32 & 0xFFFF == HTCLIENT => {
                let hidden = with(hwnd, |v| v.app.fullscreen && !v.ui.visible(Instant::now()));
                if hidden == Some(true) {
                    SetCursor(None);
                    return LRESULT(1);
                }
            }
            WM_ACTIVATE if wp.0 & 0xFFFF != 0 => {
                send(hwnd, Command::Recheck);
                read_shared(hwnd);
            }
            WM_EVENTS => {
                drain(hwnd);
                return LRESULT(0);
            }
            WM_TIMER => {
                match wp.0 {
                    TIMER_CLOUD => {
                        let _ = KillTimer(Some(hwnd), TIMER_CLOUD);
                        if let Some(Some(p)) = with(hwnd, |v| v.waiting.take()) {
                            send(hwnd, Command::CloudReady(p));
                        }
                    }
                    TIMER_UI => ui_timer(hwnd),
                    TIMER_NOTICE => {
                        let _ = KillTimer(Some(hwnd), TIMER_NOTICE);
                        send(hwnd, Command::Expire(Instant::now()));
                    }
                    TIMER_SLIDE => {
                        let _ = KillTimer(Some(hwnd), TIMER_SLIDE);
                        send(hwnd, Command::NextSlide);
                    }
                    TIMER_BENCH => bench_tick(hwnd),
                    TIMER_WATCH => watch(hwnd),
                    _ => {}
                }
                return LRESULT(0);
            }
            WM_KEYDOWN => {
                let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
                let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
                let key = VIRTUAL_KEY(wp.0 as u16);
                if !matches!(key, VK_CONTROL | VK_SHIFT) {
                    wake(hwnd);
                }
                if let Some(c) = navigation(key, shift) {
                    send(hwnd, c);
                    return LRESULT(0);
                }
                match key {
                    VK_ESCAPE => {
                        if with(hwnd, |v| v.ui.menu.take().is_some()) == Some(true) {
                            invalidate(hwnd);
                        } else {
                            send(hwnd, Command::Escape);
                        }
                    }
                    VK_F5 if lp.0 & KEY_REPEAT == 0 => send(hwnd, Command::Slideshow(Instant::now())),
                    VK_F | VK_F11 if !ctrl && lp.0 & KEY_REPEAT == 0 => send(hwnd, Command::Fullscreen),
                    VK_R if !ctrl => send(hwnd, Command::Rotate),
                    VK_S if !ctrl && lp.0 & KEY_REPEAT == 0 => {
                        // También en una presentación: la estrella es la respuesta.
                        with(hwnd, |v| v.ui.fader.activity(Instant::now()));
                        arm_ui_timer(hwnd);
                        send(hwnd, if shift { Command::ToggleFavorites(Instant::now()) } else { Command::Favorite });
                    }
                    VK_DELETE if lp.0 & KEY_REPEAT == 0 => {
                        with(hwnd, |v| v.ui.menu = None);
                        send(hwnd, Command::Delete(Instant::now()));
                    }
                    VK_Z if ctrl && lp.0 & KEY_REPEAT == 0 => send(hwnd, Command::Undo),
                    VK_C if ctrl && lp.0 & KEY_REPEAT == 0 => send(hwnd, Command::Do(Action::CopyImage)),
                    VK_T if !ctrl && lp.0 & KEY_REPEAT == 0 => send(hwnd, Command::ToggleStrip),
                    VK_L if !ctrl && lp.0 & KEY_REPEAT == 0 => send(hwnd, Command::ToggleClipping(Instant::now())),
                    VK_E if ctrl && shift && lp.0 & KEY_REPEAT == 0 => send(hwnd, Command::Do(Action::Reveal)),
                    VK_0 | VK_NUMPAD0 if !ctrl => send(hwnd, Command::Fit),
                    VK_1 | VK_NUMPAD1 if !ctrl => send(hwnd, Command::ZoomTo(1.0)),
                    VK_F4 if lp.0 & KEY_REPEAT == 0 => send(hwnd, Command::ToggleFocus(Instant::now())),
                    VK_E if !ctrl && lp.0 & KEY_REPEAT == 0 => send(hwnd, Command::ToggleFocus(Instant::now())),
                    VK_I if !ctrl && lp.0 & KEY_REPEAT == 0 => send(hwnd, Command::ToggleInfo),
                    VK_O if ctrl => drop(PostMessageW(Some(hwnd), WM_OPEN_DIALOG, WPARAM(0), LPARAM(0))),
                    _ => {}
                }
                return LRESULT(0);
            }
            WM_OPEN_DIALOG => {
                if let Ok(files) = open_dialog(hwnd) {
                    send(hwnd, Command::OpenAll(files));
                }
                return LRESULT(0);
            }
            WM_DROPFILES => {
                send(hwnd, Command::OpenAll(dropped_files(HDROP(wp.0 as _))));
                return LRESULT(0);
            }
            WM_MOVE => check_screen(hwnd, false),
            WM_DISPLAYCHANGE => check_screen(hwnd, true),
            WM_DPICHANGED => {
                let r = *(lp.0 as *const RECT);
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
                return LRESULT(0);
            }
            // Alt+F4 y la barra de tareas también deben terminar lo pendiente.
            WM_CLOSE => {
                send(hwnd, Command::Close);
                return LRESULT(0);
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                return LRESULT(0);
            }
            _ => {}
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}

pub fn run(file: Option<PathBuf>, bench: bool) -> Result<()> {
    let (tx, inbox) = channel();
    let mail = Mailbox { tx, hwnd: Arc::default() };
    // SAFETY: inicialización de la ventana en el hilo principal.
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let mut cursor = POINT::default();
        let _ = GetCursorPos(&mut cursor);
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let monitor = MonitorFromPoint(cursor, MONITOR_DEFAULTTOPRIMARY);
        let _ = GetMonitorInfoW(monitor, &mut info);
        let (screen, work) = (info.rcMonitor, info.rcWork);

        let fit =
            Detail::Fit { w: (screen.right - screen.left).max(1) as u32, h: (screen.bottom - screen.top).max(1) as u32 };
        let to = mail.clone();
        let pool = Pool::new(2, Arc::new(move |d| to.send(Event::Done(d))));
        read_screen(monitor, mail.clone());
        let to = mail.clone();
        let info = Pool::start(
            1,
            true,
            |j: &InfoJob| metadata::inspect(&j.path, &j.pic, j.full),
            move |j, r| r.into_iter().for_each(|i| to.send(Event::Info(j.path.clone(), Box::new(i)))),
        );
        let to = mail.clone();
        let thumb_pool = Pool::start(
            2,
            true,
            |(e, side): &(Entry, u32)| thumbnail(e, *side).map(Arc::new),
            move |(e, _), r| to.send(Event::Thumb(e, r.flatten())),
        );
        let store = std::thread::spawn(|| match store::data_dir() {
            Some(dir) => Store::load(dir.join("dioptra.json")),
            None => Store::default(),
        });
        let to = mail.clone();
        let watcher = Pool::start(
            1,
            true,
            |(dir, modified): &(PathBuf, u64)| has_changed(dir, *modified),
            move |_, changed| {
                if changed == Some(true) {
                    to.send(Event::Changed);
                }
            },
        );
        let saver = Pool::start(1, false, |s: &Store| s.save().is_ok(), |_, _| {});
        let to = mail.clone();
        let actions = Pool::start(
            1,
            false,
            |(action, path, turns): &(Action, PathBuf, u8)| shell::perform(*action, path, *turns),
            move |_, r| to.send(Event::Reply(r.unwrap_or(Reply::Notice(text::NOT_DONE)))),
        );
        let mut app = App::new(fit);
        // La foto se empieza a decodificar antes de crear la ventana.
        let mut start = Vec::new();
        if let Some(f) = file {
            for e in app.run(Command::Open(std::path::absolute(&f).unwrap_or(f))) {
                match e {
                    Effect::SetWanted(keys) => pool.set_wanted(keys),
                    e => start.push(e),
                }
            }
        }

        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let name = instance::name();
        // Recurso 1, incrustado por `build.rs`. Sin él, Windows usa su icono genérico.
        let icon = |side| {
            let h = LoadImageW(Some(instance), PCWSTR(1 as _), IMAGE_ICON, side, side, LR_DEFAULTCOLOR);
            h.map(|h| HICON(h.0)).unwrap_or_default()
        };
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hbrBackground: CreateSolidBrush(COLORREF(0x161312)),
            hIcon: icon(GetSystemMetrics(SM_CXICON)),
            hIconSm: icon(GetSystemMetrics(SM_CXSMICON)),
            lpszClassName: PCWSTR(name.as_ptr()),
            ..Default::default()
        };
        RegisterClassExW(&class);
        let (w, h) = ((work.right - work.left) * 3 / 4, (work.bottom - work.top) * 3 / 4);
        // Una sobre otra, la última taparía a las demás.
        let margin = ((work.right - work.left - w) / 2, (work.bottom - work.top - h) / 2);
        let step = 32 * GetDpiForSystem() as i32 / 96;
        let away = instance::cascade(if bench { 0 } else { instance::slot() }, step, margin);
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            &name,
            w!("Dioptra"),
            WS_OVERLAPPEDWINDOW,
            work.left + margin.0 + away.0,
            work.top + margin.1 + away.1,
            w,
            h,
            None,
            None,
            Some(instance),
            None,
        )?;
        // Se lee mientras se crea la ventana y se decodifica la foto.
        app.set_store(store.join().unwrap_or_default());
        text::set_language(app.store.language());
        if !bench {
            SetTimer(Some(hwnd), TIMER_WATCH, WATCH_MS, None);
        }
        let bench = bench.then(Bench::default);
        let mail_hwnd = mail.hwnd.clone();
        let viewer = Box::new(RefCell::new(Viewer { app, pool, info, saver, watcher, actions, recycling: Vec::new(), thumbs: Thumbs::default(), thumb_pool, thumbs_asked: Vec::new(), screen: None, monitor, mail, inbox, renderer: None, waiting: None, ui: Ui::new(Instant::now()), ui_timer: false, tracking: false, started: false, drag: None, placement: None, bench }));
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, &raw const *viewer as isize);
        mail_hwnd.store(hwnd.0 as isize, Ordering::Release);

        // Sombra y esquinas redondeadas de Windows 11 en una ventana sin bordes.
        let _ = DwmExtendFrameIntoClientArea(hwnd, &MARGINS { cyBottomHeight: 1, ..Default::default() });
        let corner = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&raw const corner).cast(),
            size_of_val(&corner) as u32,
        );
        let _ = SetWindowPos(
            hwnd,
            None,
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
        DragAcceptFiles(hwnd, true);
        let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
        send(hwnd, Command::Resized(client_size(hwnd)));
        perform(hwnd, start);
        arm_ui_timer(hwnd);
        // Recoge lo que terminó antes de existir la ventana.
        drain(hwnd);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        // La ventana ya no está, pero lo eliminado tiene que llegar a la Papelera.
        let v = &mut *viewer.borrow_mut();
        v.recycling.drain(..).for_each(|t| drop(t.join()));
        while let Ok(e) = v.inbox.try_recv() {
            if let Event::Recycled(p, r) = e {
                v.app.run(Command::Recycled(p, r, Instant::now()));
            }
        }
        // Los últimos cambios no pueden depender de un hilo que termina con el programa.
        let _ = v.app.store.save();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_move_through_the_folder() {
        for shift in [false, true] {
            assert!(matches!(navigation(VK_RIGHT, shift), Some(Command::Next)));
            assert!(matches!(navigation(VK_LEFT, shift), Some(Command::Prev)));
            assert!(matches!(navigation(VK_HOME, shift), Some(Command::First)));
            assert!(matches!(navigation(VK_END, shift), Some(Command::Last)));
            assert!(navigation(VK_I, shift).is_none());
        }
        assert!(matches!(navigation(VK_SPACE, false), Some(Command::Next)));
        assert!(matches!(navigation(VK_SPACE, true), Some(Command::Prev)));
    }
}
