<img src="crates/reqster-gpui/assets/icon/reqster-128.png" width="96" alt="Ícono de Reqster">

# Reqster

Cliente de APIs de escritorio hecho en Rust.
La interfaz usa **GPUI** (el framework con aceleración por GPU del editor Zed)
a través de `gpui-kit` / `gpui-component`. No usa navegador embebido ni
recolector de basura.

![Petición enviada](docs/captura-peticion.png)

Con el tema claro (se cambia con el botón de sol o luna arriba a la derecha):

![Tema claro](docs/captura-modo-claro.png)

## Qué incluye

**Peticiones**
- Métodos GET, POST, PUT, PATCH, DELETE, HEAD y OPTIONS.
- URL con params sincronizados en las dos direcciones.
- Variables de ruta: cada `/:nombre` de la URL (por ejemplo
  `/usuarios/:id/posts/:post`) aparece en Params con su valor, y se reemplaza
  al enviar, en el código generado y al importar o exportar colecciones.
- Encabezados, cada uno se puede activar o desactivar.
- Cuerpo: raw (JSON, texto, XML, HTML, JavaScript), x-www-form-urlencoded,
  form-data (con archivos usando `@ruta`), binario y GraphQL.
- Autorización: Bearer, Basic, API Key (encabezado o query), Digest (MD5 y
  SHA-256), AWS Signature v4 y "heredar" de la colección o carpeta.
  La autorización de una colección o carpeta se edita desde su menú, y en una
  petición que hereda se ve de dónde sale, con un botón para editarla.
- Certificados de cliente (TLS mutuo) por dominio en Ajustes: un certificado
  PEM con su clave, o un archivo PFX/P12 con contraseña. Se usan en HTTPS,
  WebSocket seguro y gRPC con TLS.
- OAuth 2.0 con código de autorización (abre el navegador y recibe la
  respuesta en una dirección local, con PKCE), credenciales del cliente y
  usuario y contraseña. El token se guarda con su vencimiento, se renueva
  solo al enviar si hay token de renovación, y con credenciales del cliente
  se pide solo cuando hace falta.
- Varias pestañas, envío con Ctrl+Enter, cancelar un envío en curso.
- Botón «Código» junto a Guardar (o Ctrl+Shift+C) para generar la petición en
  16 lenguajes y herramientas: cURL, wget, HTTPie, PowerShell, JavaScript
  (fetch), Node.js (axios), Python (requests y http.client), Go (net/http),
  Rust (reqwest), Java (HttpClient), Kotlin (OkHttp), C# (HttpClient), PHP
  (cURL), Ruby (Net::HTTP) y Swift (URLSession). Sale con las variables y la
  autorización ya puestas, con colores, y se puede copiar o guardar en un
  archivo con la extensión que corresponde. La app recuerda el último lenguaje.
- Colores de sintaxis en el cuerpo según el tipo elegido (JSON, XML, HTML o
  JavaScript) y en las consultas GraphQL.
- Autocompletar en GraphQL: «Cargar esquema» lo pide al servidor por
  introspección (con la autorización y los encabezados de la petición) y
  después sugiere campos, argumentos, tipos y valores de enumeraciones
  mientras se escribe, o con Ctrl+Espacio.
- Ejemplos de respuesta: «Guardar como ejemplo» guarda la respuesta actual
  con un nombre. La pestaña Docs de la petición muestra su descripción en
  Markdown y sus ejemplos, que se abren con un clic. Se importan y exportan
  con las colecciones y salen de las respuestas de una especificación OpenAPI.
- Botón "Dar formato" para el cuerpo en JSON, XML o HTML. En JSON respeta el
  orden de las claves y las variables sueltas como `"id": {{id}}`, y si hay un
  error dice en qué línea está y qué falta. En XML avisa si una etiqueta quedó
  sin cerrar.

**Comodidad**
- Pegar un comando cURL en la barra de dirección (por ejemplo, el que copia
  el navegador con "Copiar como cURL") lo convierte en la petición completa:
  método, dirección, encabezados, cuerpo y autorización. El aviso que aparece
  tiene un botón para deshacerlo. Si lo escribís a mano, se convierte al
  apretar Enter.
- Buscador rápido (Ctrl+K, o la caja de búsqueda de arriba): busca en todas
  las colecciones por nombre, dirección, método, colección o carpeta, muestra
  primero las usadas hace poco y se maneja con flechas y Enter.
- Buscador en la barra lateral (Ctrl+Shift+K): filtra por nombre, dirección o
  método, sin importar mayúsculas ni acentos. Enter abre el primer resultado.
