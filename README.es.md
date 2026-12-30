<p align="center"><img src="assets/logo.webp" width="120" alt="Logo de Dioptra"></p>

<h1 align="center">Dioptra</h1>

<p align="center">Visor de imágenes para Windows: minimalista, rápido y ligero.</p>

<p align="center"><a href="README.md">English</a> · <b>Español</b></p>

<p align="center"><a href="https://github.com/bntz-studio/Dioptra/releases/latest/download/Dioptra-Instalador.exe"><b>Descargar el instalador</b></a> · <a href="#atajos">Atajos</a> · <a href="CHANGELOG.md">Cambios</a></p>

![Dioptra con una foto, el histograma y la tira de miniaturas](docs/capturas/principal-es.png)

Dioptra abre fotos y archivos RAW de cámara casi al instante y deja la pantalla para la imagen. Los controles se ocultan solos y **nunca modifica tus fotos**.

## Qué hace

- **Ver:** zoom hacia el cursor, pantalla completa, presentación, tira de miniaturas y una ventana por cada foto que abras.
- **Revisar:** histograma, datos de cámara y exposición, zonas enfocadas, luces quemadas y sombras sin detalle.
- **Organizar:** favoritas, copia de favoritas a otra carpeta, orden por nombre o por fecha, compartir y envío a la Papelera con opción de deshacer.
- **Color:** convierte del perfil de la foto al de tu pantalla.
- **Idioma:** español e inglés. Empieza en el de Windows y se cambia en el menú `…`.

## Instalar

1. Descarga [`Dioptra-Instalador.exe`](https://github.com/bntz-studio/Dioptra/releases/latest/download/Dioptra-Instalador.exe).
2. Ábrelo. Se instala solo para tu usuario, sin permisos de administrador.
3. En la ventana de Windows que se abre, elige Dioptra como aplicación predeterminada si quieres.

El instalador no está firmado, así que Windows puede mostrar un aviso de SmartScreen. Para comprobar que el archivo es el original, compara su suma con [la publicada](https://github.com/bntz-studio/Dioptra/releases/latest/download/Dioptra-Instalador.exe.sha256):

```powershell
Get-FileHash .\Dioptra-Instalador.exe
```

- **Actualizar:** abre el instalador nuevo. Se conservan tus favoritas y ajustes.
- **Desinstalar:** desde Configuración → Aplicaciones de Windows.

**Requisitos:** Windows de 64 bits. Solo se ha probado en Windows 11.

## Formatos

| Formato | Compatibilidad |
|---|---|
| JPG, PNG, WebP, BMP, TIFF | Sí |
| GIF | Solo el primer fotograma |
| RAW: CR2, ARW, DNG | Sí, con la vista previa que guarda la cámara |
| RAW: NEF, SRF, SR2, CR3, RAF | Se intentan abrir, sin garantía: no se han probado con archivos reales |
| HEIC, HEIF, AVIF | Con las extensiones de imagen de Microsoft Store instaladas |

## Atajos

| Tecla | Acción |
|---|---|
| `←` `→` | Foto anterior o siguiente |
| `Espacio` / `Mayús+Espacio` | Siguiente / anterior |
| `Inicio` `Fin` | Primera o última de la carpeta |
| Rueda | Zoom hacia el cursor |
| Doble clic | Alternar entre ajustar y 100 % |
| `0` / `1` | Ajustar a la ventana / 100 % |
| `F` o `F11` | Pantalla completa |
| `F5` | Presentación |
| `T` | Tira de miniaturas |
| `I` | Histograma y datos |
| `E` o `F4` | Resaltar lo enfocado, en verde, y enmarcar el punto donde enfocó la cámara (Sony, Canon, Nikon, Lumix, Fujifilm y celulares que lo guardan) |
| `L` | Marcar luces quemadas en rojo y sombras sin detalle en azul |
| `R` | Rotar la vista 90° |
| `S` / `Mayús+S` | Marcar como favorita / ver solo favoritas |
| `Ctrl+O` | Abrir |
| `Ctrl+C` | Copiar la imagen |
| `Ctrl+Mayús+E` | Mostrar en el Explorador |
| `Supr` / `Ctrl+Z` | Enviar a la Papelera / deshacer |
| `Esc` | Salir de pantalla completa o cerrar |

## Tus fotos y tus datos

- Dioptra nunca escribe en una foto. Rotar solo cambia la vista.
- Solo mueve archivos a la Papelera cuando se lo pides. Si la unidad no tiene Papelera, no borra nada.
- No se conecta a internet ni recoge datos. Las fotos que solo están en la nube las descarga Windows cuando las abres.
- Las favoritas, rotaciones y ajustes se guardan en `%LOCALAPPDATA%\Dioptra\dioptra.json`.

## Rendimiento

Medido en un Intel Core 7 150U con 16 GB, con los archivos ya leídos antes por Windows:

| Archivo | Abrir | Pasar a la siguiente |
|---|---|---|
| JPG, 25 MP | 191 ms | 4,7 ms |
| CR2, 24 MP | 188 ms | 4,5 ms |
| ARW, 33 MP | 207 ms | 5,4 ms |
| HEIC, 12 MP | 961 ms | 6,8 ms |

Con el histograma visible, pasar de foto puede tardar hasta un refresco de pantalla. El método y el resto de medidas están en [docs/mediciones.md](docs/mediciones.md); son anteriores a la última mejora de HEIC y a la interfaz actual.

## Compilar

Hace falta [Rust](https://rustup.rs) 1.85 o posterior con las herramientas de C++ de Visual Studio y el SDK de Windows.

```powershell
cargo test
```

```powershell
powershell -ExecutionPolicy Bypass -File herramientas\empaquetar.ps1
```

El segundo comando genera el instalador y su suma SHA-256 en `instalador`.

| Carpeta | Contenido |
|---|---|
| `src` | Código, en Rust con Direct2D y WIC |
| `tests` | Pruebas del programa completo |
| `docs` | [Diseño](docs/superpowers/specs/2026-12-29-visor-imagenes-design.md), plan y mediciones |
| `herramientas` | Generación del instalador |

## Licencia

[MIT](LICENSE) © 2026 BNTZ Studio. Puedes usar, modificar y distribuir Dioptra si conservas el aviso de licencia. Las bibliotecas incluidas conservan sus licencias, en [LICENCIAS-TERCEROS.md](LICENCIAS-TERCEROS.md).
