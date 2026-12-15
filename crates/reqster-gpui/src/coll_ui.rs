//! Collection settings: one dialog with the sections on the left (general,
//! authorization, variables, scripts and documentation). Everything is
//! saved when the dialog closes, like the app settings.

use crate::palette::TextScale as _;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _, WindowExt as _,
    button::ButtonVariants as _,
    h_flex,
    input::{Editor, Input},
    scroll::ScrollableElement as _,
    switch::Switch,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use reqster_core::{Item, t};
use uuid::Uuid;

use crate::app::*;
use crate::settings_ui::{group, row};
use crate::ui::field_label;

type Cx<'a> = Context<'a, Reqster>;

/// Collection settings being edited: which collection and which section.
#[derive(Clone, Copy)]
pub struct CollDialog {
    pub cid: Uuid,
    pub section: CollSection,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CollSection {
    General,
    Auth,
    Variables,
    Scripts,
    Docs,
}

impl CollSection {
    const ALL: [CollSection; 5] = [Self::General, Self::Auth, Self::Variables, Self::Scripts, Self::Docs];

    fn name(self) -> &'static str {
        match self {
            Self::General => t!("General"),
            Self::Auth => t!("Authorization"),
            Self::Variables => t!("Variables"),
            Self::Scripts => "Scripts",
            Self::Docs => t!("Documentation"),
        }
    }

    fn icon(self) -> Lucide {
        match self {
            Self::General => Lucide::Settings2,
            Self::Auth => Lucide::KeyRound,
            Self::Variables => Lucide::Variable,
            Self::Scripts => Lucide::CodeXml,
            Self::Docs => Lucide::BookOpenText,
        }
    }
}

impl Reqster {
    /// Opens the settings of a collection on the given section.
    pub fn open_collection_dialog(&mut self, cid: Uuid, section: CollSection, window: &mut Window, cx: &mut Cx) {
        let Some(c) = self.ws.collection(cid) else { return };
        let (name, vars, scripts, desc) = (c.name.clone(), c.variables.clone(), c.scripts.clone(), c.description.clone());
        self.dlg_name.update(cx, |s, cx| s.set_value(name, window, cx));
        self.dlg_kv.update(cx, |e, cx| e.reset(&vars, window, cx));
        self.dlg_pre.update(cx, |s, cx| s.set_value(scripts.pre_request, window, cx));
        self.dlg_test.update(cx, |s, cx| s.set_value(scripts.tests, window, cx));
        self.dlg_md.update(cx, |s, cx| s.set_value(desc, window, cx));
        if !self.begin_auth_edit(cid, None, window, cx) {
            return;
        }
        self.coll_dlg = Some(CollDialog { cid, section });
        let view = cx.entity().downgrade();
        window.open_dialog(cx, move |d, _, cx| {
            let Some(this) = view.upgrade() else { return d };
            let body = this.update(cx, |this, cx| this.render_collection_dialog(cx).into_any_element());
            let close = view.clone();
            d.w(px(860.))
                .p_0()
                .bg(crate::palette::raised())
                .border_color(crate::palette::raised_border())
                .on_close(move |_, w, cx| {
                    let _ = close.update(cx, |this, cx| this.close_collection_dialog(w, cx));
                })
                .child(body)
        });
    }

    /// Saves every section and goes back to editing the request.
    fn close_collection_dialog(&mut self, window: &mut Window, cx: &mut Cx) {
        let Some(dlg) = self.coll_dlg.take() else { return };
        let cid = dlg.cid;
        if self.ws.collection(cid).is_none() {
            self.end_auth_edit(window, cx);
            return;
        }
        let name = self.dlg_name.read(cx).value().to_string();
        let vars = self.dlg_kv.read(cx).rows(cx);
        self.save_env(EnvTarget::CollectionVars(cid), name, vars, cx);
        self.save_scripts(cid, None, cx);
        self.save_collection_description(cid, cx);
        self.apply_auth_target();
        self.end_auth_edit(window, cx);
        cx.notify();
    }

