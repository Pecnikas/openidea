//! The problems tool window: diagnostics of every file, grouped by file.

use crate::lsp::{Intel, IntelEvent};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_core::{Pos, Severity};
use std::path::PathBuf;

/// Rows drawn; the rest is counted in the header.
const MAX_ROWS: usize = 500;

pub struct ProblemsPanel {
    intel: Entity<Intel>,
    _subscription: Subscription,
}

impl ProblemsPanel {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let intel = Intel::get(cx);
        let subscription = cx.subscribe(&intel, |_, _, event: &IntelEvent, cx| {
            if matches!(event, IntelEvent::Diagnostics(_)) {
                cx.notify();
            }
        });
        Self { intel, _subscription: subscription }
    }
}

fn mark(severity: Severity) -> &'static str {
    match severity {
        Severity::Error => "E",
        Severity::Warning => "W",
        Severity::Info => "I",
        Severity::Hint => "H",
    }
}

impl Render for ProblemsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (files, (errors, warnings)) = {
            let intel = self.intel.read(cx);
            (intel.files(), intel.counts())
        };
        let mut rows = Vec::new();
        let mut drawn = 0;
        for (n, (path, items)) in files.into_iter().enumerate() {
            if drawn >= MAX_ROWS {
                break;
            }
            let name = path.display().to_string();
            rows.push(
                div()
                    .id(("file", n))
                    .px_2()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(format!("{name} ({})", items.len()))
                    .into_any_element(),
            );
            for (i, d) in items.into_iter().enumerate().take(MAX_ROWS - drawn) {
                drawn += 1;
                let colour = match d.severity {
                    Severity::Error => theme.danger,
                    Severity::Warning => theme.warning,
                    _ => theme.muted_foreground,
                };
                let (intel, target, pos): (_, PathBuf, Pos) = (self.intel.clone(), path.clone(), d.range.start);
                rows.push(
                    div()
                        .id(("problem", n * 100_000 + i))
                        .pl_6()
                        .pr_2()
                        .flex()
                        .flex_row()
                        .gap_2()
                        .cursor_pointer()
                        .hover(|s| s.bg(theme.list_hover))
                        .child(div().text_color(colour).child(mark(d.severity)))
                        .child(div().flex_1().truncate().child(d.message.lines().next().unwrap_or_default().to_owned()))
                        .child(div().text_color(theme.muted_foreground).child(format!(
                            "{}:{}",
                            pos.line + 1,
                            pos.col + 1
                        )))
                        .on_click(move |_, _, cx| intel.update(cx, |i, cx| i.open(target.clone(), Some(pos), cx)))
                        .into_any_element(),
                );
            }
        }
        div()
            .id("problems")
            .size_full()
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .child(
                div()
                    .px_2()
                    .py_1()
                    .text_color(theme.muted_foreground)
                    .child(format!("{errors} errors, {warnings} warnings")),
            )
            .when(rows.is_empty(), |d| d.child(div().px_2().child("No problems")))
            .children(rows)
    }
}