- Menú con clic derecho en cada petición: abrir, renombrar, duplicar, copiar
  como cURL, mover a otra carpeta o colección y eliminar. Doble clic para
  renombrar colecciones, carpetas y peticiones.
- Antes de eliminar una colección, carpeta o petición se pide confirmación,
  y el aviso que aparece después tiene un botón para deshacerlo.
- Pestañas: punto naranja si hay cambios sin guardar, aviso al cerrar una
  con cambios, clic del medio para cerrar, menú para cerrar las demás o las
  de la derecha, duplicar una pestaña y volver a abrir la última cerrada
  (Ctrl+Shift+T).
- Botón del ojo arriba a la derecha: muestra las variables que usa la
  petición, con su valor y de dónde sale (entorno, colección o globales), y
  marca las que no tienen valor.
- Ayuda con todos los atajos de teclado (Ctrl+/ o el botón del teclado).
- El cursor del mouse muestra la mano en todo lo que se puede presionar
  (botones, pestañas, casillas y menús) y la barra de texto en los campos.

![Mover una petición](docs/captura-mover-peticion.png)

![Atajos de teclado](docs/captura-atajos.png)

![Generar código](docs/captura-generar-codigo.png)

**Respuesta**
- Estado, tiempo total, tamaño y versión HTTP. Al tocar el tiempo se ve
  cuánto tardó cada parte: búsqueda DNS, conexión TCP y TLS, espera del
  servidor y descarga (o si se reutilizó una conexión abierta).
- Cuerpo con formato y colores según su tipo: JSON, XML y HTML con sangría,
  y también JavaScript, CSS y YAML. Encabezados, cookies y la petición
  tal como salió (con las variables ya reemplazadas).
- "Con formato" o "Tal cual": la respuesta se ve ordenada y con colores por
  defecto, y con un toque se ve el texto exacto que mandó el servidor. La
  elección se recuerda.
- "Árbol" para respuestas JSON: se pliegan y despliegan los objetos y listas,
  se filtra por clave o valor, y en cada fila se copia el valor o su ruta
  (por ejemplo `usuarios[0].nombre`).
- Buscar dentro de la respuesta con Ctrl+F o la lupa, con anterior y
  siguiente.
- La respuesta se puede ver abajo o al costado de la petición, con el botón
  de la derecha de las pestañas. La elección se recuerda.
- Los errores se explican en palabras simples, con qué revisar (servidor
  apagado, dominio mal escrito, HTTPS en un puerto HTTP, certificado vencido
  o de otro dominio, proxy, tiempo agotado), y el detalle técnico debajo.
- Copiar o guardar la respuesta en un archivo. Las binarias se detectan.

**WebSocket**
- Conectar a `ws://` o `wss://` con encabezados, autorización y params.
- Enviar texto, guardar mensajes frecuentes y reenviarlos con un toque.
- Registro de mensajes enviados y recibidos con la hora, más el código y el
  motivo de cierre.

![WebSocket](docs/captura-websocket.png)

**Eventos del servidor (SSE)**
- Escuchar una URL que responde con `text/event-stream`, con cualquier método,
  encabezados, cuerpo y autorización.
- Cada evento aparece con la hora, su nombre (si no es el común), su id y los
  datos de varias líneas. Se puede detener cuando quieras.

![Eventos del servidor](docs/captura-eventos-sse.png)

**gRPC**
- Lista de métodos pedida al servidor (reflexión) o leída de archivos `.proto`.
- Los cuatro tipos de llamada: unaria, stream del servidor, stream del
  cliente (un arreglo JSON, un mensaje por elemento) y bidireccional.
- Mensajes en JSON con un ejemplo armado a partir del esquema.
- Metadatos, autorización, TLS (`grpcs://`) y código de estado con su nombre,
  metadatos de respuesta y trailers.

![gRPC](docs/captura-grpc.png)

**Scripts y pruebas**
- Script "antes de enviar" y script de pruebas en cada petición, con la
  API `pm`: `pm.test`, `pm.expect`, `pm.response.to.have.status`,
  `pm.response.json()`, `pm.environment.set`, `pm.collectionVariables`,
  `pm.globals`, `pm.variables`, `pm.request.headers.upsert`,
  `pm.execution.skipRequest` y más. También la forma vieja con
  `tests["..."]`, `responseBody` y `responseCode`.
- `pm.sendRequest` para hacer otra petición desde un script (por ejemplo,
  pedir un token antes de enviar), con callback o con una promesa (`.then`).
