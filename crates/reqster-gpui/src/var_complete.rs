//! Variable autocomplete after `{{`: a completion provider for the code
//! editors (body, GraphQL variables, messages) and a small list under the
//! URL bar, which is a single-line input without completion support.

use crate::palette::TextScale as _;
use std::cell::RefCell;
use std::rc::Rc;

use anyhow::Result;
use gpui_kit::component::{
    input::{CompletionProvider, Enter, Escape, IndentInline, MoveDown, MoveUp, Rope, RopeExt as _},
    v_flex, h_flex, ActiveTheme as _,
};
use gpui_kit::*;
use gpui_kit::prelude::FluentBuilder as _;
use lsp_types::{
    CompletionContext, CompletionItem, CompletionItemKind, CompletionResponse, CompletionTextEdit, Documentation,
    Range as LspRange, TextEdit,
};
use reqster_core::vars::{self, VarOrigin, VarSuggestion};

use crate::app::Reqster;

/// List shared between the app and the providers. The app refreshes it when
/// it draws, so it follows the active environment and the tab's collection.
pub type SharedVars = Rc<RefCell<Vec<VarSuggestion>>>;

/// How many entries the URL list shows at most.
const URL_MAX: usize = 8;

fn kind_for(origin: VarOrigin) -> CompletionItemKind {
    match origin {
        VarOrigin::Environment => CompletionItemKind::VARIABLE,
        VarOrigin::Folder | VarOrigin::Collection => CompletionItemKind::FIELD,
        VarOrigin::Global => CompletionItemKind::CONSTANT,
        VarOrigin::Vault => CompletionItemKind::KEYWORD,
        VarOrigin::Dynamic => CompletionItemKind::FUNCTION,
    }
}

/// Length of the `}}` (or the single `}` an editor closed on its own) right
/// after the cursor, so picking a name doesn't leave extra braces.
pub(crate) fn closing_len(text: &str, cursor: usize) -> usize {
    let after = text.get(cursor..).unwrap_or("");
    if after.starts_with("}}") {
        2
    } else if after.starts_with('}') {
        1
    } else {
        0
    }
}

fn short(value: &str) -> String {
    let one_line: String = value.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    if one_line.chars().count() > 48 {
        let cut: String = one_line.chars().take(47).collect();
        format!("{cut}\u{2026}")
    } else {
        one_line
    }
}

pub struct VarCompletions {
    pub vars: SharedVars,
}

impl CompletionProvider for VarCompletions {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        _trigger: CompletionContext,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Task<Result<CompletionResponse>> {
        let src = text.to_string();
        let Some((start, partial)) = vars::open_var_at(&src, offset) else {
            return Task::ready(Ok(CompletionResponse::Array(Vec::new())));
        };
        let end = offset + closing_len(&src, offset);
        let range = LspRange {
            start: text.offset_to_position(start),
            end: text.offset_to_position(end),
        };
        let all = self.vars.borrow();
        let items = vars::filter_suggestions(&all, partial)
            .into_iter()
            .map(|s| CompletionItem {
                label: s.name.clone(),
                kind: Some(kind_for(s.origin)),
                detail: Some(s.origin.label().to_string()),
                documentation: (!s.preview.is_empty()).then(|| Documentation::String(short(&s.preview))),
                text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                    range,
                    new_text: format!("{{{{{}}}}}", s.name),
                })),
                ..Default::default()
            })
            .collect();
        Task::ready(Ok(CompletionResponse::Array(items)))
    }

    fn is_completion_trigger(&self, _offset: usize, new_text: &str, _cx: &mut App) -> bool {
        !new_text.is_empty()
            && new_text
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '{' | '_' | '$' | '-' | '.'))
    }
}

/// Matches for the `{{` being typed in the URL bar.
pub struct UrlVarMatch {
    pub start: usize,
    pub end: usize,
    pub items: Vec<VarSuggestion>,
}

impl Reqster {
    /// Recomputes the list the providers and the URL bar read.
    pub fn refresh_var_list(&self) {
        let list = vars::suggestions(&self.ws, self.tab().coll, self.tab_item(self.tab().coll));
        *self.var_list.borrow_mut() = list;
    }

    pub fn url_var_match(&self, cx: &App) -> Option<UrlVarMatch> {
        let st = self.url.read(cx);
        let text = st.value().to_string();
        let cursor = st.cursor();
        let (start, partial) = vars::open_var_at(&text, cursor)?;
        if self.url_var_dismissed == Some(start) {
            return None;
        }
        let all = self.var_list.borrow();
        let items: Vec<VarSuggestion> =
            vars::filter_suggestions(&all, partial).into_iter().take(URL_MAX).cloned().collect();
        if items.is_empty() {
            return None;
        }
        Some(UrlVarMatch { start, end: cursor + closing_len(&text, cursor), items })
    }

