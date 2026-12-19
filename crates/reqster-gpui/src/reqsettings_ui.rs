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
    v_flex, ActiveTheme as _, Sizable as _,
};
use gpui_kit::*;
use gpui_kit::prelude::FluentBuilder as _;
use reqster_core::model::{HttpVersion, RequestSettings};
use reqster_core::t;

use crate::app::Reqster;
use crate::ui::btn;

type Cx<'a> = Context<'a, Reqster>;

impl Reqster {
    /// Changes the tab's request settings and marks it as changed.
    pub(crate) fn change_req_settings(&mut self, f: impl FnOnce(&mut RequestSettings), cx: &mut Cx) {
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
        // The value in use: the request's, or the app's.
        self.rs_timeout.update(cx, |s, cx| {
            s.set_value(rs.timeout_secs.unwrap_or(app.timeout_secs).to_string(), window, cx);
            s.set_placeholder(app.timeout_secs.to_string(), window, cx);
        });
        self.rs_redirects.update(cx, |s, cx| {
            s.set_value(rs.max_redirects.unwrap_or(app.max_redirects).to_string(), window, cx);
            s.set_placeholder(app.max_redirects.to_string(), window, cx);
        });
        self.rs_proxy.update(cx, |s, cx| s.set_value(rs.proxy.clone().unwrap_or_default(), window, cx));
    }

    fn reset_req_settings(&mut self, window: &mut Window, cx: &mut Cx) {
        self.change_req_settings(|s| *s = RequestSettings::default(), cx);
        self.load_req_settings(window, cx);
    }

    /// Puts one setting back to the app's (or collection's) value.
    fn reset_req_setting(&mut self, f: fn(&mut RequestSettings), window: &mut Window, cx: &mut Cx) {
        self.change_req_settings(f, cx);
        self.load_req_settings(window, cx);
    }

    pub fn render_request_settings(&mut self, cx: &mut Cx) -> AnyElement {
        let rs = self.tab().req.settings.clone();
        let app = self.ws.settings.clone();
        let keeps = self.coll_keeps_cookies();
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let accent = crate::palette::accent();
        let border = crate::palette::raised_border();
        let from_app = t!("from the app").to_string();

        // One row: the name (with a dot when it differs), where the value
        // comes from or a button to put it back, and the control.
        let row = |id: &'static str,
                   label: SharedString,
                   changed: bool,
                   from: String,
                   reset: fn(&mut RequestSettings),
                   control: AnyElement,
                   cx: &mut Cx| {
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
                        .child(div().size(px(6.)).flex_none().rounded_full().when(changed, |d| d.bg(accent)))
                        .child(div().text_body().child(label)),
                )
                .child(
                    h_flex()
                        .flex_none()
                        .gap_2()
                        .when(!changed && !from.is_empty(), |d| d.child(div().text_meta().text_color(muted).child(from)))
                        .when(changed, |d| {
                            d.child(
                                btn(id)
                                    .icon(Lucide::RotateCcw)
                                    .xsmall()
                                    .ghost()
                                    .tooltip(t!("Back to the inherited value"))
                                    .on_click(cx.listener(move |this, _, w, cx| this.reset_req_setting(reset, w, cx))),
                            )
                        })
                        .child(control),
                )
        };

        // A switch that shows the value in use; going back to the
        // inherited value stops overriding it.
        fn toggle(
            id: &'static str,
            on: bool,
            inherited: bool,
            set: fn(&mut RequestSettings, Option<bool>),
            cx: &mut Cx,
        ) -> AnyElement {
            let view = cx.entity().downgrade();
            gpui_kit::component::switch::Switch::new(id)
                .checked(on)
                .on_click(move |v: &bool, _, cx| {
                    let v = *v;
                    let _ = view.update(cx, |this, cx| {
                        this.change_req_settings(|s| set(s, (v != inherited).then_some(v)), cx)
                    });
                })
                .into_any_element()
        }