- Scripts a nivel de colección y de carpeta, que corren antes que los de la
  petición. Los dos se editan desde el menú de la colección y el menú (clic
  derecho) de cada carpeta.
- Resultados en la pestaña **Pruebas** de la respuesta: cada prueba con su
  error, las variables que se guardaron y la consola (`console.log`).
- Las variables que guarda un script quedan en el entorno o la colección, así
  se pueden encadenar peticiones (por ejemplo, un login que guarda el token).
- Menú de fragmentos con los casos más comunes y resaltado de sintaxis para
  JavaScript y JSON.
- Se importan y exportan junto con las colecciones.
- El motor es [Boa](https://boajs.dev), escrito en Rust, con límites para que
  un bucle infinito no cuelgue la app.

![Scripts y pruebas](docs/captura-pruebas.png)

**Organización**
- Colecciones con carpetas, variables y autorización propias. Las carpetas se
  crean, renombran y borran desde la app.
- Arrastrar peticiones y carpetas en el árbol para ordenarlas, meterlas en
  otra carpeta o pasarlas a otra colección.
- Entornos y variables globales; `{{variable}}` en URL, encabezados, cuerpo
  y autorización. Variables dinámicas: `{{$guid}}`, `{{$timestamp}}`,
  `{{$isoTimestamp}}`, `{{$randomInt}}`, `{{$randomBoolean}}`.
- Ventana de entornos con buscador, contador, variables secretas (el valor se
  oculta y se ve con el ojo; al exportar quedan marcadas como `secret`) y
  avisos de nombres repetidos o escritos con llaves. Los entornos se pueden
  duplicar, exportar y eliminar con confirmación.
- Edición en bloque en parámetros, encabezados, formularios y variables:
  una línea `clave: valor` por par, y `//` adelante para desactivarla.
- Historial de envíos.
- Ejecutar una colección entera y ver el resultado de cada petición y de
  sus pruebas, con varias vueltas y un archivo de datos CSV o JSON (una fila
  por vuelta, disponible en `pm.iterationData` y como `{{variable}}`).
  Las de gRPC se ejecutan; las de WebSocket y SSE se saltean.
- Importar colecciones y entornos en el formato JSON v2.0 y v2.1, y comandos cURL.
- Importar especificaciones OpenAPI 3 y Swagger 2, en JSON o YAML: una
  carpeta por etiqueta, una petición por operación con sus parámetros, un
  cuerpo de ejemplo armado desde el esquema y la autenticación declarada.
  La dirección base queda en la variable `{{baseUrl}}` de la colección.
- Exportar colecciones al formato JSON v2.1 (ese formato no tiene
  WebSocket ni gRPC, así que esas peticiones quedan afuera del archivo).
- Documentación de la colección: con la descripción de la colección, de sus
  carpetas y de cada petición, sus parámetros, encabezados, cuerpo, un
  ejemplo en cURL y las respuestas de ejemplo. Se abre en el navegador o se
  exporta como HTML o Markdown. Los valores secretos no se incluyen.
- Cookies que se mantienen entre peticiones.
- Ajustes: tiempo máximo, proxy, verificación TLS, seguir redirecciones y
  certificados de cliente.
- Aviso de versión nueva: al abrir consulta la última publicación en GitHub
  y, si hay una más nueva, muestra un botón que lleva a la descarga. Se
  puede apagar en Ajustes.
  El proxy (o `HTTPS_PROXY` / `NO_PROXY` del sistema) vale también para
  WebSocket y gRPC.
- Guardado seguro: el archivo se escribe completo antes de reemplazar al
  anterior, y cada 10 minutos de uso queda una copia en `respaldos/` (se
  guardan las últimas 20). Si el archivo de datos aparece dañado, la app lo
  aparta y abre el respaldo más reciente que esté sano.
- Tema oscuro y claro.
- Ícono propio en la ventana y el menú de aplicaciones, e íconos en pestañas,
  botones y menús.

![Ejecutar una colección](docs/captura-ejecutar-coleccion.png)

**Terminal** (`reqster-cli`): mismas funciones de envío para scripts y CI.

## Descargar

En [Releases](https://github.com/pdf3rn/reqster/releases) hay versiones listas:

- **Windows:** `Reqster-<versión>-windows-x86_64.zip` (trae `reqster.exe` y
  `reqster-cli.exe`) o el `.exe` suelto.
- **Debian, Ubuntu y derivadas:** `reqster_<versión>_amd64.deb`. Se instala con
  `sudo apt install ./reqster_<versión>_amd64.deb` y deja Reqster en el menú.
- **Cualquier Linux:** `Reqster-<versión>-x86_64.AppImage`. Se marca como
  ejecutable (`chmod +x`) y se abre con doble clic.

`SHA256SUMS.txt` tiene las sumas para verificar las descargas.

### Publicar una versión nueva

El flujo `.github/workflows/release.yml` compila para Windows y Linux en
GitHub Actions. Al subir una etiqueta que empiece con `v` arma el `.zip`, el
`.deb` y el AppImage y crea el release con todo adjunto:

```bash
git tag v0.2.0
git push origin v0.2.0
```

Desde la pestaña Actions, con «Run workflow», compila lo mismo sin publicar
nada: los archivos quedan como artefactos de esa ejecución. Para armar los
paquetes de Linux en tu máquina: `packaging/linux/empaquetar.sh target/release
0.2.0 dist` (el AppImage necesita `appimagetool`).

## Cómo compilar

Requiere un Rust estable reciente (probado con 1.100; `rustup update stable`).

En Linux hacen falta las bibliotecas de desarrollo de xkbcommon y un driver
Vulkan (cualquier GPU moderna lo tiene):

```bash
sudo apt install libxkbcommon-dev libxkbcommon-x11-dev libvulkan1 mesa-vulkan-drivers
```

Se compila en Linux y Windows (ver el flujo de releases). GPUI también corre en macOS, pero ahí todavía no lo probé.

```bash
cargo build --release
```

Los binarios quedan en `target/release/`:

- `reqster`: la aplicación de escritorio.
- `reqster-cli`: la herramienta de terminal.

### Instalar en Linux con ícono y acceso en el menú

```bash
cargo build --release
./packaging/linux/instalar.sh
```

Copia el binario a `~/.local/bin`, el ícono a `~/.local/share/icons` y el
archivo `.desktop` a `~/.local/share/applications`, así Reqster aparece en el
menú de aplicaciones y en la barra de tareas con su ícono. No pide permisos de
administrador. La ventana también trae el ícono adentro, así que en X11 se ve
aunque no lo instales.

Los íconos están en `crates/reqster-gpui/assets/icon/`: el original en SVG,
PNG de 16 a 512 px y un `.ico` para Windows.

**Espacios de trabajo**
- Cada espacio tiene sus propias colecciones, entornos, variables globales e
  historial. El primero se llama «Personal»; se cambia, crea, renombra o
  elimina desde el selector junto al logo. La terminal usa el espacio activo.
- Un espacio se puede sincronizar con un repo Git (https, ssh o una carpeta).
  Cada colección y cada entorno va en su propio archivo JSON, así los cambios
  de dos personas en cosas distintas se juntan solos. Con la sincronización
  automática, los cambios se suben unos segundos después de guardarlos y lo
  nuevo del repo se trae cada dos minutos; el ícono de nube junto al nombre del
  espacio muestra cómo va y sincroniza al tocarlo. Si los dos cambiaron lo
  mismo, la app avisa y deja elegir entre quedarse con lo propio o traer lo
  del repo. Usa las credenciales de git del equipo y no sube los valores de
  las variables marcadas como secretas.

## Uso de la aplicación

```bash
./target/release/reqster
```

Atajos principales (Cmd en macOS):

| Teclas | Qué hace |
|---|---|
| Ctrl+Enter | Enviar la petición |
| Ctrl+S | Guardar |
| Ctrl+T / Ctrl+W | Abrir / cerrar pestaña |
| Ctrl+Shift+T | Volver a abrir la última pestaña cerrada |
| Ctrl+Tab / Ctrl+Shift+Tab | Pestaña siguiente / anterior |
| Ctrl+K o Ctrl+P | Buscador rápido: abrir cualquier petición del espacio |
| Ctrl+Shift+K | Filtrar la barra lateral |
| Ctrl+L | Ir a la dirección |
| Ctrl+Shift+F | Dar formato al cuerpo (JSON, XML o HTML) |
| Ctrl+Shift+C | Generar código de la petición |
| Ctrl+, | Ajustes |
| Ctrl+/ o F1 | Ver todos los atajos |

Los datos (colecciones, entornos, historial, ajustes) se guardan en un solo
archivo `workspace.json`:

- Linux: `~/.local/share/reqster/`
- macOS: `~/Library/Application Support/dev.reqster.reqster/`
- Windows: `%APPDATA%\reqster\reqster\data\`

La variable `REQSTER_DATA_DIR` permite usar otra carpeta. Al lado del
archivo queda la carpeta `respaldos/` con copias anteriores; para volver a una,
cerrá la app y copiala encima de `workspace.json`.

## Uso de la terminal

```bash
# Petición simple
reqster-cli send https://api.ejemplo.com/usuarios -i

# POST con encabezado, cuerpo y variables de un entorno en JSON
reqster-cli send '{{base}}/usuarios' -X POST \
  -H 'Content-Type: application/json' -d '{"nombre":"Ana"}' \
  -e entorno.json --var base=https://api.ejemplo.com

# Ejecutar un comando cURL tal cual
reqster-cli curl "curl -u ana:secreto https://api.ejemplo.com/me" -i

# Ejecutar una colección (archivo JSON o nombre de una guardada).
# -e acepta un archivo de entorno o el nombre de uno guardado en la app.
reqster-cli run coleccion.json -e entorno.json --bail
reqster-cli run "API de prueba" -e Local

# Tres vueltas con datos de un CSV, guardando cómo quedó el entorno
reqster-cli run coleccion.json -e entorno.json -d datos.csv \
  --export-environment entorno-final.json
reqster-cli run coleccion.json -n 3 -q

# Una petición con scripts propios
reqster-cli send https://api.ejemplo.com/me \
  --pre-script antes.js --test-script pruebas.js

# WebSocket: mandar mensajes y esperar 2 segundos las respuestas
reqster-cli ws wss://eco.ejemplo.com/chat -H 'Authorization: Bearer xyz' \
  -m 'hola' -m '{"tipo":"ping"}' -w 2

# WebSocket interactivo: cada línea que escribas se envía
reqster-cli ws ws://localhost:8080/chat -i

# gRPC: listar métodos por reflexión, ver un ejemplo de mensaje y llamar
reqster-cli grpc localhost:50051
reqster-cli grpc localhost:50051 demo.v1.Saludos/Saludar --describe
reqster-cli grpc grpcs://api.ejemplo.com demo.v1.Saludos/Saludar \
  -d '{"nombre":"Ana"}' -H 'authorization: Bearer xyz'

# gRPC sin reflexión, con los .proto
reqster-cli grpc localhost:50052 demo.v1.Saludos/Sumar \
  --proto demo.proto -I protos/ -d '[{"valor":10},{"valor":32}]'

# Eventos del servidor: escuchar 30 segundos o hasta 10 eventos
reqster-cli sse https://api.ejemplo.com/eventos -w 30 -n 10

# Código para repetir una petición en otro lenguaje
# (curl, wget, httpie, powershell, fetch, axios, python, python-http-client,
#  go, rust, java, kotlin, csharp, php, ruby o swift)
reqster-cli code '{{base}}/usuarios' -X POST -d '{"nombre":"Ana"}' \
  -l python -e entorno.json

# Documentación de una colección guardada, en HTML o Markdown
reqster-cli docs "API de prueba" -o api.html
reqster-cli docs coleccion.json --markdown -o api.md

# Cualquier comando a través de un proxy
reqster-cli --proxy http://proxy.local:3128 grpc servidor:50051
```

Sale con código 0 si todo respondió bien, 1 si hubo un estado 4xx o 5xx (o
un código gRPC distinto de OK, o falló alguna prueba) y 2 si hubo un error de red o de formato.
`-k` desactiva la verificación de certificados en todos los comandos.
Los certificados de cliente que se configuran en la app también se usan acá.

## Estructura

```
crates/
  reqster-core   modelo, variables, cliente HTTP, WebSocket, SSE, gRPC, scripts,
                 generar código, formato de JSON, XML y HTML, búsqueda, importar y exportar,
                 cURL, guardado y respaldos, espacios de trabajo y sincronización con Git
  reqster-gpui   aplicación de escritorio (GPUI)
  reqster-cli    herramienta de terminal
packaging/linux   archivo .desktop e instalador con el ícono
vendor/gpui-component   copia de la librería de componentes con dos cambios
                        de cursor (ver CAMBIOS-REQSTER.md adentro)
```

`cargo test -p reqster-core` corre las pruebas del núcleo.

## Tipografía e íconos

Los íconos de la interfaz son de [Lucide](https://lucide.dev) (licencia ISC).
El ícono de la app usa la flecha de envío de Lucide sobre un fondo propio.

La app trae adentro la tipografía Inter (archivos en
`crates/reqster-gpui/assets/fonts`), así se ve igual en cualquier sistema.
Inter se distribuye con la licencia SIL Open Font License 1.1, incluida en
`crates/reqster-gpui/assets/fonts/OFL.txt`.

## Pendiente

- `require` de bibliotecas dentro de los scripts.
- Socket.IO.
