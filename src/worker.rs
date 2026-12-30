//! Hilos que decodifican. Solo cuenta la última lista de fotos pedida.

use std::os::windows::fs::MetadataExt;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};

use crate::cache::Key;
use crate::decode::{DecodeError, Picture, decode};
use crate::folder::is_cloud_only;

/// Lado máximo de una textura en cualquier gráfica compatible con Direct3D 11.
pub const MAX_SIDE: u32 = 16384;

/// Descargas de la nube simultáneas. Esperan a la red, casi sin usar el procesador.
const DOWNLOADS: usize = 4;

pub struct Done {
    pub key: Key,
    pub result: Result<Arc<Picture>, DecodeError>,
}

type Notify = Arc<dyn Fn(Done) + Send + Sync>;
type Decoder = Arc<dyn Fn(&Key) -> Result<Picture, DecodeError> + Send + Sync>;

/// Formatos cuyo códec de Windows ya reparte cada foto entre todos los núcleos: dos a la vez se estorban.
fn is_heavy(k: &Key) -> bool {
    k.path.extension().is_some_and(|e| ["heic", "heif"].iter().any(|x| e.eq_ignore_ascii_case(x)))
}

struct State<K> {
    /// Última lista pedida.
    wanted: Vec<K>,
    /// Cuántas de las primeras de `wanted` pueden tardar mucho.
    slow_ok: usize,
    pending: Vec<K>,
    /// Trabajos lentos, para los hilos reservados a ellos.
    slow: Vec<K>,
    running: Vec<K>,
    /// Los de `running` que esperan a la red en vez de usar el procesador.
    downloading: Vec<K>,
    /// Trabajos sin terminar, aviso incluido.
    busy: usize,
    quit: bool,
}

type Check<K> = fn(&K) -> bool;
type Shared<K> = Arc<(Mutex<State<K>>, Condvar)>;

pub struct Pool<K = Key> {
    shared: Shared<K>,
}

impl Pool {
    pub fn new(threads: usize, notify: Notify) -> Pool {
        // Una descarga lenta no debe impedir ver las fotos que ya están en el disco.
        let cloud = |k: &Key| std::fs::metadata(&k.path).is_ok_and(|m| is_cloud_only(m.file_attributes()));
        Pool::with_lanes(threads, notify, Arc::new(|k: &Key| decode(&k.path, k.detail, MAX_SIDE)), cloud)
    }

    /// `slow` separa los trabajos que pueden tardar mucho, para que no ocupen los hilos normales.
    pub fn with_lanes(threads: usize, notify: Notify, decoder: Decoder, slow: fn(&Key) -> bool) -> Pool {
        Pool::spawn(
            (threads, DOWNLOADS),
            false,
            (slow, is_heavy),
            move |k| decoder(k).map(Arc::new),
            move |key, r| notify(Done { key, result: r.unwrap_or(Err(DecodeError::Corrupt)) }),
        )
    }

    #[cfg(test)]
    fn with_decoder(threads: usize, notify: Notify, decoder: Decoder) -> Pool {
        Pool::with_lanes(threads, notify, decoder, |_| false)
    }
}

