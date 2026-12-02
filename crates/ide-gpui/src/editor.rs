//! Editor tabs. One tab is one backend document; [`DocSync`] keeps its text and the editor's in step.

use crate::backend::{Backend, BackendEvent, WINDOW};
use crate::docsync::{DocSync, Replace, Request};
use crate::prompt::{Choice, Level, Overlay, Prompt};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Editor, EditorState, InputEditsEvent, Position};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_core::{DocId, IdeEvent, Pos};
use ide_host::ops;
use ide_workspace::DocumentInfo;
use std::path::{Path, PathBuf};

pub enum DocEvent {
    Saved,
    SaveFailed(String),
}

impl EventEmitter<DocEvent> for DocView {}

pub struct DocView {
    pub path: PathBuf,
    pub doc: DocId,
    pub state: Entity<EditorState>,
    pub language: String,
    pub encoding: String,
    pub line_ending: String,
    pub read_only: bool,
    /// The file changed (`Some(false)`) or vanished (`Some(true)`) on disk under unsaved edits.
    pub conflict: Option<bool>,
    sync: DocSync,
    backend_dirty: bool,
    save_wanted: bool,
    saving: bool,
    reload_wanted: bool,
    backend: Backend,
    _subscriptions: Vec<Subscription>,
}

impl DocView {
    fn new(info: DocumentInfo, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let backend = Backend::get(cx);
        let plain = info.too_large || info.large;
        let language = info.language.0.clone();
        let state = cx.new(|cx| {
            let mut state = EditorState::new(window, cx)
                .line_number(true)
                .folding(!plain)
                .searchable(true)
                .default_value(info.text.clone());
            if !plain {
                state = state.language(language.clone());
            }
            state
        });
        if info.read_only || info.too_large {
            state.update(cx, |state, cx| state.set_readonly(true, cx));
        }
        let events = backend.events.clone();
        let subscriptions = vec![
            cx.subscribe_in(&state, window, |this, _, event: &InputEditsEvent, window, cx| {
                this.on_edits(event, window, cx)
            }),
            cx.subscribe_in(&events, window, |this, _, event: &BackendEvent, window, cx| {
                this.on_backend(event, window, cx)
            }),
            cx.observe(&state, |_, _, cx| cx.notify()),
        ];
        Self {
            path: info.path.to_path_buf(),
            doc: info.id,
            state,
            language,
            encoding: info.encoding,
            line_ending: info.line_ending.name().to_owned(),
            read_only: info.read_only || info.too_large,
            conflict: None,
            sync: DocSync::new(&info.text, info.version),
            backend_dirty: info.dirty,
            save_wanted: false,
            saving: false,
            reload_wanted: false,
            backend,
            _subscriptions: subscriptions,
        }
    }

    pub fn name(&self) -> String {
        self.path.file_name().map_or_else(|| self.path.display().to_string(), |n| n.to_string_lossy().into_owned())
    }

    /// Unsaved work: what the backend holds unsaved, and what has not reached it yet.
    pub fn is_dirty(&self) -> bool {
        self.backend_dirty || !self.sync.is_idle()
    }

    pub fn text(&self, cx: &App) -> String {
        self.state.read(cx).text().to_string()
    }

    pub fn cursor(&self, cx: &App) -> Position {
        self.state.read(cx).cursor_position()
    }

    pub fn goto(&mut self, pos: Pos, window: &mut Window, cx: &mut Context<Self>) {
        let position = Position::new(pos.line, pos.col);
        self.state.update(cx, |state, cx| state.set_cursor_position(position, window, cx));
    }

    pub fn save(&mut self, cx: &mut Context<Self>) {
        self.save_wanted = true;
        self.pump(cx);
    }

    pub fn reload_from_disk(&mut self, cx: &mut Context<Self>) {
        self.reload_wanted = true;
        self.pump(cx);
    }

    pub fn keep_mine(&mut self, cx: &mut Context<Self>) {
        self.conflict = None;
        cx.notify();
    }

