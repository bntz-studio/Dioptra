//! Favoritos, rotaciones y ajustes, en un JSON del usuario. Nunca toca las fotos.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use crate::text::Language;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Data {
    favorites: BTreeSet<String>,
    /// Cuartos de vuelta en sentido horario: 1 a 3.
    rotations: BTreeMap<String, u8>,
    /// Con otro nombre que antes: entonces empezaba oculta y ahora, visible.
    #[serde(rename = "histogram")]
    info: bool,
    strip: bool,
    by_date: bool,
    /// `None`: guardado por una versión que solo hablaba español.
    language: Option<Language>,
}

impl Default for Data {
    fn default() -> Data {
        Data { favorites: BTreeSet::new(), rotations: BTreeMap::new(), info: true, strip: false, by_date: false, language: None }
    }
}

#[derive(Clone, Default)]
pub struct Store {
    data: Data,
    /// `None`: solo en memoria.
    file: Option<PathBuf>,
    /// El archivo existe pero no se pudo leer: escribirlo borraría lo guardado.
    unreadable: bool,
    version: u64,
    /// Última versión escrita y sus datos, compartidos entre copias.
    saved: Arc<Mutex<(u64, Data)>>,
}

/// Lo guardado en el disco, y con qué versión se comparó.
pub struct Shared {
    data: Data,
    version: u64,
}

impl PartialEq for Store {
    fn eq(&self, o: &Store) -> bool {
        self.version == o.version
    }
}

/// Carpeta de datos del visor.
pub fn data_dir() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Dioptra"))
}

fn key(p: &Path) -> String {
    p.to_string_lossy().to_lowercase()
}

