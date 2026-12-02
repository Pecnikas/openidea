//! Find and replace in files; also lists the references the editor asks for.

use crate::backend::Backend;
use crate::lsp::{self, Intel, IntelEvent};
use crate::prompt::{Choice, Level, Overlay, Prompt};
use futures::StreamExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Selectable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_core::{IdeResult, Pos, RequestId};
use ide_host::ops::{self, Channel, search::SearchEvent};
use ide_search::{ReplaceEvent, ReplaceTarget, SearchContext, SearchQuery, SearchScope};
use std::path::PathBuf;

actions!(search, [ResultUp, ResultDown, ResultOpen, FindInFiles]);

/// Matches kept; the host stops there and the list says so.
pub const MAX_MATCHES: u32 = 1000;

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-shift-f", FindInFiles, Some("Input")),
        KeyBinding::new("cmd-shift-f", FindInFiles, Some("Workspace")),
        KeyBinding::new("up", ResultUp, Some("SearchResults")),
        KeyBinding::new("down", ResultDown, Some("SearchResults")),
        KeyBinding::new("enter", ResultOpen, Some("SearchResults")),
    ]);
}

pub struct Hit {
    pub line: u32,
    pub text: String,
    /// UTF-16 column ranges in `text`.
    pub ranges: Vec<(u32, u32)>,
    pub offset: u32,
}

pub struct Group {
    pub path: PathBuf,
    pub rel: String,
    pub hits: Vec<Hit>,
}

#[derive(Clone, Copy)]
enum Row {
    Head(usize),
    Hit(usize, usize),
}