    fn on_edits(&mut self, event: &InputEditsEvent, window: &mut Window, cx: &mut Context<Self>) {
        let mut normalized = false;
        let mut last = None;
        for (edit, after) in event.edits() {
            let insert = after.slice(edit.start_byte..edit.new_end_byte).to_string();
            if insert.contains('\r') {
                // The editor keeps what was pasted; the backend holds `\n` only.
                let clean = ide_text::normalize_line_endings(&insert).into_owned();
                self.sync.local_edit(edit.start_byte, edit.old_end_byte, &clean);
                let end = edit.start_byte + insert.len();
                self.sync.expect_echo(Replace { start: edit.start_byte, end, text: clean.clone() });
                self.state.update(cx, |state, cx| {
                    state.set_selected_range(edit.start_byte..end, cx);
                    state.replace(clean, window, cx);
                });
                normalized = true;
            } else {
                self.sync.local_edit(edit.start_byte, edit.old_end_byte, &insert);
            }
            last = Some(after);
        }
        if let Some(after) = last
            && !normalized
            && after.len() != self.sync.len_bytes()
        {
            self.sync.replace_local(&after.to_string());
        }
        self.pump(cx);
        cx.notify();
    }

    fn on_backend(&mut self, event: &BackendEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            BackendEvent::Ide(IdeEvent::DocPatched { doc, base_version, version, changes, .. }) if *doc == self.doc => {
                let replaces =
                    self.sync.patch(*base_version, *version, ide_core::ChangeSet { changes: changes.clone() });
                self.show(replaces, window, cx);
            }
            BackendEvent::Ide(IdeEvent::DocDirty { doc, dirty, .. }) if *doc == self.doc => {
                self.backend_dirty = *dirty;
                if !dirty {
                    self.conflict = None;
                }
            }
            BackendEvent::Ide(IdeEvent::DocDiskConflict { doc, deleted, .. }) if *doc == self.doc => {
                self.conflict = Some(*deleted);
            }
            BackendEvent::Ide(IdeEvent::DocEncoding { doc, encoding, line_ending, .. }) if *doc == self.doc => {
                self.encoding = encoding.clone();
                self.line_ending = line_ending.clone();
            }
            BackendEvent::Edited { doc, result } if *doc == self.doc => {
                let replaces = match result {
                    Ok(version) => self.sync.edit_ok(*version),
                    Err(e) => {
                        self.sync.edit_failed(e.kind, e.message.clone());
                        Vec::new()
                    }
                };
                self.show(replaces, window, cx);
            }
            BackendEvent::Snapshot { doc, result } if *doc == self.doc => match &**result {
                Ok(info) => {
                    let replaces = self.sync.snapshot(&info.text, info.version);
                    self.show(replaces, window, cx);
                }
                Err(e) => self.sync.edit_failed(ide_core::error::ErrorKind::Internal, e.message.clone()),
            },
            BackendEvent::Saved { doc, result } if *doc == self.doc => {
                self.saving = false;
                match result {
                    Ok(()) => {
                        self.conflict = None;
                        cx.emit(DocEvent::Saved);
                    }
                    Err(e) => cx.emit(DocEvent::SaveFailed(e.message.clone())),
                }
            }
            BackendEvent::Reloaded { doc, result } if *doc == self.doc => {
                if let Err(e) = result {
                    cx.emit(DocEvent::SaveFailed(e.message.clone()));
                }
            }
            _ => return,
        }
        self.pump(cx);
        cx.notify();
    }

    /// Puts what the backend changed into the editor, keeping the selection where it was.
    fn show(&mut self, replaces: Vec<Replace>, window: &mut Window, cx: &mut Context<Self>) {
        if replaces.is_empty() {
            return;
        }
        self.state.update(cx, |state, cx| {
            let selection = state.selected_range();
            let (mut start, mut end) = (selection.start, selection.end);
            let shift = |p: usize, r: &Replace| match p {
                p if p >= r.end => p + r.text.len() - (r.end - r.start),
                p if p > r.start => r.start + r.text.len(),
                p => p,
            };
            for r in &replaces {
                state.set_selected_range(r.start..r.end, cx);
                state.replace(r.text.clone(), window, cx);
                (start, end) = (shift(start, r), shift(end, r));
            }
            state.set_selected_range(start..end, cx);
        });
    }

    /// Sends what is due: the next sync request, then a wanted reload or save once the backend has
    /// everything the editor has typed.
    fn pump(&mut self, cx: &mut Context<Self>) {
        let doc = self.doc;
        match self.sync.next_request() {
            Some(Request::Edit { base_version, changes }) => self.backend.call_ordered(move |host| async move {
                let result = ops::doc::doc_edit(&host, WINDOW, doc, base_version, changes).await;
                BackendEvent::Edited { doc, result }
            }),
            Some(Request::Snapshot) => self.backend.call_ordered(move |host| async move {
                let result = Box::new(ops::doc::doc_snapshot(&host, WINDOW, doc).await);
                BackendEvent::Snapshot { doc, result }
            }),
            None => {}
        }
        if let Some(failure) = self.sync.failure()
            && (self.save_wanted || self.reload_wanted)
        {
            self.save_wanted = false;
            self.reload_wanted = false;
            cx.emit(DocEvent::SaveFailed(format!("{}: {failure}", self.name())));
            return;
        }
        if !self.sync.is_idle() || self.saving {
            return;
        }
        if self.reload_wanted {
            self.reload_wanted = false;
            self.backend.call_ordered(move |host| async move {
                let result = ops::doc::doc_reload_from_disk(&host, WINDOW, doc).await;
                BackendEvent::Reloaded { doc, result }
            });
        } else if self.save_wanted {
            self.save_wanted = false;
            self.saving = true;
            self.backend.call_ordered(move |host| async move {
                let result = ops::doc::doc_save(&host, WINDOW, doc).await;
                BackendEvent::Saved { doc, result }
            });
        }
    }
}

