# Punto de enfoque

**Para qué:** comprobar si lo que se quiso enfocar quedó nítido. El verde muestra lo nítido; el recuadro, dónde enfocó la cámara.

**Qué hace**

- `E` muestra u oculta a la vez el verde y un recuadro blanco con borde oscuro. El recuadro sigue el zoom, el desplazamiento y los giros con un grosor constante.
- Usa el tamaño del área si la cámara lo guardó; si no, uno fijo.
- El aviso menciona el recuadro solo si la foto trae el dato.
- Fuentes: `FocusLocation` (0x2027) y `FocusFrameSize` (0x2037) de Sony, en JPEG y ARW; y `SubjectArea` del EXIF estándar.

**Cuándo no aparece**

- El dato falta, está vacío, cae fuera de la imagen o la foto se hizo con enfoque manual.
- Las proporciones no coinciden con las registradas: la foto está recortada.
- El punto es el centro exacto y no hay tamaño de área. Sony escribe el centro cuando no conoce el punto, así que no se puede distinguir.

**Otras marcas** (ampliación)

- Canon: `AFInfo2` (0x26) o `AFInfo3` (0x3C), en JPEG, CR2 y CR3. Marca todas las zonas que lograron enfocar.
- Nikon: `AFInfo2` (0xB7) de las Z y de las réflex en pantalla. Por el visor, las réflex solo guardan el número del punto; en modo automático, las Z tampoco guardan la posición.
- Lumix: `AFPointPosition` (0x4D) y `AFAreaSize` (0xDE).
- Fujifilm: `FocusPixel` (0x1023), en JPEG y RAF.
- iPhone y Samsung: solo `SubjectArea`. Samsung no documenta otro dato.

**Fuera de alcance:** otras marcas, situar los puntos numerados de las réflex Nikon y deducir el punto a partir de la nitidez.

**Alternativas**

- Leer solo esas etiquetas dentro de Dioptra: elegida, por rápida y sin dependencias.
- Incluir ExifTool: más marcas, pero suma un programa externo.
- Otra tecla: separa el recuadro del verde, pero agrega un control.
