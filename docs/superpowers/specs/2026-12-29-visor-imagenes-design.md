# Visor de imágenes minimalista: diseño

Fecha: 2026-12-29. Estado: aprobado. Actualizado después con el análisis de los DNG y la forma de instalación.
Base: el PDF "Especificación Técnica - Visor de Imágenes Minimalista para Windows". Donde difieren, vale este documento.
**[P]** marca una propuesta mía que aún no has confirmado.

## 1. Intención

Un visor para uso personal en Windows 11: estética minimalista, muy rápido y ligero. Doble clic en una foto y aparece sola, sin interfaz que estorbe.

**Lo haría fracasar:** que se sienta lento al abrir o al pasar fotos, que los controles distraigan o que modifique o pierda un original.

**No es:** un editor, un revelador RAW ni un catálogo.

## 2. Lo comprobado en este PC

Equipo: Intel Core 7 150U, gráfica integrada, 16 GB de RAM, pantalla de 1920x1200. Rust y Visual Studio Build Tools instalados. Códecs de Windows para RAW, HEIF, HEVC, AV1 y WebP instalados.

Archivos en Imágenes, Escritorio, Documentos, Descargas y OneDrive (incluye imágenes que no son fotos):

| Formato | Cantidad | Resultado con los códecs de Windows |
|---|---|---|
| JPG/JPEG | 11.537 | Funciona |
| CR2 | 6.660 | Funciona. Canon 1500D: vista previa de 6000x4000 |
| PNG | 1.390 | No probado |
| WebP | 1.335 | Funciona |
| DNG | 1.252 | **Parcial**, ver abajo |
| AVIF | 267 | Funciona |
| ARW | 121 | Funciona. Sony A7 IV: vista previa de 7008x4672 |
| HEIC | 13 | Funciona, cerca de 1 s a tamaño completo |
| CR3, NEF, RAF | 0 | Sin archivos para probar |

Tiempos de muestras pequeñas (5 archivos por cámara), medidos desde PowerShell y no desde la app:

| | Vista previa incrustada | RAW completo |
|---|---|---|
| Canon CR2 | 92-381 ms | 1,3-1,4 s |
| Sony ARW | 190-229 ms | 1,7-2,0 s |

Consecuencias:

1. **No hace falta decodificar el RAW completo.** La vista previa ya tiene resolución casi total y sirve para ver al 100%.
2. Los "< 50 ms" del PDF no se alcanzaron con la vista previa completa. La precarga es lo que hará instantánea la navegación. Decodificar a tamaño de pantalla debería acelerar la apertura; está sin medir.
3. **DNG necesita tratamiento propio.** De 18 DNG locales, los 16 del Galaxy S25 llevan un JPEG incrustado a tamaño completo, que se extraerá sin WIC. Los 2 de Canon convertidos solo llevan un JPEG de 1024 px (el resto es JPEG XL) y se verán como "vista reducida".
4. **1.399 RAW están solo en la nube** (1.234 DNG y 165 CR2). Precargarlos los descargaría sin que lo pidas.

## 3. Enfoques considerados

| Enfoque | A favor | En contra |
|---|---|---|
| **Rust nativo (elegido por ti)** | Apertura y memoria mínimas, acceso directo a los códecs | La interfaz se dibuja a mano |
| Tauri + React (PDF) | Interfaz más fácil de crear | Arranca WebView2 en cada apertura; HEIC, TIFF y RAW exigen conversión |

## 4. Experiencia

```
┌──────────────────────────────────────────────────────────┐
│ DSC0412.ARW · 7008×4672 (33 MP) · 49,9 MB · ARW   ─ □ ✕  │
│                                          ┌─────────────┐ │
│                                          │ ▁▃▇▅▂▁      │ │
│  ‹              F O T O                  │ 35 mm  f/4  │›│
│                                          │ 1/250  100  │ │
│                                          └─────────────┘ │
│ 12 / 240     ( −  Ajustar  +  │ ⟳  ☆  ⛶  ⓘ  │ … )       │
└──────────────────────────────────────────────────────────┘
```

**Estilo:** lienzo `#121212`; superficies `rgba(30,30,30,0.72)` con desenfoque de 16 px y borde blanco al 8%; texto `#F3F3F3` y secundario `#9E9E9E`; Segoe UI Variable.

**Controles:** aparecen al mover el ratón y se desvanecen en 300 ms tras 3 s de inactividad. No se ocultan con el cursor encima ni con un menú abierto. [P]

