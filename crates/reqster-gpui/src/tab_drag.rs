//! Dragging an open tab to a new place in the tab strip, the way browser tabs
//! reorder. The tab under the pointer remembers which half the drop lands on,
//! and a thin line shows that edge while the drag is over it.

use crate::palette::TextScale as _;
use gpui_kit::component::{ActiveTheme as _, h_flex};
use gpui_kit::*;

use crate::app::Reqster;

/// The tab being dragged, also drawn as the label that follows the pointer.
#[derive(Clone)]
pub struct DragTab {
    pub from: usize,
    pub label: SharedString,
    pub badge: (&'static str, Hsla),
    /// Where the tab was grabbed; the label keeps that offset.
    pub grab: Point<Pixels>,
}

impl Render for DragTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let pill = h_flex()
            .gap_2()
            .h(px(28.))
            .px_3()
            .max_w(px(240.))
            .rounded(px(5.))
            .bg(theme.popover)
            .border_1()
            .border_color(theme.border)
            .shadow_md()
            .text_body()
            .text_color(theme.foreground)
            .child(div().text_meta().font_weight(FontWeight::BOLD).text_color(self.badge.1).child(self.badge.0))
            .child(div().truncate().child(self.label.clone()));
        div().pl(self.grab.x).pt(self.grab.y).child(pill)
    }
}

/// Where a tab dropped on target `ix` ends up once it leaves `from`.
/// `after` is true when the pointer is on the target's right half.
pub fn reorder_to(from: usize, ix: usize, after: bool) -> usize {
    let target = ix + usize::from(after);
    if target > from { target - 1 } else { target }
}

impl Reqster {
    /// Moves the tab at `from` to `to`, keeping the same tab selected.
    pub fn move_tab(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        let n = self.tabs.len();
        if from >= n || to >= n || from == to {
            return;
        }
        let active_uid = self.tab().uid;
        let t = self.tabs.remove(from);
        self.tabs.insert(to, t);
        self.active = self.tabs.iter().position(|t| t.uid == active_uid).unwrap_or(0);
        self.save_open_tabs();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::reorder_to;

    #[test]
    fn drop_places() {
        // Moving right: onto the left half lands before the target.
        assert_eq!(reorder_to(0, 2, false), 1);
        assert_eq!(reorder_to(0, 2, true), 2);
        // Moving left.
        assert_eq!(reorder_to(3, 1, false), 1);
        assert_eq!(reorder_to(3, 1, true), 2);
        // Onto itself stays put.
        assert_eq!(reorder_to(2, 2, false), 2);
        assert_eq!(reorder_to(2, 2, true), 2);
    }
}