impl Render for DocView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let bar = self.conflict.map(|deleted| {
            let text = if deleted { "This file was deleted on disk." } else { "This file changed on disk." };
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_3()
                .py_1()
                .bg(theme.warning.opacity(0.2))
                .child(div().flex_1().child(text))
                .child(
                    Button::new("reload")
                        .small()
                        .label("Load from disk")
                        .on_click(cx.listener(|this, _, _, cx| this.reload_from_disk(cx))),
                )
                .child(
                    Button::new("keep")
                        .small()
                        .label("Keep my version")
                        .on_click(cx.listener(|this, _, _, cx| this.keep_mine(cx))),
                )
        });
        div()
            .size_full()
            .flex()
            .flex_col()
            .children(bar)
            .child(div().flex_1().min_h_0().child(Editor::new(&self.state).h(relative(1.)).bordered(false)))
    }
}

type Then = Box<dyn FnOnce(&mut Window, &mut App)>;

pub enum AreaEvent {
    Changed,
}

impl EventEmitter<AreaEvent> for EditorArea {}

pub struct EditorArea {
    tabs: Vec<Entity<DocView>>,
    active: usize,
    overlay: Entity<Overlay>,
    backend: Backend,
    close_when_clean: Vec<Entity<DocView>>,
    when_clean: Option<Then>,
}

impl EditorArea {
    pub fn new(overlay: Entity<Overlay>, cx: &mut Context<Self>) -> Self {
        Self {
            tabs: Vec::new(),
            active: 0,
            overlay,
            backend: Backend::get(cx),
            close_when_clean: Vec::new(),
            when_clean: None,
        }
    }

    pub fn tabs(&self) -> &[Entity<DocView>] {
        &self.tabs
    }

    pub fn active(&self) -> Option<&Entity<DocView>> {
        self.tabs.get(self.active)
    }

    pub fn dirty(&self, cx: &App) -> Vec<Entity<DocView>> {
        self.tabs.iter().filter(|t| t.read(cx).is_dirty()).cloned().collect()
    }