**Panel EXIF e histograma:** oculto la primera vez; después recuerda tu elección. [P] Muestra cámara, lente, focal, apertura, velocidad, ISO y espacio de color. Un dato ausente no se muestra. En RAW, el histograma es el de la vista previa JPEG.

**Tira de miniaturas:** oculta; aparece con `T` o al llevar el cursor al borde inferior.

**Sin archivo:** abrir la app sola muestra "Arrastra una foto o pulsa Ctrl+O". También se puede arrastrar una foto a la ventana. [P]

| Entrada | Acción |
|---|---|
| `←` / `→` | Anterior / siguiente; se detiene en los extremos [P] |
| Rueda | Zoom centrado en el cursor |
| Arrastrar | Mover la foto ampliada |
| Doble clic | Ajustar / 100% |
| `I`, `T` | Panel EXIF, miniaturas |
| `F` o `F11` | Pantalla completa |
| `R` | Rotar 90° en sentido horario |
| `S` | Favorito [P] |
| `Ctrl+C` | Copiar la imagen |
| `Supr` | A la Papelera, con "Deshacer" durante 6 s [P] |
| `Esc` | Salir de pantalla completa; si no, cerrar |

**Menú …:** abrir en el Explorador, copiar ruta, fondo de pantalla, eliminar y aplicaciones predeterminadas.

## 5. Reglas de comportamiento

- **Originales intactos.** La app nunca escribe en una foto. La única acción sobre archivos es moverlos a la Papelera cuando lo pides.
- **Rotación:** solo cambia la vista y se recuerda. [P] Se respeta la orientación EXIF.
- **Favoritos y rotaciones:** se guardan por ruta en un JSON en `%LOCALAPPDATA%`. Mover o renombrar un archivo fuera de la app pierde su marca. [P]
- **Papelera:** si la unidad no tiene Papelera, no se borra y se avisa. [P]
- **Orden:** por nombre con orden natural (`foto2` antes que `foto10`). No copia otros órdenes que tengas en el Explorador. [P]
- **RAW + JPEG del mismo disparo:** aparecen como dos fotos. [P]
- **Archivos solo en la nube:** nunca se precargan. En la tira llevan un icono de nube y se descargan solo al abrirlos o al detenerte 500 ms en ellos. [P]
- **Archivos dañados o no compatibles:** mensaje breve en el lienzo; la navegación sigue.
- **Ventana única:** abrir otra foto reutiliza la ventana. [P]
- **Color:** se convierte del perfil incrustado al de la pantalla; sin perfil se asume sRGB.
- **Idioma:** español, con los textos reunidos en un solo módulo para añadir inglés después. [P]

## 6. Arquitectura

Rust con el crate `windows`: Win32 para la ventana, Direct2D/DirectWrite para dibujar y WIC para decodificar.

| Módulo | Responsabilidad |
|---|---|
| `app` | Estado y órdenes; sin dependencias de Windows |
| `window` | Ventana sin bordes, entrada, DPI, ajuste de ventanas de Windows 11 |
| `render` | Foto, zoom, color, desenfoque |
| `ui` | Controles, fundidos, zonas de clic |
| `decode` | Elegir decodificador, vista previa RAW, escala, orientación |
| `cache` | Precarga, prioridades, cancelación, límite de memoria |
| `folder` | Lista, orden, cambios en la carpeta, estado en la nube |
| `metadata` | EXIF e histograma |
| `store` | Ajustes, favoritos y rotaciones, con escritura atómica |
| `shell` | Papelera, portapapeles, fondo, Explorador, asociaciones |

**Flujo:** ruta → decodificar a tamaño de pantalla en un hilo de trabajo → mostrar → precargar `n+1`, `n-1`, `n+2` → EXIF e histograma. La resolución completa se carga solo al ampliar. El hilo de la ventana nunca espera al disco. Al pasar fotos deprisa se cancela el trabajo obsoleto.

**RAW y DNG:** buscar primero el mayor JPEG incrustado; si no hay, probar WIC. Si la imagen es pequeña, indicar "vista reducida"; si no hay ninguna, mostrar el mensaje de no compatible.

## 7. Objetivos medibles

Son metas que se comprobarán en este PC, no resultados.

| Medida | Meta |
|---|---|
| Apertura hasta ver un JPEG | < 300 ms |
| Apertura hasta ver un CR2 o ARW | < 400 ms |
| Pasar a una foto precargada | < 50 ms |
| Memoria navegando, sin ampliar | < 300 MB |
| Ejecutable | < 10 MB |

Las metas de apertura excluyen el primer arranque tras encender el PC y los archivos en la nube.

## 8. Orden de trabajo