fn with_suffix(file: &Path, suffix: &str) -> PathBuf {
    let mut name = file.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

impl Store {
    pub fn load(file: PathBuf) -> Store {
        Store::load_with(file, Language::of_windows())
    }

    /// `system` es el idioma de quien aún no tiene nada guardado.
    fn load_with(file: PathBuf, system: Language) -> Store {
        let mut s = Store::default();
        s.data.language = Some(system);
        match std::fs::read(&file) {
            Ok(bytes) => match serde_json::from_slice::<Data>(&bytes) {
                Ok(data) => {
                    s.data = Data { language: data.language.or(Some(Language::Spanish)), ..data };
                    s.saved = Arc::new(Mutex::new((0, s.data.clone())));
                }
                // Se aparta en lugar de perderlo.
                Err(_) => s.unreadable = std::fs::rename(&file, with_suffix(&file, ".bak")).is_err(),
            },
            Err(e) => s.unreadable = e.kind() != io::ErrorKind::NotFound,
        }
        s.file = Some(file);
        s
    }

    pub fn favorite(&self, p: &Path) -> bool {
        self.data.favorites.contains(&key(p))
    }

    pub fn toggle_favorite(&mut self, p: &Path) -> bool {
        self.version += 1;
        let k = key(p);
        if self.data.favorites.remove(&k) {
            return false;
        }
        self.data.favorites.insert(k)
    }

    /// Cuartos de vuelta en sentido horario, de 0 a 3.
    pub fn rotation(&self, p: &Path) -> u8 {
        if self.data.rotations.is_empty() {
            return 0;
        }
        self.data.rotations.get(&key(p)).map_or(0, |t| t % 4)
    }

    pub fn rotate(&mut self, p: &Path) -> u8 {
        self.version += 1;
        let turns = (self.rotation(p) + 1) % 4;
        if turns == 0 {
            self.data.rotations.remove(&key(p));
        } else {
            self.data.rotations.insert(key(p), turns);
        }
        turns
    }

    /// Olvida una foto eliminada.
    pub fn forget(&mut self, p: &Path) {
        let k = key(p);
        let known = self.data.favorites.remove(&k) | self.data.rotations.remove(&k).is_some();
        self.version += known as u64;
    }

    pub fn info_visible(&self) -> bool {
        self.data.info
    }

    pub fn set_info_visible(&mut self, v: bool) {
        self.version += 1;
        self.data.info = v;
    }

    pub fn strip_visible(&self) -> bool {
        self.data.strip
    }

    pub fn set_strip_visible(&mut self, v: bool) {
        self.version += 1;
        self.data.strip = v;
    }

    /// La carpeta se ordena por fecha y no por nombre.
    pub fn by_date(&self) -> bool {
        self.data.by_date
    }

    pub fn set_by_date(&mut self, v: bool) {
        self.version += 1;
        self.data.by_date = v;
    }

    pub fn language(&self) -> Language {
        self.data.language.unwrap_or(Language::Spanish)
    }

    pub fn set_language(&mut self, l: Language) {
        self.version += 1;
        self.data.language = Some(l);
    }

    /// Lee lo que otros visores hayan guardado. Lee el disco: no llamar desde la ventana.
    pub fn reread(&self) -> Option<Shared> {
        let data = serde_json::from_slice(&std::fs::read(self.file.as_ref()?).ok()?).ok()?;
        Some(Shared { data, version: self.version })
    }

    /// Toma las favoritas y los giros de otros visores. Devuelve `true` si cambió algo.
    pub fn adopt(&mut self, shared: Shared) -> bool {
        // Sin esperar: quien guarda puede tener el cerrojo un rato. Se repetirá la próxima vez.
        let Ok(mut saved) = self.saved.try_lock() else { return false };
        // Con cambios sin guardar, al guardarlos ya se mezclará todo.
        if shared.version != self.version || saved.0 != self.version {
            return false;
        }
        let Data { favorites, rotations, .. } = shared.data;
        let changed = favorites != self.data.favorites || rotations != self.data.rotations;
        for data in [&mut self.data, &mut saved.1] {
            data.favorites.clone_from(&favorites);
            data.rotations.clone_from(&rotations);
        }
        changed
    }

    /// Escribe un temporal y lo pone en lugar del archivo, para no dejarlo nunca a medias.
    pub fn save(&self) -> io::Result<()> {
        let Some(file) = &self.file else { return Ok(()) };
        let mut saved = self.saved.lock().unwrap();
        if self.version <= saved.0 {
            return Ok(());
        }
        if self.unreadable {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        // De uno en uno: dos visores que guardan a la vez se borrarían lo del otro. Se suelta al salir.
        let turn = std::fs::File::create(with_suffix(file, ".lock"))?;
        turn.lock()?;
        // Otro visor pudo guardar entretanto: solo se aplica lo que cambió en este.
        let data = match std::fs::read(file) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_or(self.data.clone(), |disk| merge(disk, &saved.1, &self.data)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => self.data.clone(),
            Err(e) => return Err(e),
        };
        let temp = with_suffix(file, ".tmp");
        let mut f = std::fs::File::create(&temp)?;
        f.write_all(&serde_json::to_vec_pretty(&data)?)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&temp, file)?;
        *saved = (self.version, self.data.clone());
        Ok(())
    }
}

/// Aplica a `disk` lo que cambió entre `base` y `mine`.
fn merge(mut disk: Data, base: &Data, mine: &Data) -> Data {
    disk.favorites.retain(|k| mine.favorites.contains(k) || !base.favorites.contains(k));
    disk.favorites.extend(mine.favorites.difference(&base.favorites).cloned());
    disk.rotations.retain(|k, _| mine.rotations.contains_key(k) || !base.rotations.contains_key(k));
    let turned = mine.rotations.iter().filter(|(k, t)| base.rotations.get(*k) != Some(t));
    disk.rotations.extend(turned.map(|(k, t)| (k.clone(), *t)));
    if mine.info != base.info {
        disk.info = mine.info;
    }
    if mine.strip != base.strip {
        disk.strip = mine.strip;
    }
    if mine.by_date != base.by_date {
        disk.by_date = mine.by_date;
    }
    if mine.language != base.language || disk.language.is_none() {
        disk.language = mine.language;
    }
    disk
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// Carpeta temporal propia de cada prueba.
    struct Temp(PathBuf);
    impl Temp {
        fn new(name: &str) -> Temp {
            let dir = std::env::temp_dir().join(format!("dioptra-store-{name}-{}", std::process::id()));
            fs::create_dir_all(&dir).unwrap();
            Temp(dir)
        }
        fn file(&self) -> PathBuf {
            self.0.join("dioptra.json")
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    const A: &str = "C:/Fotos/Ñandú 📷.CR2";

    #[test]
    fn round_trip() {
        let t = Temp::new("round");
        let file = t.0.join("nueva").join("dioptra.json");
        let mut s = Store::load(file.clone());
        assert!(!s.favorite(A.as_ref()) && s.rotation(A.as_ref()) == 0 && s.info_visible());
        assert!(s.toggle_favorite(A.as_ref()));
        assert_eq!(s.rotate(A.as_ref()), 1);
        s.set_info_visible(false);
        s.set_strip_visible(true);
        s.save().unwrap();
        let s = Store::load(file);
        assert!(s.favorite(A.as_ref()) && !s.info_visible() && s.strip_visible());
        assert_eq!(s.rotation(A.as_ref()), 1);
        assert!(!s.favorite("C:/Fotos/otra.jpg".as_ref()));
    }

    #[test]
    fn four_rotations_is_zero() {
        let mut s = Store::default();
        let turns: Vec<u8> = (0..4).map(|_| s.rotate(A.as_ref())).collect();
        assert_eq!(turns, [1, 2, 3, 0]);
        assert!(s.data.rotations.is_empty());
    }

    #[test]
    fn paths_ignore_case() {
        let mut s = Store::default();
        s.toggle_favorite(A.as_ref());
        assert!(s.favorite("c:/fotos/ñandú 📷.cr2".as_ref()));
        assert!(!s.toggle_favorite("C:/FOTOS/ÑANDÚ 📷.CR2".as_ref()));
        assert!(s.data.favorites.is_empty());
    }

    #[test]
    fn corrupt_file_is_kept_as_bak_and_defaults_load() {
        let t = Temp::new("corrupt");
        fs::write(t.file(), "{roto").unwrap();
        let mut s = Store::load(t.file());
        assert!(s.info_visible());
        assert_eq!(fs::read_to_string(t.0.join("dioptra.json.bak")).unwrap(), "{roto");
        s.set_info_visible(false);
        s.save().unwrap();
        assert!(!Store::load(t.file()).info_visible());
    }

    #[test]
    fn older_files_load_with_defaults() {
        let t = Temp::new("older");
        fs::write(t.file(), r#"{"rotations":{"c:/a.jpg":2,"c:/b.jpg":9},"futuro":1}"#).unwrap();
        let s = Store::load(t.file());
        assert_eq!(s.rotation("c:/a.jpg".as_ref()), 2);
        assert_eq!(s.rotation("c:/b.jpg".as_ref()), 1, "siempre entre 0 y 3");
    }

    #[test]
    fn failed_save_keeps_previous_file() {
        let t = Temp::new("failed");
        let mut s = Store::load(t.file());
        s.toggle_favorite(A.as_ref());
        s.save().unwrap();
        let before = fs::read(t.file()).unwrap();
        // Una carpeta con el nombre del temporal impide escribirlo.
        fs::create_dir(t.0.join("dioptra.json.tmp")).unwrap();
        s.toggle_favorite("C:/b.jpg".as_ref());
        assert!(s.save().is_err());
        assert_eq!(fs::read(t.file()).unwrap(), before);
    }

    #[test]
    fn unreadable_file_is_never_overwritten() {
        let t = Temp::new("unreadable");
        // Leer una carpeta falla, pero existe.
        fs::create_dir(t.file()).unwrap();
        let mut s = Store::load(t.file());
        s.toggle_favorite(A.as_ref());
        assert!(s.save().is_err());
        assert!(t.file().is_dir());
    }

    #[test]
    fn an_older_copy_never_replaces_a_newer_one() {
        let t = Temp::new("order");
        let mut s = Store::load(t.file());
        s.toggle_favorite(A.as_ref());
        let old = s.clone();
        s.set_info_visible(false);
        s.save().unwrap();
        old.save().unwrap();
        assert!(!Store::load(t.file()).info_visible());
    }

    #[test]
    fn original_bytes_unchanged_after_rotate() {
        let t = Temp::new("original");
        let photo = t.0.join("a.jpg");
        fs::write(&photo, [1, 2, 3, 4]).unwrap();
        let before = fs::metadata(&photo).unwrap().modified().unwrap();
        let mut s = Store::load(t.file());
        s.rotate(&photo);
        s.toggle_favorite(&photo);
        s.save().unwrap();
        assert_eq!(fs::read(&photo).unwrap(), [1, 2, 3, 4]);
        assert_eq!(fs::metadata(&photo).unwrap().modified().unwrap(), before);
    }

    #[test]
    fn forget_removes_everything() {
        let mut s = Store::default();
        s.toggle_favorite(A.as_ref());
        s.rotate(A.as_ref());
        s.forget(A.as_ref());
        assert_eq!(s.data, Data::default());
    }

    #[test]
    fn two_viewers_keep_each_others_favorites() {
        let t = Temp::new("two");
        let mut first = Store::load(t.file());
        first.toggle_favorite("C:/a.jpg".as_ref());
        first.toggle_favorite("C:/quitar.jpg".as_ref());
        first.save().unwrap();
        let mut second = Store::load(t.file());
        second.toggle_favorite("C:/b.jpg".as_ref());
        second.toggle_favorite("C:/quitar.jpg".as_ref());
        second.rotate("C:/b.jpg".as_ref());
        second.set_strip_visible(true);
        second.save().unwrap();
        first.toggle_favorite("C:/c.jpg".as_ref());
        first.save().unwrap();
        first.set_info_visible(false);
        first.save().unwrap();
        let s = Store::load(t.file());
        let star = |p: &str| s.favorite(p.as_ref());
        assert!(star("C:/a.jpg") && star("C:/b.jpg") && star("C:/c.jpg"));
        assert!(!star("C:/quitar.jpg"), "la quitó el segundo");
        assert_eq!((s.rotation("C:/b.jpg".as_ref()), s.strip_visible(), s.info_visible()), (1, true, false));
    }

    #[test]
    fn remembers_the_order_and_merges_it() {
        let t = Temp::new("by-date");
        let mut a = Store::load(t.file());
        let mut b = Store::load(t.file());
        assert!(!a.by_date());
        a.set_by_date(true);
        a.save().unwrap();
        b.set_strip_visible(true);
        b.save().unwrap();
        let s = Store::load(t.file());
        assert!(s.by_date() && s.strip_visible());
    }

    #[test]
    fn adopts_what_another_viewer_saved() {
        let t = Temp::new("adopt");
        let b_photo: &Path = "C:/b.jpg".as_ref();
        let mut a = Store::load(t.file());
        a.toggle_favorite(A.as_ref());
        a.save().unwrap();
        let mut b = Store::load(t.file());
        b.toggle_favorite(b_photo);
        b.toggle_favorite(A.as_ref());
        b.rotate(b_photo);
        b.set_strip_visible(true);
        b.save().unwrap();
        let shared = a.reread().unwrap();
        assert!(a.adopt(shared));
        assert_eq!((a.favorite(b_photo), a.favorite(A.as_ref()), a.rotation(b_photo)), (true, false, 1));
        assert!(!a.strip_visible(), "cada ventana conserva su aspecto");
        let shared = a.reread().unwrap();
        assert!(!a.adopt(shared), "nada nuevo");
        // Lo adoptado no se pierde ni se deshace al guardar después.
        a.toggle_favorite("C:/c.jpg".as_ref());
        a.save().unwrap();
        let s = Store::load(t.file());
        assert!(s.favorite(b_photo) && s.favorite("C:/c.jpg".as_ref()) && !s.favorite(A.as_ref()) && s.strip_visible());
    }

    #[test]
    fn adopting_never_drops_unsaved_changes() {
        let t = Temp::new("adopt-unsaved");
        let mut a = Store::load(t.file());
        let mut b = Store::load(t.file());
        b.toggle_favorite("C:/b.jpg".as_ref());
        b.save().unwrap();
        let shared = a.reread().unwrap();
        a.toggle_favorite(A.as_ref());
        assert!(!a.adopt(shared), "cambió mientras se leía");
        assert!(a.favorite(A.as_ref()));
        a.save().unwrap();
        let s = Store::load(t.file());
        assert!(s.favorite(A.as_ref()) && s.favorite("C:/b.jpg".as_ref()));
    }

    #[test]
    fn viewers_saving_at_once_lose_nothing() {
        let t = Temp::new("at-once");
        let viewers: Vec<_> = (0..6)
            .map(|v| {
                let file = t.file();
                std::thread::spawn(move || {
                    let mut s = Store::load(file);
                    for i in 0..10 {
                        s.toggle_favorite(format!("C:/{v}-{i}.jpg").as_ref());
                        s.save().unwrap();
                    }
                })
            })
            .collect();
        let failed = viewers.into_iter().map(|v| v.join()).filter(|r| r.is_err()).count();
        let s = Store::load(t.file());
        let kept = (0..60).filter(|n| s.favorite(format!("C:/{}-{}.jpg", n / 10, n % 10).as_ref())).count();
        assert_eq!((failed, kept), (0, 60));
    }

    #[test]
    fn histogram_starts_visible_even_after_older_versions() {
        let t = Temp::new("visible");
        fs::write(t.file(), r#"{"favorites":["c:/a.jpg"],"info":false,"strip":true}"#).unwrap();
        let s = Store::load(t.file());
        assert!(s.info_visible() && s.strip_visible() && s.favorite("C:/a.jpg".as_ref()));
        assert!(Store::default().info_visible());
    }

    #[test]
    fn language_follows_windows_only_the_first_time() {
        let t = Temp::new("idioma");
        let new = Store::load_with(t.file(), Language::English);
        assert_eq!(new.language(), Language::English);
        let mut new = new;
        new.set_strip_visible(true);
        new.save().unwrap();
        assert_eq!(Store::load_with(t.file(), Language::Spanish).language(), Language::English, "queda guardado");

        // Quien ya usaba la app la tenía en español.
        fs::write(t.file(), r#"{"strip":true}"#).unwrap();
        let mut old = Store::load_with(t.file(), Language::English);
        assert_eq!(old.language(), Language::Spanish);
        old.set_language(Language::English);
        old.save().unwrap();
        let again = Store::load_with(t.file(), Language::Spanish);
        assert!(again.language() == Language::English && again.strip_visible());
    }
}
