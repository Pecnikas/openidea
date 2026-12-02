//! The problems tool window: diagnostics of every file, grouped by file.

use crate::backend::Backend;
use crate::lsp::{Intel, IntelEvent};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_core::{Diagnostic, Pos, Severity};
use std::path::{Path, PathBuf};

/// Rows drawn; the rest is counted in the header.
const MAX_ROWS: usize = 500;

pub struct ProblemsPanel {
    backend: Backend,
    intel: Entity<Intel>,
    _subscription: Subscription,
}

impl ProblemsPanel {
    pub fn new(backend: Backend, intel: Entity<Intel>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.subscribe(&intel, |_, _, event: &IntelEvent, cx| {
            if matches!(event, IntelEvent::Diagnostics(_)) {
                cx.notify();
            }
        });
        Self { backend, intel, _subscription: subscription }
    }
}

/// Hints (a language server's "expected due to this") belong to the problem next to them; they are
/// notes under it, not problems of their own. A file with nothing but hints lists them as they are.
pub fn group(mut items: Vec<Diagnostic>) -> Vec<(Diagnostic, Vec<Diagnostic>)> {
    items.sort_by_key(|d| (d.range.start.line, d.range.start.col));
    let (hints, primary): (Vec<_>, Vec<_>) = items.into_iter().partition(|d| d.severity == Severity::Hint);
    if primary.is_empty() {
        return hints.into_iter().map(|h| (h, Vec::new())).collect();
    }
    let mut groups: Vec<(Diagnostic, Vec<Diagnostic>)> = primary.into_iter().map(|d| (d, Vec::new())).collect();
    for hint in hints {
        let line = hint.range.start.line as i64;
        let nearest = groups
            .iter()
            .enumerate()
            .min_by_key(|(_, (d, _))| (line - d.range.start.line as i64).abs())
            .map_or(0, |(i, _)| i);
        groups[nearest].1.push(hint);
    }
    groups
}

/// The path as the project shows it: relative to the root, or as it is outside the root.
pub fn shown(path: &Path, root: Option<&Path>) -> String {
    root.and_then(|root| path.strip_prefix(root).ok()).unwrap_or(path).display().to_string()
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
        let root = self.backend.host.project(&self.backend.window).ok().map(|p| p.root.clone());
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
            let name = shown(&path, root.as_deref());
            rows.push(
                div()
                    .id(("file", n))
                    .px_2()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(format!("{name} ({})", items.len()))
                    .into_any_element(),
            );
            for (i, (d, notes)) in group(items).into_iter().enumerate().take(MAX_ROWS - drawn) {
                drawn += 1;
                let colour = match d.severity {
                    Severity::Error => theme.danger,
                    Severity::Warning => theme.warning,
                    _ => theme.muted_foreground,
                };
                let open = |pos: Pos, target: PathBuf| {
                    let intel = self.intel.clone();
                    move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                        intel.update(cx, |i, cx| i.open(target.clone(), Some(pos), cx))
                    }
                };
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
                            d.range.start.line + 1,
                            d.range.start.col + 1
                        )))
                        .on_click(open(d.range.start, path.clone()))
                        .into_any_element(),
                );
                for (k, note) in notes.into_iter().enumerate() {
                    rows.push(
                        div()
                            .id(("note", n * 100_000 + i * 100 + k))
                            .pl_12()
                            .pr_2()
                            .flex()
                            .flex_row()
                            .gap_2()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .cursor_pointer()
                            .hover(|s| s.bg(theme.list_hover))
                            .child(
                                div()
                                    .flex_1()
                                    .truncate()
                                    .child(note.message.lines().next().unwrap_or_default().to_owned()),
                            )
                            .child(format!("{}:{}", note.range.start.line + 1, note.range.start.col + 1))
                            .on_click(open(note.range.start, path.clone()))
                            .into_any_element(),
                    );
                }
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

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use ide_core::Range;

    fn diag(line: u32, col: u32, severity: Severity, message: &str) -> Diagnostic {
        Diagnostic {
            range: Range { start: Pos::new(line, col), end: Pos::new(line, col + 1) },
            severity,
            message: message.into(),
            source: None,
            code: None,
            unnecessary: false,
            deprecated: false,
            server: None,
        }
    }

    #[test]
    fn a_hint_hangs_under_the_nearest_problem() {
        let items = vec![
            diag(10, 0, Severity::Error, "other"),
            diag(2, 19, Severity::Error, "mismatched types"),
            diag(2, 11, Severity::Hint, "expected due to this"),
        ];
        let groups = group(items);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].0.message, "mismatched types");
        assert_eq!(groups[0].1[0].message, "expected due to this");
        assert!(groups[1].1.is_empty());
        assert_eq!(group(vec![diag(1, 0, Severity::Hint, "alone")]).len(), 1);
    }

    #[test]
    fn paths_are_relative_to_the_project() {
        assert_eq!(shown(Path::new("/p/src/a.rs"), Some(Path::new("/p"))), "src/a.rs");
        assert_eq!(shown(Path::new("/q/a.rs"), Some(Path::new("/p"))), "/q/a.rs");
        assert_eq!(shown(Path::new("/q/a.rs"), None), "/q/a.rs");
    }
}
