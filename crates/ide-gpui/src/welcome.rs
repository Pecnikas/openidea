//! The view shown when no project is open: open a folder or pick a recent project.

use crate::backend::Backend;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_workspace::RecentProject;
use std::path::PathBuf;

pub enum WelcomeEvent {
    Browse,
    Open(PathBuf),
}

impl EventEmitter<WelcomeEvent> for Welcome {}

pub struct Welcome {
    backend: Backend,
    recent: Vec<RecentProject>,
}

impl Welcome {
    pub fn new(backend: Backend, cx: &mut Context<Self>) -> Self {
        let mut this = Self { backend, recent: Vec::new() };
        this.refresh(cx);
        this
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.recent = self.backend.recent.list_live();
        cx.notify();
    }
}

impl Render for Welcome {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let rows = self.recent.iter().enumerate().map(|(i, project)| {
            let path = project.path.to_path_buf();
            div()
                .id(("recent", i))
                .px_3()
                .py_1()
                .flex()
                .flex_col()
                .rounded_md()
                .when(project.missing, |d| d.opacity(0.5))
                .when(!project.missing, |d| d.cursor_pointer().hover(|d| d.bg(theme.list_hover)))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(project.name.clone()))
                .child(div().text_sm().text_color(theme.muted_foreground).child(format!(
                    "{}{}",
                    path.display(),
                    project.branch.as_deref().map(|b| format!("  \u{2022} {b}")).unwrap_or_default()
                )))
                .when(!project.missing, |d| {
                    d.on_click(cx.listener(move |_, _, _, cx| cx.emit(WelcomeEvent::Open(path.clone()))))
                })
        });
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_4()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(div().text_2xl().font_weight(FontWeight::SEMIBOLD).child("OpenIDEA"))
            .child(
                Button::new("open-folder")
                    .primary()
                    .label("Open folder\u{2026}")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(WelcomeEvent::Browse))),
            )
            .child(
                div()
                    .w(px(520.))
                    .max_h(px(320.))
                    .flex()
                    .flex_col()
                    .when(self.recent.is_empty(), |d| {
                        d.child(div().text_color(theme.muted_foreground).child("No recent projects"))
                    })
                    .when(!self.recent.is_empty(), |d| {
                        d.child(div().text_color(theme.muted_foreground).px_3().child("Recent projects"))
                    })
                    .children(rows),
            )
    }
}
