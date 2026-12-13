//! Reqster's own colors.
//!
//! Methods, states and request types have a fixed hue, but the lightness
//! changes with the theme: light tones on a dark background and deep tones on
//! a light one, so the text reads well on both (contrast of 4.5:1 or more).
//! The UI uses two layers of gray: the work background and a slightly
//! different layer for the sidebar, the top bar and the tabs.

use std::sync::atomic::{AtomicBool, Ordering};

use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::{App, Hsla, Window, px, rgb};

static DARK: AtomicBool = AtomicBool::new(true);

fn pick(dark: u32, light: u32) -> Hsla {
    rgb(if DARK.load(Ordering::Relaxed) { dark } else { light }).into()
}

pub fn green() -> Hsla {
    pick(0x4ade80, 0x15803d)
}
pub fn amber() -> Hsla {
    pick(0xfbbf24, 0xb45309)
}
pub fn blue() -> Hsla {
    pick(0x60a5fa, 0x1d4ed8)
}
pub fn purple() -> Hsla {
    pick(0xc084fc, 0x7e22ce)
}
pub fn red() -> Hsla {
    pick(0xf87171, 0xb91c1c)
}
pub fn teal() -> Hsla {
    pick(0x2dd4bf, 0x0f766e)
}
pub fn pink() -> Hsla {
    pick(0xf472b6, 0xbe185d)
}
pub fn cyan() -> Hsla {
    pick(0x22d3ee, 0x0e7490)
}
pub fn violet() -> Hsla {
    pick(0xa78bfa, 0x6d28d9)
}

/// Reqster accent color: main button, focus, selection and active tab.
pub fn accent() -> Hsla {
    pick(0x6366f1, 0x4f46e5)
}

/// Registers the Inter typeface bundled with the program, so the app looks
/// the same even if the system does not have it installed.
pub fn load_fonts(cx: &mut App) {
    let fonts: Vec<std::borrow::Cow<'static, [u8]>> = vec![
        std::borrow::Cow::Borrowed(include_bytes!("../assets/fonts/Inter-Regular.otf").as_slice()),
        std::borrow::Cow::Borrowed(include_bytes!("../assets/fonts/Inter-Medium.otf").as_slice()),
        std::borrow::Cow::Borrowed(include_bytes!("../assets/fonts/Inter-SemiBold.otf").as_slice()),
        std::borrow::Cow::Borrowed(include_bytes!("../assets/fonts/Inter-Bold.otf").as_slice()),
    ];
    if let Err(e) = cx.text_system().add_fonts(fonts) {
        eprintln!("Could not load the Inter typeface: {e}");
    }
}

/// Switches to the requested theme and applies the Reqster palette on top.
pub fn set_mode(dark: bool, window: Option<&mut Window>, cx: &mut App) {
    DARK.store(dark, Ordering::Relaxed);
    let mode = if dark { ThemeMode::Dark } else { ThemeMode::Light };
    Theme::change(mode, window, cx);
    Theme::update(cx, |theme| {
        theme.font_family = "Inter".into();
        theme.radius = px(7.);
        theme.radius_lg = px(12.);
        let c = &mut theme.colors;
        let h = |v: u32| -> Hsla { rgb(v).into() };
        let white = h(0xffffff);
        if dark {
            // Canvas, card and borders.
            c.background = h(0x16171b);
            c.foreground = h(0xededf0);
            c.border = h(0x27292f);
            c.input = h(0x2f3138);
            c.sidebar = h(0x0e0f12);
            c.sidebar_border = h(0x0e0f12);
            c.title_bar = h(0x0e0f12);
            c.title_bar_border = h(0x0e0f12);
            c.tab_bar = h(0x16171b);
            c.tab_bar_segmented = h(0x1b1c21);
            c.tab_active = h(0x2a2c33);
            c.list = h(0x16171b);
            c.list_hover = h(0x1c1d22);
            c.list_active = h(0x23252b);
            c.list_active_border = h(0x23252b);
            c.popover = h(0x1a1b20);
            c.muted = h(0x1e2025);
            c.muted_foreground = h(0x9a9da7);
            c.secondary = h(0x24262c);
            c.secondary_hover = h(0x2c2e35);
            c.secondary_active = h(0x33363e);
            c.primary = h(0x5b5ef0);
            c.primary_hover = h(0x6b6ef5);
            c.primary_active = h(0x4f52dc);
        } else {
            c.background = h(0xffffff);
            c.foreground = h(0x17181c);
            c.border = h(0xe6e7eb);
            c.input = h(0xdcdde3);
            c.sidebar = h(0xf3f4f6);
            c.sidebar_border = h(0xf3f4f6);
            c.title_bar = h(0xf3f4f6);
            c.title_bar_border = h(0xf3f4f6);
            c.tab_bar = h(0xffffff);
            c.tab_bar_segmented = h(0xe7e8ec);
            c.tab_active = h(0xffffff);
            c.list = h(0xffffff);
            c.list_hover = h(0xe9eaee);
            c.list_active = h(0xe2e4ea);
            c.list_active_border = h(0xe2e4ea);
            c.popover = h(0xffffff);
            c.muted = h(0xf1f2f5);
            c.muted_foreground = h(0x5e616b);
            c.secondary = h(0xeef0f3);
            c.secondary_hover = h(0xe4e6ea);
            c.secondary_active = h(0xd9dbe1);
            c.primary = h(0x4f46e5);
            c.primary_hover = h(0x4338ca);
            c.primary_active = h(0x3730a3);
        }
        c.primary_foreground = white;
        c.button_primary = c.primary;
        c.button_primary_hover = c.primary_hover;
        c.button_primary_active = c.primary_active;
        c.button_primary_foreground = white;
        c.ring = accent();
        c.caret = accent();
        c.selection = accent().opacity(0.28);
        c.link = accent();
        c.link_hover = c.primary_hover;
        c.link_active = c.primary_active;
        c.tab_active_foreground = c.foreground;
        c.warning = amber();
        c.success = green();
    });
}
