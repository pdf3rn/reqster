//! Open tabs survive closing the app: they are written a moment after
//! they change and when the app quits, and come back on the next start.

use std::time::Duration;

use gpui_kit::*;
use reqster_core::session::{self, OpenTab, OpenTabs};

use crate::app::*;

const TICK: Duration = Duration::from_secs(2);

impl Reqster {
    /// Puts back the tabs that were open in the active space.
    pub fn restore_open_tabs(&mut self) {
        self.last_tabs_json.clear();
        let folder = self.spaces.active().folder();
        let Some(saved) = session::load(&folder) else { return };
        let saved = session::reconcile(saved, &self.ws);
        self.expanded = saved.expanded.iter().copied().collect();
        if saved.tabs.is_empty() {
            return;
        }
        self.tabs = saved
            .tabs
            .into_iter()
            .map(|t| {
                let mut tab = Tab::new(t.req, t.coll);
                tab.dirty = t.dirty;
                tab
            })
            .collect();
        self.active = saved.active;
    }

    /// Writes the open tabs if they changed since the last time.
    pub fn save_open_tabs(&mut self) {
        let open = OpenTabs {
            active: self.active.min(self.tabs.len().saturating_sub(1)),
            tabs: self
                .tabs
                .iter()
                .map(|t| OpenTab { req: t.req.clone(), coll: t.coll, dirty: t.dirty })
                .collect(),
            expanded: {
                let mut ids: Vec<_> = self.expanded.iter().copied().collect();
                ids.sort();
                ids
            },
        };
        let json = session::to_json(&open);
        if json == self.last_tabs_json {
            return;
        }
        match session::save_json(&self.spaces.active().folder(), &json) {
            Ok(()) => self.last_tabs_json = json,
            Err(e) => eprintln!("could not save the open tabs: {e}"),
        }
    }

    /// Saves the tabs every few seconds and once more when the app quits.
    pub fn start_tabs_saver(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| loop {
            cx.background_executor().timer(TICK).await;
            if this.update(cx, |this, _| this.save_open_tabs()).is_err() {
                break;
            }
        })
        .detach();
        let quit = cx.on_app_quit(|this, _| {
            this.save_open_tabs();
            async {}
        });
        self._subs.push(quit);
    }
}
