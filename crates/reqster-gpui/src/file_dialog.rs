//! System file dialogs that do not block the window.
//!
//! A blocking dialog runs its own message loop on the UI thread. On Windows
//! that loop calls back into the window while the app is busy and the app
//! closes. These helpers open the dialog on its own thread and come back to
//! the window with the chosen path.

use std::path::PathBuf;

use gpui_kit::*;
use rfd::AsyncFileDialog;

/// Asks for one file to open.
pub fn open<T: 'static>(
    dialog: AsyncFileDialog,
    window: &mut Window,
    cx: &mut Context<T>,
    done: impl FnOnce(&mut T, PathBuf, &mut Window, &mut Context<T>) + 'static,
) {
    let pick = dialog.pick_file();
    cx.spawn_in(window, async move |this, cx| {
        if let Some(file) = pick.await {
            let path = file.path().to_path_buf();
            let _ = this.update_in(cx, |this, w, cx| done(this, path, w, cx));
        }
    })
    .detach();
}

/// Asks for one or more files to open.
pub fn open_many<T: 'static>(
    dialog: AsyncFileDialog,
    window: &mut Window,
    cx: &mut Context<T>,
    done: impl FnOnce(&mut T, Vec<PathBuf>, &mut Window, &mut Context<T>) + 'static,
) {
    let pick = dialog.pick_files();
    cx.spawn_in(window, async move |this, cx| {
        if let Some(files) = pick.await {
            let paths = files.iter().map(|f| f.path().to_path_buf()).collect();
            let _ = this.update_in(cx, |this, w, cx| done(this, paths, w, cx));
        }
    })
    .detach();
}

/// Asks for a folder.
pub fn open_folder<T: 'static>(
    dialog: AsyncFileDialog,
    window: &mut Window,
    cx: &mut Context<T>,
    done: impl FnOnce(&mut T, PathBuf, &mut Window, &mut Context<T>) + 'static,
) {
    let pick = dialog.pick_folder();
    cx.spawn_in(window, async move |this, cx| {
        if let Some(dir) = pick.await {
            let path = dir.path().to_path_buf();
            let _ = this.update_in(cx, |this, w, cx| done(this, path, w, cx));
        }
    })
    .detach();
}

/// Asks where to save a file, suggesting `name`.
pub fn save<T: 'static>(
    name: impl Into<String>,
    window: &mut Window,
    cx: &mut Context<T>,
    done: impl FnOnce(&mut T, PathBuf, &mut Window, &mut Context<T>) + 'static,
) {
    let pick = AsyncFileDialog::new().set_file_name(name).save_file();
    cx.spawn_in(window, async move |this, cx| {
        if let Some(file) = pick.await {
            let path = file.path().to_path_buf();
            let _ = this.update_in(cx, |this, w, cx| done(this, path, w, cx));
        }
    })
    .detach();
}

