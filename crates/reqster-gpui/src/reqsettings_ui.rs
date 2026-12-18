//! Settings tab of a request: how this one request is sent when it should
//! differ from the app (time limit, redirects, TLS, cookies, HTTP version
//! and proxy). Each setting starts as "like the app" and only the ones
//! that change are saved with the request.

use crate::palette::TextScale as _;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{
    button::ButtonVariants as _,
    h_flex,
    input::Input,
    menu::{DropdownMenu as _, PopupMenuItem},
    v_flex, ActiveTheme as _, Sizable as _,
};
use gpui_kit::*;
use gpui_kit::prelude::FluentBuilder as _;
use reqster_core::model::{HttpVersion, RequestSettings};
use reqster_core::t;

use crate::app::Reqster;
use crate::ui::{act, btn};

type Cx<'a> = Context<'a, Reqster>;

fn on_off(b: bool) -> String {
    if b { t!("On") } else { t!("Off") }.to_string()
}

impl Reqster {
    /// Changes the tab's request settings and marks it as changed.
    fn change_req_settings(&mut self, f: impl FnOnce(&mut RequestSettings), cx: &mut Cx) {
        let t = self.tab_mut();
        let before = t.req.settings.clone();
        f(&mut t.req.settings);
        if t.req.settings != before {
            t.dirty = true;
        }
        cx.notify();
    }

    /// Cookies are on unless the request's collection does not keep them.
    pub(crate) fn coll_keeps_cookies(&self) -> bool {
        self.tab().coll.and_then(|c| self.ws.collection(c)).map_or(true, |c| c.keep_cookies)
    }

    /// Puts the request's values in the tab's inputs (empty = like the app).
    pub(crate) fn load_req_settings(&mut self, window: &mut Window, cx: &mut Cx) {
        let rs = self.tab().req.settings.clone();
        let app = self.ws.settings.clone();
        self.rs_proxy_custom = rs.proxy.as_deref().is_some_and(|p| !p.trim().is_empty());
        self.rs_timeout.update(cx, |s, cx| {
            s.set_value(rs.timeout_secs.map(|v| v.to_string()).unwrap_or_default(), window, cx);
            s.set_placeholder(app.timeout_secs.to_string(), window, cx);
        });
        self.rs_redirects.update(cx, |s, cx| {
            s.set_value(rs.max_redirects.map(|v| v.to_string()).unwrap_or_default(), window, cx);
            s.set_placeholder(app.max_redirects.to_string(), window, cx);
        });
        self.rs_proxy.update(cx, |s, cx| s.set_value(rs.proxy.clone().unwrap_or_default(), window, cx));
    }

    fn reset_req_settings(&mut self, window: &mut Window, cx: &mut Cx) {
        self.change_req_settings(|s| *s = RequestSettings::default(), cx);
        self.load_req_settings(window, cx);
    }

    pub fn render_request_settings(&mut self, cx: &mut Cx) -> AnyElement {
        let rs = self.tab().req.settings.clone();
        let app = self.ws.settings.clone();
        let keeps = self.coll_keeps_cookies();
        let view = cx.entity().downgrade();
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let accent = crate::palette::accent();
        let border = crate::palette::raised_border();

        // One row: the name (with a dot when it differs from the app) and its control.
        let row = |label: SharedString, changed: bool, control: AnyElement| {
            h_flex()
                .w_full()
                .min_h(px(40.))
                .px_3()
                .py_1()
                .gap_3()
                .justify_between()
                .child(
                    h_flex()
                        .gap_2()
                        .min_w_0()
                        .child(div().size(px(6.)).rounded_full().when(changed, |d| d.bg(accent)))
                        .child(div().text_body().child(label)),
                )
                .child(div().flex_none().child(control))
        };

        // Menu of choices; `None` is the app's (or collection's) value.
        fn choice<T: Copy + PartialEq + 'static>(
            id: &'static str,
            view: &WeakEntity<Reqster>,
            current: Option<T>,
            options: Vec<(String, Option<T>)>,
            set: fn(&mut RequestSettings, Option<T>),
        ) -> AnyElement {
            let label = options.iter().find(|(_, v)| *v == current).map(|(l, _)| l.clone()).unwrap_or_default();
            let view = view.clone();
            btn(id)
                .label(label)
                .small()
                .outline()
                .dropdown_caret(true)
                .dropdown_menu(move |mut menu, _, _| {
                    for (i, (l, v)) in options.iter().enumerate() {
                        let v = *v;
                        if i == 1 {
                            menu = menu.separator();
                        }
                        menu = menu.item(
                            PopupMenuItem::new(l.clone())
                                .checked(v == current)
                                .on_click(act(&view, move |this, _, cx| this.change_req_settings(|s| set(s, v), cx))),
                        );
                    }
                    menu
                })
                .into_any_element()
        }
        let like_app = |b: bool| t!("Like the app ({v})", v = on_off(b)).to_string();
        let yes_no = |first: String| vec![(first, None), (on_off(true), Some(true)), (on_off(false), Some(false))];

