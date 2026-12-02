//! Editor tabs. One tab is one backend document; [`DocSync`] keeps its text and the editor's in step.

use crate::backend::{Backend, BackendEvent};
use crate::breakpoints::{Breakpoints, RowEdit};
use crate::debug;
use crate::deco_ui;
use crate::decor::{self, Decor};
use crate::docsync::{DocSync, Replace, Request};
use crate::hints::{self, Hints};
use crate::icons;
use crate::lens::{self, Lens};
use crate::nav::{History, Place};
use crate::lsp::{
    self, Diag, FindReferences, FormatDocument, GotoImplementation, GotoSuperMethod, NextProblem, PrevProblem, ShowUsages, GotoTypeDeclaration, Intel, IntelEvent,
    ParameterInfo, Provider, RenameSymbol,
};
use crate::prompt::{Choice, Level, Overlay, Prompt};
use crate::recovery::{self, BUSY, Found, QUIET, Recovery};
use crate::serial::Serial;
use crate::snippet::{self, Session};
use crate::theme::{self, metrics};
use crate::workspace::Services;
use gpui_kit::EntityInputHandler as _;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{
    Editor, EditorState, GutterColumn, IndentInline, InputEditsEvent, InputHitArea, OutdentInline, Position,
    RopeExt as _, TabSize,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_core::{DocId, FileEdit, IdeEvent, Pos, Severity, WorkspaceEdit};
use ide_host::ops;
use ide_workspace::DocumentInfo;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

pub enum DocEvent {
    Run(Box<ide_run::RunConfig>),
    Debug(Box<ide_run::RunConfig>),
    Saved,
    SaveFailed(String),
    Refactoring { id: u32, redo: bool },
}

impl EventEmitter<DocEvent> for DocView {}

/// The last refactoring that changed this file, while the text is still what it left.
#[derive(Clone, Copy)]
struct Refactor {
    id: u32,
    hash: u64,
    undone: bool,
}

pub struct DocView {
    pub path: PathBuf,
    pub doc: DocId,
    pub state: Entity<EditorState>,
    pub language: String,
    pub encoding: String,
    pub line_ending: String,
    pub read_only: bool,
    /// Why the editor cannot be typed in, when the file is not simply read-only by choice.
    note: Option<&'static str>,
    /// The file changed (`Some(false)`) or vanished (`Some(true)`) on disk under unsaved edits.
    pub conflict: Option<bool>,
    sync: DocSync,
    provider: Option<Rc<Provider>>,
    /// The tab stops of the snippet just inserted, while the user walks them.
    snippet: Option<Session>,
    /// Edits of the snippet's mirrors still to come back through `on_edits`.
    mirrored: usize,
    hints: Hints,
    pub(crate) diags: Vec<Diag>,
    pub(crate) grown: Vec<Vec<crate::actions::Sel>>,
    pub(crate) chord: crate::carets::Chord,
    pub(crate) block: Option<crate::carets::Block>,
    pub tab_size: usize,
    pub margin_column: u32,
    pub indent: crate::indent::Indent,
    format_indent: crate::indent::Indent,
    pub find: crate::find::Find,
    refactor: Option<Refactor>,
    host_undo: bool,
    pub(crate) rename: Option<crate::rename::Session>,
    pub(crate) rename_old: Option<(String, usize)>,
    pub(crate) rename_marks: gpui_kit::component::input::RangeDecorationCollection,
    /// The import block folds once, when the parser has found the folds.
    fold_open: bool,
    pub decor: Decor,
    pub lens: Lens,
    jumped: bool,
    focus_pending: bool,
    overlay: Entity<Overlay>,
    pub(crate) intel: Entity<Intel>,
    breakpoints: Entity<Breakpoints>,
    backend_dirty: bool,
    save_wanted: bool,
    saving: bool,
    reload_wanted: bool,
    /// Backend events that arrived while an input method was composing, in order.
    held: Vec<BackendEvent>,
    watching: Option<Task<()>>,
    pub(crate) backend: Backend,
    recovery: Recovery,
    /// Hash of the disk text the buffer is based on, when known.
    base: Option<u64>,
    save_base: Option<u64>,
    rec_first: Option<Instant>,
    rec_last: Instant,
    rec_task: Option<Task<()>>,
    /// The user threw the unsaved text away: nothing is written until they type again.
    discarded: bool,
    _subscriptions: Vec<Subscription>,
}

impl DocView {
    /// The `\u{2026}` chip of a folded block, in the colour of the current theme.
    fn fold_chip(state: &Entity<EditorState>, cx: &mut App) {
        let chip = theme::palette(cx).fold_placeholder;
        state.update(cx, |state, cx| {
            state.set_fold_placeholder_renderer(
                Some(Rc::new(move |_| div().mx(px(4.)).px(px(4.)).rounded(px(4.)).bg(chip).child("\u{2026}").into_any_element())),
                cx,
            );
        });
    }

    fn new(
        info: DocumentInfo,
        overlay: Entity<Overlay>,
        services: Services,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let Services { backend, intel, breakpoints, debugger, recovery } = services;
        let plain = info.too_large || info.large;
        let language = info.language.0.clone();
        let language_id = language.clone();
        let state = cx.new(|cx| {
            let mut state = EditorState::new(window, cx)
                .line_number(true)
                .gutter_order([GutterColumn::FoldIcons, GutterColumn::Decorations, GutterColumn::LineNumbers, GutterColumn::Icons])
                .folding(!plain)
                .searchable(false)
                .default_value(info.text.clone());
            if !plain {
                state = state.language(language.clone());
            }
            state
        });
        let settings = ide_host::ops::project::settings_get(&backend.host, &backend.window);
        let indent = crate::indent::effective(
            &settings,
            &language,
            info.editorconfig.as_ref(),
            crate::indent::detect(&info.text),
        );
        let format_indent = crate::indent::effective(&settings, &language, info.editorconfig.as_ref(), None);
        state.update(cx, |state, cx| {
            state.set_tab_size(TabSize { tab_size: indent.width(), hard_tabs: !indent.insert_spaces }, cx);
        });
        Self::fold_chip(&state, cx);
        if info.read_only || info.too_large {
            state.update(cx, |state, cx| state.set_readonly(true, cx));
        }
        let provider = (!plain)
            .then(|| Provider::new(cx.weak_entity(), info.id, backend.clone(), intel.clone(), debugger.clone()));
        if let Some(provider) = &provider {
            state.update(cx, |state, _| {
                provider.install(state);
                Hints::install(provider, state);
            });
        }
        let hints = Hints::new();
        let find = crate::find::Find::new(&state, window, cx);
        let rename_marks = crate::rename::new_marks(&state, cx);
        let path = info.path.to_path_buf();
        let decor = state.update(cx, |state, cx| Decor::new(state, cx));
        let lens = Lens::default();
        if provider.is_some() {
            state.update(cx, |state, cx| lens.install(state, cx));
        }
        state.update(cx, |state, cx| {
            debug::install_gutter(state, path, breakpoints.clone(), debugger.clone(), decor.marks.clone(), hints.bulb_row(), cx)
        });
        let events = backend.events.clone();
        let subscriptions = vec![
            cx.observe(&breakpoints, |this, _, cx| this.state.update(cx, |_, cx| cx.notify())),
            cx.observe(&debugger, |this, _, cx| this.state.update(cx, |_, cx| cx.notify())),
            cx.subscribe_in(&intel, window, |this, _, event: &IntelEvent, _, cx| {
                if matches!(event, IntelEvent::Diagnostics(path) if *path == this.path) {
                    this.refresh_diags(cx);
                }
            }),
            cx.subscribe_in(&state, window, |this, _, event: &InputEditsEvent, window, cx| {
                this.on_edits(event, window, cx)
            }),
            cx.subscribe_in(&events, window, |this, _, event: &BackendEvent, window, cx| {
                this.on_backend(event, window, cx)
            }),
            cx.observe(&state, |_, _, cx| cx.notify()),
            cx.observe_global::<gpui_kit::component::Theme>(|this, cx| Self::fold_chip(&this.state, cx)),
        ];
        let mut this = Self {
            path: info.path.to_path_buf(),
            doc: info.id,
            state,
            language,
            encoding: info.encoding,
            line_ending: info.line_ending.name().to_owned(),
            read_only: info.read_only || info.too_large,
            note: if info.too_large {
                Some("The file is too large: editing and code insight are disabled.")
            } else if info.read_only {
                Some(if info.text.is_empty() { "This file appears to be binary and is shown read-only." } else { "The file is read-only." })
            } else {
                None
            },
            conflict: None,
            sync: DocSync::new(&info.text, info.version),
            provider,
            snippet: None,
            mirrored: 0,
            hints,
            diags: Vec::new(),
            grown: Vec::new(),
            chord: Default::default(),
            block: None,
            tab_size: indent.tab_size,
            margin_column: Backend::hard_wrap_at(cx, &language_id),
            indent,
            format_indent,
            find,
            refactor: None,
            host_undo: false,
            rename: None,
            rename_old: None,
            rename_marks,
            fold_open: !plain,
            decor,
            lens,
            jumped: false,
            focus_pending: true,
            overlay,
            intel,
            breakpoints: breakpoints.clone(),
            backend_dirty: info.dirty,
            save_wanted: false,
            saving: false,
            reload_wanted: false,
            held: Vec::new(),
            watching: None,
            backend,
            recovery,
            base: (!info.dirty).then(|| recovery::hash(&info.text)),
            save_base: None,
            rec_first: None,
            rec_last: Instant::now(),
            rec_task: None,
            discarded: false,
            _subscriptions: subscriptions,
        };
        this.refresh_diags(cx);
        decor::open(&mut this, cx);
        this
    }

    /// `Some(true)`: the host holds exactly the editor's `len` bytes; `Some(false)`: still on its way;
    /// `None`: the text moved on, or edits cannot reach the host.
    pub fn sync_state(&self, len: usize) -> Option<bool> {
        (self.sync.len_bytes() == len && self.sync.failure().is_none()).then(|| self.sync.is_idle())
    }

    pub fn hints_mut(&mut self) -> &mut Hints {
        &mut self.hints
    }

    /// The messages of the diagnostics that cover `offset`, for the hover popup.
    pub fn diagnostics_at(&self, offset: usize) -> Vec<String> {
        let covers = |d: &&Diag| d.range.start <= offset && offset < d.range.end.max(d.range.start + 1);
        self.diags.iter().filter(covers).map(|d| d.message.clone()).collect()
    }

    pub fn note(&self) -> Option<&'static str> {
        self.note
    }

    pub fn sync_failure(&self) -> Option<&str> {
        self.sync.failure()
    }

    pub fn diagnostics_shown(&self, cx: &App) -> usize {
        self.state.read(cx).diagnostics().map_or(0, |d| d.len())
    }

    pub fn request_focus(&mut self, cx: &mut Context<Self>) {
        self.focus_pending = true;
        cx.notify();
    }

    fn refresh_diags(&mut self, cx: &mut Context<Self>) {
        let items = self.intel.read(cx).diagnostics_for(&self.path);
        // The host analysed the text it held; with edits still on their way the columns can be a few off until it reports again.
        self.diags = lsp::diags_in(self.state.read(cx).text(), &items);
        self.push_diags(cx);
    }

    fn push_diags(&mut self, cx: &mut Context<Self>) {
        let diags = self.diags.clone();
        self.state.update(cx, |state, cx| {
            let text = state.text().clone();
            let Some(set) = state.diagnostics_mut() else { return };
            set.reset(&text);
            for d in diags.into_iter().filter(|d| !d.typo) {
                let (start, end) = (text.offset_to_position(d.range.start), text.offset_to_position(d.range.end));
                let severity = match d.severity {
                    Severity::Error => lsp_types::DiagnosticSeverity::ERROR,
                    Severity::Warning => lsp_types::DiagnosticSeverity::WARNING,
                    Severity::Info => lsp_types::DiagnosticSeverity::INFORMATION,
                    Severity::Hint => lsp_types::DiagnosticSeverity::HINT,
                };
                set.push(lsp_types::Diagnostic {
                    range: lsp_types::Range::new(start, end),
                    severity: Some(severity),
                    message: d.message,
                    ..Default::default()
                });
            }
            cx.notify();
        });
        decor::stripe(self, cx);
    }

    /// Runs `call` on the host once it holds the editor's text, then hands the answer to `done`.
    pub(crate) fn ask<T, F>(
        &mut self,
        call: impl FnOnce(std::sync::Arc<ide_host::Host>, std::sync::Arc<str>, ide_core::RequestId, DocId, Pos) -> F
        + Send
        + 'static,
        done: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) where
        T: Send + 'static,
        F: std::future::Future<Output = ide_core::IdeResult<T>> + Send + 'static,
    {
        self.ask_at(None, call, done, window, cx)
    }

    pub(crate) fn ask_at<T, F>(
        &mut self,
        at: Option<usize>,
        call: impl FnOnce(std::sync::Arc<ide_host::Host>, std::sync::Arc<str>, ide_core::RequestId, DocId, Pos) -> F
        + Send
        + 'static,
        done: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) where
        T: Send + 'static,
        F: std::future::Future<Output = ide_core::IdeResult<T>> + Send + 'static,
    {
        let Some(provider) = self.provider.clone() else { return };
        let state = self.state.read(cx);
        let (len, pos) = (state.text().len(), lsp::pos_at(state.text(), at.unwrap_or_else(|| state.cursor())));
        let task = provider.ask(&provider.action, len, cx, move |host, w, id, doc| call(host, w, id, doc, pos));
        cx.spawn_in(window, async move |this, cx| match task.await {
            Ok(value) => {
                this.update_in(cx, |this, window, cx| done(this, value, window, cx)).ok();
            }
            Err(e) => {
                this.update(cx, |this, cx| this.say(Level::Error, e.to_string(), cx)).ok();
            }
        })
        .detach();
    }

    pub(crate) fn say(&self, level: Level, text: String, cx: &mut Context<Self>) {
        self.overlay.update(cx, |o, cx| o.notify(level, text, cx));
    }

    pub(crate) fn has_provider(&self) -> bool {
        self.provider.is_some()
    }

    /// Moves the caret to `at` and lists its usages.
    pub(crate) fn show_usages(&mut self, at: Pos, window: &mut Window, cx: &mut Context<Self>) {
        self.goto(at, window, cx);
        self.find_references(window, cx);
    }

    fn find_references(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let intel = self.intel.clone();
        let word = self.word(cx);
        self.ask(
            |host, w, id, doc, pos| async move {
                let sink = ide_host::ops::Channel::new(|_| {});
                ide_host::ops::lsp::lsp_references(&host, &w, id, doc, pos, true, false, false, sink).await
            },
            move |this, found, _, cx| {
                if found.locations.is_empty() {
                    return this.say(Level::Info, format!("No references to {word}"), cx);
                }
                let locations = found.locations.iter().map(|l| (l.path.to_path_buf(), l.range)).collect();
                intel.update(cx, |i, cx| i.references(format!("References to {word}"), locations, cx));
            },
            window,
            cx,
        );
    }

    /// The usages of the symbol at the caret in a chooser that opens the one picked (the web's usages popup).
    fn show_usages_popup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let intel = self.intel.clone();
        let word = self.word(cx);
        self.ask(
            |host, w, id, doc, pos| async move {
                let sink = ide_host::ops::Channel::new(|_| {});
                let found = ide_host::ops::lsp::lsp_references(&host, &w, id, doc, pos, true, false, false, sink).await?;
                Ok(hints::usage_items(&found.locations))
            },
            move |this, items, _, cx| match items.len() {
                0 => this.say(Level::Info, format!("No usages of {word}"), cx),
                n => {
                    let title = format!("Usages of {word} ({n})");
                    let places = items.iter().map(|i| (i.path.clone(), ide_core::Range::new(i.pos.unwrap_or_default(), i.pos.unwrap_or_default()))).collect();
                    let find = crate::quick::Item {
                        label: "Open in Find window".into(),
                        detail: format!("{n} usages"),
                        path: items[0].path.clone(),
                        pos: items[0].pos,
                        find: Some((format!("Usages of {word}"), places)),
                    };
                    intel.update(cx, |i, cx| i.pick_items(&title, std::iter::once(find).chain(items).collect(), cx));
                }
            },
            window,
            cx,
        );
    }

    /// The declaration the method at the caret overrides: the same-named method of the nearest supertype that has one.
    fn super_method(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chain = self.decor.outline.chain(self.cursor(cx).line);
        let [.., owner, method] = chain.as_slice() else { return self.say(Level::Info, "No super method".into(), cx) };
        let at = self.decor.outline.node(*owner).at;
        let (owner_at, name) = (Pos::new(at.0, at.1), self.decor.outline.node(*method).name.clone());
        let intel = self.intel.clone();
        self.ask(
            move |host, w, _, doc, _| async move {
                let supers = ide_host::ops::lsp::lsp_type_hierarchy(&host, &w, doc, owner_at, ide_lsp::types::HierarchyDirection::Incoming).await?;
                Ok(supers.iter().filter(|s| s.uri.is_none()).filter_map(|s| hints::method_in(s, &name)).collect::<Vec<_>>())
            },
            move |this, found, _, cx| match found.as_slice() {
                [] => this.say(Level::Info, "No super method".into(), cx),
                [(_, path, pos)] => intel.update(cx, |i, cx| i.open(path.clone(), Some(*pos), cx)),
                _ => intel.update(cx, |i, cx| i.pick("Super methods", found.clone(), cx)),
            },
            window,
            cx,
        );
    }

    fn goto_kind(
        &mut self,
        kind: ide_lsp::types::GotoKind,
        title: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let intel = self.intel.clone();
        self.ask(
            move |host, w, _, doc, pos| async move { ide_host::ops::lsp::lsp_goto(&host, &w, doc, pos, kind).await },
            move |this, found, _, cx| {
                let found: Vec<_> = found.into_iter().filter(|l| l.uri.is_none()).collect();
                match found.as_slice() {
                    [] => this.say(Level::Info, format!("No {} found", title.to_lowercase()), cx),
                    [one] => intel.update(cx, |i, cx| i.open(one.path.to_path_buf(), Some(one.range.start), cx)),
                    _ => intel.update(cx, |i, cx| i.pick(title, hints::goto_items(&found), cx)),
                }
            },
            window,
            cx,
        );
    }

    /// Enter and Tab finish a rename in place, Escape and undo cancel it; other keys are not touched.
    fn rename_key(&mut self, commit: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.rename.is_none() {
            return;
        }
        if commit { crate::rename::commit(self, window, cx) } else { crate::rename::cancel(self, window, cx) }
        cx.stop_propagation();
    }

    pub fn rename_active(&self) -> bool {
        self.rename.is_some()
    }

    pub(crate) fn word(&self, cx: &App) -> String {
        let state = self.state.read(cx);
        state.text().word_at(state.cursor())
    }

    pub(crate) fn rename_dialog(&mut self, initial: String, window: &mut Window, cx: &mut Context<Self>) {
        let (view, old) = (cx.entity(), self.word(cx));
        if old.is_empty() || self.read_only {
            return;
        }
        let prompt = Prompt {
            title: format!("Rename {old}"),
            body: "Every reference is renamed.".into(),
            input: Some(initial),
            choices: vec![
                Choice::new("Rename", move |name, window, cx| {
                    let Some(name) = name.filter(|n| !n.is_empty() && *n != old) else { return };
                    view.update(cx, |this, cx| this.apply_rename(name, None, window, cx));
                })
                .primary(),
                Choice::cancel(),
            ],
        };
        self.overlay.update(cx, |o, cx| o.ask(prompt, window, cx));
    }

    pub(crate) fn apply_rename(&mut self, name: String, at: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        self.ask_at(
            at,
            move |host, w, id, doc, pos| async move {
                let renamed = ide_host::ops::lsp::lsp_rename(&host, &w, id, doc, pos, name).await?;
                let files = renamed.edit.files.len();
                ide_host::ops::lsp::apply_workspace_edit(&host, &w, renamed.edit).await?;
                Ok(files)
            },
            |this, files, _, cx| {
                this.say(
                    Level::Info,
                    format!("Renamed in {files} file(s); open files without unsaved changes were saved"),
                    cx,
                )
            },
            window,
            cx,
        );
    }

    fn format_document(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let range = {
            let s = self.state.read(cx);
            let r = s.selected_range();
            (!r.is_empty()).then(|| ide_core::Range { start: lsp::pos_at(s.text(), r.start), end: lsp::pos_at(s.text(), r.end) })
        };
        let path = self.path.clone();
        let format = self.format_indent;
        self.ask(
            move |host, w, _, doc, _| async move {
                let options =
                    ide_lsp::types::FormatOptions {
                        tab_size: format.tab_size as u32,
                        insert_spaces: format.insert_spaces,
                        on_save: false,
                        tool: None,
                    };
                let version = ops::doc::doc_snapshot(&host, &w, doc).await?.version;
                let edits = ide_host::ops::lsp::lsp_format(&host, &w, doc, range, options).await?;
                apply_format(&host, &w, path, edits, version).await
            },
            |_, (), _, _| {},
            window,
            cx,
        );
    }

    /// The kit has no gutter click event, so a capturing handler over the editor asks the editor
    /// what the pointer is over: a click on the line numbers or the icon column toggles a
    /// breakpoint, a right click opens its popup. Everything else reaches the editor untouched.
    fn gutter_click(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // A mouse click that moves the caret to another line is a navigation: the history keeps the line it left.
        self.jumped |= event.button == MouseButton::Left;
        if deco_ui::over_sticky(self, event.position, cx) {
            return;
        }
        if event.button == MouseButton::Left && crate::lane::click(self, event.position, window, cx) {
            cx.stop_propagation();
            return;
        }
        if event.button == MouseButton::Left && lens::click(self, event.position, window, cx) {
            cx.stop_propagation();
            return;
        }
        let Some(hit) = self.state.read(cx).hit_test(event.position) else { return };
        let (InputHitArea::Gutter { column, .. }, Some(row)) = (hit.area, hit.row) else { return };
        if column == Some(GutterColumn::FoldIcons) || !matches!(event.button, MouseButton::Left | MouseButton::Right) {
            return;
        }
        if event.button == MouseButton::Left {
            let handled = match column {
                Some(GutterColumn::Decorations) => decor::hunk_at_row(self, row, cx).inspect(|i| {
                    self.decor.popup = Some(*i);
                    cx.notify();
                }).is_some(),
                Some(GutterColumn::Icons) => {
                    let slot = self.state.read(cx).gutter_icon_slot_at(event.position).unwrap_or(0);
                    let area = self.decor.marks.most_per_row(self.hints.bulb_row().get()).max(1);
                    slot < area && (decor::icon_click(self, row, slot, cx) || self.hints.bulb_row().get() == Some(row))
                }
                _ => false,
            };
            if handled {
                cx.stop_propagation();
                return;
            }
        }
        cx.stop_propagation();
        let (path, line) = (self.path.clone(), row as u32);
        if event.button == MouseButton::Left {
            self.breakpoints.update(cx, |b, cx| b.toggle(&path, line, cx));
        } else {
            debug::edit_breakpoint(self.breakpoints.clone(), path, line, window, cx);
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
        let position = lsp::char_pos(self.state.read(cx).text(), pos);
        self.state.update(cx, |state, cx| state.set_cursor_position(position, window, cx));
        self.focus_pending = true;
        self.jumped = true;
    }

    pub fn save(&mut self, cx: &mut Context<Self>) {
        self.save_wanted = true;
        self.sync.retry();
        self.pump(cx);
    }

    fn recovery_touch(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        self.discarded = false;
        self.rec_last = now;
        self.rec_first.get_or_insert(now);
        if self.rec_task.is_some() {
            return;
        }
        self.rec_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(100)).await;
                if this.update(cx, |this, cx| this.recovery_tick(cx)).unwrap_or(true) {
                    return;
                }
            }
        }));
    }

    fn recovery_tick(&mut self, cx: &App) -> bool {
        let Some(first) = self.rec_first else {
            self.rec_task = None;
            return true;
        };
        let now = Instant::now();
        if now - self.rec_last >= QUIET || now - first >= BUSY {
            self.recovery_write(cx);
        }
        false
    }

    fn recovery_write(&mut self, cx: &App) {
        self.rec_first = None;
        if self.discarded {
            return;
        }
        if self.is_dirty() {
            self.recovery.write(&self.path, self.base, self.text(cx));
        } else {
            self.recovery.delete(&self.path);
        }
    }

    /// Quit: writes what still waits for its turn.
    pub fn recovery_flush(&mut self, cx: &App) {
        if self.rec_first.is_some() {
            self.recovery_write(cx);
        }
    }

    /// The user chose not to keep the unsaved text.
    pub fn recovery_discard(&mut self) {
        self.discarded = true;
        self.rec_first = None;
        self.recovery.delete(&self.path);
    }

    /// Puts recovered text into the fresh tab as an ordinary unsaved edit; the file on disk is not touched.
    fn restore(&mut self, text: String, base: Option<u64>, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.text(cx);
        if self.read_only || current == text {
            return self.recovery.delete(&self.path);
        }
        if !self.backend_dirty && base.is_some_and(|b| b != recovery::hash(&current)) {
            self.conflict = Some(false);
        }
        self.base = base;
        self.state.update(cx, |state, cx| {
            state.set_selected_range(0..state.text().len(), cx);
            state.replace(text, window, cx);
        });
        self.recovery_touch(cx);
        cx.notify();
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
        let mut last = None;
        let mut pasted_cr = false;
        let breakpoints = self.breakpoints.clone();
        let mut inside = None;
        self.block = None;
        let by_char = self.state.update(cx, |s, _| s.take_committed_by_char());
        let accepted = self.state.update(cx, |s, _| s.take_accepted_data()).and_then(|d| d.as_u64()).map(|n| n as usize);
        for (edit, after) in event.edits() {
            let own = self.mirrored > 0;
            self.mirrored = self.mirrored.saturating_sub(1);
            if !own && let Some(session) = &mut self.snippet {
                match session.edit(edit.start_byte, edit.old_end_byte, edit.new_end_byte) {
                    snippet::Edit::Inside(k) => inside = Some(k),
                    snippet::Edit::Before => {}
                    snippet::Edit::Outside => self.snippet = None,
                }
            }
            let row_edit = RowEdit {
                start: (edit.start_position.row, edit.start_position.column),
                old_end: (edit.old_end_position.row, edit.old_end_position.column),
                new_end: (edit.new_end_position.row, edit.new_end_position.column),
            };
            let path = self.path.clone();
            crate::rename::edited(self, edit.start_byte, edit.old_end_byte, edit.new_end_byte);
            decor::shifted(self, row_edit);
            breakpoints.update(cx, |b, cx| b.shift(&path, row_edit, cx));
            let insert = after.slice(edit.start_byte..edit.new_end_byte).to_string();
            for d in &mut self.diags {
                d.range = lsp::shift(d.range.clone(), edit.start_byte, edit.old_end_byte, edit.new_end_byte);
            }
            for x in &mut self.find.excluded {
                *x = lsp::shift(x.clone(), edit.start_byte, edit.old_end_byte, edit.new_end_byte);
            }
            let extra = self.provider.as_ref().and_then(|p| p.extras.take(edit.start_byte, &insert, accepted));
            if let Some(taken) = extra {
                if !by_char {
                    self.start_snippet(&taken.snippet, edit.start_byte, cx);
                }
                if !taken.edits.is_empty() {
                    self.add_edits(taken.edits, edit.start_byte, after, window, cx);
                }
            }
            pasted_cr |= insert.contains('\r');
            // The backend holds `\n` only; the editor is fixed up below. Edits arrive from the highest
            // offset down, so the lines the paste adds do not move the offsets still to come.
            let insert = ide_text::normalize_line_endings(&insert);
            if self.sync.local_edit(edit.start_byte, edit.old_end_byte, &insert) {
                if self.host_undo {
                    self.state.update(cx, |s, _| s.clear_history());
                } else {
                    self.refactor = None;
                }
            }
            last = Some(after);
        }
        if let Some(after) = last
            && pasted_cr
        {
            // The editor keeps what was pasted; the backend holds `\n` only. One replace over the span
            // of the final text that holds every `\r`, so no position depends on an earlier fix.
            let text = after.to_string();
            let lo = text.find('\r').unwrap_or(0);
            let last_cr = text.rfind('\r').unwrap_or(lo);
            let hi = last_cr + if text[last_cr + 1..].starts_with('\n') { 2 } else { 1 };
            let clean = ide_text::normalize_line_endings(&text[lo..hi]).into_owned();
            self.sync.expect_echo(Replace { start: lo, end: hi, text: clean.clone() });
            let units = |bytes: usize| text[..bytes].encode_utf16().count();
            self.state.update(cx, |state, cx| {
                // One cursor only: a replace acts on every cursor the paste left behind.
                let at = state.cursor_position();
                state.set_cursor_position(at, window, cx);
                state.replace_text_in_range(Some(units(lo)..units(hi)), &clean, window, cx);
            });
        }
        if let Some(after) = last
            && !self.sync.has_echoes()
            && after.len() != self.sync.len_bytes()
        {
            self.sync.replace_local(&after.to_string());
        }
        if let (Some(k), Some(after)) = (inside, last) {
            self.mirror_snippet(k, after, window, cx);
        }
        self.settle_echoes(window, cx);
        self.push_diags(cx);
        decor::edited(self, cx);
        self.recovery_touch(cx);
        self.pump(cx);
        self.release_held(window, cx);
        cx.notify();
    }

    fn start_snippet(&mut self, snippet: &snippet::Snippet, at: usize, cx: &mut Context<Self>) {
        self.snippet = Session::start(snippet, at);
        let first = snippet.stops.first().map(|s| s[0].start + at..s[0].end + at);
        if let Some(range) = first {
            self.state.update(cx, |state, cx| state.set_selected_range(range, cx));
        }
    }

    /// Tab and shift-tab while a snippet is being walked; false when there is none.
    fn snippet_step(&mut self, forward: bool, cx: &mut Context<Self>) -> bool {
        let Some(session) = &mut self.snippet else { return false };
        let range = session.go(forward);
        if session.finished() {
            self.snippet = None;
        }
        self.state.update(cx, |state, cx| state.set_selected_range(range, cx));
        true
    }

    /// The user typed into range `k` of the current stop: its mirrors take the same text, the caret stays.
    fn mirror_snippet(
        &mut self,
        k: usize,
        after: &gpui_kit::component::input::Rope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = &mut self.snippet else { return };
        let edits = session.mirror(k, |r| after.slice(r.start.min(after.len())..r.end.min(after.len())).to_string());
        if edits.is_empty() {
            return;
        }
        self.mirrored = edits.len();
        let text = after.to_string();
        let units = |bytes: usize| text[..bytes].encode_utf16().count();
        self.state.update(cx, |state, cx| {
            let caret = state.selected_range();
            let moved: isize = edits
                .iter()
                .filter(|(r, _)| r.end <= caret.start)
                .map(|(r, t)| t.len() as isize - r.len() as isize)
                .sum();
            for (r, t) in &edits {
                state.replace_text_in_range_silent(Some(units(r.start)..units(r.end)), t, window, cx);
            }
            let shift = |p: usize| p.saturating_add_signed(moved);
            state.set_selected_range(shift(caret.start)..shift(caret.end), cx);
        });
    }

    /// The imports a completion brings along: edits above the inserted text, applied as ordinary typing.
    /// shortcut: an edit at or after the insertion is dropped; servers put imports above it.
    fn add_edits(
        &mut self,
        mut edits: Vec<ide_core::TextEdit>,
        before: usize,
        after: &gpui_kit::component::input::Rope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        edits.sort_by_key(|e| std::cmp::Reverse((e.range.start.line, e.range.start.col)));
        let replaces = edits
            .into_iter()
            .map(|e| Replace {
                start: lsp::offset_of(after, e.range.start),
                end: lsp::offset_of(after, e.range.end),
                text: e.new_text,
            })
            .filter(|r| r.end <= before)
            .collect();
        self.show(replaces, window, cx);
    }

    fn on_backend(&mut self, event: &BackendEvent, window: &mut Window, cx: &mut Context<Self>) {
        decor::backend_event(self, event, cx);
        self.refactoring_event(event, cx);
        let ours = match event {
            BackendEvent::Ide(IdeEvent::DocPatched { doc, .. })
            | BackendEvent::Edited { doc, .. }
            | BackendEvent::Snapshot { doc, .. } => *doc == self.doc,
            _ => false,
        };
        if ours && (self.state.read(cx).is_composing() || !self.held.is_empty()) {
            self.held.push(event.clone());
            return self.watch_composition(window, cx);
        }
        self.apply_backend(event, window, cx);
    }

    /// Remembers the refactoring that just changed this file, and follows the host when it undoes or redoes it.
    fn refactoring_event(&mut self, event: &BackendEvent, cx: &mut Context<Self>) {
        match event {
            BackendEvent::Ide(IdeEvent::WorkspaceEditApplied { id, paths, .. }) if paths.iter().any(|p| p.0 == self.path) => {
                self.refactor = Some(Refactor { id: *id, hash: recovery::hash(&self.text(cx)), undone: false });
            }
            BackendEvent::Refactored { id, redo, result } if self.refactor.is_some_and(|r| r.id == *id) => {
                self.host_undo = false;
                self.state.update(cx, |s, _| s.set_history_paused(false));
                match result {
                    Ok(_) => {
                        self.state.update(cx, |s, _| s.skip_history_step(*redo));
                        self.refactor = self.refactor.map(|r| Refactor { hash: recovery::hash(&self.text(cx)), undone: !*redo, ..r });
                    }
                    Err(e) => {
                        self.refactor = None;
                        self.say(Level::Error, e.to_string(), cx);
                    }
                }
            }
            _ => {}
        }
    }

    /// cmd-Z and cmd-shift-Z right after a refactoring go to the host, which reverts or reapplies every file at once.
    fn history_key(&mut self, redo: bool, cx: &mut Context<Self>) {
        let Some(r) = self.refactor else { return };
        if r.undone != redo || r.hash != recovery::hash(&self.text(cx)) {
            return;
        }
        cx.stop_propagation();
        cx.emit(DocEvent::Refactoring { id: r.id, redo });
    }

    /// The text is still what a refactoring left, so the next undo goes to the host.
    pub fn refactoring(&self) -> bool {
        self.refactor.is_some_and(|r| !r.undone)
    }

    /// Edits that come from the host while a refactoring is undone stay out of the history.
    fn pause_for(&mut self, id: u32, cx: &mut Context<Self>) {
        if self.refactor.is_some_and(|r| r.id == id) {
            self.host_undo = true;
            self.state.update(cx, |s, _| s.set_history_paused(true));
        }
    }

    /// Marked text is not in the mirror yet, so a patch now would land at the wrong offsets: it waits
    /// until the composition ends, ends by being cancelled, or the tab is saved.
    fn watch_composition(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.watching.is_some() {
            return;
        }
        self.watching = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(20)).await;
                let done = this.update_in(cx, |this, window, cx| {
                    let release = !this.state.read(cx).is_composing() || this.save_wanted;
                    if release {
                        this.watching = None;
                        this.release_held(window, cx);
                    }
                    release
                });
                if done.unwrap_or(true) {
                    return;
                }
            }
        }));
    }

    fn release_held(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.held.is_empty() || (self.state.read(cx).is_composing() && !self.save_wanted) {
            return;
        }
        self.watching = None;
        for event in std::mem::take(&mut self.held) {
            self.apply_backend(&event, window, cx);
        }
    }

    fn apply_backend(&mut self, event: &BackendEvent, window: &mut Window, cx: &mut Context<Self>) {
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
                    if !self.saving {
                        self.base = Some(recovery::hash(&self.text(cx)));
                    }
                    if self.sync.is_idle() {
                        self.rec_first = None;
                        self.recovery.delete(&self.path);
                    } else {
                        self.recovery_touch(cx);
                    }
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
                Err(e) => self.sync.snapshot_failed(e.message.clone()),
            },
            BackendEvent::Saved { doc, result } if *doc == self.doc => {
                self.saving = false;
                match result {
                    Ok(()) => {
                        self.conflict = None;
                        self.base = self.save_base.take().or(self.base);
                        cx.emit(DocEvent::Saved);
                    }
                    Err(e) => {
                        self.save_base = None;
                        cx.emit(DocEvent::SaveFailed(e.message.clone()))
                    }
                }
            }
            BackendEvent::Reloaded { doc, result } if *doc == self.doc => match result {
                Ok(()) => self.base = Some(recovery::hash(&self.text(cx))),
                Err(e) => cx.emit(DocEvent::SaveFailed(e.message.clone())),
            },
            _ => return,
        }
        self.pump(cx);
        cx.notify();
    }

    /// An echo the editor never reported (it normalised the text, or a replace changed nothing) would
    /// switch the length check off and swallow a later equal edit: once the events are in, take the
    /// editor's text as it is.
    fn settle_echoes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.sync.has_echoes() {
            return;
        }
        let view = cx.entity();
        window.defer(cx, move |_, cx| {
            view.update(cx, |this, cx| {
                if this.sync.has_echoes() {
                    let text = this.state.read(cx).text().to_string();
                    this.sync.replace_local(&text);
                    this.pump(cx);
                    cx.notify();
                }
            })
        });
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
            let mut edits = Vec::with_capacity(replaces.len());
            for r in &replaces {
                edits.push((r.start..r.end, r.text.clone()));
                (start, end) = (shift(start, r), shift(end, r));
            }
            state.edit_atomic(&edits, &[(start..end, false)], window, cx);
        });
        self.settle_echoes(window, cx);
    }

    /// Sends what is due: the next sync request, then a wanted reload or save once the backend has
    /// everything the editor has typed.
    fn pump(&mut self, cx: &mut Context<Self>) {
        let doc = self.doc;
        match self.sync.next_request() {
            Some(Request::Edit { base_version, changes }) => self.backend.call_ordered(move |host, w| async move {
                let result = ops::doc::doc_edit(&host, &w, doc, base_version, changes).await;
                BackendEvent::Edited { doc, result }
            }),
            Some(Request::Snapshot) => self.backend.call_ordered(move |host, w| async move {
                let result = Box::new(ops::doc::doc_snapshot(&host, &w, doc).await);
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
            self.backend.call_ordered(move |host, w| async move {
                let result = ops::doc::doc_reload_from_disk(&host, &w, doc).await;
                BackendEvent::Reloaded { doc, result }
            });
        } else if self.save_wanted {
            self.save_wanted = false;
            self.saving = true;
            self.save_base = Some(recovery::hash(&self.text(cx)));
            self.backend.call_ordered(move |host, w| async move {
                let result = ops::doc::doc_save(&host, &w, doc).await;
                BackendEvent::Saved { doc, result }
            });
        }
    }
}

impl Render for DocView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let read_only = self.read_only;
        let state = self.state.downgrade();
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
        let note = self.note.map(|text| {
            let name = if text.contains("too large") { "info" } else { "lock" };
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_3()
                .py_1()
                .bg(theme.muted)
                .text_color(theme.muted_foreground)
                .child(icons::icon(name, px(16.), cx))
                .child(text)
        });
        if let Some(provider) = self.provider.clone() {
            let state = self.state.clone();
            self.hints.tick(&provider, &state, cx);
        }
        let signature = self.hints.signature_popup(self.state.read(cx), cx);
        if std::mem::take(&mut self.focus_pending) {
            self.state.read(cx).focus_handle(cx).focus(window, cx);
        }
        if self.fold_open && !self.state.read(cx).fold_candidates().is_empty() {
            self.fold_open = false;
            self.state.update(cx, |s, cx| crate::actions::fold_imports(s, cx));
        }
        crate::rename::tick(self, window, cx);
        decor::tick(self, cx);
        lens::tick(self, cx);
        crate::find::tick(self, cx);
        let find_bar = crate::find::bar(self, cx);
        let crumbs = deco_ui::breadcrumbs(self, cx);
        let rename_hint = crate::rename::hint(self, cx);
        div()
            .size_full()
            .flex()
            .flex_col()
            .on_action(cx.listener(|this, _: &FindReferences, window, cx| this.find_references(window, cx)))
            .on_action(cx.listener(|this, _: &ShowUsages, window, cx| this.show_usages_popup(window, cx)))
            .on_action(cx.listener(|this, _: &NextProblem, window, cx| decor::goto_problem(this, true, window, cx)))
            .on_action(cx.listener(|this, _: &PrevProblem, window, cx| decor::goto_problem(this, false, window, cx)))
            .on_action(cx.listener(|this, _: &GotoSuperMethod, window, cx| this.super_method(window, cx)))
            .on_action(cx.listener(|this, _: &RenameSymbol, window, cx| crate::rename::start(this, window, cx)))
            .on_action(cx.listener(|this, _: &FormatDocument, window, cx| this.format_document(window, cx)))
            .on_action(cx.listener(|this, _: &GotoImplementation, window, cx| {
                this.goto_kind(ide_lsp::types::GotoKind::Implementation, "Implementations", window, cx)
            }))
            .on_action(cx.listener(|this, _: &GotoTypeDeclaration, window, cx| {
                this.goto_kind(ide_lsp::types::GotoKind::TypeDefinition, "Type declarations", window, cx)
            }))
            .on_action(cx.listener(|this, _: &ParameterInfo, _, cx| {
                if let Some(provider) = this.provider.clone() {
                    let state = this.state.clone();
                    this.hints.show_signature(&provider, &state, cx);
                }
            }))
            .capture_action(cx.listener(|this, _: &gpui_kit::base::input::Enter, w, cx| {
                if !this.focused(w, cx) {
                    return;
                }
                this.rename_key(true, w, cx)
            }))
            .capture_action(cx.listener(|this, _: &gpui_kit::base::input::Escape, w, cx| {
                if !this.focused(w, cx) {
                    return;
                }
                this.rename_key(false, w, cx)
            }))
            .capture_action(cx.listener(|this, _: &gpui_kit::base::input::Undo, w, cx| {
                if !this.focused(w, cx) {
                    return;
                }
                this.snippet = None;
                this.rename_key(false, w, cx);
                this.history_key(false, cx)
            }))
            .capture_action(cx.listener(|this, _: &gpui_kit::base::input::Redo, w, cx| {
                if !this.focused(w, cx) {
                    return;
                }
                this.snippet = None;
                this.history_key(true, cx)
            }))
            .capture_action(cx.listener(|this, _: &IndentInline, w, cx| {
                if !this.focused(w, cx) {
                    return;
                }
                if this.snippet_step(true, cx) {
                    cx.stop_propagation();
                } else {
                    this.rename_key(true, w, cx);
                }
            }))
            .capture_action(cx.listener(|this, _: &OutdentInline, w, cx| {
                if !this.focused(w, cx) {
                    return;
                }
                if this.snippet_step(false, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.snippet = None;
                    if this.hints.close_signature() {
                        cx.notify();
                    }
                }
            }))
            .children(note)
            .children(bar)
            .children(find_bar)
            .map(|d| crate::actions::attach(d, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .capture_any_mouse_down(cx.listener(Self::gutter_click))
                    .child(
                        Editor::new(&self.state)
                            .h(relative(1.))
                            .bordered(false)
                            .line_height(metrics::LH_CODE)
                            .context_menu(move |menu, _, cx| {
                                let Some(state) = state.upgrade() else { return menu };
                                let state = state.read(cx);
                                if matches!(state.context_menu_hit().map(|h| h.area), Some(InputHitArea::Gutter { .. })) {
                                    return menu;
                                }
                                let entries = crate::ctxmenu::entries(!state.selected_range().is_empty(), read_only);
                                crate::ctxmenu::native(entries, menu)
                            }),
                    )
                    .child(lens::paint(self, cx))
                    .children(signature)
                    .children(deco_ui::overlays(self, cx)),
            )
            .children(rename_hint)
            .children(crumbs)
    }
}

