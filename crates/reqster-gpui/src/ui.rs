//! Drawing the interface with GPUI + gpui-component.

use crate::toast::Toast as _;
use crate::palette::TextScale as _;
use std::rc::Rc;

use reqster_core::i18n::tr;
use reqster_core::{
    BodyMode, Method, RawLang, Request, RequestKind, fold_text, t, tk,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Selectable as _, Sizable as _, WindowExt as _,
    kbd::Kbd,
    spinner::Spinner,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    h_flex,
    input::{Editor, Input, Textarea},
    menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem},
    resizable_panel,
    scroll::ScrollableElement as _,
    tab::{Tab, TabBar},
    h_resizable, v_flex, v_resizable,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use uuid::Uuid;

use crate::app::*;
use crate::palette;
use gpui_kit::assets::IconName as Lucide;

type Cx<'a> = Context<'a, Reqster>;

/// App logo (the same icon the window uses), for the header.
fn app_logo() -> std::sync::Arc<Image> {
    static LOGO: std::sync::LazyLock<std::sync::Arc<Image>> = std::sync::LazyLock::new(|| {
        std::sync::Arc::new(Image::from_bytes(ImageFormat::Png, include_bytes!("../assets/icon/reqster-56.png").to_vec()))
    });
    LOGO.clone()
}

/// Segmented control with an icon and text on each option. Each option takes
/// the width of its text and shares what is left, so "Collections" is not cut.
pub(crate) fn seg_control(
    id: &'static str,
    items: &[(Lucide, &'static str)],
    selected: usize,
    on_select: fn(&mut Reqster, usize, &mut Cx),
    cx: &mut Cx,
) -> impl IntoElement {
    let theme = cx.theme();
    let (bar, active_bg, active_fg, idle_fg, fg) =
        (theme.tab_bar_segmented, theme.background, theme.tab_active_foreground, theme.muted_foreground, theme.foreground);
    let large = gpui_kit::component::text_scale::text_delta() > 2.5;
    let mut row = h_flex().w_full().p(px(2.)).gap(px(2.)).rounded(px(5.)).bg(bar);
    for (ix, (icon, label)) in items.iter().enumerate() {
        let on = ix == selected;
        row = row.child(
            h_flex()
                .id((id, ix))
                .flex_grow(1.)
                .h(px(24.))
                .px(px(6.))
                .gap(px(5.))
                .justify_center()
                .rounded(px(5.))
                .text_meta()
                .font_weight(if on { FontWeight::MEDIUM } else { FontWeight::NORMAL })
                .text_color(if on { active_fg } else { idle_fg })
                .when(on, |d| d.bg(active_bg).shadow_xs())
                .when(!on, |d| d.cursor_pointer().hover(move |d| d.text_color(fg)))
                // With large text the icons are left out so the names fit.
                .when(!large, |d| d.child(Icon::new(*icon).xsmall()))
                .child(*label)
                .on_click(cx.listener(move |this, _, _, cx| on_select(this, ix, cx))),
        );
    }
    row
}

/// Text-only segmented control, as wide as its options. Used to pick
/// between modes inside a tab (for example, the body type).
pub(crate) fn seg_text(
    id: &'static str,
    labels: &[&'static str],
    selected: usize,
    on_select: fn(&mut Reqster, usize, &mut Window, &mut Cx),
    cx: &mut Cx,
) -> impl IntoElement {
    let theme = cx.theme();
    let (bar, active_bg, active_fg, idle_fg, fg) =
        (theme.tab_bar_segmented, theme.background, theme.tab_active_foreground, theme.muted_foreground, theme.foreground);
    let mut row = h_flex().flex_none().p(px(2.)).gap(px(2.)).rounded(px(5.)).bg(bar);
    for (ix, label) in labels.iter().enumerate() {
        let on = ix == selected;
        row = row.child(
            h_flex()
                .id((id, ix))
                .h(px(22.))
                .px(px(8.))
                .justify_center()
                .rounded(px(5.))
                .text_meta()
                .font_weight(if on { FontWeight::MEDIUM } else { FontWeight::NORMAL })
                .text_color(if on { active_fg } else { idle_fg })
                .when(on, |d| d.bg(active_bg).shadow_xs())
                .when(!on, |d| d.cursor_pointer().hover(move |d| d.text_color(fg)))
                .child(*label)
                .on_click(cx.listener(move |this, _, w, cx| on_select(this, ix, w, cx))),
        );
    }
    row
}

/// Button with the hand cursor, like on a web page. Disabled ones go
/// back to the arrow with `.cursor_default()` after
/// `.disabled(..)`.
pub(crate) fn btn(id: impl Into<ElementId>) -> Button {
    Button::new(id).cursor_pointer()
}

/// Flat button with red text, for actions that delete or throw away
/// something sitting among ordinary ghost buttons.
pub(crate) fn danger_ghost(cx: &App) -> gpui_kit::component::button::ButtonCustomVariant {
    let red = cx.theme().danger;
    gpui_kit::component::button::ButtonCustomVariant::new(cx)
        .color(cx.theme().transparent)
        .foreground(red)
        .hover_foreground(red)
        .hover(red.opacity(0.12))
        .active(red.opacity(0.2))
        .shadow(false)
}

/// Tab with an icon to the left of the text.
pub(crate) fn itab(icon: Lucide, label: impl Into<SharedString>) -> Tab {
    Tab::new()
        .cursor_pointer()
        .label(label)
        .prefix(div().pl(px(8.)).flex().items_center().child(Icon::new(icon).xsmall()))
}

/// What a request tab holds, shown next to its name: nothing, a dot when
/// it has something set, or how many rows are on.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mark {
    Empty,
    Set,
    Count(usize),
}

/// Tab with an icon and a mark that says whether it holds something.
pub(crate) fn itab_mark(icon: Lucide, label: impl Into<SharedString>, mark: Mark) -> Tab {
    let tab = itab(icon, label);
    let accent = palette::accent();
    match mark {
        Mark::Empty | Mark::Count(0) => tab,
        Mark::Set => tab.suffix(
            div().ml(px(-1.)).pr(px(8.)).flex().items_center().child(div().size(px(6.)).rounded_full().bg(accent)),
        ),
        Mark::Count(n) => tab.suffix(
            div()
                .ml(px(1.))
                .pr(px(8.))
                .flex()
                .items_center()
                .text_meta()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(accent)
                .child(n.to_string()),
        ),
    }
}

/// How dialogs appear: a short fade in place, with no slide.
pub(crate) const DIALOG_ENTRANCE: gpui_kit::component::dialog::DialogEntrance = gpui_kit::component::dialog::DialogEntrance::Fade;

/// Round mark in an environment's color.
pub(crate) fn env_dot(color: Hsla, size: f32) -> Div {
    div().flex_none().size(px(size)).rounded_full().bg(color)
}

/// Turns an action on the view into a click handler that works in
/// menus and dialogs (where there is no `cx.listener`).
pub(crate) fn act(
    view: &WeakEntity<Reqster>,
    f: impl Fn(&mut Reqster, &mut Window, &mut Context<Reqster>) + 'static,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let view = view.clone();
    move |_, window, cx| {
        let _ = view.update(cx, |this, cx| f(this, window, cx));
    }
}

/// Menu entry whose name takes the color of its method or request kind.
fn colored_item(label: &str, color: Hsla) -> PopupMenuItem {
    let text = SharedString::from(label.to_string());
    let shown = text.clone();
    PopupMenuItem::element(move |_, _| div().font_weight(FontWeight::MEDIUM).text_color(color).child(shown.clone()))
        .accessibility_label(text)
}

pub fn method_color(m: Method) -> Hsla {
    match m {
        Method::Get => palette::green(),
        Method::Post => palette::amber(),
        Method::Put => palette::blue(),
        Method::Patch => palette::purple(),
        Method::Delete => palette::red(),
        Method::Head => palette::teal(),
        Method::Options => palette::pink(),
    }
}

pub(crate) fn method_short(m: Method) -> &'static str {
    match m {
        Method::Delete => "DEL",
        Method::Options => "OPT",
        Method::Patch => "PATCH",
        other => other.as_str(),
    }
}

/// Short label and color for a request (HTTP method, WS or gRPC).
pub fn req_badge(r: &Request) -> (&'static str, Hsla) {
    kind_badge(r.kind, r.method)
}

/// Short label and color for a kind of request; HTTP shows its method.
pub fn kind_badge(kind: RequestKind, method: Method) -> (&'static str, Hsla) {
    match kind {
        RequestKind::WebSocket => ("WS", palette::cyan()),
        RequestKind::Grpc => ("gRPC", palette::violet()),
        RequestKind::Sse => ("SSE", palette::teal()),
        RequestKind::SocketIo => ("SIO", palette::pink()),
        RequestKind::Mqtt => ("MQTT", palette::purple()),
        RequestKind::Http => (method_short(method), method_color(method)),
    }
}

pub(crate) fn grpc_code_color(code: i32) -> Hsla {
    if code == 0 { palette::green() } else { palette::red() }
}

pub(crate) fn status_color(s: u16) -> Hsla {
    match s {
        200..=299 => palette::green(),
        300..=399 => palette::blue(),
        400..=499 => palette::amber(),
        _ => palette::red(),
    }
}

pub(crate) fn human_size(n: usize) -> String {
    reqster_core::binary::human_bytes(n)
}

pub(crate) fn field_label(text: &'static str, cx: &App) -> Div {
    div().text_meta().text_color(cx.theme().muted_foreground).child(text)
}

/// Empty panel: icon, title, a hint and, when there is one, the shortcut.
pub(crate) fn empty_state(
    icon: impl Into<Icon>,
    title: &'static str,
    hint: impl Into<SharedString>,
    shortcut: Option<&'static str>,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    let hint: SharedString = hint.into();
    v_flex()
        .flex_1()
        .size_full()
        .items_center()
        .justify_center()
        .gap_2()
        .px_6()
        .child(
            div()
                .size(px(40.))
                .rounded_full()
                .bg(theme.muted)
                .flex()
                .items_center()
                .justify_center()
                .child(Icon::new(icon).size_5().text_color(theme.muted_foreground)),
        )
        .child(div().font_weight(FontWeight::MEDIUM).child(title))
        .when(!hint.is_empty(), |d| {
            d.child(
                div()
                    .max_w(px(380.))
                    .text_center()
                    .text_meta()
                    .text_color(theme.muted_foreground)
                    .child(hint),
            )
        })
        .when_some(shortcut, |d, k| {
            d.child(
                h_flex()
                    .gap_1p5()
                    .text_meta()
                    .text_color(theme.muted_foreground)
                    .child(t!("Shortcut"))
                    .child(Kbd::label(k)),
            )
        })
}

/// Waiting panel: a spinner and what is being waited for.
pub(crate) fn loading_state(text: &'static str, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    v_flex()
        .flex_1()
        .size_full()
        .items_center()
        .justify_center()
        .gap_2()
        .child(Spinner::new().color(muted))
        .child(div().text_meta().text_color(muted).child(text))
}

/// Error panel. If the error is a known one, it says in plain words what
/// happened and what to check, and keeps the original text as technical details.
/// `fallback` is the title when it is not recognized.
pub(crate) fn error_state(fallback: &'static str, raw: String, cx: &App) -> Div {
    let theme = cx.theme();
    let e = reqster_core::errors::explain(&raw, fallback);
    let known = !e.hint.is_empty();
    let copy_text = e.detail.clone();
    v_flex()
        .p_4()
        .gap_2()
        .max_w(px(680.))
        .child(
            h_flex()
                .gap_2()
                .text_color(theme.danger)
                .font_weight(FontWeight::SEMIBOLD)
                .child(Icon::new(IconName::CircleX).small())
                .child(e.title),
        )
        .when(known, |d| d.child(div().pl_6().text_color(theme.foreground).child(e.hint)))
        .child(
            v_flex()
                .pl_6()
                .gap_1()
                .when(known, |d| d.pt_1().child(div().text_meta().font_weight(FontWeight::MEDIUM).text_color(theme.muted_foreground).child(t!("Technical details"))))
                .child(
                    div()
                        .text_meta()
                        .when(known, |d| d.text_color(theme.muted_foreground).font_family(theme.mono_font_family.clone()))
                        .when(!known, |d| d.text_color(theme.foreground))
                        .child(e.detail),
                )
                .child(
                    h_flex().pt_1().child(
                        btn("err-copy")
                            .icon(IconName::Copy)
                            .label(t!("Copy details"))
                            .xsmall()
                            .ghost()
                            .on_click(move |_, window, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(copy_text.clone()));
                                window.toast(t!("Details copied."), cx);
                            }),
                    ),
                ),
        )
}

/// Readable duration: with one decimal under 10 ms.
fn fmt_ms(ms: f64) -> String {
    if ms < 10.0 { format!("{ms:.1} ms") } else { format!("{ms:.0} ms") }
}

/// Total response time. If it was measured in parts, clicking it shows
/// how long each one took.
pub(crate) fn timing_button(r: &reqster_core::ResponseData, cx: &App) -> AnyElement {
    let total = r.total_ms;
    let Some(t) = r.timing.clone() else {
        return div().text_meta().text_color(cx.theme().muted_foreground).child(fmt_ms(total)).into_any_element();
    };
    let ttfb = r.ttfb_ms;
    gpui_kit::component::popover::Popover::new("timing-pop")
        .trigger(
            btn("timing")
                .icon(Lucide::Timer)
                .label(fmt_ms(total))
                .xsmall()
                .ghost()
                .tooltip(t!("See how long each part took")),
        )
        .content(move |_, _, cx| {
            let theme = cx.theme();
            let muted = theme.muted_foreground;
            let colors = [palette::teal(), palette::amber(), palette::blue(), palette::green()];
            let phases = t.phases();
            let scale = total.max(0.001);
            let mut list = v_flex().gap_2();
            let mut offset = 0.0;
            let skip = if t.reused { 2 } else if t.dns_ms > 0.0 { 0 } else { 1 };
            for (i, (name, ms)) in phases.iter().enumerate() {
                let color = colors[(i + skip).min(3)];
                let left = (offset / scale).clamp(0.0, 1.0) as f32;
                let width = (ms / scale).clamp(0.0, 1.0 - left as f64) as f32;
                offset += ms;
                list = list.child(
                    v_flex()
                        .gap_1()
                        .child(
                            h_flex()
                                .text_meta()
                                .child(div().flex_1().text_color(theme.foreground).child(*name))
                                .child(div().text_color(muted).child(fmt_ms(*ms))),
                        )
                        .child(
                            div()
                                .relative()
                                .h(px(6.))
                                .w_full()
                                .rounded_full()
                                .bg(theme.muted)
                                .child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .bottom_0()
                                        .left(relative(left))
                                        .w(relative(width))
                                        .min_w(px(3.))
                                        .rounded_full()
                                        .bg(color),
                                ),
                        ),
                );
            }
            v_flex()
                .w(px(300.))
                .gap_3()
                .child(
                    h_flex()
                        .child(div().flex_1().font_weight(FontWeight::SEMIBOLD).child(t!("Request timing")))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(fmt_ms(total))),
                )
                .child(list)
                .child(
                    div().text_meta().text_color(muted).child(if t.reused {
                        t!("Connection reused. First byte at {time}.", time = fmt_ms(ttfb))
                    } else {
                        t!("First byte arrived at {time}.", time = fmt_ms(ttfb))
                    }),
                )
        })
        .into_any_element()
}

