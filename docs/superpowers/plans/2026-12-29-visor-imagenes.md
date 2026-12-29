# Visor de imágenes: plan de implementación

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Visor de fotos nativo para Windows 11, minimalista, que abre y navega JPEG y RAW casi al instante.

**Architecture:** Una biblioteca Rust con lógica pura (orden, caché, zoom, estado) y módulos finos que hablan con Windows. El hilo de la ventana solo dibuja y recibe entrada; hilos de trabajo decodifican y devuelven resultados con `PostMessageW`. Los RAW se muestran con su mayor JPEG incrustado.

**Tech Stack:** Rust 1.97 (MSVC), crate `windows` 0.101 (Win32, Direct2D, DirectWrite, WIC), `serde`/`serde_json`, `kamadak-exif` 0.6.

**Spec:** `docs/superpowers/specs/2026-12-29-visor-imagenes-design.md`

## Global Constraints

- Lienzo `#121212`; superficies `rgba(30,30,30,0.72)`, desenfoque 16 px, borde blanco 8%; texto `#F3F3F3`, secundario `#9E9E9E`; Segoe UI Variable.
- Controles: fundido de 300 ms tras 3 s de inactividad.
- La app nunca escribe en una foto. Solo la mueve a la Papelera a petición del usuario.
- Los archivos solo en la nube nunca se precargan. Máscara de atributos: `0x441000`.
- El hilo de la ventana nunca lee del disco ni decodifica.
- Metas: JPEG < 300 ms, CR2/ARW < 400 ms, foto precargada < 50 ms, memoria < 300 MB sin ampliar, ejecutable < 10 MB.
- Textos en español, todos en `src/text.rs`.
- Dependencias: solo las del Tech Stack, fijadas con `Cargo.lock`.
- Las pruebas usan archivos generados en carpetas temporales. Las fotos reales se abren solo en lectura y nunca se copian al repositorio.
- Las pruebas no comparten estado, para que `cargo test` las ejecute en paralelo. Las mediciones de tiempo se ejecutan solas.

## Review Focus

1. **Pulsar flechas muy rápido:** nunca aparece una foto anterior que terminó tarde. Prueba en Tarea 4.
2. **La foto actual desaparece desde fuera** (Explorador, OneDrive): se pasa a la vecina sin cerrar la app. Prueba en Tarea 1.
3. **Archivo truncado o con índices cíclicos:** mensaje en el lienzo, sin bloqueo. Prueba en Tarea 2.
4. **Panorámica mayor que la textura máxima de la gráfica:** se reduce hasta caber. Prueba en Tarea 3.
5. **Rutas con acentos, emoji o más de 260 caracteres:** abren con normalidad. Prueba en Tarea 1.

## Archivos

| Archivo | Responsabilidad |
|---|---|
| `src/main.rs`, `src/lib.rs` | Argumentos y arranque; módulos |
| `src/folder.rs` | Lista, orden natural, posición, estado en la nube |
| `src/tiff.rs` | Localizar el mayor JPEG incrustado |
| `src/decode.rs` | WIC, escala, orientación |
| `src/cache.rs`, `src/worker.rs` | Prioridades y memoria; hilos |
| `src/view.rs` | Matemática de zoom y movimiento |
| `src/app.rs` | Estado y órdenes, sin Windows |
| `src/window.rs`, `src/render.rs` | Ventana y entrada; Direct2D |
| `src/ui.rs`, `src/text.rs` | Controles, fundidos, zonas de clic; textos |
| `src/metadata.rs` | EXIF e histograma |
| `src/store.rs` | Ajustes, favoritos, rotaciones |
| `src/shell.rs`, `src/install.rs` | Acciones de Windows; instalación por usuario |
| `examples/measure.rs` | Medición de decodificación y memoria |

---

## Etapa 1: núcleo rápido

### Task 1: Proyecto y lista de la carpeta

**Files:** Create `Cargo.toml`, `.gitignore`, `src/lib.rs`, `src/folder.rs`

