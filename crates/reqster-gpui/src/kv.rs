//! Editable table of key/value pairs (params, headers, forms, variables).
//!
//! Every table can switch to bulk editing (one `key: value` line per pair).
//! Variable tables also have a search box, hidden secret values, a counter
//! and warnings about repeated names.

use crate::toast::Toast as _;
use crate::palette::TextScale as _;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _,
    button::ButtonVariants as _,
    checkbox::Checkbox,
    h_flex,
    input::{Enter, Escape, IndentInline, Input, InputEvent, InputState, MoveDown, MoveUp, Textarea, TextareaState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use reqster_core::{KeyValue, bulk, header_hints, t};

/// How many suggestions the headers list shows at most.
const HINTS_MAX: usize = 8;

/// Suggestions for the cell being edited in the headers table.
struct HintMatch {
    row: usize,
    /// The value cell (true) or the name cell (false).
    value: bool,
    items: Vec<String>,
    /// For a `{{` being typed in a value: the text to replace with the
    /// picked variable.
    var_at: Option<std::ops::Range<usize>>,
}

pub enum KvEvent {
    Changed,
    /// The mouse moved over a value cell, for the variable card.
    VarHover(Entity<InputState>, Point<Pixels>),
    /// The mouse left a value cell.
    VarLeave(Entity<InputState>),
}

/// A variable being dragged out of the table by its handle, to another
/// place. It is also drawn as the label that follows the pointer.
#[derive(Clone)]
pub struct DragVar {
    pub kv: KeyValue,
    /// Where the handle was grabbed; the label keeps that offset.
    pub grab: Point<Pixels>,
}

impl Render for DragVar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let pill = h_flex()
            .gap_2()
            .h(px(28.))
            .px_3()
            .max_w(px(260.))
            .rounded(px(5.))
            .bg(theme.popover)
            .border_1()
            .border_color(theme.border)
            .shadow_md()
            .text_body()
            .text_color(theme.foreground)
            .child(Icon::new(Lucide::GripVertical).small().text_color(theme.muted_foreground))
            .child(div().truncate().child(self.kv.key.clone()))
            .when(self.kv.secret, |d| d.child(Icon::new(Lucide::Lock).small().text_color(crate::palette::amber())));
        div().pl(self.grab.x).pt(self.grab.y).child(pill)
    }
}

struct Row {
    enabled: bool,
    description: String,
    secret: bool,
    key: Entity<InputState>,
    value: Entity<InputState>,
    _subs: [Subscription; 2],
}

pub struct KvEditor {
    id: SharedString,
    key_ph: SharedString,
    value_ph: SharedString,
    rows: Vec<Row>,
    /// Variables table: search, secrets, counter and warnings.
    variables: bool,
    /// Vault table: every value is hidden, no on/off box and no bulk edit.
    vault: bool,
    /// Keys come from elsewhere (the URL): they are not edited, and rows are
    /// not added or removed.
    fixed_keys: bool,
    search: Option<Entity<InputState>>,
    /// Headers table: suggests header names and their usual values.
    hints: bool,
    /// Form-data table: each value can be a file picked from disk.
    files: bool,
    hint_sel: usize,
    /// Cell whose list was closed with Escape, until it is edited again.
    hint_closed: Option<(usize, bool)>,
    /// Variables offered after `{{` in a value cell.
    vars: Option<crate::var_complete::SharedVars>,
    /// Bulk edit text, while it is open.
    bulk: Option<Entity<TextareaState>>,
    /// What was there when bulk edit opened, so a variable keeps being
    /// secret or keeps its description.
    bulk_base: Vec<KeyValue>,
    /// The dialog draws the search, counter and bulk edit button itself.
    outer_bar: bool,
    /// Names that win over a variable of the same name elsewhere, with
    /// the tag to show beside them (like "overrides Shared").
    overrides: (Vec<String>, SharedString),
    /// Rows show a handle on hover to drag them to another place.
    movable: bool,
    _subs: Vec<Subscription>,
}