/// What the URL box shows while it is empty, by the kind of request.
pub(crate) fn url_placeholder(kind: RequestKind) -> &'static str {
    match kind {
        RequestKind::Http => t!("https://api.example.com/resource or {{base_url}}/path"),
        RequestKind::WebSocket => "ws://localhost:8080/chat",
        RequestKind::Sse => "https://server/events",
        RequestKind::SocketIo => "http://localhost:3000",
        RequestKind::Mqtt => "mqtt://test.mosquitto.org",
        RequestKind::Grpc => "localhost:50051",
    }
}

/// Short status (200 OK, Connected, 0 OK) in a pill of its color.
pub(crate) fn status_pill(text: impl Into<SharedString>, color: Hsla) -> Div {
    div()
        .flex_shrink_0()
        .px_2()
        .py(px(2.))
        .rounded_md()
        .bg(color.opacity(0.14))
        .text_color(color)
        .text_meta()
        .font_weight(FontWeight::SEMIBOLD)
        .child(text.into())
}

/// Response details on one line, separated by dots.
pub(crate) fn meta_line(items: Vec<String>, cx: &App) -> Div {
    let theme = cx.theme();
    let mut row = h_flex().gap_2().text_meta().text_color(theme.muted_foreground);
    for (ix, item) in items.into_iter().enumerate() {
        if ix > 0 {
            row = row.child(div().size(px(3.)).rounded_full().bg(theme.muted_foreground.opacity(0.6)));
        }
        row = row.child(item);
    }
    row
}

/// Details row above each response: same height and alignment in
/// HTTP, WebSocket and gRPC.
pub(crate) fn stats_row() -> Div {
    // Room on the right for the layout button in the panel's corner.
    h_flex().min_h(px(28.)).pr(px(26.)).gap_x_3().gap_y_1().flex_wrap().items_center()
}

