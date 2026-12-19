//! Settings: a large dialog with the sections on the left. Every change is
//! saved as soon as it is made.

use crate::palette::TextScale as _;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _, WindowExt as _,
    button::ButtonVariants as _,
    h_flex,
    input::{Input, InputEvent, InputState},
    menu::{DropdownMenu as _, PopupMenuItem},
    scroll::ScrollableElement as _,
    switch::Switch,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use reqster_core::http::HttpClient;
use reqster_core::{Settings, t};

use crate::app::*;
use crate::ui::{btn, seg_text};

type Cx<'a> = Context<'a, Reqster>;

const SECTIONS: usize = 6;

/// Text boxes of the settings, kept between openings.
pub struct SettingsInputs {
    timeout: Entity<InputState>,
    redirects: Entity<InputState>,
    max_mb: Entity<InputState>,
    proxy: Entity<InputState>,
    history: Entity<InputState>,
}

impl SettingsInputs {
    pub fn new(window: &mut Window, cx: &mut Cx, subs: &mut Vec<Subscription>) -> Self {
        let mut make = |ph: &str| {
            let ph = ph.to_string();
            let st = cx.new(|cx| InputState::new(window, cx).placeholder(ph));
            subs.push(cx.subscribe_in(&st, window, |this, _, ev: &InputEvent, _w, cx| {
                if let InputEvent::Change = ev {
                    this.settings_from_inputs(cx);
                }
            }));
            st
        };
        Self {
            timeout: make("30"),
            redirects: make("10"),
            max_mb: make("5"),
            proxy: make("http://host:port"),
            history: make("200"),
        }
    }
}

fn section_name(ix: usize) -> &'static str {
    match ix {
        0 => t!("General"),
        1 => t!("Requests"),
        2 => t!("Response"),
        3 => t!("Network and security"),
        4 => t!("Data"),
        _ => t!("Shortcuts"),
    }
}

fn section_icon(ix: usize) -> Lucide {
    match ix {
        0 => Lucide::SlidersHorizontal,
        1 => Lucide::SendHorizontal,
        2 => Lucide::Inbox,
        3 => Lucide::ShieldCheck,
        4 => Lucide::Database,
        _ => Lucide::Keyboard,
    }
}

/// Is the app dark with this theme ("" dark, "light", "system")?
pub fn theme_is_dark(theme: &str, window: &Window) -> bool {
    match theme {
        "light" => false,
        "system" => matches!(window.appearance(), WindowAppearance::Dark | WindowAppearance::VibrantDark),
        _ => true,
    }
}

impl Reqster {
    pub fn open_settings_dialog(&mut self, window: &mut Window, cx: &mut Cx) {
        let s = self.ws.settings.clone();
        let i = &self.set_in;
        for (st, v) in [
            (&i.timeout, s.timeout_secs.to_string()),
            (&i.redirects, s.max_redirects.to_string()),
            (&i.max_mb, s.max_display_mb.to_string()),
            (&i.proxy, s.proxy.clone()),
            (&i.history, s.history_limit.to_string()),
        ] {
            st.update(cx, |st, cx| st.set_value(v, window, cx));
        }
        self.set_error = None;
        let view = cx.entity().downgrade();
        window.open_dialog(cx, move |d, window, cx| {
            let d = d.entrance(crate::ui::DIALOG_ENTRANCE);
            let Some(this) = view.upgrade() else { return d };
            let body = this.update(cx, |this, cx| this.render_settings(window, cx).into_any_element());
            d.w(px(800.))
                .p_0()
                .bg(crate::palette::raised())
                .border_color(crate::palette::raised_border())
                .child(body)
        });
    }

