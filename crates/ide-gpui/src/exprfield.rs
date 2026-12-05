//! A debugger expression field: an input with the adapter's completions (120 ms after typing, as the web `ExpressionCompletion`)
//! and the history of what was typed. Enter submits, cmd-shift-Enter asks for a watch; with the list open Enter and Tab insert.

use crate::dbgdata;
use crate::debug::Debugger;
use crate::icons;
use crate::theme;
use gpui_kit::component::input::{Input, InputEvent, InputState, Position};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_dap::DebugCompletion;
use std::time::Duration;

actions!(exprfield, [ExprUp, ExprDown, ExprAccept, ExprClose, ExprWatch]);

const DELAY: Duration = Duration::from_millis(120);
const HISTORY_SHOWN: usize = 20;

pub fn bind_keys(cx: &mut App) {
    let field = Some("ExprField > Input");
    cx.bind_keys([
        KeyBinding::new("up", ExprUp, field),
        KeyBinding::new("down", ExprDown, field),
        KeyBinding::new("tab", ExprAccept, field),
        KeyBinding::new("escape", ExprClose, field),
        KeyBinding::new("cmd-shift-enter", ExprWatch, field),
        KeyBinding::new("ctrl-space", ExprAccept, field),
    ]);
}

pub enum ExprEvent {
    Submit(String),
    Watch(String),
}

impl EventEmitter<ExprEvent> for ExprField {}

pub struct ExprField {
    input: Entity<InputState>,
    debugger: Entity<Debugger>,
    console: bool,
    watch: bool,
    asked: Vec<DebugCompletion>,
    shown: Vec<DebugCompletion>,
    index: usize,
    seq: u64,
    task: Option<Task<()>>,
    history: bool,
    recall: Option<usize>,
    _sub: Subscription,
}