impl Render for Reqster {
    fn render(&mut self, window: &mut Window, cx: &mut Cx) -> impl IntoElement {
        if let Some(n) = self.startup_notice.take() {
            window.toast(n, cx);
        }
        // If the authorization dialog was closed another way, the fields
        // go back to the request.
        if self.auth_target.is_some() && !window.has_active_dialog(cx) {
            cx.defer_in(window, |this, w, cx| this.end_auth_edit(w, cx));
        }
        self.refresh_var_list();
        self.refresh_url_marks(cx);
        let theme = cx.theme();
        let canvas = theme.sidebar;
        let fg = theme.foreground;
        v_flex()
            .id("reqster")
            .key_context("Reqster")
            .track_focus(&self.focus)
            .size_full()
            .bg(canvas)
            .text_color(fg)
            .text_body()
            .on_action(cx.listener(|this, _: &SendRequest, w, cx| this.send(w, cx)))
            .on_action(cx.listener(|this, _: &SaveRequest, w, cx| {
                if !this.save_in_place(w, cx) {
                    this.open_save_dialog(w, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &NewTab, w, cx| this.new_tab(w, cx)))
            .on_action(cx.listener(|this, _: &CloseTab, w, cx| {
                let ix = this.active;
                this.ask_close_tab(ix, w, cx)
            }))
            .on_action(cx.listener(|this, _: &ReopenTab, w, cx| this.reopen_tab(w, cx)))
            .on_action(cx.listener(|this, _: &NextTab, w, cx| this.cycle_tab(1, w, cx)))
            .on_action(cx.listener(|this, _: &PrevTab, w, cx| this.cycle_tab(-1, w, cx)))
            .on_action(cx.listener(|this, _: &FocusSearch, w, cx| {
                this.side_section = 0;
                this.side_search.update(cx, |s, cx| s.focus(w, cx));
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &QuickSearch, w, cx| this.open_palette(w, cx)))
            .on_action(cx.listener(|this, _: &FocusUrl, w, cx| this.url.update(cx, |s, cx| s.focus(w, cx))))
            .on_action(cx.listener(|this, _: &ShowShortcuts, w, cx| this.open_shortcuts_dialog(w, cx)))
            .on_action(cx.listener(|this, _: &OpenSettings, w, cx| this.open_settings_dialog(w, cx)))
            .on_action(cx.listener(|this, _: &FormatBody, w, cx| this.format_body(w, cx)))
            .on_action(cx.listener(|this, _: &ShowCode, w, cx| {
                if matches!(this.tab().req.kind, RequestKind::Http | RequestKind::Sse) {
                    this.open_code_dialog(w, cx);
                }
            }))
            .child(self.render_topbar(window, cx))
            .child(
                div().flex_1().min_h_0().child(
                    h_resizable("main-split")
                        .child(
                            resizable_panel()
                                .size(px(296.))
                                .size_range(px(200.)..px(520.))
                                .child(self.render_sidebar(window, cx)),
                        )
                        .child(resizable_panel().child(self.render_workspace(window, cx))),
                ),
            )
            .child(self.render_statusbar(cx))
    }
}

impl Reqster {
    // ================= top bar =================

    fn render_topbar(&mut self, _: &mut Window, cx: &mut Cx) -> impl IntoElement {
        let view = cx.entity().downgrade();
        let env_label = self
            .ws
            .active_env()
            .map(|e| e.name.clone())
            .unwrap_or_else(|| t!("No environment").into());
        let envs: Vec<(Uuid, String, Option<Hsla>)> = self
            .ws
            .environments
            .iter()
            .map(|e| (e.id, e.name.clone(), e.color.as_deref().and_then(palette::env_color)))
            .collect();
        let active_env = self.ws.active_environment;
        let env_color = self.ws.active_env().and_then(|e| e.color.as_deref()).and_then(palette::env_color);
        h_flex()
            .h(px(44.))
            .pl_4()
            .pr_3()
            .gap_1()
            .child(
                h_flex()
                    .gap_2p5()
                    .child(
                        img(app_logo()).size(px(24.)).flex_none(),
                    )
                    .child(div().font_weight(FontWeight::SEMIBOLD).text_title().child("Reqster")),
            )
            .child(div().w(px(10.)))
            .child(div().w(px(1.)).h(px(18.)).bg(cx.theme().border))
            .child(div().w(px(6.)))
            .child(self.render_space_switcher(cx))
            .child(div().w(px(10.)))
            .child(div().flex_1().min_w(px(12.)))
            .child(
                h_flex()
                    .id("top-search")
                    .w(px(300.))
                    .flex_shrink(1.)
                    .min_w(px(160.))
                    .h(px(30.))
                    .px_2p5()
                    .gap_2()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().secondary)
                    .cursor_pointer()
                    .hover(|s| s.border_color(cx.theme().muted_foreground.opacity(0.5)))
                    .text_body()
                    .text_color(cx.theme().muted_foreground)
                    .on_click(cx.listener(|this, _, w, cx| this.open_palette(w, cx)))
                    .child(Icon::new(IconName::Search).small())
                    .child(div().flex_1().truncate().child(t!("Search requests")))
                    .child(Kbd::label("Ctrl K")),
            )
            .child(div().flex_1().min_w(px(12.)))
            .when_some(self.update.clone(), |row, r| {
                row.child(
                    crate::ui::btn("top-update")
                        .icon(Lucide::Download)
                        .label(t!("Version {v}", v = r.version))
                        .small()
                        .primary()
                        .tooltip(t!("Open the download page"))
                        .on_click(move |_, _, cx| cx.open_url(&r.url)),
                )
                .child(div().w(px(6.)))
            })
            .child(
                crate::ui::btn("top-env")
                    .map(|b| match env_color {
                        Some(c) => b
                            .child(h_flex().gap_2().items_center().child(env_dot(c, 8.)).child(env_label.clone()))
                            .border_color(c.opacity(0.75))
                            .bg(c.opacity(0.1)),
                        None => b.icon(Lucide::Earth).label(env_label.clone()),
                    })
                    .small()
                    .outline()
                    .dropdown_caret(true)
                    .tooltip(t!("Active environment"))
                    .dropdown_menu(move |menu, _, _| {
                        let mut menu = menu.item(
                            PopupMenuItem::new(t!("No environment"))
                                .checked(active_env.is_none())
                                .on_click(act(&view, |this, _, cx| this.set_active_env(None, cx))),
                        );
                        // With any color in use, every name leaves room for the mark so they line up.
                        let any_color = envs.iter().any(|(_, _, c)| c.is_some());
                        for (id, name, color) in &envs {
                            let id = *id;
                            let item = if any_color {
                                let (c, label) = (*color, name.clone());
                                PopupMenuItem::element(move |_, _| {
                                    let dot = match c {
                                        Some(c) => env_dot(c, 8.),
                                        None => div().flex_none().size(px(8.)),
                                    };
                                    h_flex().gap_2().items_center().child(dot).child(label.clone())
                                })
                                .accessibility_label(name.clone())
                            } else {
                                PopupMenuItem::new(name.clone())
                            };
                            menu = menu.item(
                                item.checked(active_env == Some(id))
                                    .on_click(act(&view, move |this, _, cx| this.set_active_env(Some(id), cx))),
                            );
                        }
                        menu.separator()
                            .item(
                                PopupMenuItem::new(t!("New environment…")).icon(IconName::Plus)
                                    .on_click(act(&view, |this, w, cx| this.open_env_dialog(EnvTarget::New, w, cx))),
                            )
                    }),
            )
            .child(div().w(px(4.)))
            .child(
                crate::ui::btn("top-vault")
                    .icon(Lucide::KeyRound)
                    .small()
                    .ghost()
                    .tooltip(t!("Vault"))
                    .on_click(cx.listener(|this, _, w, cx| this.open_vault_dialog(w, cx))),
            )
            .child(
                crate::ui::btn("top-settings")
                    .icon(IconName::Settings)
                    .small()
                    .ghost()
                    .tooltip(t!("Settings"))
                    .on_click(cx.listener(|this, _, w, cx| this.open_settings_dialog(w, cx))),
            )
    }

    // ================= sidebar =================

    fn render_sidebar(&mut self, _: &mut Window, cx: &mut Cx) -> impl IntoElement {
        let content: AnyElement = match self.side_section {
            0 => self.render_collections(cx).into_any_element(),
            1 => self.render_envs(cx).into_any_element(),
            _ => self.render_history(cx).into_any_element(),
        };
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        v_flex()
            .size_full()
            .bg(theme.sidebar)
            .child(
                div().px_3().pt_1().pb_2().child(
                    seg_control(
                        "side-tabs",
                        &[(Lucide::Library, t!("Collections")), (Lucide::Earth, t!("Environments")), (Lucide::Clock, t!("History"))],
                        self.side_section,
                        |this, ix, cx| {
                            this.side_section = ix;
                            cx.notify();
                        },
                        cx,
                    ),
                ),
            )
            .when(self.side_section == 0, |d| {
                let view = cx.entity().downgrade();
                d.child(
                    h_flex()
                        .px_3()
                        .pb_2()
                        .gap_1()
                        .child(
                            div().flex_1().min_w_0().child(
                                Input::new(&self.side_search)
                                    .small()
                                    .cleanable(true)
                                    .prefix(Icon::new(Lucide::ListFilter).xsmall().text_color(muted)),
                            ),
                        )
                        .child(
                            crate::ui::btn("side-add")
                                .icon(IconName::Plus)
                                .small()
                                .ghost()
                                .tooltip(t!("New"))
                                .dropdown_menu(move |menu, _, _| {
                                    menu.item(
                                        PopupMenuItem::new(t!("New request")).icon(Lucide::Send).on_click(act(&view, |this, w, cx| this.new_tab(w, cx))),
                                    )
                                    .item(
                                        PopupMenuItem::new(t!("New collection…"))
                                            .icon(Lucide::FolderPlus)
                                            .on_click(act(&view, |this, w, cx| this.open_name_dialog(NameDialog::NewCollection, w, cx))),
                                    )
                                    .separator()
                                    .item(
                                        PopupMenuItem::new(t!("Import…")).icon(Lucide::Import).on_click(act(&view, |this, w, cx| this.open_import_dialog(w, cx))),
                                    )
                                }),
                        ),
                )
            })
            .child(if self.side_section == 0 {
                // The collection list scrolls on its own and draws only what is visible.
                div().flex_1().min_h_0().child(content).into_any_element()
            } else {
                div().id("side-scroll").flex_1().min_h_0().overflow_y_scrollbar().child(content).into_any_element()
            })
    }

    fn render_collections(&mut self, cx: &mut Cx) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let raw_query = self.side_search.read(cx).value().trim().to_string();
        let q = fold_text(&raw_query);
        let searching = !q.is_empty();
        let mut list = v_flex().size_full().pb_1();
        if self.ws.collections.is_empty() {
            list = list.child(
                v_flex()
                    .p_3()
                    .gap_2()
                    .text_color(muted)
                    .child(t!("No collections yet."))
                    .child(t!("Create one or import a JSON file or a cURL command."))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                crate::ui::btn("empty-newcoll")
                                    .icon(Lucide::FolderPlus)
                                    .label(t!("New collection"))
                                    .small()
                                    .on_click(cx.listener(|this, _, w, cx| this.open_name_dialog(NameDialog::NewCollection, w, cx))),
                            )
                            .child(
                                crate::ui::btn("empty-import")
                                    .icon(Lucide::Import)
                                    .label(t!("Import"))
                                    .small()
                                    .ghost()
                                    .on_click(cx.listener(|this, _, w, cx| this.open_import_dialog(w, cx))),
                            ),
                    ),
            );
        }
        let rows = self.cached_tree_rows(&q);
        if searching && rows.is_empty() {
            list = list.child(
                v_flex()
                    .p_3()
                    .gap_2()
                    .text_color(muted)
                    .child(t!("Nothing matches '{q}'.", q = raw_query))
                    .child(div().text_meta().child(t!("Searches by name, address and method.")))
                    .child(
                        crate::ui::btn("search-clear")
                            .label(t!("Clear search"))
                            .small()
                            .on_click(cx.listener(|this, _, w, cx| {
                                this.side_search.update(cx, |s, cx| s.set_value("", w, cx));
                                cx.notify();
                            })),
                    ),
            );
        }
        let targets = self.move_targets();
        let count = rows.len();
        list.child(
            div().relative().flex_1().min_h_0().child(
                uniform_list(
                    "side-tree",
                    count,
                    cx.processor(move |this, range: std::ops::Range<usize>, _w, cx| {
                        range.map(|i| this.render_tree_row(&rows[i], &targets, cx)).collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&self.side_tree_scroll)
                .px_1()
                .size_full(),
            )
            .vertical_scrollbar(&self.side_tree_scroll),
        )
    }

    /// Places something can be moved to: each collection and its folders.
    fn move_targets(&self) -> Rc<Vec<(Uuid, Option<Uuid>, String)>> {
        let mut out = Vec::new();
        for c in &self.ws.collections {
            out.push((c.id, None, c.name.clone()));
            for (fid, name, depth) in c.folders() {
                out.push((c.id, Some(fid), format!("{}{}", "    ".repeat(depth + 1), name)));
            }
        }
        Rc::new(out)
    }

    fn render_envs(&mut self, cx: &mut Cx) -> impl IntoElement {
        let view = cx.entity().downgrade();
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let active = self.ws.active_environment;
        let mut list = v_flex().px_3().gap_1().pb_2();
        list = list.child(
            h_flex()
                .gap_2()
                .child(
                    crate::ui::btn("env-new")
                        .icon(IconName::Plus)
                        .label(t!("New environment"))
                        .icon(IconName::Plus)
                        .small()
                        .on_click(cx.listener(|this, _, w, cx| this.open_env_dialog(EnvTarget::New, w, cx))),
                )
                .child(
                    crate::ui::btn("env-globals")
                        .icon(IconName::Globe)
                        .label(t!("Globals"))
                        .small()
                        .ghost()
                        .on_click(cx.listener(|this, _, w, cx| this.open_env_dialog(EnvTarget::Globals, w, cx))),
                ),
        );
        if self.ws.environments.is_empty() {
            list = list.child(
                div()
                    .p_2()
                    .text_color(muted)
                    .child(t!("No environments yet")),
            );
        }
        for e in &self.ws.environments {
            let id = e.id;
            let is_active = active == Some(id);
            let v = view.clone();
            list = list.child(
                h_flex()
                    .id(SharedString::from(format!("env-{id}")))
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .cursor_pointer()
                    .when(is_active, |d| d.bg(theme.list_active))
                    .hover(|s| s.bg(theme.list_hover))
                    .on_click(cx.listener(move |this, _, w, cx| this.open_env_dialog(EnvTarget::Env(id), w, cx)))
                    .child({
                        // A radio mark: only one environment is in use at a time.
                        let tip = if is_active { t!("Turn off") } else { t!("Use this environment") };
                        div()
                            .id(SharedString::from(format!("env-on-{id}")))
                            .flex_none()
                            .size(px(14.))
                            .rounded_full()
                            .border_1()
                            .border_color(if is_active { theme.primary } else { theme.input })
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .when(is_active, |d| d.child(div().size(px(6.)).rounded_full().bg(theme.primary)))
                            .tooltip(move |w, cx| gpui_kit::component::tooltip::Tooltip::new(tip).build(w, cx))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.set_active_env(if is_active { None } else { Some(id) }, cx)
                            }))
                    })
                    .when_some(e.color.as_deref().and_then(palette::env_color), |d, c| d.child(env_dot(c, 8.)))
                    .child(div().flex_1().truncate().child(e.name.clone()))
                    .child(div().text_meta().text_color(muted).child(format!("{} var.", e.variables.len())))
                    .context_menu(move |menu, _, _| {
                        menu.item(PopupMenuItem::new(t!("Edit…")).icon(Lucide::Pencil).on_click(act(&v, move |this, w, cx| this.open_env_dialog(EnvTarget::Env(id), w, cx))))
                            .item(
                                PopupMenuItem::new(if is_active { t!("Turn off") } else { t!("Use this environment") })
                                    .icon(Lucide::Earth)
                                    .on_click(act(&v, move |this, _, cx| this.set_active_env(if is_active { None } else { Some(id) }, cx))),
                            )
                            .item(PopupMenuItem::new(t!("Duplicate")).icon(Lucide::CopyPlus).on_click(act(&v, move |this, _, cx| this.duplicate_env(id, cx))))
                            .item(PopupMenuItem::new(t!("Export…")).icon(Lucide::Download).on_click(act(&v, move |this, w, cx| this.export_env(id, w, cx))))
                            .separator()
                            .item(PopupMenuItem::new(t!("Delete…")).icon(Lucide::Trash).danger().on_click(act(&v, move |this, w, cx| this.confirm_delete_env(id, w, cx))))
                    }),
            );
        }
        list
    }

    fn render_history(&mut self, cx: &mut Cx) -> impl IntoElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let mut list = v_flex().px_1().pb_2();
        if self.ws.history.is_empty() {
            return list.child(div().p_3().text_color(muted).child(t!("Requests you send show up here.")));
        }
        list = list.child(
            h_flex().px_2().pb_1().child(div().flex_1()).child(
                crate::ui::btn("hist-clear")
                    .icon(Lucide::Trash)
                    .label(t!("Clear history"))
                    .xsmall()
                    .custom(danger_ghost(cx))
                    .on_click(cx.listener(|this, _, _, cx| this.clear_history(cx))),
            ),
        );
        let now = chrono::Utc::now();
        for h in self.ws.history.iter().take(300) {
            let id = h.id;
            let ago = now.signed_duration_since(h.at);
            let when = if ago.num_minutes() < 1 {
                t!("just now").to_string()
            } else if ago.num_hours() < 1 {
                t!("{n} min ago", n = ago.num_minutes())
            } else if ago.num_days() < 1 {
                t!("{n} h ago", n = ago.num_hours())
            } else {
                h.at.with_timezone(&chrono::Local).format("%d/%m %H:%M").to_string()
            };
            list = list.child(
                v_flex()
                    .id(SharedString::from(format!("hist-{id}")))
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|s| s.bg(theme.list_hover))
                    .on_click(cx.listener(move |this, _, w, cx| this.open_history(id, w, cx)))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                div()
                                    .w(crate::palette::badge_w(42.))
                                    .text_meta()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(req_badge(&h.request).1)
                                    .child(req_badge(&h.request).0),
                            )
                            .child(div().flex_1().truncate().child(h.request.url.clone())),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .pl(px(50.))
                            .text_meta()
                            .text_color(muted)
                            .child(match h.status {
                                Some(s) => div().text_color(status_color(s)).child(s.to_string()),
                                None => div().child("error"),
                            })
                            .child(format!("{} ms", h.duration_ms))
                            .child(when),
                    ),
            );
        }
        list
    }

    // ================= workspace =================

    fn render_workspace(&mut self, window: &mut Window, cx: &mut Cx) -> impl IntoElement {
        let theme = cx.theme();
        let (card_bg, border) = (theme.background, theme.border);
        div().size_full().pr_1().pb_1().child(
        v_flex()
            .size_full()
            .rounded(px(6.))
            .border_1()
            .border_color(border)
            .bg(card_bg)
            .overflow_hidden()
            .child(self.render_tabstrip(cx))
            .child(self.render_request_line(window, cx))
            .child(
                div().flex_1().min_h_0().child(if self.ws.settings.response_beside {
                    h_resizable("req-resp-side")
                        .child(
                            resizable_panel()
                                .size(px(480.))
                                .size_range(px(320.)..px(1400.))
                                .child(self.render_request_editor(window, cx)),
                        )
                        .child(resizable_panel().child(self.render_response(window, cx)))
                } else {
                    v_resizable("req-resp")
                        .child(
                            resizable_panel()
                                .size(px(300.))
                                .size_range(px(120.)..px(900.))
                                .child(self.render_request_editor(window, cx)),
                        )
                        .child(resizable_panel().child(self.render_response(window, cx)))
                }),
            ),
        )
    }

    fn render_tabstrip(&mut self, cx: &mut Cx) -> impl IntoElement {
        let view = cx.entity().downgrade();
        let n_tabs = self.tabs.len();
        let dragging = cx.has_active_drag();
        let can_reopen = !self.closed_tabs.is_empty();
        let theme = cx.theme();
        let border = theme.border;
        let mut strip = h_flex()
            .id("tabstrip")
            .flex_1()
            .min_w_0()
            .h_full()
            .px_2()
            .gap_1()
            .overflow_x_scroll();
        for (ix, t) in self.tabs.iter().enumerate() {
            let selected = ix == self.active;
            let v = view.clone();
            let saved_in = t.coll;
            let drag = crate::tab_drag::DragTab { from: ix, label: t.title().into(), badge: req_badge(&t.req), grab: Point::default() };
            let drop_side = self.tab_drop.filter(|(i, _)| *i == ix && dragging).map(|(_, a)| a);
            strip = strip.child(
                h_flex()
                    .id(SharedString::from(format!("tab-{}", t.uid)))
                    .relative()
                    .on_drag(drag, |d, grab, _, cx| {
                        let d = crate::tab_drag::DragTab { grab, ..d.clone() };
                        cx.new(|_| d)
                    })
                    .on_drag_move(cx.listener(move |this, ev: &DragMoveEvent<crate::tab_drag::DragTab>, _, cx| {
                        if !ev.bounds.contains(&ev.event.position) {
                            return;
                        }
                        let place = Some((ix, ev.event.position.x > ev.bounds.center().x));
                        if this.tab_drop != place {
                            this.tab_drop = place;
                            cx.notify();
                        }
                    }))
                    .on_drop(cx.listener(move |this, d: &crate::tab_drag::DragTab, _, cx| {
                        let after = this.tab_drop.is_some_and(|(i, a)| i == ix && a);
                        this.tab_drop = None;
                        let to = crate::tab_drag::reorder_to(d.from, ix, after);
                        this.move_tab(d.from, to, cx);
                    }))
                    .when_some(drop_side, |d, after| {
                        d.child(
                            div()
                                .absolute()
                                .top(px(4.))
                                .bottom(px(4.))
                                .w(px(2.))
                                .rounded_full()
                                .bg(theme.primary)
                                .map(|l| if after { l.right(px(-3.)) } else { l.left(px(-3.)) }),
                        )
                    })
                    .h(px(28.))
                    .pl_2p5()
                    .pr_1()
                    .gap_2()
                    .flex_shrink_0()
                    .max_w(px(240.))
                    .rounded(px(5.))
                    .cursor_pointer()
                    .when(selected, |d| d.bg(theme.secondary).font_weight(FontWeight::MEDIUM))
                    .when(!selected, |d| d.text_color(theme.muted_foreground).hover(|s| s.bg(theme.list_hover)))
                    .on_click(cx.listener(move |this, _, w, cx| this.select_tab(ix, w, cx)))
                    .on_mouse_up(
                        MouseButton::Middle,
                        cx.listener(move |this, _, w, cx| this.ask_close_tab(ix, w, cx)),
                    )
                    .context_menu(move |menu, _, _| {
                        menu.item(PopupMenuItem::new(t!("Close")).icon(IconName::Close).on_click(act(&v, move |this, w, cx| this.ask_close_tab(ix, w, cx))))
                            .item(PopupMenuItem::new(t!("Close others")).disabled(n_tabs < 2).on_click(act(&v, move |this, w, cx| this.ask_close_tabs(move |i| i != ix, w, cx))))
                            .item(PopupMenuItem::new(t!("Close to the right")).disabled(ix + 1 >= n_tabs).on_click(act(&v, move |this, w, cx| this.ask_close_tabs(move |i| i > ix, w, cx))))
                            .item(PopupMenuItem::new(t!("Close all")).on_click(act(&v, move |this, w, cx| this.ask_close_tabs(|_| true, w, cx))))
                            .separator()
                            .item(PopupMenuItem::new(t!("Duplicate tab")).icon(Lucide::CopyPlus).on_click(act(&v, move |this, w, cx| this.duplicate_tab(ix, w, cx))))
                            .when(saved_in.is_some(), |m| {
                                m.item(PopupMenuItem::new(t!("Rename…")).icon(Lucide::Pencil).on_click(act(&v, move |this, w, cx| {
                                    this.select_tab(ix, w, cx);
                                    this.open_name_dialog(NameDialog::RenameRequest, w, cx)
                                })))
                            })
                            .separator()
                            .item(PopupMenuItem::new(t!("Reopen last closed")).icon(Lucide::RotateCcw).disabled(!can_reopen).on_click(act(&v, |this, w, cx| this.reopen_tab(w, cx))))
                    })
                    .child(
                        div()
                            .text_meta()
                            .font_weight(FontWeight::BOLD)
                            .text_color(req_badge(&t.req).1)
                            .child(req_badge(&t.req).0),
                    )
                    .child(div().truncate().child(t.title()))
                    .when(t.dirty, |d| d.child(div().size(px(6.)).rounded_full().bg(theme.warning)))
                    .when(t.sending, |d| d.child(Spinner::new().xsmall().color(theme.muted_foreground)))
                    .child(
                        div()
                            .id(SharedString::from(format!("tab-close-{}", t.uid)))
                            .size(px(18.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_sm()
                            .text_color(theme.muted_foreground)
                            .hover(|s| s.bg(theme.secondary).text_color(theme.foreground))
                            .on_click(cx.listener(move |this, _, w, cx| {
                                cx.stop_propagation();
                                this.ask_close_tab(ix, w, cx);
                            }))
                            .child(Icon::new(IconName::Close).xsmall()),
                    ),
            );
        }
        let strip = strip.child(
            div().px_1().child(
                crate::ui::btn("tab-new")
                    .icon(IconName::Plus)
                    .ghost()
                    .small()
                    .tooltip(t!("New tab (Ctrl+T)"))
                    .on_click(cx.listener(|this, _, w, cx| this.new_tab(w, cx))),
            ),
        );
        h_flex().h(px(34.)).border_b_1().border_color(border).child(strip)
    }

    fn render_request_line(&mut self, window: &mut Window, cx: &mut Cx) -> impl IntoElement {
        let url_pop = self.render_url_pop(window, cx);
        let url_field = self
            .url_with_var_menu(Input::new(&self.url).appearance(false), window, cx)
            .id("url-field")
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, w, cx| this.url_hover(e.position, w, cx)))
            .on_hover(cx.listener(|this, hovered: &bool, w, cx| {
                if !*hovered {
                    this.url_left(w, cx);
                }
            }))
            .when_some(url_pop, |d, p| d.child(p));
        let missing = self.render_missing_vars(cx);
        let crumbs = self.render_breadcrumb(cx);
        let view = cx.entity().downgrade();
        let t = self.tab();
        let method = t.req.method;
        let kind = t.req.kind;
        let sending = t.sending;
        let in_coll = t.coll.is_some();
        let ws_open = t.ws_open();
        let ws_connecting = matches!(t.ws_info, WsInfo::Connecting);
        let (badge, badge_color) = req_badge(&t.req);
        let grpc_method = t.req.grpc.method.clone();
        let methods: Vec<reqster_core::grpc::MethodInfo> = match &t.schema {
            SchemaState::Ready(s) => s.methods(),
            _ => Vec::new(),
        };
        let schema_loading = matches!(t.schema, SchemaState::Loading);
        let theme = cx.theme();

        let kind_button = {
            let v = view.clone();
            crate::ui::btn("method")
                .label(if kind == RequestKind::Http { method.as_str() } else { badge })
                .ghost()
                .text_color(badge_color)
                .font_weight(FontWeight::BOLD)
                .dropdown_caret(true)
                .w(px(108.))
                .dropdown_menu(move |mut menu, _, _| {
                    for m in Method::ALL {
                        menu = menu.item(
                            colored_item(m.as_str(), method_color(m))
                                .checked(kind == RequestKind::Http && m == method)
                                .on_click(act(&v, move |this, w, cx| this.set_method(m, w, cx))),
                        );
                    }
                    menu.separator()
                        .item(
                            colored_item("WebSocket", palette::cyan())
                                .checked(kind == RequestKind::WebSocket)
                                .on_click(act(&v, |this, w, cx| this.set_kind(RequestKind::WebSocket, w, cx))),
                        )
                        .item(
                            colored_item(t!("Server-sent events (SSE)"), palette::teal())
                                .checked(kind == RequestKind::Sse)
                                .on_click(act(&v, |this, w, cx| this.set_kind(RequestKind::Sse, w, cx))),
                        )
                        .item(
                            colored_item("gRPC", palette::violet())
                                .checked(kind == RequestKind::Grpc)
                                .on_click(act(&v, |this, w, cx| this.set_kind(RequestKind::Grpc, w, cx))),
                        )
                        .item(
                            colored_item("Socket.IO", palette::pink())
                                .checked(kind == RequestKind::SocketIo)
                                .on_click(act(&v, |this, w, cx| this.set_kind(RequestKind::SocketIo, w, cx))),
                        )
                        .item(
                            colored_item("MQTT", palette::purple())
                                .checked(kind == RequestKind::Mqtt)
                                .on_click(act(&v, |this, w, cx| this.set_kind(RequestKind::Mqtt, w, cx))),
                        )
                })
        };

        let action: AnyElement = match kind {
            RequestKind::Http => if sending {
                crate::ui::btn("cancel")
                    .label(t!("Cancel"))
                    .danger()
                    .min_w(px(112.)).h(px(34.)).flex_none()
                    .on_click(cx.listener(|this, _, _, cx| this.cancel(cx)))
            } else {
                crate::ui::btn("send")
                    .icon(Lucide::SendHorizontal)
                    .label(t!("Send"))
                    .primary()
                    .min_w(px(112.)).h(px(34.)).flex_none()
                    .tooltip(t!("Send (Ctrl+Enter)"))
                    .on_click(cx.listener(|this, _, w, cx| this.send(w, cx)))
            }
            .into_any_element(),
            RequestKind::WebSocket | RequestKind::SocketIo | RequestKind::Mqtt => if ws_open {
                crate::ui::btn("ws-close")
                    .icon(Lucide::Unplug)
                    .label(if ws_connecting { t!("Cancel") } else { t!("Disconnect") })
                    .danger()
                    .min_w(px(112.)).h(px(34.)).flex_none()
                    .on_click(cx.listener(|this, _, _, cx| this.ws_disconnect(cx)))
            } else {
                crate::ui::btn("ws-open")
                    .icon(Lucide::Plug)
                    .label(t!("Connect"))
                    .primary()
                    .min_w(px(112.)).h(px(34.)).flex_none()
                    .tooltip(t!("Connect (Ctrl+Enter)"))
                    .on_click(cx.listener(|this, _, w, cx| this.ws_connect(w, cx)))
            }
            .into_any_element(),
            RequestKind::Sse => if ws_open {
                crate::ui::btn("sse-stop")
                    .icon(IconName::CircleX)
                    .label(if ws_connecting { t!("Cancel") } else { t!("Stop") })
                    .danger()
                    .min_w(px(112.)).h(px(34.)).flex_none()
                    .on_click(cx.listener(|this, _, _, cx| this.ws_disconnect(cx)))
            } else {
                crate::ui::btn("sse-open")
                    .icon(Lucide::Radio)
                    .label(t!("Listen"))
                    .primary()
                    .min_w(px(112.)).h(px(34.)).flex_none()
                    .tooltip(t!("Listen for events (Ctrl+Enter)"))
                    .on_click(cx.listener(|this, _, w, cx| this.sse_connect(w, cx)))
            }
            .into_any_element(),
            RequestKind::Grpc => if sending {
                crate::ui::btn("cancel")
                    .label(t!("Cancel"))
                    .danger()
                    .min_w(px(112.)).h(px(34.)).flex_none()
                    .on_click(cx.listener(|this, _, _, cx| this.cancel(cx)))
            } else {
                crate::ui::btn("invoke")
                    .icon(IconName::Play)
                    .label(t!("Invoke"))
                    .primary()
                    .min_w(px(112.)).h(px(34.)).flex_none()
                    .tooltip(t!("Invoke (Ctrl+Enter)"))
                    .on_click(cx.listener(|this, _, w, cx| this.send(w, cx)))
            }
            .into_any_element(),
        };

        let method_picker = (kind == RequestKind::Grpc).then(|| {
            let v = view.clone();
            let label = if schema_loading {
                t!("Loading methods…").to_string()
            } else if grpc_method.is_empty() {
                t!("Pick a method").to_string()
            } else {
                grpc_method.rsplit_once('/').map(|(svc, m)| {
                    let short = svc.rsplit('.').next().unwrap_or(svc);
                    format!("{short}/{m}")
                }).unwrap_or(grpc_method.clone())
            };
            if methods.is_empty() {
                // With no methods loaded, the first click asks the server for them
                // (or reads them from the .proto files) and the next one opens the list.
                return crate::ui::btn("grpc-method")
                    .label(label)
                    .ghost()
                    .w(px(240.))
                    .disabled(schema_loading)
                    .when(schema_loading, |b| b.cursor_default())
                    .tooltip(t!("Click to load the methods"))
                    .on_click(cx.listener(|this, _, w, cx| this.grpc_load_schema(w, cx)))
                    .into_any_element();
            }
            crate::ui::btn("grpc-method")
                .label(label)
                .ghost()
                .dropdown_caret(true)
                .w(px(240.))
                .dropdown_menu(move |mut menu, _, _| {
                    menu = menu.scrollable(true).max_h(px(420.));
                    if methods.is_empty() {
                        menu = menu.label(t!("No methods loaded yet"));
                    }
                    for m in &methods {
                        let full = m.full.clone();
                        menu = menu.item(
                            PopupMenuItem::new(format!("{}  · {}", m.full, m.kind_label()))
                                .checked(m.full == grpc_method)
                                .on_click(act(&v, move |this, w, cx| this.grpc_pick_method(full.clone(), w, cx))),
                        );
                    }
                    menu.separator().item(
                        PopupMenuItem::new(if methods.is_empty() { t!("Load methods") } else { t!("Reload methods") })
                            .on_click(act(&v, |this, w, cx| this.grpc_load_schema(w, cx))),
                    )
                })
                .into_any_element()
        });

        let divider = || div().flex_shrink_0().w(px(1.)).h(px(20.)).bg(theme.border);
        v_flex()
            .px_3()
            .pt_2p5()
            .pb_1()
            .gap_1()
            .when_some(crumbs, |d, c| d.child(div().mt(px(-4.)).child(c)))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        h_flex()
                            .flex_1()
                            .h(px(34.))
                            .px_1()
                            .gap_1()
                            .rounded(px(6.))
                            .border_1()
                            .border_color(theme.input)
                            .bg(theme.muted.opacity(0.5))
                            .child(kind_button)
                            .child(divider())
                            .child(url_field)
                            .when_some(method_picker, |d, p| d.child(divider()).child(p)),
                    )
                    .child(action)
                    .when(matches!(kind, RequestKind::Http | RequestKind::Sse), |d| {
                        d.child(
                            crate::ui::btn("code")
                                .icon(Lucide::CodeXml)
                                .outline()
                                .size(px(34.))
                                .tooltip(t!("Generate code for your language (Ctrl+Shift+C)"))
                                .on_click(cx.listener(|this, _, w, cx| this.open_code_dialog(w, cx))),
                        )
                    })
                    .child(
                        crate::ui::btn("save")
                            .icon(Lucide::Save)
                            .outline()
                            .size(px(34.))
                            .tooltip(if in_coll { t!("Save (Ctrl+S)") } else { t!("Save to a collection") })
                            .on_click(cx.listener(|this, _, w, cx| {
                                if !this.save_in_place(w, cx) {
                                    this.open_save_dialog(w, cx);
                                }
                            })),
                    )
                    .child({
                        let v = view.clone();
                        crate::ui::btn("more")
                            .icon(IconName::Ellipsis)
                            .ghost()
                            .dropdown_menu(move |menu, _, _| {
                                let menu = menu
                                    .item(PopupMenuItem::new(t!("Save as…")).icon(Lucide::Save).on_click(act(&v, |this, w, cx| this.open_save_dialog(w, cx))))
                                    .item(PopupMenuItem::new(t!("Request variables…")).icon(Lucide::Braces).on_click(act(&v, |this, w, cx| this.open_vars_dialog(w, cx))));
                                if matches!(kind, RequestKind::Http | RequestKind::Sse) {
                                    menu.item(PopupMenuItem::new(t!("Copy as cURL")).icon(IconName::SquareTerminal).on_click(act(&v, |this, w, cx| this.copy_curl(w, cx))))
                                } else {
                                    menu
                                }
                            })
                    }),
            )
            .when_some(missing, |d, m| d.child(m))
    }

    fn render_request_editor(&mut self, window: &mut Window, cx: &mut Cx) -> AnyElement {
        match self.tab().req.kind {
            RequestKind::WebSocket | RequestKind::SocketIo | RequestKind::Mqtt => self.render_ws_editor(window, cx).into_any_element(),
            RequestKind::Grpc => self.render_grpc_editor(window, cx).into_any_element(),
            RequestKind::Http | RequestKind::Sse => self.render_http_editor(window, cx).into_any_element(),
        }
    }

    fn render_http_editor(&mut self, _: &mut Window, cx: &mut Cx) -> impl IntoElement {
        let req = &self.tab().req;
        let on = |rows: &[reqster_core::model::KeyValue]| rows.iter().filter(|k| k.enabled && !k.key.trim().is_empty()).count();
        let n_params = on(&req.params) + req.path_vars.iter().filter(|k| !k.key.trim().is_empty()).count();
        let has_path_vars = !req.path_vars.is_empty();
        let n_headers = on(&req.headers);
        let auth_mark = if matches!(req.auth, reqster_core::model::Auth::Inherit | reqster_core::model::Auth::None) { Mark::Empty } else { Mark::Set };
        let body_mark = if req.body.has_content() { Mark::Set } else { Mark::Empty };
        let scripts_mark = if [&req.scripts.pre_request, &req.scripts.tests].iter().any(|s| !s.trim().is_empty()) { Mark::Set } else { Mark::Empty };
        let n_examples = req.examples.len();
        let with_examples = req.kind == RequestKind::Http;
        if !with_examples && self.req_section > 4 {
            self.req_section = 0;
        }
        let content: AnyElement = match self.req_section {
            0 if has_path_vars => {
                let muted = cx.theme().muted_foreground;
                v_flex()
                    .gap_2()
                    .child(div().text_meta().font_weight(FontWeight::MEDIUM).text_color(muted).child(t!("Query parameters")))
                    .child(self.params.clone())
                    .child(div().pt_3().text_meta().font_weight(FontWeight::MEDIUM).text_color(muted).child(t!("Path variables")))
                    .child(self.path_vars.clone())
                    .into_any_element()
            }
            0 => self.params.clone().into_any_element(),
            1 => self.render_request_auth(cx),
            2 => v_flex().gap_3().child(self.headers.clone()).child(self.render_auto_headers(cx)).into_any_element(),
            3 => self.render_body(cx).into_any_element(),
            4 => self.render_scripts(cx).into_any_element(),
            _ => self.render_docs_tab(cx),
        };
        let fills = self.req_section == 4
            || (self.req_section == 3 && matches!(self.tab().req.body.mode, BodyMode::Raw | BodyMode::GraphQl));
        let body: AnyElement = if fills {
            div().id("req-content").flex_1().min_h_0().py_2().child(content).into_any_element()
        } else {
            div()
                .id("req-content")
                .flex_1()
                .min_h_0()
                .py_2()
                .overflow_y_scrollbar()
                .child(content)
                .into_any_element()
        };
        v_flex()
            .size_full()
            .px_3()
            .child(
                TabBar::new("req-tabs")
                    .underline()
                    .small()
                    .selected_index(self.req_section)
                    .on_click(cx.listener(|this, ix: &usize, _, cx| {
                        this.req_section = *ix;
                        cx.notify();
                    }))
                    .child(itab_mark(Lucide::SlidersHorizontal, "Params", Mark::Count(n_params)))
                    .child(itab_mark(Lucide::KeyRound, t!("Authorization"), auth_mark))
                    .child(itab_mark(Lucide::List, t!("Headers"), Mark::Count(n_headers)))
                    .child(itab_mark(Lucide::Braces, t!("Body"), body_mark))
                    .child(itab_mark(Lucide::CodeXml, "Scripts", scripts_mark))
                    .when(with_examples, |b| b.child(itab_mark(Lucide::BookOpenText, "Docs", Mark::Count(n_examples)))),
            )
            .child(body)
    }

    /// Headers Reqster adds by itself, under the user's ones: the
    /// `Content-Type` follows the body type and can be turned off; the
    /// others are fixed, and a header with the same name replaces them.
    fn render_auto_headers(&mut self, cx: &mut Cx) -> impl IntoElement {
        let list = reqster_core::auto_headers::auto_headers(&self.tab().req);
        let open = self.auto_headers_open;
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let fg = theme.foreground;
        let border = theme.border;
        let toggle = h_flex()
            .id("auto-headers-toggle")
            .gap_1()
            .px_1()
            .items_center()
            .cursor_pointer()
            .text_meta()
            .font_weight(FontWeight::MEDIUM)
            .text_color(muted)
            .hover(move |d| d.text_color(fg))
            .child(Icon::new(if open { IconName::ChevronDown } else { IconName::ChevronRight }).xsmall())
            .child(t!("Automatic headers"))
            .child(div().text_color(muted.opacity(0.8)).child(list.len().to_string()))
            .on_click(cx.listener(|this, _, _, cx| {
                this.auto_headers_open = !this.auto_headers_open;
                cx.notify();
            }));
        let mut root = v_flex().gap_1().w_full().child(toggle);
        if !open {
            return root;
        }
        for (ix, h) in list.into_iter().enumerate() {
            let sent = h.sent();
            let name = h.name;
            let cell = |text: SharedString| {
                div()
                    .flex_1()
                    .min_w_0()
                    .h(px(26.))
                    .px_2()
                    .flex()
                    .items_center()
                    .rounded(px(5.))
                    .border_1()
                    .border_color(border.opacity(0.6))
                    .text_body()
                    .text_color(if sent { muted } else { muted.opacity(0.55) })
                    .when(!sent, |d| d.line_through())
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(text)
            };
            let lead = if h.can_turn_off {
                Checkbox::new(SharedString::from(format!("auto-h-{ix}")))
                    .cursor_pointer()
                    .checked(h.on)
                    .tooltip(if h.on { t!("Turn off to not send it") } else { t!("Turn on to send it") })
                    .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                        let t = this.tab_mut();
                        t.req.set_auto_header(name, *checked);
                        t.dirty = true;
                        cx.notify();
                    }))
                    .into_any_element()
            } else {
                div()
                    .id(SharedString::from(format!("auto-lock-{ix}")))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(muted.opacity(0.7))
                    .child(Icon::new(Lucide::Lock).xsmall())
                    .tooltip(|w, cx| gpui_kit::component::tooltip::Tooltip::new(t!("Sent automatically.")).build(w, cx))
                    .into_any_element()
            };
            let note = if h.replaced {
                Some(t!("Replaced by your header"))
            } else if !h.on {
                Some(t!("Not sent"))
            } else {
                None
            };
            root = root.child(
                h_flex()
                    .gap_2()
                    .w_full()
                    .child(div().w(px(16.)).flex().justify_center().child(lead))
                    .child(cell(name.into()))
                    .child(cell(h.value.into()))
                    .child(
                        div()
                            .w(px(24.))
                            .when_some(note, |d, note| {
                                d.child(
                                    div()
                                        .id(SharedString::from(format!("auto-note-{ix}")))
                                        .flex()
                                        .justify_center()
                                        .text_color(muted.opacity(0.7))
                                        .child(Icon::new(Lucide::Info).xsmall())
                                        .tooltip(move |w, cx| gpui_kit::component::tooltip::Tooltip::new(note).build(w, cx)),
                                )
                            }),
                    ),
            );
        }
        root
    }

    /// Request scripts: the pre-request one and the tests one, in JavaScript.
    fn render_scripts(&mut self, cx: &mut Cx) -> impl IntoElement {
        let seg = seg_control(
            "script-tabs",
            &[(Lucide::Zap, t!("Before sending")), (Lucide::FlaskConical, t!("Tests"))],
            self.script_section,
            |this, ix, cx| this.set_script_section(ix, cx),
            cx,
        );
        let theme = cx.theme();
        let section = self.script_section;
        let view = cx.entity().downgrade();
        let snippets: &'static [(&'static str, &'static str)] = if section == 0 { PRE_SNIPPETS } else { TEST_SNIPPETS };
        let editor = if section == 0 { self.pre_script.clone() } else { self.test_script.clone() };
        v_flex()
            .size_full()
            .gap_2()
            .child(
                h_flex()
                    .gap_3()
                    .items_center()
                    .child(
                        div().w(px(250.)).child(seg),
                    )
                    .child(div().flex_1())
                    .child(
                        crate::ui::btn("snippets")
                            .icon(Icon::new(Lucide::CodeXml))
                            .label(t!("Snippets"))
                            .xsmall()
                            .ghost()
                            .dropdown_caret(true)
                            .dropdown_menu(move |menu, _, _| {
                                let mut menu = menu;
                                for (label, code) in snippets {
                                    let code: &'static str = code;
                                    menu = menu.item(PopupMenuItem::new(tr(*label)).on_click(act(&view, move |this, w, cx| this.insert_snippet(code, w, cx))));
                                }
                                menu
                            }),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(theme.border)
                    .overflow_hidden()
                    .child(Editor::new(&editor).h(relative(1.))),
            )
    }

    fn render_body(&mut self, cx: &mut Cx) -> impl IntoElement {
        let view = cx.entity().downgrade();
        let body = &self.tab().req.body;
        let mode = body.mode;
        let lang = body.raw_lang;
        // Name and size of the chosen file, or a warning if it is not there.
        let path = body.binary_path.trim();
        let binary_info: Option<String> = (mode == BodyMode::Binary && !path.is_empty() && !path.contains("{{")).then(|| {
            match std::fs::metadata(path) {
                Ok(m) if m.is_file() => {
                    let name = std::path::Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    format!("{name} · {}", human_size(m.len() as usize))
                }
                _ => t!("There is no file at that path.").to_string(),
            }
        });
        let labels: Vec<&'static str> = BodyMode::ALL
            .iter()
            .map(|m| match m {
                BodyMode::None => t!("None"),
                other => other.label(),
            })
            .collect();
        let selected = BodyMode::ALL.iter().position(|m| *m == mode).unwrap_or(0);
        let mut modes = h_flex().w_full().gap_2().items_center().child(seg_text(
            "body-modes",
            &labels,
            selected,
            |this, ix, w, cx| this.set_body_mode(BodyMode::ALL[ix], w, cx),
            cx,
        ));
        if mode == BodyMode::Raw {
            modes = modes.child(
                crate::ui::btn("raw-lang")
                    .label(lang.label())
                    .xsmall()
                    .outline()
                    .dropdown_caret(true)
                    .tooltip(t!("Content type"))
                    .dropdown_menu(move |mut menu, _, _| {
                        for l in RawLang::ALL {
                            menu = menu.item(
                                PopupMenuItem::new(l.label())
                                    .checked(l == lang)
                                    .on_click(act(&view, move |this, _, cx| this.set_raw_lang(l, cx))),
                            );
                        }
                        menu
                    }),
            );
        }
        let can_format = (mode == BodyMode::Raw && matches!(lang, RawLang::Json | RawLang::Xml | RawLang::Html))
            || mode == BodyMode::GraphQl;
        if can_format {
            modes = modes.child(div().flex_1()).child(
                crate::ui::btn("body-format")
                    .icon(Lucide::WandSparkles)
                    .label(t!("Format"))
                    .xsmall()
                    .ghost()
                    .tooltip(match (mode, lang) {
                        (BodyMode::GraphQl, _) => t!("Tidy the variables JSON (Ctrl+Shift+F)"),
                        (_, RawLang::Json) => t!("Indent the JSON (Ctrl+Shift+F)"),
                        _ => t!("One tag per line, indented (Ctrl+Shift+F)"),
                    })
                    .on_click(cx.listener(|this, _, w, cx| this.format_body(w, cx))),
            );
        }
        let content: AnyElement = match mode {
            BodyMode::None => div().into_any_element(),
            BodyMode::Raw => div().flex_1().min_h(px(120.)).child(Editor::new(&self.raw).h(relative(1.))).into_any_element(),
            BodyMode::UrlEncoded | BodyMode::FormData => v_flex()
                .gap_1()
                .when(mode == BodyMode::FormData, |d| {
                    d.child(field_label(t!("Use the clip to attach a file, or type @ and its path"), cx))
                })
                .child(self.form.clone())
                .into_any_element(),
            BodyMode::Binary => v_flex()
                .gap_1()
                .child(field_label(t!("The file's content is sent as is"), cx))
                .child(
                    h_flex()
                        .gap_2()
                        .child(div().flex_1().child(Input::new(&self.binary)))
                        .child(
                            crate::ui::btn("binary-pick")
                                .icon(Lucide::FolderOpen)
                                .label(t!("Choose file…"))
                                .small()
                                .outline()
                                .on_click(cx.listener(|this, _, w, cx| this.pick_binary_file(w, cx))),
                        ),
                )
                .when_some(binary_info, |d, info| d.child(div().text_meta().text_color(cx.theme().muted_foreground).child(info)))
                .into_any_element(),
            BodyMode::GraphQl => v_flex()
                .flex_1()
                .min_h_0()
                .gap_1()
                .child(self.render_gql_schema_bar(cx))
                .child(field_label(t!("Query"), cx))
                .child(div().flex_1().min_h(px(100.)).child(Editor::new(&self.gql_query).h(relative(1.))))
                .child(field_label("Variables (JSON)", cx))
                .child(div().h(relative(0.3)).min_h(px(70.)).flex_none().child(Editor::new(&self.gql_vars).h(relative(1.))))
                .into_any_element(),
        };
        v_flex().size_full().gap_2().child(modes).child(content)
    }

    // ================= response =================

    fn render_response(&mut self, window: &mut Window, cx: &mut Cx) -> AnyElement {
        match self.tab().req.kind {
            RequestKind::Grpc => self.render_grpc_response(window, cx).into_any_element(),
            RequestKind::Http => self.render_http_response(window, cx).into_any_element(),
            _ => self.render_ws_response(window, cx).into_any_element(),
        }
    }

    fn render_http_response(&mut self, _: &mut Window, cx: &mut Cx) -> impl IntoElement {
        let tests_view = (self.resp_section == 1).then(|| self.render_test_results(cx));
        let tree_view = (self.resp_section == 0 && self.tree_view_active()).then(|| self.render_json_tree(cx)).flatten();
        let html_view = (self.resp_section == 0 && self.html_preview_active()).then(|| self.render_html_preview(cx));
        let hex = self.resp_hex;
        let binary_view = (self.resp_section == 0 && !hex && matches!(&self.tab().response, Some(RespState::Ok(r)) if r.is_binary()))
            .then(|| self.render_binary_body(cx));
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let examples_btn = self.examples_button(self.ws.settings.response_beside, cx);
        let shell = response_shell(self.ws.settings.response_beside, cx);
        let t = self.tab();
        if t.sending {
            return shell.child(
                loading_state(t!("Waiting for the response…"), cx)
                    .child(crate::ui::btn("cancel2").label(t!("Cancel")).small().outline().on_click(cx.listener(|this, _, _, cx| this.cancel(cx)))),
            );
        }
        let r = match &t.response {
            None => {
                return shell.child(
                    empty_state(IconName::Globe, t!("No response yet"), "", Some("Ctrl+Enter"), cx)
                        .when_some(examples_btn, |d, b| d.child(div().pt_2().child(b))),
                );
            }
            Some(RespState::Cancelled) => {
                return shell.child(empty_state(
                    IconName::CircleX,
                    t!("Request cancelled"),
                    t!("Press Send to try again."),
                    None,
                    cx,
                ));
            }
            Some(RespState::Err(e)) => {
                return shell.child(error_state(t!("The request could not be completed"), e.clone(), cx));
            }
            Some(RespState::Ok(r)) => r,
        };

        let status = r.status;
        let body_tab = match r.syntax() {
            "json" => t!("Body · JSON"),
            "html" if r.content_type().to_ascii_lowercase().contains("html") => t!("Body · HTML"),
            "html" => t!("Body · XML"),
            "javascript" => t!("Body · JavaScript"),
            "css" => t!("Body · CSS"),
            "yaml" => t!("Body · YAML"),
            _ => t!("Body"),
        };
        let binary = r.is_binary();
        let can_pretty = !binary && r.syntax() != "text";
        let pretty = self.ws.settings.pretty_response;
        let size = r.body.len();
        let headers = r.headers.clone();
        let cookies = r.cookies.clone();
        let keeps_cookies = t.coll.and_then(|c| self.ws.collection(c)).map_or(true, |c| c.keep_cookies);
        let sent = r.sent.clone();
        let final_url = r.final_url.clone();
        let redirects = r.redirects.clone();
        let resp_head = r.head_size();
        let sent_head = r.sent.head_size();
        let compressed = r.encoding().map(str::to_string).zip(r.wire_size);
        let (t_pass, t_fail, has_tests) = t
            .exchange
            .as_ref()
            .map(|e| (e.passed(), e.failed(), e.test_results().next().is_some() || e.script_errors().next().is_some()))
            .unwrap_or((0, 0, false));
        let example = t.example_view.clone();
        let is_http = t.req.kind == RequestKind::Http;
        let timing = example.is_none().then(|| timing_button(r, cx));
        let mut meta = vec![human_size(size)];
        if let Some((enc, wire)) = &compressed {
            meta.push(t!("{size} with {enc}", size = human_size(*wire), enc = enc).to_string());
        }
        if example.is_none() {
            meta.push(r.http_version.clone());
        }
        let is_json = r.syntax() == "json";
        let in_tree = tree_view.is_some();
        let is_html = r.is_html();
        let in_preview = html_view.is_some();
        let view_ix = if hex { 4 } else if in_tree { 2 } else if in_preview { 3 } else if pretty { 0 } else { 1 };
        // Beside there is less room, so buttons keep only their icon.
        let compact = self.ws.settings.response_beside;
        let stats = stats_row()
            .child(status_pill(format!("{} {}", status, r.status_text), status_color(status)))
            .when_some(example, |el, name| el.child(status_pill(t!("Example · {name}", name = name), palette::violet())))
            .when(has_tests, |el| {
                let (text, color) = if t_fail == 0 {
                    (t!("{n} of {n} tests passed", n = t_pass), palette::green())
                } else {
                    (t!("{failed} of {total} tests failed", failed = t_fail, total = t_pass + t_fail), palette::red())
                };
                el.child(status_pill(text, color))
            })
            .when_some(timing, |el, t| el.child(t))
            .child(meta_line(meta, cx))
            .child(div().flex_1())
            .when(is_html && self.resp_section == 0, |el| {
                el.child(
                    crate::ui::btn("resp-browser")
                        .icon(Lucide::ExternalLink)
                        .xsmall()
                        .ghost()
                        .tooltip(t!("Open the page in the browser"))
                        .on_click(cx.listener(|this, _, w, cx| this.open_response_in_browser(w, cx))),
                )
            })
            .when(binary && self.resp_section == 0, |el| {
                el.child(
                    crate::ui::btn("resp-open-file")
                        .icon(Lucide::ExternalLink)
                        .xsmall()
                        .ghost()
                        .tooltip(t!("Open it with the system app"))
                        .on_click(cx.listener(|this, _, w, cx| this.open_response_file(w, cx))),
                )
            })
            .when((!binary || hex) && !in_preview && self.resp_section == 0, |el| {
                el.child(
                    crate::ui::btn("resp-find")
                        .icon(IconName::Search)
                        .xsmall()
                        .ghost()
                        .tooltip(if in_tree { t!("Filter the tree") } else { t!("Search the response (Ctrl+F)") })
                        .on_click(cx.listener(|this, _, w, cx| this.open_response_search(w, cx))),
                )
            })
            .when(self.resp_section == 0, |el| {
                el.child(
                    h_flex()
                        .gap_0p5()
                        .p_0p5()
                        .rounded_md()
                        .bg(cx.theme().muted)
                        .when(binary, |el| {
                            el.child(
                                crate::ui::btn("resp-file")
                                    .icon(IconName::Eye)
                                    .label(t!("Preview"))
                                    .xsmall()
                                    .ghost()
                                    .selected(!hex)
                                    .on_click(cx.listener(|this, _, w, cx| this.set_response_view(5, w, cx))),
                            )
                        })
                        .when(!binary && !can_pretty, |el| {
                            el.child(
                                crate::ui::btn("resp-text")
                                    .label(t!("Text"))
                                    .xsmall()
                                    .ghost()
                                    .selected(!hex)
                                    .on_click(cx.listener(|this, _, w, cx| this.set_response_view(5, w, cx))),
                            )
                        })
                        .when(can_pretty, |el| el.child(
                            crate::ui::btn("resp-pretty")
                                .label(t!("Pretty"))
                                .xsmall()
                                .ghost()
                                .selected(view_ix == 0)
                                .tooltip(t!("Tidy and colored"))
                                .on_click(cx.listener(|this, _, w, cx| this.set_response_view(0, w, cx))),
                        ))
                        .when(can_pretty, |el| el.child(
                            crate::ui::btn("resp-raw")
                                .label(t!("Raw"))
                                .xsmall()
                                .ghost()
                                .selected(view_ix == 1)
                                .tooltip(t!("The exact text the server sent"))
                                .on_click(cx.listener(|this, _, w, cx| this.set_response_view(1, w, cx))),
                        ))
                        .when(is_json, |el| {
                            el.child(
                                crate::ui::btn("resp-tree")
                                    .icon(Lucide::ListTree)
                                    .label(t!("Tree"))
                                    .xsmall()
                                    .ghost()
                                    .selected(view_ix == 2)
                                    .on_click(cx.listener(|this, _, w, cx| this.set_response_view(2, w, cx))),
                            )
                        })
                        .when(is_html, |el| {
                            el.child(
                                crate::ui::btn("resp-preview")
                                    .icon(IconName::Eye)
                                    .label(t!("Preview"))
                                    .xsmall()
                                    .ghost()
                                    .selected(view_ix == 3)
                                    .tooltip(t!("Shows the page with its format"))
                                    .on_click(cx.listener(|this, _, w, cx| this.set_response_view(3, w, cx))),
                            )
                        }),
                )
                .child(div().w(px(8.)))
            })
            .when_some(examples_btn, |el, b| el.child(b))
            .when(is_http && !binary && t.example_view.is_none(), |el| {
                el.child(
                    crate::ui::btn("save-example")
                        .icon(Lucide::BookmarkPlus)
                        .when(!compact, |b| b.label(t!("Save as example")))
                        .xsmall()
                        .ghost()
                        .on_click(cx.listener(|this, _, w, cx| this.open_name_dialog(NameDialog::SaveExample, w, cx))),
                )
            })
            .child(
                crate::ui::btn("copy-resp")
                    .icon(IconName::Copy)
                    .when(!compact, |b| b.label(t!("Copy")))
                    .when(compact, |b| b.tooltip(t!("Copy the response")))
                    .xsmall()
                    .ghost()
                    .on_click(cx.listener(|this, _, w, cx| this.copy_response(w, cx))),
            )
            .child({
                let v = cx.entity().downgrade();
                let body = self.resp_section == 0;
                crate::ui::btn("resp-more").icon(IconName::Ellipsis).xsmall().ghost().tooltip(t!("More options")).dropdown_menu(move |menu, _, _| {
                    menu.when(body, |m| {
                        m.item(
                            PopupMenuItem::new(t!("Hex view"))
                                .icon(Lucide::Binary)
                                .checked(hex)
                                .on_click(act(&v, move |this, w, cx| this.set_response_view(if hex { 5 } else { 4 }, w, cx))),
                        )
                        .separator()
                    })
                    .item(PopupMenuItem::new(t!("Save to file…")).icon(Lucide::Download).on_click(act(&v, |this, w, cx| this.save_response_file(w, cx))))
                })
            });

        let fills_body = (self.resp_section == 0 && (in_tree || binary_view.is_some())) || matches!(self.resp_section, 2 | 4);
        let content: AnyElement = match self.resp_section {
            0 if binary_view.is_some() => binary_view.unwrap_or_else(|| div().into_any_element()),
            0 if in_tree => tree_view.unwrap_or_else(|| div().into_any_element()),
            0 if in_preview => html_view.unwrap_or_else(|| div().into_any_element()),
            0 => div()
                .size_full()
                .child(Editor::new(&self.resp_body).readonly(true).h(relative(1.)))
                .into_any_element(),
            1 => tests_view.unwrap_or_else(|| div().into_any_element()),
            2 => {
                let raw = self.headers_raw;
                let strip = self
                    .raw_strip("hdr", raw, t!("Table"), t!("{n} headers, {size}", n = headers.len(), size = human_size(resp_head)).into(), cx)
                    .into_any_element();
                let view = if raw {
                    div().size_full().child(Editor::new(&self.raw_view).readonly(true).h(relative(1.))).into_any_element()
                } else {
                    div()
                        .id("resp-h-scroll")
                        .size_full()
                        .overflow_y_scrollbar()
                        .child(kv_list_with("resp-h", headers, Vec::new(), false, cx))
                        .into_any_element()
                };
                v_flex().size_full().child(strip).child(div().flex_1().min_h_0().child(view)).into_any_element()
            }
            3 => {
                let strip = h_flex()
                    .gap_2()
                    .px_2()
                    .pb_2()
                    .text_meta()
                    .text_color(muted)
                    .when(!keeps_cookies, |d| {
                        d.child(gpui_kit::component::Icon::new(Lucide::CircleSlash).xsmall())
                            .child(t!("This collection does not save cookies."))
                    })
                    .child(div().flex_1())
                    .child(
                        crate::ui::btn("resp-manage-cookies")
                            .label(t!("Manage cookies"))
                            .xsmall()
                            .ghost()
                            .on_click(cx.listener(|this, _, w, cx| this.open_cookies_dialog(w, cx))),
                    );
                let list = if cookies.is_empty() {
                    div().p_2().text_color(muted).child(t!("The response has no cookies.")).into_any_element()
                } else {
                    kv_list(
                        "resp-c",
                        cookies
                            .into_iter()
                            .map(|c| {
                                let mut extra = vec![];
                                if !c.domain.is_empty() {
                                    extra.push(t!("domain {value}", value = c.domain).to_string());
                                }
                                if !c.path.is_empty() {
                                    extra.push(t!("path {value}", value = c.path).to_string());
                                }
                                if c.http_only {
                                    extra.push("HttpOnly".into());
                                }
                                if c.secure {
                                    extra.push("Secure".into());
                                }
                                let v = if extra.is_empty() { c.value } else { format!("{}   ({})", c.value, extra.join(", ")) };
                                (c.name, v)
                            })
                            .collect(),
                        cx,
                    )
                    .into_any_element()
                };
                v_flex().size_full().child(strip).child(div().flex_1().min_h_0().child(list)).into_any_element()
            }
            _ => {
                let raw = self.sent_raw;
                let info = if sent.body_len > 0 {
                    t!("{head} of headers, {body} of body", head = human_size(sent_head), body = human_size(sent.body_len))
                } else {
                    t!("{head} of headers, no body", head = human_size(sent_head))
                };
                let strip = self.raw_strip("sent", raw, t!("Details"), info.into(), cx).into_any_element();
                let view = if raw {
                    div().size_full().child(Editor::new(&self.raw_view).readonly(true).h(relative(1.))).into_any_element()
                } else {
                    let heading = |text: SharedString| {
                        h_flex().pt_3().pb_1().px_1().gap_2().text_meta().font_weight(FontWeight::SEMIBOLD).text_color(muted).child(text)
                    };
                    let mut rows = vec![(t!("Method").to_string(), sent.method.clone()), ("URL".to_string(), sent.url.clone())];
                    if final_url != sent.url {
                        rows.push((t!("Final URL").into(), final_url));
                    }
                    let notes: Vec<Option<SharedString>> =
                        sent.headers.iter().map(|(k, _)| sent.is_auto(k).then(|| SharedString::from(t!("auto")))).collect();
                    let n_sent = sent.headers.len();
                    let body_lines = sent.body_text().lines().count().clamp(1, 12);
                    let mut col = v_flex()
                        .pb_2()
                        .pr_3()
                        .child(kv_list_with("resp-s", rows, Vec::new(), false, cx))
                        .child(
                            heading(t!("Headers ({n})", n = n_sent).into()).child(div().flex_1()).child(
                                crate::ui::btn("sent-headers-copy")
                                    .icon(IconName::Copy)
                                    .label(t!("Copy all"))
                                    .xsmall()
                                    .ghost()
                                    .on_click(cx.listener(|this, _, w, cx| {
                                        if let Some(RespState::Ok(r)) = &this.tab().response {
                                            copy_text(kv_text(&r.sent.headers), t!("Copied.").into(), w, cx);
                                        }
                                    })),
                            ),
                        )
                        .child(kv_list_with("resp-sh", sent.headers.clone(), notes, false, cx));
                    if sent.body_len > 0 {
                        col = col
                            .child(
                                heading(t!("Body ({size})", size = human_size(sent.body_len)).into()).child(div().flex_1()).child(
                                    crate::ui::btn("sent-body-copy")
                                        .icon(IconName::Copy)
                                        .label(t!("Copy"))
                                        .xsmall()
                                        .ghost()
                                        .on_click(cx.listener(|this, _, w, cx| {
                                            if let Some(RespState::Ok(r)) = &this.tab().response {
                                                copy_text(r.sent.body_text(), t!("Copied.").into(), w, cx);
                                            }
                                        })),
                                ),
                            )
                            .child(
                                div()
                                    .h(px(body_lines as f32 * 19. + 20.))
                                    .border_1()
                                    .border_color(cx.theme().border)
                                    .rounded_md()
                                    .overflow_hidden()
                                    .child(Editor::new(&self.sent_body_view).readonly(true).h(relative(1.))),
                            );
                    }
                    if !redirects.is_empty() {
                        let rows = redirects
                            .iter()
                            .map(|r| (format!("{} {}", r.status, reqster_core::model::reason_phrase(r.status)), format!("{}  →  {}", r.from, r.to)))
                            .collect();
                        col = col
                            .child(heading(t!("Redirects ({n})", n = redirects.len()).into()))
                            .child(kv_list_with("resp-sr", rows, Vec::new(), false, cx));
                    }
                    div().id("resp-s-scroll").size_full().overflow_y_scrollbar().child(col).into_any_element()
                };
                v_flex().size_full().child(strip).child(div().flex_1().min_h_0().child(view)).into_any_element()
            }
        };
        let n_headers = r.headers.len();
        let n_cookies = r.cookies.len();
        shell
            .gap_1()
            .child(stats)
            .child(
                TabBar::new("resp-tabs")
                    .underline()
                    .small()
                    .selected_index(self.resp_section)
                    .on_click(cx.listener(|this, ix: &usize, w, cx| {
                        this.resp_section = *ix;
                        this.refresh_raw_views(w, cx);
                        cx.notify();
                    }))
                    .child(itab(Lucide::Braces, body_tab))
                    .child(itab(Lucide::FlaskConical, if has_tests { t!("Tests ({passed}/{total})", passed = t_pass, total = t_pass + t_fail) } else { t!("Tests").into() }))
                    .child(itab(Lucide::List, t!("Headers ({n})", n = n_headers)))
                    .child(itab(Lucide::Cookie, format!("Cookies ({n_cookies})")))
                    .child(itab(Lucide::FileOutput, t!("Sent request"))),
            )
            .child(if fills_body {
                div().flex_1().min_h_0().pt_1().pb_2().child(content).into_any_element()
            } else {
                div().id("resp-content").flex_1().min_h_0().pb_2().overflow_y_scrollbar().child(content).into_any_element()
            })
    }
}