impl EventEmitter<KvEvent> for KvEditor {}

impl KvEditor {
    pub fn new(
        id: &str,
        key_ph: &str,
        value_ph: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            id: SharedString::from(id.to_string()),
            key_ph: SharedString::from(key_ph.to_string()),
            value_ph: SharedString::from(value_ph.to_string()),
            rows: Vec::new(),
            variables: false,
            vault: false,
            fixed_keys: false,
            search: None,
            hints: false,
            files: false,
            hint_sel: 0,
            hint_closed: None,
            vars: None,
            bulk: None,
            bulk_base: Vec::new(),
            outer_bar: false,
            overrides: (Vec::new(), SharedString::default()),
            movable: false,
            _subs: Vec::new(),
        };
        this.push_row(None, window, cx);
        this
    }

    /// Fixed keys: only values are edited.
    pub fn fixed_keys(mut self) -> Self {
        self.fixed_keys = true;
        self.rows.clear();
        self
    }

    /// Headers mode: suggests names while typing a key, and usual values
    /// for some headers in the value cell.
    pub fn for_headers(mut self) -> Self {
        self.hints = true;
        self
    }

    /// Variables mode: search, secret values, counter and warnings.
    pub fn for_variables(mut self, window: &mut Window, cx: &mut Context<Self>) -> Self {
        self.variables = true;
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(t!("Search by name or value")));
        self._subs.push(cx.subscribe(&search, |_, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        }));
        self.search = Some(search);
        self
    }

    /// The search, counter and bulk edit button are drawn by whoever
    /// shows the table.
    pub fn outer_bar(mut self) -> Self {
        self.outer_bar = true;
        self
    }

    /// Each row gets a handle, shown on hover, to drag it elsewhere.
    pub fn movable(mut self) -> Self {
        self.movable = true;
        self
    }

    pub fn search_input(&self) -> Option<&Entity<InputState>> {
        self.search.as_ref()
    }

    pub fn in_bulk(&self) -> bool {
        self.bulk.is_some()
    }

    /// Marks these names with a tag beside them.
    pub fn set_overrides(&mut self, names: Vec<String>, tag: impl Into<SharedString>) {
        self.overrides = (names, tag.into());
    }

    /// Puts the cursor in the empty row at the end.
    pub fn focus_new(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.bulk.is_some() {
            return;
        }
        if let Some(r) = self.rows.last() {
            r.key.update(cx, |s, cx| s.focus(window, cx));
        }
    }

    /// Vault mode: like variables, but every value is hidden and each row
    /// can copy its `{{vault:name}}`.
    pub fn for_vault(self, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = self.for_variables(window, cx);
        this.vault = true;
        this.rows.clear();
        this.push_row(None, window, cx);
        this
    }

    /// Sets the column names and the empty-cell hints again, after the app
    /// language changes.
    pub fn set_labels(&mut self, key_ph: &str, value_ph: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.key_ph = SharedString::from(key_ph.to_string());
        self.value_ph = SharedString::from(value_ph.to_string());
        for r in &self.rows {
            let (k, v) = (self.key_ph.clone(), self.value_ph.clone());
            r.key.update(cx, |s, cx| s.set_placeholder(k, window, cx));
            r.value.update(cx, |s, cx| s.set_placeholder(v, window, cx));
        }
        if let Some(search) = &self.search {
            search.update(cx, |s, cx| s.set_placeholder(t!("Search by name or value"), window, cx));
        }
        cx.notify();
    }

    fn push_row(&mut self, kv: Option<&KeyValue>, window: &mut Window, cx: &mut Context<Self>) {
        let (k, v, enabled, description, secret) = match kv {
            Some(kv) => (kv.key.clone(), kv.value.clone(), kv.enabled, kv.description.clone(), kv.secret),
            None => (String::new(), String::new(), true, String::new(), false),
        };
        let secret = secret || self.vault;
        let kph = self.key_ph.clone();
        let vph = self.value_ph.clone();
        let key = cx.new(|cx| InputState::new(window, cx).placeholder(kph).default_value(k));
        let value = cx.new(|cx| InputState::new(window, cx).placeholder(vph).default_value(v).masked(secret));
        let s1 = cx.subscribe_in(&key, window, |this, _, ev: &InputEvent, window, cx| {
            if matches!(ev, InputEvent::Change) {
                this.edited(window, cx);
            }
        });
        let s2 = cx.subscribe_in(&value, window, |this, _, ev: &InputEvent, window, cx| {
            if matches!(ev, InputEvent::Change) {
                this.edited(window, cx);
            }
        });
        self.rows.push(Row {
            enabled,
            description,
            secret,
            key,
            value,
            _subs: [s1, s2],
        });
    }

    /// Turns the button that picks a file for each value on or off.
    pub fn set_files(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.files != on {
            self.files = on;
            cx.notify();
        }
    }

    /// Asks for a file and puts it in the row as `@path`.
    fn pick_file(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        crate::file_dialog::open(rfd::AsyncFileDialog::new(), window, cx, move |this, path, window, cx| {
            let Some(row) = this.rows.get(ix) else { return };
            let value = format!("@{}", path.display());
            row.value.update(cx, |s, cx| s.set_value(value, window, cx));
            if row.key.read(cx).value().trim().is_empty() {
                let name = path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
                row.key.update(cx, |s, cx| s.set_value(name, window, cx));
            }
            this.edited(window, cx);
        });
    }

    fn row_blank(row: &Row, cx: &App) -> bool {
        row.key.read(cx).value().trim().is_empty() && row.value.read(cx).value().is_empty()
    }

    fn edited(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.hint_sel = 0;
        self.hint_closed = None;
        let needs_blank = !self.fixed_keys && self.rows.last().map(|r| !Self::row_blank(r, cx)).unwrap_or(true);
        if needs_blank {
            self.push_row(None, window, cx);
        }
        cx.emit(KvEvent::Changed);
        cx.notify();
    }

    fn fill_rows(&mut self, kvs: &[KeyValue], window: &mut Window, cx: &mut Context<Self>) {
        self.rows.clear();
        for kv in kvs {
            self.push_row(Some(kv), window, cx);
        }
        if !self.fixed_keys {
            self.push_row(None, window, cx);
        }
    }

    /// Replaces the content without emitting events. If bulk edit is open,
    /// its text is updated too.
    pub fn set_rows(&mut self, kvs: &[KeyValue], window: &mut Window, cx: &mut Context<Self>) {
        self.fill_rows(kvs, window, cx);
        if let Some(bulk) = &self.bulk {
            self.bulk_base = kvs.to_vec();
            let text = bulk::to_text(kvs);
            bulk.update(cx, |s, cx| s.set_value(text, window, cx));
        }
        cx.notify();
    }

    /// Loads a new list and goes back to the table view, with no search.
    pub fn reset(&mut self, kvs: &[KeyValue], window: &mut Window, cx: &mut Context<Self>) {
        self.bulk = None;
        self.bulk_base.clear();
        if let Some(search) = &self.search {
            search.update(cx, |s, cx| s.set_value("", window, cx));
        }
        self.fill_rows(kvs, window, cx);
        cx.notify();
    }

    pub fn rows(&self, cx: &App) -> Vec<KeyValue> {
        if let Some(bulk) = &self.bulk {
            return bulk::from_text(&bulk.read(cx).value(), &self.bulk_base);
        }
        self.table_rows(cx)
    }

    fn table_rows(&self, cx: &App) -> Vec<KeyValue> {
        self.rows
            .iter()
            .filter(|r| !Self::row_blank(r, cx))
            .map(|r| KeyValue {
                enabled: r.enabled,
                key: r.key.read(cx).value().to_string(),
                value: r.value.read(cx).value().to_string(),
                description: r.description.clone(),
                secret: r.secret,
                sealed: String::new(),
            })
            .collect()
    }

    /// Switches between the table and bulk edit.
    pub fn toggle_bulk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.bulk.is_some() {
            let rows = self.rows(cx);
            self.bulk = None;
            self.bulk_base.clear();
            self.fill_rows(&rows, window, cx);
        } else {
            let rows = self.table_rows(cx);
            let text = bulk::to_text(&rows);
            self.bulk_base = rows;
            let n = if self.variables { 12 } else { 7 };
            let bulk = cx.new(|cx| {
                TextareaState::new(window, cx)
                    .rows(n)
                    .placeholder(format!("{}\n// {}", t!("key: value"), t!("key: disabled value")))
                    .default_value(text)
            });
            self._subs.push(cx.subscribe(&bulk, |_, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.emit(KvEvent::Changed);
                    cx.notify();
                }
            }));
            self.bulk = Some(bulk);
        }
        cx.emit(KvEvent::Changed);
        cx.notify();
    }

    fn set_secret(&mut self, ix: usize, secret: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(r) = self.rows.get_mut(ix) {
            r.secret = secret;
            r.value.update(cx, |s, cx| s.set_masked(secret, window, cx));
        }
        cx.emit(KvEvent::Changed);
        cx.notify();
    }

    /// Offers the variables after `{{` in the value cells.
    /// The value cells, to color their variables.
    pub fn value_inputs(&self) -> Vec<Entity<InputState>> {
        self.rows.iter().map(|r| r.value.clone()).collect()
    }

    pub fn set_vars(&mut self, vars: crate::var_complete::SharedVars) {
        self.vars = Some(vars);
    }

    fn suggests(&self) -> bool {
        self.hints || self.vars.is_some()
    }

    fn hint_match(&self, window: &Window, cx: &App) -> Option<HintMatch> {
        if !self.suggests() || self.bulk.is_some() {
            return None;
        }
        let (row, value) = self.rows.iter().enumerate().find_map(|(ix, r)| {
            if r.key.read(cx).focus_handle(cx).is_focused(window) {
                Some((ix, false))
            } else if r.value.read(cx).focus_handle(cx).is_focused(window) {
                Some((ix, true))
            } else {
                None
            }
        })?;
        if self.hint_closed == Some((row, value)) {
            return None;
        }
        let r = &self.rows[row];
        if value {
            if let Some(vars) = &self.vars {
                let st = r.value.read(cx);
                let text = st.value().to_string();
                let cursor = st.cursor();
                if let Some((start, partial)) = reqster_core::vars::open_var_at(&text, cursor) {
                    let all = vars.borrow();
                    let items: Vec<String> = reqster_core::vars::filter_suggestions(&all, partial)
                        .into_iter()
                        .take(HINTS_MAX)
                        .map(|v| v.name.clone())
                        .collect();
                    let end = cursor + crate::var_complete::closing_len(&text, cursor);
                    return (!items.is_empty()).then_some(HintMatch { row, value, items, var_at: Some(start..end) });
                }
            }
        }
        if !self.hints {
            return None;
        }
        let items = if value {
            header_hints::values(&r.key.read(cx).value(), &r.value.read(cx).value(), HINTS_MAX)
        } else {
            let used: Vec<String> = self
                .rows
                .iter()
                .enumerate()
                .filter(|(i, _)| *i != row)
                .map(|(_, o)| o.key.read(cx).value().trim().to_string())
                .collect();
            header_hints::names(&r.key.read(cx).value(), &used, HINTS_MAX)
        };
        let items: Vec<String> = items.into_iter().map(str::to_string).collect();
        (!items.is_empty()).then_some(HintMatch { row, value, items, var_at: None })
    }

    /// Puts the suggestion in its cell. After a name, the cursor moves to
    /// the value, where that header's usual values show up.
    fn pick_hint(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = self.hint_match(window, cx) else {
            return;
        };
        let picked = m.items[ix.min(m.items.len() - 1)].clone();
        let row = &self.rows[m.row];
        if let Some(range) = m.var_at {
            let cell = row.value.clone();
            cell.update(cx, |st, cx| {
                st.set_selected_range(range, cx);
                st.replace(format!("{{{{{picked}}}}}"), window, cx);
            });
            self.hint_sel = 0;
            cx.notify();
            return;
        }
        let text = picked;
        let (cell, value_cell) = (if m.value { row.value.clone() } else { row.key.clone() }, row.value.clone());
        cell.update(cx, |st, cx| {
            let len = st.value().len();
            st.set_selected_range(0..len, cx);
            st.replace(text, window, cx);
        });
        if m.value {
            cell.update(cx, |st, cx| st.focus(window, cx));
            self.hint_closed = Some((m.row, true));
        } else {
            value_cell.update(cx, |st, cx| {
                let len = st.value().len();
                st.focus(window, cx);
                st.set_selected_range(len..len, cx);
            });
        }
        self.hint_sel = 0;
        cx.notify();
    }

    fn hint_step(&mut self, delta: isize, window: &Window, cx: &mut Context<Self>) -> bool {
        let Some(m) = self.hint_match(window, cx) else {
            return false;
        };
        let n = m.items.len() as isize;
        self.hint_sel = (((self.hint_sel as isize + delta) % n + n) % n) as usize;
        cx.notify();
        true
    }

    /// Lets the arrows, Enter, Tab and Escape drive the suggestions while
    /// they are open in this cell.
    fn hint_keys(cell: Div, cx: &mut Context<Self>) -> Div {
        cell.capture_action(cx.listener(|this, _: &MoveDown, w, cx| {
            if !this.hint_step(1, w, cx) {
                cx.propagate();
            }
        }))
        .capture_action(cx.listener(|this, _: &MoveUp, w, cx| {
            if !this.hint_step(-1, w, cx) {
                cx.propagate();
            }
        }))
        .capture_action(cx.listener(|this, a: &Enter, w, cx| {
            if a.secondary || this.hint_match(w, cx).is_none() {
                cx.propagate();
                return;
            }
            let ix = this.hint_sel;
            this.pick_hint(ix, w, cx);
        }))
        .capture_action(cx.listener(|this, _: &IndentInline, w, cx| {
            if this.hint_match(w, cx).is_none() {
                cx.propagate();
                return;
            }
            let ix = this.hint_sel;
            this.pick_hint(ix, w, cx);
        }))
        .capture_action(cx.listener(|this, _: &Escape, w, cx| match this.hint_match(w, cx) {
            Some(m) => {
                this.hint_closed = Some((m.row, m.value));
                cx.notify();
            }
            None => cx.propagate(),
        }))
    }

    fn hint_list(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let m = self.hint_match(window, cx)?;
        let row = &self.rows[m.row];
        let cell = if m.value { &row.value } else { &row.key };
        let bounds = cell.read(cx).range_to_bounds(&(0..0))?;
        let theme = cx.theme();
        let sel = self.hint_sel.min(m.items.len() - 1);
        let mono = theme.mono_font_family.clone();
        let mut list = v_flex()
            .id(SharedString::from(format!("{}-hints", self.id)))
            .min_w(px(220.))
            .max_w(px(360.))
            .p_1()
            .gap_0p5()
            .rounded(px(6.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .shadow_lg();
        for (i, item) in m.items.iter().enumerate() {
            let on = i == sel;
            let label = if m.var_at.is_some() {
                format!("{{{{{item}}}}}")
            } else if item.ends_with(' ') {
                format!("{}\u{2026}", item.trim_end())
            } else {
                item.to_string()
            };
            list = list.child(
                div()
                    .id(("hint", i))
                    .px_2()
                    .py_0p5()
                    .rounded(px(5.))
                    .cursor_pointer()
                    .text_body()
                    .truncate()
                    .when(m.value, |d| d.font_family(mono.clone()))
                    .when(on, |d| d.bg(theme.list_active))
                    .when(!on, |d| d.hover(|st| st.bg(theme.list_hover)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, w, cx| {
                            cx.stop_propagation();
                            this.pick_hint(i, w, cx);
                        }),
                    )
                    .child(label),
            );
        }
        let at = point(bounds.origin.x - px(8.), bounds.origin.y + bounds.size.height + px(8.));
        Some(deferred(anchored().position(at).child(list)).with_priority(1).into_any_element())
    }

    fn bulk_toggle_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let in_bulk = self.bulk.is_some();
        crate::ui::btn(SharedString::from(format!("{}-bulk", self.id)))
            .label(if in_bulk { t!("Show table") } else { t!("Bulk edit") })
            .xsmall()
            .ghost()
            .tooltip(if in_bulk { t!("Back to the table") } else { t!("Edit everything as text, one key: value line per pair") })
            .on_click(cx.listener(|this, _, w, cx| this.toggle_bulk(w, cx)))
    }

    pub fn summary(&self, cx: &App) -> Option<String> {
        let rows = self.rows(cx);
        let total = rows.len();
        if total == 0 {
            return None;
        }
        let off = rows.iter().filter(|k| !k.enabled).count();
        let secret = rows.iter().filter(|k| k.secret).count();
        if self.vault {
            return Some(if total == 1 { t!("1 credential").to_string() } else { t!("{n} credentials", n = total) });
        }
        let mut parts = vec![if total == 1 { t!("1 variable").to_string() } else { t!("{n} variables", n = total) }];
        if off > 0 {
            parts.push(if off == 1 { t!("1 disabled").into() } else { t!("{n} disabled", n = off) });
        }
        if secret > 0 {
            parts.push(if secret == 1 { t!("1 secret").into() } else { t!("{n} secret", n = secret) });
        }
        Some(parts.join(" · "))
    }
}