**Interfaces — Produces:**
```rust
pub struct Entry { pub path: PathBuf, pub size: u64, pub cloud_only: bool }
pub struct Folder { pub entries: Vec<Entry>, pub index: usize }
pub fn is_supported(path: &Path) -> bool;
pub fn is_cloud_only(attributes: u32) -> bool;
impl Folder {
    pub fn open(file: &Path) -> io::Result<Folder>;
    pub fn from_entries(entries: Vec<Entry>, current: &Path) -> Folder; // ordena
    pub fn current(&self) -> Option<&Entry>;
    pub fn step(&mut self, delta: isize) -> bool;   // false en los extremos
    pub fn refresh(&mut self) -> io::Result<()>;    // conserva la actual o pasa a la vecina
}
```

- [ ] **Step 1:** `git init`; crear el paquete `visor` (biblioteca y binario) con las dependencias. Perfil release: `lto = true`, `codegen-units = 1`, `panic = "abort"`, `strip = true`.
- [ ] **Step 2: Pruebas que fallan** en `src/folder.rs`:
  - `natural_order`: `foto10, foto2, Foto1` → `Foto1, foto2, foto10`.
  - `step_stops_at_ends`: con 2 fotos en índice 0, `step(-1) == false`; `step(1) == true`; `step(1) == false`.
  - `cloud_mask`: `0x1000`, `0x40000`, `0x400000` → true; `0x20` → false.
  - `supported_ignores_case`: `.JPG .cr2 .ARW .dng .heic .avif .webp .png .gif .bmp .tif .cr3 .nef .raf` → true; `.svg .txt` → false.
  - `refresh_moves_to_neighbor`: borrar la foto 2 de 3 → la actual es la 3; borrar la última → la anterior; borrar todas → `current().is_none()`.
  - `opens_unicode_and_long_paths`: abre `niño 🏔️.jpg` dentro de una ruta de más de 260 caracteres.
- [ ] **Step 3:** `cargo test folder` → FAIL.
- [ ] **Step 4:** Implementar. Orden con `StrCmpLogicalW`; `cloud_only` con `MetadataExt::file_attributes`, sin abrir archivos.
- [ ] **Step 5:** `cargo test folder` → PASS. Commit: `feat: folder listing and navigation`.

### Task 2: Vista previa incrustada en RAW

**Files:** Create `src/tiff.rs`

**Interfaces — Produces:**
```rust
pub struct Preview { pub offset: u64, pub len: u64, pub width: u32, pub height: u32 }
pub struct RawInfo { pub preview: Option<Preview>, pub orientation: u16, pub sensor_long_side: u32 }
pub fn inspect<R: Read + Seek>(r: &mut R) -> io::Result<RawInfo>;
```

Estructura comprobada en archivos reales:

| Archivo | Dónde está el JPEG grande |
|---|---|
| Canon 1500D CR2 | IFD0, compresión 6, `StripOffsets` (273), 6000x4000 |
| Sony A7 IV ARW | Tercer IFD de la cadena, etiquetas 513/514, 7008x4672 |
| Galaxy S25 DNG | SubIFD (330), compresión 7, foto 6, tiras, tamaño completo |
| DNG convertido de Canon | Solo 1024 px; el resto es JPEG XL (52546) |

- [ ] **Step 1: Pruebas que fallan**, con un generador de TIFF mínimo en el módulo de pruebas:
  - `finds_strip_jpeg_in_ifd0`, `finds_jpeg_tags_in_chained_ifd`, `finds_jpeg_in_subifd`: devuelven el offset y las dimensiones exactas.
  - `picks_largest_baseline`: con 160, 1616 y 7008 px → 7008.
  - `skips_lossless_sensor_data`: ignora SOF3 aunque sea mayor.
  - `reads_big_endian`.
  - `cyclic_ifd_terminates`: un IFD que apunta a sí mismo retorna.
  - `truncated_never_panics`: cada prefijo del archivo de prueba devuelve `Ok` o `Err`.
- [ ] **Step 2:** `cargo test tiff` → FAIL.
- [ ] **Step 3:** Implementar. Recorrer IFD encadenados y SubIFD con conjunto de visitados y máximo de 32. Validar cada offset contra el tamaño. Aceptar solo SOF0, SOF1 y SOF2, y tomar las dimensiones del propio JPEG. Si la imagen tiene varias tiras, aceptarla solo si son contiguas.
- [ ] **Step 4:** `cargo test tiff` → PASS. Commit: `feat: locate embedded RAW previews`.

