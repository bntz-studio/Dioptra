//! Todos los textos visibles, en español e inglés.
//!
//! Cada constante es el texto en español y sirve de identificador. Se traduce con [`tr`] al mostrarla.

use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};
use windows::Win32::Globalization::GetUserDefaultUILanguage;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Language {
    #[serde(rename = "es")]
    Spanish,
    #[serde(rename = "en")]
    English,
}

impl Language {
    /// El idioma principal ocupa los 10 bits bajos; el resto es el país.
    fn from_windows(id: u16) -> Language {
        if id & 0x3FF == 0x0A { Language::Spanish } else { Language::English }
    }
    pub fn of_windows() -> Language {
        // SAFETY: no recibe nada.
        Language::from_windows(unsafe { GetUserDefaultUILanguage() })
    }
    pub fn other(self) -> Language {
        if self == Language::Spanish { Language::English } else { Language::Spanish }
    }
}

static ENGLISH: AtomicBool = AtomicBool::new(false);

/// Idioma de todo el programa.
pub fn set_language(l: Language) {
    ENGLISH.store(l == Language::English, Ordering::Relaxed);
}

fn language() -> Language {
    if ENGLISH.load(Ordering::Relaxed) { Language::English } else { Language::Spanish }
}

/// El texto en el idioma elegido. Lo que no es un texto del programa queda igual.
pub fn tr(s: &str) -> &str {
    translate(s, language())
}

/// Cifras escritas a la española, en el idioma elegido.
pub fn figures(s: &str) -> String {
    figures_in(s, language())
}

fn figures_in(s: &str, l: Language) -> String {
    if l == Language::English { s.replace(',', ".").replace(" %", "%") } else { s.into() }
}

