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
    pick(0xa3be8c, 0x6a8a52)
}
pub fn amber() -> Hsla {
    pick(0xebcb8b, 0xa8873a)
}
pub fn blue() -> Hsla {
    pick(0x81a1c1, 0x5e81ac)
}
pub fn purple() -> Hsla {
    pick(0xb48ead, 0x8f6a8a)
}
pub fn red() -> Hsla {
    pick(0xbf616a, 0xa5444f)
}
pub fn teal() -> Hsla {
    pick(0x8fbcbb, 0x4f8f8e)
}
pub fn pink() -> Hsla {
    pick(0xd08770, 0xb2654d)
}
pub fn cyan() -> Hsla {
    pick(0x88c0d0, 0x4f8a9a)
}
pub fn violet() -> Hsla {
    pick(0xa79bd1, 0x7a6fb0)
}

/// Color of an environment by its name (see `Environment::COLORS`).
pub fn env_color(name: &str) -> Option<Hsla> {
    Some(match name {
        "red" => red(),
        "amber" => amber(),
        "green" => green(),
        "teal" => teal(),
        "blue" => blue(),
        "purple" => purple(),
        "pink" => pink(),
        _ => return None,
    })
}

/// Reqster accent color: main button, focus, selection and active tab.
/// Background of a raised window such as Settings: a step lighter than the
/// canvas in dark mode, so it stands apart from the dimmed app behind it.
pub fn raised() -> Hsla {
    pick(0x1f2121, 0xffffff)
}

/// Side menu of a raised window.
pub fn raised_side() -> Hsla {
    pick(0x181a1a, 0xf3f4f6)
}

/// Border of a raised window and of the boxes inside it.
pub fn raised_border() -> Hsla {
    pick(0x323535, 0xe3e4e8)
}