pub struct SearchPanel {
    intel: Entity<Intel>,
    overlay: Entity<Overlay>,
    backend: Backend,
    query: Entity<InputState>,
    include: Entity<InputState>,
    exclude: Entity<InputState>,
    replace: Entity<InputState>,
    regex: bool,
    case: bool,
    word: bool,
    dirty: bool,
    listed: Option<SearchQuery>,
    groups: Vec<Group>,
    rows: Vec<Row>,
    matches: u32,
    limit_hit: bool,
    running: bool,
    title: Option<String>,
    request: Option<RequestId>,
    task: Option<Task<()>>,
    selected: usize,
    focus: FocusHandle,
    focus_query: bool,
    scroll: UniformListScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl SearchPanel {
    pub fn new(
        overlay: Entity<Overlay>,
        backend: Backend,
        intel: Entity<Intel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let field = |hint: &'static str, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| InputState::new(window, cx).placeholder(hint))
        };
        let (query, include, exclude, replace) = (
            field("Find in files", window, cx),
            field("Files to include, e.g. *.rs", window, cx),
            field("Files to exclude", window, cx),
            field("Replace with", window, cx),
        );
        let subscriptions = vec![
            cx.subscribe_in(&query, window, |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => this.dirty = true,
                InputEvent::PressEnter { .. } if !this.dirty && !this.rows.is_empty() => this.open_selected(cx),
                InputEvent::PressEnter { .. } => this.start(window, cx),
                _ => {}
            }),
            cx.subscribe_in(&include, window, |this, _, event: &InputEvent, _, _| {
                if matches!(event, InputEvent::Change) {
                    this.dirty = true;
                }
            }),
            cx.subscribe_in(&exclude, window, |this, _, event: &InputEvent, _, _| {
                if matches!(event, InputEvent::Change) {
                    this.dirty = true;
                }
            }),
            cx.subscribe_in(&intel, window, |this, _, event: &IntelEvent, window, cx| match event {
                IntelEvent::References(title, locations) => {
                    this.show_references(title.clone(), locations.clone(), window, cx)
                }
                IntelEvent::FocusSearch => {
                    this.focus_query = true;
                    cx.notify();
                }
                _ => {}
            }),
        ];
        Self {
            intel,
            overlay,
            backend,
            query,
            include,
            exclude,
            replace,
            regex: false,
            case: false,
            word: false,
            dirty: true,
            listed: None,
            groups: Vec::new(),
            rows: Vec::new(),
            matches: 0,
            limit_hit: false,
            running: false,
            title: None,
            request: None,
            task: None,
            selected: 0,
            focus: cx.focus_handle(),
            focus_query: false,
            scroll: UniformListScrollHandle::new(),
            _subscriptions: subscriptions,
        }
    }

    pub fn groups(&self) -> &[Group] {
        &self.groups
    }

    pub fn is_running(&self) -> bool {
        self.running
    }

    pub fn limit_hit(&self) -> bool {
        self.limit_hit
    }

    pub fn query_input(&self) -> &Entity<InputState> {
        &self.query
    }

    pub fn replace_input(&self) -> &Entity<InputState> {
        &self.replace
    }

    pub fn include_input(&self) -> &Entity<InputState> {
        &self.include
    }

    pub fn set_options(&mut self, regex: bool, case: bool, word: bool) {
        (self.regex, self.case, self.word) = (regex, case, word);
    }

    pub fn status(&self) -> String {
        let more = if self.limit_hit {
            format!("; only the first {MAX_MATCHES} are listed, narrow the search")
        } else {
            String::new()
        };
        let what = self.title.as_deref().unwrap_or("Matches");
        let busy = if self.running { " (searching\u{2026})" } else { "" };
        format!("{what}: {} in {} files{more}{busy}", self.matches, self.groups.len())
    }

    fn query_for(&self, cx: &App) -> SearchQuery {
        let list = |input: &Entity<InputState>| {
            let text = input.read(cx).value().trim().to_owned();
            if text.is_empty() { Vec::new() } else { vec![text] }
        };
        SearchQuery {
            pattern: self.query.read(cx).value().to_string(),
            is_regex: self.regex,
            case_sensitive: self.case,
            whole_word: self.word,
            include: list(&self.include),
            exclude: list(&self.exclude),
            scope: SearchScope::Project,
            max_matches: MAX_MATCHES,
            context: SearchContext::Any,
            include_excluded: false,
            skip_large_files: false,
        }
    }

    fn reset(&mut self) {
        self.groups.clear();
        self.rows.clear();
        self.matches = 0;
        self.limit_hit = false;
        self.selected = 0;
        self.title = None;
        self.listed = None;
    }

    /// The list was not made by what the fields hold now, or is still being made.
    fn stale(&self, cx: &App) -> bool {
        let same = |a: &SearchQuery, b: &SearchQuery| serde_json::to_value(a).ok() == serde_json::to_value(b).ok();
        self.running || self.dirty || self.listed.as_ref().is_none_or(|q| !same(q, &self.query_for(cx)))
    }

    pub fn cancel(&mut self) {
        if let Some(id) = self.request.take() {
            self.backend.host.cancel_request(id);
        }
        self.task = None;
        self.running = false;
    }

    /// Starts a search; one still running is cancelled first.
    pub fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.query.read(cx).value().is_empty() {
            return;
        }
        self.cancel();
        self.reset();
        self.dirty = false;
        self.running = true;
        let (id, query) = (RequestId::next(), self.query_for(cx));
        self.listed = Some(query.clone());
        self.request = Some(id);
        let (tx, mut rx) = futures::channel::mpsc::unbounded();
        let call = self.backend.call(cx, move |host, w| async move {
            let sink = Channel::new(move |event| {
                tx.unbounded_send(event).ok();
            });
            ops::search::search_start(&host, &w, id, query, sink).await
        });
        self.task = Some(cx.spawn_in(window, async move |this, cx| {
            while let Some(event) = rx.next().await {
                let alive = this.update(cx, |this, cx| {
                    if this.request == Some(id) {
                        this.on_event(event, cx);
                    }
                });
                if alive.is_err() {
                    return;
                }
            }
            let failed = call.await.err();
            this.update(cx, |this, cx| {
                if this.request == Some(id) {
                    this.running = false;
                    if let Some(e) = failed {
                        this.overlay
                            .update(cx, |o, cx| o.notify(Level::Error, format!("Search failed: {}", e.message), cx));
                    }
                    cx.notify();
                }
            })
            .ok();
        }));
        cx.notify();
    }

    fn on_event(&mut self, event: SearchEvent, cx: &mut Context<Self>) {
        match event {
            SearchEvent::File { file } => {
                let hits: Vec<Hit> = file
                    .matches
                    .into_iter()
                    .map(|m| Hit { line: m.line, text: m.text, ranges: m.ranges, offset: m.text_offset })
                    .collect();
                self.matches += hits.iter().map(|h| h.ranges.len().max(1) as u32).sum::<u32>();
                self.push_group(Group { path: file.path.to_path_buf(), rel: file.rel_path, hits });
            }
            SearchEvent::Done { summary } => {
                self.limit_hit = summary.limit_hit;
                self.running = false;
            }
        }
        cx.notify();
    }

    fn push_group(&mut self, group: Group) {
        let g = self.groups.len();
        self.rows.push(Row::Head(g));
        self.rows.extend((0..group.hits.len()).map(|h| Row::Hit(g, h)));
        self.groups.push(group);
    }

    fn show_references(
        &mut self,
        title: String,
        locations: Vec<(PathBuf, ide_core::Range)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.cancel();
        self.reset();
        let root = self.backend.host.project(&self.backend.window).map(|p| p.root.clone()).unwrap_or_default();
        let read = cx.background_spawn(async move { references_in(&root, locations) });
        self.title = Some(title);
        self.task = Some(cx.spawn_in(window, async move |this, cx| {
            let groups = read.await;
            this.update(cx, |this, cx| {
                this.matches = groups.iter().map(|g| g.hits.len() as u32).sum();
                groups.into_iter().for_each(|g| this.push_group(g));
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn open_row(&mut self, row: usize, cx: &mut Context<Self>) {
        let Some(Row::Hit(g, h)) = self.rows.get(row).copied() else { return };
        self.selected = row;
        let (group, hit) = (&self.groups[g], &self.groups[g].hits[h]);
        let col = hit.offset + hit.ranges.first().map_or(0, |r| r.0);
        let (path, pos) = (group.path.clone(), Pos::new(hit.line, col));
        self.intel.update(cx, |i, cx| i.open(path, Some(pos), cx));
        cx.notify();
    }

    pub fn open_selected(&mut self, cx: &mut Context<Self>) {
        let row = (self.selected..self.rows.len()).find(|&i| matches!(self.rows[i], Row::Hit(..)));
        if let Some(row) = row {
            self.open_row(row, cx);
        }
    }

    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        let mut i = self.selected as isize;
        loop {
            i += delta;
            match self.rows.get(usize::try_from(i).unwrap_or(usize::MAX)) {
                Some(Row::Hit(..)) => break,
                Some(_) => {}
                None => return,
            }
        }
        self.selected = i as usize;
        self.scroll.scroll_to_item(self.selected, ScrollStrategy::Nearest);
        cx.notify();
    }

    /// Asks before replacing, with the number of matches and files.
    pub fn replace_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.groups.is_empty() || self.title.is_some() {
            return;
        }
        if self.stale(cx) {
            let text = "The search fields changed since the list was made. Search again first.";
            return self.overlay.update(cx, |o, cx| o.notify(Level::Warning, text, cx));
        }
        let with = self.replace.read(cx).value().to_string();
        let more = if self.limit_hit { "at least " } else { "" };
        let prompt = Prompt {
            title: "Replace in files?".into(),
            body: format!(
                "Replace {more}{} matches in {}{} files with \"{with}\"? Open files without unsaved changes are saved; files that already have unsaved changes stay unsaved.",
                self.matches,
                if self.limit_hit { "at least " } else { "" },
                self.groups.len()
            ),
            input: None,
            choices: vec![
                {
                    let panel = cx.entity();
                    Choice::new("Replace", move |_, window, cx| {
                        panel.update(cx, |p, cx| p.do_replace(with, window, cx))
                    })
                    .primary()
                },
                Choice::cancel(),
            ],
        };
        self.overlay.update(cx, |o, cx| o.ask(prompt, window, cx));
    }

    fn do_replace(&mut self, with: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(query) = self.listed.clone().filter(|_| !self.stale(cx)) else {
            let text = "The search fields changed since the list was made. Search again first.";
            return self.overlay.update(cx, |o, cx| o.notify(Level::Warning, text, cx));
        };
        let targets: Vec<ReplaceTarget> =
            self.groups.iter().map(|g| ReplaceTarget { path: g.path.clone().into(), only: None, skip: None }).collect();
        let all = self.limit_hit;
        let (tx, mut rx) = futures::channel::mpsc::unbounded();
        let call = self.backend.call_trusted(cx, move |host, w| async move {
            let sink = Channel::new(move |event| {
                tx.unbounded_send(event).ok();
            });
            ops::search::commands::replace_in_files(
                &host,
                &w,
                RequestId::next(),
                query,
                with,
                false,
                targets,
                all,
                sink,
            )
            .await
        });
        cx.spawn_in(window, async move |this, cx| {
            let mut summary = None;
            while let Some(event) = rx.next().await {
                if let ReplaceEvent::Done { summary: done } = event {
                    summary = Some(done);
                }
            }
            let result: IdeResult<()> = call.await;
            this.update_in(cx, |this, window, cx| {
                let text = match (result, summary) {
                    (Err(e), _) => format!("Replace failed: {}", e.message),
                    (Ok(()), Some(s)) => format!("Replaced {} matches in {} files", s.replacements, s.files),
                    (Ok(()), None) => "Replace finished".into(),
                };
                this.overlay.update(cx, |o, cx| o.notify(Level::Info, text, cx));
                this.start(window, cx);
            })
            .ok();
        })
        .detach();
    }

    fn toggle(label: &'static str, on: bool, cx: &mut Context<Self>, flip: fn(&mut Self) -> &mut bool) -> Button {
        Button::new(label).ghost().small().selected(on).label(label).on_click(cx.listener(move |this, _, _, cx| {
            let flag = flip(this);
            *flag = !*flag;
            this.dirty = true;
            cx.notify();
        }))
    }
}

/// The text of each reference's line, grouped by file.
fn references_in(root: &std::path::Path, mut locations: Vec<(PathBuf, ide_core::Range)>) -> Vec<Group> {
    locations.sort_by(|a, b| (&a.0, a.1.start).cmp(&(&b.0, b.1.start)));
    let mut groups: Vec<Group> = Vec::new();
    let mut lines: Vec<String> = Vec::new();
    for (path, range) in locations {
        if groups.last().is_none_or(|g| g.path != path) {
            lines = std::fs::read_to_string(&path).unwrap_or_default().lines().map(str::to_owned).collect();
            let rel = path.strip_prefix(root).unwrap_or(&path).display().to_string();
            groups.push(Group { path: path.clone(), rel, hits: Vec::new() });
        }
        let text: String =
            lines.get(range.start.line as usize).cloned().unwrap_or_default().chars().take(300).collect();
        let end = if range.end.line == range.start.line { range.end.col } else { text.encode_utf16().count() as u32 };
        let hit = Hit { line: range.start.line, text, ranges: vec![(range.start.col, end)], offset: 0 };
        groups.last_mut().expect("a group was just pushed").hits.push(hit);
    }
    groups
}

impl Render for SearchPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.focus_query) {
            self.query.update(cx, |q, cx| q.focus(window, cx));
        }
        let toggles = [
            Self::toggle("Aa", self.case, cx, |t| &mut t.case),
            Self::toggle(".*", self.regex, cx, |t| &mut t.regex),
            Self::toggle("W", self.word, cx, |t| &mut t.word),
        ];
        let theme = cx.theme();
        let action = if self.running {
            Button::new("cancel").small().label("Cancel").on_click(cx.listener(|this, _, _, cx| {
                this.cancel();
                cx.notify();
            }))
        } else {
            Button::new("go")
                .primary()
                .small()
                .label("Search")
                .on_click(cx.listener(|this, _, window, cx| this.start(window, cx)))
        };
        let top = div()
            .flex()
            .flex_col()
            .gap_1()
            .p_1()
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap_1()
                    .items_center()
                    .child(div().flex_1().child(Input::new(&self.query)))
                    .children(toggles)
                    .child(action),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap_1()
                    .child(div().flex_1().child(Input::new(&self.include)))
                    .child(div().flex_1().child(Input::new(&self.exclude)))
                    .child(div().flex_1().child(Input::new(&self.replace)))
                    .child(
                        Button::new("replace-all")
                            .small()
                            .label("Replace all")
                            .on_click(cx.listener(|this, _, window, cx| this.replace_all(window, cx))),
                    ),
            )
            .child(div().text_sm().text_color(theme.muted_foreground).child(self.status()));
        let list = uniform_list(
            "search-rows",
            self.rows.len(),
            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                let theme = cx.theme();
                range
                    .filter_map(|i| this.rows.get(i).copied().map(|row| (i, row)))
                    .map(|(i, row)| match row {
                        Row::Head(g) => div()
                            .id(("head", i))
                            .h(px(22.))
                            .px_2()
                            .flex()
                            .items_center()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("{} ({})", this.groups[g].rel, this.groups[g].hits.len()))
                            .into_any_element(),
                        Row::Hit(g, h) => {
                            let hit = &this.groups[g].hits[h];
                            let trimmed = hit.text.trim_start();
                            let cut = hit.text.len() - trimmed.len();
                            let marks: Vec<_> = hit
                                .ranges
                                .iter()
                                .filter_map(|&(a, b)| {
                                    let (a, b) = (lsp::utf16_to_byte(&hit.text, a), lsp::utf16_to_byte(&hit.text, b));
                                    (a >= cut && b > a).then(|| {
                                        let style = HighlightStyle {
                                            background_color: Some(theme.warning.opacity(0.4)),
                                            ..Default::default()
                                        };
                                        (a - cut..b - cut, style)
                                    })
                                })
                                .collect();
                            div()
                                .id(("hit", i))
                                .h(px(22.))
                                .pl_6()
                                .pr_2()
                                .flex()
                                .flex_row()
                                .gap_2()
                                .items_center()
                                .cursor_pointer()
                                .overflow_hidden()
                                .when(i == this.selected, |d| d.bg(theme.list_active))
                                .when(i != this.selected, |d| d.hover(|d| d.bg(theme.list_hover)))
                                .child(div().text_color(theme.muted_foreground).child(format!("{}", hit.line + 1)))
                                .child(StyledText::new(trimmed.to_owned()).with_highlights(marks))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    window.focus(&this.focus, cx);
                                    this.open_row(i, cx);
                                }))
                                .into_any_element()
                        }
                    })
                    .collect()
            }),
        )
        .track_scroll(&self.scroll)
        .flex_1();
        div()
            .key_context("SearchResults")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &ResultUp, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &ResultDown, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &ResultOpen, _, cx| this.open_selected(cx)))
            .size_full()
            .flex()
            .flex_col()
            .child(top)
            .child(list)
    }
}