    /// Applies a change to the settings and saves it. If the network part
    /// is not valid, it is not saved and the error is shown.
    pub fn change_settings(&mut self, f: impl FnOnce(&mut Settings), cx: &mut Cx) {
        let mut s = self.ws.settings.clone();
        f(&mut s);
        if s == self.ws.settings {
            return;
        }
        let net_changed = s.timeout_secs != self.ws.settings.timeout_secs
            || s.proxy != self.ws.settings.proxy
            || s.verify_tls != self.ws.settings.verify_tls
            || s.follow_redirects != self.ws.settings.follow_redirects
            || s.max_redirects != self.ws.settings.max_redirects;
        if net_changed {
            let _g = self.rt.enter();
            match HttpClient::new(&s) {
                Ok(c) => {
                    self.client = std::sync::Arc::new(c);
                    self.set_error = None;
                }
                Err(e) => {
                    self.set_error = Some(e.to_string());
                    cx.notify();
                    return;
                }
            }
        }
        self.ws.settings = s;
        self.persist();
        cx.notify();
    }

    /// Reads the text boxes; empty or invalid numbers keep the old value.
    fn settings_from_inputs(&mut self, cx: &mut Cx) {
        let i = &self.set_in;
        let num = |st: &Entity<InputState>, cx: &Cx| st.read(cx).value().trim().parse::<u64>().ok();
        let timeout = num(&i.timeout, cx);
        let redirects = num(&i.redirects, cx);
        let max_mb = num(&i.max_mb, cx);
        let history = num(&i.history, cx);
        let proxy = i.proxy.read(cx).value().trim().to_string();
        self.change_settings(
            |s| {
                if let Some(v) = timeout {
                    s.timeout_secs = v.clamp(1, 3600);
                }
                if let Some(v) = redirects {
                    s.max_redirects = v.min(50) as usize;
                }
                if let Some(v) = max_mb {
                    s.max_display_mb = v.clamp(1, 500) as usize;
                }
                if let Some(v) = history {
                    s.history_limit = v.clamp(1, 10_000) as usize;
                }
                s.proxy = proxy;
            },
            cx,
        );
    }

    /// Puts the theme ("" dark, "light" or "system") and remembers it.
    pub fn set_theme(&mut self, theme: &str, window: &mut Window, cx: &mut Cx) {
        if self.spaces.theme != theme {
            self.spaces.theme = theme.to_string();
            let _ = reqster_core::spaces::save_index(&self.spaces);
        }
        self.apply_theme(window, cx);
    }

    /// Paints the app with the saved theme.
    pub fn apply_theme(&mut self, window: &mut Window, cx: &mut Cx) {
        let dark = theme_is_dark(&self.spaces.theme, window);
        if dark != self.dark {
            self.dark = dark;
            crate::palette::set_mode(dark, Some(window), cx);
        }
        cx.notify();
    }

    /// Puts the text size ("" small, "normal" or "large") and remembers it.
    /// Chooses between the app's own title bar and the system one. The
    /// window keeps its bar until the app restarts.
    pub fn set_own_title_bar(&mut self, on: bool, cx: &mut Cx) {
        self.spaces.system_title_bar = !on;
        let _ = reqster_core::spaces::save_index(&self.spaces);
        self.title_bar_changed = self.own_title_bar != on;
        cx.notify();
    }

    pub fn set_text_size(&mut self, size: &str, window: &mut Window, cx: &mut Cx) {
        if self.spaces.text_size != size {
            self.spaces.text_size = size.to_string();
            let _ = reqster_core::spaces::save_index(&self.spaces);
        }
        self.apply_text_size(window, cx);
    }

    /// Applies the saved text size to every text in the app.
    pub fn apply_text_size(&mut self, window: &mut Window, cx: &mut Cx) {
        let delta = match self.spaces.text_size.as_str() {
            "normal" => 2.,
            "large" => 3.,
            _ => 0.,
        };
        gpui_kit::component::text_scale::set_text_delta(delta);
        gpui_kit::component::Theme::update(cx, |theme| {
            theme.mono_font_size = gpui_kit::component::text_scale::text_px(12.);
        });
        window.refresh();
        cx.notify();
    }

