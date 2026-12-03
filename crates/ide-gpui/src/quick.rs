//! Quick open: files, symbols, go to line and short pick lists in one popup.

use crate::backend::{Backend, BackendEvent};
use crate::lsp::Intel;
use crate::theme::{self, metrics};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_core::{IdeEvent, Pos};
use ide_host::ops;
use ide_index::SymbolFilter;
use std::path::PathBuf;

actions!(quick, [OpenFile, OpenSymbol, OpenClass, GoToLine, QuickUp, QuickDown, QuickClose]);

const LIMIT: u32 = 50;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mode {
    Files,
    Symbols,
    Classes,
    Line,
    List,
    Structure,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub label: String,
    pub detail: String,
    pub path: PathBuf,
    pub pos: Option<Pos>,
    /// An item that moves these locations to the Find window instead of opening one: title and places.
    pub find: Option<(String, Vec<(PathBuf, ide_core::Range)>)>,
}

/// `name:12` is the file `name` at line 12.
pub fn split_line(query: &str) -> (&str, Option<u32>) {
    match query.rsplit_once(':') {
        Some((name, line)) if !line.is_empty() => match line.parse::<u32>() {
            Ok(n) => (name, Some(n.saturating_sub(1))),
            Err(_) => (query, None),
        },
        _ => (query, None),
    }
}

pub struct QuickOpen {
    input: Entity<InputState>,
    mode: Mode,
    title: String,
    open: bool,
    items: Vec<Item>,
    icons: Vec<&'static str>,
    /// The symbols of the file Structure filters.
    all: Vec<(Item, &'static str)>,
    selected: usize,
    active: Option<PathBuf>,
    generation: u64,
    task: Option<Task<()>>,
    restore: Option<FocusHandle>,
    focus_pending: bool,
    intel: Entity<Intel>,
    backend: Backend,
    _subscriptions: Vec<Subscription>,
}

impl QuickOpen {
    pub fn new(backend: Backend, intel: Entity<Intel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx));
        let subscription = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::Change => this.refresh(window, cx),
            InputEvent::PressEnter { .. } => this.choose(this.selected, window, cx),
            _ => {}
        });
        // A query asked while the index was still filling came back empty: ask again when it is done.
        let indexed = cx.subscribe_in(&backend.events.clone(), window, |this, _, event: &BackendEvent, window, cx| {
            if let BackendEvent::Ide(IdeEvent::IndexState { indexing: false, .. }) = event
                && this.open
                && matches!(this.mode, Mode::Files | Mode::Symbols | Mode::Classes)
            {
                this.refresh(window, cx);
            }
        });
        Self {
            input,
            mode: Mode::Files,
            title: String::new(),
            open: false,
            items: Vec::new(),
            icons: Vec::new(),
            all: Vec::new(),
            selected: 0,
            active: None,
            generation: 0,
            task: None,
            restore: None,
            focus_pending: false,
            intel,
            backend,
            _subscriptions: vec![subscription, indexed],
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn items(&self) -> &[Item] {
        &self.items
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn input(&self) -> &Entity<InputState> {
        &self.input
    }

    /// Opens the popup; `active` is the file Go to line applies to.
    pub fn show(&mut self, mode: Mode, active: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        self.restore = window.focused(cx).filter(|_| !self.open);
        self.title = match mode {
            Mode::Files => "Go to file (name:line)",
            Mode::Symbols => "Go to symbol",
            Mode::Classes => "Go to class",
            Mode::Line => "Go to line (line or line:column)",
            Mode::List => "",
            Mode::Structure => "File structure",
        }
        .into();
        self.mode = mode;
        self.active = active;
        self.open = true;
        self.focus_pending = true;
        self.input.update(cx, |i, cx| i.set_value("", window, cx));
        self.refresh(window, cx);
    }

    /// A fixed list to choose from.
    pub fn pick(&mut self, title: String, items: Vec<Item>, window: &mut Window, cx: &mut Context<Self>) {
        self.show(Mode::List, None, window, cx);
        self.title = title;
        self.items = items;
        cx.notify();
    }

    /// The symbols of a file in one filtered list; a choice jumps to the symbol.
    pub fn structure(&mut self, symbols: Vec<(Item, &'static str)>, window: &mut Window, cx: &mut Context<Self>) {
        self.all = symbols;
        self.show(Mode::Structure, None, window, cx);
    }

    pub fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = false;
        self.task = None;
        if let Some(handle) = self.restore.take() {
            window.focus(&handle, cx);
        }
        cx.notify();
    }

    pub fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.generation += 1;
        self.selected = 0;
        let query = self.input.read(cx).value().to_string();
        if self.mode == Mode::Structure {
            let q = query.to_lowercase();
            (self.items, self.icons) =
                self.all.iter().filter(|(i, _)| i.label.to_lowercase().contains(&q)).cloned().unzip();
            return cx.notify();
        }
        self.icons.clear();
        let generation = self.generation;
        let backend = self.backend.clone();
        let (root, call) = match self.mode {
            Mode::Files => {
                let (name, line) = split_line(&query);
                let (name, pos) = (name.to_owned(), line.map(|l| Pos::new(l, 0)));
                let call = backend.call(cx, move |host, w| async move {
                    let root = host.project(&w)?.root.clone();
                    let found = if name.is_empty() {
                        let recent = ops::nav::recent_files(&host, &w)?;
                        recent.into_iter().take(LIMIT as usize).map(|p| (p.to_path_buf(), String::new())).collect()
                    } else {
                        let found = ops::nav::find_files(&host, &w, name, LIMIT).await?;
                        found.into_iter().map(|m| (m.path.to_path_buf(), m.rel_path)).collect::<Vec<_>>()
                    };
                    Ok(found
                        .into_iter()
                        .map(|(path, rel)| {
                            let rel = if rel.is_empty() {
                                path.strip_prefix(&root).unwrap_or(&path).display().to_string()
                            } else {
                                rel
                            };
                            let label =
                                path.file_name().map_or_else(|| rel.clone(), |n| n.to_string_lossy().into_owned());
                            Item { label, detail: rel, path, pos, find: None }
                        })
                        .collect::<Vec<_>>())
                });
                (true, Some(call))
            }
            Mode::Symbols | Mode::Classes if !query.is_empty() => {
                let filter = if self.mode == Mode::Classes { SymbolFilter::Types } else { SymbolFilter::All };
                let call = backend.call(cx, move |host, w| async move {
                    let found = ops::nav::find_symbols(&host, &w, query, filter, LIMIT).await?;
                    Ok(found
                        .into_iter()
                        .map(|m| Item {
                            label: m.name,
                            detail: format!("{} {}", m.container.unwrap_or_default(), m.rel_path).trim().to_owned(),
                            path: m.path.to_path_buf(),
                            pos: Some(m.range.start),
                            find: None,
                        })
                        .collect::<Vec<_>>())
                });
                (true, Some(call))
            }
            _ => (false, None),
        };
        if !root {
            self.items.clear();
        }
        self.task = call.map(|call| {
            cx.spawn_in(window, async move |this, cx| {
                let items = call.await.unwrap_or_default();
                this.update(cx, |this, cx| {
                    if this.generation == generation {
                        this.items = items;
                        cx.notify();
                    }
                })
                .ok();
            })
        });
        cx.notify();
    }

    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        let n = self.items.len() as isize;
        if n > 0 {
            self.selected = (self.selected as isize + delta).rem_euclid(n) as usize;
            cx.notify();
        }
    }

    pub fn choose(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let target = if self.mode == Mode::Line {
            let text = self.input.read(cx).value().to_string();
            let (line, col) = text.split_once(':').unwrap_or((&text, "1"));
            let (line, col) = (line.trim().parse::<u32>().ok(), col.trim().parse::<u32>().unwrap_or(1));
            self.active
                .clone()
                .zip(line)
                .map(|(path, line)| (path, Some(Pos::new(line.saturating_sub(1), col.saturating_sub(1)))))
        } else {
            self.items.get(index).map(|i| (i.path.clone(), i.pos))
        };
        let Some((path, pos)) = target else { return };
        let find = self.items.get(index).and_then(|i| i.find.clone()).filter(|_| self.mode != Mode::Line);
        self.close(window, cx);
        if let Some((title, places)) = find {
            return self.intel.update(cx, |i, cx| i.references(title, places, cx));
        }
        self.intel.update(cx, |i, cx| i.open(path, pos, cx));
    }
}