impl ExprField {
    pub fn new(
        placeholder: &'static str,
        console: bool,
        watch: bool,
        debugger: Entity<Debugger>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let sub = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::Change => this.typed(cx),
            InputEvent::PressEnter { .. } => {
                if this.shown.is_empty() {
                    this.submit(false, window, cx);
                } else {
                    this.accept(window, cx);
                }
            }
            _ => {}
        });
        Self {
            input,
            debugger,
            console,
            watch,
            asked: Vec::new(),
            shown: Vec::new(),
            index: 0,
            seq: 0,
            task: None,
            history: false,
            recall: None,
            _sub: sub,
        }
    }

    pub fn input(&self) -> &Entity<InputState> {
        &self.input
    }

    pub fn text(&self, cx: &App) -> String {
        self.input.read(cx).value().to_string()
    }

    pub fn set_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.close();
        self.input.update(cx, |s, cx| {
            s.set_value(text, window, cx);
            s.set_cursor_position(Position { line: 0, character: text.encode_utf16().count() as u32 }, window, cx);
        });
    }

    /// The completions on offer.
    pub fn completions(&self) -> Vec<String> {
        self.shown.iter().map(|i| i.label.clone()).collect()
    }

    fn close(&mut self) {
        self.seq += 1;
        self.task = None;
        self.asked.clear();
        self.shown.clear();
    }

    fn typed(&mut self, cx: &mut Context<Self>) {
        self.history = false;
        let (text, caret) = self.state(cx);
        let recalled = self.recall.and_then(|i| self.debugger.read(cx).history(true).get(i));
        if recalled.is_none_or(|r| *r != text) && !(self.recall.is_none() && text.is_empty()) {
            self.recall = None;
        }
        if !self.asked.is_empty() {
            self.shown = dbgdata::matching(&self.asked, dbgdata::prefix(&text, caret));
            self.index = 0;
            if self.shown.is_empty() {
                self.asked.clear();
            }
        }
        self.seq += 1;
        let seq = self.seq;
        self.task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DELAY).await;
            let Ok(Some(task)) = this.update(cx, |this, cx| {
                let (text, caret) = this.state(cx);
                let wanted = !dbgdata::prefix(&text, caret).is_empty() || text[..caret].ends_with('.');
                (this.seq == seq && wanted)
                    .then(|| this.debugger.update(cx, |d, cx| d.complete(text, caret, cx)))
                    .flatten()
            }) else {
                return;
            };
            let items = task.await;
            this.update(cx, |this, cx| {
                if this.seq == seq {
                    let (text, caret) = this.state(cx);
                    this.shown = dbgdata::matching(&items, dbgdata::prefix(&text, caret));
                    this.asked = items;
                    this.index = 0;
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    fn state(&self, cx: &App) -> (String, usize) {
        let s = self.input.read(cx);
        let text = s.value().to_string();
        let caret = s.cursor().min(text.len());
        (text, caret)
    }

    fn accept(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.shown.get(self.index).cloned() else { return };
        let (text, caret) = self.state(cx);
        let (next, at) = dbgdata::apply(&text, caret, &item);
        self.close();
        self.input.update(cx, |s, cx| {
            s.set_value(next.as_str(), window, cx);
            s.set_cursor_position(
                Position { line: 0, character: next[..at].encode_utf16().count() as u32 },
                window,
                cx,
            );
        });
        cx.notify();
    }

    fn submit(&mut self, watch: bool, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.text(cx).trim().to_owned();
        if text.is_empty() {
            return;
        }
        self.debugger.update(cx, |d, _| d.remember(self.console, &text));
        self.close();
        self.input.update(cx, |s, cx| s.set_value("", window, cx));
        cx.emit(if watch { ExprEvent::Watch(text) } else { ExprEvent::Submit(text) });
        cx.notify();
    }

    /// Up and Down in the console walk the typed expressions, newest first; past the newest the field is empty.
    fn recall(&mut self, older: bool, window: &mut Window, cx: &mut Context<Self>) {
        let list = self.debugger.read(cx).history(true).to_vec();
        let next = match (self.recall, older) {
            (None, true) => Some(0),
            (Some(i), true) => Some((i + 1).min(list.len().saturating_sub(1))),
            (Some(0), false) | (None, false) => None,
            (Some(i), false) => Some(i - 1),
        };
        if list.is_empty() || (next.is_none() && self.recall.is_none()) {
            return;
        }
        let text = next.map_or("", |i| list[i].as_str()).to_owned();
        self.set_text(&text, window, cx);
        self.recall = next;
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let n = self.shown.len() as isize;
        self.index = (self.index as isize + by).rem_euclid(n) as usize;
        cx.notify();
    }
}

impl Render for ExprField {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *theme::palette(cx);
        let button = |id: &'static str, icon: &'static str, tip: &'static str| {
            div()
                .id(id)
                .size(px(22.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.))
                .cursor_pointer()
                .hover(|d| d.bg(p.toolbar_hover))
                .tooltip(theme::tooltip(tip.to_owned()))
                .child(icons::icon(icon, px(16.), cx))
        };
        let rows = self.shown.iter().take(12).enumerate().map(|(i, item)| {
            div()
                .id(("expr-item", i))
                .px_2()
                .flex()
                .flex_row()
                .gap_2()
                .cursor_pointer()
                .when(i == self.index, |d| d.bg(p.selected))
                .child(div().flex_none().child(item.label.clone()))
                .children(item.detail.clone().map(|d| div().truncate().text_color(p.fg_muted).child(d)))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.index = i;
                    this.accept(window, cx);
                }))
        });
        let history: Vec<String> = if self.history {
            self.debugger.read(cx).history(self.console).iter().take(HISTORY_SHOWN).cloned().collect()
        } else {
            Vec::new()
        };
        let history_rows = history.into_iter().enumerate().map(|(i, text)| {
            let line = text.clone();
            div()
                .id(("expr-history", i))
                .px_2()
                .truncate()
                .cursor_pointer()
                .hover(|d| d.bg(p.hover))
                .child(line)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.history = false;
                    this.set_text(&text, window, cx);
                    cx.notify();
                }))
        });
        div()
            .key_context("ExprField")
            .on_action(cx.listener(
                |this, _: &ExprDown, window, cx| {
                    if !this.shown.is_empty() {
                        this.step(1, cx)
                    } else if this.console {
                        this.recall(false, window, cx)
                    } else {
                        cx.propagate()
                    }
                },
            ))
            .on_action(cx.listener(
                |this, _: &ExprUp, window, cx| {
                    if !this.shown.is_empty() {
                        this.step(-1, cx)
                    } else if this.console {
                        this.recall(true, window, cx)
                    } else {
                        cx.propagate()
                    }
                },
            ))
            .on_action(cx.listener(
                |this, _: &ExprAccept, window, cx| {
                    if this.shown.is_empty() { cx.propagate() } else { this.accept(window, cx) }
                },
            ))
            .on_action(cx.listener(|this, _: &ExprClose, _, cx| {
                if this.shown.is_empty() && !this.history {
                    cx.propagate()
                } else {
                    this.close();
                    this.history = false;
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &ExprWatch, window, cx| this.submit(true, window, cx)))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .child(div().flex_1().min_w_0().child(Input::new(&self.input)))
                    .when(self.watch, |d| {
                        d.child(
                            button("expr-watch", "plus", "Add to Watches")
                                .on_click(cx.listener(|this, _, window, cx| this.submit(true, window, cx))),
                        )
                    })
                    .child(button("expr-history-toggle", "chevron-down", "History").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.history = !this.history;
                            cx.notify();
                        },
                    ))),
            )
            .when(!self.shown.is_empty(), |d| {
                d.child(div().id("expr-popup").max_h(px(180.)).overflow_y_scroll().bg(p.popup).children(rows))
            })
            .when(self.history, |d| {
                d.child(
                    div()
                        .id("expr-history-list")
                        .max_h(px(180.))
                        .overflow_y_scroll()
                        .bg(p.popup)
                        .children(history_rows),
                )
            })
    }
}
