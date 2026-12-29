//! Hilos que decodifican. Solo cuenta la última lista de fotos pedida.

use std::sync::{Arc, Condvar, Mutex};

use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};

use crate::cache::Key;
use crate::decode::{DecodeError, Picture, decode};

/// Lado máximo de una textura en cualquier gráfica compatible con Direct3D 11.
pub const MAX_SIDE: u32 = 16384;

pub struct Done {
    pub key: Key,
    pub result: Result<Arc<Picture>, DecodeError>,
}

type Notify = Arc<dyn Fn(Done) + Send + Sync>;
type Decoder = Arc<dyn Fn(&Key) -> Result<Picture, DecodeError> + Send + Sync>;

struct State<K> {
    pending: Vec<K>,
    running: Vec<K>,
    quit: bool,
}

type Shared<K> = Arc<(Mutex<State<K>>, Condvar)>;

pub struct Pool<K = Key> {
    shared: Shared<K>,
}

impl Pool {
    pub fn new(threads: usize, notify: Notify) -> Pool {
        Pool::with_decoder(threads, notify, Arc::new(|k: &Key| decode(&k.path, k.detail, MAX_SIDE)))
    }

    pub fn with_decoder(threads: usize, notify: Notify, decoder: Decoder) -> Pool {
        Pool::start(
            threads,
            false,
            move |k| decoder(k).map(Arc::new),
            move |key, r| notify(Done { key, result: r.unwrap_or(Err(DecodeError::Corrupt)) }),
        )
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
        let state = State { pending: Vec::new(), running: Vec::new(), quit: false };
        let shared = Arc::new((Mutex::new(state), Condvar::new()));
        let job = Arc::new((work, notify));
        for _ in 0..threads {
            let (shared, job) = (shared.clone(), job.clone());
            std::thread::spawn(move || {
                if background {
                    // SAFETY: cambia solo la prioridad de este hilo.
                    let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
                }
                run(&shared, &job.0, &job.1)
            });
        }
        Pool { shared }
    }

    /// Reemplaza todo lo pendiente. Lo que ya está en marcha termina.
    pub fn set_wanted(&self, keys: Vec<K>) {
        let mut s = self.shared.0.lock().unwrap();
        s.pending = keys.into_iter().filter(|k| !s.running.contains(k)).collect();
        self.shared.1.notify_all();
    }
}

impl<K> Drop for Pool<K> {
    fn drop(&mut self) {
        self.shared.0.lock().unwrap().quit = true;
        self.shared.1.notify_all();
    }
}

fn run<K: Clone + PartialEq, T>(shared: &Shared<K>, work: &impl Fn(&K) -> T, notify: &impl Fn(K, Option<T>)) {
    loop {
        let key = {
            let mut s = shared.1.wait_while(shared.0.lock().unwrap(), |s| s.pending.is_empty() && !s.quit).unwrap();
            if s.quit {
                return;
            }
            let key = s.pending.remove(0);
            s.running.push(key.clone());
            key
        };
        // Un fallo inesperado en un archivo no debe dejar el visor sin hilos.
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&key)));
        shared.0.lock().unwrap().running.retain(|k| *k != key);
        notify(key, result.ok());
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
}
