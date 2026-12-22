//! Reqster: desktop API client built with GPUI (GPU accelerated).

// On Windows, the release build opens without the black console behind it.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod file_dialog;
mod import_ui;
mod vars_ui;
mod reqvars_ui;
mod statusbar_ui;
mod breadcrumb;
mod cookies_ui;
mod tree_ui;
mod auth_ui;
mod quick_search_ui;
mod certs_ui;
mod docs_ui;
mod examples_ui;
mod spaces_ui;
mod repo_ui;
mod graphql_ui;
mod kv;
mod palette;
mod toast;
mod realtime;
mod ui;
mod ui_help;
mod ui_rt;
mod json_view_ui;
mod var_complete;
mod mock_ui;
mod url_marks;
mod vault_ui;
mod html_preview_ui;
mod settings_ui;
mod binary_ui;
mod coll_ui;
mod session_ui;
mod reqsettings_ui;
mod tab_drag;

use app::{
    CloseTab, FocusSearch, QuickSearch, FocusUrl, FormatBody, NewTab, NextTab, OpenSettings, PrevTab, ReopenTab, Reqster, SaveRequest,
    SendRequest, ShowCode, ShowShortcuts,
};
use gpui_kit::*;

// Lucide icons that are not in the gpui-kit basic set.
gpui_kit::assets::icon_assets!(ExtraIcons, [
    SendHorizontal, Import, FolderPlus, Earth, FlaskConical, Variable, CodeXml,
    Library, Clock, SlidersHorizontal, KeyRound, List, ListEnd, Braces, Cookie, FileOutput, FileCode, FileUp,
    Zap, Save, Trash, Pencil, CopyPlus, Download, Plug, Unplug, MessageSquare, MessagesSquare,
    BookmarkPlus, Server, ServerOff, WandSparkles, Lock, LockOpen, Eraser, Radio, Keyboard, FolderInput, Terminal, ExternalLink, RotateCcw, Wrench,
    Layers, GitBranch, Cloud, CloudOff, CloudCheck, RefreshCw, Unlink, CornerDownLeft, BookOpenText, Inbox, FileKey, FileText,
    ChevronsUpDown, ChevronsDownUp, PanelRight, PanelBottom, Route, Timer, ListTree, TextSearch, Languages, LockKeyhole, ShieldAlert, CircleSlash,
    ShieldCheck, Database, Copy, Binary, FileArchive, FileMusic, FilePlay, FileSpreadsheet, Paperclip, FolderOpen, ListPlus, Bookmark,
    FolderGit2, GitBranchPlus, CloudUpload, CloudDownload, ListFilter, Send, GripVertical
]);

/// Basic icons plus the ones Reqster adds.
struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<std::borrow::Cow<'static, [u8]>>> {
        if let Some(bytes) = ExtraIcons.load(path)? {
            return Ok(Some(bytes));
        }
        gpui_kit::assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = gpui_kit::assets::Assets.list(path)?;
        paths.extend(ExtraIcons.list(path)?);
        paths.sort();
        paths.dedup();
        Ok(paths)
    }
}

/// Window icon (used by X11 and the taskbar; on Wayland the desktop takes it
/// from the .desktop file).
fn window_icon() -> Option<std::sync::Arc<image::RgbaImage>> {
    let png = include_bytes!("../assets/icon/reqster-256.png");
    image::load_from_memory_with_format(png, image::ImageFormat::Png)
        .ok()
        .map(|i| std::sync::Arc::new(i.to_rgba8()))
}

fn main() {
    gpui_kit::application()
        .with_assets(AppAssets)
        .run(|cx| {
            gpui_kit::init(cx);
            palette::load_fonts(cx);
            palette::set_mode(true, None, cx);
            cx.bind_keys([
                KeyBinding::new("ctrl-enter", SendRequest, None),
                KeyBinding::new("cmd-enter", SendRequest, None),
                KeyBinding::new("ctrl-s", SaveRequest, None),
                KeyBinding::new("cmd-s", SaveRequest, None),
                KeyBinding::new("ctrl-t", NewTab, None),
                KeyBinding::new("cmd-t", NewTab, None),
                KeyBinding::new("ctrl-w", CloseTab, None),
                KeyBinding::new("cmd-w", CloseTab, None),
                KeyBinding::new("ctrl-shift-t", ReopenTab, None),
                KeyBinding::new("cmd-shift-t", ReopenTab, None),
                KeyBinding::new("ctrl-tab", NextTab, None),
                KeyBinding::new("ctrl-shift-tab", PrevTab, None),
                KeyBinding::new("ctrl-pagedown", NextTab, None),
                KeyBinding::new("ctrl-pageup", PrevTab, None),
                KeyBinding::new("ctrl-k", QuickSearch, None),
                KeyBinding::new("cmd-k", QuickSearch, None),
                KeyBinding::new("ctrl-p", QuickSearch, None),
                KeyBinding::new("cmd-p", QuickSearch, None),
                KeyBinding::new("ctrl-shift-k", FocusSearch, None),
                KeyBinding::new("cmd-shift-k", FocusSearch, None),
                KeyBinding::new("ctrl-l", FocusUrl, None),
                KeyBinding::new("cmd-l", FocusUrl, None),
                KeyBinding::new("ctrl-/", ShowShortcuts, None),
                KeyBinding::new("cmd-/", ShowShortcuts, None),
                KeyBinding::new("f1", ShowShortcuts, None),
                KeyBinding::new("ctrl-,", OpenSettings, None),
                KeyBinding::new("cmd-,", OpenSettings, None),
                KeyBinding::new("ctrl-space", gpui_kit::component::input::ShowCompletions, Some("Input && mode == editor")),
                KeyBinding::new("ctrl-shift-f", FormatBody, None),
                KeyBinding::new("cmd-shift-f", FormatBody, None),
                KeyBinding::new("ctrl-shift-c", ShowCode, None),
                KeyBinding::new("cmd-shift-c", ShowCode, None),
            ]);
            let bounds = Bounds::centered(None, size(px(1280.), px(820.)), cx);
            // The app's own title bar (the default) draws the window buttons
            // in the top bar; the system one keeps the usual frame.
            let own_bar = !reqster_core::spaces::load_index().system_title_bar;
            let base = if own_bar {
                WindowOptions {
                    titlebar: Some(TitlebarOptions {
                        title: Some("Reqster".into()),
                        ..gpui_kit::component::TitleBar::title_bar_options()
                    }),
                    #[cfg(target_os = "linux")]
                    window_decorations: Some(WindowDecorations::Client),
                    ..gpui_kit::component::TitleBar::window_options()
                }
            } else {
                WindowOptions {
                    titlebar: Some(TitlebarOptions { title: Some("Reqster".into()), ..Default::default() }),
                    ..Default::default()
                }
            };
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(720.), px(480.))),
                    app_id: Some("dev.reqster.Reqster".into()),
                    icon: window_icon(),
                    ..base
                },
                cx,
                |window, cx| {
                    let view = cx.new(|cx| Reqster::new(window, cx));
                    view.read(cx).focus.clone().focus(window, cx);
                    view
                },
            )
            .detach_and_log_err(cx);
        });
}