### Task 3: Decodificación

**Files:** Create `src/decode.rs`; `examples/measure.rs`

**Interfaces — Consumes:** `tiff::inspect`. **Produces:**
```rust
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Detail { Fit { w: u32, h: u32 }, Full }
pub enum ColorSource { Srgb, AdobeRgb, Icc(Arc<[u8]>) }
pub struct Picture {
    pub w: u32, pub h: u32, pub bgra: Vec<u8>,      // premultiplicado, ya orientado
    pub full_w: u32, pub full_h: u32,               // tamaño original orientado
    pub color: ColorSource, pub reduced: bool,      // true = "vista reducida"
}
#[derive(Debug)] pub enum DecodeError { Missing, Unsupported, Corrupt }
pub fn decode(path: &Path, detail: Detail, max_side: u32) -> Result<Picture, DecodeError>;
pub fn fit_size(src: (u32, u32), bounds: (u32, u32)) -> (u32, u32); // nunca amplía
```

- [ ] **Step 1: Pruebas que fallan** (imágenes creadas con el codificador de WIC):
  - `fit_keeps_ratio`: `(6000,4000)` en `(1920,1200)` → `(1800,1200)`; `(100,50)` no cambia.
  - `decodes_jpeg_png_bmp_tiff`: dimensiones y color de un píxel, tolerancia 3.
  - `applies_exif_orientation`: orientación 6 de 40x20 → 20x40 con la esquina correcta.
  - `limits_to_max_side`: 5000x100 con `max_side` 1000 y `Full` → 1000x20, `full_w == 5000`.
  - `raw_uses_embedded_jpeg`: el TIFF de la Tarea 2 → píxeles del JPEG, con la orientación del RAW.
  - `small_preview_is_reduced`: vista de 1024 px con sensor de 6096 → `reduced == true`.
  - `garbage_is_error`, `missing_is_missing`.
- [ ] **Step 2:** `cargo test decode` → FAIL.
- [ ] **Step 3:** Implementar. RAW: `inspect` primero; si no hay vista previa, WIC. El resto: WIC directo. Escalar con `IWICBitmapScaler` en modo Fant sobre el marco original, para aprovechar la reducción interna de JPEG. Inicializar COM (MTA) una vez por hilo. Si el JPEG incrustado trae su propia orientación, prevalece la del RAW y se aplica una sola vez.
- [ ] **Step 4:** `cargo test decode` → PASS.
- [ ] **Step 5:** `examples/measure.rs <archivo>...`: imprime por archivo dimensiones, mediana de 5 lecturas para `Fit 1920x1200` y `Full`, y memoria máxima. Omite archivos de la nube. Ejecutar con 2 CR2, 2 ARW, 2 DNG, 2 JPEG y 1 HEIC reales; anotar resultados sin rutas en `docs/mediciones.md`.
- [ ] **Step 6:** Commit: `feat: decode images and RAW previews`.

### Task 4: Precarga y cancelación

**Files:** Create `src/cache.rs`, `src/worker.rs`

**Interfaces — Consumes:** `Entry`, `Picture`, `Detail`, `decode`. **Produces:**
```rust
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct Key { pub path: PathBuf, pub detail: Detail }
pub fn wanted(entries: &[Entry], index: usize, fit: Detail, zoomed: bool) -> Vec<Key>;
pub struct Cache { /* budget en bytes */ }
impl Cache {
    pub fn new(budget: usize) -> Cache;
    pub fn get(&self, key: &Key) -> Option<Arc<Picture>>;
    pub fn insert(&mut self, key: Key, pic: Arc<Picture>, wanted: &[Key]);
}
pub struct Done { pub key: Key, pub result: Result<Arc<Picture>, DecodeError> }
pub struct Pool;
impl Pool {
    pub fn new(threads: usize, notify: Arc<dyn Fn(Done) + Send + Sync>) -> Pool;
    pub fn set_wanted(&self, keys: Vec<Key>); // reemplaza lo pendiente
}
```

