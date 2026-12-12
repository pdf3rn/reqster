//! Espacios de trabajo y su sincronización con Git: cambiar de espacio,
//! crearlos, renombrarlos y borrarlos, y el diálogo para conectar un repo.

use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, Sizable as _, WindowExt as _,
    button::ButtonVariants as _,
    checkbox::Checkbox,
    h_flex,
    input::Input,
    menu::{DropdownMenu as _, PopupMenuItem},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use reqster_core::espacios::{self, GitSync};
use reqster_core::gitsync::{self, Contenido, Preferir, SyncError};
use reqster_core::{Request, store};
use uuid::Uuid;

use crate::app::*;
use crate::ui::{act, field_label};

type Cx<'a> = Context<'a, Reqster>;

/// Cada cuánto se mira si hay que sincronizar.
const TICK: Duration = Duration::from_secs(2);
/// Espera después del último cambio antes de subirlo.
const QUIET: Duration = Duration::from_secs(3);
/// Cada cuánto se traen los cambios del repo aunque no haya nada propio.
const PERIODIC: Duration = Duration::from_secs(120);
/// Tras un error, cuánto esperar para reintentar solo.
const RETRY: Duration = Duration::from_secs(60);

/// Estado de la sincronización del espacio activo.
#[derive(Default)]
pub struct SyncUi {
    pub running: bool,
    /// Pedir otra vuelta al terminar la actual.
    pub again: bool,
    /// Lo que quedó en el repo la última vez (para saber si hay algo nuevo).
    pub synced: Option<Contenido>,
    pub last_try: Option<Instant>,
    /// Los cambios propios chocan con los del repo: no se reintenta solo.
    pub conflict: bool,
}

#[derive(Clone, Copy)]
pub enum SpaceDialog {
    New,
    Rename(Uuid),
}

impl Reqster {
    /// Arranca el reloj que sincroniza solo. Se llama una vez al abrir.
    pub fn start_sync_ticker(&mut self, window: &mut Window, cx: &mut Cx) {
        cx.spawn_in(window, async move |this, cx| loop {
            cx.background_executor().timer(TICK).await;
            if this.update_in(cx, |this, window, cx| this.sync_tick(window, cx)).is_err() {
                break;
            }
        })
        .detach();
    }

    fn sync_tick(&mut self, window: &mut Window, cx: &mut Cx) {
        let Some(git) = self.espacios.active().git.clone() else { return };
        if !git.auto || git.remote.trim().is_empty() || self.sync.running || self.sync.conflict {
            return;
        }
        let since_try = self.sync.last_try.map(|t| t.elapsed());
        if git.last_error.is_some() && since_try.is_some_and(|d| d < RETRY) {
            return;
        }
        let dirty = match &self.sync.synced {
            Some(s) => s.collections != self.ws.collections || s.environments != self.ws.environments || s.globals != self.ws.globals,
            None => true,
        };
        let due = (dirty && self.changed_at.get().elapsed() >= QUIET) || since_try.is_none_or(|d| d >= PERIODIC);
        if due {
            self.sync_now(Preferir::Mezclar, false, window, cx);
        }
    }

