//! Qué fotos hacen falta y cuáles se conservan en memoria.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::decode::{Detail, Picture};
use crate::folder::Entry;

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct Key {
    pub path: PathBuf,
    pub detail: Detail,
}

/// Claves en orden de prioridad: la actual, siguiente, anterior y la segunda siguiente.
/// `fit` da el tamaño de pantalla para cada foto, que depende de su giro.
/// Las vecinas que solo están en la nube se omiten para no descargarlas.
pub fn wanted(entries: &[Entry], index: usize, fit: impl Fn(&Path) -> Detail, zoomed: bool) -> Vec<Key> {
    let mut keys = Vec::new();
    for delta in [0, 1, -1, 2] {
        let Some(e) = index.checked_add_signed(delta).and_then(|i| entries.get(i)) else { continue };
        if delta != 0 && e.cloud_only {
            continue;
        }
        keys.push(Key { path: e.path.clone(), detail: fit(&e.path) });
        if delta == 0 && zoomed {
            keys.push(Key { path: e.path.clone(), detail: Detail::Full });
        }
    }
    keys
}

pub struct Cache {
    budget: usize,
    /// De la más antigua a la más reciente.
    items: Vec<(Key, Arc<Picture>)>,
}

impl Cache {
    /// `budget` limita las fotos a tamaño de pantalla. Las completas viven solo mientras se piden.
    pub fn new(budget: usize) -> Cache {
        Cache { budget, items: Vec::new() }
    }

    pub fn get(&self, key: &Key) -> Option<Arc<Picture>> {
        self.items.iter().find(|(k, _)| k == key).map(|(_, p)| p.clone())
    }

    pub fn insert(&mut self, key: Key, pic: Arc<Picture>, wanted: &[Key]) {
        self.items.retain(|(k, _)| *k != key);
        self.items.push((key, pic));
        self.trim(wanted);
    }

    /// Olvida todas las versiones de una foto.
    pub fn remove(&mut self, path: &Path) {
        self.items.retain(|(k, _)| k.path != path);
    }

    /// Libera primero lo que no se pide y nunca la foto actual (`wanted[0]`).
    pub fn trim(&mut self, wanted: &[Key]) {
        let rank = |k: &Key| wanted.iter().position(|w| w == k);
        self.items.retain(|(k, _)| k.detail != Detail::Full || rank(k).is_some());
        loop {
            let fit = self.items.iter().enumerate().filter(|(_, (k, _))| k.detail != Detail::Full);
            let used: usize = fit.clone().map(|(_, (_, p))| p.bgra.len()).sum();
            if used <= self.budget {
                return;
            }
            let unwanted = fit.clone().find(|(_, (k, _))| rank(k).is_none());
            let victim = unwanted.or_else(|| fit.max_by_key(|(_, (k, _))| rank(k)).filter(|(_, (k, _))| rank(k) != Some(0)));
            let Some((i, _)) = victim else { return };
            self.items.remove(i);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::ColorSource;

    const FIT: Detail = Detail::Fit { w: 1920, h: 1200 };

    fn entries(n: usize, cloud: &[usize]) -> Vec<Entry> {
        (0..n).map(|i| Entry { path: format!("{i}").into(), size: 1, modified: 0, cloud_only: cloud.contains(&i) }).collect()
    }
    fn key(i: usize, detail: Detail) -> Key {
        Key { path: format!("{i}").into(), detail }
    }
    fn fits(ids: &[usize]) -> Vec<Key> {
        ids.iter().map(|i| key(*i, FIT)).collect()
    }
    fn pic(bytes: usize) -> Arc<Picture> {
        let bgra = vec![0; bytes];
        Arc::new(Picture { w: 1, h: 1, bgra, full_w: 1, full_h: 1, color: ColorSource::Srgb, reduced: false })
    }

    #[test]
    fn wanted_order() {
        let e = entries(10, &[]);
        assert_eq!(wanted(&e, 5, |_| FIT, false), fits(&[5, 6, 4, 7]));
        assert_eq!(wanted(&e, 0, |_| FIT, false), fits(&[0, 1, 2]));
        assert_eq!(wanted(&e, 9, |_| FIT, false), fits(&[9, 8]));
        assert_eq!(wanted(&[], 0, |_| FIT, false), []);
        let z = wanted(&e, 5, |_| FIT, true);
        assert_eq!(z[..3], [key(5, FIT), key(5, Detail::Full), key(6, FIT)]);
        assert_eq!(z.len(), 5);
    }

    #[test]
    fn never_prefetches_cloud() {
        let e = entries(10, &[4, 5, 6]);
        assert_eq!(wanted(&e, 5, |_| FIT, false), fits(&[5, 7]));
    }

    #[test]
    fn eviction_keeps_wanted() {
        let mut c = Cache::new(300);
        let w = fits(&[5, 6, 4]);
        c.insert(key(1, FIT), pic(100), &fits(&[1]));
        c.insert(key(2, FIT), pic(100), &fits(&[2]));
        c.insert(key(5, FIT), pic(100), &w);
        c.insert(key(6, FIT), pic(100), &w);
        assert!(c.get(&key(1, FIT)).is_none(), "sale primero la más antigua");
        assert!(c.get(&key(2, FIT)).is_some());
        c.insert(key(4, FIT), pic(100), &w);
        assert!(c.get(&key(2, FIT)).is_none());
        for k in &w {
            assert!(c.get(k).is_some());
        }
    }

    #[test]
    fn current_survives_even_over_budget() {
        let mut c = Cache::new(50);
        let w = fits(&[5, 6]);
        c.insert(key(5, FIT), pic(100), &w);
        c.insert(key(6, FIT), pic(100), &w);
        assert!(c.get(&key(5, FIT)).is_some());
        assert!(c.get(&key(6, FIT)).is_none());
    }

    #[test]
    fn full_size_only_lives_while_wanted() {
        let mut c = Cache::new(100);
        let zoomed = [key(5, FIT), key(5, Detail::Full)];
        c.insert(key(5, FIT), pic(100), &zoomed);
        c.insert(key(5, Detail::Full), pic(5000), &zoomed);
        assert!(c.get(&key(5, FIT)).is_some() && c.get(&key(5, Detail::Full)).is_some());
        c.trim(&fits(&[6, 5]));
        assert!(c.get(&key(5, Detail::Full)).is_none());
        assert!(c.get(&key(5, FIT)).is_some());
    }
}
