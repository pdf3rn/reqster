//! Starts and stops the mock server of each collection from its menu.

use gpui_kit::component::WindowExt as _;
use gpui_kit::*;
use reqster_core::mock::{self, MockTable};
use reqster_core::t;
use uuid::Uuid;

use crate::app::Reqster;

impl Reqster {
    pub fn mock_url(&self, cid: Uuid) -> Option<String> {
        self.mocks.get(&cid).filter(|m| m.is_running()).map(|m| m.url())
    }

    pub fn toggle_mock(&mut self, cid: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(m) = self.mocks.remove(&cid) {
            m.stop();
            window.push_notification(t!("Mock server stopped."), cx);
            cx.notify();
            return;
        }
        let Some(c) = self.ws.collection(cid) else {
            return;
        };
        let table = MockTable::from_collection(c);
        if table.is_empty() {
            window.push_notification(
                t!("This collection has no saved response examples yet. Save a response as an example first."),
                cx,
            );
            return;
        }
        let routes = table.len();
        match self.rt.block_on(mock::start(table, 0)) {
            Ok(srv) => {
                let url = srv.url();
                cx.write_to_clipboard(ClipboardItem::new_string(url.clone()));
                self.mocks.insert(cid, srv);
                window.push_notification(
                    t!("Mock server at {url} with {n} routes. The address was copied.", url = url, n = routes),
                    cx,
                );
                cx.notify();
            }
            Err(e) => window.push_notification(t!("Could not start the mock server: {e}", e = e), cx),
        }
    }

    pub fn copy_mock_url(&mut self, cid: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(url) = self.mock_url(cid) {
            cx.write_to_clipboard(ClipboardItem::new_string(url));
            window.push_notification(t!("Address copied."), cx);
        }
    }

    /// Running servers answer with the collection as it is now.
    pub fn refresh_mocks(&self) {
        for (cid, srv) in &self.mocks {
            if let Some(c) = self.ws.collection(*cid) {
                if let Ok(mut t) = srv.table.write() {
                    *t = MockTable::from_collection(c);
                }
            }
        }
    }
}
