//! Quick documentation (F1, ctrl-J): the hover answer in a window of its own. The first press shows it above the caret and it
//! closes when the caret moves or on Escape; a second press pins it, and a pinned window stays while the caret moves and the
//! text is edited until its close button is pressed (the web moves it to the Documentation tool window the same way).

use crate::editor::DocView;
use crate::lsp::Provider;
use crate::theme;
use gpui_kit::component::input::EditorState;
use gpui_kit::component::text::TextView;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::rc::Rc;

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Prose(String),
    Code(String),
}

/// The markdown split at its fenced code blocks: the signature is drawn as code text of our own, not by the markdown view.
pub fn blocks(markdown: &str) -> Vec<Block> {
    let mut out = Vec::new();
    let (mut text, mut fenced) = (String::new(), false);
    let mut flush = |text: &mut String, fenced: bool| {
        let body = text.trim_matches('\n');
        if !body.trim().is_empty() {
            out.push(if fenced { Block::Code(body.to_owned()) } else { Block::Prose(body.to_owned()) });
        }
        text.clear();
    };
    for line in markdown.lines() {
        if line.trim_start().starts_with("```") {
            flush(&mut text, fenced);
            fenced = !fenced;
        } else {
            text.push_str(line);
            text.push('\n');
        }
    }
    flush(&mut text, fenced);
    out
}

struct Shown {
    blocks: Vec<Block>,
    pinned: bool,
    at: (usize, usize),
}

#[derive(Default)]
pub struct QuickDoc {
    shown: Option<Shown>,
    task: Option<Task<()>>,
}

impl QuickDoc {
    /// Whether the window is open and pinned, and its text.
    pub fn text(&self) -> Option<(bool, String)> {
        let s = self.shown.as_ref()?;
        let text = s.blocks.iter().map(|b| match b {
            Block::Prose(t) | Block::Code(t) => t.as_str(),
        });
        Some((s.pinned, text.collect::<Vec<_>>().join("\n")))
    }

    pub fn is_pinned(&self) -> bool {
        self.shown.as_ref().is_some_and(|s| s.pinned)
    }

    pub fn close(&mut self) -> bool {
        self.task = None;
        self.shown.take().is_some()
    }

    /// Escape and caret moves close the window unless it is pinned.
    pub fn close_unpinned(&mut self) -> bool {
        !self.is_pinned() && self.close()
    }

    /// Called from the render with the caret and the text length: an unpinned window does not outlive a move.
    pub fn tick(&mut self, at: (usize, usize)) {
        if self.shown.as_ref().is_some_and(|s| !s.pinned && s.at != at) {
            self.shown = None;
        }
    }

    pub fn toggle_pin(&mut self) {
        if let Some(s) = &mut self.shown {
            s.pinned = !s.pinned;
        }
    }

    /// F1 on an open unpinned window pins it; false when there is none to pin.
    pub fn pin_open(&mut self) -> bool {
        match &mut self.shown {
            Some(s) if !s.pinned => {
                s.pinned = true;
                true
            }
            _ => false,
        }
    }

    /// F1: asks for the documentation at the caret. Runs outside the view's own update, the provider reads the view.
    pub fn open(
        view: Entity<DocView>,
        provider: &Rc<Provider>,
        state: &Entity<EditorState>,
        window: &mut Window,
        cx: &mut App,
    ) {
        use gpui_kit::component::input::HoverProvider as _;
        let (text, cursor) = {
            let s = state.read(cx);
            (s.text().clone(), s.cursor())
        };
        let at = (text.len(), cursor);
        let task = provider.hover(&text, cursor, window, cx);
        let state = state.clone();
        let weak = view.downgrade();
        let task = cx.spawn(async move |cx| {
            let answer = task.await.ok().flatten();
            let _ = weak.update(cx, |this, cx| {
                let now = state.read(cx);
                if (now.text().len(), now.cursor()) != at {
                    return;
                }
                let pinned = this.quick.is_pinned();
                this.quick.shown = Some(Shown { blocks: answer.map_or_else(Vec::new, contents), pinned, at });
                cx.notify();
            });
        });
        view.update(cx, |this, _| this.quick.task = Some(task));
    }