impl<K: Clone + PartialEq + Send + 'static> Pool<K> {
    /// `background`: cede el procesador a los hilos que cargan fotos.
    /// `notify` recibe `None` si el trabajo falló de forma inesperada.
    pub fn start<T: 'static>(
        threads: usize,
        background: bool,
        work: impl Fn(&K) -> T + Send + Sync + 'static,
        notify: impl Fn(K, Option<T>) + Send + Sync + 'static,
    ) -> Pool<K> {
        Pool::spawn((threads, 0), background, (|_| false, |_| false), work, notify)
    }

    fn spawn<T: 'static>(
        (normal, slow): (usize, usize),
        background: bool,
        (is_slow, is_heavy): (Check<K>, Check<K>),
        work: impl Fn(&K) -> T + Send + Sync + 'static,
        notify: impl Fn(K, Option<T>) + Send + Sync + 'static,
    ) -> Pool<K> {
        let (wanted, pending) = (Vec::new(), Vec::new());
        let state = State { wanted, slow_ok: 0, pending, slow: Vec::new(), running: Vec::new(), downloading: Vec::new(), busy: 0, quit: false };
        let shared = Arc::new((Mutex::new(state), Condvar::new()));
        let job = Arc::new((work, notify));
        for i in 0..normal + slow {
            let lane = if i < normal { Lane::Normal(is_slow, is_heavy) } else { Lane::Slow };
            let (shared, job) = (shared.clone(), job.clone());
            std::thread::spawn(move || {
                if background {
                    // SAFETY: cambia solo la prioridad de este hilo.
                    let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
                }
                run(&shared, lane, &job.0, &job.1)
            });
        }
        Pool { shared }
    }

    /// Espera a que termine todo, avisos incluidos. Devuelve `false` si se agota el tiempo.
    pub fn finish(&self, limit: Duration) -> bool {
        let s = self.shared.0.lock().unwrap();
        let unfinished = |s: &mut State<K>| s.busy > 0 || !s.pending.is_empty() || !s.slow.is_empty();
        !self.shared.1.wait_timeout_while(s, limit, unfinished).unwrap().1.timed_out()
    }

    /// Como `set_wanted`, pero solo las `slow_ok` primeras pueden descargarse de la nube.
    pub fn set_wanted_limited(&self, keys: Vec<K>, slow_ok: usize) {
        let mut s = self.shared.0.lock().unwrap();
        s.pending = keys.iter().filter(|k| !s.running.contains(k)).cloned().collect();
        s.slow.clear();
        s.slow_ok = slow_ok.min(keys.len());
        s.wanted = keys;
        self.shared.1.notify_all();
    }

    /// Añade un trabajo sin quitar los que esperan.
    pub fn push(&self, key: K) {
        self.shared.0.lock().unwrap().pending.push(key);
        self.shared.1.notify_all();
    }

    /// Reemplaza todo lo pendiente. Lo que ya está en marcha termina.
    pub fn set_wanted(&self, keys: Vec<K>) {
        self.set_wanted_limited(keys, usize::MAX);
    }
}

impl<K> Drop for Pool<K> {
    fn drop(&mut self) {
        self.shared.0.lock().unwrap().quit = true;
        self.shared.1.notify_all();
    }
}

enum Lane<K> {
    /// Aparta los trabajos lentos, según la primera función. La segunda dice cuáles ocupan todo el procesador.
    Normal(Check<K>, Check<K>),
    Slow,
}

impl<K: PartialEq> Lane<K> {
    /// Hay un trabajo que este hilo puede empezar.
    fn ready(&self, s: &State<K>) -> bool {
        let Lane::Normal(_, is_heavy) = self else { return !s.slow.is_empty() };
        let Some(next) = s.pending.first() else { return false };
        // La foto que se está viendo nunca espera a otra.
        if s.wanted[..s.slow_ok].contains(next) {
            return true;
        }
        let mut others = s.running.iter().filter(|k| !s.downloading.contains(k)).peekable();
        others.peek().is_none() || !is_heavy(next) && !others.any(is_heavy)
    }

    fn queue<'a>(&self, s: &'a mut State<K>) -> &'a mut Vec<K> {
        if let Lane::Normal(..) = self { &mut s.pending } else { &mut s.slow }
    }
}