    fn render_collection_dialog(&mut self, cx: &mut Cx) -> impl IntoElement {
        let Some(dlg) = self.coll_dlg else { return div().into_any_element() };
        let Some(c) = self.ws.collection(dlg.cid) else { return div().into_any_element() };
        let coll_name = c.name.clone();
        let theme = cx.theme();
        let (active, hover, fg, muted, radius) = (theme.list_active, theme.list_hover, theme.foreground, theme.muted_foreground, theme.radius_lg);
        let mut nav = v_flex()
            .w(px(200.))
            .flex_none()
            .h_full()
            .bg(crate::palette::raised_side())
            .rounded_l(radius)
            .px_2()
            .pt_4()
            .gap(px(2.))
            .child(
                v_flex()
                    .px_2()
                    .pb_3()
                    .child(div().text_meta().text_color(muted).child(t!("Collection")))
                    .child(div().text_title().font_weight(FontWeight::SEMIBOLD).truncate().child(coll_name)),
            );
        for (ix, sec) in CollSection::ALL.into_iter().enumerate() {
            let on = sec == dlg.section;
            nav = nav.child(
                h_flex()
                    .id(("coll-nav", ix))
                    .h(px(32.))
                    .px_2()
                    .gap_2()
                    .rounded(px(6.))
                    .text_body()
                    .text_color(fg)
                    .when(on, |d| d.bg(active).font_weight(FontWeight::MEDIUM))
                    .when(!on, |d| d.cursor_pointer().hover(move |d| d.bg(hover)))
                    .child(Icon::new(sec.icon()).small())
                    .child(sec.name())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(d) = &mut this.coll_dlg {
                            d.section = sec;
                        }
                        cx.notify();
                    })),
            );
        }
        // Scripts and documentation fill the height with their editors;
        // the rest scroll.
        let fills = matches!(dlg.section, CollSection::Scripts | CollSection::Docs);
        let content = match dlg.section {
            CollSection::General => self.coll_general(dlg.cid, cx).into_any_element(),
            CollSection::Auth => v_flex()
                .gap_3()
                .child(div().text_meta().text_color(muted).child(t!("For requests set to 'Inherit from parent'.")))
                .child(self.render_auth_panel(cx))
                .into_any_element(),
            CollSection::Variables => v_flex()
                .gap_2()
                .child(div().text_meta().text_color(muted).child(t!("Use them as {{name}}.")))
                .child(self.dlg_kv.clone())
                .into_any_element(),
            CollSection::Scripts => self.coll_scripts(cx).into_any_element(),
            CollSection::Docs => self.coll_docs(dlg.cid, cx).into_any_element(),
        };
        let body = if fills {
            div().flex_1().min_h_0().px_6().pb_6().flex().flex_col().child(content).into_any_element()
        } else {
            div()
                .id("coll-body")
                .flex_1()
                .min_h_0()
                .overflow_y_scrollbar()
                .child(div().px_6().pb_6().child(content))
                .into_any_element()
        };
        h_flex()
            .h(px(560.))
            .w_full()
            .items_start()
            .child(nav)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(div().px_6().pt_5().pb_4().text_heading().font_weight(FontWeight::SEMIBOLD).child(dlg.section.name()))
                    .child(body),
            )
            .into_any_element()
    }

    fn coll_general(&mut self, cid: Uuid, cx: &mut Cx) -> impl IntoElement {
        let Some(c) = self.ws.collection(cid) else { return v_flex() };
        let keep = c.keep_cookies;
        let requests = c.requests().len();
        fn folders(items: &[Item]) -> usize {
            items.iter().map(|i| if let Item::Folder(f) = i { 1 + folders(&f.items) } else { 0 }).sum()
        }
        let n_folders = folders(&c.items);
        let muted = cx.theme().muted_foreground;
        let view = cx.entity().downgrade();
        let cookies = Switch::new("coll-cookies").checked(keep).on_click(move |on: &bool, _, cx| {
            let on = *on;
            let _ = view.update(cx, |this, cx| {
                if let Some(c) = this.ws.collection_mut(cid) {
                    c.keep_cookies = on;
                    this.persist();
                }
                cx.notify();
            });
        });
        let count = |n: usize, one: &'static str, many: String| if n == 1 { one.to_string() } else { many };
        v_flex()
            .gap_4()
            .child(v_flex().gap_1().child(field_label(t!("Name"), cx)).child(div().w(px(360.)).child(Input::new(&self.dlg_name))))
            .child(group(
                vec![row(
                    t!("Save cookies"),
                    Some(t!("Cookies from responses are kept and sent again, outside the repository.")),
                    cookies,
                    cx,
                )],
                cx,
            ))
            .child(
                div().text_meta().text_color(muted).child(format!(
                    "{}, {}.",
                    count(requests, t!("1 request"), t!("{n} requests", n = requests)),
                    count(n_folders, t!("1 folder"), t!("{n} folders", n = n_folders)),
                )),
            )
    }

    fn coll_scripts(&mut self, cx: &mut Cx) -> impl IntoElement {
        let theme = cx.theme();
        let (border, muted) = (theme.border, theme.muted_foreground);
        let editor = |e: &Entity<gpui_kit::component::input::EditorState>| {
            div()
                .flex_1()
                .min_h(px(80.))
                .rounded(px(6.))
                .border_1()
                .border_color(border)
                .overflow_hidden()
                .child(Editor::new(e).h(relative(1.)))
        };
        v_flex()
            .flex_1()
            .min_h_0()
            .gap_2()
            .child(div().text_meta().text_color(muted).child(t!("They run before the scripts of each request.")))
            .child(field_label(t!("Before sending"), cx))
            .child(editor(&self.dlg_pre))
            .child(field_label(t!("Tests"), cx))
            .child(editor(&self.dlg_test))
    }

    fn coll_docs(&mut self, cid: Uuid, cx: &mut Cx) -> impl IntoElement {
        let theme = cx.theme();
        let (border, muted) = (theme.border, theme.muted_foreground);
        v_flex()
            .flex_1()
            .min_h_0()
            .gap_2()
            .child(field_label(t!("Collection description (Markdown)"), cx))
            .child(
                div()
                    .flex_1()
                    .min_h(px(80.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(border)
                    .overflow_hidden()
                    .child(Editor::new(&self.dlg_md).h(relative(1.))),
            )
            .child(
                h_flex()
                    .gap_2()
                    .pt_1()
                    .child(
                        crate::ui::btn("docs-open")
                            .icon(Lucide::ExternalLink)
                            .label(t!("Open in the browser"))
                            .small()
                            .outline()
                            .on_click(cx.listener(move |this, _, w, cx| this.docs_preview(cid, w, cx))),
                    )
                    .child(
                        crate::ui::btn("docs-html")
                            .icon(Lucide::Download)
                            .label(t!("Export HTML…"))
                            .small()
                            .ghost()
                            .on_click(cx.listener(move |this, _, w, cx| this.docs_export(cid, false, w, cx))),
                    )
                    .child(
                        crate::ui::btn("docs-md")
                            .icon(Lucide::FileText)
                            .label(t!("Export Markdown…"))
                            .small()
                            .ghost()
                            .on_click(cx.listener(move |this, _, w, cx| this.docs_export(cid, true, w, cx))),
                    )
                    .child(div().flex_1())
                    .child(div().text_meta().text_color(muted).child(t!("Secrets are not included."))),
            )
    }
}
