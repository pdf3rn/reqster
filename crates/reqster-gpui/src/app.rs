//! Estado de la aplicación y lógica (sin dibujo).

use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use reqster_core::{
    Auth, BodyMode, Collection, Environment, Folder, FormField, FormFieldKind,
    HistoryEntry, HttpClient, Item, KeyValue, Method, RawLang, Request, RequestKind, ResponseData,
    VarScope, Workspace, codegen, curl, grpc, intercambio, script, store, ws,
};
use gpui_kit::component::{
    WindowExt as _,
    input::{EditorState, InputEvent, InputState, TextareaState},
};
use gpui_kit::*;
use uuid::Uuid;

use crate::kv::{KvEditor, KvEvent};

actions!(
    reqster,
    [
        SendRequest, SaveRequest, NewTab, CloseTab, ReopenTab, NextTab, PrevTab, FocusSearch, FocusUrl,
        ShowShortcuts, OpenSettings, FormatBody, ShowCode, QuickSearch
    ]
);

/// Acción que corre al apretar Enter en el campo de un diálogo.
pub type EnterAction = Rc<dyn Fn(&mut Reqster, &mut Window, &mut Context<Reqster>) -> bool>;

pub enum RespState {
    Ok(Box<ResponseData>),
    Err(String),
    Cancelled,
}

/// Estado de la conexión WebSocket de una pestaña.
pub enum WsInfo {
    Idle,
    Connecting,
    Open {
        status: u16,
        ms: f64,
    },
    Closed {
        code: Option<u16>,
        reason: String,
        by_server: bool,
    },
    Failed(String),
}

/// Estado del esquema gRPC (métodos disponibles) de una pestaña.
pub enum SchemaState {
    Idle,
    Loading,
    Ready(Arc<grpc::GrpcSchema>),
    Failed(String),
}

/// Resultado (parcial o final) de una llamada gRPC.
#[derive(Default)]
pub struct GrpcView {
    pub headers: Vec<(String, String)>,
    pub messages: Vec<String>,
    pub status: Option<grpc::GrpcStatus>,
    pub error: Option<String>,
    pub cancelled: bool,
}

pub struct Tab {
    pub uid: Uuid,
    pub req: Request,
    pub coll: Option<Uuid>,
    pub dirty: bool,
    pub sending: bool,
    pub job: Option<tokio::task::AbortHandle>,
    pub response: Option<RespState>,
    /// Scripts y pruebas del último envío (sin el cuerpo de la respuesta).
    pub exchange: Option<Box<script::Exchange>>,
    // WebSocket
    pub ws_tx: Option<tokio::sync::mpsc::UnboundedSender<ws::WsCommand>>,
    pub ws_info: WsInfo,
    pub ws_log: Vec<ws::WsMessage>,
    /// Encabezados de la última conexión; se conservan después de cerrar.
    pub ws_handshake: Vec<(String, String)>,
    // gRPC
    pub schema: SchemaState,
    pub grpc: Option<GrpcView>,
    /// Nombre del ejemplo que se está mostrando en lugar de una respuesta real.
    pub example_view: Option<String>,
}

impl Tab {
    pub fn new(req: Request, coll: Option<Uuid>) -> Self {
        Self {
            uid: Uuid::new_v4(),
            req,
            coll,
            dirty: false,
            sending: false,
            job: None,
            response: None,
            exchange: None,
            ws_tx: None,
            ws_info: WsInfo::Idle,
            ws_log: Vec::new(),
            ws_handshake: Vec::new(),
            schema: SchemaState::Idle,
            grpc: None,
            example_view: None,
        }
    }

    pub fn ws_open(&self) -> bool {
        self.ws_tx.is_some()
    }

    pub fn title(&self) -> String {
        if self.req.name == Request::default().name && !self.req.url.trim().is_empty() {
            let u = self.req.url.trim();
            let short: String = u.chars().take(28).collect();
            if short.len() < u.len() { format!("{short}…") } else { short }
        } else {
            self.req.name.clone()
        }
    }
}

pub struct RunRow {
    pub name: String,
    pub method: Method,
    pub kind: RequestKind,
    pub status: Option<u16>,
    /// Código de estado gRPC (0 = OK).
    pub grpc_code: Option<i32>,
    pub skipped: bool,
    pub ms: f64,
    pub error: Option<String>,
    /// Vuelta (desde 0) cuando se recorre varias veces.
    pub iteration: usize,
    pub passed: usize,
    pub failed: usize,
    /// Pruebas que fallaron, con su mensaje.
    pub failures: Vec<String>,
    /// Cambios de variables que dejaron los scripts, para guardarlos.
    pub changes: Vec<script::VarChange>,
}

impl RunRow {
    pub fn ok(&self) -> bool {
        self.failed == 0
            && match self.kind {
                RequestKind::Grpc => self.grpc_code == Some(0),
                _ => matches!(self.status, Some(s) if s < 400),
            }
    }
}

pub struct Runner {
    pub collection: String,
    pub total: usize,
    pub rounds: usize,
    pub rows: Vec<RunRow>,
    pub done: bool,
}

/// Qué edita el diálogo de entorno.
#[derive(Clone, Copy, PartialEq)]
pub enum EnvTarget {
    New,
    Env(Uuid),
    Globals,
    CollectionVars(Uuid),
}

/// Lo último que se borró, para poder deshacerlo.
pub enum Trashed {
    Collection { coll: Collection, pos: usize },
    Item { cid: Uuid, parent: Option<Uuid>, pos: usize, item: Item },
}

pub struct Reqster {
    pub focus: FocusHandle,
    pub ws: Workspace,
    pub ws_path: PathBuf,
    /// Falso si el archivo de datos no se pudo leer ni apartar: no se guarda encima.
    pub ws_writable: bool,
    /// Aviso de recuperación para mostrar al abrir.
    pub startup_notice: Option<String>,
    pub rt: Arc<tokio::runtime::Runtime>,
    pub client: Arc<HttpClient>,
    pub tabs: Vec<Tab>,
    pub active: usize,
    pub dark: bool,

    pub req_section: usize,
    pub resp_section: usize,
    pub side_section: usize,
    pub collapsed: HashSet<Uuid>,
    /// Búsqueda de la barra lateral.
    pub side_search: Entity<InputState>,
    /// Pestañas cerradas, para volver a abrirlas (la última al final).
    pub closed_tabs: Vec<(Request, Option<Uuid>, bool)>,
    /// Lo último borrado y las pestañas que quedaron sueltas por eso.
    pub trash: Option<(Trashed, Vec<Uuid>)>,

    // Editores ligados a la pestaña activa
    pub url: Entity<InputState>,
    pub params: Entity<KvEditor>,
    pub path_vars: Entity<KvEditor>,
    pub headers: Entity<KvEditor>,
    pub raw: Entity<EditorState>,
    pub form: Entity<KvEditor>,
    pub binary: Entity<InputState>,
    pub gql_query: Entity<EditorState>,
    pub gql_vars: Entity<EditorState>,
    /// Un campo por cada dato de autorización (ver `AUTH_FIELD_LABELS`).
    pub auth_inputs: Vec<(&'static str, Entity<InputState>)>,
    /// Colección o carpeta cuya autorización se edita en su diálogo.
    pub auth_target: Option<crate::autorizacion_ui::AuthTarget>,
    /// Formulario del diálogo de certificados de cliente (se crea al abrirlo).
    pub cert_form: Option<crate::certificados_ui::CertForm>,
    /// Esquemas de GraphQL leídos y el que usa el autocompletado.
    pub gql: crate::graphql_ui::GqlState,
    /// Se está pidiendo un token de OAuth 2.0.
    pub oauth_busy: bool,
    pub resp_body: Entity<EditorState>,
    /// Código generado en el diálogo "Generar código".
    pub code_view: Entity<EditorState>,
    pub code_lang: codegen::Lang,
    pub ws_msg: Entity<EditorState>,
    pub grpc_msg: Entity<EditorState>,
    pub grpc_protos: Entity<TextareaState>,
    pub grpc_imports: Entity<TextareaState>,
    pub pre_script: Entity<EditorState>,
    pub test_script: Entity<EditorState>,
    /// Descripción de la petición (Markdown), para la documentación.
    pub req_desc: Entity<EditorState>,
    /// Descripción de la colección en el diálogo de documentación.
    pub dlg_md: Entity<EditorState>,
    /// 0 = script previo, 1 = pruebas.
    pub script_section: usize,

    // Entradas de los diálogos
    pub dlg_name: Entity<InputState>,
    pub dlg_name2: Entity<InputState>,
    pub dlg_text: Entity<TextareaState>,
    pub dlg_kv: Entity<KvEditor>,
    pub dlg_coll: Option<Uuid>,
    pub dlg_env: EnvTarget,
    pub dlg_flag_a: bool,
    pub dlg_flag_b: bool,
    pub dlg_flag_c: bool,
    /// Versión nueva publicada, si la hay.
    pub update: Option<reqster_core::actualizacion::Release>,
    pub dlg_pre: Entity<EditorState>,
    pub dlg_test: Entity<EditorState>,
    pub dlg_rounds: Entity<InputState>,
    pub dlg_data: Entity<InputState>,
    pub dlg_enter: Option<EnterAction>,

    pub runner: Option<Runner>,
    /// Espacios de trabajo y el activo.
    pub espacios: reqster_core::espacios::Indice,
    /// Cuándo se guardó el último cambio (para esperar antes de sincronizar).
    pub changed_at: std::cell::Cell<std::time::Instant>,
    pub sync: crate::espacios_ui::SyncUi,
    /// Buscador rápido (Ctrl+K).
    pub palette_input: Entity<InputState>,
    pub palette_sel: usize,
    pub palette_scroll: ScrollHandle,
    pub palette_cache: std::cell::RefCell<crate::buscador_ui::PaletteCache>,
    /// Desplazamiento del árbol de colecciones.
    pub side_tree_scroll: UniformListScrollHandle,
    /// Respuesta JSON vista como árbol (se arma al mostrarla).
    pub jt: Option<crate::vista_json_ui::JsonTree>,
    /// Filtro del árbol de la respuesta.
    pub jt_filter: Entity<InputState>,
    pub jt_scroll: UniformListScrollHandle,
    pub tree_cache: std::cell::RefCell<crate::arbol_ui::TreeCache>,
    /// Dónde caería lo que se arrastra en el árbol.
    pub drop_hint: Option<crate::arbol_ui::DropHint>,
    _subs: Vec<Subscription>,
}

fn input(window: &mut Window, cx: &mut App, ph: &str) -> Entity<InputState> {
    let ph = ph.to_string();
    cx.new(|cx| InputState::new(window, cx).placeholder(ph))
}

fn editor(window: &mut Window, cx: &mut App, lang: &str) -> Entity<EditorState> {
    let lang = lang.to_string();
    cx.new(|cx| EditorState::new(window, cx).language(lang))
}

impl Reqster {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let espacios = reqster_core::espacios::load_index();
        // Guarda la lista la primera vez, así «Personal» conserva su id.
        let _ = reqster_core::espacios::save_index(&espacios);
        let ws_path = espacios.active().workspace_file();
        let loaded = store::load_or_recover(&ws_path);
        if let Some(n) = &loaded.notice {
            eprintln!("{n}");
        }
        let ws_writable = loaded.writable;
        let startup_notice = loaded.notice;
        let ws = loaded.workspace;
        let code_lang = codegen::Lang::parse(&ws.settings.code_lang).unwrap_or(codegen::Lang::Curl);
        let rt = Arc::new(
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .expect("runtime de tokio"),
        );
        let client = {
            let _g = rt.enter();
            Arc::new(HttpClient::new(&ws.settings).unwrap_or_else(|_| {
                HttpClient::new(&Default::default()).expect("cliente HTTP")
            }))
        };