1. **Núcleo rápido:** ventana, abrir, flechas, precarga y vista previa RAW. Medir las metas y resolver DNG. Si no se cumplen, se revisa contigo antes de seguir.
2. **Interacción:** zoom, movimiento, pantalla completa, controles y fundidos.
3. **Información:** EXIF, histograma, color y miniaturas.
4. **Acciones:** rotar, favoritos, copiar, Papelera y menú.
5. **Instalación:** icono, instalación por usuario desde el propio ejecutable y asociaciones de archivos. Windows exige que elijas tú la app predeterminada.

**Pruebas:** automáticas para orden, caché, zoom, almacenamiento y elección de decodificador; archivos de muestra por formato; medición de tiempos y memoria. Las pruebas de Papelera usan solo archivos creados para ello.

## 9. Fuera de la primera versión

Recorte, compartir, SVG, inglés, revelado RAW completo, GIF animado (se ve el primer fotograma) y segundo instalador. CR3, NEF y RAF se intentarán abrir con Windows, sin garantía por falta de archivos de prueba.

## 10. A criterio de quien lo construya

Versiones de dependencias, detalles de animación, dibujo de iconos, número de hilos y herramienta del instalador, siempre que se respeten las secciones 5 y 7.

## Nombre e icono (2026-12-29)

La aplicación se llama **Dioptra**. El icono sale del logo del usuario (`assets/logo.webp`), con fondo transparente, de 16 a 256 px.
El ejecutable es `dioptra.exe` y los ajustes se guardan en `%LOCALAPPDATA%\Dioptra\dioptra.json`.

## Favoritas (2026-12-29)

- **Solo favoritas** (`Mayús+S` o menú `…`): las flechas, la tira y el contador recorren solo las favoritas de la carpeta. El contador lleva una estrella.
  Si la foto actual no es favorita, pasa a la más cercana. Al quitar una estrella, la foto sale de la vista al pasar a otra, para poder rectificar.
  Abrir otra foto o reiniciar vuelve a mostrar todas.
- **Copiar favoritas a…** (menú `…`): copia los archivos con estrella de la carpeta actual mediante la copia de Windows (progreso, cancelar y conflictos).
  No modifica los originales. Las que solo están en la nube se descargan, porque el usuario lo pide.
- Descartado: copiar también el RAW o JPEG hermano, y recordar la vista entre sesiones.

## HEIC

El códec de Windows reparte cada HEIC entre todos los núcleos, así que decodificar dos a la vez retrasa la primera (unos 350 ms sola, 540 acompañada). La foto visible se decodifica sin vecinas en marcha y estas se preparan después, de una en una. Apertura media: de 840 a 560 ms. El resto es carga del códec (unos 100 ms) y decodificación.

## Flechas

Anterior y siguiente están siempre en los bordes y a la misma altura. Con el panel de información abierto bajan lo justo para quedar debajo de él; solo en ventanas muy bajas la derecha se coloca a su lado. Cada una aparece cuando el ratón está a unos 100 puntos y se va al alejarse o tras 3 s sin moverlo.

## Tira y comparación

- **Tira:** con la tira a la vista, el gesto horizontal del panel táctil la recorre sin cambiar de foto; sobre ella también sirve la rueda vertical. Se detiene en los extremos y vuelve a su sitio al cambiar de foto.
- **Zoom:** si la foto está ampliada, la siguiente se abre con el mismo zoom y la misma parte de la imagen. Ajustada, sigue ajustada. Abrir otro archivo empieza ajustado.
- La última foto que se dejó ampliada se conserva completa (hasta 60 MP) para volver a ella al instante. Se libera al ajustar y pasar de foto.

## Luces quemadas y sombras

- `L` o el menú `…` marcan sobre la foto, en rojo, los píxeles con los tres canales a 252 o más y, en azul, los que los tienen a 3 o menos. Los transparentes no se marcan.
- Se miran los colores del archivo, antes de adaptarlos a la pantalla. En un RAW es la vista previa de la cámara, no los datos del sensor.
- Lo calcula la gráfica al dibujar y solo mientras está activado. Se mantiene al cambiar de foto y no se recuerda al cerrar. Nunca se escribe en la foto.

## Teclas para moverse

- `Inicio` y `Fin` van a la primera y a la última foto de la carpeta, o de las favoritas si solo se ven esas. `Espacio` pasa a la siguiente y `Mayús+Espacio` vuelve a la anterior. En los extremos no dan la vuelta.

## Orden por fecha