pub fn accent() -> Hsla {
    pick(0x78aeed, 0x1c71d8)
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

/// Whether the dark theme is on.
pub fn is_dark() -> bool {
    DARK.load(Ordering::Relaxed)
}

/// Switches to the requested theme and applies the Reqster palette on top.
pub fn set_mode(dark: bool, window: Option<&mut Window>, cx: &mut App) {
    DARK.store(dark, Ordering::Relaxed);
    let mode = if dark { ThemeMode::Dark } else { ThemeMode::Light };
    Theme::change(mode, window, cx);
    Theme::update(cx, |theme| {
        theme.font_family = "Inter".into();
        theme.mono_font_size = gpui_kit::component::text_scale::text_px(12.);
        theme.radius = px(5.);
        theme.radius_lg = px(8.);
        let c = &mut theme.colors;
        let h = |v: u32| -> Hsla { rgb(v).into() };
        let white = h(0xffffff);
        if dark {
            // Canvas, card and borders.
            c.background = h(0x151616);
            c.foreground = h(0xd8dee9);
            c.border = h(0x222424);
            c.input = h(0x2a2c2c);
            c.sidebar = h(0x0c0d0d);
            c.sidebar_border = h(0x0c0d0d);
            c.title_bar = h(0x0c0d0d);
            c.title_bar_border = h(0x0c0d0d);
            c.tab_bar = h(0x151616);
            c.tab_bar_segmented = h(0x1a1c1c);
            c.tab_active = h(0x2c2f2f);
            c.list = h(0x151616);
            c.list_hover = h(0x1c1e1e);
            c.list_active = h(0x232626);
            c.list_active_border = h(0x232626);
            c.popover = h(0x191b1b);
            c.muted = h(0x1d1f1f);
            c.muted_foreground = h(0x8e95a3);
            c.secondary = h(0x242626);
            c.secondary_hover = h(0x2c2f2f);
            c.secondary_active = h(0x333636);
            c.primary = h(0x3584e4);
            c.primary_hover = h(0x4a90e8);
            c.primary_active = h(0x1c71d8);
            // Dims the app behind a dialog so the dialog stands out.
            c.overlay = gpui_kit::hsla(0., 0., 0., 0.55);
        } else {
            c.background = h(0xffffff);
            c.foreground = h(0x2e3440);
            c.border = h(0xedeef1);
            c.input = h(0xe3e4e8);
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
            c.muted_foreground = h(0x646b7b);
            c.secondary = h(0xeef0f3);
            c.secondary_hover = h(0xe4e6ea);
            c.secondary_active = h(0xd9dbe1);
            c.primary = h(0x3584e4);
            c.primary_hover = h(0x1c71d8);
            c.primary_active = h(0x1a5fb4);
            c.overlay = gpui_kit::hsla(0., 0., 0., 0.18);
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
        if let Some(hl) = nord_highlight(&theme.highlight_theme, dark) {
            theme.highlight_theme = hl;
        }
    });
}

/// Syntax colors taken from the same Nord palette as the method badges,
/// with the deeper shades in the light theme: strings green, numbers and
/// constants orange, keys and tags blue, keywords violet, types teal and
/// comments gray. Fonts and editor colors stay as the base theme has them.
fn nord_highlight(
    base: &std::sync::Arc<gpui_kit::component::highlighter::HighlightTheme>,
    dark: bool,
) -> Option<std::sync::Arc<gpui_kit::component::highlighter::HighlightTheme>> {
    let p = |d: &str, l: &str| serde_json::json!({ "color": if dark { d } else { l } });
    let green = p("#a3be8c", "#6a8a52");
    let orange = p("#d08770", "#b2654d");
    let blue = p("#81a1c1", "#5e81ac");
    let light_blue = p("#88c0d0", "#4f8a9a");
    let violet = p("#b48ead", "#8f6a8a");
    let teal = p("#8fbcbb", "#4f8f8e");
    let red = p("#bf616a", "#a5444f");
    let gray = p("#7b88a1", "#6b7488");
    let text = p("#d8dee9", "#2e3440");
    let syntax = serde_json::json!({
        "attribute": teal,
        "boolean": orange,
        "comment": gray,
        "comment.doc": gray,
        "constant": orange,
        "constructor": teal,
        "embedded": text,
        "emphasis": { "font_style": "italic" },
        "emphasis.strong": { "font_weight": 700 },
        "enum": teal,
        "function": light_blue,
        "keyword": violet,
        "link_text": { "color": if dark { "#88c0d0" } else { "#4f8a9a" }, "font_style": "normal" },
        "link_uri": { "color": if dark { "#7b88a1" } else { "#6b7488" }, "font_style": "italic" },
        "number": orange,
        "operator": text,
        "property": blue,
        "string": green,
        "string.escape": teal,
        "string.regex": teal,
        "string.special": green,
        "string.special.symbol": green,
        "tag": blue,
        "text.literal": green,
        "text.code.span": green,
        "title": { "color": if dark { "#ebcb8b" } else { "#a8873a" }, "font_weight": 600 },
        "type": teal,
        "variable": text,
        "variable.special": red,
    });
    let mut v = serde_json::to_value(base.as_ref()).ok()?;
    v.get_mut("style")?.as_object_mut()?.insert("syntax".into(), syntax);
    let theme = serde_json::from_value(v).ok()?;
    Some(std::sync::Arc::new(theme))
}

/// The app's type scale. Every text uses one of these four sizes, so the
/// screens look even: 11 for details, 12 for the main text, 14 for titles
/// and 15 for the title of a page. The text size chosen in Settings adds
/// the same step to all of them.
/// Width of a column of method badges, grown with the text size so a long
/// method such as MQTT never touches the name next to it.
pub fn badge_w(base: f32) -> gpui_kit::Pixels {
    px(base + gpui_kit::component::text_scale::text_delta() * 3.5)
}

pub trait TextScale: gpui_kit::Styled + Sized {
    /// Details next to the main text: counts, hints, method badges.
    fn text_meta(self) -> Self {
        self.text_size(gpui_kit::component::text_scale::text_px(11.))
    }
    /// The main text: tree, tabs, fields, buttons and rows.
    fn text_body(self) -> Self {
        self.text_size(gpui_kit::component::text_scale::text_px(12.))
    }
    /// Titles of dialogs and groups.
    fn text_title(self) -> Self {
        self.text_size(gpui_kit::component::text_scale::text_px(14.))
    }
    /// The title of a page, such as a section of Settings.
    fn text_heading(self) -> Self {
        self.text_size(gpui_kit::component::text_scale::text_px(15.))
    }
}

impl<T: gpui_kit::Styled> TextScale for T {}