impl Reqster {
    /// Bar over the headers or the sent request: what it holds on the left,
    /// and the switch between the readable view and Raw, with Copy for Raw.
    fn raw_strip(&self, id: &'static str, raw: bool, plain: &'static str, info: SharedString, cx: &mut Cx) -> Div {
        let headers = id == "hdr";
        let set = move |this: &mut Reqster, on: bool| {
            if headers {
                this.headers_raw = on;
            } else {
                this.sent_raw = on;
            }
        };
        h_flex()
            .gap_2()
            .px_1()
            .pb_1()
            .text_meta()
            .text_color(cx.theme().muted_foreground)
            .child(info)
            .child(div().flex_1())
            // In the details of the sent request each part has its own Copy.
            .when(raw || headers, |d| {
                d.child(
                    crate::ui::btn(SharedString::from(format!("{id}-raw-copy")))
                        .icon(IconName::Copy)
                        .label(if raw { t!("Copy") } else { t!("Copy all") })
                        .xsmall()
                        .ghost()
                        .on_click(cx.listener(move |this, _, w, cx| {
                            if let Some(RespState::Ok(r)) = &this.tab().response {
                                let text = match (headers, raw) {
                                    (true, true) => r.raw(),
                                    (true, false) => kv_text(&r.headers),
                                    _ => r.sent.raw(&r.http_version),
                                };
                                copy_text(text, t!("Copied.").into(), w, cx);
                            }
                        })),
                )
            })
            .child(
                h_flex()
                    .gap_0p5()
                    .p_0p5()
                    .rounded_md()
                    .bg(cx.theme().muted)
                    .child(
                        crate::ui::btn(SharedString::from(format!("{id}-plain")))
                            .label(plain)
                            .xsmall()
                            .ghost()
                            .selected(!raw)
                            .on_click(cx.listener(move |this, _, w, cx| {
                                set(this, false);
                                this.refresh_raw_views(w, cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        crate::ui::btn(SharedString::from(format!("{id}-raw")))
                            .label(t!("Raw"))
                            .xsmall()
                            .ghost()
                            .selected(raw)
                            .tooltip(t!("As HTTP text, the way it travels"))
                            .on_click(cx.listener(move |this, _, w, cx| {
                                set(this, true);
                                this.refresh_raw_views(w, cx);
                                cx.notify();
                            })),
                    ),
            )
    }
}

/// Response panel frame: with the divider on top, or on the
/// left when the response is beside.
pub(crate) fn response_shell(beside: bool, cx: &mut Cx) -> Div {
    let border = cx.theme().border;
    v_flex()
        .size_full()
        .relative()
        .when(beside, |d| d.border_l_1())
        .when(!beside, |d| d.border_t_1())
        .border_color(border)
        .px_3()
        .pt_2()
        // Where the response goes, in the corner of its own panel.
        .child(
            div().absolute().top(px(12.)).right(px(10.)).child(
                crate::ui::btn("layout-toggle")
                    .icon(if beside { Lucide::PanelBottom } else { Lucide::PanelRight })
                    .ghost()
                    .xsmall()
                    .tooltip(if beside { t!("Show the response below") } else { t!("Show the response beside") })
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_response_beside(cx))),
            ),
        )
}

impl Reqster {
    /// Result of the scripts from the last send: tests, console and
    /// saved variables.
    fn render_test_results(&mut self, cx: &mut Cx) -> AnyElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let Some(ex) = self.tab().exchange.as_ref().filter(|e| e.has_scripts()) else {
            return empty_state(
                IconName::SquareTerminal,
                t!("This request has no tests"),
                t!("Write them in the Scripts tab with rq.test, or pick a snippet."),
                None,
                cx,
            )
            .into_any_element();
        };
        let section = |title: &'static str| {
            div()
                .pt_3()
                .pb_1()
                .text_meta()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(muted)
                .child(title)
        };
        let mut col = v_flex().py_1();
        let tests: Vec<_> = ex.test_results().cloned().collect();
        let errors: Vec<(String, String)> = ex.script_errors().map(|(a, b)| (a.to_string(), b.to_string())).collect();
        if tests.is_empty() && errors.is_empty() {
            col = col.child(div().py_1().text_color(muted).child(t!("The scripts ran without recording any tests.")));
        }
        for t in tests {
            let (icon, color) = if t.skipped {
                (IconName::Minus, muted)
            } else if t.passed {
                (IconName::CircleCheck, palette::green())
            } else {
                (IconName::CircleX, palette::red())
            };
            col = col.child(
                h_flex()
                    .items_start()
                    .gap_2()
                    .py_1p5()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(div().pt(px(2.)).text_color(color).child(Icon::new(icon).small()))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().child(t.name.clone()))
                            .when_some(t.error.clone().filter(|_| !t.passed), |el, e| {
                                el.child(div().text_meta().text_color(theme.danger).child(e))
                            })
                            .when(t.skipped, |el| el.child(div().text_meta().text_color(muted).child(t!("skipped")))),
                    ),
            );
        }
        for (src, e) in errors {
            col = col.child(
                h_flex()
                    .items_start()
                    .gap_2()
                    .py_1p5()
                    .child(div().pt(px(2.)).text_color(theme.danger).child(Icon::new(IconName::TriangleAlert).small()))
                    .child(
                        v_flex()
                            .flex_1()
                            .child(div().child(t!("Error in the {src} script", src = src)))
                            .child(div().text_meta().text_color(theme.danger).child(e)),
                    ),
            );
        }
        if !ex.changes.is_empty() || !ex.warnings.is_empty() {
            col = col.child(section(t!("Saved variables")));
            let mut seen: Vec<(String, &'static str)> = Vec::new();
            for c in ex.changes.iter().rev() {
                let key = (c.key.clone(), c.scope.label());
                if seen.contains(&key) {
                    continue;
                }
                seen.push(key);
                let v = match &c.value {
                    Some(v) if v.chars().count() > 80 => format!("{}…", v.chars().take(80).collect::<String>()),
                    Some(v) => v.clone(),
                    None => t!("(deleted)").into(),
                };
                col = col.child(
                    h_flex()
                        .gap_2()
                        .py_1()
                        .items_center()
                        .child(Icon::new(Lucide::Variable).small().text_color(palette::accent()))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(c.key.clone()))
                        .child(div().text_meta().text_color(muted).child(t!("in {scope}", scope = c.scope.label())))
                        .child(div().flex_1().min_w_0().truncate().text_color(muted).child(v)),
                );
            }
            for w in &ex.warnings {
                col = col.child(div().py_1().text_meta().text_color(theme.warning).child(w.clone()));
            }
        }
        let logs: Vec<_> = ex.logs().cloned().collect();
        if !logs.is_empty() {
            col = col.child(section(t!("Console")));
            let mut box_ = v_flex()
                .p_2()
                .gap_0p5()
                .rounded(px(6.))
                .bg(theme.muted.opacity(0.6))
                .font_family("monospace")
                .text_meta();
            for l in logs {
                let color = match l.level.as_str() {
                    "warn" => theme.warning,
                    "error" => theme.danger,
                    _ => theme.foreground,
                };
                box_ = box_.child(div().text_color(color).child(l.text));
            }
            col = col.child(box_);
        }
        col.into_any_element()
    }
}