/// Applies formatter edits computed for document `version`; refused when the text moved on since.
pub async fn apply_format(
    host: &ide_host::Host,
    window: &str,
    path: PathBuf,
    edits: Vec<ide_core::TextEdit>,
    version: u32,
) -> ide_core::IdeResult<()> {
    let edit = WorkspaceEdit {
        files: vec![FileEdit::Edit { path: path.into(), edits, version: Some(version as i32) }],
        preconditions: Vec::new(),
    };
    ide_host::ops::lsp::apply_workspace_edit(host, window, edit).await.map_err(|e| {
        if e.kind == ide_core::error::ErrorKind::OutOfSync {
            ide_core::IdeError::new(e.kind, "The file changed while formatting, try again")
        } else {
            e
        }
    })
}

enum DocOp {
    Open(PathBuf, futures::channel::oneshot::Sender<ide_core::IdeResult<DocumentInfo>>),
    Close(DocId),
}

type Then = Box<dyn FnOnce(&mut Window, &mut App)>;

pub enum AreaEvent {
    Changed,
    Run(Box<ide_run::RunConfig>),
    Debug(Box<ide_run::RunConfig>),
}

impl EventEmitter<AreaEvent> for EditorArea {}

pub struct EditorArea {
    tabs: Vec<Entity<DocView>>,
    active: usize,
    /// The file the user asked for last: a slower earlier open must not take the focus from it.
    wanted: Option<PathBuf>,
    overlay: Entity<Overlay>,
    services: Services,
    /// Opens and closes of documents run in the order they were asked: a reopen must see the close before it.
    docs: Serial<DocOp>,
    tab_scroll: ScrollHandle,
    reveal: bool,
    close_when_clean: Vec<Entity<DocView>>,
    when_clean: Option<Then>,
    /// Recovered text waiting for its tab to open.
    recovered: HashMap<PathBuf, Found>,
    nav: History,
    /// The file Back or Forward is opening: the history waits until it is shown.
    nav_target: Option<PathBuf>,
}