    pub fn dirty_under(&self, path: &Path, cx: &App) -> bool {
        self.tabs.iter().any(|t| t.read(cx).path.starts_with(path) && t.read(cx).is_dirty())
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        cx.emit(AreaEvent::Changed);
        cx.notify();
    }

    pub fn activate(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.tabs.len() {
            self.active = index;
            self.changed(cx);
        }
    }

    pub fn next(&mut self, step: isize, cx: &mut Context<Self>) {
        if !self.tabs.is_empty() {
            let n = self.tabs.len() as isize;
            self.activate((self.active as isize + step).rem_euclid(n) as usize, cx);
        }
    }

    pub fn open(&mut self, path: PathBuf, pos: Option<Pos>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(i) = self.tabs.iter().position(|t| t.read(cx).path == path) {
            self.activate(i, cx);
            if let Some(pos) = pos {
                self.tabs[i].update(cx, |view, cx| view.goto(pos, window, cx));
            }
            return;
        }
        let task = self.backend.call(cx, {
            let path = path.clone();
            move |host| async move { ops::doc::doc_open(&host, WINDOW, path).await }
        });
        cx.spawn_in(window, async move |this, cx| {
            match task.await {
                Ok(info) => {
                    this.update_in(cx, |this, window, cx| {
                        // Two opens of one file raced: keep the first tab.
                        if this.tabs.iter().any(|t| t.read(cx).doc == info.id) {
                            return;
                        }
                        let view = cx.new(|cx| DocView::new(info, window, cx));
                        cx.subscribe_in(&view, window, Self::on_doc_event).detach();
                        cx.observe(&view, |_, _, cx| cx.notify()).detach();
                        this.tabs.push(view.clone());
                        this.active = this.tabs.len() - 1;
                        if let Some(pos) = pos {
                            view.update(cx, |view, cx| view.goto(pos, window, cx));
                        }
                        this.changed(cx);
                    })
                    .ok();
                }
                Err(e) => {
                    let message = format!("Cannot open {}: {}", path.display(), e.message);
                    this.update(cx, |this, cx| this.overlay.update(cx, |o, cx| o.notify(Level::Error, message, cx)))
                        .ok();
                }
            }
        })
        .detach();
    }

