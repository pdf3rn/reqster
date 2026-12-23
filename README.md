<img src="crates/reqster-gpui/assets/icon/reqster-128.png" width="96" alt="Reqster icon">

# Reqster

A desktop API client written in Rust.
The interface uses **GPUI** (the GPU-accelerated framework behind the Zed
editor) through `gpui-kit` / `gpui-component`. There is no embedded browser
and no garbage collector.

The app is available in English and Spanish. It follows the system language
by default, and you can pick one in Settings.

![Sent request](docs/screenshot-request.png)

With the light theme (pick it in Settings, Appearance),
while the headers table suggests values for `Accept`:

![Light theme and header suggestions](docs/screenshot-light-theme.png)

## Features

**Requests**
- GET, POST, PUT, PATCH, DELETE, HEAD and OPTIONS methods.
- URL and params kept in sync both ways.
- Path variables: every `/:name` in the URL (for example
  `/users/:id/posts/:post`) shows up in Params with its value, and is
  replaced when sending, in generated code and when importing or exporting
  collections.
- Headers, each one can be turned on or off.
- Body: raw (JSON, text, XML, HTML, JavaScript), x-www-form-urlencoded,
  form-data (with files using `@path`), binary and GraphQL.
- Authorization: Bearer, Basic, API Key (header or query), Digest (MD5 and
  SHA-256), AWS Signature v4 and "inherit" from the collection or folder.
  A collection's or folder's authorization is edited from its menu, and a
  request that inherits shows where it comes from, with a button to edit it.
- Client certificates (mutual TLS) per domain in Settings: a PEM certificate
  with its key, or a PFX/P12 file with a password. They are used for HTTPS,
  secure WebSocket and Socket.IO, MQTT over TLS and gRPC with TLS.
- OAuth 2.0 with authorization code (opens the browser and receives the
  reply on a local address, with PKCE), client credentials and password.
  The token is stored with its expiry, renewed on send when there is a
  refresh token, and with client credentials it is only requested when
  needed.
- Multiple tabs, send with Ctrl+Enter, cancel a request in flight.
- A "Code" button next to Save (or Ctrl+Shift+C) generates the request in
  16 languages and tools: cURL, wget, HTTPie, PowerShell, JavaScript
  (fetch), Node.js (axios), Python (requests and http.client), Go (net/http),
  Rust (reqwest), Java (HttpClient), Kotlin (OkHttp), C# (HttpClient), PHP
  (cURL), Ruby (Net::HTTP) and Swift (URLSession). Variables and
  authorization are filled in, the code is highlighted, and it can be copied
  or saved to a file with the right extension. The app remembers the last
  language.
- Syntax highlighting in the body for the chosen type (JSON, XML, HTML or
  JavaScript) and in GraphQL queries.
