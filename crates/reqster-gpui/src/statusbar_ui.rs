//! The bar at the bottom of the window: the repo's branch and what is
//! left to pull and push on the left, the request's variables and the
//! active environment on the right.

use crate::palette::TextScale as _;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, button::ButtonVariants as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use reqster_core::t;

use crate::app::*;
use reqster_core::gitsync::Prefer;
use crate::ui::act;

type Cx<'a> = Context<'a, Reqster>;

impl Reqster {
    /// Changes made here that the repo does not have yet. Counted again
    /// only when the workspace or the repo's state changed.
    fn outgoing_count(&self) -> usize {
        let key = (self.changed_at.get(), self.sync.stamp);
        if let Some((at, stamp, n)) = self.out_count.get() {
            if (at, stamp) == key {
                return n;
            }
        }
        let n = self.local_changes().len();
        self.out_count.set(Some((key.0, key.1, n)));
        n
    }

    pub(crate) fn render_statusbar(&mut self, cx: &mut Cx) -> impl IntoElement {
        let view = cx.entity().downgrade();
        let theme = cx.theme();
        let (border, muted) = (theme.border, theme.muted_foreground);
        let git = self.spaces.active().git.clone().filter(|g| !g.remote.trim().is_empty());

        let mut left = h_flex().gap_1().items_center();
        if let Some(g) = git {
            let incoming = self.sync.status.as_ref().map(|s| s.incoming).unwrap_or(0);
            let outgoing = self.outgoing_count();
            let count = |icon: IconName, n: usize| {
                h_flex().gap(px(2.)).items_center().child(Icon::new(icon).xsmall()).child(n.to_string())
            };
            left = left.child(self.render_branch_button(&g, cx)).child(
                crate::ui::btn("status-sync")
                    .icon(Lucide::RefreshCw)
                    .loading(self.sync.running)
                    .disabled(self.sync.running)
                    .xsmall()
                    .ghost()
                    .child(
                        h_flex()
                            .gap_1p5()
                            .text_meta()
                            .text_color(muted)
                            .child(count(IconName::ArrowDown, incoming))
                            .child(count(IconName::ArrowUp, outgoing)),
                    )
                    .tooltip(t!("Sync: {incoming} to pull, {outgoing} to push", incoming = incoming, outgoing = outgoing))
                    .on_click(act(&view, |this, w, cx| this.sync_now(Prefer::Merge, true, w, cx))),
            );
        }

        let env = self.ws.active_env().map(|e| (e.id, e.name.clone(), e.color.as_deref().and_then(crate::palette::env_color)));
        let coll = self.tab().coll.filter(|c| self.ws.collection(*c).is_some());
        let right = h_flex()
            .gap_1()
            .items_center()
            .child(
                crate::ui::btn("status-vars")
                    .icon(Lucide::Braces)
                    .xsmall()
                    .ghost()
                    .tooltip(t!("Request variables"))
                    .on_click(act(&view, |this, w, cx| this.open_vars_dialog(w, cx))),
            )
            .when_some(env, |d, (id, name, color)| {
                let b = crate::ui::btn("status-env");
                let b = match color {
                    Some(c) => b.child(crate::ui::env_dot(c, 8.)),
                    None => b.icon(Lucide::Earth),
                };
                d.child(
                    b.xsmall()
                        .ghost()
                        .tooltip(t!("Edit environment '{name}'", name = name))
                        .on_click(act(&view, move |this, w, cx| this.open_env_dialog_at(EnvTarget::Env(id), coll, w, cx))),
                )
            });

        h_flex()
            .id("statusbar")
            .h(px(26.))
            .flex_none()
            .px_2()
            .justify_between()
            .items_center()
            .border_t_1()
            .border_color(border)
            .text_meta()
            .child(left)
            .child(right)
    }
}
