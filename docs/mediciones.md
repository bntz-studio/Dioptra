# Mediciones

Intel Core 7 150U, 16 GB, pantalla 1920x1200. Compilación release.

## Decodificación (2026-12-29)

Mediana de 5 lecturas con el archivo ya en la caché de disco de Windows; "primera" es la primera lectura. No incluye abrir la ventana.

| Archivo | A tamaño de pantalla | Primera | Completa |
|---|---|---|---|
| CR2 Canon 1500D, 24 MP | 39 ms | 78 ms | 144 ms |
| CR2 Canon 1500D, 24 MP | 46 ms | 57 ms | 141 ms |
| ARW Sony A7 IV, 33 MP | 106 ms | 129 ms | 128 ms |
| ARW Sony A7 IV, 33 MP | 107 ms | 114 ms | 127 ms |
| JPEG, 25 MP | 76 ms | 107 ms | 111 ms |
| JPEG, 40 MP | **677 ms** | 741 ms | 833 ms |
| DNG convertido de Canon | 3 ms (vista reducida, 1024 px) | 17 ms | 3 ms |
| DNG Galaxy S25, 50 MP | 260 ms | 284 ms | 626 ms |
| DNG Galaxy S25, 10 MP | 111 ms | 140 ms | 210 ms |
| HEIC iPhone, 12 MP | 528 ms | 946 ms | 729 ms |

Memoria máxima decodificando a tamaño completo: 430 MB.
