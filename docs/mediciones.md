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

## Puerta 1 (2026-12-29)

Desde que se crea el proceso hasta que la foto está en pantalla, con el archivo ya leído antes por Windows. "Paso" es avanzar a una foto precargada. No mide el primer arranque tras encender el PC.

| Archivo | Repeticiones | Abrir | Peor | Paso | Peor | Memoria | Pico |
|---|---|---|---|---|---|---|---|
| JPEG 25 MP | 10 | 218 ms | 270 ms | 2.7 ms | 22.7 ms | 202 MB | 236 MB |
| CR2 24 MP | 10 | 175 ms | 188 ms | 2.2 ms | 15.8 ms | 141 MB | 142 MB |
| ARW 33 MP | 10 | 234 ms | 258 ms | 2.5 ms | 6 ms | 196 MB | 205 MB |
| DNG Galaxy S25 | 10 | 212 ms | 239 ms | 2 ms | 15.6 ms | 173 MB | 177 MB |
| JPEG progresivo 40 MP | 3 | 754 ms | 756 ms | 2.9 ms | 17.3 ms | 196 MB | 228 MB |
| HEIC 12 MP | 3 | 899 ms | 899 ms | 2.2 ms | 7.6 ms | 556 MB | 625 MB |

Ejecutable: 0.46 MB.

## Etapa 2, con controles visibles (2026-12-29)

Siete repeticiones por archivo, mismo método que la puerta 1.

| Archivo | Abrir | Peor | Paso | Peor | Memoria |
|---|---|---|---|---|---|
| JPEG 25 MP | 219 ms | 237 ms | 4.9 ms | 25.4 ms | 222 MB |
| CR2 24 MP | 187 ms | 199 ms | 4 ms | 12.4 ms | 161 MB |
| ARW 33 MP | 229 ms | 253 ms | 5.4 ms | 8.5 ms | 214 MB |
| DNG Galaxy S25 | 246 ms | 284 ms | 4.8 ms | 12.4 ms | 193 MB |

Memoria con un CR2: 109 MB ajustada, 388 MB ampliada y 112 MB al pasar a la siguiente. Ejecutable: 509952 bytes.

## Etapa 3, con conversión de color (2026-12-29)

Cinco repeticiones por archivo, mismo método que la puerta 1.

| Archivo | Abrir | Peor | Paso | Peor | Memoria |
|---|---|---|---|---|---|
| JPEG 25 MP | 189 ms | 238 ms | 5.4 ms | 31.6 ms | 228 MB |
| JPEG Adobe RGB | 290 ms | 307 ms | 10 ms | 21.1 ms | 200 MB |
| CR2 24 MP | 155 ms | 169 ms | 4.8 ms | 20.6 ms | 161 MB |
| ARW 33 MP | 196 ms | 206 ms | 5.4 ms | 8.5 ms | 214 MB |
| DNG Galaxy S25 | 181 ms | 204 ms | 6.6 ms | 20.3 ms | 204 MB |
| HEIC iPhone (Display P3) | 906 ms | 996 ms | 5 ms | 17.1 ms | 551 MB |

Ejecutable: 658944 bytes.

## Etapa 4 (2026-12-29)

Cinco repeticiones por archivo, mismo método. Panel y tira cerrados.

| Archivo | Abrir | Peor | Paso | Peor | Memoria |
|---|---|---|---|---|---|
| JPEG 25 MP | 206 ms | 260 ms | 6.7 ms | 17.9 ms | 229 MB |
| CR2 24 MP | 180 ms | 200 ms | 4.4 ms | 20.5 ms | 161 MB |
| ARW 33 MP | 235 ms | 267 ms | 5 ms | 11.8 ms | 217 MB |
| DNG Galaxy S25 | 226 ms | 244 ms | 7 ms | 20.6 ms | 203 MB |
| HEIC iPhone | 926 ms | 1100 ms | 5.1 ms | 20.6 ms | 575 MB |

Ejecutable: 884736 bytes.

## Versión final frente a las metas (2026-12-29)

Cinco repeticiones por archivo, mismo método. Metas: JPEG < 300 ms, CR2 y ARW < 400 ms, paso < 50 ms, memoria < 300 MB, ejecutable < 10 MB.

| Archivo | Abrir | Peor | Paso | Peor | Memoria |
|---|---|---|---|---|---|
| JPEG 25 MP | 191 ms | 217 ms | 4.7 ms | 19.3 ms | 224 MB |
| CR2 24 MP | 188 ms | 195 ms | 4.5 ms | 17.4 ms | 163 MB |
| ARW 33 MP | 207 ms | 222 ms | 5.4 ms | 9.3 ms | 216 MB |
| DNG Galaxy S25 | 203 ms | 222 ms | 6.7 ms | 16.5 ms | 210 MB |
| HEIC iPhone | 961 ms | 974 ms | 6.8 ms | 18.3 ms | 572 MB |

60 flechas seguidas en ARW, ventana de 1200x800, con panel y tira: mediana 16,6 ms por paso, que es un fotograma.

Ejecutable: 950784 bytes.
