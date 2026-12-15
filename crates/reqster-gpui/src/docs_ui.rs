//! Collection documentation: description, browser preview and export to
//! HTML or Markdown.

use gpui_kit::component::WindowExt as _;
use gpui_kit::*;
use reqster_core::{docs, t};
use uuid::Uuid;

use crate::app::Reqster;

type Cx<'a> = Context<'a, Reqster>;

/// File name without odd characters.
fn file_stem(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '-' })
        .collect();
    let s = s.trim_matches('-').to_string();
    if s.is_empty() { "collection".into() } else { s }
}

impl Reqster {
    /// Saves the description written in the dialog.
    pub(crate) fn save_collection_description(&mut self, cid: Uuid, cx: &mut Cx) {
        let text = self.dlg_md.read(cx).value().to_string();
        if let Some(c) = self.ws.collection_mut(cid) {
            if c.description != text {
                c.description = text;
                self.persist();
            }
        }
    }

    /// Writes the page to the data folder and opens it in the browser.
    pub(crate) fn docs_preview(&mut self, cid: Uuid, window: &mut Window, cx: &mut Cx) {
        self.save_collection_description(cid, cx);
        let Some(c) = self.ws.collection(cid) else { return };
        let dir = reqster_core::store::data_dir().join("docs");
        let path = dir.join(format!("{}.html", file_stem(&c.name)));
        let res = std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&path, docs::collection_html(c)));
        match res {
            Ok(_) => {
                let p = path.display().to_string().replace('\\', "/");
                cx.open_url(&format!("file:///{}", p.trim_start_matches('/')))
            }
            Err(e) => window.push_notification(t!("Could not create the page: {e}", e = e), cx),
        }
    }

    pub(crate) fn docs_export(&mut self, cid: Uuid, markdown: bool, window: &mut Window, cx: &mut Cx) {
        self.save_collection_description(cid, cx);
        let Some(c) = self.ws.collection(cid) else { return };
        let (text, ext) = if markdown { (docs::collection_markdown(c), "md") } else { (docs::collection_html(c), "html") };
        let file = format!("{}.{ext}", file_stem(&c.name));
        if let Some(path) = rfd::FileDialog::new().set_file_name(file).save_file() {
            match std::fs::write(&path, text) {
                Ok(_) => window.push_notification(t!("Documentation saved to {path}", path = path.display()), cx),
                Err(e) => window.push_notification(t!("Could not save: {e}", e = e), cx),
            }
        }
    }
}