- GraphQL autocomplete: "Load schema" fetches it from the server by
  introspection (with the request's authorization and headers) and then
  suggests fields, arguments, types and enum values as you type, or with
  Ctrl+Space.
- Response examples: "Save as example" keeps the current response under a
  name. The request's Docs tab shows its Markdown description and its
  examples, which open with a click. They are imported and exported with
  collections and come from the responses in an OpenAPI spec.
- Mock server: "Start mock server" in a collection's menu serves its saved
  examples on `http://127.0.0.1:4010` (or the next free port), matching the
  method and the path, where `:id` and `{{var}}` segments match anything.
  The `x-reqster-example` header picks an example by name and
  `x-reqster-status` by status code. It follows the collection as you edit
  it, and a green icon marks collections whose server is running.
- A "Format" button for JSON, XML or HTML bodies. For JSON it keeps the key
  order and bare variables like `"id": {{id}}`, and on an error it says which
  line and what is missing. For XML it warns about unclosed tags.

**Convenience**
- Pasting a cURL command into the address bar (for example, the one a
  browser copies with "Copy as cURL") turns it into the full request:
  method, address, headers, body and authorization. The notification that
  shows up has a button to undo it. If you type it by hand, it is converted
  when you press Enter.
- Quick search (Ctrl+K, or the search box at the top): searches every
  collection by name, address, method, collection or folder, shows recently
  used requests first, and works with the arrow keys and Enter.
- Sidebar filter (Ctrl+Shift+K): filters by name, address or method,
  ignoring case and accents. Enter opens the first result.
- Right-click menu on every request: open, rename, duplicate, copy as cURL,
  move to another folder or collection, and delete. Double-click to rename
  collections, folders and requests.
- Deleting a collection, folder or request asks for confirmation, and the
  notification that follows has a button to undo it.
- Tabs: an orange dot for unsaved changes, a warning when closing one with
  changes, middle click to close, a menu to close the others or the ones to
  the right, duplicate a tab and reopen the last closed one (Ctrl+Shift+T).
- One "Variables" dialog for every variable, opened from the `{}` and the
  environment buttons in the status bar, "Request variables" in the
  request's "..." menu, the environments list and a collection's settings.
  Its left side lists "This request", the environment (Shared and one part
  per collection, with its name and color in the "..." menu), the request's
  collection and folders, and the globals. Changes in any of them are kept
  until Save.
- "This request" lists every variable the request uses, the missing ones
  first, also the ones inside other values. Each row has its value, a short
  colored tag for where it comes from (which can be changed), where the
  request uses it (URL, header, body or auth) and a padlock to make it
  secret. A "+N" in the value shows the other places that have it.
- Each list has search, a counter, a bulk edit button and "Add": a new
  variable, the ones the requests use with no value (tick the ones you
  want) or a copy from another environment or the globals.
- To move a variable, drag the handle that shows at the left of its row
  onto another place in the menu. If that place already has the name with
  another value, it asks before replacing it.
- Variables are read from the request's folders first (the inner one
  wins), then its collection, then the active environment's part for that
  collection, then the environment's shared part, then the globals. An
  environment can hold a value per collection, like a different `baseUrl`
  for each API.
- Each variable has a padlock: open (public) or closed (secret). Secret values are
  saved encrypted on your computer, with the key in the system keychain (or
  in a file only your user can read when there is no keychain), and go to
  the synced repo empty. Secrets kept in the old local vault become secret
  global variables, and `{{vault:name}}` becomes `{{name}}`.
- Help with every keyboard shortcut (Ctrl+/ or the keyboard button).
- The mouse cursor shows the hand on everything that can be pressed
  (buttons, tabs, checkboxes and menus) and the text cursor in fields.

**Response**
- Status, total time, size and HTTP version. A compressed response also
  shows its size as it came (for example "3.1 KB with gzip"); gzip, brotli
  and deflate are undone by Reqster. Clicking the time shows how long each
  part took: DNS lookup, TCP and TLS connection, server wait and download
  (or whether an open connection was reused).
- Body formatted and highlighted by type: JSON, XML and HTML indented, plus
  JavaScript, CSS and YAML. Headers, with their size, and cookies.
- "Sent request" shows the request as it went out: every header, the ones
  Reqster and the HTTP client add marked as "auto" (host, length, cookies,
  client name, compression, authorization), the body with variables
  replaced and comments removed, and each redirect that was followed.
- "Raw" in Headers and in Sent request shows the response or the request as
  HTTP text: first line, headers, a blank line and the body, ready to copy.
  Over HTTP/2 the same content travels in binary frames.
- "Pretty" or "Raw": the response is shown tidy and colored by default, and
  one click shows the exact text the server sent. The choice is remembered.
- "Tree" for JSON responses: fold and unfold objects and lists, filter by
  key or value, and copy the value or its path on each row (for example
  `users[0].name`).
- "Preview" for web pages: headings, text, lists, tables and links with their
  format, and a button that opens the page in the browser as the server sent
  it, with its relative links and images still pointing to the server.
- Search inside the response with Ctrl+F or the magnifier, with previous and
  next.