const PRE_SNIPPETS: &[(&str, &str)] = &[
    (tk!("Save the current time in a variable"), "rq.variables.set(\"now\", new Date().toISOString());"),
    (tk!("Add a header"), "rq.request.headers.upsert({ key: \"X-Request-Id\", value: String(Date.now()) });"),
    (tk!("Log the URL to the console"), "console.log(rq.request.url.toString());"),
    (tk!("Sign the body with HMAC SHA-256"), "const CryptoJS = require(\"crypto-js\");\nconst body = rq.request.body ? rq.request.body.toString() : \"\";\nconst signature = CryptoJS.HmacSHA256(body, rq.environment.get(\"secret\")).toString(CryptoJS.enc.Hex);\nrq.request.headers.upsert({ key: \"X-Signature\", value: signature });"),
    (tk!("Save tomorrow's date with moment"), "const moment = require(\"moment\");\nrq.variables.set(\"tomorrow\", moment().add(1, \"day\").format(\"YYYY-MM-DD\"));"),
];

const TEST_SNIPPETS: &[(&str, &str)] = &[
    (tk!("Status is 200"), "rq.test(\"Status is 200\", function () {\n    rq.response.to.have.status(200);\n});"),
    (tk!("Responds in under 500 ms"), "rq.test(\"Responds in under 500 ms\", function () {\n    rq.expect(rq.response.responseTime).to.be.below(500);\n});"),
    (tk!("A JSON field has a value"), "rq.test(\"Field id is 1\", function () {\n    const data = rq.response.json();\n    rq.expect(data.id).to.eql(1);\n});"),
    (tk!("The body contains some text"), "rq.test(\"Body contains 'ok'\", function () {\n    rq.expect(rq.response.text()).to.include(\"ok\");\n});"),
    (tk!("A header is present"), "rq.test(\"Responds with Content-Type\", function () {\n    rq.response.to.have.header(\"Content-Type\");\n});"),
    (tk!("Save a field to the environment"), "const data = rq.response.json();\nrq.environment.set(\"token\", data.token);"),
    (tk!("Check the body against a JSON schema"), "const tv4 = require(\"tv4\");\nconst schema = { type: \"object\", required: [\"id\"] };\nrq.test(\"Body matches the schema\", function () {\n    rq.expect(tv4.validate(rq.response.json(), schema)).to.be.true;\n});"),
];