    fn set_language(&mut self, code: &str, window: &mut Window, cx: &mut Cx) {
        if self.spaces.language == code {
            return;
        }
        self.spaces.language = code.to_string();
        let _ = reqster_core::spaces::save_index(&self.spaces);
        reqster_core::i18n::set_language(reqster_core::i18n::resolve(code));
        self.refresh_placeholders(window, cx);
        self.lang_changed = true;
        cx.notify();
    }

    fn render_settings(&mut self, _window: &mut Window, cx: &mut Cx) -> impl IntoElement {
        let theme = cx.theme();
        let (active, hover, fg, radius) = (theme.list_active, theme.list_hover, theme.foreground, theme.radius_lg);
        let sidebar = crate::palette::raised_side();
        let current = self.set_section.min(SECTIONS - 1);
        let mut nav = v_flex()
            .w(px(200.))
            .flex_none()
            .h_full()
            .bg(sidebar)
            .rounded_l(radius)
            .px_2()
            .pt_4()
            .gap(px(2.))
            .child(div().px_2().pb_3().text_title().font_weight(FontWeight::SEMIBOLD).child(t!("Settings")));
        for ix in 0..SECTIONS {
            let on = ix == current;
            nav = nav.child(
                h_flex()
                    .id(("set-nav", ix))
                    .h(px(32.))
                    .px_2()
                    .gap_2()
                    .rounded(px(6.))
                    .text_body()
                    .text_color(fg)
                    .when(on, |d| d.bg(active).font_weight(FontWeight::MEDIUM))
                    .when(!on, |d| d.cursor_pointer().hover(move |d| d.bg(hover)))
                    .child(Icon::new(section_icon(ix)).small())
                    .child(section_name(ix))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_section = ix;
                        cx.notify();
                    })),
            );
        }
        let content = match current {
            0 => self.settings_general(cx).into_any_element(),
            1 => self.settings_requests(cx).into_any_element(),
            2 => self.settings_response(cx).into_any_element(),
            3 => self.settings_network(cx).into_any_element(),
            4 => self.settings_data(cx).into_any_element(),
            _ => crate::ui_help::shortcuts_view(cx).into_any_element(),
        };
        h_flex().h(px(540.)).w_full().items_start().child(nav).child(
            v_flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .child(div().px_6().pt_5().pb_4().text_heading().font_weight(FontWeight::SEMIBOLD).child(section_name(current)))
                .child(
                    div()
                        .id("set-body")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scrollbar()
                        .child(div().px_6().pb_6().child(content)),
                ),
        )
    }

    fn settings_general(&mut self, cx: &mut Cx) -> impl IntoElement {
        let lang = self.spaces.language.clone();
        let lang_label = |code: &str| match code {
            "en" => "English",
            "es" => "Español",
            _ => t!("Same as the system"),
        };
        let size_ix = match self.spaces.text_size.as_str() {
            "normal" => 1,
            "large" => 2,
            _ => 0,
        };
        let theme_ix = match self.spaces.theme.as_str() {
            "light" => 1,
            "system" => 2,
            _ => 0,
        };
        let view = cx.entity().downgrade();
        let updates = self.ws.settings.check_updates;
        let lang_btn = btn("set-lang")
            .icon(Lucide::Languages)
            .label(lang_label(&lang))
            .small()
            .outline()
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                for code in ["", "en", "es"] {
                    menu = menu.item(
                        PopupMenuItem::new(lang_label(code))
                            .checked(lang == code)
                            .on_click(crate::ui::act(&view, move |this, w, cx| this.set_language(code, w, cx))),
                    );
                }
                menu
            });
        group(
            vec![
                row(t!("Language"), self.lang_changed.then(|| t!("Some texts change after restarting the app.")), lang_btn, cx),
                row(
                    t!("Theme"),
                    None,
                    seg_text(
                        "set-theme",
                        &[t!("Dark"), t!("Light"), t!("System")],
                        theme_ix,
                        |this, ix, w, cx| this.set_theme(["", "light", "system"][ix], w, cx),
                        cx,
                    ),
                    cx,
                ),
                row(
                    t!("Text size"),
                    None,
                    seg_text(
                        "set-text-size",
                        &[t!("Small"), t!("Normal"), t!("Large")],
                        size_ix,
                        |this, ix, w, cx| this.set_text_size(["", "normal", "large"][ix], w, cx),
                        cx,
                    ),
                    cx,
                ),
                row(
                    t!("Reqster's own title bar"),
                    self.title_bar_changed.then(|| t!("Applies after restarting the app.")),
                    {
                        let view = cx.entity().downgrade();
                        Switch::new("set-title-bar").checked(!self.spaces.system_title_bar).on_click(move |on: &bool, _, cx| {
                            let on = *on;
                            let _ = view.update(cx, |this, cx| this.set_own_title_bar(on, cx));
                        })
                    },
                    cx,
                ),
                row(
                    t!("Tell me when there is a new version"),
                    None,
                    h_flex()
                        .gap_3()
                        .child(
                            btn("set-check-now")
                                .label(t!("Check now"))
                                .small()
                                .outline()
                                .on_click(cx.listener(|this, _, w, cx| this.check_for_update(true, w, cx))),
                        )
                        .child(switch("set-updates", updates, cx, |s, on| s.check_updates = on)),
                    cx,
                ),
            ],
            cx,
        )
    }

    fn settings_requests(&mut self, cx: &mut Cx) -> impl IntoElement {
        let s = self.ws.settings.clone();
        group(
            vec![
                row(t!("Timeout (seconds)"), None, num_box(&self.set_in.timeout), cx),
                row(t!("Follow redirects"), None, switch("set-follow", s.follow_redirects, cx, |s, on| s.follow_redirects = on), cx),
                row(t!("Maximum redirects"), None, num_box(&self.set_in.redirects), cx),
                row(
                    t!("Warn about missing variables or secrets before sending"),
                    None,
                    switch("set-warn", s.warn_missing_vars, cx, |s, on| s.warn_missing_vars = on),
                    cx,
                ),
            ],
            cx,
        )
    }

    fn settings_response(&mut self, cx: &mut Cx) -> impl IntoElement {
        let s = self.ws.settings.clone();
        let view_ix = if s.json_tree {
            2
        } else if s.pretty_response {
            0
        } else {
            1
        };
        group(
            vec![
                row(
                    t!("Default view"),
                    None,
                    seg_text("set-view", &[t!("Pretty"), t!("Raw"), t!("Tree")], view_ix, |this, ix, w, cx| this.set_response_view(ix, w, cx), cx),
                    cx,
                ),
                row(t!("Preview web pages"), None, switch("set-html", s.html_preview, cx, |s, on| s.html_preview = on), cx),
                row(
                    t!("Response beside the request"),
                    None,
                    switch("set-beside", s.response_beside, cx, |s, on| s.response_beside = on),
                    cx,
                ),
                row(t!("Largest body to show (MB)"), None, num_box(&self.set_in.max_mb), cx),
            ],
            cx,
        )
    }

    fn settings_network(&mut self, cx: &mut Cx) -> impl IntoElement {
        let s = self.ws.settings.clone();
        let n_certs = s.client_certs.len();
        let err = self.set_error.clone();
        let danger = cx.theme().danger;
        v_flex()
            .gap_2()
            .child(group(
                vec![
                    row(
                        t!("Proxy"),
                        Some(t!("Empty uses the system one.")),
                        div().w(px(240.)).child(Input::new(&self.set_in.proxy).small()),
                        cx,
                    ),
                    row(t!("Verify TLS certificates"), None, switch("set-verify", s.verify_tls, cx, |s, on| s.verify_tls = on), cx),
                    row(
                        t!("Client certificates (mTLS)"),
                        None,
                        btn("set-certs")
                            .icon(Lucide::FileKey)
                            .label(if n_certs > 0 { t!("Manage ({n})", n = n_certs) } else { t!("Add…").to_string() })
                            .small()
                            .outline()
                            .on_click(cx.listener(|this, _, w, cx| this.open_certs_dialog(w, cx))),
                        cx,
                    ),
                ],
                cx,
            ))
            .when_some(err, |d, e| d.child(div().text_meta().text_color(danger).child(t!("Invalid settings: {e}", e = e))))
    }

    fn settings_data(&mut self, cx: &mut Cx) -> impl IntoElement {
        let data = reqster_core::store::data_dir().display().to_string();
        let muted = cx.theme().muted_foreground;
        let path = data.clone();
        group(
            vec![
                row_el(
                    v_flex()
                        .min_w_0()
                        .gap_0p5()
                        .child(div().text_body().child(t!("Data folder")))
                        .child(div().text_meta().text_color(muted).truncate().child(data)),
                    btn("set-copy-dir")
                        .icon(Lucide::Copy)
                        .label(t!("Copy"))
                        .small()
                        .ghost()
                        .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(path.clone()))),
                    cx,
                ),
                row(
                    t!("Requests kept in the history"),
                    None,
                    h_flex()
                        .gap_3()
                        .child(
                            btn("set-clear-hist")
                                .label(t!("Clear history"))
                                .small()
                                .custom(crate::ui::danger_ghost(cx))
                                .on_click(cx.listener(|this, _, _, cx| this.clear_history(cx))),
                        )
                        .child(num_box(&self.set_in.history)),
                    cx,
                ),
                row(
                    t!("Saved cookies"),
                    None,
                    btn("set-cookies")
                        .icon(Lucide::Cookie)
                        .label(t!("Manage cookies"))
                        .small()
                        .outline()
                        .on_click(cx.listener(|this, _, w, cx| this.open_cookies_dialog(w, cx))),
                    cx,
                ),
            ],
            cx,
        )
    }
}