        let num = |st: &Entity<gpui_kit::component::input::InputState>| {
            div().w(px(90.)).child(Input::new(st).small()).into_any_element()
        };

        let follows = rs.follow_redirects.unwrap_or(app.follow_redirects);
        let proxy_mode: u8 = match rs.proxy.as_deref() {
            _ if self.rs_proxy_custom => 2,
            None => 0,
            Some(p) if p.trim().is_empty() => 1,
            Some(_) => 2,
        };
        let app_proxy = if app.proxy.trim().is_empty() { t!("System").to_string() } else { app.proxy.trim().to_string() };
        let proxy_btn = {
            let view = view.clone();
            let labels = [t!("Like the app ({v})", v = app_proxy).to_string(), t!("No proxy").to_string(), t!("Other").to_string()];
            let label = labels[proxy_mode as usize].clone();
            btn("rs-proxy-mode")
                .label(label)
                .small()
                .outline()
                .dropdown_caret(true)
                .dropdown_menu(move |mut menu, _, _| {
                    for (i, l) in labels.iter().enumerate() {
                        if i == 1 {
                            menu = menu.separator();
                        }
                        menu = menu.item(PopupMenuItem::new(l.clone()).checked(i == proxy_mode as usize).on_click(act(
                            &view,
                            move |this, w, cx| {
                                this.rs_proxy_custom = i == 2;
                                match i {
                                    0 => this.change_req_settings(|s| s.proxy = None, cx),
                                    1 => this.change_req_settings(|s| s.proxy = Some(String::new()), cx),
                                    _ => {
                                        let typed = this.rs_proxy.read(cx).value().trim().to_string();
                                        this.change_req_settings(|s| s.proxy = (!typed.is_empty()).then_some(typed), cx);
                                        this.rs_proxy.update(cx, |s, cx| s.focus(w, cx));
                                    }
                                }
                            },
                        )));
                    }
                    menu
                })
        };
        let proxy_ctl = h_flex()
            .gap_2()
            .when(proxy_mode == 2, |d| d.child(div().w(px(200.)).child(Input::new(&self.rs_proxy).small())))
            .child(proxy_btn)
            .into_any_element();

        let mut versions = vec![(t!("Auto").to_string(), None)];
        versions.extend(HttpVersion::ALL[1..].iter().map(|v| (v.label().to_string(), Some(*v))));

        let rows = vec![
            row(t!("Timeout (seconds)").into(), rs.timeout_secs.is_some(), num(&self.rs_timeout)),
            row(
                t!("Follow redirects").into(),
                rs.follow_redirects.is_some(),
                choice("rs-follow", &view, rs.follow_redirects, yes_no(like_app(app.follow_redirects)), |s, v| s.follow_redirects = v),
            ),
            row(t!("Maximum redirects").into(), rs.max_redirects.is_some(), num(&self.rs_redirects))
                .when(!follows, |r| r.opacity(0.5)),
            row(
                t!("Verify TLS certificates").into(),
                rs.verify_tls.is_some(),
                choice("rs-tls", &view, rs.verify_tls, yes_no(like_app(app.verify_tls)), |s, v| s.verify_tls = v),
            ),
            row(
                t!("Cookies").into(),
                rs.cookies.is_some(),
                choice(
                    "rs-cookies",
                    &view,
                    rs.cookies,
                    yes_no(t!("Like the collection ({v})", v = on_off(keeps)).to_string()),
                    |s, v| s.cookies = v,
                ),
            ),
            row(
                t!("HTTP version").into(),
                rs.http_version.is_some(),
                choice("rs-http", &view, rs.http_version, versions, |s, v| s.http_version = v),
            ),
            row(t!("Proxy").into(), rs.proxy.is_some(), proxy_ctl),
        ];
        let mut group = v_flex().w_full().rounded(px(8.)).border_1().border_color(border);
        for (ix, r) in rows.into_iter().enumerate() {
            group = group.child(r.when(ix > 0, |r| r.border_t_1().border_color(border)));
        }

        let n = rs.count();
        v_flex()
            .gap_2()
            .w_full()
            .max_w(px(640.))
            .child(
                h_flex()
                    .h(px(24.))
                    .justify_between()
                    .items_center()
                    .child(div().text_meta().text_color(muted).child(if n == 0 {
                        t!("Sent like the app.").to_string()
                    } else {
                        t!("{n} changed for this request", n = n).to_string()
                    }))
                    .when(n > 0, |d| {
                        d.child(
                            btn("rs-reset")
                                .icon(Lucide::RotateCcw)
                                .label(t!("Reset"))
                                .xsmall()
                                .ghost()
                                .on_click(cx.listener(|this, _, w, cx| this.reset_req_settings(w, cx))),
                        )
                    }),
            )
            .child(group)
            .into_any_element()
    }
}