/// Copies text and says what was copied.
pub(crate) fn copy_text(text: String, note: SharedString, window: &mut Window, cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_string(text));
    window.toast(note, cx);
}

/// Name and value rows, as `Name: value` lines.
pub(crate) fn kv_text(rows: &[(String, String)]) -> String {
    rows.iter().map(|(k, v)| format!("{k}: {v}")).collect::<Vec<_>>().join("\n")
}

/// Read only list of names and values (response headers, cookies,
/// the sent request). Each row copies its value from a button shown
/// on hover, and its right click menu copies the name, the value,
/// the row or the whole list.
pub(crate) fn kv_list(id: &str, rows: Vec<(String, String)>, cx: &App) -> impl IntoElement {
    kv_list_with(id, rows, Vec::new(), true, cx)
}

/// Like [`kv_list`], with a small note beside some names (`notes` goes by
/// row) and the "Copy all" button only when `copy_all`.
pub(crate) fn kv_list_with(
    id: &str,
    rows: Vec<(String, String)>,
    notes: Vec<Option<SharedString>>,
    copy_all: bool,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let all: Rc<String> = Rc::new(kv_text(&rows));
    let head = (copy_all && !rows.is_empty()).then(|| {
        let all = all.clone();
        h_flex().justify_end().pb_1().child(
            crate::ui::btn(SharedString::from(format!("{id}-copy-all")))
                .icon(IconName::Copy)
                .label(t!("Copy all"))
                .xsmall()
                .ghost()
                .on_click(move |_, w, cx| copy_text(all.to_string(), t!("Copied.").into(), w, cx)),
        )
    });
    let hover = theme.list_hover;
    let border = theme.border;
    let muted = theme.muted_foreground;
    let tag_bg = theme.muted;
    v_flex()
        .id(SharedString::from(id.to_string()))
        .py_1()
        .children(head)
        .children(rows.into_iter().enumerate().map(move |(ix, (k, v))| {
            let note = notes.get(ix).cloned().flatten();
            let group = SharedString::from(format!("{id}-row-{ix}"));
            let (k2, v2, all2) = (k.clone(), v.clone(), all.clone());
            let v_btn = v.clone();
            h_flex()
                .id(group.clone())
                .group(group.clone())
                .items_start()
                .gap_3()
                .py_1()
                .px_1()
                .rounded_sm()
                .border_b_1()
                .border_color(border)
                .hover(|d| d.bg(hover))
                .child(
                    h_flex()
                        .w(px(220.))
                        .flex_shrink_0()
                        .items_start()
                        .gap_1p5()
                        .child(div().min_w_0().font_weight(FontWeight::SEMIBOLD).child(k))
                        .when_some(note, |d, n| {
                            d.child(
                                div()
                                    .flex_none()
                                    .mt(px(1.))
                                    .px_1()
                                    .rounded_sm()
                                    .bg(tag_bg)
                                    .text_meta()
                                    .text_color(muted)
                                    .child(n),
                            )
                        }),
                )
                .child(div().flex_1().min_w_0().text_color(muted).child(v))
                .child(
                    div().flex_none().invisible().group_hover(group.clone(), |d| d.visible()).child(
                        crate::ui::btn(SharedString::from(format!("{group}-copy")))
                            .icon(IconName::Copy)
                            .xsmall()
                            .ghost()
                            .tooltip(t!("Copy value"))
                            .on_click(move |_, w, cx| copy_text(v_btn.clone(), t!("Value copied.").into(), w, cx)),
                    ),
                )
                .context_menu(move |menu, _, _| {
                    let (k, v, all) = (k2.clone(), v2.clone(), all2.clone());
                    let (k1, v1) = (k.clone(), v.clone());
                    menu.item(PopupMenuItem::new(t!("Copy value")).icon(IconName::Copy).on_click(move |_, w, cx| {
                        copy_text(v1.clone(), t!("Value copied.").into(), w, cx)
                    }))
                    .item(PopupMenuItem::new(t!("Copy name")).on_click(move |_, w, cx| {
                        copy_text(k1.clone(), t!("Name copied.").into(), w, cx)
                    }))
                    .item(PopupMenuItem::new(t!("Copy row")).on_click(move |_, w, cx| {
                        copy_text(format!("{k}: {v}"), t!("Copied.").into(), w, cx)
                    }))
                    .separator()
                    .item(PopupMenuItem::new(t!("Copy all")).on_click(move |_, w, cx| {
                        copy_text(all.to_string(), t!("Copied.").into(), w, cx)
                    }))
                })
        }))
}

