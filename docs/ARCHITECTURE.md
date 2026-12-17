# Arquitectura

## Visión general

Un único binario cumple dos papeles:

- **Visor**: la ventana nativa (`proyector window`, el modo por defecto) o, si se pide, la TUI (`proyector tui`) en un pane. Ambos son dueños del mismo socket, así que los agentes no distinguen entre ellos.
- **CLI** (`proyector publish …`): lo que invocan los agentes desde cualquier pane.

```text
 agente (cualquier pane)                         pane del plugin
┌──────────────────────┐   1 línea JSON        ┌───────────────────────────────┐
│ proyector      │ ───────────────────▶  │ hilo IPC (accept bloqueante)  │
│   publish / update   │   socket local        │        │ canal mpsc           │
│                      │ ◀───────────────────  │        ▼                      │
│                      │   1 línea JSON        │ hilo UI: valida, guarda,      │
└──────────┬───────────┘                       │          redibuja             │
           │ si no hay visor                   └───────┬───────────────────────┘
           ▼                                           │
   ┌────────────────────────────── disco ──────────────▼─────────┐
   │ meta/<id>.json  data/<id>.json  files/<img>  events.jsonl   │
   └──────────────────────────────▲──────────────────────────────┘
                                  │ wait / events (lectura incremental)
                          agente esperando respuesta
```

El disco es la fuente de verdad. El IPC solo añade inmediatez: si el visor está cerrado, el CLI aplica la misma operación directamente sobre el almacén y el artifact aparece al abrir el panel.

## Módulos

| Módulo | Responsabilidad | E/S |
| --- | --- | --- |
| `protocol/artifact.rs` | Modelos, contenido tipado por tipo, validación y saneado | Ninguna |
| `protocol/events.rs` | Mensajes de IPC y eventos de usuario | Ninguna |
| `storage/repository.rs` | Persistencia, historial, ingesta de imágenes, log de eventos | Disco |
| `transport/mod.rs` | `handle()`: aplica una petición al almacén | — |
| `transport/ipc.rs` | Socket local, token, hilo de escucha, cliente | Socket |
| `renderer/*` | Un renderer por tipo; caché de imágenes | Lee `files/` |
| `share/` | Exporta un artifact como página HTML autónoma (`page.css`, `page.js`, `reels.svg`) | Disco |
| `extensions.rs` | Busca y ejecuta las extensiones del usuario al publicar | Procesos |
| `terminal/capabilities.rs` | Detección del protocolo gráfico | Consulta al terminal |
| `interaction/mod.rs` | Máquina de estados de navegación (tecla → comando) | Ninguna |
| `interaction/actions.rs` | Ejecuta acciones y genera eventos | Disco, abrir URL |
| `interaction/clipboard.rs` | Copiar al portapapeles | Portapapeles |
| `app.rs` | TUI: layout, dibujo y bucle de eventos | Terminal |
| `gui/session.rs` | Lógica de la ventana: selección, peticiones y confirmaciones (sin dibujo) | Disco |
| `gui/view.rs` | Dibuja cada tipo de artifact con egui | Lee `files/` |
| `gui/chrome.rs` | Lista, cabecera, herramientas, barra de aprobación y paleta | — |
| `gui/files.rs` | «Nueva proyección» y «Descargar» | Disco |
| `gui/icons.rs` | Iconos SVG de la ventana | — |
| `gui/shell.rs` | La carcasa de casetera: franja superior, marco, teclas, carretes y bordes | — |
| `gui/theme.rs` | Colores y estilos; los claros son para las páginas compartidas | — |
| `gui/mod.rs` | Ventana nativa y diálogos del sistema | Ventana |
| `gui/launch.rs` | Abre la ventana como proceso independiente o la trae al frente | Procesos |
| `cli.rs` | Argumentos y comandos para agentes | — |
| `config.rs`, `time.rs`, `error.rs` | Rutas y límites, RFC 3339, errores con código | — |

Las dependencias van en un solo sentido: `protocol` no conoce a nadie; `storage` y `renderer` dependen de `protocol`; `app` y `cli` orquestan.

## Decisiones de diseño

**Archivos en lugar de SQLite.** El historial son como mucho unos cientos de documentos pequeños. Con un archivo por artifact se evita compilar C, cada escritura es atómica (archivo temporal + `rename`) y no hay un índice compartido que dos procesos puedan corromper.

**Metadatos separados del contenido.** `meta/<id>.json` guarda solo lo que necesita el historial (título, tipo, agente, estado). El visor mantiene esa lista en memoria y lee `data/<id>.json` únicamente para los artifacts en pantalla, que son dos como máximo.

**Sin Tokio.** El visor no tiene concurrencia real: un hilo bloqueado en `accept` (sin CPU en reposo) y hilos efímeros por conexión que solo analizan y autentican. Las peticiones llegan por canal al hilo de UI, único dueño del almacén, así que no hay locks.

**Una sola ruta de validación.** `transport::handle` es el único punto donde una petición toca el almacén, tanto si llega por IPC como si el CLI escribe en disco. Ambos caminos aplican las mismas reglas.

