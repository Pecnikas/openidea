//! Modal questions and the one-line notice. Owned by the workspace but reachable from every view
//! through its entity, so a view never has to update the workspace while the workspace updates it.

use crate::theme::{self, metrics};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::*;

pub type Answer = Box<dyn FnOnce(Option<String>, &mut Window, &mut App)>;

pub struct Choice {
    pub label: &'static str,
    pub primary: bool,
    pub danger: bool,
    run: Option<Answer>,
}

impl Choice {
    pub fn new(label: &'static str, run: impl FnOnce(Option<String>, &mut Window, &mut App) + 'static) -> Self {
        Self { label, primary: false, danger: false, run: Some(Box::new(run)) }
    }

    pub fn cancel() -> Self {
        Self { label: "Cancel", primary: false, danger: false, run: None }
    }

    pub fn primary(mut self) -> Self {
        self.primary = true;
        self
    }

    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }
}

pub struct Prompt {
    pub title: String,
    pub body: String,
    /// A text field with this initial value, handed to the chosen answer.
    pub input: Option<String>,
    pub choices: Vec<Choice>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Info,
    Warning,
    Error,
}

pub struct Overlay {
    prompt: Option<Prompt>,
    input: Option<Entity<InputState>>,
    notice: Option<(Level, String)>,
    focus: FocusHandle,
    restore: Option<FocusHandle>,
}

impl Overlay {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self { prompt: None, input: None, notice: None, focus: cx.focus_handle(), restore: None }
    }

    pub fn ask(&mut self, prompt: Prompt, window: &mut Window, cx: &mut Context<Self>) {
        self.restore = window.focused(cx).filter(|f| *f != self.focus);
        self.input = prompt.input.as_ref().map(|initial| {
            let state = cx.new(|cx| InputState::new(window, cx).default_value(initial.clone()));
            cx.subscribe_in(&state, window, |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.choose_default(window, cx);
                }
            })
            .detach();
            state
        });
        match &self.input {
            Some(state) => state.update(cx, |state, cx| state.focus(window, cx)),
            None => window.focus(&self.focus, cx),
        }
        self.prompt = Some(prompt);
        cx.notify();
    }

    pub fn notify(&mut self, level: Level, text: impl Into<String>, cx: &mut Context<Self>) {
        self.notice = Some((level, text.into()));
        cx.notify();
    }

    pub fn notice(&self) -> Option<&(Level, String)> {
        self.notice.as_ref()
    }

    pub fn clear_notice(&mut self, cx: &mut Context<Self>) {
        self.notice = None;
        cx.notify();
    }

    pub fn title(&self) -> Option<&str> {
        self.prompt.as_ref().map(|p| p.title.as_str())
    }

    pub fn labels(&self) -> Vec<&'static str> {
        self.prompt.iter().flat_map(|p| p.choices.iter().map(|c| c.label)).collect()
    }

    pub fn input(&self) -> Option<&Entity<InputState>> {
        self.input.as_ref()
    }

    pub fn is_open(&self) -> bool {
        self.prompt.is_some()
    }

    fn choose_default(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let first = self.prompt.as_ref().and_then(|p| p.choices.iter().find(|c| c.primary)).map(|c| c.label);
        if let Some(label) = first {
            self.choose(label, window, cx);
        }
    }

    pub fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.prompt = None;
        self.input = None;
        if let Some(handle) = self.restore.take() {
            window.focus(&handle, cx);
        }
        cx.notify();
    }

    /// Picks the answer with this label; its action runs after the prompt is gone.
    pub fn choose(&mut self, label: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut prompt) = self.prompt.take() else { return };
        let text = self.input.take().map(|state| state.read(cx).value().to_string());
        if let Some(handle) = self.restore.take() {
            window.focus(&handle, cx);
        }
        cx.notify();
        let run = prompt.choices.iter_mut().find(|c| c.label == label).and_then(|c| c.run.take());
        if let Some(run) = run {
            window.defer(cx, move |window, cx| run(text, window, cx));
        }
    }
}

impl Render for Overlay {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(prompt) = &self.prompt else { return div().into_any_element() };
        let p = *theme::palette(cx);
        let buttons = prompt.choices.iter().enumerate().map(|(i, c)| {
            let label = c.label;
            let mut b = Button::new(("choice", i)).label(label);
            if c.primary {
                b = b.primary();
            }
            if c.danger {
                b = b.danger();
            }
            b.on_click(cx.listener(move |this, _, window, cx| this.choose(label, window, cx)))
        });
        div()
            .id("prompt-scrim")
            .absolute()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(p.scrim)
            .track_focus(&self.focus)
            .occlude()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    this.dismiss(window, cx);
                }
            }))
            .child(
                div()
                    .w(px(420.))
                    .p_4()
                    .gap_3()
                    .flex()
                    .flex_col()
                    .rounded(metrics::DIALOG_RADIUS)
                    .border_1()
                    .border_color(p.border_popup)
                    .bg(p.dialog)
                    .text_color(p.fg)
                    .shadow_lg()
                    .child(div().font_weight(FontWeight::SEMIBOLD).text_color(p.fg_strong).child(prompt.title.clone()))
                    .child(div().text_color(p.fg_secondary).child(prompt.body.clone()))
                    .children(self.input.as_ref().map(Input::new))
                    .child(div().flex().flex_row().justify_end().gap_2().children(buttons)),
            )
            .into_any_element()
    }
}