impl EditorArea {
    pub fn new(overlay: Entity<Overlay>, services: Services, cx: &mut Context<Self>) -> Self {
        Self {
            tabs: Vec::new(),
            active: 0,
            wanted: None,
            overlay,
            docs: Serial::new(services.backend.clone(), cx, |host, w, op| async move {
                match op {
                    DocOp::Open(path, reply) => {
                        reply.send(ops::doc::doc_open(&host, &w, path).await).ok();
                        Ok(())
                    }
                    DocOp::Close(doc) => ops::doc::doc_close(&host, &w, doc).await,
                }
            }),
            services,
            tab_scroll: ScrollHandle::new(),
            reveal: true,
            close_when_clean: Vec::new(),
            when_clean: None,
            recovered: HashMap::new(),
            nav: History::default(),
            nav_target: None,
        }
    }

    pub fn tabs(&self) -> &[Entity<DocView>] {
        &self.tabs
    }

    /// Whether the active tab lies inside the visible part of the tab strip.
    pub fn active_tab_visible(&self) -> bool {
        let (strip, shift) = (self.tab_scroll.bounds(), self.tab_scroll.offset().x);
        let tab = self.tab_scroll.bounds_for_item(self.active);
        tab.is_some_and(|tab| tab.left() + shift >= strip.left() && tab.right() + shift <= strip.right() + px(1.))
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

    /// Keeps the history at the caret of the active tab; a jump the tab made (go to declaration, a usage, a line)
    /// or a switch of file leaves the place it came from behind.
    fn nav_tick(&mut self, cx: &mut Context<Self>) {
        let Some(view) = self.tabs.get(self.active) else { return };
        let (place, jumped) = view.update(cx, |v, cx| {
            let state = v.state.read(cx);
            let pos = lsp::pos_at(state.text(), state.cursor());
            (Place { path: v.path.clone(), line: pos.line, col: pos.col }, std::mem::take(&mut v.jumped))
        });
        if let Some(target) = &self.nav_target {
            if *target != place.path {
                return;
            }
            self.nav_target = None;
        }
        self.nav.update(place, jumped);
    }

    /// Back (`forward` false) or Forward in the history, across files and tabs.
    pub fn navigate(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.nav_tick(cx);
        let reachable = |p: &Place| p.path.exists();
        let target = if forward { self.nav.forward(reachable) } else { self.nav.back(reachable) };
        if let Some(place) = target {
            self.nav_target = Some(place.path.clone());
            self.open(place.path, Some(Pos::new(place.line, place.col)), window, cx);
        }
    }

    pub fn activate(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.tabs.len() {
            self.active = index;
            self.reveal = true;
            self.tabs[index].update(cx, |v, cx| v.request_focus(cx));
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
        self.wanted = Some(path.clone());
        if let Some(i) = self.tabs.iter().position(|t| t.read(cx).path == path) {
            self.apply_recovered(&self.tabs[i].clone(), window, cx);
            self.activate(i, cx);
            if let Some(pos) = pos {
                self.tabs[i].update(cx, |view, cx| view.goto(pos, window, cx));
            }
            return;
        }
        let (reply, answer) = futures::channel::oneshot::channel();
        self.docs.push(DocOp::Open(path.clone(), reply));
        cx.spawn_in(window, async move |this, cx| {
            let opened = answer.await.unwrap_or_else(|_| Err(ide_core::IdeError::cancelled()));
            match opened {
                Ok(info) => {
                    this.update_in(cx, |this, window, cx| {
                        // The file is open already (two opens raced, or a link to it): the host counted this
                        // open as one more reference, give it back and show the tab that exists.
                        if let Some(i) = this.tabs.iter().position(|t| t.read(cx).doc == info.id) {
                            this.docs.push(DocOp::Close(info.id));
                            this.apply_recovered(&this.tabs[i].clone(), window, cx);
                            if this.wanted.as_ref() == Some(&path) {
                                this.activate(i, cx);
                            }
                            if let Some(pos) = pos {
                                this.tabs[i].update(cx, |view, cx| view.goto(pos, window, cx));
                            }
                            return;
                        }
                        let (overlay, services) = (this.overlay.clone(), this.services.clone());
                        let view = cx.new(|cx| DocView::new(info, overlay, services, window, cx));
                        cx.subscribe_in(&view, window, Self::on_doc_event).detach();
                        cx.observe(&view, |_, _, cx| cx.notify()).detach();
                        this.tabs.push(view.clone());
                        this.apply_recovered(&view, window, cx);
                        if this.wanted.as_ref() == Some(&path) {
                            this.active = this.tabs.len() - 1;
                            this.reveal = true;
                        }
                        if let Some(pos) = pos {
                            view.update(cx, |view, cx| view.goto(pos, window, cx));
                        }
                        this.changed(cx);
                    })
                    .ok();
                }
                Err(e) => {
                    this.update(cx, |this, cx| {
                        let message = match this.recovered.remove(&path) {
                            Some(found) => format!(
                                "Cannot restore {}: {}. Its unsaved text stays in {}",
                                path.display(),
                                e.message,
                                found.file.display()
                            ),
                            None => format!("Cannot open {}: {}", path.display(), e.message),
                        };
                        this.overlay.update(cx, |o, cx| o.notify(Level::Error, message, cx))
                    })
                    .ok();
                }
            }
        })
        .detach();
    }

    /// Opens `found.entry.path` and puts the recovered text into its tab.
    pub fn open_recovered(&mut self, found: Found, window: &mut Window, cx: &mut Context<Self>) {
        let path = found.entry.path.clone();
        self.recovered.insert(path.clone(), found);
        self.open(path, None, window, cx);
    }

    fn apply_recovered(&mut self, view: &Entity<DocView>, window: &mut Window, cx: &mut Context<Self>) {
        let path = view.read(cx).path.clone();
        if let Some(found) = self.recovered.remove(&path) {
            view.update(cx, |v, cx| v.restore(found.entry.text, found.entry.base, window, cx));
        }
    }

    pub fn flush_recovery(&mut self, cx: &mut Context<Self>) {
        for view in self.tabs.clone() {
            view.update(cx, |v, cx| v.recovery_flush(cx));
        }
    }

    /// "Don't Save": the unsaved text of every dirty tab is gone for good.
    pub fn discard_recovery(&mut self, cx: &mut Context<Self>) {
        for view in self.dirty(cx) {
            view.update(cx, |v, _| v.recovery_discard());
        }
    }

    fn on_doc_event(&mut self, view: &Entity<DocView>, event: &DocEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            DocEvent::Run(config) => cx.emit(AreaEvent::Run(config.clone())),
            DocEvent::Debug(config) => cx.emit(AreaEvent::Debug(config.clone())),
            DocEvent::Refactoring { id, redo } => {
                let (id, redo) = (*id, *redo);
                for tab in self.tabs.clone() {
                    tab.update(cx, |v, cx| v.pause_for(id, cx));
                }
                view.read(cx).backend.call_ordered(move |host, w| async move {
                    let result = if redo {
                        ops::lsp::redo_workspace_edit(&host, &w, id).await
                    } else {
                        ops::lsp::undo_workspace_edit(&host, &w, id).await
                    };
                    BackendEvent::Refactored { id, redo, result }
                });
            }
            DocEvent::Saved => {
                // Typed again while saving: what was asked for is not true any more.
                if view.read(cx).is_dirty() {
                    self.when_clean = None;
                    self.close_when_clean.retain(|v| v != view);
                }
                self.after_save(window, cx)
            }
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
        let gone = self.tabs.remove(i);
        gone.update(cx, |v, _| v.recovery_discard());
        let doc = gone.read(cx).doc;
        self.close_when_clean.retain(|v| v != view);
        self.active = self.active.saturating_sub(usize::from(i <= self.active && self.active > 0));
        self.docs.push(DocOp::Close(doc));
        self.changed(cx);
    }

    /// Closes the tabs under `path` (deleted or moved on disk).
    pub fn forget_under(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        for view in self.tabs.clone() {
            if view.read(cx).path.starts_with(path) && !view.read(cx).is_dirty() {
                self.remove(&view, window, cx);
            }
        }
    }

    /// Closes the tabs for a project switch; one typed in since the check keeps its text.
    pub fn close_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for view in self.tabs.clone() {
            if !view.read(cx).is_dirty() {
                self.remove(&view, window, cx);
            }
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
        self.nav_tick(cx);
        if self.reveal {
            if self.active_tab_visible() {
                self.reveal = false;
            } else {
                self.tab_scroll.scroll_to_item(self.active);
            }
        }
        let p = *theme::palette(cx);
        let tabs = self.tabs.iter().enumerate().map(|(i, view)| {
            let v = view.read(cx);
            let dirty = v.is_dirty();
            let name = v.name();
            let icon = icons::file_icon(&name, metrics::ICON, cx);
            let active = i == self.active;
            let close_view = view.clone();
            let middle_view = view.clone();
            let group = SharedString::from(format!("tab-{i}"));
            div()
                .id(("tab", i))
                .debug_selector(move || format!("tab-{i}"))
                .group(group.clone())
                .flex()
                .flex_none()
                .flex_row()
                .items_center()
                .gap(px(6.))
                .h(metrics::TAB)
                .max_w(px(260.))
                .px(px(8.))
                .rounded(metrics::TAB_RADIUS)
                .cursor_pointer()
                .border_1()
                .when(active, |d| d.bg(p.tab_selected).border_color(p.tab_selected_border).text_color(p.fg_strong))
                .when(!active, |d| {
                    d.border_color(gpui_kit::transparent_black())
                        .text_color(p.fg_secondary)
                        .hover(|d| d.bg(p.tab_hover))
                })
                .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    if event.modifiers().alt {
                        if let Some(keep) = this.tabs.get(i).cloned() {
                            this.close_others(&keep, window, cx);
                        }
                    } else {
                        this.activate(i, cx);
                    }
                }))
                .on_mouse_up(
                    MouseButton::Middle,
                    cx.listener(move |this, _, window, cx| this.close(&middle_view, window, cx)),
                )
                .child(icon)
                .child(div().min_w_0().truncate().child(name))
                .child(
                    div()
                        .id(("close", i))
                        .debug_selector(move || format!("tab-close-{i}"))
                        .size(px(20.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(metrics::CONTROL_RADIUS)
                        .hover(|d| d.bg(p.toolbar_hover))
                        .child(
                            div()
                                .size(px(6.))
                                .rounded_full()
                                .bg(p.fg_secondary)
                                .when(!dirty, |d| d.invisible())
                                .group_hover(group.clone(), |d| d.invisible()),
                        )
                        .child(
                            div()
                                .absolute()
                                .when(!active || dirty, |d| d.invisible())
                                .group_hover(group.clone(), |d| d.visible())
                                .child(icons::icon("close", px(12.), cx)),
                        )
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
                    .flex_none()
                    .h(metrics::HEADER)
                    .px(px(8.))
                    .child(
                        div()
                            .id("tab-strip")
                            .flex()
                            .flex_row()
                            .flex_1()
                            .min_w_0()
                            .gap(px(4.))
                            .overflow_x_scroll()
                            .track_scroll(&self.tab_scroll)
                            .children(tabs),
                    )
                    .children(others),
            )
            .child(match self.active() {
                Some(view) => div().flex_1().min_h_0().child(view.clone()).into_any_element(),
                None => {
                    let hints =
                        [("Go to File", "\u{21E7}\u{2318}O"), ("Project", "\u{2318}1"), ("Go to Line", "\u{2318}L")];
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(px(6.))
                        .text_color(p.fg_subtle)
                        .children(hints.map(|(label, keys)| {
                            div()
                                .flex()
                                .flex_row()
                                .gap(px(16.))
                                .child(div().w(px(120.)).text_right().child(label))
                                .child(
                                    div()
                                        .w(px(80.))
                                        .font_family(theme::CODE_FONT)
                                        .text_size(metrics::FS_SMALL)
                                        .child(keys),
                                )
                        }))
                        .into_any_element()
                }
            })
    }
}