- The response can be shown below or beside the request, with the button to
  the right of the tabs. The choice is remembered.
- Errors are explained in plain words, with what to check (server down,
  misspelled domain, HTTPS on an HTTP port, expired certificate or one for
  another domain, proxy, timeout), and the technical details below.
- Copy the response or save it to a file. Binary responses are detected.

**WebSocket**
- Connect to `ws://` or `wss://` with headers, authorization and params.
- Send text, save frequent messages and resend them with one click.
- Log of sent and received messages with the time, plus the close code and
  reason.

![WebSocket](docs/screenshot-websocket.png)

**Server-sent events (SSE)**
- Listen to a URL that answers with `text/event-stream`, with any method,
  headers, body and authorization.
- Each event shows the time, its name (if it is not the default), its id and
  multi-line data. You can stop whenever you want.

**Socket.IO**
- Connect to a Socket.IO v4 server over `http://` or `https://`; the URL path
  is the namespace, and the server path and an auth payload are options.
- Emit events with a JSON or text argument, optionally asking for an ack.
  Every event that arrives shows its name.

**MQTT**
- Connect to a broker over `mqtt://` or `mqtts://` (MQTT 3.1.1), with a
  username and password, a client ID and client certificates.
- Subscribe to topics with `+` and `#` wildcards and QoS 0, 1 or 2, and
  change the subscriptions while connected.
- Publish to any topic with QoS and retain. Each message shows its topic, and
  JSON payloads are shown on one line, or indented when they are long.

**gRPC**
- Method list fetched from the server (reflection) or read from `.proto`
  files.
- All four call types: unary, server streaming, client streaming (a JSON
  array, one message per element) and bidirectional.
- JSON messages with a sample built from the schema.
- Metadata, authorization, TLS (`grpcs://`) and the status code with its
  name, response metadata and trailers.

**Scripts and tests**
- A pre-request script and a tests script on every request, with the `rq`
  API: `rq.test`, `rq.expect`, `rq.response.to.have.status`,
  `rq.response.json()`, `rq.environment.set`, `rq.collectionVariables`,
  `rq.globals`, `rq.variables`, `rq.request.headers.upsert`,
  `rq.execution.skipRequest` and more. Also the older style with
  `tests["..."]`, `responseBody` and `responseCode`. Scripts in imported
  collections that call the API by another client's name are rewritten to
  `rq` on import.
- `rq.sendRequest` to make another request from a script (for example, to
  fetch a token before sending), with a callback or a promise (`.then`).
- Libraries with `require`: `crypto-js` (hashes, HMAC, AES), `lodash`,
  `moment`, `tv4` (JSON schema), `uuid`, `atob` and `btoa`. They ship inside
  the app and work offline; `CryptoJS`, `_`, `moment` and `tv4` also work as
  globals. Their licenses are in
  [crates/reqster-core/js/LICENSES.md](crates/reqster-core/js/LICENSES.md).
- Collection and folder scripts, which run before the request's own. Both
  are edited from the collection menu and from each folder's right-click
  menu.
- Results in the response's **Tests** tab: each test with its error, the
  variables that were saved and the console (`console.log`).
- Variables a script saves stay in the environment or collection, so
  requests can be chained (for example, a login that saves the token).
- A snippets menu with the most common cases, and syntax highlighting for
  JavaScript and JSON.