        let num = |st: &Entity<gpui_kit::component::input::InputState>, unit: Option<&'static str>| {
            let input = Input::new(st).small();
            let input = match unit {
                Some(u) => input.suffix(div().text_meta().text_color(muted).child(u)),
                None => input,
            };
            div().w(px(100.)).child(input).into_any_element()
        };

        let follows = rs.follow_redirects.unwrap_or(app.follow_redirects);
        let tls = rs.verify_tls.unwrap_or(app.verify_tls);
        let cookies = rs.cookies.unwrap_or(keeps);
        let proxy_mode: usize = match rs.proxy.as_deref() {
            _ if self.rs_proxy_custom => 2,
            None => 0,
            Some(p) if p.trim().is_empty() => 1,
            Some(_) => 2,
        };
        let app_proxy = if app.proxy.trim().is_empty() { t!("System").to_string() } else { app.proxy.trim().to_string() };
        let proxy_seg = crate::ui::seg_text(
            "rs-proxy",
            &[t!("App"), t!("No proxy"), t!("Other")],
            proxy_mode,
            |this, i, w, cx| {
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
            cx,
        );
        let proxy_ctl = h_flex()
            .gap_2()
            .when(proxy_mode == 2, |d| d.child(div().w(px(200.)).child(Input::new(&self.rs_proxy).small())))
            .child(proxy_seg)
            .into_any_element();
        let http_ix = match rs.http_version {
            None | Some(HttpVersion::Auto) => 0,
            Some(HttpVersion::Http1) => 1,
            Some(HttpVersion::Http2) => 2,
        };
        let http_seg = crate::ui::seg_text(
            "rs-http",
            &[t!("Auto"), "HTTP/1.1", "HTTP/2"],
            http_ix,
            |this, i, _, cx| {
                let v = [None, Some(HttpVersion::Http1), Some(HttpVersion::Http2)][i];
                this.change_req_settings(|s| s.http_version = v, cx);
            },
            cx,
        )
        .into_any_element();

        let mut rows = vec![
            row(
                "rs-reset-timeout",
                t!("Timeout").into(),
                rs.timeout_secs.is_some(),
                from_app.clone(),
                |s| s.timeout_secs = None,
                num(&self.rs_timeout, Some("s")),
                cx,
            ),
            row(
                "rs-reset-follow",
                t!("Follow redirects").into(),
                rs.follow_redirects.is_some(),
                from_app.clone(),
                |s| s.follow_redirects = None,
                toggle("rs-follow", follows, app.follow_redirects, |s, v| s.follow_redirects = v, cx),
                cx,
            ),
        ];
        if follows {
            rows.push(
                row(
                    "rs-reset-max",
                    t!("Maximum redirects").into(),
                    rs.max_redirects.is_some(),
                    from_app.clone(),
                    |s| s.max_redirects = None,
                    num(&self.rs_redirects, None),
                    cx,
                )
                .pl_8(),
            );
        }
        rows.push(row(
            "rs-reset-tls",
            t!("Verify TLS certificates").into(),
            rs.verify_tls.is_some(),
            from_app.clone(),
            |s| s.verify_tls = None,
            toggle("rs-tls", tls, app.verify_tls, |s, v| s.verify_tls = v, cx),
            cx,
        ));
        rows.push(row(
            "rs-reset-cookies",
            t!("Cookies").into(),
            rs.cookies.is_some(),
            t!("from the collection").to_string(),
            |s| s.cookies = None,
            toggle("rs-cookies", cookies, keeps, |s, v| s.cookies = v, cx),
            cx,
        ));
        rows.push(row(
            "rs-reset-http",
            t!("HTTP version").into(),
            rs.http_version.is_some(),
            String::new(),
            |s| s.http_version = None,
            http_seg,
            cx,
        ));
        rows.push(row(
            "rs-reset-proxy",
            t!("Proxy").into(),
            rs.proxy.is_some(),
            if proxy_mode == 2 { String::new() } else { t!("from the app: {value}", value = app_proxy).to_string() },
            |s| s.proxy = None,
            proxy_ctl,
            cx,
        ));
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
                                .label(t!("Reset all"))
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