fn run<K: Clone + PartialEq, T>(
    shared: &Shared<K>,
    lane: Lane<K>,
    work: &impl Fn(&K) -> T,
    notify: &impl Fn(K, Option<T>),
) {
    loop {
        let key = {
            let mut s = shared.1.wait_while(shared.0.lock().unwrap(), |s| !lane.ready(s) && !s.quit).unwrap();
            if s.quit {
                return;
            }
            let key = lane.queue(&mut s).remove(0);
            s.running.push(key.clone());
            if let Lane::Slow = lane {
                s.downloading.push(key.clone());
            }
            s.busy += 1;
            key
        };
        if let Lane::Normal(is_slow, _) = lane
            && is_slow(&key)
        {
            let mut s = shared.0.lock().unwrap();
            s.running.retain(|k| *k != key);
            s.busy -= 1;
            // Pudo dejar de hacer falta mientras se comprobaba, o ser una vecina que acaba de irse a la nube.
            if s.wanted[..s.slow_ok].contains(&key) {
                s.slow.push(key);
            }
            shared.1.notify_all();
            continue;
        }
        // Un fallo inesperado en un archivo no debe dejar el visor sin hilos.
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&key)));
        {
            let mut s = shared.0.lock().unwrap();
            s.running.retain(|k| *k != key);
            s.downloading.retain(|k| *k != key);
        }
        notify(key, result.ok());
        shared.0.lock().unwrap().busy -= 1;
        shared.1.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::{ColorSource, Detail};
    use std::sync::mpsc;
    use std::time::Duration;

    fn key(i: usize) -> Key {
        Key { path: format!("{i}").into(), detail: Detail::Full }
    }
    fn pic() -> Picture {
        Picture { w: 1, h: 1, bgra: vec![0; 4], full_w: 1, full_h: 1, color: ColorSource::Srgb, reduced: false }
    }
    const WAIT: Duration = Duration::from_secs(5);

    /// Un hilo cuyo decodificador espera permiso para terminar cada trabajo.
    fn gated() -> (Pool, mpsc::Receiver<Key>, mpsc::Sender<()>, mpsc::Receiver<Done>) {
        let (started, on_start) = mpsc::channel();
        let (go, gate) = mpsc::channel::<()>();
        let (done, on_done) = mpsc::channel();
        let gate = Mutex::new(gate);
        let pool = Pool::with_decoder(
            1,
            Arc::new(move |d| drop(done.send(d))),
            Arc::new(move |k: &Key| {
                started.send(k.clone()).unwrap();
                gate.lock().unwrap().recv_timeout(WAIT).unwrap();
                Ok(pic())
            }),
        );
        (pool, on_start, go, on_done)
    }

    #[test]
    fn superseded_work_is_skipped() {
        let (pool, started, go, done) = gated();
        pool.set_wanted(vec![key(0)]);
        assert_eq!(started.recv_timeout(WAIT).unwrap(), key(0));
        for i in 1..=50 {
            pool.set_wanted(vec![key(i)]);
        }
        go.send(()).unwrap();
        go.send(()).unwrap();
        // El resultado tardío conserva su propia clave.
        assert_eq!(done.recv_timeout(WAIT).unwrap().key, key(0));
        assert_eq!(done.recv_timeout(WAIT).unwrap().key, key(50));
        assert_eq!(started.try_iter().collect::<Vec<_>>(), [key(50)]);
    }

    #[test]
    fn work_in_progress_is_not_repeated() {
        let (pool, started, go, done) = gated();
        pool.set_wanted(vec![key(0)]);
        started.recv_timeout(WAIT).unwrap();
        pool.set_wanted(vec![key(0), key(1)]);
        go.send(()).unwrap();
        go.send(()).unwrap();
        assert_eq!(done.recv_timeout(WAIT).unwrap().key, key(0));
        assert_eq!(done.recv_timeout(WAIT).unwrap().key, key(1));
    }

    #[test]
    fn real_decoder_reports_errors() {
        let (tx, rx) = mpsc::channel();
        let pool = Pool::new(2, Arc::new(move |d| drop(tx.send(d))));
        pool.set_wanted(vec![Key { path: "Z:/no/existe.jpg".into(), detail: Detail::Full }]);
        assert_eq!(rx.recv_timeout(WAIT).unwrap().result.err(), Some(DecodeError::Missing));
    }

    #[test]
    fn panic_in_decoder_does_not_kill_the_thread() {
        let (tx, rx) = mpsc::channel();
        let pool = Pool::with_decoder(
            1,
            Arc::new(move |d| drop(tx.send(d))),
            Arc::new(|k: &Key| if *k == key(0) { panic!("simulado") } else { Ok(pic()) }),
        );
        pool.set_wanted(vec![key(0), key(1)]);
        assert_eq!(rx.recv_timeout(WAIT).unwrap().result.err(), Some(DecodeError::Corrupt));
        assert!(rx.recv_timeout(WAIT).unwrap().result.is_ok());
    }

    #[test]
    fn slow_downloads_do_not_block_local_photos() {
        let (tx, rx) = mpsc::channel();
        let (go, gate) = mpsc::channel::<()>();
        let gate = Mutex::new(gate);
        let pool = Pool::with_lanes(
            1,
            Arc::new(move |d| drop(tx.send(d))),
            Arc::new(move |k: &Key| {
                if *k == key(1) || *k == key(2) {
                    let _ = gate.lock().unwrap().recv_timeout(WAIT);
                }
                Ok(pic())
            }),
            |k| *k == key(1) || *k == key(2),
        );
        pool.set_wanted(vec![key(1)]);
        std::thread::sleep(Duration::from_millis(50));
        pool.set_wanted(vec![key(2)]);
        std::thread::sleep(Duration::from_millis(50));
        pool.set_wanted(vec![key(3)]);
        assert_eq!(rx.recv_timeout(Duration::from_secs(1)).map(|d| d.key), Ok(key(3)));
        go.send(()).unwrap();
        assert_eq!(rx.recv_timeout(WAIT).unwrap().key, key(1), "la descarga también termina");
    }

    #[test]
    fn finish_waits_for_the_notification() {
        let count = Arc::new(Mutex::new(0));
        let c = count.clone();
        let nap = || std::thread::sleep(Duration::from_millis(60));
        let pool = Pool::start(1, false, move |_: &u8| nap(), move |_, _| {
            nap();
            *c.lock().unwrap() += 1;
        });
        assert!(pool.finish(WAIT), "sin trabajo no espera");
        pool.set_wanted(vec![1, 2]);
        assert!(!pool.finish(Duration::from_millis(5)));
        assert!(pool.finish(WAIT));
        assert_eq!(*count.lock().unwrap(), 2);
    }

    #[test]
    fn neighbors_freed_to_the_cloud_are_not_downloaded() {
        let (tx, rx) = mpsc::channel();
        // La 1 y la 2 resultan estar solo en la nube.
        let pool = Pool::with_lanes(
            1,
            Arc::new(move |d| drop(tx.send(d))),
            Arc::new(|_: &Key| Ok(pic())),
            |k| *k == key(1) || *k == key(2),
        );
        pool.set_wanted_limited(vec![key(1), key(2), key(3)], 1);
        assert!(pool.finish(WAIT));
        let mut got: Vec<_> = rx.try_iter().map(|d| d.key.path).collect();
        got.sort();
        assert_eq!(got, [key(1).path, key(3).path], "solo se descarga la que se está viendo");
        pool.set_wanted_limited(vec![key(2)], 1);
        assert_eq!(rx.recv_timeout(WAIT).unwrap().key, key(2));
    }

    #[test]
    fn pushed_jobs_all_run_in_order() {
        let (tx, rx) = mpsc::channel();
        let pool = Pool::start(1, false, |_: &u8| std::thread::sleep(Duration::from_millis(30)), move |k, _| tx.send(k).unwrap());
        [1, 2, 3].into_iter().for_each(|k| pool.push(k));
        assert!(pool.finish(WAIT));
        assert_eq!(rx.try_iter().collect::<Vec<_>>(), [1, 2, 3]);
    }

    type Gate = (Mutex<Vec<String>>, Condvar);

    /// Dos hilos que anuncian cada trabajo y esperan permiso, dado por nombre, para terminarlo.
    fn two_gated() -> (Pool, mpsc::Receiver<String>, Arc<Gate>) {
        let (started, on_start) = mpsc::channel();
        let gate = Arc::new((Mutex::new(Vec::<String>::new()), Condvar::new()));
        let inner = gate.clone();
        let decoder = move |k: &Key| {
            let name = k.path.to_string_lossy().into_owned();
            started.send(name.clone()).unwrap();
            drop(inner.1.wait_while(inner.0.lock().unwrap(), |open| !open.contains(&name)).unwrap());
            Ok(pic())
        };
        (Pool::with_decoder(2, Arc::new(|_| ()), Arc::new(decoder)), on_start, gate)
    }
    fn named(names: &[&str]) -> Vec<Key> {
        names.iter().map(|n| Key { path: n.into(), detail: Detail::Full }).collect()
    }
    fn open(gate: &Gate, name: &str) {
        gate.0.lock().unwrap().push(name.into());
        gate.1.notify_all();
    }
    const SHORT: Duration = Duration::from_millis(150);

    #[test]
    fn a_heic_gets_the_whole_processor() {
        let (pool, started, gate) = two_gated();
        pool.set_wanted_limited(named(&["1.HEIC", "2.heic", "3.heic"]), 1);
        assert_eq!(started.recv_timeout(WAIT).unwrap(), "1.HEIC");
        assert!(started.recv_timeout(SHORT).is_err(), "la vecina espera");
        open(&gate, "1.HEIC");
        assert_eq!(started.recv_timeout(WAIT).unwrap(), "2.heic");
        assert!(started.recv_timeout(SHORT).is_err(), "las vecinas, de una en una");
        open(&gate, "2.heic");
        assert_eq!(started.recv_timeout(WAIT).unwrap(), "3.heic");
        open(&gate, "3.heic");
        assert!(pool.finish(WAIT));
    }

    #[test]
    fn the_visible_photo_never_waits_for_a_heic_neighbor() {
        let (pool, started, gate) = two_gated();
        pool.set_wanted_limited(named(&["2.heic"]), 0);
        assert_eq!(started.recv_timeout(WAIT).unwrap(), "2.heic");
        pool.set_wanted_limited(named(&["5.heic", "6.heic"]), 1);
        assert_eq!(started.recv_timeout(WAIT).unwrap(), "5.heic");
        ["2.heic", "5.heic", "6.heic"].iter().for_each(|n| open(&gate, n));
        assert!(pool.finish(WAIT));
    }

    #[test]
    fn other_formats_still_load_two_at_once() {
        let (pool, started, gate) = two_gated();
        pool.set_wanted_limited(named(&["1.jpg", "2.jpg"]), 1);
        assert_eq!(started.recv_timeout(WAIT).unwrap(), "1.jpg");
        assert_eq!(started.recv_timeout(WAIT).unwrap(), "2.jpg");
        ["1.jpg", "2.jpg"].iter().for_each(|n| open(&gate, n));
        assert!(pool.finish(WAIT));
    }

    #[test]
    fn a_heic_download_does_not_hold_the_neighbors() {
        let (started, on_start) = mpsc::channel();
        let (go, gate) = mpsc::channel::<()>();
        let gate = Mutex::new(gate);
        let decoder = move |k: &Key| {
            started.send(k.path.clone()).unwrap();
            if k.path.as_os_str() == "nube.heic" {
                gate.lock().unwrap().recv().unwrap();
            }
            Ok(pic())
        };
        let pool = Pool::with_lanes(2, Arc::new(|_| ()), Arc::new(decoder), |k| k.path.as_os_str() == "nube.heic");
        pool.set_wanted_limited(named(&["nube.heic", "2.heic"]), 1);
        let mut got = [on_start.recv_timeout(WAIT).unwrap(), on_start.recv_timeout(WAIT).unwrap()];
        got.sort();
        assert_eq!(got, ["2.heic", "nube.heic"].map(std::path::PathBuf::from));
        go.send(()).unwrap();
        assert!(pool.finish(WAIT));
    }
}