/// Rows in a box with a line between them.
pub(crate) fn group(rows: Vec<Div>, _cx: &App) -> Div {
    let border = crate::palette::raised_border();
    let mut g = v_flex().w_full().rounded(px(8.)).border_1().border_color(border);
    for (ix, r) in rows.into_iter().enumerate() {
        g = g.child(r.when(ix > 0, |r| r.border_t_1().border_color(border)));
    }
    g
}

/// A setting: its name (and a short note) on the left, the control on the right.
pub(crate) fn row(title: &'static str, note: Option<&'static str>, control: impl IntoElement, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    row_el(
        v_flex()
            .min_w_0()
            .gap_0p5()
            .child(div().text_body().child(title))
            .when_some(note, |d, n| d.child(div().text_meta().text_color(muted).child(n))),
        control,
        cx,
    )
}

pub(crate) fn row_el(left: impl IntoElement, control: impl IntoElement, _cx: &App) -> Div {
    h_flex()
        .w_full()
        .min_h(px(52.))
        .px_4()
        .py_2()
        .gap_4()
        .justify_between()
        .child(div().flex_1().min_w_0().child(left))
        .child(div().flex_none().child(control))
}

fn num_box(st: &Entity<InputState>) -> impl IntoElement {
    div().w(px(90.)).child(Input::new(st).small())
}

/// On/off control that saves as soon as it changes.
fn switch(id: &'static str, on: bool, cx: &mut Cx, set: fn(&mut Settings, bool)) -> impl IntoElement {
    let view = cx.entity().downgrade();
    Switch::new(id).checked(on).on_click(move |on: &bool, _, cx| {
        let on = *on;
        let _ = view.update(cx, |this, cx| this.change_settings(|s| set(s, on), cx));
    })
}
