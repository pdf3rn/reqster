//! GraphQL autocomplete: the server schema is read (introspection) and the
//! query editor suggests fields, arguments and values.

use crate::toast::Toast as _;
use crate::palette::TextScale as _;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use anyhow::Result;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{
    button::ButtonVariants as _,
    h_flex,
    input::{CompletionProvider, Rope},
    ActiveTheme as _, Sizable as _,
};
use gpui_kit::*;
use lsp_types::{CompletionContext, CompletionItem, CompletionItemKind, CompletionResponse, Documentation};
use reqster_core::graphql::{self, GqlSchema, SuggestionKind};
use reqster_core::{t, BodyMode, Method};

use crate::app::Reqster;

type Cx<'a> = Context<'a, Reqster>;

/// Active schema for the query editor, shared with the provider.
pub type SharedSchema = Rc<RefCell<Option<Arc<GqlSchema>>>>;

/// Schemas read, by URL, and the state of the read.
#[derive(Default)]
pub struct GqlState {
    pub schemas: HashMap<String, Arc<GqlSchema>>,
    pub loading: Option<String>,
    pub error: Option<(String, String)>,
    pub active: SharedSchema,
}

pub struct GqlCompletions {
    pub schema: SharedSchema,
}

impl CompletionProvider for GqlCompletions {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        _trigger: CompletionContext,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Task<Result<CompletionResponse>> {
        let Some(schema) = self.schema.borrow().clone() else {
            return Task::ready(Ok(CompletionResponse::Array(Vec::new())));
        };
        let src = text.to_string();
        let (_, found) = graphql::complete(&schema, &src, offset);
        let items = found
            .into_iter()
            .map(|s| CompletionItem {
                label: s.label,
                kind: Some(match s.kind {
                    SuggestionKind::Field => CompletionItemKind::FIELD,
                    SuggestionKind::Argument => CompletionItemKind::PROPERTY,
                    SuggestionKind::Value => CompletionItemKind::ENUM_MEMBER,
                    SuggestionKind::Keyword => CompletionItemKind::KEYWORD,
                    SuggestionKind::Fragment => CompletionItemKind::CLASS,
                }),
                detail: (!s.detail.is_empty()).then_some(s.detail),
                documentation: (!s.doc.is_empty()).then(|| Documentation::String(s.doc)),
                ..Default::default()
            })
            .collect();
        Task::ready(Ok(CompletionResponse::Array(items)))
    }

    fn is_completion_trigger(&self, _offset: usize, new_text: &str, _cx: &mut App) -> bool {
        self.schema.borrow().is_some()
            && !new_text.is_empty()
            && new_text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    }
}

impl Reqster {
    /// Tab URL with the variables resolved: the schema key.
    fn gql_key(&self) -> String {
        let t = self.tab();
        self.scope(t.coll).resolve(t.req.url.trim())
    }

    /// Makes the schema read for the tab URL the active one.
    pub fn sync_gql_schema(&self) -> Option<Arc<GqlSchema>> {
        let s = self.gql.schemas.get(&self.gql_key()).cloned();
        let mut active = self.gql.active.borrow_mut();
        if active.as_ref().map(Arc::as_ptr) != s.as_ref().map(Arc::as_ptr) {
            *active = s.clone();
        }
        s
    }

    /// Requests the schema from the server with the tab URL, headers and
    /// authorization. It does not go into the history.
    pub fn load_gql_schema(&mut self, window: &mut Window, cx: &mut Cx) {
        if self.gql.loading.is_some() {
            return;
        }
        let key = self.gql_key();
        if key.is_empty() {
            window.toast(t!("Type the GraphQL server URL."), cx);
            return;
        }
        let (mut req, coll) = (self.tab().req.clone(), self.tab().coll);
        let auth = self.effective_auth_for(&req, coll);
        let scope = self.scope(coll);
        req.method = Method::Post;
        req.body.mode = BodyMode::GraphQl;
        req.body.graphql_query = graphql::INTROSPECTION_QUERY.to_string();
        req.body.graphql_variables = String::new();
        req.scripts = Default::default();
        let client = match self.client_for(coll).for_request(&req.settings) {
            Ok(c) => c,
            Err(e) => {
                window.toast(e.to_string(), cx);
                return;
            }
        };
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.rt.spawn(async move {
            let r = client.send(&req, Some(&auth), &scope).await;
            let _ = tx.send(r);
        });
        self.gql.loading = Some(key.clone());
        self.gql.error = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let res = rx.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.gql.loading = None;
                let parsed = match res {
                    Ok(Ok(r)) if r.status >= 400 => Err(t!("The server answered {status} {text}.", status = r.status, text = r.status_text)),
                    Ok(Ok(r)) => graphql::parse_introspection(&r.body_text()),
                    Ok(Err(e)) => Err(e.to_string()),
                    Err(_) => Err(t!("The schema read was cancelled.").into()),
                };
                match parsed {
                    Ok(s) => {
                        let n = s.user_type_count();
                        this.gql.schemas.insert(key.clone(), Arc::new(s));
                        this.sync_gql_schema();
                        window.toast(t!("Schema loaded: {n} types.", n = n), cx);
                    }
                    Err(e) => this.gql.error = Some((key, e)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Row above the query: schema state and a button to read it.
    pub fn render_gql_schema_bar(&mut self, cx: &mut Cx) -> impl IntoElement {
        let key = self.gql_key();
        let schema = self.sync_gql_schema();
        let loading = self.gql.loading.as_deref() == Some(key.as_str());
        let error = self.gql.error.as_ref().filter(|(k, _)| *k == key).map(|(_, e)| e.clone());
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let (dot, text) = match (&schema, &error) {
            (Some(s), _) => (crate::palette::green(), t!("{n} types", n = s.user_type_count())),
            (None, Some(e)) => (theme.danger, e.clone()),
            (None, None) => (muted, t!("No schema: load it to autocomplete fields and arguments.").to_string()),
        };
        h_flex()
            .gap_2()
            .min_w_0()
            .child(div().flex_none().size(px(7.)).rounded_full().bg(dot))
            .child(div().flex_1().min_w_0().text_meta().text_color(if error.is_some() && schema.is_none() { theme.danger } else { muted }).truncate().child(text))
            .child(
                crate::ui::btn("gql-schema")
                    .icon(Lucide::RefreshCw)
                    .label(if schema.is_some() { t!("Reload schema") } else { t!("Load schema") })
                    .xsmall()
                    .ghost()
                    .loading(loading)
                    .on_click(cx.listener(|this, _, w, cx| this.load_gql_schema(w, cx))),
            )
    }
}
