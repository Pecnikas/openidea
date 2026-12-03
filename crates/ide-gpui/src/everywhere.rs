//! Search Everywhere: one popup over classes, files, symbols, actions and text, with a tab per kind.
//! Web source: `src/features/search/everywhere/model.ts` (tabs, sections, limits).

use crate::backend::Backend;
use crate::lsp::Intel;
use crate::quick::{QuickClose, QuickDown, QuickUp};
use crate::theme::{self, metrics};
use futures::StreamExt as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_core::{Pos, RequestId, SymbolKind};
use ide_host::ops::{self, Channel, search::SearchEvent};
use ide_index::SymbolFilter;
use ide_search::{SearchContext, SearchQuery, SearchScope};
use std::ops::Range;
use std::path::PathBuf;
use std::time::Duration;

actions!(everywhere, [SearchEverywhere]);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sec {
    Recent,
    RecentActions,
    Classes,
    Files,
    Symbols,
    Actions,
    Text,
}

const SECTIONS: [Sec; 7] =
    [Sec::Recent, Sec::RecentActions, Sec::Classes, Sec::Files, Sec::Symbols, Sec::Actions, Sec::Text];

impl Sec {
    fn title(self) -> &'static str {
        match self {
            Sec::Recent => "Recent Files",
            Sec::RecentActions => "Recent Actions",
            Sec::Classes => "Classes",
            Sec::Files => "Files",
            Sec::Symbols => "Symbols",
            Sec::Actions => "Actions",
            Sec::Text => "Text",
        }
    }
    fn index(self) -> usize {
        SECTIONS.iter().position(|s| *s == self).unwrap_or(0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    All,
    Classes,
    Files,
    Symbols,
    Actions,
    Text,
}

pub const TABS: [(Tab, &str); 6] = [
    (Tab::All, "All"),
    (Tab::Classes, "Classes"),
    (Tab::Files, "Files"),
    (Tab::Symbols, "Symbols"),
    (Tab::Actions, "Actions"),
    (Tab::Text, "Text"),
];

/// The sections a tab queries, for an empty and a non-empty query.
pub fn sections_for(tab: Tab, empty: bool) -> Vec<Sec> {
    match (tab, empty) {
        (Tab::All, true) => vec![Sec::Recent, Sec::RecentActions],
        (Tab::Files, true) => vec![Sec::Recent],
        (Tab::Actions, true) => vec![Sec::RecentActions],
        (_, true) => vec![],
        (Tab::All, false) => vec![Sec::Classes, Sec::Files, Sec::Symbols, Sec::Actions, Sec::Text],
        (Tab::Classes, false) => vec![Sec::Classes],
        (Tab::Files, false) => vec![Sec::Files],
        (Tab::Symbols, false) => vec![Sec::Symbols],
        (Tab::Actions, false) => vec![Sec::Actions],
        (Tab::Text, false) => vec![Sec::Text],
    }
}

const ALL_LIMIT: u32 = 6;
const TAB_LIMIT: u32 = 50;
const MORE_ALL: u32 = 15;
const MORE_TAB: u32 = 50;
const RECENT_LIMIT: usize = 15;
const DOUBLE_SHIFT: Duration = Duration::from_millis(300);

/// `/files foo` is the Files tab with the query `foo`.
pub fn split_command(query: &str) -> Option<(Tab, &str)> {
    let rest = query.strip_prefix('/')?;
    let (word, tail) = rest.split_once(' ')?;
    TABS.iter().find(|(_, label)| label.eq_ignore_ascii_case(word)).map(|(tab, _)| (*tab, tail))
}

/// Matched char positions of `query` in `text`: a substring, else word or camel-hump starts.
/// Every whitespace separated word of the query must match. Higher is better.
pub fn match_text(text: &str, query: &str) -> Option<(i32, Vec<usize>)> {
    let query = query.trim();
    if query.is_empty() {
        return Some((0, Vec::new()));
    }
    let chars: Vec<char> = text.chars().collect();
    let lower: Vec<char> = text.to_lowercase().chars().collect();
    let mut all = Vec::new();
    let mut score = 0;
    for word in query.split_whitespace() {
        let q: Vec<char> = word.to_lowercase().chars().collect();
        let at = (0..lower.len().saturating_sub(q.len() - 1)).find(|&i| lower[i..i + q.len()] == q[..]);
        let hit: Vec<usize> = match at {
            Some(i) => (i..i + q.len()).collect(),
            None => hump(&chars, &q)?,
        };
        let contiguous = hit.windows(2).all(|w| w[1] == w[0] + 1);
        score += if lower == q {
            1000
        } else if hit[0] == 0 && contiguous {
            800
        } else if contiguous {
            600 - (hit[0] as i32).min(100) * 2
        } else {
            400
        };
        all.extend(hit);
    }
    all.sort_unstable();
    all.dedup();
    Some((score / query.split_whitespace().count() as i32 - (chars.len() as i32).min(60), all))
}

fn hump(chars: &[char], q: &[char]) -> Option<Vec<usize>> {
    let start = |i: usize| {
        i == 0 || !chars[i - 1].is_alphanumeric() || (chars[i].is_uppercase() && chars[i - 1].is_lowercase())
    };
    let (mut hit, mut at) = (Vec::new(), 0);
    for &c in q {
        let found = (at..chars.len()).find(|&i| {
            chars[i].to_lowercase().next() == Some(c) && (start(i) || hit.last() == Some(&(i.wrapping_sub(1))))
        })?;
        hit.push(found);
        at = found + 1;
    }
    Some(hit)
}

/// Two presses of Shift within 300 ms with no key between; fed by the window.
#[derive(Default)]
pub struct DoubleShift {
    last: Option<std::time::Instant>,
    down: bool,
}

impl DoubleShift {
    pub fn key(&mut self) {
        self.last = None;
    }

    /// `shift` is whether Shift alone is held now; true when this press completes the gesture.
    pub fn modifiers(&mut self, shift: bool, others: bool, now: std::time::Instant) -> bool {
        if others {
            self.last = None;
        }
        let pressed = shift && !others && !self.down;
        self.down = shift;
        if !pressed {
            return false;
        }
        match self.last.take() {
            Some(t) if now.duration_since(t) <= DOUBLE_SHIFT => true,
            _ => {
                self.last = Some(now);
                false
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub label: String,
    pub detail: String,
    pub icon: &'static str,
    pub marks: Vec<Range<usize>>,
    pub path: PathBuf,
    pub pos: Option<Pos>,
    pub action: Option<&'static str>,
}

#[derive(Clone, Copy)]
enum Row {
    Head(Sec),
    Entry(Sec, usize),
    More(Sec),
}

#[derive(Default)]
struct Section {
    entries: Vec<Entry>,
    more: bool,
    limit: u32,
    generation: u64,
    request: Option<RequestId>,
}

fn marks_of(label: &str, chars: &[u32]) -> Vec<Range<usize>> {
    let offsets: Vec<usize> = label.char_indices().map(|(b, _)| b).collect();
    chars
        .iter()
        .filter_map(|&c| offsets.get(c as usize).map(|&b| b..b + label[b..].chars().next().map_or(0, char::len_utf8)))
        .collect()
}

fn is_type(kind: SymbolKind) -> bool {
    use SymbolKind::*;
    matches!(kind, Class | Interface | Trait | Struct | Enum | TypeAlias)
}

/// Every action of the application menus, by its menu title.
pub fn action_titles() -> Vec<(String, &'static str)> {
    fn walk(menu: &Menu, out: &mut Vec<(String, &'static str)>) {
        for item in &menu.items {
            match item {
                MenuItem::Action { name, action, .. } => {
                    out.push((name.trim_end_matches('\u{2026}').to_string(), action.name()))
                }
                MenuItem::Submenu(menu) => walk(menu, out),
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    crate::menus::menus().iter().for_each(|m| walk(m, &mut out));
    out
}

pub struct Everywhere {
    input: Entity<InputState>,
    tab: Tab,
    open: bool,
    sections: [Section; 7],
    rows: Vec<Row>,
    selected: usize,
    recent_actions: Vec<&'static str>,
    tasks: [Option<Task<()>>; 7],
    scroll: UniformListScrollHandle,
    restore: Option<FocusHandle>,
    focus_pending: bool,
    active: Option<PathBuf>,
    intel: Entity<Intel>,
    backend: Backend,
    _subscription: Subscription,
}

impl Everywhere {
    pub fn new(backend: Backend, intel: Entity<Intel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx));
        let subscription = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::Change => this.query_changed(window, cx),
            InputEvent::PressEnter { .. } => this.choose(this.selected, window, cx),
            _ => {}
        });
        Self {
            input,
            tab: Tab::All,
            open: false,
            sections: Default::default(),
            rows: Vec::new(),
            selected: 0,
            recent_actions: Vec::new(),
            tasks: Default::default(),
            scroll: UniformListScrollHandle::new(),
            restore: None,
            focus_pending: false,
            active: None,
            intel,
            backend,
            _subscription: subscription,
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn tab(&self) -> Tab {
        self.tab
    }

    pub fn input(&self) -> &Entity<InputState> {
        &self.input
    }

    pub fn entries(&self, sec: Sec) -> &[Entry] {
        &self.sections[sec.index()].entries
    }

    pub fn titles(&self) -> Vec<&'static str> {
        self.rows.iter().filter_map(|r| if let Row::Head(s) = r { Some(s.title()) } else { None }).collect()
    }

    pub fn show(&mut self, tab: Tab, active: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        self.restore = window.focused(cx).filter(|_| !self.open);
        self.tab = tab;
        self.active = active;
        self.open = true;
        self.focus_pending = true;
        self.input.update(cx, |i, cx| i.set_value("", window, cx));
        self.query_changed(window, cx);
    }

    pub fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = false;
        self.cancel_all();
        if let Some(handle) = self.restore.take() {
            window.focus(&handle, cx);
        }
        cx.notify();
    }

    pub fn set_tab(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        self.tab = tab;
        self.query_changed(window, cx);
    }

    fn cancel_all(&mut self) {
        for (section, task) in self.sections.iter_mut().zip(&mut self.tasks) {
            section.generation += 1;
            *task = None;
            if let Some(id) = section.request.take() {
                self.backend.host.cancel_request(id);
            }
        }
    }

    fn query_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut query = self.input.read(cx).value().to_string();
        if let Some((tab, rest)) = split_command(&query) {
            self.tab = tab;
            query = rest.to_owned();
            self.input.update(cx, |i, cx| i.set_value(query.clone(), window, cx));
        }
        self.cancel_all();
        self.selected = 0;
        let wanted = sections_for(self.tab, query.trim().is_empty());
        for sec in SECTIONS {
            let section = &mut self.sections[sec.index()];
            if !wanted.contains(&sec) {
                *section = Section { generation: section.generation, ..Default::default() };
                continue;
            }
            section.limit = if self.tab == Tab::All { ALL_LIMIT } else { TAB_LIMIT };
            self.run(sec, query.trim().to_owned(), window, cx);
        }
        self.rebuild(cx);
    }

    fn run(&mut self, sec: Sec, query: String, window: &mut Window, cx: &mut Context<Self>) {
        let i = sec.index();
        let limit = self.sections[i].limit;
        self.sections[i].generation += 1;
        let generation = self.sections[i].generation;
        if let Some(id) = self.sections[i].request.take() {
            self.backend.host.cancel_request(id);
        }
        let backend = self.backend.clone();
        let publish = move |this: &mut Self, entries: Vec<Entry>, cx: &mut Context<Self>| {
            let section = &mut this.sections[i];
            if section.generation == generation {
                section.more = entries.len() as u32 > limit;
                section.entries = entries.into_iter().take(limit as usize).collect();
                this.rebuild(cx);
            }
        };
        match sec {
            Sec::RecentActions => {
                let titles = action_titles();
                let entries = self
                    .recent_actions
                    .iter()
                    .filter_map(|name| titles.iter().find(|(_, n)| n == name))
                    .map(|(title, name)| action_entry(title, name, Vec::new()))
                    .collect();
                publish(self, entries, cx);
            }
            Sec::Actions => {
                let mut hits: Vec<_> = action_titles()
                    .into_iter()
                    .filter_map(|(title, name)| {
                        match_text(&title, &query).map(|(score, at)| {
                            (
                                score,
                                action_entry(
                                    &title,
                                    name,
                                    marks_of(&title, &at.iter().map(|&a| a as u32).collect::<Vec<_>>()),
                                ),
                            )
                        })
                    })
                    .collect();
                hits.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
                publish(self, hits.into_iter().map(|(_, e)| e).collect(), cx);
            }
            Sec::Text => {
                let id = RequestId::next();
                self.sections[i].request = Some(id);
                let search = SearchQuery {
                    pattern: query,
                    is_regex: false,
                    case_sensitive: false,
                    whole_word: false,
                    include: Vec::new(),
                    exclude: Vec::new(),
                    scope: SearchScope::Project,
                    max_matches: limit + 1,
                    context: SearchContext::Any,
                    include_excluded: false,
                    skip_large_files: false,
                };
                let (tx, mut rx) = futures::channel::mpsc::unbounded();
                let call = backend.call(cx, move |host, w| async move {
                    let sink = Channel::new(move |event| {
                        tx.unbounded_send(event).ok();
                    });
                    ops::search::search_start(&host, &w, id, search, sink).await
                });
                self.tasks[i] = Some(cx.spawn_in(window, async move |this, cx| {
                    let mut entries: Vec<Entry> = Vec::new();
                    while let Some(event) = rx.next().await {
                        if let SearchEvent::File { file } = event {
                            for m in file.matches {
                                let text = m.text.trim_start();
                                let cut = m.text.len() - text.len();
                                let marks = m
                                    .ranges
                                    .iter()
                                    .map(|&(a, b)| {
                                        (crate::lsp::utf16_to_byte(&m.text, a), crate::lsp::utf16_to_byte(&m.text, b))
                                    })
                                    .filter(|&(a, b)| a >= cut && b > a)
                                    .map(|(a, b)| a - cut..b - cut)
                                    .collect();
                                entries.push(Entry {
                                    label: text.chars().take(200).collect(),
                                    detail: format!("{}:{}", file.rel_path, m.line + 1),
                                    icon: crate::icons::file_icon_name(&file.rel_path),
                                    marks,
                                    path: file.path.to_path_buf(),
                                    pos: Some(Pos::new(m.line, m.text_offset + m.ranges.first().map_or(0, |r| r.0))),
                                    action: None,
                                });
                            }
                            let snapshot = entries.clone();
                            if this.update(cx, |this, cx| publish(this, snapshot, cx)).is_err() {
                                return;
                            }
                        }
                    }
                    call.await.ok();
                }));
            }
            Sec::Recent | Sec::Files | Sec::Classes | Sec::Symbols => {
                let call = backend.call(cx, move |host, w| async move {
                    let root = host.project(&w)?.root.clone();
                    let want = limit as usize + 1;
                    Ok(match sec {
                        Sec::Recent => ops::nav::recent_files(&host, &w)?
                            .into_iter()
                            .take(RECENT_LIMIT)
                            .map(|p| file_entry(p.to_path_buf(), String::new(), &[], &root))
                            .collect(),
                        Sec::Files => ops::nav::find_files(&host, &w, query, want as u32)
                            .await?
                            .into_iter()
                            .map(|m| file_entry(m.path.to_path_buf(), m.rel_path, &m.indices, &root))
                            .collect(),
                        _ => {
                            let filter = if sec == Sec::Classes { SymbolFilter::Types } else { SymbolFilter::All };
                            let over = if sec == Sec::Symbols { want * 2 } else { want };
                            ops::nav::find_symbols(&host, &w, query, filter, over as u32)
                                .await?
                                .into_iter()
                                .filter(|m| sec == Sec::Classes || !is_type(m.kind))
                                .map(|m| Entry {
                                    marks: marks_of(&m.name, &m.indices),
                                    icon: crate::deco_ui::symbol_icon(m.kind),
                                    detail: format!("{} {}", m.container.unwrap_or_default(), m.rel_path)
                                        .trim()
                                        .to_owned(),
                                    label: m.name,
                                    path: m.path.to_path_buf(),
                                    pos: Some(m.range.start),
                                    action: None,
                                })
                                .collect::<Vec<_>>()
                        }
                    })
                });
                self.tasks[i] = Some(cx.spawn_in(window, async move |this, cx| {
                    let entries = call.await.unwrap_or_default();
                    this.update(cx, |this, cx| publish(this, entries, cx)).ok();
                }));
            }
        }
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        self.rows.clear();
        for sec in SECTIONS {
            let section = &self.sections[sec.index()];
            if section.entries.is_empty() {
                continue;
            }
            if self.tab == Tab::All {
                self.rows.push(Row::Head(sec));
            }
            self.rows.extend((0..section.entries.len()).map(|n| Row::Entry(sec, n)));
            if section.more {
                self.rows.push(Row::More(sec));
            }
        }
        self.selected = self.selected.min(self.rows.len().saturating_sub(1));
        if !matches!(self.rows.get(self.selected), Some(Row::Entry(..))) {
            self.selected = self.rows.iter().position(|r| matches!(r, Row::Entry(..))).unwrap_or(0);
        }
        cx.notify();
    }

    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        let mut i = self.selected as isize;
        loop {
            i += delta;
            match self.rows.get(usize::try_from(i).unwrap_or(usize::MAX)) {
                Some(Row::Head(_)) => {}
                Some(_) => break,
                None => return,
            }
        }
        self.selected = i as usize;
        self.scroll.scroll_to_item(self.selected, ScrollStrategy::Nearest);
        cx.notify();
    }

    pub fn choose(&mut self, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        match self.rows.get(row).copied() {
            Some(Row::More(sec)) => {
                let query = self.input.read(cx).value().trim().to_owned();
                let step = if self.tab == Tab::All { MORE_ALL } else { MORE_TAB };
                self.sections[sec.index()].limit += step;
                self.run(sec, query, window, cx);
            }
            Some(Row::Entry(sec, n)) => {
                let entry = self.sections[sec.index()].entries[n].clone();
                self.close(window, cx);
                if let Some(name) = entry.action {
                    self.recent_actions.retain(|a| *a != name);
                    self.recent_actions.insert(0, name);
                    self.recent_actions.truncate(RECENT_LIMIT);
                    if let Ok(action) = cx.build_action(name, None) {
                        window.defer(cx, move |window, cx| window.dispatch_action(action, cx));
                    }
                } else {
                    self.intel.update(cx, |i, cx| i.open(entry.path, entry.pos, cx));
                }
            }
            _ => {}
        }
    }
}

fn action_entry(title: &str, name: &'static str, marks: Vec<Range<usize>>) -> Entry {
    Entry {
        label: title.to_owned(),
        detail: String::new(),
        icon: "symbol-event",
        marks,
        path: PathBuf::new(),
        pos: None,
        action: Some(name),
    }
}

fn file_entry(path: PathBuf, rel: String, indices: &[u32], root: &std::path::Path) -> Entry {
    let rel = if rel.is_empty() { path.strip_prefix(root).unwrap_or(&path).display().to_string() } else { rel };
    let label = path.file_name().map_or_else(|| rel.clone(), |n| n.to_string_lossy().into_owned());
    let skip = rel.chars().count() - label.chars().count();
    let in_name: Vec<u32> = indices.iter().filter(|&&i| i as usize >= skip).map(|&i| i - skip as u32).collect();
    Entry {
        marks: marks_of(&label, &in_name),
        icon: crate::icons::file_icon_name(&label),
        label,
        detail: rel,
        path,
        pos: None,
        action: None,
    }
}

impl Render for Everywhere {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.open {
            return div().into_any_element();
        }
        if std::mem::take(&mut self.focus_pending) {
            self.input.update(cx, |i, cx| i.focus(window, cx));
        }
        let p = *theme::palette(cx);
        let tabs = TABS.iter().map(|&(tab, label)| {
            div()
                .id(label)
                .h(px(26.))
                .px_2()
                .flex()
                .items_center()
                .rounded(metrics::CONTROL_RADIUS)
                .cursor_pointer()
                .when(tab == self.tab, |d| d.bg(p.selected))
                .when(tab != self.tab, |d| d.hover(|d| d.bg(p.hover)))
                .child(label)
                .on_click(cx.listener(move |this, _, window, cx| this.set_tab(tab, window, cx)))
        });
        let height = (self.rows.len() as f32 * f32::from(metrics::ROW)).min(480.);
        let list = uniform_list(
            "everywhere-rows",
            self.rows.len(),
            cx.processor(move |this, range: Range<usize>, _, cx| {
                let p = *theme::palette(cx);
                range
                    .filter_map(|i| this.rows.get(i).copied().map(|row| (i, row)))
                    .map(|(i, row)| match row {
                        Row::Head(sec) => div()
                            .id(("head", i))
                            .w_full()
                            .h(metrics::ROW)
                            .px_2()
                            .flex()
                            .items_center()
                            .text_size(metrics::FS_SMALL)
                            .text_color(p.fg_secondary)
                            .child(sec.title())
                            .into_any_element(),
                        Row::More(_) => div()
                            .id(("more", i))
                            .w_full()
                            .h(metrics::ROW)
                            .px_2()
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .text_color(p.fg_secondary)
                            .when(i == this.selected, |d| d.bg(p.selected))
                            .child("More\u{2026}")
                            .on_click(cx.listener(move |this, _, window, cx| this.choose(i, window, cx)))
                            .into_any_element(),
                        Row::Entry(sec, n) => {
                            let e = &this.sections[sec.index()].entries[n];
                            let marks = e.marks.iter().map(|r| {
                                (
                                    r.clone(),
                                    HighlightStyle { font_weight: Some(FontWeight::BOLD), ..Default::default() },
                                )
                            });
                            div()
                                .id(("entry", i))
                                .w_full()
                                .px_2()
                                .h(metrics::ROW)
                                .rounded(metrics::CONTROL_RADIUS)
                                .flex()
                                .flex_row()
                                .gap_2()
                                .items_center()
                                .cursor_pointer()
                                .overflow_hidden()
                                .when(i == this.selected, |d| d.bg(p.selected))
                                .when(i != this.selected, |d| d.hover(|d| d.bg(p.hover)))
                                .child(crate::icons::icon(e.icon, metrics::ICON, cx))
                                .child(StyledText::new(e.label.clone()).with_highlights(marks))
                                .child(
                                    div()
                                        .text_size(metrics::FS_SMALL)
                                        .text_color(p.fg_secondary)
                                        .child(e.detail.clone()),
                                )
                                .on_click(cx.listener(move |this, _, window, cx| this.choose(i, window, cx)))
                                .into_any_element()
                        }
                    })
                    .collect()
            }),
        )
        .track_scroll(&self.scroll)
        .h(px(height));
        div()
            .key_context("QuickOpen")
            .on_action(cx.listener(|this, _: &QuickUp, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &QuickDown, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &QuickClose, window, cx| this.close(window, cx)))
            .absolute()
            .top(px(50.))
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .child(
                div()
                    .occlude()
                    .on_mouse_down_out(cx.listener(|this, _, window, cx| this.close(window, cx)))
                    .w(px(680.))
                    .max_h(px(600.))
                    .flex()
                    .flex_col()
                    .rounded(metrics::POPUP_RADIUS)
                    .border_1()
                    .border_color(p.border_popup)
                    .bg(p.popup)
                    .text_color(p.fg)
                    .shadow_lg()
                    .child(div().h(px(44.)).px_2().flex().flex_row().gap_1().items_center().children(tabs))
                    .child(div().h(px(30.)).px_2().child(Input::new(&self.input)))
                    .child(list),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{DoubleShift, Tab, match_text, split_command};
    use std::time::{Duration, Instant};

    #[test]
    fn commands_pick_a_tab() {
        assert_eq!(split_command("/files main"), Some((Tab::Files, "main")));
        assert_eq!(split_command("/Actions "), Some((Tab::Actions, "")));
        assert_eq!(split_command("/nothing x"), None);
        assert_eq!(split_command("files x"), None);
    }

    #[test]
    fn matching_prefers_substring_then_humps() {
        let (exact, _) = match_text("Save", "save").unwrap();
        let (inner, _) = match_text("Save All", "all").unwrap();
        assert!(exact > inner);
        assert_eq!(match_text("Save All", "sa").unwrap().1, vec![0, 1]);
        assert_eq!(match_text("GoToLine", "gtl").unwrap().1, vec![0, 2, 4]);
        assert!(match_text("Save", "xyz").is_none());
        assert_eq!(match_text("Go to Line", "go line").unwrap().1, vec![0, 1, 6, 7, 8, 9]);
    }

    #[test]
    fn two_shifts_fire_unless_a_key_came_between() {
        let t = Instant::now();
        let at = |ms| t + Duration::from_millis(ms);
        let mut d = DoubleShift::default();
        assert!(!d.modifiers(true, false, at(0)));
        assert!(!d.modifiers(false, false, at(50)));
        assert!(d.modifiers(true, false, at(100)));
        assert!(!d.modifiers(false, false, at(150)));
        assert!(!d.modifiers(true, false, at(200)));
        d.key();
        assert!(!d.modifiers(false, false, at(210)));
        assert!(!d.modifiers(true, false, at(220)));
        assert!(!d.modifiers(false, false, at(230)));
        assert!(!d.modifiers(true, false, at(800)));
    }
}
