//! Saved cookies: the manager dialog (list by site, add, edit, delete) and
//! the switch that turns cookies on or off for a collection.

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{
    button::ButtonVariants as _,
    checkbox::Checkbox,
    h_flex,
    input::{Input, InputEvent, InputState},
    scroll::ScrollableElement as _,
    v_flex, ActiveTheme as _, Disableable as _, IconName, Sizable as _, WindowExt as _,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use reqster_core::cookies::StoredCookie;
use reqster_core::t;
use uuid::Uuid;

use crate::app::Reqster;
use crate::ui::{act, field_label};

type Cx<'a> = Context<'a, Reqster>;

/// State of the cookie manager while it is open.
pub struct CookieForm {
    pub filter: Entity<InputState>,
    pub domain: Entity<InputState>,
    pub path: Entity<InputState>,
    pub name: Entity<InputState>,
    pub value: Entity<InputState>,
    pub secure: bool,
    pub http_only: bool,
    pub subdomains: bool,
    /// The cookie being edited (`Some(None)` while adding a new one).
    pub editing: Option<Option<StoredCookie>>,
    pub error: String,
    _subs: Vec<Subscription>,
}

impl CookieForm {
    fn new(window: &mut Window, cx: &mut Cx) -> Self {
        let mk = |ph: &str, window: &mut Window, cx: &mut Cx| {
            let ph = ph.to_string();
            cx.new(|cx| InputState::new(window, cx).placeholder(ph))
        };
        let filter = mk(t!("Filter by site or name"), window, cx);
        let subs = vec![cx.subscribe(&filter, |_, _, e: &InputEvent, cx| {
            if matches!(e, InputEvent::Change) {
                cx.notify();
            }
        })];
        CookieForm {
            filter,
            domain: mk(t!("api.example.com"), window, cx),
            path: mk("/", window, cx),
            name: mk(t!("Name"), window, cx),
            value: mk(t!("Value"), window, cx),
            secure: false,
            http_only: false,
            subdomains: false,
            editing: None,
            error: String::new(),
            _subs: subs,
        }
    }
}

/// When a cookie expires, in words.
fn expiry(c: &StoredCookie) -> String {
    let Some(at) = c.expires else { return t!("Until deleted").into() };
    match chrono::DateTime::from_timestamp(at, 0) {
        Some(d) => t!("Expires {date}", date = d.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M")),
        None => t!("Until deleted").into(),
    }
}

impl Reqster {
    fn cookie_form(&mut self, window: &mut Window, cx: &mut Cx) -> &mut CookieForm {
        if self.cookie_form.is_none() {
            self.cookie_form = Some(CookieForm::new(window, cx));
        }
        self.cookie_form.as_mut().expect("form")
    }

    /// Turns saving cookies on or off for a collection.
    pub fn toggle_keep_cookies(&mut self, cid: Uuid, window: &mut Window, cx: &mut Cx) {
        let Some(c) = self.ws.collection_mut(cid) else { return };
        c.keep_cookies = !c.keep_cookies;
        let (on, name) = (c.keep_cookies, c.name.clone());
        self.persist();
        let msg = if on {
            t!("'{name}' now saves cookies and sends them on the next requests.", name = name)
        } else {
            t!("'{name}' no longer saves or sends cookies. The ones already saved stay in Cookies.", name = name)
        };
        window.push_notification(msg, cx);
        cx.notify();
    }

    pub fn open_cookies_dialog(&mut self, window: &mut Window, cx: &mut Cx) {
        let f = self.cookie_form(window, cx);
        f.editing = None;
        f.error.clear();
        let filter = f.filter.clone();
        filter.update(cx, |s, cx| s.set_value("", window, cx));
        let view = cx.entity().downgrade();
        window.open_dialog(cx, move |d, _, cx| {
            let Some(this) = view.upgrade() else { return d };
            let v = view.clone();
            let v2 = view.clone();
            let has_any = !reqster_core::cookies::global().is_empty();
            d.title(t!("Cookies"))
                .w(px(760.))
                .child(this.update(cx, |this, cx| this.render_cookies(cx).into_any_element()))
                .footer(
                    h_flex()
                        .gap_2()
                        .w_full()
                        .child(
                            crate::ui::btn("cookies-clear")
                                .label(t!("Delete all"))
                                .icon(Lucide::Trash)
                                .ghost()
                                .disabled(!has_any)
                                .on_click(act(&v, |_this, w, cx| {
                                    let v = cx.entity().downgrade();
                                    crate::ui_help::confirm_danger(
                                        v,
                                        w,
                                        cx,
                                        t!("Delete all cookies?").into(),
                                        t!("Sites will treat the next requests as new visits, so you may need to log in again.").into(),
                                        t!("Delete all"),
                                        |this, w, cx| {
                                            reqster_core::cookies::global().clear();
                                            this.open_cookies_dialog(w, cx);
                                        },
                                    );
                                })),
                        )
                        .child(div().flex_1())
                        .child(
                            crate::ui::btn("cookies-add")
                                .label(t!("Add cookie"))
                                .icon(IconName::Plus)
                                .outline()
                                .on_click(act(&v2, |this, w, cx| this.start_cookie_edit(None, w, cx))),
                        )
                        .child(crate::ui::btn("dlg-ok").label(t!("Done")).primary().on_click(|_, w, cx| w.close_dialog(cx))),
                )
        });
    }

    fn start_cookie_edit(&mut self, c: Option<StoredCookie>, window: &mut Window, cx: &mut Cx) {
        let site = self.tab_site();
        let base = c.clone().unwrap_or_else(|| StoredCookie::new(&site));
        let f = self.cookie_form(window, cx);
        f.secure = base.secure;
        f.http_only = base.http_only;
        f.subdomains = !base.host_only;
        f.error.clear();
        f.editing = Some(c);
        let fields = [
            (f.domain.clone(), base.domain.clone()),
            (f.path.clone(), base.path.clone()),
            (f.name.clone(), base.name.clone()),
            (f.value.clone(), base.value.clone()),
        ];
        let focus = if base.name.is_empty() && !base.domain.is_empty() { fields[2].0.clone() } else { fields[0].0.clone() };
        for (e, v) in fields {
            e.update(cx, |s, cx| s.set_value(v, window, cx));
        }
        focus.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    /// Site of the open request, to suggest it for a new cookie.
    fn tab_site(&self) -> String {
        let scope = self.scope(self.tab().coll);
        let url = scope.resolve(&self.tab().req.url);
        let rest = url.split_once("://").map_or(url.as_str(), |(_, r)| r);
        let host = rest.split(['/', '?', '#']).next().unwrap_or("");
        let host = host.rsplit_once('@').map_or(host, |(_, h)| h);
        let host = if host.starts_with('[') { host } else { host.split(':').next().unwrap_or("") };
        if host.contains("{{") { String::new() } else { host.to_string() }
    }

    fn save_cookie_edit(&mut self, window: &mut Window, cx: &mut Cx) {
        let Some(f) = &self.cookie_form else { return };
        let Some(old) = f.editing.clone() else { return };
        let val = |e: &Entity<InputState>, cx: &Cx| e.read(cx).value().trim().to_string();
        let mut c = old.clone().unwrap_or_else(|| StoredCookie::new(""));
        c.domain = val(&f.domain, cx).trim_start_matches('.').to_string();
        c.path = val(&f.path, cx);
        c.name = val(&f.name, cx);
        c.value = f.value.read(cx).value().to_string();
        c.secure = f.secure;
        c.http_only = f.http_only;
        c.host_only = !f.subdomains;
        match reqster_core::cookies::global().put(&c, old.as_ref()) {
            Ok(()) => {
                if let Some(f) = &mut self.cookie_form {
                    f.editing = None;
                    f.error.clear();
                }
                window.push_notification(t!("Cookie saved."), cx);
            }
            Err(e) => {
                if let Some(f) = &mut self.cookie_form {
                    f.error = e;
                }
            }
        }
        cx.notify();
    }

    fn render_cookie_editor(&self, cx: &mut Cx) -> AnyElement {
        let view = cx.entity().downgrade();
        let theme = cx.theme();
        let (danger, muted_bg) = (theme.danger, theme.muted.opacity(0.4));
        let f = self.cookie_form.as_ref().expect("form");
        let adding = matches!(f.editing, Some(None));
        let check = |id: &'static str, label: &'static str, on: bool, set: fn(&mut CookieForm, bool)| {
            let v = view.clone();
            Checkbox::new(id).cursor_pointer().label(label).checked(on).on_click(move |on: &bool, _, cx| {
                let on = *on;
                let _ = v.update(cx, |this, cx| {
                    if let Some(f) = &mut this.cookie_form {
                        set(f, on);
                    }
                    cx.notify();
                });
            })
        };
        let field = |label: &'static str, e: &Entity<InputState>, cx: &App| v_flex().gap_1().flex_1().min_w_0().child(field_label(label, cx)).child(Input::new(e).small());
        v_flex()
            .gap_3()
            .p_3()
            .rounded(px(6.))
            .bg(muted_bg)
            .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(if adding { t!("New cookie") } else { t!("Edit cookie") }))
            .child(h_flex().gap_3().child(field(t!("Site"), &f.domain, cx)).child(div().w(px(160.)).child(field(t!("Path"), &f.path, cx))))
            .child(h_flex().gap_3().child(div().w(px(220.)).child(field(t!("Name"), &f.name, cx))).child(field(t!("Value"), &f.value, cx)))
            .child(
                h_flex()
                    .gap_4()
                    .flex_wrap()
                    .child(check("ck-sub", t!("Also for its subdomains"), f.subdomains, |f, on| f.subdomains = on))
                    .child(check("ck-secure", t!("Only over HTTPS (Secure)"), f.secure, |f, on| f.secure = on))
                    .child(check("ck-http", "HttpOnly", f.http_only, |f, on| f.http_only = on)),
            )
            .when(!f.error.is_empty(), |d| d.child(div().text_sm().text_color(danger).child(f.error.clone())))
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(crate::ui::btn("ck-cancel").label(t!("Cancel")).small().ghost().on_click(act(&view, |this, _, cx| {
                        if let Some(f) = &mut this.cookie_form {
                            f.editing = None;
                        }
                        cx.notify();
                    })))
                    .child(
                        crate::ui::btn("ck-save")
                            .label(if adding { t!("Add") } else { t!("Save") })
                            .small()
                            .primary()
                            .on_click(act(&view, |this, w, cx| this.save_cookie_edit(w, cx))),
                    ),
            )
            .into_any_element()
    }

    fn render_cookies(&mut self, cx: &mut Cx) -> impl IntoElement {
        let view = cx.entity().downgrade();
        let theme = cx.theme();
        let (muted, border, fg) = (theme.muted_foreground, theme.border, theme.foreground);
        let f = self.cookie_form.as_ref().expect("form");
        let filter = f.filter.read(cx).value().trim().to_lowercase();
        let filter_input = f.filter.clone();
        let editing = f.editing.clone();
        let all = reqster_core::cookies::global().list();
        let total = all.len();
        let shown: Vec<StoredCookie> = all
            .into_iter()
            .filter(|c| filter.is_empty() || c.domain.to_lowercase().contains(&filter) || c.name.to_lowercase().contains(&filter))
            .collect();
        let off: Vec<String> = self.ws.collections.iter().filter(|c| !c.keep_cookies).map(|c| c.name.clone()).collect();

        let mut body = v_flex().gap_3().child(field_label(
            t!("Cookies that responses set are kept here and sent back on the next requests to the same site. They stay on this computer and never go to a Git repo."),
            cx,
        ));
        if !off.is_empty() {
            body = body.child(
                h_flex()
                    .gap_2()
                    .text_xs()
                    .text_color(muted)
                    .child(gpui_kit::component::Icon::new(Lucide::CircleSlash).xsmall())
                    .child(t!("Not used by: {list}. Turn it on in each collection's menu.", list = off.join(", "))),
            );
        }
        if editing.is_some() {
            body = body.child(self.render_cookie_editor(cx));
        }
        if total > 0 {
            body = body.child(Input::new(&filter_input).small().prefix(gpui_kit::component::Icon::new(IconName::Search).xsmall().text_color(muted)));
        }

        let mut list = v_flex().gap_3();
        if total == 0 {
            list = list.child(
                v_flex()
                    .items_center()
                    .gap_2()
                    .py_6()
                    .child(gpui_kit::component::Icon::new(Lucide::Cookie).large().text_color(muted))
                    .child(div().text_sm().text_color(muted).child(t!("No cookies yet. They appear here when a response sets one."))),
            );
        } else if shown.is_empty() {
            list = list.child(div().text_sm().text_color(muted).py_2().child(t!("No cookie matches the filter.")));
        }
        let mut sites: Vec<(String, Vec<StoredCookie>)> = Vec::new();
        for c in shown {
            match sites.last_mut() {
                Some((d, v)) if *d == c.domain => v.push(c),
                _ => sites.push((c.domain.clone(), vec![c])),
            }
        }
        for (site, cookies) in sites {
            let site_id = site.clone();
            let mut group = v_flex().rounded(px(6.)).border_1().border_color(border).child(
                h_flex()
                    .gap_2()
                    .px_3()
                    .py_1p5()
                    .border_b_1()
                    .border_color(border)
                    .child(gpui_kit::component::Icon::new(Lucide::Earth).xsmall().text_color(muted))
                    .child(div().text_sm().font_weight(FontWeight::MEDIUM).text_color(fg).child(site.clone()))
                    .child(div().text_xs().text_color(muted).child(cookies.len().to_string()))
                    .child(div().flex_1())
                    .child(
                        crate::ui::btn(SharedString::from(format!("ck-site-del-{site}")))
                            .label(t!("Delete site"))
                            .xsmall()
                            .ghost()
                            .on_click(act(&view, move |this, _, cx| {
                                reqster_core::cookies::global().remove_site(&site_id);
                                let _ = this;
                                cx.notify();
                            })),
                    ),
            );
            for (i, c) in cookies.into_iter().enumerate() {
                let mut flags = vec![];
                if c.path != "/" {
                    flags.push(t!("path {value}", value = c.path).to_string());
                }
                if !c.host_only {
                    flags.push(t!("and subdomains").to_string());
                }
                if c.secure {
                    flags.push("Secure".into());
                }
                if c.http_only {
                    flags.push("HttpOnly".into());
                }
                flags.push(expiry(&c));
                let (ce, cd) = (c.clone(), c.clone());
                let key = format!("{}-{}-{}", c.domain, c.path, c.name);
                group = group.child(
                    h_flex()
                        .gap_3()
                        .px_3()
                        .py_1p5()
                        .when(i > 0, |d| d.border_t_1().border_color(border.opacity(0.6)))
                        .child(div().w(px(150.)).flex_shrink_0().text_sm().font_family("monospace").truncate().child(c.name.clone()))
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .child(div().text_sm().font_family("monospace").truncate().child(c.value.clone()))
                                .child(div().text_xs().text_color(muted).truncate().child(flags.join(" · "))),
                        )
                        .child(
                            crate::ui::btn(SharedString::from(format!("ck-edit-{key}")))
                                .icon(Lucide::Pencil)
                                .xsmall()
                                .ghost()
                                .tooltip(t!("Edit"))
                                .on_click(act(&view, move |this, w, cx| this.start_cookie_edit(Some(ce.clone()), w, cx))),
                        )
                        .child(
                            crate::ui::btn(SharedString::from(format!("ck-del-{key}")))
                                .icon(Lucide::Trash)
                                .xsmall()
                                .ghost()
                                .tooltip(t!("Delete"))
                                .on_click(act(&view, move |_this, _, cx| {
                                    reqster_core::cookies::global().remove(&cd);
                                    cx.notify();
                                })),
                        ),
                );
            }
            list = list.child(group);
        }
        body.child(div().id("cookie-list").max_h(px(380.)).overflow_y_scrollbar().pr_2().child(list))
    }
}
