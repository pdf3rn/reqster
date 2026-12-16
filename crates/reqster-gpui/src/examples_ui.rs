//! Response examples: save the current response, view them, rename them and
//! delete them. They are saved with the request and travel on export.

use crate::palette::TextScale as _;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{button::ButtonVariants as _, h_flex, input::Editor, v_flex, ActiveTheme as _, Sizable as _, WindowExt as _};
use gpui_kit::*;
use reqster_core::{t, Item, ResponseData};
use uuid::Uuid;

use crate::app::{Reqster, RespState};
use crate::ui::{act, empty_state, human_size, status_pill, NameDialog};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};

type Cx<'a> = Context<'a, Reqster>;

impl Reqster {
    /// Copies the tab's examples to the saved request, without touching the
    /// rest of the unsaved changes.
    fn store_examples(&mut self) {
        let (coll, rid, examples) = (self.tab().coll, self.tab().req.id, self.tab().req.examples.clone());
        if let Some(c) = coll.and_then(|c| self.ws.collection_mut(c)) {
            if let Some(Item::Request(r)) = c.find_mut(rid) {
                r.examples = examples;
            }
        }
        self.persist();
    }

    /// Suggested name to save the current response.
    pub fn example_default_name(&self) -> String {
        match &self.tab().response {
            Some(RespState::Ok(r)) => format!("{} {}", r.status, r.status_text).trim().to_string(),
            _ => t!("Example").into(),
        }
    }

    pub fn save_example(&mut self, name: String, window: &mut Window, cx: &mut Cx) {
        let Some(RespState::Ok(r)) = &self.tab().response else { return };
        let name = if name.trim().is_empty() { self.example_default_name() } else { name.trim().to_string() };
        let ex = r.to_example(&name);
        let saved = self.tab().coll.is_some();
        self.tab_mut().req.examples.push(ex);
        self.store_examples();
        let msg = if saved {
            t!("Example '{name}' saved.", name = name)
        } else {
            t!("Example '{name}' added. Save the request in a collection to keep it.", name = name)
        };
        window.push_notification(msg, cx);
        cx.notify();
    }

    /// Shows an example in the response panel, as if it had arrived.
    pub fn view_example(&mut self, id: Uuid, window: &mut Window, cx: &mut Cx) {
        let req = self.tab().req.clone();
        let Some(ex) = req.examples.iter().find(|e| e.id == id) else { return };
        let t = self.tab_mut();
        t.response = Some(RespState::Ok(Box::new(ResponseData::from_example(ex, &req))));
        t.exchange = None;
        t.example_view = Some(ex.name.clone());
        self.resp_section = 0;
        self.show_response(window, cx);
        cx.notify();
    }

    pub fn rename_example(&mut self, id: Uuid, name: String, cx: &mut Cx) {
        let name = name.trim().to_string();
        if name.is_empty() {
            return;
        }
        let t = self.tab_mut();
        if let Some(ex) = t.req.examples.iter_mut().find(|e| e.id == id) {
            if t.example_view.as_deref() == Some(ex.name.as_str()) {
                t.example_view = Some(name.clone());
            }
            ex.name = name;
        }
        self.store_examples();
        cx.notify();
    }

    pub fn delete_example(&mut self, id: Uuid, window: &mut Window, cx: &mut Cx) {
        let t = self.tab_mut();
        let Some(ix) = t.req.examples.iter().position(|e| e.id == id) else { return };
        let ex = t.req.examples.remove(ix);
        self.store_examples();
        window.push_notification(t!("Example '{name}' deleted.", name = ex.name), cx);
        cx.notify();
    }

