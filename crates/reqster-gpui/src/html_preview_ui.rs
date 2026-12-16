//! Preview of web pages in the response: the page's text with its format
//! (headings, lists, tables, links), and a button that opens the page in
//! the system browser exactly as the server sent it.

use crate::toast::Toast as _;
use gpui_kit::component::text::{TextView, TextViewState};
use gpui_kit::*;
use reqster_core::formatting;
use reqster_core::t;

use crate::app::*;

impl Reqster {
    /// Is the current response shown as a page preview?
    pub fn html_preview_active(&self) -> bool {
        self.ws.settings.html_preview && !self.resp_hex && matches!(&self.tab().response, Some(RespState::Ok(r)) if r.is_html())
    }

    /// Address the response came from, used for relative links.
    fn response_url(&self) -> String {
        match &self.tab().response {
            Some(RespState::Ok(r)) if !r.final_url.is_empty() => r.final_url.clone(),
            Some(RespState::Ok(r)) => r.sent.url.clone(),
            _ => String::new(),
        }
    }

    /// The page with its format. It is parsed once per response.
    pub fn render_html_preview(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let state = match &self.html_view {
            Some(s) => s.clone(),
            None => {
                let text = match &self.tab().response {
                    Some(RespState::Ok(r)) => formatting::without_head(&r.body_text()),
                    _ => String::new(),
                };
                let s = cx.new(|cx| TextViewState::html(&text, cx));
                self.html_view = Some(s.clone());
                s
            }
        };
        let base = self.response_url();
        div()
            .id("resp-html-scroll")
            .size_full()
            .overflow_hidden()
            .child(
                TextView::new(&state)
                    .scrollable(true)
                    .selectable(true)
                    .size_full()
                    .px_4()
                    .py_3()
                    .on_link_click(move |href, _, _, cx| {
                        if let Some(url) = formatting::resolve_link(&base, href) {
                            cx.open_url(&url);
                        }
                    }),
            )
            .into_any_element()
    }

    /// Saves the page to a temporary file and opens it in the browser. Its
    /// relative links and images keep pointing to the server.
    pub fn open_response_in_browser(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let body = match &self.tab().response {
            Some(RespState::Ok(r)) => r.body_text(),
            _ => return,
        };
        let page = formatting::with_base_href(&body, &self.response_url());
        let path = std::env::temp_dir().join(format!("reqster-preview-{}.html", uuid::Uuid::new_v4()));
        match std::fs::write(&path, page) {
            Ok(()) => {
                let p = path.to_string_lossy().replace('\\', "/");
                cx.open_url(&format!("file:///{}", p.trim_start_matches('/')));
            }
            Err(e) => window.toast(t!("The page could not be opened: {error}", error = e.to_string()), cx),
        }
    }
}