// ================= dialogs =================

#[derive(Clone, Copy)]
pub enum NameDialog {
    NewCollection,
    Rename(Uuid),
    RenameRequest,
    NewFolder(Uuid),
    RenameFolder(Uuid, Uuid),
    /// Request saved in a collection: (collection, request).
    RenameItem(Uuid, Uuid),
    /// Save the current response as an example of the request.
    SaveExample,
    RenameExample(Uuid),
}

pub(crate) fn footer(view: &WeakEntity<Reqster>, ok: &'static str, f: impl Fn(&mut Reqster, &mut Window, &mut Context<Reqster>) -> bool + 'static) -> impl IntoElement {
    let view = view.clone();
    h_flex()
        .gap_2()
        .justify_end()
        .w_full()
        .child(crate::ui::btn("dlg-cancel").label(t!("Cancel")).on_click(|_, w, cx| w.close_dialog(cx)))
        .child(crate::ui::btn("dlg-ok").label(ok).primary().on_click(move |_, w, cx| {
            let close = view.update(cx, |this, cx| f(this, w, cx)).unwrap_or(true);
            if close {
                w.close_dialog(cx);
            }
        }))
}

impl Reqster {
    pub fn open_import_dialog(&mut self, window: &mut Window, cx: &mut Cx) {
        self.dlg_text.update(cx, |s, cx| s.set_value("", window, cx));
        let view = cx.entity().downgrade();
        let text = self.dlg_text.clone();
        window.open_dialog(cx, move |d, _, _| {
            let d = d.entrance(crate::ui::DIALOG_ENTRANCE);
            d.title(t!("Import"))
                .w(px(680.))
                .child(
                    v_flex()
                        .gap_2()
                        .child(Textarea::new(&text).h(px(280.)))
                        .child(
                            crate::ui::btn("imp-file")
                                .icon(Lucide::FileUp)
                                .label(t!("Choose file…"))
                                .small()
                                .on_click(act(&view, |this, w, cx| this.pick_import_file(w, cx))),
                        ),
                )
                .footer(footer(&view, t!("Import"), |this, w, cx| {
                    let t = this.dlg_text.read(cx).value().to_string();
                    match this.import_text(&t, w, cx) {
                        Ok(()) => true,
                        Err(e) => {
                            w.toast(t!("Could not import: {e}", e = e), cx);
                            false
                        }
                    }
                }))
        });
    }

    pub fn open_name_dialog(&mut self, kind: NameDialog, window: &mut Window, cx: &mut Cx) {
        let (title, current) = match kind {
            NameDialog::NewCollection => (t!("New collection"), String::new()),
            NameDialog::Rename(id) => (t!("Rename collection"), self.ws.collection(id).map(|c| c.name.clone()).unwrap_or_default()),
            NameDialog::RenameRequest => (t!("Rename request"), self.tab().req.name.clone()),
            NameDialog::RenameItem(cid, rid) => (
                t!("Rename request"),
                self.ws.collection(cid).and_then(|c| c.find(rid)).map(|i| i.name().to_string()).unwrap_or_default(),
            ),
            NameDialog::NewFolder(_) => (t!("New folder"), String::new()),
            NameDialog::RenameFolder(cid, fid) => (
                t!("Rename folder"),
                self.ws.collection(cid).and_then(|c| c.find(fid)).map(|i| i.name().to_string()).unwrap_or_default(),
            ),
            NameDialog::SaveExample => (t!("Save as example"), self.example_default_name()),
            NameDialog::RenameExample(id) => (
                t!("Rename example"),
                self.tab().req.examples.iter().find(|e| e.id == id).map(|e| e.name.clone()).unwrap_or_default(),
            ),
        };
        self.dlg_name.update(cx, |s, cx| {
            s.set_value(current, window, cx);
            s.focus(window, cx);
        });
        let view = cx.entity().downgrade();
        let name = self.dlg_name.clone();
        let accept: EnterAction = Rc::new(move |this: &mut Reqster, w: &mut Window, cx: &mut Context<Reqster>| {
            let n = this.dlg_name.read(cx).value().to_string();
            match kind {
                NameDialog::SaveExample => this.save_example(n, w, cx),
                NameDialog::RenameExample(id) => this.rename_example(id, n, cx),
                NameDialog::NewCollection => this.new_collection(n, cx),
                NameDialog::Rename(id) => this.rename_collection(id, n, cx),
                NameDialog::NewFolder(cid) => {
                    this.new_folder(cid, n, cx);
                }
                NameDialog::RenameFolder(cid, fid) => this.rename_folder(cid, fid, n, cx),
                NameDialog::RenameItem(cid, rid) => this.rename_request(cid, rid, n, cx),
                NameDialog::RenameRequest => {
                    // A saved request is renamed in its collection right away,
                    // the same as from the tree; a draft only changes its tab.
                    let (coll, rid) = (this.tab().coll, this.tab().req.id);
                    match coll.filter(|&cid| this.ws.collection(cid).and_then(|c| c.find(rid)).is_some()) {
                        Some(cid) => this.rename_request(cid, rid, n, cx),
                        None if !n.trim().is_empty() => {
                            let t = this.tab_mut();
                            t.req.name = n.trim().to_string();
                            t.dirty = true;
                            cx.notify();
                        }
                        None => {}
                    }
                }
            }
            true
        });
        self.dlg_enter = Some(accept.clone());
        window.open_dialog(cx, move |d, _, cx| {
            let d = d.entrance(crate::ui::DIALOG_ENTRANCE);
            d.title(title)
                .w(px(420.))
                .child(v_flex().gap_1().child(field_label(t!("Name"), cx)).child(Input::new(&name)))
                .footer(footer(&view, t!("OK"), {
                    let f = accept.clone();
                    move |this, w, cx| f(this, w, cx)
                }))
        });
    }