**Confirmaciones atadas a lo que se vio.** El diálogo nativo corre fuera del hilo de UI, así que los agentes pueden seguir publicando mientras está abierto. Cada confirmación guarda el id y la revisión mostrados; si ya no coinciden, el «Sí» no ejecuta nada.

**La ventana no hereda la salida del CLI.** En Windows, `launch.rs` quita la marca de herencia a stdin, stdout y stderr antes de crear el proceso. Sin esto, quien capture la salida de `publish --show` podría quedarse esperando hasta que se cerrara la ventana.

**Interacción como máquina de estados pura.** `UiState::handle_key` recibe una tecla y devuelve un `Command` sin hacer E/S. Toda la navegación se prueba sin terminal.

**Hilo por conexión con tope.** Los named pipes de Windows no admiten timeouts de E/S. Para que un cliente que se conecta y calla no bloquee la escucha, cada conexión tiene su hilo efímero, con un máximo de 8 simultáneas.

## Añadir un tipo de artifact

El sobre (`Artifact`) trata `type` como texto y `content` como JSON opaco, así que almacenamiento, transporte e historial no cambian. Si el tipo se puede expresar con los que ya existen, no hace falta tocar el código: escribe una [extensión](../README.md#extensiones-tus-propios-tipos). Para uno integrado hacen falta seis pasos:

1. Añadir la variante a `Content` y su rama en `Content::parse` (`protocol/artifact.rs`), con su validación.
2. Añadir el nombre a `ARTIFACT_TYPES`.
3. Crear `renderer/<tipo>.rs` y su rama en `renderer::render`, más el icono en `type_icon`.
4. Dibujarlo en la ventana: una rama en `gui/view.rs`, su icono en `gui/icons.rs`, su nombre en `chrome::kind_name` (los tests avisan si falta alguno de los dos), su archivo en `files::download` y su color en `gui/theme.rs`.
5. Opcional: una rama en `cli::build_input` para publicarlo con argumentos, y en `Content::copy_text` si es copiable. Sin esto ya se puede publicar con `publish json`.
6. Su HTML para compartir: una rama en `share::body` (el compilador la exige) y su estilo en `share/page.css`.

## Seguridad

Todo lo que publica un agente se trata como no confiable.

| Riesgo | Medida |
| --- | --- |
| Path traversal | Un artifact `image` solo puede referenciar un nombre de archivo simple dentro de `files/`. El CLI copia ahí la imagen; el visor nunca abre una ruta del agente. Los ids se limitan a `[A-Za-z0-9._-]`. |
| Archivos enormes | Límite de bytes antes de copiar, límite de dimensiones leyendo solo la cabecera y tope de memoria del decodificador (128 MB). |
| Inyección de escapes de terminal | Se eliminan los caracteres de control de todo texto al validar. |
| HTML / JavaScript | Markdown muestra el HTML como texto literal. La ventana no tiene ningún intérprete. |
| Páginas compartidas | Todo el texto se escapa, los diagramas van como imagen y los enlaces solo pueden ser `http`, `https` o `mailto`. Una Content-Security-Policy impide cargar nada de fuera y solo deja correr el script propio (con nonce). |
| Ejecución de comandos | No hay ningún tipo de acción que ejecute comandos. Las extensiones solo se ejecutan si el usuario las instaló en `<home>/extensions/`, en el CLI que publica y sin shell; su respuesta se valida como cualquier otra. Los tipos desconocidos se rechazan al publicar. |
| URLs | Solo `http://` y `https://`, sin espacios, comillas ni credenciales embebidas. Se validan al publicar y otra vez antes de abrir. La URL se pasa como argumento único, sin shell, y siempre pide confirmación. |
| Acceso al IPC | Unix: socket dentro de un directorio `0700`. Windows: cada petición debe llevar un token de 256 bits guardado en el perfil del usuario; se compara en tiempo constante. |
| JSON malformado o gigante | Esquema validado con `serde`; las líneas que superan el límite se rechazan. |
| Acciones sensibles | `open_url`, `dismiss` y cualquier acción con `confirm: true` requieren confirmación. Con `risk: "high"`, todas: solo el agente sabe cuál es la dañina y puede olvidar marcarla. |

Límite conocido: los procesos del mismo usuario se consideran autorizados. Cualquiera de ellos puede leer el token y publicar, igual que puede ejecutar el CLI.

## Pruebas

```sh
cargo test
```

| Suite | Cubre |
| --- | --- |
| Unitarias (`src/`) | Serialización, validación, URLs, saneado, RFC 3339, cada renderer, detección de protocolo, máquina de estados, autenticación |
| `tests/storage.rs` | Persistencia tras reabrir, orden, actualización, límites, traversal, eventos |
| `tests/ipc.rs` | Ida y vuelta real por socket / named pipe, token incorrecto, aislamiento |
| `tests/app.rs` | El visor sobre un backend de prueba: layout, navegación, acciones, copiar, actualizaciones en vivo |
| `tests/cli.rs` | El binario real de extremo a extremo, con y sin visor |

Los fixtures están en `tests/fixtures/`.