    pub fn view(&self, state: &Entity<EditorState>, cx: &mut Context<DocView>) -> Option<AnyElement> {
        let shown = self.shown.as_ref()?;
        let p = theme::palette(cx);
        let blocks = if shown.blocks.is_empty() {
            vec![Block::Prose("No documentation found".into())]
        } else {
            shown.blocks.clone()
        };
        let button = |id: &'static str, icon: &'static str, on: bool| {
            div()
                .id(id)
                .size(px(20.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(theme::metrics::CONTROL_RADIUS)
                .when(on, |d| d.bg(p.tab_selected))
                .hover(|d| d.bg(p.toolbar_hover))
                .child(crate::icons::icon(icon, px(12.), cx))
        };
        let panel = div()
            .id("quick-doc")
            .relative()
            .w(px(480.))
            .max_h(px(320.))
            .overflow_y_scroll()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(p.border_popup)
            .bg(p.popup)
            .text_color(p.fg)
            .text_size(px(13.))
            .occlude()
            .child(
                div()
                    .absolute()
                    .top_1()
                    .right_1()
                    .flex()
                    .gap_1()
                    .child(button("quick-doc-pin", "pin", shown.pinned).on_click(cx.listener(|this, _, _, cx| {
                        this.quick.toggle_pin();
                        cx.notify();
                    })))
                    .child(button("quick-doc-close", "close", false).on_click(cx.listener(|this, _, _, cx| {
                        this.quick.close();
                        cx.notify();
                    }))),
            )
            .children(blocks.into_iter().enumerate().map(|(i, b)| {
                match b {
                    Block::Code(t) => div()
                        .pr_12()
                        .pb_1()
                        .font_family(theme::CODE_FONT)
                        .text_size(px(12.))
                        .whitespace_nowrap()
                        .children(t.lines().map(|l| div().child(l.to_owned())).collect::<Vec<_>>())
                        .into_any_element(),
                    Block::Prose(t) => div()
                        .pb_1()
                        .child(TextView::markdown(("quick-doc-text", i), t).selectable(true))
                        .into_any_element(),
                }
            }));
        if shown.pinned {
            return Some(div().absolute().top_2().right_2().child(panel).into_any_element());
        }
        let caret = state.read(cx).range_to_bounds(&(shown.at.1..shown.at.1))?;
        Some(
            deferred(
                anchored()
                    .position(point(caret.origin.x, caret.origin.y + caret.size.height + px(4.)))
                    .anchor(Anchor::TopLeft)
                    .snap_to_window_with_margin(px(8.))
                    .child(panel),
            )
            .into_any_element(),
        )
    }
}

fn contents(hover: lsp_types::Hover) -> Vec<Block> {
    use lsp_types::{HoverContents, MarkedString, MarkupKind};
    let marked = |m: MarkedString| match m {
        MarkedString::String(s) => s,
        MarkedString::LanguageString(l) => format!("```\n{}\n```", l.value),
    };
    match hover.contents {
        HoverContents::Markup(m) if m.kind == MarkupKind::PlainText => vec![Block::Code(m.value)],
        HoverContents::Markup(m) => blocks(&m.value),
        HoverContents::Scalar(m) => blocks(&marked(m)),
        HoverContents::Array(ms) => blocks(&ms.into_iter().map(marked).collect::<Vec<_>>().join("\n\n")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn the_signature_of_a_rust_analyzer_answer_is_a_code_block() {
        let answer = "\n```rust\ndemo\n```\n\n```rust\nfn score(\n    base: i32\n) -> f64\n```\n\n---\n\nComputes a score.\n\nSecond.";
        assert_eq!(
            blocks(answer),
            [
                Block::Code("demo".into()),
                Block::Code("fn score(\n    base: i32\n) -> f64".into()),
                Block::Prose("---\n\nComputes a score.\n\nSecond.".into()),
            ]
        );
    }

    #[test]
    fn an_unclosed_fence_keeps_its_text() {
        assert_eq!(blocks("text\n```rust\nfn a()"), [Block::Prose("text".into()), Block::Code("fn a()".into())]);
    }
}
