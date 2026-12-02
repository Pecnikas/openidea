//! The Build tool window: runs Build / Rebuild through the host (`build_run`) and lists the messages it reports;
//! a click on a message with a place opens the file there.

use crate::backend::Backend;
use crate::icons;
use crate::theme::{self, metrics};
use crate::workspace::Workspace;
use futures::StreamExt as _;
use futures::channel::mpsc::{UnboundedReceiver, unbounded};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_build::compile::{BuildEvent, BuildKind, BuildMessage};
use ide_core::{RequestId, Severity};
use ide_host::ops::{self, Channel};
use std::ops::Range;
use std::path::PathBuf;

const MAX_MESSAGES: usize = 5000;

pub struct BuildPanel {
    workspace: WeakEntity<Workspace>,
    backend: Backend,
    title: Option<String>,
    messages: Vec<BuildMessage>,
    status: Option<String>,
    running: bool,
    window: Option<AnyWindowHandle>,
    _events: Option<Task<()>>,
}

impl BuildPanel {
    pub fn new(workspace: WeakEntity<Workspace>, backend: Backend, _: &mut Context<Self>) -> Self {
        Self { workspace, backend, title: None, messages: Vec::new(), status: None, running: false, window: None, _events: None }
    }

    pub fn messages(&self) -> &[BuildMessage] {
        &self.messages
    }

    pub fn status(&self) -> Option<&str> {
        self.status.as_deref()
    }

    pub fn apply(&mut self, event: BuildEvent, cx: &mut Context<Self>) {
        match event {
            BuildEvent::Started { title, .. } => {
                self.title = Some(title);
                self.messages.clear();
            }
            BuildEvent::Message { message } if self.messages.len() < MAX_MESSAGES => self.messages.push(message),
            BuildEvent::Progress { message, .. } => self.status = Some(message),
            _ => {}
        }
        cx.notify();
    }

    pub fn start(&mut self, kind: BuildKind, cx: &mut Context<Self>) {
        if self.running {
            return;
        }
        self.running = true;
        self.status = Some("Building\u{2026}".into());
        let (tx, mut rx): (_, UnboundedReceiver<BuildEvent>) = unbounded();
        let task = self.backend.call_trusted(cx, move |host, w| async move {
            let channel = Channel::new(move |e: BuildEvent| {
                tx.unbounded_send(e).ok();
            });
            ops::build::build_run(&host, &w, kind, None, None, RequestId::next(), Vec::new(), channel).await
        });
        self._events = Some(cx.spawn(async move |this, cx| {
            while let Some(event) = rx.next().await {
                if this.update(cx, |this, cx| this.apply(event, cx)).is_err() {
                    return;
                }
            }
        }));
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.running = false;
                this.status = Some(match result {
                    Ok(r) => format!(
                        "{} {}: {} errors, {} warnings in {:.1} s",
                        r.title,
                        if r.success { "finished" } else { "failed" },
                        r.errors,
                        r.warnings,
                        r.duration_ms / 1000.
                    ),
                    Err(e) => e.message,
                });
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn open(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(m) = self.messages.get(i) else { return };
        let (Some(path), Some(window), Some(workspace)) = (m.path.clone(), self.window, self.workspace.upgrade()) else { return };
        let pos = m.range.map(|r| r.start);
        let path: PathBuf = path.0;
        cx.defer(move |cx| {
            window.update(cx, |_, window, cx| workspace.update(cx, |w, cx| w.open_file(path, pos, window, cx))).ok();
        });
    }
}

impl Render for BuildPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.window = Some(window.window_handle());
        let p = *theme::palette(cx);
        let button = |id: &'static str, label: &'static str, kind: BuildKind, cx: &mut Context<Self>| {
            div()
                .id(id)
                .debug_selector(move || id.to_string())
                .px(px(8.))
                .py(px(2.))
                .rounded(metrics::CONTROL_RADIUS)
                .cursor_pointer()
                .hover(|d| d.bg(p.toolbar_hover))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| this.start(kind, cx)))
        };
        let header = div()
            .flex_none()
            .h(px(28.))
            .px_2()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(button("build-run", "Build", BuildKind::Build, cx))
            .child(button("build-rebuild", "Rebuild", BuildKind::Rebuild, cx))
            .child(div().flex_1().min_w_0().overflow_hidden().text_color(p.fg_muted).child(self.status.clone().unwrap_or_default()));
        let list = uniform_list(
            "build-rows",
            self.messages.len(),
            cx.processor(move |this, range: Range<usize>, _, cx| {
                let p = *theme::palette(cx);
                range
                    .filter_map(|i| this.messages.get(i).map(|m| (i, m)))
                    .map(|(i, m)| {
                        let place = m.path.as_ref().map(|path| {
                            let file = path.0.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                            m.range.map_or(file.clone(), |r| format!("{file}:{}", r.start.line + 1))
                        });
                        let icon = if m.severity == Severity::Error { "error" } else { "warning" };
                        div()
                            .id(("build-row", i))
                            .debug_selector(move || format!("build-row-{i}"))
                            .h(metrics::ROW)
                            .px_2()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.))
                            .cursor_pointer()
                            .hover(|d| d.bg(p.hover))
                            .child(icons::icon(icon, px(14.), cx))
                            .child(div().flex_1().min_w_0().overflow_hidden().text_ellipsis().child(m.text.clone()))
                            .children(place.map(|t| div().flex_none().text_color(p.fg_muted).child(t)))
                            .on_click(cx.listener(move |this, _, _, cx| this.open(i, cx)))
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .size_full();
        div().size_full().flex().flex_col().child(header).child(div().flex_1().min_h_0().child(list))
    }
}