    pub fn pick_url_var(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = self.url_var_match(cx) else {
            return;
        };
        let Some(s) = m.items.get(ix.min(m.items.len() - 1)) else {
            return;
        };
        let new_text = format!("{{{{{}}}}}", s.name);
        let range = m.start..m.end;
        self.url.update(cx, |st, cx| {
            st.set_selected_range(range, cx);
            st.replace(new_text, window, cx);
            st.focus(window, cx);
        });
        self.url_var_sel = 0;
        let v = self.url.read(cx).value().to_string();
        self.apply_url_text(v, window, cx);
    }

    fn url_var_step(&mut self, delta: isize, cx: &mut Context<Self>) -> bool {
        let Some(m) = self.url_var_match(cx) else {
            return false;
        };
        let n = m.items.len() as isize;
        self.url_var_sel = (((self.url_var_sel as isize + delta) % n + n) % n) as usize;
        cx.notify();
        true
    }

    /// Wraps the URL input so the arrows, Enter, Tab and Escape drive the list
    /// while it is open, and draws the list under the text.
    pub fn url_with_var_menu(&self, input: impl IntoElement, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let mut wrap = div()
            .flex_1()
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| {
                if !this.url_var_step(1, cx) {
                    cx.propagate();
                }
            }))
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| {
                if !this.url_var_step(-1, cx) {
                    cx.propagate();
                }
            }))
            .capture_action(cx.listener(|this, a: &Enter, w, cx| {
                if a.secondary || this.url_var_match(cx).is_none() {
                    cx.propagate();
                    return;
                }
                let ix = this.url_var_sel;
                this.pick_url_var(ix, w, cx);
            }))
            .capture_action(cx.listener(|this, _: &IndentInline, w, cx| {
                if this.url_var_match(cx).is_none() {
                    cx.propagate();
                    return;
                }
                let ix = this.url_var_sel;
                this.pick_url_var(ix, w, cx);
                // Tab also moves to the next control after the action; the
                // pick keeps the caret in the address.
                cx.defer_in(w, |this, w, cx| this.url.update(cx, |s, cx| s.focus(w, cx)));
            }))
            .capture_action(cx.listener(|this, _: &Escape, _, cx| match this.url_var_match(cx) {
                Some(m) => {
                    this.url_var_dismissed = Some(m.start);
                    cx.notify();
                }
                None => cx.propagate(),
            }))
            .child(input);

        if !self.url.read(cx).focus_handle(cx).is_focused(window) {
            return wrap;
        }
        let Some(m) = self.url_var_match(cx) else {
            return wrap;
        };
        let Some(bounds) = self.url.read(cx).range_to_bounds(&(m.start..m.start)) else {
            return wrap;
        };
        let theme = cx.theme();
        let sel = self.url_var_sel.min(m.items.len() - 1);
        let mono = theme.mono_font_family.clone();
        let mut list = v_flex()
            .id("url-vars")
            .w(px(380.))
            .p_1()
            .gap_0p5()
            .rounded(px(6.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .shadow_lg();
        for (i, s) in m.items.iter().enumerate() {
            let on = i == sel;
            list = list.child(
                h_flex()
                    .id(("url-var", i))
                    .gap_3()
                    .px_2()
                    .py_1()
                    .rounded(px(5.))
                    .cursor_pointer()
                    .when(on, |d| d.bg(theme.list_active))
                    .when(!on, |d| d.hover(|st| st.bg(theme.list_hover)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, w, cx| {
                            cx.stop_propagation();
                            this.pick_url_var(i, w, cx);
                        }),
                    )
                    .child(
                        div()
                            .flex_none()
                            .max_w(px(170.))
                            .truncate()
                            .text_body()
                            .font_family(mono.clone())
                            .child(s.name.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_meta()
                            .text_color(theme.muted_foreground)
                            .child(short(&s.preview)),
                    )
                    .child(div().flex_none().text_meta().text_color(theme.muted_foreground).child(s.origin.label())),
            );
        }
        let at = point(bounds.origin.x - px(8.), bounds.origin.y + bounds.size.height + px(10.));
        wrap = wrap.child(deferred(anchored().position(at).child(list)).with_priority(1));
        wrap
    }
}