- They are imported and exported along with collections.
- The engine is [Boa](https://boajs.dev), written in Rust, with limits so an
  infinite loop cannot hang the app.

![Scripts and tests](docs/screenshot-tests.png)

**Organization**
- Collections with their own folders, variables and authorization. Folders
  are created, renamed and deleted from the app.
- Drag requests and folders in the tree to reorder them, move them into
  another folder or to another collection. Ctrl+click (Cmd+click on macOS)
  or Shift+click picks several requests to drag, move or delete together;
  a delete can be undone.
- Environments and global variables; `{{variable}}` in the URL, headers,
  body and authorization. Dynamic variables: `{{$guid}}`, `{{$timestamp}}`,
  `{{$isoTimestamp}}`, `{{$randomInt}}`, `{{$randomBoolean}}`.
- Typing `{{` in the URL, the body or a message lists the variables you can
  use, with their value and where they come from (secret values stay
  hidden). Arrows move, Enter or Tab inserts, Escape closes.
- The URL bar colors `{{variables}}` and `:path` variables: amber or teal
  when they have a value and red when they don't. A line under the URL lists
  the ones without a value, and "Add values" fills them all in from one
  dialog (variables go to the active environment, path variables to the
  request). Hovering a variable in the URL shows a small card with its value
  and where it comes from; change it there and press Enter to save.
- Before sending, the app checks the URL, headers, parameters, body and
  authorization (also the one inherited from the collection or folder). If a
  variable has no value, it lists them so you can fill them
  in and send, or send anyway. Names a pre-request script sets are not
  counted. It can be turned off in Settings.
- Secret variables are hidden and shown with the eye; on export they are
  marked as `secret`. Repeated names and names written with braces get a
  warning. Environments can be duplicated, exported and deleted with
  confirmation.
- Bulk edit for params, headers, forms and variables: one `key: value` line
  per pair, and `//` in front to disable it.
- The headers table suggests header names as you type, and the usual values
  for headers such as `Content-Type`, `Accept`, `Authorization`,
  `Cache-Control` or `Accept-Encoding`. Arrows to move, Enter or Tab to pick.
- Request history.
- Run a whole collection and see the result of each request and its tests,
  with several iterations and a CSV or JSON data file (one row per
  iteration, available in `rq.iterationData` and as `{{variable}}`).
  gRPC requests run; WebSocket, SSE, Socket.IO and MQTT requests are
  skipped.
- Import collections, environments and global variables in the JSON v2.0
  and v2.1 format, and cURL commands. Pick several files, a folder or a
  .zip, paste a link, or drop files anywhere on the window. A preview shows
  what was found before anything changes: choose what comes in, which
  collection each environment is for, and whether something that already
  exists is updated, copied or skipped. Updating keeps the same collection,
  so open tabs and history still point at it, and keeps values you already
  filled in when the file brings them empty. The preview also warns about
  script functions and authorization types Reqster does not have.
- Import OpenAPI 3 and Swagger 2 specs, in JSON or YAML: one folder per tag,
  one request per operation with its parameters, a sample body built from
  the schema and the declared authentication. The base address goes in the
  collection's `{{baseUrl}}` variable.
- Export collections to the JSON v2.1 format (that format has no WebSocket
  or gRPC, so those requests are left out of the file).
- Collection documentation: with the description of the collection, its
  folders and each request, its parameters, headers, body, a cURL example
  and the response examples. It opens in the browser or is exported as HTML
  or Markdown. Secret values are not included.
- Cookies saved between requests and between runs, like a browser: what a
  response sets goes back on the next requests to the same site. The cookie
  button at the top lists them by site, and lets you add, edit or delete them.
  Each collection can turn this off with "Stop saving cookies" in its menu. They are
  kept in the app data folder, never in a synced repo. `reqster-cli` starts
  every run with no cookies.
- Settings: language, timeout, proxy, TLS verification, follow redirects and
  client certificates.
- Settings per request: the Settings tab of a request can change its
  timeout, redirects, TLS verification, cookies, HTTP version (HTTP/1.1 or
  HTTP/2) and proxy. Each one starts like the app, only the ones you change
  are saved with the request, and Sent request lists the ones it used. They
  apply to HTTP, server events and GraphQL requests, in the app and in
  `reqster-cli run`.
- New version notice: on start it checks the latest GitHub release and, if
  there is a newer one, shows a button that leads to the download. It can be
  turned off in Settings.
  The proxy (or the system's `HTTPS_PROXY` / `NO_PROXY`) also applies to
  WebSocket and gRPC.
- Safe saving: the file is written in full before replacing the previous
  one, and every 10 minutes of use a copy is kept in `backups/` (the last 20
  are kept). If the data file turns out damaged, the app sets it aside and
  opens the most recent healthy backup.
- Dark and light themes.
- Its own title bar: the top bar holds the window buttons and moves the
  window. It can be turned off in Settings, General, to use the system one.
- Its own icon in the window and the applications menu, and icons on tabs,
  buttons and menus.

![Run a collection](docs/screenshot-run-collection.png)

**Terminal** (`reqster-cli`): the same sending features for scripts and CI.

**Workspaces**
- Each workspace has its own collections, environments, global variables
  and history. The first one is called "Personal"; switch, create, rename or
  delete them from the selector next to the logo. The terminal uses the
  active workspace.
- A workspace can be synced with a Git repo (https, ssh or a folder). The
  repo holds readable YAML files: one per request and per environment, with
  folders as real folders, so changes by two people to different requests
  merge on their own and a request can be edited by hand. Repos saved in
  the earlier layout (one JSON file per collection) are read and moved to
  the new one on the next sync, so everyone sharing the repo needs this
  version or a later one. With automatic sync,
  changes are pushed a few seconds after saving and new commits from the
  repo are pulled every two minutes. The status bar at the bottom shows
  the branch, with a menu that switches or creates branches and opens the
  changes and history, and a sync button with the commits to pull and the
  changes to push. Its right side opens the request's variables and edits
  the active environment. If both sides changed the
  same thing, the app tells you and lets you keep yours or take the repo's.
  It uses the machine's git credentials and does not push the values of
  variables marked as secret.

  ```text
  reqster.yml
  globals.yml
  environments/Production.yml
  collections/Shop API/collection.yml
  collections/Shop API/Login.yml
  collections/Shop API/Orders/folder.yml
  collections/Shop API/Orders/Cancel order.yml
  ```

  A request file keeps only what is set, and `order` places it in its
  folder:

  ```yaml
  name: Login
  order: 1
  method: POST
  url: '{{baseUrl}}/login'
  headers:
  - key: Accept
    value: application/json
  auth:
    type: bearer
    token: '{{token}}'
  body:
    mode: raw
    raw: |-
      {
        "user": "ana"
      }
  id: 3c7d2b60-20f3-450e-9c17-bfde15a2c1b9
  ```
- Before syncing with Git, the app looks for credentials written as they
  are (in authorization, headers, parameters, form fields and variables
  with names like token, password or api key). If it finds any, it pauses
  the sync, marks the branch in the status bar and lists them, with one
  button that makes them all secret: a variable is marked secret, and any
  other value becomes `{{name}}` with a secret variable in its collection. OAuth 2.0 tokens obtained by the app are not pushed either.

## Download

[Releases](https://github.com/pdf3rn/reqster/releases) has ready-made builds:

- **Windows:** `Reqster-<version>-windows-x86_64.zip` (with `reqster.exe` and
  `reqster-cli.exe`) or the standalone `.exe`.
- **Debian, Ubuntu and derivatives:** `reqster_<version>_amd64.deb`. Install
  it with `sudo apt install ./reqster_<version>_amd64.deb` and Reqster shows
  up in the menu.
- **Any Linux:** `Reqster-<version>-x86_64.AppImage`. Mark it as executable
  (`chmod +x`) and open it with a double click.

`SHA256SUMS.txt` has the checksums to verify the downloads.

### Publishing a new version

Work happens on the `dev` branch and reaches `main` when it is ready to
ship. The `.github/workflows/release.yml` workflow builds for Windows and
Linux on GitHub Actions:

- A push to `dev` builds and tests everything without publishing; the files
  stay as artifacts of that run.
- A push to `main` publishes the version written in `Cargo.toml`: it tags
  `v<version>`, builds the `.zip`, the `.deb` and the AppImage, and creates
  the release with everything attached. Raise the version on `dev` before
  moving it to `main`. If that version is already published, it only builds.
- Pushing a `v` tag by hand still publishes that tag.

From the Actions tab, "Run workflow" builds without publishing anything. To build the Linux
packages on your machine: `packaging/linux/package.sh target/release 0.2.0
dist` (the AppImage needs `appimagetool`).

## Building

Requires a recent stable Rust (tested with 1.100; `rustup update stable`).

On Linux you need the xkbcommon development libraries and a Vulkan driver
(any modern GPU has one):

```bash
sudo apt install libxkbcommon-dev libxkbcommon-x11-dev libvulkan1 mesa-vulkan-drivers
```

It builds on Linux and Windows (see the release workflow). GPUI also runs on
macOS, but it has not been tested there yet.

```bash
cargo build --release
```

The binaries end up in `target/release/`:

- `reqster`: the desktop application.
- `reqster-cli`: the terminal tool.

### Installing on Linux with an icon and a menu entry

```bash
cargo build --release
./packaging/linux/install.sh
```

It copies the binary to `~/.local/bin`, the icon to `~/.local/share/icons`
and the `.desktop` file to `~/.local/share/applications`, so Reqster shows
up in the applications menu and on the taskbar with its icon. It does not
need administrator rights. The window also carries the icon, so on X11 it
shows even if you do not install it.

The icons are in `crates/reqster-gpui/assets/icon/`: the SVG original, PNGs
from 16 to 512 px and an `.ico` for Windows.

## Using the app

```bash
./target/release/reqster
```

Main shortcuts (Cmd on macOS):

| Keys | What it does |
|---|---|
| Ctrl+Enter | Send the request |
| Ctrl+S | Save |
| Ctrl+T / Ctrl+W | Open / close a tab |
| Ctrl+Shift+T | Reopen the last closed tab |
| Ctrl+Tab / Ctrl+Shift+Tab | Next / previous tab |
| Ctrl+K or Ctrl+P | Quick search: open any request in the workspace |
| Ctrl+Shift+K | Filter the sidebar |
| Ctrl+L | Go to the address |
| Ctrl+Shift+F | Format the body (JSON, XML or HTML) |
| Ctrl+Shift+C | Generate code for the request |
| Ctrl+, | Settings |
| Ctrl+/ or F1 | Show every shortcut |

Data (collections, environments, history, settings) is stored in a single
`workspace.json` file:

- Linux: `~/.local/share/reqster/`
- macOS: `~/Library/Application Support/dev.reqster.reqster/`
- Windows: `%APPDATA%\reqster\reqster\data\`

The `REQSTER_DATA_DIR` variable lets you use another folder. Next to the
file is the `backups/` folder with earlier copies; to go back to one, close
the app and copy it over `workspace.json`.

## Using the terminal

```bash
# Simple request
reqster-cli send https://api.example.com/users -i

# POST with a header, a body and variables from a JSON environment
reqster-cli send '{{base}}/users' -X POST \
  -H 'Content-Type: application/json' -d '{"name":"Ana"}' \
  -e environment.json --var base=https://api.example.com

# Run a cURL command as is
reqster-cli curl "curl -u ana:secret https://api.example.com/me" -i

# Run a collection (a JSON file or the name of a saved one).
# -e takes an environment file or the name of one saved in the app.
reqster-cli run collection.json -e environment.json --bail
reqster-cli run "Test API" -e Local

# Three iterations with data from a CSV, saving the final environment
reqster-cli run collection.json -e environment.json -d data.csv \
  --export-environment final-environment.json
reqster-cli run collection.json -n 3 -q

# A request with its own scripts
reqster-cli send https://api.example.com/me \
  --pre-script before.js --test-script tests.js

# WebSocket: send messages and wait 2 seconds for replies
reqster-cli ws wss://echo.example.com/chat -H 'Authorization: Bearer xyz' \
  -m 'hello' -m '{"type":"ping"}' -w 2

# Interactive WebSocket: every line you type is sent
reqster-cli ws ws://localhost:8080/chat -i

# Socket.IO: join the /chat namespace, emit two events and show what arrives
reqster-cli socketio http://localhost:3000/chat -E message \
  -m '{"text":"hello"}' -m 'plain text' --ack -w 3

# MQTT: subscribe and listen until Ctrl+C
reqster-cli mqtt mqtt://test.mosquitto.org -t 'sensors/#' -w 0

# MQTT: publish a retained message with QoS 1
reqster-cli mqtt mqtts://user:pass@broker:8883 -p devices/42/cmd \
  -m '{"on":true}' -q 1 --retain

# gRPC: list methods by reflection, see a sample message and call one
reqster-cli grpc localhost:50051
reqster-cli grpc localhost:50051 demo.v1.Greeter/Greet --describe
reqster-cli grpc grpcs://api.example.com demo.v1.Greeter/Greet \
  -d '{"name":"Ana"}' -H 'authorization: Bearer xyz'

# gRPC without reflection, with the .proto files
reqster-cli grpc localhost:50052 demo.v1.Greeter/Sum \
  --proto demo.proto -I protos/ -d '[{"value":10},{"value":32}]'

# Server-sent events: listen for 30 seconds or up to 10 events
reqster-cli sse https://api.example.com/events -w 30 -n 10

# Code to repeat a request in another language
# (curl, wget, httpie, powershell, fetch, axios, python, python-http-client,
#  go, rust, java, kotlin, csharp, php, ruby or swift)
reqster-cli code '{{base}}/users' -X POST -d '{"name":"Ana"}' \
  -l python -e environment.json

# Serve a collection's saved examples (Ctrl+C stops it)
reqster-cli mock "Test API" -p 4010

# Documentation for a saved collection, in HTML or Markdown
reqster-cli docs "Test API" -o api.html
reqster-cli docs collection.json --markdown -o api.md

# Any command through a proxy
reqster-cli --proxy http://proxy.local:3128 grpc server:50051
```

It exits with code 0 if everything answered fine, 1 if there was a 4xx or
5xx status (or a gRPC code other than OK, or a test failed) and 2 on a
network or format error. `-k` turns off certificate verification in every
command. Client certificates set up in the app are used here too.

## Layout

```
crates/
  reqster-core   model, variables, HTTP client, WebSocket, SSE, Socket.IO,
                 MQTT, gRPC, mock server, scripts,
                 code generation, JSON, XML and HTML formatting, search,
                 import and export, cURL, saving and backups, workspaces,
                 Git sync, secret values and translations
                 (locales/es.txt)
  reqster-gpui   desktop application (GPUI)
  reqster-cli    terminal tool
packaging/linux   .desktop file, installer and package builder
```

The component library comes from the `reqster-main` branch of the
[pdf3rn/gpui-kit](https://github.com/pdf3rn/gpui-kit/tree/reqster-main) fork: the
upstream main branch with cursor and text size changes (see
`crates/component/REQSTER-CHANGES.md` there).

`cargo test -p reqster-core` runs the core tests.

### Translations

The source text is English. Spanish lives in
`crates/reqster-core/locales/es.txt`: each entry is the English line, the
Spanish line and a blank line. Interface text goes through the `t!` macro
(`t!("Save")`, or `t!("{n} requests", n = count)` with values). A test
checks that every text has its translation.

## Typography and icons

The interface icons are from [Lucide](https://lucide.dev) (ISC license).
The app icon uses Lucide's send arrow over its own background.

The app ships the Inter typeface (files in
`crates/reqster-gpui/assets/fonts`), so it looks the same on any system.
Inter is distributed under the SIL Open Font License 1.1, included in
`crates/reqster-gpui/assets/fonts/OFL.txt`.

## To do

- MQTT 5 and MQTT over WebSocket.
