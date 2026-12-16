//! Short notices at the corner of the window.

use gpui_kit::component::{WindowExt as _, notification::Notification};
use gpui_kit::{App, Styled as _, Window, rgb};

/// Shows a notice on a surface of its own with a clear edge, so it stands
/// apart from the window in the light theme as well as the dark one.
pub trait Toast {
    fn toast(&mut self, note: impl Into<Notification>, cx: &mut App);
}

impl Toast for Window {
    fn toast(&mut self, note: impl Into<Notification>, cx: &mut App) {
        let (surface, edge) = if crate::palette::is_dark() { (0x262929, 0x3a3e3e) } else { (0xf4f5f7, 0xd3d6dc) };
        self.push_notification(note.into().bg(rgb(surface)).border_color(rgb(edge)), cx);
    }
}