- [ ] **Step 1: Pruebas que fallan:**
  - `wanted_order`: índice 5 → 5, 6, 4, 7 en `Fit`; con `zoomed`, `Full` de 5 va segundo.
  - `never_prefetches_cloud`: vecinas en la nube no aparecen; la actual sí.
  - `eviction_keeps_wanted`: al superar el límite salen primero las no pedidas y nunca la actual.
  - `superseded_work_is_skipped`: 50 llamadas rápidas a `set_wanted` con un decodificador simulado → se ejecuta la última y no las intermedias sin empezar.
  - `late_result_keeps_its_key`: un resultado tardío llega con su propia clave.
- [ ] **Step 2:** `cargo test cache` y `cargo test worker` → FAIL.
- [ ] **Step 3:** Implementar. Límite de caché: 64 MB, más la imagen completa actual. Dos hilos. `Pool` admite un decodificador inyectado con `Pool::with_decoder`.
- [ ] **Step 4:** Ambas → PASS. Commit: `feat: prefetch cache and workers`.

### Task 5: Ventana, foto y flechas

**Files:** Create `src/app.rs`, `src/window.rs`, `src/render.rs`, `src/text.rs`, `src/main.rs`

**Interfaces — Consumes:** `Folder`, `Pool`, `Cache`. **Produces:**
```rust
pub enum Command { Next, Prev, Open(PathBuf), Close }            // crece en tareas posteriores
pub enum Canvas { Empty, Loading, Photo(Arc<Picture>), Message(&'static str) }
pub struct App { pub folder: Option<Folder>, pub canvas: Canvas }
impl App {
    pub fn run(&mut self, cmd: Command) -> Vec<Effect>;
    pub fn on_done(&mut self, done: Done) -> bool;               // true = redibujar
}
pub enum Effect { SetWanted(Vec<Key>), Redraw, WaitCloud(PathBuf), Quit }
```

- [ ] **Step 1: Pruebas que fallan** en `src/app.rs`:
  - `stale_done_is_not_shown`: A → B, llega A → el lienzo no muestra A.
  - `cached_photo_shows_immediately`: `Next` hacia una foto en caché → `Photo` en la misma llamada.
  - `cloud_photo_waits`: navegar a una foto en la nube → `WaitCloud`, sin `SetWanted` de ella; `Open` directo sí la pide.
  - `error_shows_message_and_navigation_continues`.
- [ ] **Step 2:** `cargo test app` → FAIL. Implementar. → PASS.
- [ ] **Step 3:** Ventana: `main.rs` con `windows_subsystem = "windows"`; sin bordes mediante `WM_NCCALCSIZE`, conservando sombra, esquinas y ajuste de Windows 11; DPI por monitor V2; tamaño inicial 75% del área de trabajo. Dibujar `#121212` antes de recibir la primera foto. `WaitCloud` usa un temporizador de 500 ms. Copiar a la GPU solo la foto visible. Recuperarse de `D2DERR_RECREATE_TARGET`.
- [ ] **Step 4:** `Ctrl+O`, arrastrar y soltar, `Esc` y el texto "Arrastra una foto o pulsa Ctrl+O".
- [ ] **Step 5:** `visor.exe --bench <archivo>`: escribe en stdout los ms desde la creación del proceso hasta presentar la foto, y los de 10 pasos `Next` precargados; luego se cierra.
- [ ] **Step 6:** `cargo test` y `cargo build --release` → PASS. Commit: `feat: open and browse photos`.

### Puerta 1: medir antes de seguir

- [ ] Ejecutar `--bench` 10 veces por formato (JPEG, CR2, ARW, DNG del S25), sin otras tareas en paralelo. Anotar mediana y peor caso, memoria y tamaño del ejecutable en `docs/mediciones.md`.
- [ ] **Si falla una meta:** detenerse, buscar la causa y presentarla al usuario. Si se cumplen, mostrar los resultados y la app antes de la Etapa 2.

---

## Etapa 2: interacción

### Task 6: Zoom, movimiento y pantalla completa

**Files:** Create `src/view.rs`; Modify `src/app.rs`, `src/window.rs`, `src/render.rs`

