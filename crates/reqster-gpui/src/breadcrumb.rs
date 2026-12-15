//! The path of the open request above the address: its collection, the
//! folders it sits in and its name. Each part shows itself in the tree.

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex};
use gpui_kit::*;
use gpui_kit::prelude::FluentBuilder as _;
use reqster_core::model::Item;
use reqster_core::t;
use uuid::Uuid;

use crate::app::Reqster;
use crate::ui::NameDialog;
use crate::tree_ui::TreeRow;
use crate::palette::TextScale as _;

type Cx<'a> = Context<'a, Reqster>;

impl Reqster {
    /// The collection, folders and name of the open request, or nothing
    /// when it is not saved in a collection.
    pub(crate) fn render_breadcrumb(&self, cx: &mut Cx) -> Option<AnyElement> {
        let t = self.tab();
        let cid = t.coll?;
        let coll = self.ws.collection(cid)?;
        let rid = t.req.id;
        let saved = matches!(coll.find(rid), Some(Item::Request(_)));
        let theme = cx.theme();
        let (muted, fg, hover) = (theme.muted_foreground, theme.foreground, theme.list_hover);

        let part = |id: ElementId, label: String, last: bool| {
            div()
                .id(id)
                .flex_shrink_1()
                .min_w(px(24.))
                .max_w(px(260.))
                .px_1()
                .rounded(px(4.))
                .truncate()
                .text_meta()
                .cursor_pointer()
                .text_color(if last { fg } else { muted })
                .when(last, |d| d.font_weight(FontWeight::MEDIUM))
                .hover(move |d| d.bg(hover).text_color(fg))
                .child(label)
        };
        let sep = || Icon::new(Lucide::ChevronRight).xsmall().text_color(muted).flex_none();

        let mut row = h_flex().h(px(20.)).min_w_0().gap(px(2.)).overflow_hidden().child(
            part("crumb-coll".into(), coll.name.clone(), !saved)
                .tooltip(move |w, cx| gpui_kit::component::tooltip::Tooltip::new(t!("Show in the tree")).build(w, cx))
                .on_click(cx.listener(move |this, _, _, cx| this.reveal_node(cid, None, cx))),
        );
        if saved {
            for f in coll.folder_chain(rid) {
                let fid = f.id;
                row = row.child(sep()).child(
                    part(ElementId::NamedInteger("crumb-folder".into(), fid.as_u128() as u64), f.name.clone(), false)
                        .tooltip(move |w, cx| gpui_kit::component::tooltip::Tooltip::new(t!("Show in the tree")).build(w, cx))
                        .on_click(cx.listener(move |this, _, _, cx| this.reveal_node(cid, Some(fid), cx))),
                );
            }
            row = row.child(sep()).child(
                part("crumb-req".into(), t.req.name.clone(), true)
                    .tooltip(move |w, cx| gpui_kit::component::tooltip::Tooltip::new(t!("Rename…")).build(w, cx))
                    .on_click(cx.listener(|this, _, w, cx| {
                        let rid = this.tab().req.id;
                        if let Some(cid) = this.tab().coll {
                            this.reveal_node(cid, Some(rid), cx);
                        }
                        this.open_name_dialog(NameDialog::RenameRequest, w, cx);
                    })),
            );
        }
        Some(row.into_any_element())
    }

    /// Opens the tree on the collection, folder or request `node` (the
    /// collection itself when `None`), opening it too, and brings it into
    /// view.
    pub(crate) fn reveal_node(&mut self, cid: Uuid, node: Option<Uuid>, cx: &mut Cx) {
        self.side_section = 0;
        self.collapsed.remove(&cid);
        if let (Some(id), Some(c)) = (node, self.ws.collection(cid)) {
            let mut chain: Vec<Uuid> = c.folder_chain(id).iter().map(|f| f.id).collect();
            // A folder opens too, to show what it holds.
            chain.push(id);
            for f in chain {
                self.collapsed.remove(&f);
            }
        }
        let q = reqster_core::fold_text(self.side_search.read(cx).value().trim());
        let rows = self.cached_tree_rows(&q);
        let ix = rows.iter().position(|r| match (r, node) {
            (TreeRow::Coll { cid: c, .. }, None) => *c == cid,
            (TreeRow::Folder { fid, .. }, Some(id)) => *fid == id,
            (TreeRow::Req { rid, .. }, Some(id)) => *rid == id,
            _ => false,
        });
        if let Some(ix) = ix {
            self.side_tree_scroll.scroll_to_item(ix, ScrollStrategy::Center);
        }
        cx.notify();
    }
}