    /// Sincroniza el espacio activo. `loud` muestra un aviso al terminar.
    pub fn sync_now(&mut self, preferir: Preferir, loud: bool, window: &mut Window, cx: &mut Cx) {
        let space = self.espacios.active().clone();
        let Some(cfg) = space.git.clone().filter(|g| !g.remote.trim().is_empty()) else {
            if loud {
                window.push_notification("Este espacio no está conectado a un repo.", cx);
            }
            return;
        };
        if self.sync.running {
            self.sync.again = true;
            return;
        }
        self.sync.running = true;
        self.sync.last_try = Some(Instant::now());
        let antes = Contenido::from_workspace(&self.ws);
        let snapshot = antes.clone();
        let dir = space.repo_dir();
        let name = space.name.clone();
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.rt.spawn_blocking(move || {
            let _ = tx.send(gitsync::sync(&dir, &cfg, &snapshot, preferir, &name));
        });
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let res = rx.await.unwrap_or_else(|_| Err(SyncError::Otro("La sincronización se interrumpió.".into())));
            let _ = this.update_in(cx, |this, window, cx| this.finish_sync(space.id, antes, res, loud, window, cx));
        })
        .detach();
    }

    fn finish_sync(
        &mut self,
        space: Uuid,
        antes: Contenido,
        res: Result<gitsync::Resultado, SyncError>,
        loud: bool,
        window: &mut Window,
        cx: &mut Cx,
    ) {
        self.sync.running = false;
        // Cambiar de espacio espera a que termine, así que esto no debería pasar.
        if self.espacios.active == space {
            match res {
                Ok(r) => {
                    let actual = Contenido::from_workspace(&self.ws);
                    let junto = gitsync::aplicar(&actual, &antes, &r.contenido);
                    if junto != actual {
                        self.ws.collections = junto.collections;
                        self.forget_palette_index();
                        self.ws.environments = junto.environments;
                        self.ws.globals = junto.globals;
                        if self.ws.active_environment.is_some_and(|id| !self.ws.environments.iter().any(|e| e.id == id)) {
                            self.ws.active_environment = None;
                        }
                        // Guardar sin marcarlo como cambio propio.
                        if self.ws_writable {
                            let _ = store::save(&self.ws_path, &self.ws);
                        }
                    }
                    self.sync.synced = Some(r.contenido);
                    self.sync.conflict = false;
                    if let Some(g) = self.espacios.get_mut(space).and_then(|e| e.git.as_mut()) {
                        g.base = Some(r.head);
                        g.last_sync = Some(chrono::Local::now());
                        g.last_error = None;
                    }
                    if loud {
                        let msg = match (r.subido, r.recibido) {
                            (true, true) => "Listo: subí tus cambios y traje los del repo.",
                            (true, false) => "Listo: tus cambios ya están en el repo.",
                            (false, true) => "Listo: traje los cambios del repo.",
                            (false, false) => "Todo al día: no había nada nuevo.",
                        };
                        window.push_notification(msg, cx);
                    }
                }
                Err(e) => {
                    self.sync.conflict = matches!(e, SyncError::Choque(_));
                    let text = e.to_string();
                    if let Some(g) = self.espacios.get_mut(space).and_then(|e| e.git.as_mut()) {
                        g.last_error = Some(text.clone());
                    }
                    if loud || self.sync.conflict {
                        window.push_notification(format!("No se pudo sincronizar. {text}"), cx);
                    }
                }
            }
            let _ = espacios::save_index(&self.espacios);
        }
        if std::mem::take(&mut self.sync.again) && !self.sync.conflict {
            self.sync_now(Preferir::Mezclar, false, window, cx);
        }
        cx.notify();
    }

    // ------------------------------------------------------------ espacios

    pub fn switch_space(&mut self, id: Uuid, window: &mut Window, cx: &mut Cx) {
        if self.espacios.active == id || self.espacios.get(id).is_none() {
            return;
        }
        if self.sync.running {
            window.push_notification("Esperá a que termine la sincronización para cambiar de espacio.", cx);
            return;
        }
        self.persist();
        let settings = self.ws.settings.clone();
        self.espacios.active = id;
        let _ = espacios::save_index(&self.espacios);
        self.ws_path = self.espacios.active().workspace_file();
        let loaded = store::load_or_recover(&self.ws_path);
        self.ws = loaded.workspace;
        self.forget_palette_index();
        self.ws_writable = loaded.writable;
        // Los ajustes valen para todos los espacios.
        self.ws.settings = settings;
        self.tabs = vec![Tab::new(Request::default(), None)];
        self.active = 0;
        self.closed_tabs.clear();
        self.trash = None;
        self.collapsed.clear();
        self.sync = SyncUi::default();
        self.persist();
        self.load_editors(window, cx);
        if let Some(n) = loaded.notice {
            window.push_notification(n, cx);
        }
        cx.notify();
    }

    pub fn open_space_dialog(&mut self, kind: SpaceDialog, window: &mut Window, cx: &mut Cx) {
        let (title, current) = match kind {
            SpaceDialog::New => ("Nuevo espacio de trabajo", String::new()),
            SpaceDialog::Rename(id) => (
                "Renombrar espacio",
                self.espacios.get(id).map(|e| e.name.clone()).unwrap_or_default(),
            ),
        };
        self.dlg_name.update(cx, |s, cx| {
            s.set_value(current, window, cx);
            s.focus(window, cx);
        });
        let name = self.dlg_name.clone();
        let accept: EnterAction = Rc::new(move |this: &mut Reqster, window: &mut Window, cx: &mut Context<Reqster>| {
            let n = this.dlg_name.read(cx).value().trim().to_string();
            if n.is_empty() {
                window.push_notification("Escribí un nombre.", cx);
                return false;
            }
            match kind {
                SpaceDialog::New => {
                    let id = this.espacios.add(&n);
                    let _ = espacios::save_index(&this.espacios);
                    this.switch_space(id, window, cx);
                }
                SpaceDialog::Rename(id) => {
                    if let Some(e) = this.espacios.get_mut(id) {
                        e.name = n;
                    }
                    let _ = espacios::save_index(&this.espacios);
                    cx.notify();
                }
            }
            true
        });
        self.dlg_enter = Some(accept.clone());
        let view = cx.entity().downgrade();
        window.open_dialog(cx, move |d, _, cx| {
            let f = accept.clone();
            d.title(title)
                .w(px(420.))
                .child(
                    v_flex()
                        .gap_1()
                        .child(field_label("Nombre", cx))
                        .child(Input::new(&name))
                        .when(matches!(kind, SpaceDialog::New), |el| {
                            el.child(
                                div()
                                    .pt_1()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("Empieza vacío, con sus propias colecciones, entornos e historial."),
                            )
                        }),
                )
                .footer(crate::ui::footer(&view, "Aceptar", move |this, w, cx| f(this, w, cx)))
        });
    }

    pub fn ask_delete_space(&mut self, id: Uuid, window: &mut Window, cx: &mut Cx) {
        let Some(e) = self.espacios.get(id).cloned() else { return };
        if e.is_personal() {
            return;
        }
        crate::ui_help::confirm_danger(
            cx.entity().downgrade(),
            window,
            cx,
            format!("¿Eliminar el espacio «{}»?", e.name),
            "Se borran sus colecciones, entornos e historial de este equipo. Si está conectado a un repo, lo que ya se subió sigue ahí.".into(),
            "Eliminar",
            move |this, w, cx| this.delete_space(id, w, cx),
        );
    }

    fn delete_space(&mut self, id: Uuid, window: &mut Window, cx: &mut Cx) {
        if self.espacios.active == id {
            if self.sync.running {
                window.push_notification("Esperá a que termine la sincronización.", cx);
                return;
            }
            let personal = self.espacios.spaces.iter().find(|e| e.is_personal()).map(|e| e.id);
            if let Some(p) = personal {
                self.switch_space(p, window, cx);
            }
        }
        match self.espacios.remove(id) {
            Ok(_) => {
                let _ = espacios::save_index(&self.espacios);
                window.push_notification("Espacio eliminado.", cx);
            }
            Err(e) => window.push_notification(format!("No se pudo borrar la carpeta del espacio: {e}"), cx),
        }
        cx.notify();
    }

    // ----------------------------------------------------------------- git

    pub fn open_git_dialog(&mut self, window: &mut Window, cx: &mut Cx) {
        let g = self.espacios.active().git.clone().unwrap_or_default();
        self.dlg_name.update(cx, |s, cx| {
            s.set_value(g.remote.clone(), window, cx);
            s.focus(window, cx);
        });
        self.dlg_name2.update(cx, |s, cx| s.set_value(g.branch.clone(), window, cx));
        self.dlg_flag_a = g.auto;
        self.dlg_enter = None;
        let view = cx.entity().downgrade();
        let (remote, branch) = (self.dlg_name.clone(), self.dlg_name2.clone());
        window.open_dialog(cx, move |d, _, cx| {
            let Some(this) = view.upgrade() else { return d };
            let (space, connected, auto, running, conflict) = {
                let t = this.read(cx);
                let e = t.espacios.active();
                (e.clone(), e.git.as_ref().is_some_and(|g| !g.remote.is_empty()), t.dlg_flag_a, t.sync.running, t.sync.conflict)
            };
            let muted = cx.theme().muted_foreground;
            let status: Option<(Hsla, String)> = space.git.as_ref().and_then(|g| {
                if running {
                    Some((muted, "Sincronizando…".into()))
                } else if let Some(err) = &g.last_error {
                    Some((cx.theme().danger, err.clone()))
                } else {
                    g.last_sync.map(|t| (muted, format!("Última sincronización: {}", t.format("%d/%m %H:%M"))))
                }
            });
            let mut body = v_flex()
                .gap_2()
                .child(
                    div()
                        .text_sm()
                        .child(format!("Guarda las colecciones, entornos y variables globales de «{}» en un repo, y trae lo que suban otros.", space.name)),
                )
                .child(field_label("Dirección del repo (https, ssh o una carpeta)", cx))
                .child(Input::new(&remote))
                .child(field_label("Rama", cx))
                .child(Input::new(&branch))
                .child(
                    Checkbox::new("git-auto")
                        .cursor_pointer()
                        .label("Sincronizar solo, al guardar cambios y cada dos minutos")
                        .checked(auto)
                        .on_click({
                            let v = view.clone();
                            move |on: &bool, _, cx| {
                                let on = *on;
                                let _ = v.update(cx, |this, cx| {
                                    this.dlg_flag_a = on;
                                    cx.notify();
                                });
                            }
                        }),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child("Usa las credenciales de git de este equipo (clave SSH o gestor de credenciales). Los valores de las variables secretas no se suben."),
                );
            if let Some((color, text)) = status {
                body = body.child(div().pt_1().text_xs().text_color(color).child(text));
            }
            if conflict {
                body = body.child(
                    h_flex()
                        .gap_2()
                        .pt_1()
                        .child(
                            crate::ui::boton("git-mine")
                                .label("Quedarme con lo mío")
                                .small()
                                .outline()
                                .disabled(running)
                                .on_click(act(&view, |this, w, cx| {
                                    w.close_dialog(cx);
                                    this.sync_now(Preferir::Local, true, w, cx);
                                })),
                        )
                        .child(
                            crate::ui::boton("git-theirs")
                                .label("Traer lo del repo")
                                .small()
                                .outline()
                                .disabled(running)
                                .on_click(act(&view, |this, w, cx| {
                                    w.close_dialog(cx);
                                    let id = this.espacios.active;
                                    crate::ui_help::confirm_danger(
                                        cx.entity().downgrade(),
                                        w,
                                        cx,
                                        "¿Traer lo del repo?".into(),
                                        "Se descartan los cambios de este espacio que todavía no se subieron.".into(),
                                        "Traer",
                                        move |this, w, cx| {
                                            if this.espacios.active == id {
                                                this.sync_now(Preferir::Remoto, true, w, cx);
                                            }
                                        },
                                    );
                                })),
                        ),
                );
            }
            let footer = h_flex()
                .gap_2()
                .w_full()
                .when(connected, |el| {
                    el.child(
                        crate::ui::boton("git-off")
                            .icon(Lucide::Unlink)
                            .label("Desconectar")
                            .ghost()
                            .disabled(running)
                            .on_click(act(&view, |this, w, cx| {
                                this.disconnect_git(w, cx);
                                w.close_dialog(cx);
                            })),
                    )
                })
                .child(div().flex_1())
                .child(crate::ui::boton("dlg-cancel").label("Cerrar").on_click(|_, w, cx| w.close_dialog(cx)))
                .child(
                    crate::ui::boton("git-save")
                        .icon(Lucide::RefreshCw)
                        .label("Guardar y sincronizar")
                        .primary()
                        .disabled(running)
                        .on_click(act(&view, |this, w, cx| {
                            if this.save_git_config(w, cx) {
                                w.close_dialog(cx);
                            }
                        })),
                );
            d.title("Sincronizar con Git").w(px(520.)).child(body).footer(footer)
        });
    }

    fn save_git_config(&mut self, window: &mut Window, cx: &mut Cx) -> bool {
        let remote = self.dlg_name.read(cx).value().trim().to_string();
        let mut branch = self.dlg_name2.read(cx).value().trim().to_string();
        if remote.is_empty() {
            window.push_notification("Escribí la dirección del repo.", cx);
            return false;
        }
        if branch.is_empty() {
            branch = "main".into();
        }
        if branch.contains(char::is_whitespace) || branch.starts_with('-') || branch.contains("..") {
            window.push_notification("Ese nombre de rama no es válido.", cx);
            return false;
        }
        let auto = self.dlg_flag_a;
        let id = self.espacios.active;
        if let Some(e) = self.espacios.get_mut(id) {
            let mut g = e.git.clone().unwrap_or_default();
            if g.remote != remote || g.branch != branch {
                // Otro repo u otra rama: se empieza de cero con lo de ahí.
                g = GitSync { remote, branch, ..Default::default() };
                self.sync = SyncUi::default();
            }
            g.auto = auto;
            e.git = Some(g);
        }
        let _ = espacios::save_index(&self.espacios);
        self.sync_now(Preferir::Mezclar, true, window, cx);
        true
    }

    fn disconnect_git(&mut self, window: &mut Window, cx: &mut Cx) {
        let id = self.espacios.active;
        if let Some(e) = self.espacios.get_mut(id) {
            e.git = None;
            let repo = e.repo_dir();
            if repo.ends_with("repo-git") && repo.exists() {
                let _ = std::fs::remove_dir_all(&repo);
            }
        }
        self.sync = SyncUi::default();
        let _ = espacios::save_index(&self.espacios);
        window.push_notification("El espacio ya no se sincroniza. Lo que está en el repo no se tocó.", cx);
        cx.notify();
    }

    // ------------------------------------------------------------- barra

    /// Selector de espacio y estado de la sincronización, junto al logo.
    pub fn render_space_switcher(&mut self, cx: &mut Cx) -> impl IntoElement {
        let view = cx.entity().downgrade();
        let active = self.espacios.active().clone();
        let spaces: Vec<(Uuid, String, bool)> =
            self.espacios.spaces.iter().map(|e| (e.id, e.name.clone(), e.git.is_some())).collect();
        let active_id = active.id;
        let personal = active.is_personal();
        let git = active.git.clone();

        let mut row = h_flex().gap_0p5().child(
            crate::ui::boton("top-space")
                .icon(Lucide::Layers)
                .label(active.name.clone())
                .small()
                .ghost()
                .dropdown_caret(true)
                .tooltip("Espacio de trabajo")
                .dropdown_menu(move |menu, _, _| {
                    let mut menu = menu.label("Espacios de trabajo");
                    for (id, name, synced) in &spaces {
                        let id = *id;
                        let mut item = PopupMenuItem::new(name.clone())
                            .checked(id == active_id)
                            .on_click(act(&view, move |this, w, cx| this.switch_space(id, w, cx)));
                        if *synced {
                            item = item.icon(Lucide::GitBranch);
                        }
                        menu = menu.item(item);
                    }
                    menu.separator()
                        .item(
                            PopupMenuItem::new("Nuevo espacio…")
                                .icon(IconName::Plus)
                                .on_click(act(&view, |this, w, cx| this.open_space_dialog(SpaceDialog::New, w, cx))),
                        )
                        .item(
                            PopupMenuItem::new("Renombrar…")
                                .icon(Lucide::Pencil)
                                .on_click(act(&view, move |this, w, cx| this.open_space_dialog(SpaceDialog::Rename(active_id), w, cx))),
                        )
                        .item(
                            PopupMenuItem::new("Sincronizar con Git…")
                                .icon(Lucide::GitBranch)
                                .on_click(act(&view, |this, w, cx| this.open_git_dialog(w, cx))),
                        )
                        .separator()
                        .item(
                            PopupMenuItem::new("Eliminar espacio…")
                                .icon(Lucide::Trash)
                                .danger()
                                .disabled(personal)
                                .on_click(act(&view, move |this, w, cx| this.ask_delete_space(active_id, w, cx))),
                        )
                }),
        );

        if let Some(g) = git {
            let (icon, tip): (Lucide, String) = if self.sync.running {
                (Lucide::RefreshCw, "Sincronizando…".into())
            } else if self.sync.conflict {
                (Lucide::CloudOff, "Tus cambios chocan con los del repo. Tocá para resolverlo.".into())
            } else if let Some(err) = &g.last_error {
                (Lucide::CloudOff, format!("No se pudo sincronizar: {err}"))
            } else if let Some(t) = g.last_sync {
                let auto = if g.auto { "" } else { " Sincronización automática apagada." };
                (Lucide::CloudCheck, format!("Sincronizado a las {}. Tocá para sincronizar ahora.{auto}", t.format("%H:%M")))
            } else {
                (Lucide::Cloud, "Todavía no se sincronizó. Tocá para sincronizar ahora.".into())
            };
            let failed = !self.sync.running && (self.sync.conflict || g.last_error.is_some());
            let danger = cx.theme().danger;
            row = row.child(
                crate::ui::boton("top-sync")
                    .icon(gpui_kit::component::Icon::new(icon).when(failed, |i| i.text_color(danger)))
                    .small()
                    .ghost()
                    .loading(self.sync.running)
                    .tooltip(tip)
                    .on_click(cx.listener(move |this, _, w, cx| {
                        if failed {
                            this.open_git_dialog(w, cx);
                        } else {
                            this.sync_now(Preferir::Mezclar, true, w, cx);
                        }
                    })),
            );
        }
        row
    }
}