    fn on_doc_event(&mut self, _: &Entity<DocView>, event: &DocEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            DocEvent::Saved => self.after_save(window, cx),
            DocEvent::SaveFailed(message) => {
                self.close_when_clean.clear();
                self.when_clean = None;
                let message = format!("Not saved: {message}");
                self.overlay.update(cx, |o, cx| o.notify(Level::Error, message, cx));
            }
        }
    }

    fn after_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ready: Vec<_> = self.close_when_clean.iter().filter(|v| !v.read(cx).is_dirty()).cloned().collect();
        self.close_when_clean.retain(|v| v.read(cx).is_dirty());
        for view in ready {
            self.remove(&view, window, cx);
        }
        if self.dirty(cx).is_empty()
            && let Some(then) = self.when_clean.take()
        {
            window.defer(cx, then);
        }
        cx.notify();
    }

    pub fn save_active(&mut self, cx: &mut Context<Self>) {
        if let Some(view) = self.active().cloned() {
            view.update(cx, |v, cx| v.save(cx));
        }
    }

    pub fn save_all(&mut self, cx: &mut Context<Self>) {
        for view in self.dirty(cx) {
            view.update(cx, |v, cx| v.save(cx));
        }
    }

    pub fn close_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(view) = self.active().cloned() {
            self.close(&view, window, cx);
        }
    }

    pub fn close_others(&mut self, keep: &Entity<DocView>, window: &mut Window, cx: &mut Context<Self>) {
        for view in self.tabs.clone() {
            if view != *keep {
                self.close(&view, window, cx);
            }
        }
    }

    /// Closes a tab; a tab with unsaved work asks first.
    pub fn close(&mut self, view: &Entity<DocView>, window: &mut Window, cx: &mut Context<Self>) {
        if !view.read(cx).is_dirty() {
            return self.remove(view, window, cx);
        }
        self.activate(self.tabs.iter().position(|t| t == view).unwrap_or(self.active), cx);
        let (area, save_view, drop_view) = (cx.entity(), view.clone(), view.clone());
        let area2 = area.clone();
        let prompt = Prompt {
            title: format!("Save changes to {}?", view.read(cx).name()),
            body: "Your changes will be lost if you do not save them.".into(),
            input: None,
            choices: vec![
                Choice::new("Save", move |_, _, cx| {
                    area.update(cx, |a, cx| {
                        a.close_when_clean.push(save_view.clone());
                        save_view.update(cx, |v, cx| v.save(cx));
                    })
                })
                .primary(),
                Choice::new("Don't Save", move |_, window, cx| {
                    area2.update(cx, |a, cx| a.remove(&drop_view, window, cx))
                })
                .danger(),
                Choice::cancel(),
            ],
        };
        self.overlay.update(cx, |o, cx| o.ask(prompt, window, cx));
    }

    /// Drops the tab and its backend document, whatever it holds.
    pub fn remove(&mut self, view: &Entity<DocView>, _: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.tabs.iter().position(|t| t == view) else { return };
        let doc = self.tabs.remove(i).read(cx).doc;
        self.close_when_clean.retain(|v| v != view);
        self.active = self.active.saturating_sub(usize::from(i <= self.active && self.active > 0));
        self.backend.call(cx, move |host| async move { ops::doc::doc_close(&host, WINDOW, doc).await }).detach();
        self.changed(cx);
    }

    /// Closes the tabs under `path` (deleted or moved on disk).
    pub fn forget_under(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        for view in self.tabs.clone() {
            if view.read(cx).path.starts_with(path) {
                self.remove(&view, window, cx);
            }
        }
    }

    pub fn close_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for view in self.tabs.clone() {
            self.remove(&view, window, cx);
        }
    }

    /// Saves every unsaved tab, then runs `then`; nothing runs when a save fails.
    pub fn save_all_then(&mut self, then: impl FnOnce(&mut Window, &mut App) + 'static, cx: &mut Context<Self>) {
        self.when_clean = Some(Box::new(then));
        self.save_all(cx);
    }
}

impl Render for EditorArea {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let tabs = self.tabs.iter().enumerate().map(|(i, view)| {
            let v = view.read(cx);
            let label = format!("{}{}", v.name(), if v.is_dirty() { " \u{25CF}" } else { "" });
            let active = i == self.active;
            let close_view = view.clone();
            div()
                .id(("tab", i))
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_3()
                .py_1()
                .cursor_pointer()
                .border_r_1()
                .border_color(theme.border)
                .when(active, |d| d.bg(theme.background).font_weight(FontWeight::SEMIBOLD))
                .when(!active, |d| d.bg(theme.muted).text_color(theme.muted_foreground))
                .on_click(cx.listener(move |this, _, _, cx| this.activate(i, cx)))
                .child(label)
                .child(
                    div()
                        .id(("close", i))
                        .px_1()
                        .rounded_sm()
                        .hover(|d| d.bg(theme.list_hover))
                        .child("\u{00D7}")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.close(&close_view, window, cx)
                        })),
                )
        });
        let others = self.active().cloned().filter(|_| self.tabs.len() > 1).map(|keep| {
            Button::new("close-others")
                .ghost()
                .small()
                .label("Close others")
                .on_click(cx.listener(move |this, _, window, cx| this.close_others(&keep, window, cx)))
        });
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .border_b_1()
                    .border_color(theme.border)
                    .bg(theme.muted)
                    .children(tabs)
                    .child(div().flex_1())
                    .children(others),
            )
            .child(match self.active() {
                Some(view) => div().flex_1().min_h_0().child(view.clone()).into_any_element(),
                None => div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(theme.muted_foreground)
                    .child("Open a file from the project tree")
                    .into_any_element(),
            })
    }
}