impl Render for KvEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let fixed = self.fixed_keys;
        let last = if fixed { usize::MAX } else { self.rows.len().saturating_sub(1) };
        let muted = cx.theme().muted_foreground;
        let warning = cx.theme().warning;
        let variables = self.variables;
        let vault = self.vault;
        let id = self.id.clone();

        let mut root = v_flex().gap_1().w_full();

        if variables && !self.outer_bar {
            let mut bar = h_flex().gap_3().pb_1();
            if let (Some(search), None) = (&self.search, &self.bulk) {
                bar = bar.child(div().w(px(260.)).child(Input::new(search).small().cleanable(true)));
            }
            if let Some(summary) = self.summary(cx) {
                bar = bar.child(div().text_meta().text_color(muted).child(summary));
            }
            let bar = bar.child(div().flex_1());
            root = root.child(if self.vault { bar } else { bar.child(self.bulk_toggle_button(cx)) });
        }

        if let Some(bulk) = &self.bulk {
            if !variables {
                root = root.child(h_flex().child(div().flex_1()).child(self.bulk_toggle_button(cx)));
            }
            root = root
                .child(Textarea::new(bulk).h(px(if variables { 300. } else { 170. })))
                .child(
                    div()
                        .text_meta()
                        .text_color(muted)
                        .child(t!("One per line, as key: value. Start the line with // to disable it.")),
                );
        } else {
            let query = self
                .search
                .as_ref()
                .map(|s| s.read(cx).value().trim().to_lowercase())
                .unwrap_or_default();
            let mut value_head = h_flex().flex_1().child(div().flex_1().child(self.value_ph.clone()));
            if !variables && !fixed {
                value_head = value_head.child(self.bulk_toggle_button(cx));
            }
            let header = h_flex()
                .gap_2()
                .px_1()
                .text_meta()
                .text_color(muted)
                .when(self.movable && !fixed && !vault, |d| d.child(div().w(px(14.)).flex_none()))
                .child(div().w(px(20.)))
                .child(div().flex_1().child(self.key_ph.clone()))
                .child(value_head)
                .when(vault, |d| d.child(div().w(px(24.))))
                .child(div().w(px(24.)));
            root = root.child(header);

            let mut shown = 0;
            let mut row_els = Vec::new();
            for (ix, row) in self.rows.iter().enumerate() {
                if !query.is_empty() && ix != last {
                    let key = row.key.read(cx).value().to_lowercase();
                    let value = if row.secret { String::new() } else { row.value.read(cx).value().to_lowercase() };
                    if !key.contains(&query) && !value.contains(&query) {
                        continue;
                    }
                }
                if ix != last {
                    shown += 1;
                }
                let id = id.clone();
                let secret = row.secret;
                let enabled = row.enabled;
                let key_text = row.key.read(cx).value().to_string();
                let grip = (self.movable && !fixed && !vault).then(|| {
                    let cell = div().id(SharedString::from(format!("{id}-grip-{ix}"))).w(px(14.)).flex_none().h(px(24.)).flex().items_center().justify_center();
                    if ix == last || key_text.trim().is_empty() {
                        return cell;
                    }
                    let drag = DragVar {
                        kv: KeyValue {
                            enabled,
                            key: key_text.clone(),
                            value: row.value.read(cx).value().to_string(),
                            description: row.description.clone(),
                            secret,
                            sealed: String::new(),
                        },
                        grab: Point::default(),
                    };
                    cell.cursor(CursorStyle::OpenHand)
                        .opacity(0.)
                        .group_hover(SharedString::from(format!("{id}-row-{ix}")), |s| s.opacity(1.))
                        .child(Icon::new(Lucide::GripVertical).xsmall().text_color(muted))
                        .tooltip(|w, cx| gpui_kit::component::tooltip::Tooltip::new(t!("Drag to another place")).build(w, cx))
                        .on_drag(drag, |d, grab, _, cx| {
                            let d = DragVar { grab, ..d.clone() };
                            cx.new(|_| d)
                        })
                });
                row_els.push(
                    h_flex()
                        .group(SharedString::from(format!("{id}-row-{ix}")))
                        .gap_2()
                        .w_full()
                        .children(grip)
                        .when(fixed || vault, |d| d.child(div().w(px(20.))))
                        .when(!fixed && !vault, |d| {
                            d.child(
                                Checkbox::new(SharedString::from(format!("{id}-on-{ix}")))
                                    .cursor_pointer()
                                    .checked(enabled)
                                    .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                                        if let Some(r) = this.rows.get_mut(ix) {
                                            r.enabled = *checked;
                                        }
                                        cx.emit(KvEvent::Changed);
                                        cx.notify();
                                    })),
                            )
                        })
                        .child({
                            let tag = (ix != last && self.overrides.0.iter().any(|n| *n == key_text.trim())).then(|| {
                                div().flex_none().px_1().rounded(px(4.)).border_1().border_color(cx.theme().border).text_meta().text_color(muted).child(self.overrides.1.clone())
                            });
                            let cell = div().flex_1().child(Input::new(&row.key).small().disabled(fixed).when_some(tag, |i, t| i.suffix(t)));
                            if self.suggests() { Self::hint_keys(cell, cx) } else { cell }
                        })
                        .child({
                            let lock = (variables && !vault && ix != last).then(|| {
                                let looks_secret = !secret && reqster_core::credentials::is_sensitive_name(&key_text);
                                crate::ui::btn(SharedString::from(format!("{id}-sec-{ix}")))
                                    .icon(if secret { Lucide::Lock } else { Lucide::LockOpen })
                                    .ghost()
                                    .xsmall()
                                    .text_color(if secret { crate::palette::amber() } else if looks_secret { warning } else { muted })
                                    .tooltip(if secret {
                                        t!("Secret: kept encrypted on this computer, never goes to the repo. Click to make it public.")
                                    } else if looks_secret {
                                        t!("Public, but the name looks like a credential. Click to make it secret.")
                                    } else {
                                        t!("Public: goes to the repo with the rest. Click to make it secret.")
                                    })
                                    .on_click(cx.listener(move |this, _, w, cx| this.set_secret(ix, !secret, w, cx)))
                            });
                            let input = Input::new(&row.value).small().when(secret, |i| i.mask_toggle()).when_some(lock, |i, l| i.suffix(l));
                            let cell = div().flex_1().child(input);
                            let cell = if self.suggests() { Self::hint_keys(cell, cx) } else { cell };
                            let (hv, lv) = (row.value.clone(), row.value.clone());
                            div()
                                .id(SharedString::from(format!("{id}-val-{ix}")))
                                .flex_1()
                                .min_w_0()
                                .on_mouse_move(cx.listener(move |_, e: &MouseMoveEvent, _, cx| cx.emit(KvEvent::VarHover(hv.clone(), e.position))))
                                .on_hover(cx.listener(move |_, hovered: &bool, _, cx| {
                                    if !*hovered {
                                        cx.emit(KvEvent::VarLeave(lv.clone()));
                                    }
                                }))
                                .child(cell)
                        })
                        .when(self.files, |d| {
                            d.child(
                                crate::ui::btn(SharedString::from(format!("{id}-file-{ix}")))
                                    .icon(Lucide::Paperclip)
                                    .ghost()
                                    .xsmall()
                                    .tooltip(t!("Choose a file"))
                                    .on_click(cx.listener(move |this, _, w, cx| this.pick_file(ix, w, cx))),
                            )
                        })
                        .when(vault, |d| {
                            let name = row.key.read(cx).value().trim().to_string();
                            d.child(div().w(px(24.)).when(ix != last && !name.is_empty(), |d| {
                                let reference = format!("{{{{vault:{name}}}}}");
                                d.child(
                                    crate::ui::btn(SharedString::from(format!("{id}-ref-{ix}")))
                                        .icon(IconName::Copy)
                                        .ghost()
                                        .xsmall()
                                        .tooltip(t!("Copy {reference}", reference = reference.clone()))
                                        .on_click(move |_, w, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(reference.clone()));
                                            w.toast(t!("Copied {reference}", reference = reference.clone()), cx);
                                        }),
                                )
                            }))
                        })
                        .child(div().w(px(24.)).when(ix != last && !fixed, |d| {
                            let hover_only = variables && !vault;
                            d.when(hover_only, |d| d.opacity(0.).group_hover(SharedString::from(format!("{id}-row-{ix}")), |s| s.opacity(1.)))
                            .child(
                                crate::ui::btn(SharedString::from(format!("{id}-del-{ix}")))
                                    .icon(IconName::Close)
                                    .ghost()
                                    .xsmall()
                                    .tooltip(t!("Remove"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if ix < this.rows.len() {
                                            this.rows.remove(ix);
                                        }
                                        cx.emit(KvEvent::Changed);
                                        cx.notify();
                                    })),
                            )
                        })),
                );
            }
            root = root.children(row_els);
            if let Some(list) = self.hint_list(window, cx) {
                root = root.child(list);
            }
            if !query.is_empty() && shown == 0 {
                root = root.child(
                    div()
                        .px_1()
                        .py_2()
                        .text_body()
                        .text_color(muted)
                        .child(t!("No variable matches '{query}'.", query = query)),
                );
            }
        }

        if variables {
            let warnings = bulk::variable_warnings(&self.rows(cx));
            if !warnings.is_empty() {
                let color = cx.theme().warning;
                root = root.child(
                    v_flex()
                        .gap_0p5()
                        .pt_1()
                        .text_meta()
                        .text_color(color)
                        .children(warnings.into_iter().map(|w| div().child(w))),
                );
            }
        }
        root
    }
}