macro_rules! texts {
    ($($(#[$doc:meta])* $name:ident = $es:literal, $en:literal;)*) => {
        $($(#[$doc])* pub const $name: &str = $es;)*
        fn translate(s: &str, l: Language) -> &str {
            match s {
                $($name if l == Language::English => $en,)*
                _ => s,
            }
        }
        #[cfg(test)]
        const ALL: &[(&str, &str)] = &[$(($es, $en)),*];
    };
}

pub const APP: &str = "Dioptra";
/// Etiqueta de los archivos de cámara sin procesar.
pub const RAW: &str = "RAW";

texts! {
    EMPTY = "Arrastra una foto o pulsa Ctrl+O", "Drop a photo here or press Ctrl+O";
    UNSUPPORTED = "No se puede abrir este formato", "This format can't be opened";
    CORRUPT = "No se pudo leer esta foto", "This photo couldn't be read";
    MISSING = "La foto ya no está aquí", "This photo is no longer here";
    /// El RAW solo trae una vista previa pequeña.
    REDUCED = "vista reducida", "reduced preview";
    FIT = "Ajustar", "Fit";
    DELETED = "Foto eliminada", "Photo deleted";
    UNDO = "Deshacer", "Undo";
    NO_BIN = "Esta unidad no tiene Papelera: la foto no se borró", "No Recycle Bin on this drive: photo not deleted";
    IN_USE = "Otra aplicación está usando la foto: no se borró", "Photo in use by another app: not deleted";
    NOT_DELETED = "No se pudo eliminar la foto", "The photo couldn't be deleted";
    COPIED = "Imagen copiada", "Image copied";
    PATH_COPIED = "Ruta copiada", "Path copied";
    NOT_COPIED = "No se pudo copiar", "Couldn't copy";
    WALLPAPER_SET = "Fondo de pantalla cambiado", "Desktop background changed";
    NOT_DONE = "Windows no pudo completar la acción", "Windows couldn't complete the action";
    /// Descripción para Windows.
    ABOUT = "Visor de imágenes minimalista", "Minimalist image viewer";
    IMAGE = "Imagen", "Image";
    INSTALLED = "Dioptra está instalado.\n\nAhora se abrirá Configuración para que lo elijas como aplicación predeterminada.", "Dioptra is installed.\n\nSettings will open now so you can choose it as your default app.";
    REMOVED = "Dioptra se ha desinstalado. Se conservan tus favoritos y rotaciones.", "Dioptra has been uninstalled. Your favorites and rotations are kept.";
    INSTALL_FAILED = "No se pudo completar la instalación", "The installation couldn't be completed";
    REMOVE_FAILED = "No se pudo completar la desinstalación", "The uninstallation couldn't be completed";
    /// Opciones del menú `…`.
    REVEAL = "Abrir en el Explorador", "Show in File Explorer";
    COPY_PATH = "Copiar ruta del archivo", "Copy file path";
    WALLPAPER = "Establecer como fondo de pantalla", "Set as desktop background";
    DELETE = "Eliminar", "Delete";
    ONLY_FAVORITES = "Solo favoritas", "Favorites only";
    /// Sustituye a la anterior cuando ya solo se ven favoritas.
    ALL_PHOTOS = "Ver todas", "Show all";
    COPY_FAVORITES = "Copiar favoritas a…", "Copy favorites to…";
    NO_FAVORITES = "No hay favoritas en esta carpeta", "No favorites in this folder";
    FAVORITES_COPIED = "Favoritas copiadas", "Favorites copied";
    FAVORITES_PARTIAL = "No se copiaron todas las favoritas", "Not all favorites were copied";
    SAME_FOLDER = "Las favoritas ya están en esa carpeta", "Favorites are already in that folder";
    SLIDESHOW = "Presentación", "Slideshow";
    /// Sustituye a la anterior mientras dura.
    END_SLIDESHOW = "Terminar presentación", "End slideshow";
    /// Al empezarla.
    PLAYING = "Presentación · Esc para salir", "Slideshow · Esc to exit";
    SORT_BY_DATE = "Ordenar por fecha", "Sort by date";
    /// Sustituye a la anterior mientras se ordena por fecha.
    SORT_BY_NAME = "Ordenar por nombre", "Sort by name";
    SORTED_BY_DATE = "Por fecha: de la más antigua a la más reciente", "By date: oldest to newest";
    SORTED_BY_NAME = "Por nombre", "By name";
    SHOW_CLIPPING = "Marcar luces y sombras", "Mark highlights and shadows";
    /// Sustituye a la anterior mientras se marcan.
    HIDE_CLIPPING = "Quitar marcas", "Hide marks";
    /// Explica los colores al activarlas.
    CLIPPING = "Rojo: quemado · Azul: sin detalle", "Red: blown out · Blue: no detail";
    SHOW_FOCUS = "Resaltar lo enfocado", "Highlight focus areas";
    /// Sustituye a la anterior mientras se resalta.
    HIDE_FOCUS = "Quitar resaltado", "Hide focus areas";
    /// Explica el color al activarlo.
    FOCUS = "Verde: zonas enfocadas", "Green: areas in focus";
    /// Sustituye a la anterior si se sabe dónde enfocó la cámara.
    FOCUS_POINT = "Verde: zonas enfocadas · Recuadro: punto de enfoque", "Green: areas in focus · Box: focus point";
    DEFAULT_APPS = "Aplicaciones predeterminadas", "Default apps";
    FULLSCREEN = "Pantalla completa", "Full screen";
    /// Sustituye a la anterior en pantalla completa.
    END_FULLSCREEN = "Salir de pantalla completa", "Exit full screen";
    MARK_FAVORITE = "Marcar como favorita", "Add to favorites";
    /// Sustituye a la anterior si ya lo es.
    UNMARK_FAVORITE = "Quitar de favoritas", "Remove from favorites";
    CLOUD = "Descargando de la nube…", "Downloading from the cloud…";
    /// Ofrece el otro idioma, escrito en ese idioma.
    LANGUAGE = "English", "Español";
    LANGUAGE_CHANGED = "Idioma: español", "Language: English";
    /// Filtro al abrir archivos.
    PHOTOS = "Fotos", "Photos";
    /// Atajos con teclas que cambian de nombre.
    ONLY_FAVORITES_KEYS = "Mayús+S", "Shift+S";
    REVEAL_KEYS = "Ctrl+Mayús+E", "Ctrl+Shift+E";
    DELETE_KEY = "Supr", "Del";
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_text_has_its_own_translation() {
        for (es, en) in ALL {
            assert_eq!((translate(es, Language::Spanish), translate(es, Language::English)), (*es, *en));
            assert!(!en.is_empty() && !en.chars().any(|c| "áéíóúñ¿¡".contains(c)) || *es == LANGUAGE, "{en}");
        }
        assert_eq!(translate("IMG_0001.CR2", Language::English), "IMG_0001.CR2");
        assert_eq!(translate(LANGUAGE, Language::Spanish), "English", "ofrece el otro idioma");
        assert_eq!(translate(LANGUAGE, Language::English), "Español");
    }

    #[test]
    fn numbers_follow_the_language() {
        assert_eq!(figures_in("49,9 MB · 0,5 s · 50 %", Language::Spanish), "49,9 MB · 0,5 s · 50 %");
        assert_eq!(figures_in("49,9 MB · 0,5 s · 50 %", Language::English), "49.9 MB · 0.5 s · 50%");
    }

    #[test]
    fn spanish_windows_in_any_country_is_spanish() {
        for (id, language) in [(0x0C0A, Language::Spanish), (0x080A, Language::Spanish), (0x540A, Language::Spanish), (0x0409, Language::English), (0x0407, Language::English)] {
            assert_eq!(Language::from_windows(id), language, "{id:#x}");
        }
    }
}