impl Render for QuickOpen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.open {
            return div().into_any_element();
        }
        if std::mem::take(&mut self.focus_pending) {
            self.input.update(cx, |i, cx| i.focus(window, cx));
        }
        let p = *theme::palette(cx);
        let rows = self.items.iter().enumerate().take(12).map(|(i, item)| {
            div()
                .id(("quick", i))
                .px_2()
                .h(metrics::ROW)
                .rounded(metrics::CONTROL_RADIUS)
                .flex()
                .flex_row()
                .gap_2()
                .items_center()
                .cursor_pointer()
                .overflow_hidden()
                .when(i == self.selected, |d| d.bg(p.selected))
                .when(i != self.selected, |d| d.hover(|d| d.bg(p.hover)))
                .children(self.icons.get(i).map(|name| crate::icons::icon(name, metrics::ICON, cx)))
                .child(item.label.clone())
                .child(div().text_size(metrics::FS_SMALL).text_color(p.fg_secondary).child(item.detail.clone()))
                .on_click(cx.listener(move |this, _, window, cx| this.choose(i, window, cx)))
        });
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
                    .w(px(560.))
                    .p_2()
                    .gap_1()
                    .flex()
                    .flex_col()
                    .rounded(metrics::POPUP_RADIUS)
                    .border_1()
                    .border_color(p.border_popup)
                    .bg(p.popup)
                    .text_color(p.fg)
                    .shadow_lg()
                    .child(div().text_size(metrics::FS_SMALL).text_color(p.fg_secondary).child(self.title.clone()))
                    .child(Input::new(&self.input))
                    .children(rows),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::split_line;

    #[test]
    fn a_line_follows_the_name() {
        assert_eq!(split_line("main.rs:12"), ("main.rs", Some(11)));
        assert_eq!(split_line("main.rs"), ("main.rs", None));
        assert_eq!(split_line("main.rs:"), ("main.rs:", None));
        assert_eq!(split_line("a:b"), ("a:b", None));
        assert_eq!(split_line(":3"), ("", Some(2)));
    }
}
