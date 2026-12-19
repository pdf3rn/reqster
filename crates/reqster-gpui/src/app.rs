//! Application state and logic (no drawing).

use crate::toast::Toast as _;
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use reqster_core::{
    Auth, BodyMode, Collection, Environment, Folder, FormField, FormFieldKind,
    HistoryEntry, HttpClient, Item, KeyValue, Method, RawLang, Request, RequestKind, ResponseData,
    VarScope, Workspace, codegen, curl, grpc, interchange, script, store, t, ws,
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

/// Action that runs when Enter is pressed in a dialog field.
pub type EnterAction = Rc<dyn Fn(&mut Reqster, &mut Window, &mut Context<Reqster>) -> bool>;

pub enum RespState {
    Ok(Box<ResponseData>),
    Err(String),
    Cancelled,
}

/// State of a tab's WebSocket connection.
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

/// State of a tab's gRPC schema (available methods).
pub enum SchemaState {
    Idle,
    Loading,
    Ready(Arc<grpc::GrpcSchema>),
    Failed(String),
}

/// Result (partial or final) of a gRPC call.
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
    /// Scripts and tests of the last send (without the response body).
    pub exchange: Option<Box<script::Exchange>>,
    // WebSocket
    pub ws_tx: Option<tokio::sync::mpsc::UnboundedSender<ws::WsCommand>>,
    pub ws_info: WsInfo,
    pub ws_log: Vec<ws::WsMessage>,
    /// Headers of the last connection; kept after it closes.
    pub ws_handshake: Vec<(String, String)>,
    /// MQTT topics subscribed on the open connection.
    pub mqtt_live: Vec<(String, u8)>,
    // gRPC
    pub schema: SchemaState,
    pub grpc: Option<GrpcView>,
    /// Name of the example shown in place of a real response.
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
            mqtt_live: Vec::new(),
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
    /// gRPC status code (0 = OK).
    pub grpc_code: Option<i32>,
    pub skipped: bool,
    pub ms: f64,
    pub error: Option<String>,
    /// Round (from 0) when running several times.
    pub iteration: usize,
    pub passed: usize,
    pub failed: usize,
    /// Tests that failed, with their message.
    pub failures: Vec<String>,
    /// Variable changes left by the scripts, to save them.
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

/// The last deleted thing, so it can be undone.
pub enum Trashed {
    Collection { coll: Collection, pos: usize },
    Item { cid: Uuid, parent: Option<Uuid>, pos: usize, item: Item },
}

pub struct Reqster {
    pub focus: FocusHandle,
    pub ws: Workspace,
    pub ws_path: PathBuf,
    /// False if the data file could not be read or moved aside: nothing is saved over it.
    pub ws_writable: bool,
    /// Recovery notice to show on start.
    pub startup_notice: Option<String>,
    pub rt: Arc<tokio::runtime::Runtime>,
    pub client: Arc<HttpClient>,
    pub tabs: Vec<Tab>,
    pub active: usize,
    pub dark: bool,

    pub req_section: usize,
    /// The automatic headers list under the headers is open.
    pub auto_headers_open: bool,
    pub resp_section: usize,
    pub side_section: usize,
    pub expanded: HashSet<Uuid>,
    /// Sidebar search.
    pub side_search: Entity<InputState>,
    /// Closed tabs, to reopen them (the latest at the end).
    pub closed_tabs: Vec<(Request, Option<Uuid>, bool)>,
    /// The last deleted thing and the tabs it left detached.
    pub trash: Option<(Trashed, Vec<Uuid>)>,

    // Editors bound to the active tab
    pub url: Entity<InputState>,
    pub params: Entity<KvEditor>,
    pub path_vars: Entity<KvEditor>,
    pub headers: Entity<KvEditor>,
    pub raw: Entity<EditorState>,
    pub form: Entity<KvEditor>,
    pub binary: Entity<InputState>,
    pub gql_query: Entity<EditorState>,
    pub gql_vars: Entity<EditorState>,
    /// One field per authorization value (see `AUTH_FIELD_LABELS`).
    pub auth_inputs: Vec<(&'static str, Entity<InputState>)>,
    /// Collection or folder whose authorization is edited in its dialog.
    pub auth_target: Option<crate::auth_ui::AuthTarget>,
    /// Collection settings dialog in use.
    pub coll_dlg: Option<crate::coll_ui::CollDialog>,
    /// Form of the client certificates dialog (created when it opens).
    pub cert_form: Option<crate::certs_ui::CertForm>,
    /// Cookie manager state (created when it opens).
    pub cookie_form: Option<crate::cookies_ui::CookieForm>,
    /// GraphQL schemas read, and the one used for autocomplete.
    pub gql: crate::graphql_ui::GqlState,
    /// An OAuth 2.0 token is being requested.
    pub oauth_busy: bool,
    pub resp_body: Entity<EditorState>,
    /// The request or the response written out as HTTP text (Raw).
    pub raw_view: Entity<EditorState>,
    /// The body that was sent, in the "Sent request" tab.
    pub sent_body_view: Entity<EditorState>,
    /// The response headers are shown as HTTP text instead of a table.
    pub headers_raw: bool,
    /// The sent request is shown as HTTP text instead of its details.
    pub sent_raw: bool,
    /// Code generated in the "Generate code" dialog.
    pub code_view: Entity<EditorState>,
    pub code_lang: codegen::Lang,
    pub ws_msg: Entity<EditorState>,
    /// Socket.IO event name, or MQTT topic to publish to.
    pub rt_event: Entity<InputState>,
    /// Socket.IO engine path.
    pub rt_path: Entity<InputState>,
    /// Inputs of the request's Settings tab (empty = like the app).
    pub rs_timeout: Entity<InputState>,
    pub rs_redirects: Entity<InputState>,
    pub rs_proxy: Entity<InputState>,
    /// The proxy menu shows "Other" while its URL is still empty.
    pub rs_proxy_custom: bool,
    /// Socket.IO auth payload (JSON).
    pub rt_auth: Entity<InputState>,
    /// MQTT client ID.
    pub rt_client: Entity<InputState>,
    /// MQTT topics to subscribe to, with their QoS.
    pub rt_topics: Entity<KvEditor>,
    pub grpc_msg: Entity<EditorState>,
    pub grpc_protos: Entity<TextareaState>,
    pub grpc_imports: Entity<TextareaState>,
    pub pre_script: Entity<EditorState>,
    pub test_script: Entity<EditorState>,
    /// Request description (Markdown), for the documentation.
    pub req_desc: Entity<EditorState>,
    /// Collection description in the documentation dialog.
    pub dlg_md: Entity<EditorState>,
    /// 0 = pre-request script, 1 = tests.
    pub script_section: usize,

    // Dialog inputs
    pub dlg_name: Entity<InputState>,
    pub dlg_name2: Entity<InputState>,
    pub dlg_text: Entity<TextareaState>,
    pub dlg_kv: Entity<KvEditor>,
    /// Variables ticked in the "Add missing ones" list.
    pub vars_pick: Vec<String>,
    pub dlg_coll: Option<Uuid>,
    pub dlg_flag_a: bool,
    /// Text boxes of the settings dialog.
    pub set_in: crate::settings_ui::SettingsInputs,
    /// Section shown in the settings.
    pub set_section: usize,
    /// Why the last network setting could not be saved.
    pub set_error: Option<String>,
    /// The language was changed while the app is open.
    pub lang_changed: bool,
    /// The window was opened with the app's own title bar.
    pub own_title_bar: bool,
    /// The title bar choice changed and applies after a restart.
    pub title_bar_changed: bool,
    /// New published version, if any.
    pub update: Option<reqster_core::update_check::Release>,
    pub dlg_pre: Entity<EditorState>,
    pub dlg_test: Entity<EditorState>,
    pub dlg_rounds: Entity<InputState>,
    pub dlg_data: Entity<InputState>,
    pub dlg_enter: Option<EnterAction>,
    /// Fields of the dialog that fills in variables without a value.
    /// Card of the URL variable under the mouse.
    pub url_pop: Option<crate::url_marks::UrlPop>,
    /// Where the hovered variable's card reads and saves its value.
    pub url_pop_place: Option<reqster_core::vars::VarPlace>,
    /// Variable inside the hovered one that the card is showing instead,
    /// when its value is made of other variables.
    pub url_pop_edit: Option<String>,
    /// Whether the card keeps the variable secret.
    pub url_pop_secret: bool,
    /// What the card showed when it opened (place, value, secret), to save
    /// only what changed when it closes.
    pub url_pop_orig: Option<(Option<reqster_core::vars::VarPlace>, String, bool)>,
    /// The card's list of places is open.
    pub url_pop_menu: bool,
    /// The mouse is on the variable card.
    pub url_pop_card_hover: bool,
    /// Variable colors of each body editor, kept to redraw only on change.
    pub editor_marks: Vec<(EntityId, gpui_kit::component::input::TextDecorationCollection, Vec<gpui_kit::component::input::TextDecoration>)>,
    /// Rows of the request variables dialog while it is open.
    pub dlg_reqvars: Vec<crate::reqvars_ui::ReqVarRow>,
    /// The variables dialog while it is open.
    pub vdlg: Option<crate::vars_ui::VarsDlg>,
    pub url_pop_input: Entity<InputState>,

    pub runner: Option<Runner>,
    /// Workspaces and the active one.
    pub spaces: reqster_core::spaces::SpaceIndex,
    /// When the last change was saved (to wait before syncing).
    pub changed_at: std::cell::Cell<std::time::Instant>,
    /// Changes not in the repo yet: (changed_at, sync stamp, count).
    pub out_count: std::cell::Cell<Option<(std::time::Instant, u64, usize)>>,
    pub sync: crate::spaces_ui::SyncUi,
    /// Commit message in the repo panel.
    pub repo_msg: Entity<TextareaState>,
    /// Commit message template in the Git dialog.
    pub repo_template: Entity<InputState>,
    /// Quick search (Ctrl+K).
    pub palette_input: Entity<InputState>,
    pub palette_sel: usize,
    pub palette_scroll: ScrollHandle,
    pub palette_cache: std::cell::RefCell<crate::quick_search_ui::PaletteCache>,
    /// Scroll of the collections tree.
    pub side_tree_scroll: UniformListScrollHandle,
    /// JSON response viewed as a tree (built when shown).
    pub jt: Option<crate::json_view_ui::JsonTree>,
    /// Parsed page for the HTML preview of the current response.
    pub html_view: Option<Entity<gpui_kit::component::text::TextViewState>>,
    /// The response body is shown as a hex dump.
    pub resp_hex: bool,
    /// Picture of the current response, decoded when shown.
    pub resp_image: Option<std::sync::Arc<gpui_kit::Image>>,
    /// Size of the box the response picture is drawn in.
    pub resp_image_box: Option<Size<Pixels>>,
    /// Open tabs as last written to disk.
    pub last_tabs_json: String,
    /// Filter of the response tree.
    pub jt_filter: Entity<InputState>,
    pub jt_scroll: UniformListScrollHandle,
    pub tree_cache: std::cell::RefCell<crate::tree_ui::TreeCache>,
    /// Where the item being dragged in the tree would land.
    pub drop_hint: Option<crate::tree_ui::DropHint>,
    /// Tab under a dragged tab, and whether the drop lands past it.
    pub tab_drop: Option<(usize, bool)>,
    /// Variables offered after `{{`, shared with the editors.
    pub var_list: crate::var_complete::SharedVars,
    /// Entry selected in the URL variable list.
    pub url_var_sel: usize,
    /// Where the user closed the URL variable list with Escape.
    pub url_var_dismissed: Option<usize>,
    /// Mock servers that are running, by collection.
    pub mocks: std::collections::HashMap<Uuid, reqster_core::mock::MockServer>,
    pub(crate) _subs: Vec<Subscription>,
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
        let spaces = reqster_core::spaces::load_index();
        reqster_core::i18n::set_language(reqster_core::i18n::resolve(&spaces.language));
        // Save the list the first time, so "Personal" keeps its id.
        let _ = reqster_core::spaces::save_index(&spaces);
        let ws_path = spaces.active().workspace_file();
        let loaded = store::load_or_recover(&ws_path);
        if let Some(n) = &loaded.notice {
            eprintln!("{n}");
        }
        let ws_writable = loaded.writable;
        let startup_notice = loaded.notice;
        let mut ws = loaded.workspace;
        if crate::vault_ui::fold_vault(&mut ws) && ws_writable {
            let _ = store::save(&ws_path, &ws);
        }
        let code_lang = codegen::Lang::parse(&ws.settings.code_lang).unwrap_or(codegen::Lang::Curl);
        let rt = Arc::new(
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .expect("tokio runtime"),
        );
        let client = {
            let _g = rt.enter();
            Arc::new(HttpClient::new(&ws.settings).unwrap_or_else(|_| {
                HttpClient::new(&Default::default()).expect("HTTP client")
            }))
        };

        let url = input(window, cx, t!("https://api.example.com/resource or {{base_url}}/path"));
        let params = cx.new(|cx| KvEditor::new("params", t!("Key"), t!("Value"), window, cx));
        let path_vars = cx.new(|cx| KvEditor::new("path-vars", t!("Variable"), t!("Value"), window, cx).fixed_keys());
        let headers = cx.new(|cx| KvEditor::new("headers", t!("Header"), t!("Value"), window, cx).for_headers());
        let form = cx.new(|cx| KvEditor::new("form", t!("Field"), t!("Value (@path for a file)"), window, cx));
        let raw = editor(window, cx, "json");
        let binary = input(window, cx, t!("Path of the file to send"));
        let gql_query = editor(window, cx, "graphql");
        let gql = crate::graphql_ui::GqlState::default();
        {
            let schema = gql.active.clone();
            gql_query.update(cx, |s, _| {
                s.lsp_mut().completion_provider = Some(std::rc::Rc::new(crate::graphql_ui::GqlCompletions { schema }));
            });
        }
        let gql_vars = editor(window, cx, "json");
        let var_list: crate::var_complete::SharedVars = Default::default();
        let ws_msg = editor(window, cx, "json");
        let grpc_msg = editor(window, cx, "json");
        let rt_event = input(window, cx, "message");
        let rt_path = input(window, cx, "/socket.io/");
        let rs_timeout = input(window, cx, "30");
        let rs_redirects = input(window, cx, "10");
        let rs_proxy = input(window, cx, "http://host:port");
        let rt_auth = input(window, cx, "{\"token\": \"{{token}}\"}");
        let rt_client = input(window, cx, t!("Random when empty"));
        let rt_topics = cx.new(|cx| KvEditor::new("mqtt-topics", t!("Topic"), t!("QoS (0, 1 or 2)"), window, cx));
        for e in [&raw, &gql_vars, &ws_msg, &grpc_msg] {
            let vars = var_list.clone();
            e.update(cx, |s, _| {
                s.lsp_mut().completion_provider = Some(std::rc::Rc::new(crate::var_complete::VarCompletions { vars }));
            });
        }
        let auth_inputs = crate::auth_ui::auth_inputs(window, cx);
        let resp_body = editor(window, cx, "json");
        let raw_view = editor(window, cx, "text");
        let sent_body_view = editor(window, cx, "json");
        let code_view = cx.new(|cx| {
            let mut s = EditorState::new(window, cx).language("bash");
            s.set_readonly(true, cx);
            s
        });
        let pre_script = editor(window, cx, "javascript");
        let test_script = editor(window, cx, "javascript");
        let dlg_pre = editor(window, cx, "javascript");
        let req_desc = editor(window, cx, "markdown");
        let dlg_md = editor(window, cx, "markdown");
        let dlg_test = editor(window, cx, "javascript");
        let dlg_rounds = input(window, cx, "1");
        let dlg_data = input(window, cx, t!("CSV or JSON file (optional)"));
        let grpc_protos = cx.new(|cx| {
            TextareaState::new(window, cx).rows(3).placeholder(t!("/path/to/service.proto (one per line)"))
        });
        let grpc_imports = cx.new(|cx| {
            TextareaState::new(window, cx).rows(2).placeholder(t!("Folders for imports (one per line, optional)"))
        });
        let side_search = input(window, cx, t!("Filter"));
        let jt_filter = input(window, cx, t!("Filter by key or value"));
        let palette_input = input(window, cx, t!("Search requests by name, URL or collection"));
        let dlg_name = input(window, cx, t!("Name"));
        let dlg_name2 = input(window, cx, "");
        let repo_template = input(window, cx, "{changes}");
        let repo_msg = cx.new(|cx| TextareaState::new(window, cx).rows(2).placeholder(t!("Commit message")));
        let dlg_text = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(12)
                .placeholder(t!("Paste a collection, an environment, an OpenAPI spec or a cURL command"))
        });
        let dlg_kv = cx.new(|cx| KvEditor::new("dlgkv", t!("Variable"), t!("Value"), window, cx).for_variables(window, cx).outer_bar().movable());

        let url_pop_input = input(window, cx, t!("Enter a value"));
        for e in [&params, &path_vars, &headers, &form, &dlg_kv] {
            let vars = var_list.clone();
            e.update(cx, |k, _| k.set_vars(vars));
        }
        let mut subs = Vec::new();
        subs.push(cx.subscribe_in(&url_pop_input, window, |this, _, ev: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = ev {
                this.save_url_pop(window, cx);
            }
        }));
        subs.push(cx.subscribe_in(&url, window, |this, st, ev: &InputEvent, window, cx| match ev {
            InputEvent::Change => {
                let v = st.read(cx).value().to_string();
                // A cURL command pasted at once becomes the whole request.
                // Typing it letter by letter changes nothing.
                let pasted = v.len() > this.tab().req.url.len() + 8;
                if pasted && curl::looks_like_curl(&v) && this.apply_pasted_curl(&v, window, cx) {
                    return;
                }
                this.url_var_sel = 0;
                this.url_var_dismissed = None;
                this.apply_url_text(v, window, cx);
            }
            InputEvent::PressEnter { .. } => {
                // A cURL command typed by hand is converted with Enter instead
                // of being sent as a URL.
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
                // When the filter changes, the list goes back to the top.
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
                // Renaming an environment in the variables dialog.
                if this.vdlg.as_ref().is_some_and(|d| d.renaming) {
                    this.vars_end_rename(cx);
                    return;
                }
                if let Some(f) = this.dlg_enter.clone() {
                    if f(this, window, cx) {
                        this.dlg_enter = None;
                        window.close_dialog(cx);
                    }
                }
            }
        }));
        subs.push(cx.subscribe_in(&params, window, |this, st, ev: &KvEvent, window, cx| {
            if this.kv_var_event(ev, window, cx) {
                return;
            }
            let rows = st.read(cx).rows(cx);
            let tab = this.tab_mut();
            tab.req.params = rows;
            tab.req.sync_url_from_params();
            tab.dirty = true;
            let u = tab.req.url.clone();
            this.url.update(cx, |s, cx| s.set_value(u, window, cx));
            cx.notify();
        }));
        subs.push(cx.subscribe_in(&path_vars, window, |this, st, ev: &KvEvent, window, cx| {
            if this.kv_var_event(ev, window, cx) {
                return;
            }
            let rows = st.read(cx).rows(cx);
            let tab = this.tab_mut();
            tab.req.path_vars = rows;
            tab.dirty = true;
            cx.notify();
        }));
        subs.push(cx.subscribe_in(&headers, window, |this, st, ev: &KvEvent, window, cx| {
            if this.kv_var_event(ev, window, cx) {
                return;
            }
            let rows = st.read(cx).rows(cx);
            let tab = this.tab_mut();
            tab.req.headers = rows;
            tab.dirty = true;
            cx.notify();
        }));
        subs.push(cx.subscribe_in(&form, window, |this, st, ev: &KvEvent, window, cx| {
            if this.kv_var_event(ev, window, cx) {
                return;
            }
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
        subs.push(text_sub(cx, &rt_event, |r, v| r.ws.event = v));
        subs.push(text_sub(cx, &rt_path, |r, v| r.ws.path = v));
        // A number the same as the app's stops overriding it.
        subs.push(cx.subscribe(&rs_timeout, |this, st, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                let app = this.ws.settings.timeout_secs;
                let v: Option<u64> = st.read(cx).value().trim().parse().ok().filter(|n| *n != app);
                this.change_req_settings(|s| s.timeout_secs = v, cx);
            }
        }));
        subs.push(cx.subscribe(&rs_redirects, |this, st, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                let app = this.ws.settings.max_redirects;
                let v = st.read(cx).value().trim().parse::<usize>().ok().map(|n| n.min(50)).filter(|n| *n != app);
                this.change_req_settings(|s| s.max_redirects = v, cx);
            }
        }));
        subs.push(cx.subscribe(&rs_proxy, |this, st, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) && this.rs_proxy_custom {
                let v = st.read(cx).value().trim().to_string();
                let tab = this.tab_mut();
                tab.req.settings.proxy = (!v.is_empty()).then_some(v);
                tab.dirty = true;
                cx.notify();
            }
        }));
        subs.push(text_sub(cx, &rt_auth, |r, v| r.ws.auth_payload = v));
        subs.push(text_sub(cx, &rt_client, |r, v| r.ws.client_id = v));
        subs.push(cx.subscribe(&rt_topics, |this, st, ev: &KvEvent, cx| {
            if !matches!(ev, KvEvent::Changed) {
                return;
            }
            let rows = st.read(cx).rows(cx);
            let tab = this.tab_mut();
            tab.req.ws.topics = rows;
            tab.dirty = true;
            cx.notify();
        }));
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
                    // the loaded schema no longer applies
                    if !tab.req.grpc.use_reflection {
                        tab.schema = SchemaState::Idle;
                    }
                    cx.notify();
                }
            })
        };
        subs.push(lines_sub(cx, &grpc_protos, |r, v| r.grpc.proto_files = v));
        subs.push(lines_sub(cx, &grpc_imports, |r, v| r.grpc.import_paths = v));

        let set_in = crate::settings_ui::SettingsInputs::new(window, cx, &mut subs);
        subs.push(cx.observe_window_appearance(window, |this, window, cx| {
            if this.spaces.theme == "system" {
                this.apply_theme(window, cx);
            }
        }));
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
            auto_headers_open: true,
            resp_section: 0,
            side_section: 0,
            expanded: HashSet::new(),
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
            coll_dlg: None,
            cert_form: None,
            cookie_form: None,
            oauth_busy: false,
            resp_body,
            raw_view,
            sent_body_view,
            headers_raw: false,
            sent_raw: false,
            code_view,
            code_lang,
            ws_msg,
            rt_event,
            rt_path,
            rs_timeout,
            rs_redirects,
            rs_proxy,
            rs_proxy_custom: false,
            rt_auth,
            rt_client,
            rt_topics,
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
            vars_pick: Vec::new(),
            dlg_coll: None,
            dlg_flag_a: false,
            set_in,
            set_section: 0,
            set_error: None,
            lang_changed: false,
            own_title_bar: !spaces.system_title_bar,
            title_bar_changed: false,
            update: None,
            dlg_pre,
            dlg_test,
            dlg_rounds,
            dlg_data,
            dlg_enter: None,
            url_pop: None,
            url_pop_place: None,
            url_pop_edit: None,
            url_pop_secret: false,
            url_pop_orig: None,
            url_pop_menu: false,
            url_pop_card_hover: false,
            editor_marks: Vec::new(),
            dlg_reqvars: Vec::new(),
            vdlg: None,
            url_pop_input,
            runner: None,
            spaces,
            changed_at: std::cell::Cell::new(std::time::Instant::now()),
            out_count: std::cell::Cell::new(None),
            sync: Default::default(),
            repo_msg,
            repo_template,
            palette_input,
            palette_sel: 0,
            palette_scroll: ScrollHandle::new(),
            palette_cache: Default::default(),
            side_tree_scroll: UniformListScrollHandle::new(),
            jt: None,
            html_view: None,
            resp_hex: false,
            resp_image: None,
            resp_image_box: None,
            last_tabs_json: String::new(),
            jt_filter,
            jt_scroll: UniformListScrollHandle::new(),
            tree_cache: Default::default(),
            drop_hint: None,
            tab_drop: None,
            var_list,
            url_var_sel: 0,
            url_var_dismissed: None,
            mocks: Default::default(),
            _subs: subs,
        };
        this.restore_open_tabs();
        this.load_editors(window, cx);
        this.apply_text_size(window, cx);
        this.apply_theme(window, cx);
        this.start_sync_ticker(window, cx);
        this.peek_repo(window, cx);
        this.start_tabs_saver(window, cx);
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
        // The tree and the search are rebuilt with what changed.
        self.forget_palette_index();
        self.refresh_mocks();
        if !self.ws_writable {
            return;
        }
        self.changed_at.set(std::time::Instant::now());
        if let Err(e) = store::save(&self.ws_path, &self.ws) {
            eprintln!("could not save the workspace: {e}");
        }
    }

    /// Copies the active tab's request into the editors (without firing events).
    pub fn load_editors(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Requests saved before path variables existed.
        self.tab_mut().req.sync_path_vars_from_url();
        let req = self.tab().req.clone();
        let ph = crate::ui::url_placeholder(req.kind);
        self.url.update(cx, |s, cx| {
            s.set_value(req.url.clone(), window, cx);
            s.set_placeholder(ph, window, cx);
        });
        self.params.update(cx, |e, cx| e.set_rows(&req.params, window, cx));
        self.path_vars.update(cx, |e, cx| e.set_rows(&req.path_vars, window, cx));
        self.headers.update(cx, |e, cx| e.set_rows(&req.headers, window, cx));
        self.load_body_editors(window, cx);
        self.load_auth_editors(window, cx);
        self.ws_msg.update(cx, |s, cx| s.set_value(req.ws.message.clone(), window, cx));
        self.rt_event.update(cx, |s, cx| s.set_value(req.ws.event.clone(), window, cx));
        self.rt_path.update(cx, |s, cx| s.set_value(req.ws.path.clone(), window, cx));
        self.rt_auth.update(cx, |s, cx| s.set_value(req.ws.auth_payload.clone(), window, cx));
        self.rt_client.update(cx, |s, cx| s.set_value(req.ws.client_id.clone(), window, cx));
        self.rt_topics.update(cx, |e, cx| e.set_rows(&req.ws.topics, window, cx));
        self.grpc_msg.update(cx, |s, cx| s.set_value(req.grpc.message.clone(), window, cx));
        self.grpc_protos.update(cx, |s, cx| s.set_value(req.grpc.proto_files.join("\n"), window, cx));
        self.grpc_imports.update(cx, |s, cx| s.set_value(req.grpc.import_paths.join("\n"), window, cx));
        self.pre_script.update(cx, |s, cx| s.set_value(req.scripts.pre_request.clone(), window, cx));
        self.test_script.update(cx, |s, cx| s.set_value(req.scripts.tests.clone(), window, cx));
        self.req_desc.update(cx, |s, cx| s.set_value(req.description.clone(), window, cx));
        self.load_req_settings(window, cx);
        // Show first the script that has something (the tests if both or neither do).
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
        self.form.update(cx, |e, cx| {
            e.set_files(body.mode == BodyMode::FormData, cx);
            e.set_rows(&rows, window, cx);
        });
        self.binary.update(cx, |s, cx| s.set_value(body.binary_path.clone(), window, cx));
        self.gql_query.update(cx, |s, cx| s.set_value(body.graphql_query.clone(), window, cx));
        self.gql_vars.update(cx, |s, cx| s.set_value(body.graphql_variables.clone(), window, cx));
    }

    pub fn show_response(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The tree is rebuilt with the new response.
        self.jt = None;
        self.html_view = None;
        let max = self.ws.settings.max_display_mb.max(1) * 1024 * 1024;
        if self.tab().req.kind == RequestKind::Grpc {
            let text = self.tab().grpc.as_ref().map(grpc_text).unwrap_or_default();
            self.resp_body.update(cx, |s, cx| {
                s.set_highlighter("json", cx);
                s.set_value(text, window, cx);
            });
            return;
        }
        self.resp_image = None;
        if self.resp_hex {
            let text = match &self.tab().response {
                Some(RespState::Ok(r)) => {
                    let (mut t, cut) = reqster_core::binary::hex_dump(&r.body, reqster_core::binary::HEX_LIMIT);
                    if cut {
                        t.push('\n');
                        t.push_str(&t!("… (only the first {size} are shown; save it to a file to see all of it)", size = "256 KB"));
                    }
                    t
                }
                _ => String::new(),
            };
            self.resp_body.update(cx, |s, cx| {
                s.set_highlighter("text", cx);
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
                    t.push_str("\n\n");
                    t.push_str(t!("… (response cut to display it; save it to a file to see all of it)"));
                }
                t
            }
            _ => String::new(),
        };
        self.resp_body.update(cx, |s, cx| {
            s.set_highlighter(lang, cx);
            s.set_value(text, window, cx);
        });
        self.refresh_raw_views(window, cx);
    }

    /// Fills the Raw view and the sent body for the response shown, only
    /// for the tab that is open.
    pub fn refresh_raw_views(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(RespState::Ok(r)) = &self.tab().response else {
            return;
        };
        let raw = match self.resp_section {
            2 if self.headers_raw => Some(r.raw()),
            4 if self.sent_raw => Some(r.sent.raw(&r.http_version)),
            _ => None,
        };
        let body = (self.resp_section == 4 && !self.sent_raw && r.sent.body_len > 0).then(|| {
            let ct = r.sent.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("content-type")).map(|(_, v)| v.to_ascii_lowercase()).unwrap_or_default();
            let lang = if ct.contains("json") { "json" } else if ct.contains("xml") || ct.contains("html") { "html" } else { "text" };
            (r.sent.body_text(), lang)
        });
        if let Some(raw) = raw {
            self.raw_view.update(cx, |s, cx| s.set_value(raw, window, cx));
        }
        if let Some((text, lang)) = body {
            self.sent_body_view.update(cx, |s, cx| {
                s.set_highlighter(lang, cx);
                s.set_value(text, window, cx);
            });
        }
    }

    /// Hints of the text boxes made when the app starts, set again in the
    /// current language. Everything else reads its text on each frame.
    pub fn refresh_placeholders(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let inputs: [(&Entity<InputState>, String); 9] = [
            (&self.url, crate::ui::url_placeholder(self.tab().req.kind).to_string()),
            (&self.binary, t!("Path of the file to send").into()),
            (&self.rt_client, t!("Random when empty").into()),
            (&self.dlg_data, t!("CSV or JSON file (optional)").into()),
            (&self.side_search, t!("Filter").into()),
            (&self.jt_filter, t!("Filter by key or value").into()),
            (&self.palette_input, t!("Search requests by name, URL or collection").into()),
            (&self.dlg_name, t!("Name").into()),
            (&self.url_pop_input, t!("Enter a value").into()),
        ];
        for (e, ph) in inputs {
            e.update(cx, |s, cx| s.set_placeholder(ph, window, cx));
        }
        let areas: [(&Entity<TextareaState>, &str); 4] = [
            (&self.grpc_protos, t!("/path/to/service.proto (one per line)")),
            (&self.grpc_imports, t!("Folders for imports (one per line, optional)")),
            (&self.dlg_text, t!("Paste a collection, an environment, an OpenAPI spec or a cURL command")),
            (&self.repo_msg, t!("Commit message")),
        ];
        for (e, ph) in areas {
            e.update(cx, |s, cx| s.set_placeholder(ph, window, cx));
        }
        for (id, e) in &self.auth_inputs {
            let ph = crate::auth_ui::placeholder(id);
            e.update(cx, |s, cx| s.set_placeholder(ph, window, cx));
        }
        let tables: [(&Entity<KvEditor>, &str, &str); 6] = [
            (&self.params, t!("Key"), t!("Value")),
            (&self.path_vars, t!("Variable"), t!("Value")),
            (&self.headers, t!("Header"), t!("Value")),
            (&self.form, t!("Field"), t!("Value (@path for a file)")),
            (&self.rt_topics, t!("Topic"), t!("QoS (0, 1 or 2)")),
            (&self.dlg_kv, t!("Variable"), t!("Value")),
        ];
        for (e, k, v) in tables {
            e.update(cx, |s, cx| s.set_labels(k, v, window, cx));
        }
        cx.notify();
    }

    // ---------- tabs ----------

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
        // Reuse an empty, untouched tab
        if self.active_is_blank() {
            let ix = self.active;
            self.tabs[ix] = Tab::new(req, coll);
        } else {
            self.tabs.push(Tab::new(req, coll));
            self.active = self.tabs.len() - 1;
        }
        self.load_editors(window, cx);
    }

    /// Whether closing the tab would lose something written.
    pub fn tab_needs_save(t: &Tab) -> bool {
        t.dirty && (t.coll.is_some() || !t.req.url.trim().is_empty())
    }

    /// Closes without asking. The tab goes to the closed list.
    /// The active tab is empty and untouched: it can be replaced.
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
        // Close the live connection, if any.
        t.ws_tx = None;
        let empty = t.coll.is_none() && t.req.url.trim().is_empty() && !t.dirty;
        if !empty {
            self.closed_tabs.push((t.req, t.coll, t.dirty));
            if self.closed_tabs.len() > 20 {
                self.closed_tabs.remove(0);
            }
        }
    }

    /// Closes several tabs at once, without asking.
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
            window.toast(t!("There are no closed tabs to reopen."), cx);
            return;
        };
        // If it comes from a collection and is still open, just show it.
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
        req.name = t!("{name} (copy)", name = t.title());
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

    /// Opens the first request that matches the sidebar search.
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

    // ---------- request editing ----------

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

    /// The HTTP client for a request of collection `coll`: with the cookie
    /// jar unless that collection turned cookies off.
    pub fn client_for(&self, coll: Option<Uuid>) -> HttpClient {
        let keep = coll.and_then(|c| self.ws.collection(c)).map_or(true, |c| c.keep_cookies);
        self.client.cookies_if(keep)
    }

    pub(crate) fn effective_auth(&self, req: &Request, coll: Option<Uuid>) -> Auth {
        match &req.auth {
            Auth::Inherit => coll
                .and_then(|c| self.ws.collection(c))
                .map(|c| c.parent_auth(req.id))
                .unwrap_or(Auth::None),
            a => a.clone(),
        }
    }

    /// Puts the URL text into the tab and keeps the query parameters and
    /// path variables in step with it.
    pub fn apply_url_text(&mut self, v: String, window: &mut Window, cx: &mut Context<Self>) {
        let tab = self.tab_mut();
        tab.req.url = v;
        tab.req.sync_params_from_url();
        let names_changed = tab.req.sync_path_vars_from_url();
        tab.dirty = true;
        let p = tab.req.params.clone();
        let pv = tab.req.path_vars.clone();
        self.params.update(cx, |e, cx| e.set_rows(&p, window, cx));
        if names_changed {
            self.path_vars.update(cx, |e, cx| e.set_rows(&pv, window, cx));
        }
        cx.notify();
    }

    /// Variables for a request of `coll`. When it is the active tab's
    /// collection, the variables of that request's folders count too.
    pub fn scope(&self, coll: Option<Uuid>) -> VarScope {
        VarScope::for_item(&self.ws, coll, self.tab_item(coll))
    }

    /// The active tab's request id, when it belongs to `coll`.
    pub fn tab_item(&self, coll: Option<Uuid>) -> Option<Uuid> {
        let t = self.tab();
        (coll.is_some() && coll == t.coll).then_some(t.req.id)
    }

    // ---------- sending ----------

    /// Sends, but first asks for the variables that have no value.
    pub fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let t = self.tab();
        if self.ws.settings.warn_missing_vars && !t.sending && !t.ws_open() {
            if !self.missing_before_send(cx).is_empty() {
                self.open_missing_vars(true, window, cx);
                return;
            }
        }
        self.send_now(window, cx);
    }

    pub fn send_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.tab().req.kind {
            RequestKind::WebSocket | RequestKind::SocketIo | RequestKind::Mqtt => {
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
            window.toast(t!("Type a URL before sending."), cx);
            return;
        }
        let (req, coll, uid) = {
            let t = self.tab();
            (t.req.clone(), t.coll, t.uid)
        };
        let auth = self.effective_auth(&req, coll);
        let parents = self.parent_scripts(&req, coll);
        let mut vars = script::VarSnapshot::for_item(&self.ws, coll, req.id);
        let client = self.client_for(coll);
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

    /// Scripts of the collection and of the folders above the request,
    /// only if it is saved in that collection.
    pub fn parent_scripts(&self, req: &Request, coll: Option<Uuid>) -> Vec<(String, reqster_core::Scripts)> {
        coll.and_then(|c| self.ws.collection(c))
            .map(|c| c.parent_scripts(req.id))
            .unwrap_or_default()
    }

    /// Saves the variables changed by the scripts (environment, collection and globals).
    pub fn save_script_changes(&mut self, coll: Option<Uuid>, changes: &[script::VarChange]) {
        if !changes.is_empty() && script::apply_to_workspace(&mut self.ws, coll, changes) > 0 {
            self.persist();
        }
    }

    pub fn set_script_section(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.script_section = ix;
        cx.notify();
    }

    /// Appends a code snippet to the end of the script being viewed.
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

    /// Saves the dialog's scripts in the collection or one of its folders.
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

    /// Creates an empty folder at the end of the collection and returns its id.
    pub fn new_folder(&mut self, cid: Uuid, name: String, cx: &mut Context<Self>) -> Option<Uuid> {
        let name = if name.trim().is_empty() { t!("New folder").to_string() } else { name.trim().to_string() };
        let folder = Folder::new(name);
        let id = folder.id;
        let c = self.ws.collection_mut(cid)?;
        c.items.push(Item::Folder(folder));
        self.expanded.insert(cid);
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

    /// Adds a new request inside a folder and opens it.
    pub fn add_request_to_folder(&mut self, cid: Uuid, fid: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let req = Request::default();
        if let Some(Item::Folder(f)) = self.ws.collection_mut(cid).and_then(|c| c.find_mut(fid)) {
            f.items.push(Item::Request(req.clone()));
        } else {
            return;
        }
        self.expanded.insert(cid);
        self.expanded.insert(fid);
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
        window.toast(t!("cURL command copied."), cx);
    }

    /// Code that repeats the active tab's request.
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
        window.toast(t!("{lang} code copied.", lang = self.code_lang.label()), cx);
    }

    /// Saves the generated code to a file with the language's extension.
    pub fn save_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let lang = self.code_lang;
        let code = self.generated_code(lang);
        let file = if lang == codegen::Lang::JavaHttpClient {
            // Java wants the file named after the public class.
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
            format!("{}.{}", if base.is_empty() { "request" } else { base }, lang.extension())
        };
        crate::file_dialog::save(file, window, cx, move |_, path, window, cx| {
            match std::fs::write(&path, code) {
                Ok(_) => window.toast(t!("Code saved to {path}", path = path.display()), cx),
                Err(e) => window.toast(t!("Could not save: {e}", e = e), cx),
            }
        });
    }

    /// Switches between the formatted, colored response and the raw one.
    /// The choice is remembered for the next responses.
    pub fn set_pretty_response(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.ws.settings.pretty_response == on {
            return;
        }
        self.ws.settings.pretty_response = on;
        self.persist();
        self.show_response(window, cx);
        cx.notify();
    }

    /// Puts the response beside the request or below it. It is remembered.
    pub fn toggle_response_beside(&mut self, cx: &mut Context<Self>) {
        self.ws.settings.response_beside = !self.ws.settings.response_beside;
        self.persist();
        cx.notify();
    }

    pub fn copy_response(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(RespState::Ok(r)) = &self.tab().response {
            let text = if self.resp_hex || r.is_binary() {
                reqster_core::binary::hex_dump(&r.body, reqster_core::binary::HEX_LIMIT).0
            } else if self.ws.settings.pretty_response {
                r.pretty_body()
            } else {
                r.body_text()
            };
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            window.toast(t!("Response copied."), cx);
        }
    }

    /// Picks the file sent as the binary body.
    pub fn pick_binary_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        crate::file_dialog::open(rfd::AsyncFileDialog::new(), window, cx, |this, path, window, cx| {
            let path = path.display().to_string();
            this.binary.update(cx, |s, cx| s.set_value(path.clone(), window, cx));
            let tab = this.tab_mut();
            tab.req.body.binary_path = path;
            tab.dirty = true;
            cx.notify();
        });
    }

    pub fn save_response_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(RespState::Ok(r)) = &self.tab().response else { return };
        let body = r.body.clone();
        crate::file_dialog::save(self.response_file_name(), window, cx, move |_, path, window, cx| {
            match std::fs::write(&path, body) {
                Ok(_) => window.toast(t!("Saved to {path}", path = path.display()), cx),
                Err(e) => window.toast(t!("Could not save: {e}", e = e), cx),
            }
        });
    }

    // ---------- collections ----------

    /// Saves the active tab in its collection. Returns false if it has none.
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
        window.toast(t!("Request saved."), cx);
        cx.notify();
        true
    }

    pub fn save_into(&mut self, cid: Option<Uuid>, name: String, new_coll: String, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let cid = match cid {
            Some(c) => c,
            None => {
                let n = if new_coll.trim().is_empty() { t!("My collection").to_string() } else { new_coll.trim().to_string() };
                let c = Collection::new(n);
                let id = c.id;
                self.ws.collections.push(c);
                id
            }
        };
        let mut req = self.tab().req.clone();
        // If it comes from another collection or from history, it is a new copy.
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
        let n = if name.trim().is_empty() { t!("New collection").into() } else { name.trim().to_string() };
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
        self.expanded.insert(cid);
        self.persist();
        self.open_request(req, Some(cid), window, cx);
    }

    // ---------- delete and undo ----------

    /// Ids of every request inside an item.
    fn request_ids(it: &Item, out: &mut Vec<Uuid>) {
        match it {
            Item::Request(r) => out.push(r.id),
            Item::Folder(f) => f.items.iter().for_each(|i| Self::request_ids(i, out)),
        }
    }

    /// Detaches the tabs of those requests and returns which they were.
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
        let msg = t!("Collection '{name}' deleted.", name = coll.name);
        self.trash = Some((Trashed::Collection { coll, pos }, tabs));
        self.persist();
        self.notify_deleted(msg, window, cx);
        cx.notify();
    }

    /// Deletes a request or folder with everything in it. Open tabs stay
    /// as detached requests, without losing what was written.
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
            Item::Request(r) => t!("Request '{name}' deleted.", name = r.name),
            Item::Folder(f) => match ids.len() {
                0 => t!("Folder '{name}' deleted.", name = f.name),
                1 => t!("Folder '{name}' deleted, with 1 request.", name = f.name),
                n => t!("Folder '{name}' deleted, with {n} requests.", name = f.name, n = n),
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
                crate::ui::btn("undo-delete")
                    .label(t!("Undo"))
                    .on_click(cx.listener(move |note, _, w, cx| {
                        let _ = view.update(cx, |this, cx| this.undo_delete(w, cx));
                        note.dismiss(w, cx);
                    }))
            })
            .autohide(true);
        window.toast(note, cx);
    }

    /// Puts back the last deleted thing, in the same place.
    pub fn undo_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((what, tabs)) = self.trash.take() else { return };
        let name = match &what {
            Trashed::Collection { coll, .. } => t!("Collection '{name}' is back.", name = coll.name),
            Trashed::Item { item: Item::Folder(f), .. } => t!("Folder '{name}' is back.", name = f.name),
            Trashed::Item { item, .. } => t!("'{name}' is back.", name = item.name()),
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
                    window.toast(t!("The collection no longer exists; it could not be undone."), cx);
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
        window.toast(name, cx);
        cx.notify();
    }

    pub fn duplicate_item(&mut self, cid: Uuid, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let Some(c) = self.ws.collection_mut(cid) else { return };
        let Some(Item::Request(r)) = c.find(id).cloned() else { return };
        let mut copy = r.clone();
        copy.id = Uuid::new_v4();
        copy.name = t!("{name} (copy)", name = r.name);
        c.insert_after(id, Item::Request(copy.clone()));
        self.persist();
        self.open_request(copy, Some(cid), window, cx);
    }

    /// Copies a saved request as cURL, without opening it.
    pub fn copy_curl_of(&mut self, cid: Uuid, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Item::Request(req)) = self.ws.collection(cid).and_then(|c| c.find(id)).cloned() else { return };
        let auth = self.effective_auth(&req, Some(cid));
        let s = curl::to_curl(&req, &auth, &self.scope(Some(cid)));
        cx.write_to_clipboard(ClipboardItem::new_string(s));
        window.toast(t!("cURL command copied."), cx);
    }

    /// Renames a saved request and its open tabs.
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

    /// Moves a request or folder to another folder (or to a collection's root).
    pub fn move_item(&mut self, cid: Uuid, id: Uuid, to_coll: Uuid, to_folder: Option<Uuid>, window: &mut Window, cx: &mut Context<Self>) {
        // A folder cannot go inside itself.
        if let Some(dest) = to_folder {
            if dest == id {
                return;
            }
            if cid == to_coll {
                if let Some(Item::Folder(f)) = self.ws.collection(cid).and_then(|c| c.find(id)) {
                    let inner = Collection { items: f.items.clone(), ..Collection::new("") };
                    if inner.find(dest).is_some() {
                        window.toast(t!("A folder cannot go inside itself."), cx);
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
        self.expanded.insert(to_coll);
        if let Some(f) = to_folder {
            self.expanded.insert(f);
        }
        self.persist();
        let dest = match to_folder {
            Some(f) => self.ws.collection(to_coll).and_then(|c| c.find(f)).map(|i| i.name().to_string()),
            None => self.ws.collection(to_coll).map(|c| c.name.clone()),
        }
        .unwrap_or_default();
        window.toast(t!("'{name}' moved to '{dest}'.", name = name, dest = dest), cx);
        cx.notify();
    }

    /// Formats the active tab's body: JSON, XML or HTML.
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
            RawLang::Json => reqster_core::formatting::pretty_json(&target),
            RawLang::Xml => reqster_core::formatting::pretty_markup(&target, true),
            RawLang::Html => reqster_core::formatting::pretty_markup(&target, false),
            _ => return,
        };
        match result {
            Ok(pretty) => {
                if pretty == target {
                    window.toast(t!("The {lang} is already formatted.", lang = lang.label()), cx);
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
            Err(e) => window.toast(e, cx),
        }
    }


    pub fn export_collection(&mut self, cid: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let Some(c) = self.ws.collection(cid) else { return };
        let json = interchange::export_collection(c);
        let file = format!("{}.collection.json", c.name);
        crate::file_dialog::save(file, window, cx, move |_, path, window, cx| {
            match std::fs::write(&path, json) {
                Ok(_) => window.toast(t!("Exported to {path}", path = path.display()), cx),
                Err(e) => window.toast(t!("Could not export: {e}", e = e), cx),
            }
        });
    }

    /// Replaces the active tab's request with the one from a cURL command
    /// pasted in the URL bar. Keeps the tab's name, description and scripts,
    /// and offers undo. Returns false if the text could not be read as cURL.
    pub fn apply_pasted_curl(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.tab().ws_open() {
            return false;
        }
        // A one-line field removes line breaks on paste, including those
        // inside the body. If the clipboard holds the same command, it is
        // read from there to keep the body as it was.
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
            parts.push(match parsed.headers.len() {
                1 => t!("1 header").to_string(),
                n => t!("{n} headers", n = n),
            });
        }
        if parsed.body.mode != BodyMode::None {
            parts.push(t!("the body").to_string());
        }
        if !matches!(parsed.auth, Auth::Inherit | Auth::None) {
            parts.push(t!("the authorization").to_string());
        }
        let msg = match parts.len() {
            0 => t!("cURL converted: {method} {url}.", method = parsed.method.as_str(), url = parsed.url),
            1 => t!("cURL converted: {method} with {part}.", method = parsed.method.as_str(), part = parts[0]),
            n => t!(
                "cURL converted: {method} with {parts} and {last}.",
                method = parsed.method.as_str(),
                parts = parts[..n - 1].join(", "),
                last = parts[n - 1]
            ),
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
                crate::ui::btn("undo-curl")
                    .label(t!("Undo"))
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
        window.toast(note, cx);
        cx.notify();
        true
    }

    // ---------- import ----------

    pub fn import_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) -> Result<(), String> {
        let t = text.trim();
        if t.is_empty() {
            return Err(t!("There is nothing to import.").into());
        }
        if t.starts_with("curl") {
            let req = curl::from_curl(t).map_err(|e| e.to_string())?;
            self.open_request(req, None, window, cx);
            window.toast(t!("cURL imported into a new tab."), cx);
            return Ok(());
        }
        match interchange::import(t).map_err(|e| e.to_string())? {
            interchange::Imported::Collection(c) => {
                let msg = t!("Collection '{name}' imported with {n} requests.", name = c.name, n = c.requests().len());
                self.ws.collections.push(c);
                self.side_section = 0;
                window.toast(msg, cx);
            }
            interchange::Imported::Environment(e) => {
                let msg = t!("Environment '{name}' imported.", name = e.name);
                self.ws.environments.push(e);
                self.side_section = 1;
                window.toast(msg, cx);
            }
        }
        self.persist();
        cx.notify();
        Ok(())
    }

    /// Picks a file and imports it directly, without going through the text
    /// box (a large spec would make it slow).
    pub fn pick_import_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dialog = rfd::AsyncFileDialog::new()
            .add_filter(t!("Collection, environment or OpenAPI"), &["json", "yaml", "yml"])
            .add_filter(t!("All files"), &["*"]);
        crate::file_dialog::open(dialog, window, cx, |this, path, window, cx| match std::fs::read_to_string(&path) {
            Ok(text) => match this.import_text(&text, window, cx) {
                Ok(()) => window.close_dialog(cx),
                Err(e) => window.toast(t!("Could not import: {e}", e = e), cx),
            },
            Err(e) => window.toast(t!("Could not read the file: {e}", e = e), cx),
        });
    }

    // ---------- environments ----------

    /// Copies an environment with all its variables, named "… (copy)".
    pub fn duplicate_env(&mut self, id: Uuid, cx: &mut Context<Self>) {
        let Some(src) = self.ws.environments.iter().find(|e| e.id == id) else { return };
        let mut copy = Environment::new(t!("{name} (copy)", name = src.name));
        copy.variables = src.variables.clone();
        let pos = self.ws.environments.iter().position(|e| e.id == id).map(|p| p + 1).unwrap_or(self.ws.environments.len());
        self.ws.environments.insert(pos, copy);
        self.persist();
        cx.notify();
    }

    pub fn export_env(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let Some(e) = self.ws.environments.iter().find(|e| e.id == id) else { return };
        let json = interchange::export_environment(e);
        let file = format!("{}.environment.json", e.name);
        crate::file_dialog::save(file, window, cx, move |_, path, window, cx| {
            match std::fs::write(&path, json) {
                Ok(_) => window.toast(t!("Environment exported to {path}", path = path.display()), cx),
                Err(e) => window.toast(t!("Could not export: {e}", e = e), cx),
            }
        });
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

    // ---------- new version ----------

    /// Checks the latest release. On start (`manual` false) it waits a few
    /// seconds and says nothing if it fails or is already up to date.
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
                    Ok(Some(r)) if reqster_core::update_check::is_newer(current, &r.version) => {
                        window.toast(
                            t!("Reqster {new} is available. You have {current}.", new = r.version, current = current),
                            cx,
                        );
                        this.update = Some(r);
                    }
                    Ok(_) if manual => {
                        window.toast(t!("You have the latest version ({current}).", current = current), cx)
                    }
                    Err(e) if manual => {
                        window.toast(t!("Could not check for a new version: {e}", e = e), cx)
                    }
                    _ => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    // ---------- run collection ----------

    /// Runs the collection `rounds` times, or once per row of `data`.
    /// Scripts chain variables between requests and rounds.
    pub fn run_collection(
        &mut self,
        cid: Uuid,
        rounds: usize,
        data: Vec<Vec<(String, String)>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(c) = self.ws.collection(cid) else { return };
        let jobs: Vec<(String, Request, Auth, Vec<(String, reqster_core::Scripts)>, Vec<KeyValue>)> = c
            .requests()
            .into_iter()
            .map(|(name, r)| (name, r.clone(), c.effective_auth(r.id), c.parent_scripts(r.id), c.folder_variables(r.id)))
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
        let client = self.client_for(Some(cid));
        let settings = self.ws.settings.clone();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<RunRow>();
        self.rt.spawn(async move {
            for i in 0..rounds {
                vars.data = data.get(i).cloned().unwrap_or_default();
                vars.locals.clear();
                for (name, req, auth, parents, folders) in &jobs {
                    vars.folders = folders.clone();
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
                        RequestKind::WebSocket | RequestKind::Sse | RequestKind::SocketIo | RequestKind::Mqtt => RunRow { skipped: true, ..base },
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
                            failures.extend(ex.script_errors().map(|(src, e)| t!("script error in the {src}: {e}", src = src, e = e)));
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

}

/// Text of the gRPC response: one message as is, several as a JSON array.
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
    KeyValue { enabled: f.enabled, key: f.key.clone(), value, description: String::new(), secret: false, sealed: String::new() }
}
