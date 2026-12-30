<p align="center"><img src="assets/logo.webp" width="120" alt="Dioptra logo"></p>

<h1 align="center">Dioptra</h1>

<p align="center">A minimalist, fast and lightweight image viewer for Windows.</p>

<p align="center"><b>English</b> · <a href="README.es.md">Español</a></p>

<p align="center"><a href="https://github.com/bntz-studio/Dioptra/releases/latest/download/Dioptra-Instalador.exe"><b>Download the installer</b></a> · <a href="#shortcuts">Shortcuts</a> · <a href="CHANGELOG.md">Changelog</a></p>

![Dioptra showing a photo, the histogram and the filmstrip](docs/capturas/principal.png)

Dioptra opens photos and camera RAW files almost instantly and leaves the screen to the image. Its controls hide on their own, and it **never modifies your photos**.

## What it does

- **View:** zoom towards the cursor, full screen, slideshow, filmstrip, and a separate window for each photo you open.
- **Review:** histogram, camera and exposure data, areas in focus, blown highlights and shadows without detail.
- **Organize:** favorites, copying favorites to another folder, sorting by name or date, sharing, and sending to the Recycle Bin with undo.
- **Color:** converts from the photo's profile to your screen's.
- **Language:** English and Spanish. It starts in the language Windows uses; change it from the `…` menu.

## Install

1. Download [`Dioptra-Instalador.exe`](https://github.com/bntz-studio/Dioptra/releases/latest/download/Dioptra-Instalador.exe).
2. Open it. It installs for your user only, without administrator rights.
3. In the Windows settings page that opens, choose Dioptra as your default app if you like.

The installer isn't signed, so Windows may show a SmartScreen warning. To check that you have the original file, compare its hash with [the published one](https://github.com/bntz-studio/Dioptra/releases/latest/download/Dioptra-Instalador.exe.sha256):

```powershell
Get-FileHash .\Dioptra-Instalador.exe
```

- **Update:** open the new installer. Your favorites and settings are kept.
- **Uninstall:** from Settings → Apps in Windows.

**Requirements:** 64-bit Windows. Only tested on Windows 11.

## Formats

| Format | Support |
|---|---|
| JPG, PNG, WebP, BMP, TIFF | Yes |
| GIF | First frame only |
| RAW: CR2, ARW, DNG | Yes, using the preview the camera embeds |
| RAW: NEF, SRF, SR2, CR3, RAF | Attempted, with no guarantee: not tested with real files |
| HEIC, HEIF, AVIF | With the Microsoft Store image extensions installed |

## Shortcuts

| Key | Action |
|---|---|
| `←` `→` | Previous or next photo |
| `Space` / `Shift+Space` | Next / previous |
| `Home` `End` | First or last in the folder |
| Wheel | Zoom towards the cursor |
| Double-click | Switch between fit and 100% |
| `0` / `1` | Fit to window / 100% |
| `F` or `F11` | Full screen |
| `F5` | Slideshow |
| `T` | Filmstrip |
| `I` | Histogram and data |
| `E` or `F4` | Highlight areas in focus, in green, and frame the point where the camera focused (Sony, Canon, Nikon, Lumix, Fujifilm and phones that record it) |
| `L` | Mark blown highlights in red and shadows without detail in blue |
| `R` | Rotate the view 90° |
| `S` / `Shift+S` | Add to favorites / show favorites only |
| `Ctrl+O` | Open |
| `Ctrl+C` | Copy the image |
| `Ctrl+Shift+E` | Show in File Explorer |
| `Del` / `Ctrl+Z` | Send to the Recycle Bin / undo |
| `Esc` | Exit full screen, or close |

## Your photos and your data

- Dioptra never writes to a photo. Rotating only changes the view.
- It only moves files to the Recycle Bin when you ask. If the drive has no Recycle Bin, nothing is deleted.
- It doesn't connect to the internet or collect data. Photos stored only in the cloud are downloaded by Windows when you open them.
- Favorites, rotations and settings are stored in `%LOCALAPPDATA%\Dioptra\dioptra.json`.

## Performance

Measured on an Intel Core 7 150U with 16 GB, with the files already read once by Windows:

| File | Open | Move to the next |
|---|---|---|
| JPG, 25 MP | 191 ms | 4.7 ms |
| CR2, 24 MP | 188 ms | 4.5 ms |
| ARW, 33 MP | 207 ms | 5.4 ms |
| HEIC, 12 MP | 961 ms | 6.8 ms |

With the histogram visible, moving to the next photo can take up to one screen refresh. The method and the other measurements are in [docs/mediciones.md](docs/mediciones.md) (in Spanish); they predate the latest HEIC improvement and the current interface.

## Build

You need [Rust](https://rustup.rs) 1.85 or later with the Visual Studio C++ tools and the Windows SDK.

```powershell
cargo test
```

```powershell
powershell -ExecutionPolicy Bypass -File herramientas\empaquetar.ps1
```

The second command creates the installer and its SHA-256 hash in `instalador`.

| Folder | Contents |
|---|---|
| `src` | Code, in Rust with Direct2D and WIC |
| `tests` | Whole-program tests |
| `docs` | [Design](docs/superpowers/specs/2026-12-29-visor-imagenes-design.md), plan and measurements, in Spanish |
| `herramientas` | Installer packaging |

Code comments are in Spanish.

## License

[MIT](LICENSE) © 2026 BNTZ Studio. You may use, modify and distribute Dioptra as long as you keep the license notice. The included libraries keep their own licenses, listed in [LICENCIAS-TERCEROS.md](LICENCIAS-TERCEROS.md).
