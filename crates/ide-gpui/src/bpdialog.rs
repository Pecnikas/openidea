//! The Breakpoints dialog (cmd-shift-F8): line breakpoints, then the exception filters of the live sessions.

use crate::backend::Backend;
use crate::breakpoints::Breakpoints;
use crate::lsp::Intel;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_core::Pos;
use ide_dap::SessionExceptionFilters;
use ide_host::ops;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

pub struct BreakpointsDialog {
    backend: Backend,
    breakpoints: Entity<Breakpoints>,
    intel: Entity<Intel>,
    filters: Vec<SessionExceptionFilters>,
    choices: BTreeMap<String, bool>,
    error: Option<String>,
    edit: Rc<dyn Fn(PathBuf, u32, &mut Window, &mut App)>,
    _observe: Subscription,
}

impl BreakpointsDialog {
    pub fn new(
        backend: Backend,
        breakpoints: Entity<Breakpoints>,
        intel: Entity<Intel>,
        edit: impl Fn(PathBuf, u32, &mut Window, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        let observe = cx.observe(&breakpoints, |_, _, cx| cx.notify());
        let task = backend.call_trusted(cx, |host, w| async move { ops::debug::debug_exception_filters(&host, &w) });
        cx.spawn(async move |this, cx| {
            if let Ok(filters) = task.await {
                this.update(cx, |this, cx| {
                    this.filters = filters;
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
        Self {
            backend,
            breakpoints,
            intel,
            filters: Vec::new(),
            choices: BTreeMap::new(),
            error: None,
            edit: Rc::new(edit),
            _observe: observe,
        }
    }

    pub fn filters(&self) -> &[SessionExceptionFilters] {
        &self.filters
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn choices(&self) -> &BTreeMap<String, bool> {
        &self.choices
    }

    /// Flips one filter and sends every choice to the host, which applies them to all sessions.
    pub fn toggle_filter(&mut self, filter: &str, on: bool, cx: &mut Context<Self>) {
        self.choices.insert(filter.to_owned(), on);
        let choices = self.choices.clone();
        let task =
            self.backend.call_trusted(cx, move |host, _| async move {
                ops::debug::debug_set_exception_breakpoints(&host, choices).await
            });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.error = result.err().map(|e| e.message);
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn enabled(&self, filter: &str, default: bool) -> bool {
        self.choices.get(filter).copied().unwrap_or(default)
    }
}

fn short(path: &Path) -> String {
    path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned())
}

impl Render for BreakpointsDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let rows: Vec<_> = self.breakpoints.read(cx).all().map(|(p, b)| (p.to_path_buf(), b.clone())).collect();
        let heading = |text: &'static str, id: &'static str| {
            div().debug_selector(|| id.to_string()).font_weight(FontWeight::SEMIBOLD).child(text)
        };
        let lines = rows.into_iter().enumerate().map(|(i, (path, bp))| {
            let line = bp.line;
            let (toggle, remove, go, edit) = (
                self.breakpoints.clone(),
                self.breakpoints.clone(),
                self.intel.clone(),
                cx.entity().downgrade(),
            );
            let (toggle_path, remove_path, go_path, edit_path) = (path.clone(), path.clone(), path.clone(), path.clone());
            let detail = [
                bp.condition.as_deref().filter(|c| !c.is_empty()).map(|c| format!("if {c}")),
                bp.hit_condition.as_deref().filter(|c| !c.is_empty()).map(|c| format!("hits {c}")),
                bp.log_message.as_deref().filter(|c| !c.is_empty()).map(|c| format!("log {c}")),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(", ");
            div()
                .id(("bpd-line", i))
                .debug_selector(move || format!("bpd-line-{i}"))
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .child(Checkbox::new(("bpd-on", i)).checked(bp.enabled).on_click(move |_, _, cx| {
                    toggle.update(cx, |b, cx| b.update(&toggle_path, line, |b| b.enabled = !b.enabled, cx))
                }))
                .child(
                    div()
                        .id(("bpd-go", i))
                        .cursor_pointer()
                        .child(format!("{}:{}", short(&path), line + 1))
                        .on_click(move |_, _, cx| {
                            let (p, pos) = (go_path.clone(), Pos::new(line, 0));
                            go.update(cx, |i, cx| i.open(p, Some(pos), cx))
                        }),
                )
                .child(div().flex_1().truncate().text_color(theme.muted_foreground).child(detail))
                .child(div().id(("bpd-edit", i)).cursor_pointer().child("Edit").on_click(move |_, window, cx| {
                    if let Some(open) = edit.upgrade().map(|this| this.read(cx).edit.clone()) {
                        open(edit_path.clone(), line, window, cx)
                    }
                }))
                .child(
                    div().id(("bpd-rm", i)).debug_selector(move || format!("bpd-rm-{i}")).cursor_pointer().child("\u{00d7}").on_click(move |_, _, cx| {
                        remove.update(cx, |b, cx| b.remove(&remove_path, line, cx))
                    }),
                )
        });
        let empty = self.breakpoints.read(cx).all().next().is_none();
        let exceptions: Vec<AnyElement> = self
            .filters
            .iter()
            .flat_map(|s| s.filters.iter())
            .enumerate()
            .map(|(i, f)| {
                let (id, on) = (f.filter.clone(), self.enabled(&f.filter, f.default));
                div()
                    .debug_selector(move || format!("bpd-filter-{i}"))
                    .child(
                        Checkbox::new(("bpd-filter", i))
                            .label(f.label.clone())
                            .checked(on)
                            .on_click(cx.listener(move |this, _, _, cx| this.toggle_filter(&id, !on, cx))),
                    )
                    .into_any_element()
            })
            .collect();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .min_h(px(160.))
            .max_h(px(420.))
            .overflow_hidden()
            .child(heading("Line breakpoints", "bpd-lines"))
            .when(empty, |d| d.child(div().text_color(theme.muted_foreground).child("No breakpoints")))
            .children(lines)
            .child(heading("Exception breakpoints", "bpd-exceptions"))
            .when(exceptions.is_empty(), |d| {
                d.child(
                    div()
                        .debug_selector(|| "bpd-exceptions-hint".into())
                        .text_color(theme.muted_foreground)
                        .child("Start a debug session to see exception breakpoints"),
                )
            })
            .children(exceptions)
            .children(self.error.clone().map(|e| div().text_color(theme.danger).child(e)))
    }
}