**Interfaces — Produces:**
```rust
pub struct View { pub zoom: f32, pub center: (f32, f32), pub fit: bool } // zoom 1.0 = 1 px real
impl View {
    pub fn fit_zoom(img: (u32, u32), win: (f32, f32)) -> f32;            // máximo 1.0
    pub fn zoom_at(&mut self, factor: f32, cursor: (f32, f32), img: (u32, u32), win: (f32, f32));
    pub fn toggle(&mut self, cursor: (f32, f32), img: (u32, u32), win: (f32, f32));
    pub fn pan(&mut self, delta: (f32, f32), img: (u32, u32), win: (f32, f32));
}
```
Añade `Command::{ZoomIn, ZoomOut, ZoomTo(f32), Fit, ToggleZoom, Fullscreen}`.

- [ ] **Step 1: Pruebas que fallan:** `cursor_point_stays_fixed` (error < 0,5 px); `zoom_limits` (de ajuste a 16x); `pan_never_leaves_photo`; `small_photo_is_centered`; `toggle_returns_to_fit`; `resize_keeps_fit`; `next_photo_resets_to_fit`.
- [ ] **Step 2:** `cargo test view` → FAIL. Implementar. → PASS.
- [ ] **Step 3:** Conectar rueda (factor 1,2 por paso, animado en 120 ms), arrastre, doble clic, `F`, `F11` y `Esc`. Al superar la resolución cargada, pedir `Full` y sustituirla sin salto visible. Al salir de la foto, liberar `Full`.
- [ ] **Step 4:** Probar a 100% y 150% de escala. `cargo test` → PASS. Commit: `feat: zoom, pan and fullscreen`.

### Task 7: Controles flotantes

**Files:** Create `src/ui.rs`; Modify `src/render.rs`, `src/window.rs`, `src/text.rs`

**Interfaces — Produces:**
```rust
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Control { Minimize, Maximize, CloseWindow, Prev, Next, ZoomOut, ZoomMenu, ZoomIn,
                   Rotate, Favorite, Fullscreen, Info, More }
pub struct Layout { pub items: Vec<(Control, Rect)>, pub titlebar: Rect, pub counter: Rect, pub dock: Rect }
pub fn layout(win: (f32, f32), scale: f32) -> Layout;
pub fn hit(l: &Layout, p: (f32, f32)) -> Option<Control>;
pub struct Fader; // new(), activity(now), opacity(now, held: bool) -> f32
pub fn title(name: &str, w: u32, h: u32, bytes: u64) -> String;
```

- [ ] **Step 1: Pruebas que fallan:**
  - `fade_timing`: 2,9 s → 1,0; 3,15 s → 0,5; 3,3 s → 0,0; con `held` → 1,0.
  - `controls_do_not_overlap`: 480x360 hasta 3840x2160, escalas 1,0 a 2,0.
  - `title_format`: `a.ARW · 7008×4672 (33 MP) · 49,9 MB · ARW`.
  - `hidden_controls_ignore_clicks`: opacidad 0 → el primer clic solo los muestra.
- [ ] **Step 2:** `cargo test ui` → FAIL. Implementar. → PASS.
- [ ] **Step 3:** Dibujar superficies con el efecto Gaussian Blur de Direct2D sobre la zona bajo cada panel. Iconos de trazo fino como geometrías. Botón maximizar con `HTMAXBUTTON` para el menú de ajuste de Windows 11. Ocultar el cursor junto con los controles solo en pantalla completa. El temporizador se detiene cuando no hay animación.
- [ ] **Step 4:** Capturas en 1920x1200 y ventana mínima; comparar con la Figura 1 del PDF. Con la app quieta, CPU cercana a 0%. Commit: `feat: floating controls`.

---

## Etapa 3: información

### Task 8: EXIF, histograma y color

**Files:** Create `src/metadata.rs`; Modify `src/worker.rs`, `src/render.rs`, `src/ui.rs`

**Interfaces — Produces:**
```rust
#[derive(Default)] pub struct Exif { pub camera: Option<String>, pub lens: Option<String>,
    pub focal: Option<String>, pub aperture: Option<String>, pub shutter: Option<String>,
    pub iso: Option<String>, pub space: Option<String> }
pub fn read_exif(path: &Path) -> Exif;
pub struct Histogram { pub r: [u32; 256], pub g: [u32; 256], pub b: [u32; 256], pub luma: [u32; 256] }
pub fn histogram(pic: &Picture) -> Histogram;
```