        let url = input(window, cx, "https://api.ejemplo.com/recurso o {{base_url}}/ruta");
        let params = cx.new(|cx| KvEditor::new("params", "Clave", "Valor", window, cx));
        let path_vars = cx.new(|cx| KvEditor::new("path-vars", "Variable", "Valor", window, cx).fixed_keys());
        let headers = cx.new(|cx| KvEditor::new("headers", "Encabezado", "Valor", window, cx));
        let form = cx.new(|cx| KvEditor::new("form", "Campo", "Valor (@ruta para archivo)", window, cx));
        let raw = editor(window, cx, "json");
        let binary = input(window, cx, "Ruta del archivo a enviar");
        let gql_query = editor(window, cx, "graphql");
        let gql = crate::graphql_ui::GqlState::default();
        {
            let schema = gql.active.clone();
            gql_query.update(cx, |s, _| {
                s.lsp_mut().completion_provider = Some(std::rc::Rc::new(crate::graphql_ui::GqlCompletions { schema }));
            });
        }
        let gql_vars = editor(window, cx, "json");
        let auth_inputs = crate::autorizacion_ui::auth_inputs(window, cx);
        let resp_body = editor(window, cx, "json");
        let code_view = cx.new(|cx| {
            let mut s = EditorState::new(window, cx).language("bash");
            s.set_readonly(true, cx);
            s
        });
        let ws_msg = editor(window, cx, "json");
        let grpc_msg = editor(window, cx, "json");
        let pre_script = editor(window, cx, "javascript");
        let test_script = editor(window, cx, "javascript");
        let dlg_pre = editor(window, cx, "javascript");
        let req_desc = editor(window, cx, "markdown");
        let dlg_md = editor(window, cx, "markdown");
        let dlg_test = editor(window, cx, "javascript");
        let dlg_rounds = input(window, cx, "1");
        let dlg_data = input(window, cx, "Archivo CSV o JSON (opcional)");
        let grpc_protos = cx.new(|cx| {
            TextareaState::new(window, cx).rows(3).placeholder("/ruta/al/servicio.proto (uno por línea)")
        });
        let grpc_imports = cx.new(|cx| {
            TextareaState::new(window, cx).rows(2).placeholder("Carpetas para los import (una por línea, opcional)")
        });
        let side_search = input(window, cx, "Buscar peticiones");
        let jt_filter = input(window, cx, "Filtrar por clave o valor");
        let palette_input = input(window, cx, "Buscar peticiones por nombre, dirección o colección");
        let dlg_name = input(window, cx, "Nombre");
        let dlg_name2 = input(window, cx, "");
        let dlg_text = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(12)
                .placeholder("Pegá aquí el JSON de una colección o un entorno, o un comando cURL")
        });
        let dlg_kv = cx.new(|cx| KvEditor::new("dlgkv", "Variable", "Valor", window, cx).for_variables(window, cx));

        let mut subs = Vec::new();
        subs.push(cx.subscribe_in(&url, window, |this, st, ev: &InputEvent, window, cx| match ev {
            InputEvent::Change => {
                let v = st.read(cx).value().to_string();
                // Un comando cURL pegado de golpe se convierte en la petición
                // completa. Al escribirlo letra por letra no se toca nada.
                let pasted = v.len() > this.tab().req.url.len() + 8;
                if pasted && curl::looks_like_curl(&v) && this.apply_pasted_curl(&v, window, cx) {
                    return;
                }
                let tab = this.tab_mut();
                tab.req.url = v;
                tab.req.sync_params_from_url();
                let names_changed = tab.req.sync_path_vars_from_url();
                tab.dirty = true;
                let p = tab.req.params.clone();
                let pv = tab.req.path_vars.clone();
                this.params.update(cx, |e, cx| e.set_rows(&p, window, cx));
                if names_changed {
                    this.path_vars.update(cx, |e, cx| e.set_rows(&pv, window, cx));
                }
                cx.notify();
            }
            InputEvent::PressEnter { .. } => {
                // Un comando cURL escrito a mano se convierte con Enter en vez
                // de mandarse como dirección.
                let v = st.read(cx).value().to_string();
                if !(curl::looks_like_curl(&v) && this.apply_pasted_curl(&v, window, cx)) {
                    this.send(window, cx);
                }
            }
            _ => {}
        }));
        subs.push(cx.subscribe_in(&jt_filter, window, |this, _, ev: &InputEvent, _window, cx| {
            if let InputEvent::Change = ev {
                this.jt_scroll.scroll_to_item(0, ScrollStrategy::Top);
                cx.notify();
            }
        }));
        subs.push(cx.subscribe_in(&side_search, window, |this, _, ev: &InputEvent, window, cx| match ev {
            InputEvent::Change => {
                // Al cambiar el filtro, la lista vuelve al principio.
                this.side_tree_scroll.scroll_to_item(0, ScrollStrategy::Top);
                cx.notify();
            }
            InputEvent::PressEnter { .. } => this.open_first_match(window, cx),
            _ => {}
        }));
        subs.push(cx.subscribe_in(&palette_input, window, |this, _, ev: &InputEvent, window, cx| match ev {
            InputEvent::Change => {
                this.palette_sel = 0;
                this.palette_scroll.scroll_to_item(0);
                cx.notify();
            }
            InputEvent::PressEnter { .. } => {
                let ix = this.palette_sel;
                this.open_palette_hit(ix, window, cx);
            }
            _ => {}
        }));
        subs.push(cx.subscribe_in(&dlg_name, window, |this, _, ev: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = ev {
                if let Some(f) = this.dlg_enter.clone() {
                    if f(this, window, cx) {
                        this.dlg_enter = None;
                        window.close_dialog(cx);
                    }
                }
            }
        }));
        subs.push(cx.subscribe_in(&params, window, |this, st, _: &KvEvent, window, cx| {
            let rows = st.read(cx).rows(cx);
            let tab = this.tab_mut();
            tab.req.params = rows;
            tab.req.sync_url_from_params();
            tab.dirty = true;
            let u = tab.req.url.clone();
            this.url.update(cx, |s, cx| s.set_value(u, window, cx));
            cx.notify();
        }));
        subs.push(cx.subscribe(&path_vars, |this, st, _: &KvEvent, cx| {
            let rows = st.read(cx).rows(cx);
            let tab = this.tab_mut();
            tab.req.path_vars = rows;
            tab.dirty = true;
            cx.notify();
        }));
        subs.push(cx.subscribe(&headers, |this, st, _: &KvEvent, cx| {
            let rows = st.read(cx).rows(cx);
            let tab = this.tab_mut();
            tab.req.headers = rows;
            tab.dirty = true;
            cx.notify();
        }));
        subs.push(cx.subscribe(&form, |this, st, _: &KvEvent, cx| {
            let rows = st.read(cx).rows(cx);
            let tab = this.tab_mut();
            if tab.req.body.mode == BodyMode::FormData {
                tab.req.body.form_data = rows.into_iter().map(kv_to_field).collect();
            } else {
                tab.req.body.urlencoded = rows;
            }
            tab.dirty = true;
            cx.notify();
        }));
        let text_sub = |cx: &mut Context<Self>,
                        e: &Entity<InputState>,
                        f: fn(&mut Request, String)| {
            cx.subscribe(e, move |this, st, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    let v = st.read(cx).value().to_string();
                    let tab = this.tab_mut();
                    f(&mut tab.req, v);
                    tab.dirty = true;
                    cx.notify();
                }
            })
        };
        subs.push(text_sub(cx, &binary, |r, v| r.body.binary_path = v));
        for (id, e) in &auth_inputs {
            let id: &'static str = id;
            subs.push(cx.subscribe(e, move |this, st, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    let v = st.read(cx).value().to_string();
                    this.with_auth(|a| match a.field_mut(id) {
                        Some(f) if *f != v => {
                            *f = v;
                            true
                        }
                        _ => false,
                    });
                    cx.notify();
                }
            }));
        }
        let editor_sub = |cx: &mut Context<Self>,
                          e: &Entity<EditorState>,
                          f: fn(&mut Request, String)| {
            cx.subscribe(e, move |this, st, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    let v = st.read(cx).value().to_string();
                    let tab = this.tab_mut();
                    f(&mut tab.req, v);
                    tab.dirty = true;
                    cx.notify();
                }
            })
        };
        subs.push(editor_sub(cx, &raw, |r, v| r.body.raw = v));
        subs.push(editor_sub(cx, &gql_query, |r, v| r.body.graphql_query = v));
        subs.push(editor_sub(cx, &gql_vars, |r, v| r.body.graphql_variables = v));
        subs.push(editor_sub(cx, &ws_msg, |r, v| r.ws.message = v));
        subs.push(editor_sub(cx, &grpc_msg, |r, v| r.grpc.message = v));
        subs.push(editor_sub(cx, &pre_script, |r, v| r.scripts.pre_request = v));
        subs.push(editor_sub(cx, &test_script, |r, v| r.scripts.tests = v));
        subs.push(editor_sub(cx, &req_desc, |r, v| r.description = v));
        let lines_sub = |cx: &mut Context<Self>,
                         e: &Entity<TextareaState>,
                         f: fn(&mut Request, Vec<String>)| {
            cx.subscribe(e, move |this, st, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    let v = st.read(cx).value().to_string();
                    let lines = v.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
                    let tab = this.tab_mut();
                    f(&mut tab.req, lines);
                    tab.dirty = true;
                    // el esquema cargado ya no corresponde
                    if !tab.req.grpc.use_reflection {
                        tab.schema = SchemaState::Idle;
                    }
                    cx.notify();
                }
            })
        };
        subs.push(lines_sub(cx, &grpc_protos, |r, v| r.grpc.proto_files = v));
        subs.push(lines_sub(cx, &grpc_imports, |r, v| r.grpc.import_paths = v));

        let mut this = Self {
            focus: cx.focus_handle(),
            ws,
            ws_path,
            ws_writable,
            startup_notice,
            rt,
            client,
            tabs: vec![Tab::new(Request::default(), None)],
            active: 0,
            dark: true,
            req_section: 0,
            resp_section: 0,
            side_section: 0,
            collapsed: HashSet::new(),
            side_search,
            closed_tabs: Vec::new(),
            trash: None,
            url,
            params,
            path_vars,
            headers,
            raw,
            form,
            binary,
            gql_query,
            gql,
            gql_vars,
            auth_inputs,
            auth_target: None,
            cert_form: None,
            oauth_busy: false,
            resp_body,
            code_view,
            code_lang,
            ws_msg,
            grpc_msg,
            grpc_protos,
            grpc_imports,
            pre_script,
            test_script,
            req_desc,
            dlg_md,
            script_section: 1,
            dlg_name,
            dlg_name2,
            dlg_text,
            dlg_kv,
            dlg_coll: None,
            dlg_env: EnvTarget::New,
            dlg_flag_a: false,
            dlg_flag_b: false,
            dlg_flag_c: false,
            update: None,
            dlg_pre,
            dlg_test,
            dlg_rounds,
            dlg_data,
            dlg_enter: None,
            runner: None,
            espacios,
            changed_at: std::cell::Cell::new(std::time::Instant::now()),
            sync: Default::default(),
            palette_input,
            palette_sel: 0,
            palette_scroll: ScrollHandle::new(),
            palette_cache: Default::default(),
            side_tree_scroll: UniformListScrollHandle::new(),
            jt: None,
            jt_filter,
            jt_scroll: UniformListScrollHandle::new(),
            tree_cache: Default::default(),
            drop_hint: None,
            _subs: subs,
        };
        this.load_editors(window, cx);
        this.start_sync_ticker(window, cx);
        if this.ws.settings.check_updates {
            this.check_for_update(false, window, cx);
        }
        this
    }

    pub fn tab(&self) -> &Tab {
        &self.tabs[self.active.min(self.tabs.len() - 1)]
    }

    pub fn tab_mut(&mut self) -> &mut Tab {
        let ix = self.active.min(self.tabs.len() - 1);
        &mut self.tabs[ix]
    }

    pub fn persist(&self) {
        // El árbol y el buscador se vuelven a armar con lo que cambió.
        self.forget_palette_index();
        if !self.ws_writable {
            return;
        }
        self.changed_at.set(std::time::Instant::now());
        if let Err(e) = store::save(&self.ws_path, &self.ws) {
            eprintln!("no se pudo guardar el espacio de trabajo: {e}");
        }
    }

    /// Copia la petición de la pestaña activa a los editores (sin disparar eventos).
    pub fn load_editors(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Peticiones guardadas antes de que existieran las variables de ruta.
        self.tab_mut().req.sync_path_vars_from_url();
        let req = self.tab().req.clone();
        self.url.update(cx, |s, cx| s.set_value(req.url.clone(), window, cx));
        self.params.update(cx, |e, cx| e.set_rows(&req.params, window, cx));
        self.path_vars.update(cx, |e, cx| e.set_rows(&req.path_vars, window, cx));
        self.headers.update(cx, |e, cx| e.set_rows(&req.headers, window, cx));
        self.load_body_editors(window, cx);
        self.load_auth_editors(window, cx);
        self.ws_msg.update(cx, |s, cx| s.set_value(req.ws.message.clone(), window, cx));
        self.grpc_msg.update(cx, |s, cx| s.set_value(req.grpc.message.clone(), window, cx));
        self.grpc_protos.update(cx, |s, cx| s.set_value(req.grpc.proto_files.join("\n"), window, cx));
        self.grpc_imports.update(cx, |s, cx| s.set_value(req.grpc.import_paths.join("\n"), window, cx));
        self.pre_script.update(cx, |s, cx| s.set_value(req.scripts.pre_request.clone(), window, cx));
        self.test_script.update(cx, |s, cx| s.set_value(req.scripts.tests.clone(), window, cx));
        self.req_desc.update(cx, |s, cx| s.set_value(req.description.clone(), window, cx));
        // Mostrar primero el script que tenga algo (las pruebas si están los dos o ninguno).
        self.script_section = if !req.scripts.pre_request.trim().is_empty() && req.scripts.tests.trim().is_empty() { 0 } else { 1 };
        self.show_response(window, cx);
        cx.notify();
    }

    pub fn load_body_editors(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let body = self.tab().req.body.clone();
        self.raw.update(cx, |s, cx| {
            s.set_highlighter(body.raw_lang.highlight(), cx);
            s.set_value(body.raw.clone(), window, cx);
        });
        let rows: Vec<KeyValue> = if body.mode == BodyMode::FormData {
            body.form_data.iter().map(field_to_kv).collect()
        } else {
            body.urlencoded.clone()
        };
        self.form.update(cx, |e, cx| e.set_rows(&rows, window, cx));
        self.binary.update(cx, |s, cx| s.set_value(body.binary_path.clone(), window, cx));
        self.gql_query.update(cx, |s, cx| s.set_value(body.graphql_query.clone(), window, cx));
        self.gql_vars.update(cx, |s, cx| s.set_value(body.graphql_variables.clone(), window, cx));
    }

    pub fn show_response(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // El árbol se vuelve a armar con la respuesta nueva.
        self.jt = None;
        let max = self.ws.settings.max_display_mb.max(1) * 1024 * 1024;
        if self.tab().req.kind == RequestKind::Grpc {
            let text = self.tab().grpc.as_ref().map(grpc_text).unwrap_or_default();
            self.resp_body.update(cx, |s, cx| {
                s.set_highlighter("json", cx);
                s.set_value(text, window, cx);
            });
            return;
        }
        let pretty = self.ws.settings.pretty_response;
        let lang = match &self.tab().response {
            Some(RespState::Ok(r)) if pretty && !r.is_binary() => r.syntax(),
            _ => "text",
        };
        let text = match &self.tab().response {
            Some(RespState::Ok(r)) if !r.is_binary() => {
                let mut t = if pretty { r.pretty_body() } else { r.body_text() };
                if t.len() > max {
                    let mut cut = max;
                    while !t.is_char_boundary(cut) {
                        cut -= 1;
                    }
                    t.truncate(cut);
                    t.push_str("\n\n… (respuesta recortada para mostrarla; guardala en un archivo para verla entera)");
                }
                t
            }
            _ => String::new(),
        };
        self.resp_body.update(cx, |s, cx| {
            s.set_highlighter(lang, cx);
            s.set_value(text, window, cx);
        });
    }

    // ---------- pestañas ----------

    pub fn select_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix < self.tabs.len() && ix != self.active {
            self.active = ix;
            self.load_editors(window, cx);
        }
    }

    pub fn new_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_request(Request::default(), None, window, cx);
    }

    pub fn open_request(&mut self, req: Request, coll: Option<Uuid>, window: &mut Window, cx: &mut Context<Self>) {
        if coll.is_some() {
            if let Some(ix) = self.tabs.iter().position(|t| t.coll == coll && t.req.id == req.id) {
                self.select_tab(ix, window, cx);
                return;
            }
        }
        // Reusar una pestaña vacía y sin cambios
        if self.active_is_blank() {
            let ix = self.active;
            self.tabs[ix] = Tab::new(req, coll);
        } else {
            self.tabs.push(Tab::new(req, coll));
            self.active = self.tabs.len() - 1;
        }
        self.load_editors(window, cx);
    }

    /// Si cerrar la pestaña perdería algo escrito.
    pub fn tab_needs_save(t: &Tab) -> bool {
        t.dirty && (t.coll.is_some() || !t.req.url.trim().is_empty())
    }

    /// Cierra sin preguntar. La pestaña queda en la lista de cerradas.
    /// La pestaña activa está vacía y sin tocar: se puede reemplazar.
    fn active_is_blank(&self) -> bool {
        let t = self.tab();
        !t.dirty && t.coll.is_none() && t.req.url.is_empty() && t.response.is_none() && !t.sending && !t.ws_open()
    }

    pub fn close_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix >= self.tabs.len() {
            return;
        }
        self.drop_tab(ix);
        if self.tabs.is_empty() {
            self.tabs.push(Tab::new(Request::default(), None));
        }
        if self.active >= self.tabs.len() || self.active > ix {
            self.active = self.active.saturating_sub(1).min(self.tabs.len() - 1);
        }
        self.load_editors(window, cx);
    }

    fn drop_tab(&mut self, ix: usize) {
        let mut t = self.tabs.remove(ix);
        if let Some(job) = t.job.take() {
            job.abort();
        }
        // Cerrar la conexión en vivo, si había.
        t.ws_tx = None;
        let empty = t.coll.is_none() && t.req.url.trim().is_empty() && !t.dirty;
        if !empty {
            self.closed_tabs.push((t.req, t.coll, t.dirty));
            if self.closed_tabs.len() > 20 {
                self.closed_tabs.remove(0);
            }
        }
    }

    /// Cierra varias pestañas a la vez, sin preguntar.
    pub fn close_tabs(&mut self, uids: &[Uuid], window: &mut Window, cx: &mut Context<Self>) {
        let active_uid = self.tab().uid;
        let mut ix = self.tabs.len();
        while ix > 0 {
            ix -= 1;
            if uids.contains(&self.tabs[ix].uid) {
                self.drop_tab(ix);
            }
        }
        if self.tabs.is_empty() {
            self.tabs.push(Tab::new(Request::default(), None));
        }
        self.active = self.tabs.iter().position(|t| t.uid == active_uid).unwrap_or(self.tabs.len() - 1);
        self.load_editors(window, cx);
    }

    pub fn reopen_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((req, coll, dirty)) = self.closed_tabs.pop() else {
            window.push_notification("No hay pestañas cerradas para volver a abrir.", cx);
            return;
        };
        // Si viene de una colección y sigue ahí abierta, solo se muestra.
        if coll.is_some() {
            if let Some(ix) = self.tabs.iter().position(|t| t.coll == coll && t.req.id == req.id) {
                self.select_tab(ix, window, cx);
                return;
            }
        }
        let coll = coll.filter(|c| self.ws.collection(*c).is_some_and(|c| c.find(req.id).is_some()));
        let mut t = Tab::new(req, coll);
        t.dirty = dirty || coll.is_none();
        if self.active_is_blank() {
            let ix = self.active;
            self.tabs[ix] = t;
        } else {
            self.tabs.push(t);
            self.active = self.tabs.len() - 1;
        }
        self.load_editors(window, cx);
    }

    pub fn duplicate_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = self.tabs.get(ix) else { return };
        let mut req = t.req.clone();
        req.id = Uuid::new_v4();
        req.name = format!("{} (copia)", t.title());
        let mut nt = Tab::new(req, None);
        nt.dirty = true;
        self.tabs.insert(ix + 1, nt);
        self.active = ix + 1;
        self.load_editors(window, cx);
    }

    pub fn cycle_tab(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let n = self.tabs.len() as isize;
        if n > 1 {
            let ix = (self.active as isize + step).rem_euclid(n) as usize;
            self.select_tab(ix, window, cx);
        }
    }

    /// Abre la primera petición que coincide con la búsqueda de la barra lateral.
    pub fn open_first_match(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let q = reqster_core::fold_text(self.side_search.read(cx).value().trim());
        if q.is_empty() {
            return;
        }
        let found = self.ws.collections.iter().find_map(|c| {
            c.requests()
                .into_iter()
                .find(|(_, r)| reqster_core::request_matches(r, &q))
                .map(|(_, r)| (c.id, r.clone()))
        });
        if let Some((cid, r)) = found {
            self.open_request(r, Some(cid), window, cx);
        }
    }

    // ---------- edición de la petición ----------

    pub fn set_method(&mut self, m: Method, window: &mut Window, cx: &mut Context<Self>) {
        let t = self.tab_mut();
        t.req.method = m;
        t.dirty = true;
        self.set_kind(RequestKind::Http, window, cx);
        cx.notify();
    }

    pub fn set_body_mode(&mut self, mode: BodyMode, window: &mut Window, cx: &mut Context<Self>) {
        let t = self.tab_mut();
        t.req.body.mode = mode;
        t.dirty = true;
        self.load_body_editors(window, cx);
        cx.notify();
    }

    pub fn set_raw_lang(&mut self, lang: RawLang, cx: &mut Context<Self>) {
        let t = self.tab_mut();
        t.req.body.raw_lang = lang;
        t.dirty = true;
        self.raw.update(cx, |s, cx| s.set_highlighter(lang.highlight(), cx));
        cx.notify();
    }

    pub fn effective_auth_for(&self, req: &Request, coll: Option<Uuid>) -> Auth {
        self.effective_auth(req, coll)
    }

    fn effective_auth(&self, req: &Request, coll: Option<Uuid>) -> Auth {
        match &req.auth {
            Auth::Inherit => coll
                .and_then(|c| self.ws.collection(c))
                .map(|c| c.parent_auth(req.id))
                .unwrap_or(Auth::None),
            a => a.clone(),
        }
    }

    pub fn scope(&self, coll: Option<Uuid>) -> VarScope {
        VarScope::for_request(&self.ws, coll)
    }

    // ---------- envío ----------

    pub fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.tab().req.kind {
            RequestKind::WebSocket => {
                if self.tab().ws_open() {
                    self.ws_send_current(window, cx);
                } else {
                    self.ws_connect(window, cx);
                }
                return;
            }
            RequestKind::Sse => {
                if self.tab().ws_open() {
                    self.ws_disconnect(cx);
                } else {
                    self.sse_connect(window, cx);
                }
                return;
            }
            RequestKind::Grpc => {
                self.grpc_invoke(window, cx);
                return;
            }
            RequestKind::Http => {}
        }
        if self.tab().sending {
            return;
        }
        if self.tab().req.url.trim().is_empty() {
            window.push_notification("Escribí una URL antes de enviar.", cx);
            return;
        }
        let (req, coll, uid) = {
            let t = self.tab();
            (t.req.clone(), t.coll, t.uid)
        };
        let auth = self.effective_auth(&req, coll);
        let parents = self.parent_scripts(&req, coll);
        let mut vars = script::VarSnapshot::from_workspace(&self.ws, coll);
        let client = self.client.clone();
        let (tx, rx) = tokio::sync::oneshot::channel();
        let req2 = req.clone();
        let handle = self.rt.spawn(async move {
            let ex = script::execute(&client, &req2, &auth, &parents, &mut vars, 0).await;
            let _ = tx.send(ex);
        });
        let t = self.tab_mut();
        t.job = Some(handle.abort_handle());
        t.sending = true;
        t.response = None;
        t.exchange = None;
        self.show_response(window, cx);
        cx.notify();

        cx.spawn_in(window, async move |this, cx| {
            let res = rx.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let (outcome, ex) = match res {
                    Ok(mut ex) => {
                        let resp = std::mem::replace(&mut ex.response, Err(String::new()));
                        let outcome = match resp {
                            Ok(r) => RespState::Ok(Box::new(r)),
                            Err(e) => {
                                ex.response = Err(e.clone());
                                RespState::Err(e)
                            }
                        };
                        (outcome, Some(Box::new(ex)))
                    }
                    Err(_) => (RespState::Cancelled, None),
                };
                if let Some(ex) = &ex {
                    this.save_script_changes(coll, &ex.changes);
                }
                this.finish(uid, req, outcome, window, cx);
                if let Some(t) = this.tabs.iter_mut().find(|t| t.uid == uid) {
                    t.exchange = ex;
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Scripts de la colección y de las carpetas por encima de la petición,
    /// solo si está guardada en esa colección.
    pub fn parent_scripts(&self, req: &Request, coll: Option<Uuid>) -> Vec<(String, reqster_core::Scripts)> {
        coll.and_then(|c| self.ws.collection(c))
            .map(|c| c.parent_scripts(req.id))
            .unwrap_or_default()
    }

    /// Guarda las variables que cambiaron los scripts (entorno, colección y globales).
    pub fn save_script_changes(&mut self, coll: Option<Uuid>, changes: &[script::VarChange]) {
        if !changes.is_empty() && script::apply_to_workspace(&mut self.ws, coll, changes) > 0 {
            self.persist();
        }
    }

    pub fn set_script_section(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.script_section = ix;
        cx.notify();
    }

    /// Agrega un fragmento de código al final del script que se está viendo.
    pub fn insert_snippet(&mut self, code: &str, window: &mut Window, cx: &mut Context<Self>) {
        let ed = if self.script_section == 0 { self.pre_script.clone() } else { self.test_script.clone() };
        let cur = ed.read(cx).value().to_string();
        let next = if cur.trim().is_empty() {
            code.to_string()
        } else {
            format!("{}\n\n{code}", cur.trim_end())
        };
        ed.update(cx, |s, cx| s.set_value(next.clone(), window, cx));
        let pre = self.script_section == 0;
        let tab = self.tab_mut();
        if pre {
            tab.req.scripts.pre_request = next;
        } else {
            tab.req.scripts.tests = next;
        }
        tab.dirty = true;
        cx.notify();
    }

    /// Guarda los scripts del diálogo en la colección o en una de sus carpetas.
    pub fn save_scripts(&mut self, cid: Uuid, folder: Option<Uuid>, cx: &mut Context<Self>) {
        let pre = self.dlg_pre.read(cx).value().to_string();
        let tests = self.dlg_test.read(cx).value().to_string();
        if let Some(c) = self.ws.collection_mut(cid) {
            let scripts = match folder {
                None => Some(&mut c.scripts),
                Some(fid) => match c.find_mut(fid) {
                    Some(Item::Folder(f)) => Some(&mut f.scripts),
                    _ => None,
                },
            };
            if let Some(sc) = scripts {
                sc.pre_request = pre;
                sc.tests = tests;
                self.persist();
            }
        }
        cx.notify();
    }

    /// Crea una carpeta vacía al final de la colección y devuelve su id.
    pub fn new_folder(&mut self, cid: Uuid, name: String, cx: &mut Context<Self>) -> Option<Uuid> {
        let name = if name.trim().is_empty() { "Nueva carpeta".to_string() } else { name.trim().to_string() };
        let folder = Folder::new(name);
        let id = folder.id;
        let c = self.ws.collection_mut(cid)?;
        c.items.push(Item::Folder(folder));
        self.collapsed.remove(&cid);
        self.persist();
        cx.notify();
        Some(id)
    }

    pub fn rename_folder(&mut self, cid: Uuid, fid: Uuid, name: String, cx: &mut Context<Self>) {
        if name.trim().is_empty() {
            return;
        }
        if let Some(Item::Folder(f)) = self.ws.collection_mut(cid).and_then(|c| c.find_mut(fid)) {
            f.name = name.trim().to_string();
            self.persist();
        }
        cx.notify();
    }

    /// Agrega una petición nueva dentro de una carpeta y la abre.
    pub fn add_request_to_folder(&mut self, cid: Uuid, fid: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let req = Request::default();
        if let Some(Item::Folder(f)) = self.ws.collection_mut(cid).and_then(|c| c.find_mut(fid)) {
            f.items.push(Item::Request(req.clone()));
        } else {
            return;
        }
        self.collapsed.remove(&cid);
        self.collapsed.remove(&fid);
        self.persist();
        self.open_request(req, Some(cid), window, cx);
    }

    fn finish(&mut self, uid: Uuid, req: Request, outcome: RespState, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(outcome, RespState::Cancelled) {
            let (status, ms) = match &outcome {
                RespState::Ok(r) => (Some(r.status), r.total_ms as u64),
                _ => (None, 0),
            };
            self.ws.push_history(HistoryEntry {
                id: Uuid::new_v4(),
                at: chrono::Utc::now(),
                request: req,
                status,
                duration_ms: ms,
            });
            self.persist();
        }
        let Some(ix) = self.tabs.iter().position(|t| t.uid == uid) else {
            return;
        };
        let t = &mut self.tabs[ix];
        t.sending = false;
        t.job = None;
        t.example_view = None;
        t.response = Some(outcome);
        if ix == self.active {
            self.show_response(window, cx);
        }
        cx.notify();
    }

    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        if let Some(job) = self.tab_mut().job.take() {
            job.abort();
        }
        cx.notify();
    }

    pub fn copy_curl(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (req, coll) = (self.tab().req.clone(), self.tab().coll);
        let auth = self.effective_auth(&req, coll);
        let s = curl::to_curl(&req, &auth, &self.scope(coll));
        cx.write_to_clipboard(ClipboardItem::new_string(s));
        window.push_notification("Comando cURL copiado.", cx);
    }

    /// Código para repetir la petición de la pestaña activa.
    pub fn generated_code(&self, lang: codegen::Lang) -> String {
        let (req, coll) = (self.tab().req.clone(), self.tab().coll);
        let auth = self.effective_auth(&req, coll);
        codegen::generate(lang, &req, &auth, &self.scope(coll))
    }

    pub fn set_code_lang(&mut self, lang: codegen::Lang, window: &mut Window, cx: &mut Context<Self>) {
        self.code_lang = lang;
        if self.ws.settings.code_lang != lang.id() {
            self.ws.settings.code_lang = lang.id().to_string();
            self.persist();
        }
        let code = self.generated_code(lang);
        self.code_view.update(cx, |s, cx| {
            s.set_highlighter(lang.highlight(), cx);
            s.set_value(code, window, cx);
        });
        cx.notify();
    }

    pub fn copy_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let code = self.generated_code(self.code_lang);
        cx.write_to_clipboard(ClipboardItem::new_string(code));
        window.push_notification(format!("Código en {} copiado.", self.code_lang.label()), cx);
    }

    /// Guarda el código generado en un archivo con la extensión del lenguaje.
    pub fn save_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let lang = self.code_lang;
        let code = self.generated_code(lang);
        let file = if lang == codegen::Lang::JavaHttpClient {
            // Java pide que el archivo se llame como la clase pública.
            "Main.java".to_string()
        } else {
            let base: String = self
                .tab()
                .req
                .name
                .chars()
                .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
                .collect();
            let base = base.trim_matches('_');
            format!("{}.{}", if base.is_empty() { "peticion" } else { base }, lang.extension())
        };
        if let Some(path) = rfd::FileDialog::new().set_file_name(file).save_file() {
            match std::fs::write(&path, code) {
                Ok(_) => window.push_notification(format!("Código guardado en {}", path.display()), cx),
                Err(e) => window.push_notification(format!("No se pudo guardar: {e}"), cx),
            }
        }
    }

    /// Cambia entre ver la respuesta con formato y colores o tal cual llegó.
    /// La elección se recuerda para las próximas respuestas.
    pub fn set_pretty_response(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.ws.settings.pretty_response == on {
            return;
        }
        self.ws.settings.pretty_response = on;
        self.persist();
        self.show_response(window, cx);
        cx.notify();
    }

    /// Pone la respuesta al costado de la petición o abajo. Se recuerda.
    pub fn toggle_response_beside(&mut self, cx: &mut Context<Self>) {
        self.ws.settings.response_beside = !self.ws.settings.response_beside;
        self.persist();
        cx.notify();
    }

    pub fn copy_response(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(RespState::Ok(r)) = &self.tab().response {
            let text = if self.ws.settings.pretty_response { r.pretty_body() } else { r.body_text() };
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            window.push_notification("Respuesta copiada.", cx);
        }
    }

    pub fn save_response_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(RespState::Ok(r)) = &self.tab().response else { return };
        let body = r.body.clone();
        if let Some(path) = rfd::FileDialog::new().set_file_name("respuesta").save_file() {
            match std::fs::write(&path, body) {
                Ok(_) => window.push_notification(format!("Guardada en {}", path.display()), cx),
                Err(e) => window.push_notification(format!("No se pudo guardar: {e}"), cx),
            }
        }
    }

    // ---------- colecciones ----------

    /// Guarda la pestaña activa en su colección. Devuelve false si no tiene.
    pub fn save_in_place(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let (req, coll) = (self.tab().req.clone(), self.tab().coll);
        let Some(cid) = coll else { return false };
        let Some(c) = self.ws.collection_mut(cid) else { return false };
        match c.find_mut(req.id) {
            Some(Item::Request(r)) => *r = req,
            _ => c.items.push(Item::Request(req)),
        }
        self.tab_mut().dirty = false;
        self.persist();
        window.push_notification("Petición guardada.", cx);
        cx.notify();
        true
    }

    pub fn save_into(&mut self, cid: Option<Uuid>, name: String, new_coll: String, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let cid = match cid {
            Some(c) => c,
            None => {
                let n = if new_coll.trim().is_empty() { "Mi colección".to_string() } else { new_coll.trim().to_string() };
                let c = Collection::new(n);
                let id = c.id;
                self.ws.collections.push(c);
                id
            }
        };
        let mut req = self.tab().req.clone();
        // Si viene de otra colección o del historial, es una copia nueva.
        if self.tab().coll != Some(cid) {
            req.id = Uuid::new_v4();
        }
        if !name.trim().is_empty() {
            req.name = name.trim().to_string();
        }
        let t = self.tab_mut();
        t.req = req;
        t.coll = Some(cid);
        self.save_in_place(window, cx)
    }

    pub fn new_collection(&mut self, name: String, cx: &mut Context<Self>) {
        let n = if name.trim().is_empty() { "Nueva colección".into() } else { name.trim().to_string() };
        self.ws.collections.push(Collection::new(n));
        self.persist();
        cx.notify();
    }

    pub fn rename_collection(&mut self, cid: Uuid, name: String, cx: &mut Context<Self>) {
        if let Some(c) = self.ws.collection_mut(cid) {
            if !name.trim().is_empty() {
                c.name = name.trim().to_string();
            }
        }
        self.persist();
        cx.notify();
    }

    pub fn add_request_to(&mut self, cid: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let req = Request::default();
        if let Some(c) = self.ws.collection_mut(cid) {
            c.items.push(Item::Request(req.clone()));
        }
        self.collapsed.remove(&cid);
        self.persist();
        self.open_request(req, Some(cid), window, cx);
    }

    // ---------- borrar y deshacer ----------

    /// Ids de todas las peticiones dentro de un ítem.
    fn request_ids(it: &Item, out: &mut Vec<Uuid>) {
        match it {
            Item::Request(r) => out.push(r.id),
            Item::Folder(f) => f.items.iter().for_each(|i| Self::request_ids(i, out)),
        }
    }

    /// Deja como sueltas las pestañas de esas peticiones y devuelve cuáles eran.
    fn detach_tabs(&mut self, cid: Uuid, ids: &[Uuid]) -> Vec<Uuid> {
        let mut out = Vec::new();
        for t in &mut self.tabs {
            if t.coll == Some(cid) && (ids.is_empty() || ids.contains(&t.req.id)) {
                t.coll = None;
                out.push(t.uid);
            }
        }
        out
    }

    pub fn delete_collection(&mut self, cid: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pos) = self.ws.collections.iter().position(|c| c.id == cid) else { return };
        let coll = self.ws.collections.remove(pos);
        let tabs = self.detach_tabs(cid, &[]);
        let msg = format!("Colección «{}» eliminada.", coll.name);
        self.trash = Some((Trashed::Collection { coll, pos }, tabs));
        self.persist();
        self.notify_deleted(msg, window, cx);
        cx.notify();
    }

    /// Borra una petición o carpeta con todo lo que tiene. Las pestañas
    /// abiertas quedan como peticiones sueltas, sin perder lo escrito.
    pub fn delete_item(&mut self, cid: Uuid, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let Some(c) = self.ws.collection_mut(cid) else { return };
        let Some(parent) = c.parent_of(id) else { return };
        let Some(list) = c.children_mut(parent) else { return };
        let Some(pos) = list.iter().position(|i| i.id() == id) else { return };
        let item = list.remove(pos);
        let mut ids = Vec::new();
        Self::request_ids(&item, &mut ids);
        let tabs = self.detach_tabs(cid, &ids);
        let msg = match &item {
            Item::Request(r) => format!("Petición «{}» eliminada.", r.name),
            Item::Folder(f) => match ids.len() {
                0 => format!("Carpeta «{}» eliminada.", f.name),
                1 => format!("Carpeta «{}» eliminada, con 1 petición.", f.name),
                n => format!("Carpeta «{}» eliminada, con {n} peticiones.", f.name),
            },
        };
        self.trash = Some((Trashed::Item { cid, parent, pos, item }, tabs));
        self.persist();
        self.notify_deleted(msg, window, cx);
        cx.notify();
    }

    fn notify_deleted(&self, msg: String, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.entity().downgrade();
        let note = gpui_kit::component::notification::Notification::new()
            .message(msg)
            .action(move |_, _, cx| {
                let view = view.clone();
                crate::ui::boton("undo-delete")
                    .label("Deshacer")
                    .on_click(cx.listener(move |note, _, w, cx| {
                        let _ = view.update(cx, |this, cx| this.undo_delete(w, cx));
                        note.dismiss(w, cx);
                    }))
            })
            .autohide(true);
        window.push_notification(note, cx);
    }

    /// Vuelve a poner lo último que se borró, en el mismo lugar.
    pub fn undo_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((what, tabs)) = self.trash.take() else { return };
        let name = match &what {
            Trashed::Collection { coll, .. } => format!("la colección «{}»", coll.name),
            Trashed::Item { item: Item::Folder(f), .. } => format!("la carpeta «{}»", f.name),
            Trashed::Item { item, .. } => format!("«{}»", item.name()),
        };
        let cid = match what {
            Trashed::Collection { coll, pos } => {
                let id = coll.id;
                let pos = pos.min(self.ws.collections.len());
                self.ws.collections.insert(pos, coll);
                id
            }
            Trashed::Item { cid, parent, pos, item } => {
                let Some(c) = self.ws.collection_mut(cid) else {
                    window.push_notification("La colección ya no existe; no se pudo deshacer.", cx);
                    return;
                };
                let list = match c.children_mut(parent) {
                    Some(l) => l,
                    None => &mut c.items,
                };
                let pos = pos.min(list.len());
                list.insert(pos, item);
                cid
            }
        };
        for t in &mut self.tabs {
            if tabs.contains(&t.uid) && t.coll.is_none() {
                t.coll = Some(cid);
            }
        }
        self.persist();
        window.push_notification(format!("Volvió {name}."), cx);
        cx.notify();
    }

    pub fn duplicate_item(&mut self, cid: Uuid, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let Some(c) = self.ws.collection_mut(cid) else { return };
        let Some(Item::Request(r)) = c.find(id).cloned() else { return };
        let mut copy = r.clone();
        copy.id = Uuid::new_v4();
        copy.name = format!("{} (copia)", r.name);
        c.insert_after(id, Item::Request(copy.clone()));
        self.persist();
        self.open_request(copy, Some(cid), window, cx);
    }

    /// Copia como cURL una petición guardada, sin abrirla.
    pub fn copy_curl_of(&mut self, cid: Uuid, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Item::Request(req)) = self.ws.collection(cid).and_then(|c| c.find(id)).cloned() else { return };
        let auth = self.effective_auth(&req, Some(cid));
        let s = curl::to_curl(&req, &auth, &self.scope(Some(cid)));
        cx.write_to_clipboard(ClipboardItem::new_string(s));
        window.push_notification("Comando cURL copiado.", cx);
    }

    /// Cambia el nombre de una petición guardada y de sus pestañas abiertas.
    pub fn rename_request(&mut self, cid: Uuid, rid: Uuid, name: String, cx: &mut Context<Self>) {
        let name = name.trim().to_string();
        if name.is_empty() {
            return;
        }
        if let Some(Item::Request(r)) = self.ws.collection_mut(cid).and_then(|c| c.find_mut(rid)) {
            r.name = name.clone();
            self.persist();
        }
        for t in &mut self.tabs {
            if t.coll == Some(cid) && t.req.id == rid {
                t.req.name = name.clone();
            }
        }
        cx.notify();
    }

    /// Mueve una petición o carpeta a otra carpeta (o a la raíz de una colección).
    pub fn move_item(&mut self, cid: Uuid, id: Uuid, to_coll: Uuid, to_folder: Option<Uuid>, window: &mut Window, cx: &mut Context<Self>) {
        // Una carpeta no puede ir dentro de sí misma.
        if let Some(dest) = to_folder {
            if dest == id {
                return;
            }
            if cid == to_coll {
                if let Some(Item::Folder(f)) = self.ws.collection(cid).and_then(|c| c.find(id)) {
                    let inner = Collection { items: f.items.clone(), ..Collection::new("") };
                    if inner.find(dest).is_some() {
                        window.push_notification("Una carpeta no puede ir dentro de sí misma.", cx);
                        return;
                    }
                }
            }
        }
        let dest_ok = self.ws.collection(to_coll).is_some_and(|c| match to_folder {
            None => true,
            Some(f) => matches!(c.find(f), Some(Item::Folder(_))),
        });
        let same_place = cid == to_coll && self.ws.collection(cid).and_then(|c| c.parent_of(id)) == Some(to_folder);
        if !dest_ok || same_place {
            return;
        }
        let Some(item) = self.ws.collection_mut(cid).and_then(|c| c.remove(id)) else { return };
        let mut ids = Vec::new();
        fn walk(it: &Item, out: &mut Vec<Uuid>) {
            match it {
                Item::Request(r) => out.push(r.id),
                Item::Folder(f) => f.items.iter().for_each(|i| walk(i, out)),
            }
        }
        walk(&item, &mut ids);
        let name = item.name().to_string();
        if let Some(list) = self.ws.collection_mut(to_coll).and_then(|c| c.children_mut(to_folder)) {
            list.push(item);
        }
        for t in &mut self.tabs {
            if t.coll == Some(cid) && ids.contains(&t.req.id) {
                t.coll = Some(to_coll);
            }
        }
        self.collapsed.remove(&to_coll);
        if let Some(f) = to_folder {
            self.collapsed.remove(&f);
        }
        self.persist();
        let dest = match to_folder {
            Some(f) => self.ws.collection(to_coll).and_then(|c| c.find(f)).map(|i| i.name().to_string()),
            None => self.ws.collection(to_coll).map(|c| c.name.clone()),
        }
        .unwrap_or_default();
        window.push_notification(format!("«{name}» movida a «{dest}»."), cx);
        cx.notify();
    }

    /// Da formato al cuerpo de la pestaña activa: JSON, XML o HTML.
    pub fn format_body(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (mode, lang, target) = {
            let b = &self.tab().req.body;
            match b.mode {
                BodyMode::Raw => (b.mode, b.raw_lang, b.raw.clone()),
                BodyMode::GraphQl => (b.mode, RawLang::Json, b.graphql_variables.clone()),
                _ => return,
            }
        };
        let result = match lang {
            RawLang::Json => reqster_core::formato::pretty_json(&target),
            RawLang::Xml => reqster_core::formato::pretty_markup(&target, true),
            RawLang::Html => reqster_core::formato::pretty_markup(&target, false),
            _ => return,
        };
        match result {
            Ok(pretty) => {
                if pretty == target {
                    window.push_notification(format!("El {} ya tiene formato.", lang.label()), cx);
                    return;
                }
                let t = self.tab_mut();
                t.dirty = true;
                if mode == BodyMode::Raw {
                    t.req.body.raw = pretty.clone();
                    self.raw.update(cx, |s, cx| s.set_value(pretty, window, cx));
                } else {
                    t.req.body.graphql_variables = pretty.clone();
                    self.gql_vars.update(cx, |s, cx| s.set_value(pretty, window, cx));
                }
                cx.notify();
            }
            Err(e) => window.push_notification(e, cx),
        }
    }


    pub fn export_collection(&mut self, cid: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let Some(c) = self.ws.collection(cid) else { return };
        let json = intercambio::export_collection(c);
        let file = format!("{}.collection.json", c.name);
        if let Some(path) = rfd::FileDialog::new().set_file_name(file).save_file() {
            match std::fs::write(&path, json) {
                Ok(_) => window.push_notification(format!("Exportada a {}", path.display()), cx),
                Err(e) => window.push_notification(format!("No se pudo exportar: {e}"), cx),
            }
        }
    }

    /// Reemplaza la petición de la pestaña activa por la de un comando cURL
    /// pegado en la barra de dirección. Conserva el nombre, la descripción y
    /// los scripts de la pestaña, y ofrece deshacer. Devuelve false si el
    /// texto no se pudo leer como cURL.
    pub fn apply_pasted_curl(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.tab().ws_open() {
            return false;
        }
        // Un campo de una línea borra los saltos de línea al pegar, también los
        // que están dentro del cuerpo. Si el portapapeles tiene el mismo
        // comando, se lee de ahí para conservar el cuerpo tal como venía.
        let original = cx
            .read_from_clipboard()
            .and_then(|c| c.text())
            .filter(|c| curl::looks_like_curl(c) && text.contains(c.replace(['\r', '\n'], "").trim()));
        let source = original.as_deref().unwrap_or(text);
        let Ok(mut parsed) = curl::from_curl(source) else { return false };
        let before = self.tab().req.clone();
        let was_dirty = self.tab().dirty;
        let uid = self.tab().uid;
        parsed.id = before.id;
        parsed.name = before.name.clone();
        parsed.description = before.description.clone();
        parsed.scripts = before.scripts.clone();
        let mut parts = Vec::new();
        if !parsed.headers.is_empty() {
            parts.push(format!("{} encabezado{}", parsed.headers.len(), if parsed.headers.len() == 1 { "" } else { "s" }));
        }
        if parsed.body.mode != BodyMode::None {
            parts.push("el cuerpo".to_string());
        }
        if !matches!(parsed.auth, Auth::Inherit | Auth::None) {
            parts.push("la autorización".to_string());
        }
        let msg = match parts.len() {
            0 => format!("cURL convertido: {} {}.", parsed.method.as_str(), parsed.url),
            1 => format!("cURL convertido: {} con {}.", parsed.method.as_str(), parts[0]),
            n => format!("cURL convertido: {} con {} y {}.", parsed.method.as_str(), parts[..n - 1].join(", "), parts[n - 1]),
        };
        {
            let t = self.tab_mut();
            t.req = parsed;
            t.dirty = true;
        }
        self.load_editors(window, cx);
        let view = cx.entity().downgrade();
        let note = gpui_kit::component::notification::Notification::new()
            .message(msg)
            .action(move |_, _, cx| {
                let view = view.clone();
                let before = before.clone();
                crate::ui::boton("undo-curl")
                    .label("Deshacer")
                    .on_click(cx.listener(move |note, _, w, cx| {
                        let before = before.clone();
                        let _ = view.update(cx, |this, cx| {
                            if let Some(ix) = this.tabs.iter().position(|t| t.uid == uid) {
                                this.tabs[ix].req = before;
                                this.tabs[ix].dirty = was_dirty;
                                if this.active == ix {
                                    this.load_editors(w, cx);
                                }
                                cx.notify();
                            }
                        });
                        note.dismiss(w, cx);
                    }))
            })
            .autohide(true);
        window.push_notification(note, cx);
        cx.notify();
        true
    }

    // ---------- importar ----------

    pub fn import_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) -> Result<(), String> {
        let t = text.trim();
        if t.is_empty() {
            return Err("No hay nada para importar.".into());
        }
        if t.starts_with("curl") {
            let req = curl::from_curl(t).map_err(|e| e.to_string())?;
            self.open_request(req, None, window, cx);
            window.push_notification("cURL importado en una pestaña nueva.", cx);
            return Ok(());
        }
        match intercambio::import(t).map_err(|e| e.to_string())? {
            intercambio::Imported::Collection(c) => {
                let msg = format!("Colección «{}» importada con {} peticiones.", c.name, c.requests().len());
                self.ws.collections.push(c);
                self.side_section = 0;
                window.push_notification(msg, cx);
            }
            intercambio::Imported::Environment(e) => {
                let msg = format!("Entorno «{}» importado.", e.name);
                self.ws.environments.push(e);
                self.side_section = 1;
                window.push_notification(msg, cx);
            }
        }
        self.persist();
        cx.notify();
        Ok(())
    }

    /// Elige un archivo y lo importa directo, sin pasarlo por el cuadro de
    /// texto (una especificación grande lo volvería lento).
    pub fn pick_import_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = rfd::FileDialog::new()
            .add_filter("Colección, entorno u OpenAPI", &["json", "yaml", "yml"])
            .add_filter("Todos los archivos", &["*"])
            .pick_file()
        else {
            return;
        };
        match std::fs::read_to_string(&path) {
            Ok(text) => match self.import_text(&text, window, cx) {
                Ok(()) => window.close_dialog(cx),
                Err(e) => window.push_notification(format!("No se pudo importar: {e}"), cx),
            },
            Err(e) => window.push_notification(format!("No se pudo leer el archivo: {e}"), cx),
        }
    }

    // ---------- entornos ----------

    pub fn env_vars(&self, target: EnvTarget) -> (String, Vec<KeyValue>) {
        match target {
            EnvTarget::New => (String::new(), Vec::new()),
            EnvTarget::Env(id) => self
                .ws
                .environments
                .iter()
                .find(|e| e.id == id)
                .map(|e| (e.name.clone(), e.variables.clone()))
                .unwrap_or_default(),
            EnvTarget::Globals => ("Variables globales".into(), self.ws.globals.clone()),
            EnvTarget::CollectionVars(id) => self
                .ws
                .collection(id)
                .map(|c| (c.name.clone(), c.variables.clone()))
                .unwrap_or_default(),
        }
    }

    pub fn save_env(&mut self, target: EnvTarget, name: String, vars: Vec<KeyValue>, cx: &mut Context<Self>) {
        match target {
            EnvTarget::New => {
                let mut e = Environment::new(if name.trim().is_empty() { "Nuevo entorno".into() } else { name.trim().to_string() });
                e.variables = vars;
                if self.ws.active_environment.is_none() {
                    self.ws.active_environment = Some(e.id);
                }
                self.ws.environments.push(e);
            }
            EnvTarget::Env(id) => {
                if let Some(e) = self.ws.environments.iter_mut().find(|e| e.id == id) {
                    if !name.trim().is_empty() {
                        e.name = name.trim().to_string();
                    }
                    e.variables = vars;
                }
            }
            EnvTarget::Globals => self.ws.globals = vars,
            EnvTarget::CollectionVars(id) => {
                if let Some(c) = self.ws.collection_mut(id) {
                    if !name.trim().is_empty() {
                        c.name = name.trim().to_string();
                    }
                    c.variables = vars;
                }
            }
        }
        self.persist();
        cx.notify();
    }

    /// Copia un entorno con todas sus variables, con el nombre «… (copia)».
    pub fn duplicate_env(&mut self, id: Uuid, cx: &mut Context<Self>) {
        let Some(src) = self.ws.environments.iter().find(|e| e.id == id) else { return };
        let mut copy = Environment::new(format!("{} (copia)", src.name));
        copy.variables = src.variables.clone();
        let pos = self.ws.environments.iter().position(|e| e.id == id).map(|p| p + 1).unwrap_or(self.ws.environments.len());
        self.ws.environments.insert(pos, copy);
        self.persist();
        cx.notify();
    }

    pub fn export_env(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let Some(e) = self.ws.environments.iter().find(|e| e.id == id) else { return };
        let json = intercambio::export_environment(e);
        let file = format!("{}.environment.json", e.name);
        if let Some(path) = rfd::FileDialog::new().set_file_name(file).save_file() {
            match std::fs::write(&path, json) {
                Ok(_) => window.push_notification(format!("Entorno exportado a {}", path.display()), cx),
                Err(e) => window.push_notification(format!("No se pudo exportar: {e}"), cx),
            }
        }
    }

    pub fn delete_env(&mut self, id: Uuid, cx: &mut Context<Self>) {
        self.ws.environments.retain(|e| e.id != id);
        if self.ws.active_environment == Some(id) {
            self.ws.active_environment = None;
        }
        self.persist();
        cx.notify();
    }

    pub fn set_active_env(&mut self, id: Option<Uuid>, cx: &mut Context<Self>) {
        self.ws.active_environment = id;
        self.persist();
        cx.notify();
    }

    // ---------- versión nueva ----------

    /// Consulta la última publicación. Al abrir (`manual` en falso) espera
    /// unos segundos y no avisa si falla o si ya está al día.
    pub fn check_for_update(&mut self, manual: bool, window: &mut Window, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.rt.spawn(async move {
            if !manual {
                tokio::time::sleep(std::time::Duration::from_secs(4)).await;
            }
            let _ = tx.send(client.latest_release(env!("CARGO_PKG_VERSION")).await);
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(res) = rx.await else { return };
            let _ = this.update_in(cx, |this, window, cx| {
                let current = env!("CARGO_PKG_VERSION");
                match res {
                    Ok(Some(r)) if reqster_core::actualizacion::is_newer(current, &r.version) => {
                        window.push_notification(
                            format!("Reqster {} ya está disponible. Tenés la {current}.", r.version),
                            cx,
                        );
                        this.update = Some(r);
                    }
                    Ok(_) if manual => {
                        window.push_notification(format!("Tenés la última versión ({current})."), cx)
                    }
                    Err(e) if manual => {
                        window.push_notification(format!("No se pudo consultar si hay una versión nueva: {e}"), cx)
                    }
                    _ => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    // ---------- ajustes ----------

    pub fn apply_settings(
        &mut self,
        timeout: String,
        proxy: String,
        verify: bool,
        follow: bool,
        check_updates: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut s = self.ws.settings.clone();
        if let Ok(t) = timeout.trim().parse::<u64>() {
            s.timeout_secs = t.clamp(1, 3600);
        }
        s.proxy = proxy.trim().to_string();
        s.verify_tls = verify;
        s.follow_redirects = follow;
        s.check_updates = check_updates;
        let _g = self.rt.enter();
        match HttpClient::new(&s) {
            Ok(c) => {
                self.client = Arc::new(c);
                self.ws.settings = s;
                self.persist();
                window.push_notification("Ajustes guardados.", cx);
            }
            Err(e) => window.push_notification(format!("Ajustes inválidos: {e}"), cx),
        }
        cx.notify();
    }

    // ---------- ejecutar colección ----------

    /// Ejecuta la colección `rounds` veces, o una vez por fila de `data`.
    /// Los scripts encadenan variables entre peticiones y vueltas.
    pub fn run_collection(
        &mut self,
        cid: Uuid,
        rounds: usize,
        data: Vec<Vec<(String, String)>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(c) = self.ws.collection(cid) else { return };
        let jobs: Vec<(String, Request, Auth, Vec<(String, reqster_core::Scripts)>)> = c
            .requests()
            .into_iter()
            .map(|(name, r)| (name, r.clone(), c.effective_auth(r.id), c.parent_scripts(r.id)))
            .collect();
        let rounds = if data.is_empty() { rounds.max(1) } else { data.len() };
        self.runner = Some(Runner {
            collection: c.name.clone(),
            total: jobs.len() * rounds,
            rounds,
            rows: Vec::new(),
            done: jobs.is_empty(),
        });
        let mut vars = script::VarSnapshot::from_workspace(&self.ws, Some(cid));
        let client = self.client.clone();
        let settings = self.ws.settings.clone();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<RunRow>();
        self.rt.spawn(async move {
            for i in 0..rounds {
                vars.data = data.get(i).cloned().unwrap_or_default();
                vars.locals.clear();
                for (name, req, auth, parents) in &jobs {
                    let method = req.method;
                    let kind = req.kind;
                    let base = RunRow {
                        name: name.clone(),
                        method,
                        kind,
                        status: None,
                        grpc_code: None,
                        skipped: false,
                        ms: 0.0,
                        error: None,
                        iteration: i,
                        passed: 0,
                        failed: 0,
                        failures: Vec::new(),
                        changes: Vec::new(),
                    };
                    let row = match kind {
                        RequestKind::WebSocket | RequestKind::Sse => RunRow { skipped: true, ..base },
                        RequestKind::Grpc => {
                            let scope = vars.scope();
                            match grpc::invoke(req, Some(auth), &scope, &settings, None).await {
                                Ok(r) => RunRow {
                                    grpc_code: Some(r.status.code),
                                    ms: r.status.ms,
                                    error: (!r.status.ok()).then(|| {
                                        format!("{} {}", r.status.name(), r.status.message).trim().to_string()
                                    }),
                                    ..base
                                },
                                Err(e) => RunRow { error: Some(e.to_string()), ..base },
                            }
                        }
                        RequestKind::Http => {
                            let ex = script::execute(&client, req, auth, parents, &mut vars, i).await;
                            let mut failures: Vec<String> = ex
                                .test_results()
                                .filter(|t| !t.passed)
                                .map(|t| format!("{}: {}", t.name, t.error.as_deref().unwrap_or("")))
                                .collect();
                            failures.extend(ex.script_errors().map(|(src, e)| format!("error en el script de la {src}: {e}")));
                            let mut row = RunRow {
                                passed: ex.passed(),
                                failed: ex.failed(),
                                failures,
                                changes: ex.changes.clone(),
                                skipped: ex.skipped,
                                ..base
                            };
                            match &ex.response {
                                Ok(r) => {
                                    row.status = Some(r.status);
                                    row.ms = r.total_ms;
                                }
                                Err(e) if !ex.skipped => row.error = Some(e.clone()),
                                Err(_) => {}
                            }
                            row
                        }
                    };
                    if tx.send(row).is_err() {
                        return;
                    }
                }
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            while let Some(row) = rx.recv().await {
                let ok = this
                    .update(cx, |this, cx| {
                        this.save_script_changes(Some(cid), &row.changes);
                        if let Some(r) = &mut this.runner {
                            r.rows.push(row);
                        }
                        cx.notify();
                    })
                    .is_ok();
                if !ok {
                    return;
                }
            }
            let _ = this.update(cx, |this, cx| {
                if let Some(r) = &mut this.runner {
                    r.done = true;
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub fn open_history(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(h) = self.ws.history.iter().find(|h| h.id == id) {
            let mut req = h.request.clone();
            req.id = Uuid::new_v4();
            self.open_request(req, None, window, cx);
        }
    }

    pub fn clear_history(&mut self, cx: &mut Context<Self>) {
        self.ws.history.clear();
        self.persist();
        cx.notify();
    }

    pub fn toggle_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dark = !self.dark;
        crate::palette::set_mode(self.dark, Some(window), cx);
        cx.notify();
    }
}

/// Texto de la respuesta gRPC: un mensaje tal cual, varios como arreglo JSON.
pub fn grpc_text(v: &GrpcView) -> String {
    match v.messages.len() {
        0 => String::new(),
        1 => v.messages[0].clone(),
        _ => {
            let items: Vec<serde_json::Value> = v
                .messages
                .iter()
                .map(|m| serde_json::from_str(m).unwrap_or(serde_json::Value::String(m.clone())))
                .collect();
            serde_json::to_string_pretty(&items).unwrap_or_default()
        }
    }
}

fn kv_to_field(kv: KeyValue) -> FormField {
    if let Some(path) = kv.value.strip_prefix('@') {
        FormField { enabled: kv.enabled, key: kv.key, value: path.to_string(), kind: FormFieldKind::File }
    } else {
        FormField { enabled: kv.enabled, key: kv.key, value: kv.value, kind: FormFieldKind::Text }
    }
}

fn field_to_kv(f: &FormField) -> KeyValue {
    let value = match f.kind {
        FormFieldKind::File => format!("@{}", f.value),
        FormFieldKind::Text => f.value.clone(),
    };
    KeyValue { enabled: f.enabled, key: f.key.clone(), value, description: String::new(), secret: false }
}
