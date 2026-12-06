//! The find bar over a [`TermView`]: query, previous and next, the match counter, Escape to close.

use crate::icons;
use crate::quick::QuickClose;
use crate::term::TermView;
use crate::theme::{self, metrics};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::*;

pub struct Closed;

pub struct FindBar {
    input: Entity<InputState>,
    view: Entity<TermView>,
    status: (usize, usize),
    /// The query the last search used: a change event that leaves it alone does not restart the search.
    searched: String,
    _sub: Subscription,
}

impl EventEmitter<Closed> for FindBar {}

impl FindBar {
    pub fn new(view: Entity<TermView>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Find"));
        let sub = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, _, cx| match event {
            InputEvent::Change => {
                let query = this.query(cx);
                if query == this.searched {
                    return;
                }
                this.view.update(cx, |v, cx| {
                    v.unselect();
                    v.find(&query, true, cx);
                });
                this.searched = query;
                this.refresh(cx);
            }
            InputEvent::PressEnter { shift, .. } => this.step(!*shift, cx),
            _ => {}
        });
        input.update(cx, |i, cx| i.focus(window, cx));
        Self { input, view, status: (0, 0), searched: String::new(), _sub: sub }
    }

    pub fn view(&self) -> &Entity<TermView> {
        &self.view
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |i, cx| i.focus(window, cx));
    }

    /// The match counter: the number of the selected match (0 when none) and the number of matches.
    pub fn status(&self) -> (usize, usize) {
        self.status
    }

    fn query(&self, cx: &App) -> String {
        self.input.read(cx).value().to_string()
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let query = self.query(cx);
        self.status = self.view.read(cx).find_status(&query);
        cx.notify();
    }

    pub fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let query = self.query(cx);
        self.view.update(cx, |v, cx| v.find(&query, forward, cx));
        self.refresh(cx);
    }

    fn button(&self, id: &'static str, icon: &'static str, tip: &'static str, cx: &App) -> Stateful<Div> {
        let p = theme::palette(cx);
        div()
            .id(id)
            .debug_selector(|| id.to_string())
            .size(px(22.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(metrics::CONTROL_RADIUS)
            .cursor_pointer()
            .hover(|d| d.bg(p.toolbar_hover))
            .child(icons::icon(icon, metrics::ICON, cx))
            .tooltip(theme::tooltip(tip.to_owned()))
    }
}

impl Render for FindBar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (border, muted) = (theme.border, theme.muted_foreground);
        let (at, total) = self.status;
        let empty = self.query(cx).is_empty();
        let label = if empty {
            String::new()
        } else if total == 0 {
            "No matches".to_owned()
        } else {
            format!("{at}/{total}")
        };
        div()
            .key_context("FindBar")
            .on_action(cx.listener(|this, _: &QuickClose, window, cx| {
                let focus = this.view.read(cx).focus_handle(cx);
                window.focus(&focus, cx);
                cx.emit(Closed);
            }))
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .p_1()
            .border_b_1()
            .border_color(border)
            .child(div().flex_1().child(Input::new(&self.input)))
            .child(div().debug_selector(|| "find-count".into()).text_color(muted).child(label))
            .child(
                self.button("find-prev", "arrow-up", "Previous Match", cx)
                    .on_click(cx.listener(|this, _, _, cx| this.step(false, cx))),
            )
            .child(
                self.button("find-next", "arrow-down", "Next Match", cx)
                    .on_click(cx.listener(|this, _, _, cx| this.step(true, cx))),
            )
            .child(
                self.button("find-close", "close", "Close", cx)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(Closed))),
            )
    }
}