- [ ] **Step 1: Pruebas que fallan:** `formats_values` (`35 mm`, `f/4`, `f/2.8`, `1/250 s`, `2 s`, `ISO 100`); `missing_values_are_none`; `histogram_counts` (mitad negra y mitad blanca → 50% en 0 y 255); `transparent_pixels_ignored`; `adobe_rgb_without_icc` (índice de interoperabilidad `R03` → `ColorSource::AdobeRgb`).
- [ ] **Step 2:** `cargo test metadata` → FAIL. Implementar. → PASS.
- [ ] **Step 3:** Calcular después de mostrar la foto, en un hilo de trabajo. Panel con `I` y botón, oculto la primera vez. Descartar datos de una foto anterior.
- [ ] **Step 4:** Color con el efecto Color Management de Direct2D, del perfil de origen al del monitor; actualizar al cambiar de monitor. Perfil dañado → sRGB. Prueba `adobe_red_differs_from_srgb` leyendo un píxel dibujado fuera de pantalla.
- [ ] **Step 5:** Repetir `--bench`; las metas de la Puerta 1 siguen cumpliéndose. Commit: `feat: EXIF, histogram and color management`.

### Task 9: Tira de miniaturas

**Files:** Modify `src/worker.rs`, `src/ui.rs`, `src/render.rs`, `src/app.rs`

**Interfaces — Produces:** `pub fn strip_range(index: usize, count: usize, width: f32, thumb: f32) -> Range<usize>`; `pub fn thumbnail(e: &Entry, side: u32) -> Option<Picture>`

- [ ] **Step 1: Pruebas que fallan:** `strip_range_is_centered_and_clamped`; `strip_of_6000_requests_only_visible`; `cloud_thumbnail_never_opens_file` (el decodificador simulado no se invoca).
- [ ] **Step 2:** `cargo test strip` → FAIL. Implementar. → PASS.
- [ ] **Step 3:** Miniaturas con `IShellItemImageFactory`; en la nube, `SIIGBF_INCACHEONLY` e icono de nube. Menor prioridad que la foto. Caché de 200. Abrir con `T` o en los 4 px inferiores; clic para ir a la foto.
- [ ] **Step 4:** Comprobar en una carpeta de OneDrive que recorrer la tira no cambia el estado "solo en la nube". Commit: `feat: filmstrip`.

---

## Etapa 4: acciones

### Task 10: Favoritos, rotación y ajustes

**Files:** Create `src/store.rs`; Modify `src/app.rs`, `src/render.rs`

**Interfaces — Produces:**
```rust
pub struct Store;
impl Store {
    pub fn load(file: PathBuf) -> Store;
    pub fn favorite(&self, p: &Path) -> bool;      pub fn toggle_favorite(&mut self, p: &Path) -> bool;
    pub fn rotation(&self, p: &Path) -> u8;        pub fn rotate(&mut self, p: &Path) -> u8; // cuartos 0..=3
    pub fn info_visible(&self) -> bool;            pub fn set_info_visible(&mut self, v: bool);
    pub fn save(&self) -> io::Result<()>;
}
```

- [ ] **Step 1: Pruebas que fallan:** `round_trip`; `four_rotations_is_zero` (y elimina la entrada); `paths_ignore_case`; `corrupt_file_is_kept_as_bak_and_defaults_load`; `failed_save_keeps_previous_file`; `original_bytes_unchanged_after_rotate` (hash de la foto).
- [ ] **Step 2:** `cargo test store` → FAIL. Implementar en `%LOCALAPPDATA%\Visor\visor.json`, con archivo temporal y reemplazo. → PASS.
- [ ] **Step 3:** Conectar `R`, `S`, botones y estado del panel. La rotación intercambia ancho y alto en el ajuste. Guardar fuera del hilo de la ventana y al cerrar. Commit: `feat: favorites and remembered rotation`.

### Task 11: Papelera, copiar y menú