- El menú `…` alterna entre ordenar por nombre y por fecha, de la más antigua a la más reciente. La foto abierta no cambia y la elección se recuerda para todas las carpetas.
- Se usa la fecha de modificación del archivo: viene con el listado, sin abrir ni descargar ninguna foto. En una muestra de 95 fotos propias coincidió con la de captura en 92. Editar o girar una foto con otro programa puede moverla al final.
- Con la misma fecha, se ordena por nombre.

## Presentación

- `F5` o el menú `…` pasan las fotos solas a pantalla completa, ajustadas y en el orden de la carpeta (o solo las favoritas). `Esc`, `F5` o `F` la terminan y la ventana vuelve a como estaba.
- Cada foto se ve 5 segundos, contados desde que aparece. Pasar a mano reinicia la cuenta. Al llegar al final vuelve a empezar.
- Se saltan las fotos que solo están en la nube: no se descarga nada sin pedirlo.
- La tira y el panel se ocultan mientras dura, sin cambiar los ajustes guardados. La pantalla no se apaga.

## Zonas enfocadas

- `E` o el menú `…` pintan de verde los bordes muy definidos. Es independiente del aviso de luces y sombras, y pueden verse a la vez. Se mantiene al cambiar de foto y no se recuerda al cerrar.
- La foto se analiza siempre reducida a 1920×1200 como máximo, aunque se vea ampliada: a tamaño completo el grano parecería enfocado. Por eso no distingue un desenfoque muy leve.
- Las zonas lisas o de poco contraste no se marcan aunque estén enfocadas.
- Lo calcula la gráfica una vez por foto, solo mientras está activado.

## Varias ventanas

Sustituye a la ventana única: abrir una foto ya no reemplaza la que está abierta.

- Cada foto abierta desde Windows arranca su propio visor, un poco desplazado de los demás para que no se tapen. El puesto se reserva con un cerrojo que Windows suelta al terminar el visor.
- Al soltar fotos en una ventana o elegir varias en el diálogo, se abren en ventanas nuevas, hasta 15 de una vez. Una ventana vacía muestra ella misma la primera.
- Las flechas, la tira y la presentación siguen recorriendo la carpeta en su ventana.
- Favoritas y giros son comunes: se leen de nuevo al activar una ventana. El aspecto (tira, información, orden) es de cada una hasta que se abra otra.
- Los visores guardan de uno en uno, con un archivo `.lock`, y cada uno aplica solo lo que cambió.
- Cada ventana usa su propia memoria.

## Interfaz de la especificación «Visor Dioptra»

Se aplica su distribución sobre el visor nativo. Sustituye a lo dicho antes sobre barra, menú, título y panel.

- **Cabecera:** una sola barra con nombre, etiqueta RAW, tamaño, peso, ISO, velocidad y apertura; a la derecha, Compartir y los botones de la ventana. Compartir abre el panel de Windows con el archivo original.
- **Barra inferior:** flechas y contador, zoom y Ajustar (alterna con 100 %), rotar, favorita, enfoque, luces y sombras, información y menú. En ventanas estrechas se quitan Ajustar, enfoque y luces. Mientras carga una foto sigue en su sitio y se puede seguir pasando.
- **Menú:** cinco grupos con sus atajos; Eliminar, solo y al final. En ventanas muy bajas tapa la barra para que quepan todas las filas.
- **Histograma:** visible la primera vez y después como se deje. Muestra cámara, objetivo con focal y color. Oculto, no se calcula.
- **Autoocultado:** cabecera, histograma y barra se van juntos a los 3 s. Los muestran el ratón, la rueda y el teclado, salvo en una presentación. No se ocultan con un menú abierto o el ratón encima.
- **Teclas nuevas:** `0` ajustar, `1` 100 %, `F4` enfoque y `Ctrl+Mayús+E` Explorador.
- **No se aplica:** Tauri, comparar, recorte, revelado RAW completo, varios idiomas, ni `Espacio`, `F5` y `F` con otro uso del que ya tenían. Tampoco los botones Vista y Metadatos: repetían lo que ya hacen Ajustar e información.

## Español e inglés

- Una instalación nueva usa el idioma de Windows: español si lo es, inglés en los demás casos. Queda guardado. Quien ya tenía ajustes de una versión anterior sigue en español.
- El menú `…` ofrece el otro idioma y lo cambia al momento en esa ventana. Las demás ventanas abiertas lo toman al volver a abrirse.
- Cada texto en español es la constante que lo identifica y se traduce al mostrarlo. Una constante sin inglés no compila.
- En inglés, las cifras llevan punto decimal y el porcentaje va sin espacio.