    /// A menu with the request's examples, for the bar above the response.
    /// Nothing when the request has none.
    pub(crate) fn examples_button(&self, compact: bool, cx: &mut Cx) -> Option<AnyElement> {
        let examples: Vec<(Uuid, String, u16)> = self.tab().req.examples.iter().map(|e| (e.id, e.name.clone(), e.status)).collect();
        if examples.is_empty() {
            return None;
        }
        let viewing = self.tab().example_view.clone();
        let n = examples.len();
        let view = cx.entity().downgrade();
        Some(
            crate::ui::btn("resp-examples")
                .icon(Lucide::Bookmark)
                .label(if compact { n.to_string() } else { t!("Examples ({n})", n = n) })
                .xsmall()
                .ghost()
                .dropdown_caret(true)
                .dropdown_menu(move |mut menu, _, _| {
                    for (id, name, status) in &examples {
                        let id = *id;
                        menu = menu.item(
                            // Names saved from a response already start with the status.
                            PopupMenuItem::new(if name.starts_with(&status.to_string()) { name.clone() } else { format!("{status} · {name}") })
                                .checked(viewing.as_deref() == Some(name.as_str()))
                                .on_click(act(&view, move |this, w, cx| this.view_example(id, w, cx))),
                        );
                    }
                    menu.separator().item(
                        PopupMenuItem::new(t!("Rename or delete…"))
                            .icon(Lucide::Pencil)
                            .on_click(act(&view, |this, _, cx| {
                                this.req_section = 5;
                                cx.notify();
                            })),
                    )
                })
                .into_any_element(),
        )
    }

    /// Docs tab of the request: the description and the response examples.
    pub fn render_docs_tab(&mut self, cx: &mut Cx) -> AnyElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let n = self.tab().req.examples.len();
        v_flex()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .items_baseline()
                    .child(div().text_meta().font_weight(FontWeight::MEDIUM).text_color(muted).child(t!("Description")))
            )
            .child(
                div()
                    .h(px(130.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(theme.border)
                    .overflow_hidden()
                    .child(Editor::new(&self.req_desc).h(relative(1.))),
            )
            .child(
                div()
                    .pt_3()
                    .text_meta()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(muted)
                    .child(if n > 0 { t!("Response examples ({n})", n = n) } else { t!("Response examples").to_string() }),
            )
            .child(self.render_examples(cx))
            .into_any_element()
    }

    fn render_examples(&mut self, cx: &mut Cx) -> AnyElement {
        let examples = self.tab().req.examples.clone();
        if examples.is_empty() {
            return empty_state(
                Lucide::Inbox,
                t!("No examples yet"),
                t!("Send the request and press Save as example above the response."),
                None,
                cx,
            )
            .py_4()
            .into_any_element();
        }
        let viewing = self.tab().example_view.clone();
        let theme = cx.theme();
        let (muted, border, hover) = (theme.muted_foreground, theme.border, theme.muted);
        let mut list = v_flex().gap_1();
        for ex in examples {
            let id = ex.id;
            let size = human_size(ex.body.len());
            let ctype = ex.content_type().split(';').next().unwrap_or("").trim().to_string();
            let active = viewing.as_deref() == Some(ex.name.as_str());
            let detail = if ctype.is_empty() { size } else { format!("{ctype} · {size}") };
            list = list.child(
                h_flex()
                    .id(SharedString::from(format!("ex-{id}")))
                    .gap_3()
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .border_1()
                    .border_color(if active { theme.primary.opacity(0.5) } else { border })
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .on_click(cx.listener(move |this, _, w, cx| this.view_example(id, w, cx)))
                    .child(div().w(px(64.)).flex().child(status_pill(ex.status.to_string(), crate::ui::status_color(ex.status))))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_body().truncate().child(ex.name.clone()))
                            .child(div().text_meta().text_color(muted).truncate().child(detail)),
                    )
                    .child(
                        crate::ui::btn(SharedString::from(format!("ex-ren-{id}")))
                            .icon(Lucide::Pencil)
                            .xsmall()
                            .ghost()
                            .tooltip(t!("Rename"))
                            .on_click(cx.listener(move |this, _, w, cx| {
                                cx.stop_propagation();
                                this.open_name_dialog(NameDialog::RenameExample(id), w, cx)
                            })),
                    )
                    .child(
                        crate::ui::btn(SharedString::from(format!("ex-del-{id}")))
                            .icon(Lucide::Trash)
                            .xsmall()
                            .custom(crate::ui::danger_ghost(cx))
                            .tooltip(t!("Delete"))
                            .on_click(cx.listener(move |this, _, w, cx| {
                                cx.stop_propagation();
                                this.delete_example(id, w, cx)
                            })),
                    ),
            );
        }
        v_flex()
            .gap_2()
            .child(
                div()
                    .text_meta()
                    .text_color(muted)
                    .child(t!("Press an example to view it in the response panel.")),
            )
            .child(list)
            .into_any_element()
    }
}