**Files:** Create `src/shell.rs`; Modify `src/app.rs`, `src/ui.rs`, `src/text.rs`

**Interfaces — Produces:**
```rust
pub enum RecycleError { NoRecycleBin, InUse, Other }
pub fn recycle(path: &Path) -> Result<(), RecycleError>;
pub fn copy_image(pic: &Picture, quarter_turns: u8, path: &Path) -> windows::core::Result<()>;
pub fn copy_path(path: &Path) -> windows::core::Result<()>;
pub fn reveal(path: &Path) -> windows::core::Result<()>;
pub fn set_wallpaper(pic: &Picture, quarter_turns: u8) -> windows::core::Result<()>;
pub fn open_default_apps() -> windows::core::Result<()>;
```

Decisión: durante los 6 s de "Deshacer", la foto sale de la lista pero sigue en su sitio. Pasa a la Papelera al vencer el plazo, al eliminar otra o al cerrar. Si la app falla antes, no se pierde nada.

- [ ] **Step 1: Pruebas que fallan** en `src/app.rs`, con `recycle` simulado: `undo_restores_position`; `expires_after_6s`; `second_delete_commits_first`; `close_commits_pending`; `failure_returns_photo_and_shows_message`; `refresh_does_not_reinsert_pending`.
- [ ] **Step 2:** `cargo test delete` → FAIL. Implementar. → PASS.
- [ ] **Step 3:** `recycle` con `IFileOperation` y `FOFX_RECYCLEONDELETE`; un `IFileOperationProgressSink` cancela si falta `TSF_DELETE_RECYCLE_IF_POSSIBLE`. Prueba `recycles_temp_file` solo con un archivo propio.
- [ ] **Step 4:** `Ctrl+C` copia `CF_DIBV5` a resolución completa y `CF_HDROP`. El fondo se guarda como copia JPEG en `%LOCALAPPDATA%\Visor`. Menú `…` con las cinco opciones del diseño. Probar el fondo solo con permiso del usuario.
- [ ] **Step 5:** `cargo test` → PASS. Commit: `feat: recycle, clipboard and menu`.

---

## Etapa 5: instalación

### Task 12: Ventana única, icono e instalación

**Files:** Create `src/install.rs`, `build.rs`, `assets/visor.ico`; Modify `src/main.rs`, `src/window.rs`

**Interfaces — Produces:** `pub fn plan(exe: &Path) -> Vec<RegWrite>`; `pub fn install() -> io::Result<()>`; `pub fn uninstall() -> io::Result<()>`

Decisión: el propio `visor.exe --install` se instala por usuario en `%LOCALAPPDATA%\Programs\Visor`, crea el acceso directo y registra las extensiones en HKCU. `--uninstall` lo revierte y conserva favoritos y rotaciones. No requiere otro programa.

- [ ] **Step 1: Pruebas que fallan:** `plan_only_touches_hkcu`; `plan_quotes_path` (`"...\visor.exe" "%1"`); `plan_lists_all_supported_extensions`; `uninstall_removes_only_own_keys`; `second_instance_sends_unicode_path`.
- [ ] **Step 2:** `cargo test install` → FAIL. Implementar. → PASS.
- [ ] **Step 3:** Ventana única con mutex con nombre y `WM_COPYDATA`; la primera ventana pasa al frente. Icono incrustado con `rc.exe` desde `build.rs`.
- [ ] **Step 4:** El usuario ejecuta `--install` en su propia terminal: el registro que escribe la app de Claude es privado y no serviría. Después elige Visor como predeterminada en Windows.
- [ ] **Step 5:** Commit: `feat: per-user install`.

### Puerta final

- [ ] `cargo test`, `cargo clippy -- -D warnings` y `cargo build --release` sin errores.
- [ ] Repetir todas las mediciones y compararlas con las metas en `docs/mediciones.md`.
- [ ] Recorrido real: doble clic en JPEG, CR2, ARW, DNG y HEIC; 100 flechas seguidas; ampliar; panel; tira; rotar; favorito; copiar; eliminar y deshacer un archivo de prueba; dos escalas de pantalla.
- [ ] Hash de las fotos usadas, igual antes y después.