    /// Code to repeat the request in other languages.
    pub fn open_code_dialog(&mut self, window: &mut Window, cx: &mut Cx) {
        let lang = self.code_lang;
        self.set_code_lang(lang, window, cx);
        let view = cx.entity().downgrade();
        let code = self.code_view.clone();
        window.open_dialog(cx, move |d, _, cx| {
            let d = d.entrance(crate::ui::DIALOG_ENTRANCE);
            let Some(this) = view.upgrade() else { return d };
            let selected = this.read(cx).code_lang;
            let mut langs = v_flex()
                .id("code-langs")
                .gap_0p5()
                .w(px(200.))
                .h(px(380.))
                .flex_none()
                .overflow_y_scroll();
            for (i, l) in reqster_core::codegen::Lang::ALL.into_iter().enumerate() {
                let on = selected == l;
                let v = view.clone();
                langs = langs.child(
                    div()
                        .id(("code-lang", i))
                        .px_3()
                        .py_1p5()
                        .rounded(px(6.))
                        .text_body()
                        .cursor_pointer()
                        .when(on, |d| d.bg(cx.theme().list_active).font_weight(FontWeight::MEDIUM))
                        .when(!on, |d| d.text_color(cx.theme().muted_foreground).hover(|s| s.bg(cx.theme().list_hover)))
                        .child(l.label())
                        .on_click(move |_, w, cx| {
                            let _ = v.update(cx, |this, cx| this.set_code_lang(l, w, cx));
                        }),
                );
            }
            let theme = cx.theme();
            d.title(t!("Generate code"))
                .w(px(860.))
                .child(
                    v_flex()
                        .gap_2()
                        .child(
                            h_flex()
                                .gap_3()
                                .items_start()
                                .child(langs)
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .h(px(380.))
                                        .rounded(px(6.))
                                        .border_1()
                                        .border_color(theme.border)
                                        .overflow_hidden()
                                        .child(Editor::new(&code).h(relative(1.))),
                                ),
                        ),
                )
                .footer({
                    let v = view.clone();
                    h_flex()
                        .gap_2()
                        .justify_end()
                        .w_full()
                        .child(crate::ui::btn("code-close").label(t!("Close")).on_click(|_, w, cx| w.close_dialog(cx)))
                        .child({
                            let v = view.clone();
                            crate::ui::btn("code-save").icon(Lucide::Download).label(t!("Save to file…")).outline().on_click(
                                move |_, w, cx| {
                                    let _ = v.update(cx, |this, cx| this.save_code(w, cx));
                                },
                            )
                        })
                        .child(crate::ui::btn("code-copy").icon(IconName::Copy).label(t!("Copy")).primary().on_click(
                            move |_, w, cx| {
                                let _ = v.update(cx, |this, cx| this.copy_code(w, cx));
                            },
                        ))
                })
        });
    }

    pub fn open_save_dialog(&mut self, window: &mut Window, cx: &mut Cx) {
        let name = self.tab().req.name.clone();
        self.dlg_name.update(cx, |s, cx| s.set_value(name, window, cx));
        self.dlg_name2.update(cx, |s, cx| s.set_value("", window, cx));
        self.dlg_coll = self.tab().coll.or(self.ws.collections.first().map(|c| c.id));
        let view = cx.entity().downgrade();
        let (name_in, coll_in) = (self.dlg_name.clone(), self.dlg_name2.clone());
        window.open_dialog(cx, move |d, _, cx| {
            let d = d.entrance(crate::ui::DIALOG_ENTRANCE);
            let Some(this) = view.upgrade() else { return d };
            let this = this.read(cx);
            let selected = this.dlg_coll;
            let colls: Vec<(Uuid, String)> = this.ws.collections.iter().map(|c| (c.id, c.name.clone())).collect();
            let mut list = v_flex().gap_1();
            for (id, n) in colls {
                list = list.child(
                    crate::ui::btn(SharedString::from(format!("save-c-{id}")))
                        .label(n)
                        .small()
                        .ghost()
                        .selected(selected == Some(id))
                        .on_click(act(&view, move |this, _, cx| {
                            this.dlg_coll = Some(id);
                            cx.notify();
                        })),
                );
            }
            list = list.child(
                crate::ui::btn("save-c-new")
                    .icon(Lucide::FolderPlus)
                    .label(t!("New collection"))
                    .icon(IconName::Plus)
                    .small()
                    .ghost()
                    .selected(selected.is_none())
                    .on_click(act(&view, |this, _, cx| {
                        this.dlg_coll = None;
                        cx.notify();
                    })),
            );
            d.title(t!("Save request"))
                .w(px(460.))
                .child(
                    v_flex()
                        .gap_2()
                        .child(field_label(t!("Request name"), cx))
                        .child(Input::new(&name_in))
                        .child(field_label(t!("Save to"), cx))
                        .child(list)
                        .when(selected.is_none(), |d| {
                            d.child(field_label(t!("New collection name"), cx)).child(Input::new(&coll_in))
                        }),
                )
                .footer(footer(&view, t!("Save"), |this, w, cx| {
                    let n = this.dlg_name.read(cx).value().to_string();
                    let c = this.dlg_name2.read(cx).value().to_string();
                    let target = this.dlg_coll;
                    this.save_into(target, n, c, w, cx);
                    true
                }))
        });
    }

    pub fn open_env_dialog(&mut self, target: EnvTarget, window: &mut Window, cx: &mut Cx) {
        self.open_env_dialog_at(target, None, window, cx);
    }

    /// Opens the environment dialog on one of its parts: the shared
    /// variables (`None`) or the ones for a collection.
    pub fn open_env_dialog_at(&mut self, target: EnvTarget, section: Option<Uuid>, window: &mut Window, cx: &mut Cx) {
        let (name, mut vars) = self.env_vars(target);
        self.dlg_env = target;
        self.start_env_parts(section);
        if section.is_some() {
            vars = self.env_part_rows(section);
        }
        self.dlg_env_color = match target {
            EnvTarget::Env(id) => self.ws.environments.iter().find(|e| e.id == id).and_then(|e| e.color.clone()),
            _ => None,
        };
        let with_color = matches!(target, EnvTarget::New | EnvTarget::Env(_));
        let with_parts = with_color && !self.ws.collections.is_empty();
        self.dlg_name.update(cx, |s, cx| s.set_value(name, window, cx));
        self.dlg_kv.update(cx, |e, cx| e.reset(&vars, window, cx));
        let title = match target {
            EnvTarget::New => t!("New environment"),
            EnvTarget::Env(_) => t!("Edit environment"),
            EnvTarget::Globals => t!("Global variables"),
            EnvTarget::CollectionVars(_) => t!("Collection variables"),
        };
        let view = cx.entity().downgrade();
        let (name_in, kv) = (self.dlg_name.clone(), self.dlg_kv.clone());
        window.open_dialog(cx, move |d, _, cx| {
            let d = d.entrance(crate::ui::DIALOG_ENTRANCE);
            d.title(title)
                .w(px(if with_parts { 1000. } else { 860. }))
                .child(
                    v_flex()
                        .gap_2()
                        .when(target != EnvTarget::Globals, |d| {
                            let name_box = div().w(px(360.)).child(Input::new(&name_in));
                            if !with_color {
                                return d.child(field_label(t!("Name"), cx)).child(name_box);
                            }
                            let picked = view.upgrade().and_then(|v| v.read(cx).dlg_env_color.clone());
                            d.child(
                                h_flex()
                                    .gap_6()
                                    .items_end()
                                    .child(v_flex().gap_1().child(field_label(t!("Name"), cx)).child(name_box))
                                    .child(v_flex().gap_1().child(field_label(t!("Color"), cx)).child(env_swatches(&view, picked, cx))),
                            )
                        })
                        .child({
                            let part = view.upgrade().and_then(|v| v.read(cx).dlg_env_section);
                            let part_name = part
                                .and_then(|c| view.upgrade().and_then(|v| v.read(cx).ws.collection(c).map(|c| c.name.clone())))
                                .unwrap_or_default();
                            let hint = if !with_parts {
                                t!("Use them as {{name}}.").to_string()
                            } else if part.is_some() {
                                t!("Only the requests of '{name}' see these, and they win over the shared ones.", name = part_name)
                            } else {
                                t!("Every collection sees these.").to_string()
                            };
                            let table = v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap_2()
                                .child(
                                    h_flex()
                                        .justify_between()
                                        .items_end()
                                        .gap_3()
                                        .child(div().text_meta().text_color(cx.theme().muted_foreground).child(hint))
                                        .when_some(view.upgrade(), |d, v| {
                                            let for_ = match target {
                                                EnvTarget::Env(id) => crate::vars_ui::VarsFor::Env(Some(id)),
                                                EnvTarget::CollectionVars(id) => crate::vars_ui::VarsFor::Collection(id),
                                                _ => crate::vars_ui::VarsFor::Env(None),
                                            };
                                            d.child(v.read(cx).vars_tools(&view, for_))
                                        }),
                                )
                                .child(div().id("env-kv").max_h(px(420.)).overflow_y_scrollbar().pr_3().child(kv.clone()));
                            match view.upgrade() {
                                Some(v) if with_parts => h_flex()
                                    .w_full()
                                    .items_start()
                                    .gap_4()
                                    .child(v.read(cx).env_parts_nav(&view, cx))
                                    .child(table)
                                    .into_any_element(),
                                _ => table.into_any_element(),
                            }
                        }),
                )
                .footer(footer(&view, t!("Save"), |this, _, cx| {
                    let n = this.dlg_name.read(cx).value().to_string();
                    let target = this.dlg_env;
                    let parts = matches!(target, EnvTarget::New | EnvTarget::Env(_));
                    let vars = if !parts || this.dlg_env_section.is_none() {
                        this.dlg_kv.read(cx).rows(cx)
                    } else {
                        this.env_part_rows(None)
                    };
                    let color = this.dlg_env_color.clone();
                    this.save_env(target, n, vars, cx);
                    let id = match target {
                        EnvTarget::Env(id) => Some(id),
                        EnvTarget::New => this.ws.environments.last().map(|e| e.id),
                        _ => None,
                    };
                    if let Some(id) = id {
                        this.save_env_parts(id, cx);
                        this.persist();
                    }
                    let env = match target {
                        EnvTarget::Env(id) => this.ws.environments.iter_mut().find(|e| e.id == id),
                        EnvTarget::New => this.ws.environments.last_mut(),
                        _ => None,
                    };
                    if let Some(e) = env {
                        if e.color != color {
                            e.color = color;
                            this.persist();
                        }
                    }
                    true
                }))
        });
    }

    /// Before running: how many iterations and, optionally, a data file.
    pub fn open_run_setup_dialog(&mut self, cid: Uuid, window: &mut Window, cx: &mut Cx) {
        let Some(name) = self.ws.collection(cid).map(|c| c.name.clone()) else { return };
        self.dlg_rounds.update(cx, |s, cx| s.set_value("1", window, cx));
        self.dlg_data.update(cx, |s, cx| s.set_value("", window, cx));
        let view = cx.entity().downgrade();
        let (rounds, data) = (self.dlg_rounds.clone(), self.dlg_data.clone());
        window.open_dialog(cx, move |d, _, cx| {
            let d = d.entrance(crate::ui::DIALOG_ENTRANCE);
            d.title(t!("Run '{name}'", name = name))
                .w(px(520.))
                .child(
                    v_flex()
                        .gap_3()
                        .child(v_flex().gap_1().child(field_label(t!("Iterations"), cx)).child(div().w(px(120.)).child(Input::new(&rounds))))
                        .child(
                            v_flex()
                                .gap_1()
                                .child(field_label(t!("Data for each iteration"), cx))
                                .child(
                                    h_flex()
                                        .gap_2()
                                        .child(div().flex_1().child(Input::new(&data)))
                                        .child(crate::ui::btn("run-data").label(t!("Choose…")).on_click(act(&view, |this, w, cx| this.pick_run_data(w, cx)))),
                                )

                        ),
                )
                .footer(footer(&view, t!("Run"), move |this, w, cx| {
                    let n = this.dlg_rounds.read(cx).value().trim().parse::<usize>().unwrap_or(1).clamp(1, 1000);
                    let path = this.dlg_data.read(cx).value().trim().to_string();
                    let rows = if path.is_empty() {
                        Vec::new()
                    } else {
                        match std::fs::read_to_string(&path)
                            .map_err(|e| e.to_string())
                            .and_then(|t| reqster_core::script::parse_iteration_data(&t))
                        {
                            Ok(r) if !r.is_empty() => r,
                            Ok(_) => {
                                w.toast(t!("The data file has no rows."), cx);
                                return false;
                            }
                            Err(e) => {
                                w.toast(t!("Could not read the data file: {e}", e = e), cx);
                                return false;
                            }
                        }
                    };
                    this.run_collection(cid, n, rows, w, cx);
                    w.close_dialog(cx);
                    this.open_runner_dialog(w, cx);
                    false
                }))
        });
    }

    pub fn pick_run_data(&mut self, window: &mut Window, cx: &mut Cx) {
        let dialog = rfd::AsyncFileDialog::new().add_filter(t!("Data"), &["csv", "json"]);
        crate::file_dialog::open(dialog, window, cx, |this, path, window, cx| {
            let p = path.display().to_string();
            this.dlg_data.update(cx, |s, cx| s.set_value(p, window, cx));
        });
    }

    pub fn open_runner_dialog(&mut self, window: &mut Window, cx: &mut Cx) {
        let view = cx.entity().downgrade();
        window.open_dialog(cx, move |d, _, cx| {
            let d = d.entrance(crate::ui::DIALOG_ENTRANCE);
            let Some(this) = view.upgrade() else { return d };
            let this = this.read(cx);
            let Some(run) = &this.runner else { return d.title(t!("Run collection")) };
            let theme = cx.theme();
            let ok = run.rows.iter().filter(|r| r.ok() && !r.skipped).count();
            let skipped = run.rows.iter().filter(|r| r.skipped).count();
            let failed = run.rows.len() - ok - skipped;
            let t_pass: usize = run.rows.iter().map(|r| r.passed).sum();
            let t_fail: usize = run.rows.iter().map(|r| r.failed).sum();
            let tests = if t_pass + t_fail > 0 { format!(" {}", t!("Tests: {passed} passed, {failed} failed.", passed = t_pass, failed = t_fail)) } else { String::new() };
            let summary = if run.done {
                let extra = if skipped > 0 { format!(", {}", t!("{n} not run", n = skipped)) } else { String::new() };
                t!("Done: {ok} passed, {failed} with errors{extra}, out of {total}.{tests}", ok = ok, failed = failed, extra = extra, total = run.total, tests = tests)
            } else {
                t!("Running {n} of {total}…{tests}", n = run.rows.len() + 1, total = run.total, tests = tests)
            };
            let rounds = run.rounds;
            let rows = v_flex().children(run.rows.iter().enumerate().flat_map(|(ix, r)| {
                let header = (rounds > 1 && (ix == 0 || run.rows[ix - 1].iteration != r.iteration)).then(|| {
                    div()
                        .pt_2()
                        .pb_1()
                        .text_meta()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.muted_foreground)
                        .child(t!("ITERATION {n} OF {total}", n = r.iteration + 1, total = rounds))
                        .into_any_element()
                });
                let row = h_flex()
                    .items_center()
                    .gap_3()
                    .py_1p5()
                    .border_b_1()
                    .border_color(theme.border)
                    .child({
                        let (label, color) = kind_badge(r.kind, r.method);
                        div().w(crate::palette::badge_w(48.)).text_meta().font_weight(FontWeight::BOLD).text_color(color).child(label)
                    })
                    .child(div().flex_1().truncate().child(r.name.clone()))
                    .child(div().w(px(64.)).flex().justify_end().when(r.passed + r.failed > 0, |el| {
                        let color = if r.failed == 0 { palette::green() } else { palette::red() };
                        el.child(div().text_meta().text_color(color).child(format!("{}/{}", r.passed, r.passed + r.failed)))
                    }))
                    .child(div().w(px(96.)).flex().child(match (r.skipped, r.grpc_code, r.status) {
                        (true, _, _) => status_pill(t!("skipped"), theme.muted_foreground),
                        (_, Some(c), _) => status_pill(reqster_core::grpc::code_name(c), grpc_code_color(c)),
                        (_, None, Some(s)) => status_pill(s.to_string(), status_color(s)),
                        _ => status_pill("error", palette::red()),
                    }))
                    .child(
                        div()
                            .w(px(64.))
                            .text_right()
                            .text_meta()
                            .text_color(theme.muted_foreground)
                            .child(if r.skipped { String::new() } else { format!("{:.0} ms", r.ms) }),
                    )
                    .into_any_element();
                let fails = (!r.failures.is_empty()).then(|| {
                    v_flex()
                        .pl(px(60.))
                        .pb_1()
                        .children(r.failures.iter().map(|f| div().text_meta().text_color(theme.danger).child(f.clone())))
                        .into_any_element()
                });
                header.into_iter().chain(Some(row)).chain(fails)
            }));
            let errors = v_flex().gap_1().children(run.rows.iter().filter_map(|r| {
                let round_label = if rounds > 1 { format!(" ({})", t!("iteration {n}", n = r.iteration + 1)) } else { String::new() };
                r.error.as_ref().map(|e| div().text_meta().text_color(theme.danger).child(format!("{}{round_label}: {e}", r.name)))
            }));
            d.title(t!("Run '{name}'", name = run.collection))
                .w(px(720.))
                .child(
                    v_flex()
                        .gap_2()
                        .child(div().child(summary))
                        .child(div().id("runner-rows").max_h(px(380.)).overflow_y_scrollbar().child(rows).child(errors)),
                )
                .footer(
                    h_flex()
                        .justify_end()
                        .w_full()
                        .child(crate::ui::btn("run-close").label(t!("Close")).primary().on_click(|_, w, cx| w.close_dialog(cx))),
                )
        });
    }
}

/// Color choices for an environment: none, then the named colors.
fn env_swatches(view: &WeakEntity<Reqster>, picked: Option<String>, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let (fg, border, muted) = (theme.foreground, theme.border, theme.muted_foreground);
    let mut row = h_flex().gap_1p5().h(px(32.)).items_center();
    let none_on = picked.is_none();
    let v = view.clone();
    row = row.child(
        div()
            .id("env-color-none")
            .size(px(22.))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .border_1()
            .border_color(if none_on { fg } else { border })
            .text_color(muted)
            .cursor_pointer()
            .child(Icon::new(Lucide::Ban).xsmall())
            .tooltip(|w, cx| gpui_kit::component::tooltip::Tooltip::new(t!("No color")).build(w, cx))
            .on_click(move |_, _, cx| {
                let _ = v.update(cx, |this, cx| {
                    this.dlg_env_color = None;
                    cx.notify();
                });
            }),
    );
    for name in reqster_core::Environment::COLORS {
        let Some(c) = palette::env_color(name) else { continue };
        let on = picked.as_deref() == Some(name);
        let v = view.clone();
        row = row.child(
            div()
                .id(SharedString::from(format!("env-color-{name}")))
                .size(px(22.))
                .rounded_full()
                .p(px(2.))
                .border_2()
                .border_color(if on { fg } else { gpui_kit::transparent_black() })
                .cursor_pointer()
                .child(div().size_full().rounded_full().bg(c))
                .on_click(move |_, _, cx| {
                    let _ = v.update(cx, |this, cx| {
                        this.dlg_env_color = Some(name.to_string());
                        cx.notify();
                    });
                }),
        );
    }
    row
}
