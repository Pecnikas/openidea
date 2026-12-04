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

/// The messages of one file, worst first inside the tree and by place inside the file.
struct Group {
    path: PathBuf,
    msgs: Vec<usize>,
    errors: usize,
    warnings: usize,
}

#[derive(Clone, Copy)]
enum Row {
    File(usize),
    Message(usize),
}

fn rank(s: Severity) -> u8 {
    match s {
        Severity::Error => 0,
        Severity::Warning => 1,
        _ => 2,
    }
}

/// Files with messages (errors first, then by path) and the indexes of the messages that name no file.
fn group(messages: &[BuildMessage]) -> (Vec<Group>, Vec<usize>) {
    let mut by_file: Vec<Group> = Vec::new();
    let mut general = Vec::new();
    for (i, m) in messages.iter().enumerate() {
        let Some(path) = &m.path else {
            general.push(i);
            continue;
        };
        let at = by_file.iter().position(|g| g.path == path.0).unwrap_or_else(|| {
            by_file.push(Group { path: path.0.clone(), msgs: Vec::new(), errors: 0, warnings: 0 });
            by_file.len() - 1
        });
        let g = &mut by_file[at];
        g.msgs.push(i);
        match m.severity {
            Severity::Error => g.errors += 1,
            Severity::Warning => g.warnings += 1,
            _ => {}
        }
    }
    for g in &mut by_file {
        let key = |i: &usize| {
            let m = &messages[*i];
            let start = m.range.map(|r| (r.start.line, r.start.col)).unwrap_or_default();
            (start, rank(m.severity))
        };
        g.msgs.sort_by_key(key);
    }
    let worst = |g: &Group| g.msgs.iter().map(|i| rank(messages[*i].severity)).min().unwrap_or(2);
    by_file.sort_by(|a, b| worst(a).cmp(&worst(b)).then_with(|| a.path.cmp(&b.path)));
    (by_file, general)
}

fn counts(errors: usize, warnings: usize) -> String {
    let word = |n: usize, w: &str| (n > 0).then(|| format!("{n} {w}{}", if n == 1 { "" } else { "s" }));
    [word(errors, "error"), word(warnings, "warning")].into_iter().flatten().collect::<Vec<_>>().join(", ")
}

pub struct BuildPanel {
    workspace: WeakEntity<Workspace>,
    backend: Backend,
    title: Option<String>,
    messages: Vec<BuildMessage>,
    groups: Vec<Group>,
    general: Vec<usize>,
    stale: bool,
    collapsed: std::collections::HashSet<PathBuf>,
    rows: Vec<Row>,
    status: Option<String>,
    running: bool,
    then: Option<Box<dyn FnOnce(bool, &mut Context<BuildPanel>)>>,
    window: Option<AnyWindowHandle>,
    _events: Option<Task<()>>,
}

impl BuildPanel {
    pub fn new(workspace: WeakEntity<Workspace>, backend: Backend, _: &mut Context<Self>) -> Self {
        Self {
            workspace,
            backend,
            title: None,
            messages: Vec::new(),
            groups: Vec::new(),
            general: Vec::new(),
            stale: false,
            collapsed: Default::default(),
            rows: Vec::new(),
            status: None,
            running: false,
            then: None,
            window: None,
            _events: None,
        }
    }

    pub fn messages(&self) -> &[BuildMessage] {
        &self.messages
    }

    /// The files of the tree with their message counts (errors, warnings), in the order shown.
    pub fn files(&self) -> Vec<(&std::path::Path, usize, usize)> {
        self.groups.iter().map(|g| (g.path.as_path(), g.errors, g.warnings)).collect()
    }

    pub fn is_running(&self) -> bool {
        self.running
    }

    pub fn status(&self) -> Option<&str> {
        self.status.as_deref()
    }

    pub fn apply(&mut self, event: BuildEvent, cx: &mut Context<Self>) {
        match event {
            BuildEvent::Started { title, .. } => {
                self.title = Some(title);
                self.messages.clear();
                self.collapsed.clear();
                self.stale = true;
            }
            BuildEvent::Message { message } if self.messages.len() < MAX_MESSAGES => {
                self.messages.push(message);
                self.stale = true;
            }
            BuildEvent::Progress { message, .. } => self.status = Some(message),
            _ => {}
        }
        cx.notify();
    }

    pub fn start(&mut self, kind: BuildKind, cx: &mut Context<Self>) {
        self.begin(kind, None, cx);
    }

    /// Starts a build and tells `then` whether it succeeded (false when one is running already).
    pub fn start_then(
        &mut self,
        kind: BuildKind,
        then: Box<dyn FnOnce(bool, &mut Context<Self>)>,
        cx: &mut Context<Self>,
    ) {
        self.begin(kind, Some(then), cx);
    }

    fn begin(
        &mut self,
        kind: BuildKind,
        then: Option<Box<dyn FnOnce(bool, &mut Context<Self>)>>,
        cx: &mut Context<Self>,
    ) {
        if self.running {
            if let Some(then) = then {
                then(false, cx);
            }
            return;
        }
        self.then = then;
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
                let ok = result.as_ref().is_ok_and(|r| r.success);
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
                if let Some(then) = this.then.take() {
                    then(ok, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn regroup(&mut self) {
        if self.stale {
            (self.groups, self.general) = group(&self.messages);
            self.stale = false;
        }
        self.rows.clear();
        for (gi, g) in self.groups.iter().enumerate() {
            self.rows.push(Row::File(gi));
            if !self.collapsed.contains(&g.path) {
                self.rows.extend(g.msgs.iter().map(|i| Row::Message(*i)));
            }
        }
        self.rows.extend(self.general.iter().map(|i| Row::Message(*i)));
    }

    fn toggle(&mut self, gi: usize, cx: &mut Context<Self>) {
        let Some(g) = self.groups.get(gi) else { return };
        if !self.collapsed.remove(&g.path) {
            self.collapsed.insert(g.path.clone());
        }
        cx.notify();
    }

    fn open(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(m) = self.messages.get(i) else { return };
        let (Some(path), Some(window), Some(workspace)) = (m.path.clone(), self.window, self.workspace.upgrade())
        else {
            return;
        };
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
        self.regroup();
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
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .text_color(p.fg_muted)
                    .child(self.status.clone().unwrap_or_default()),
            );
        let list = uniform_list(
            "build-rows",
            self.rows.len(),
            cx.processor(move |this, range: Range<usize>, _, cx| {
                let p = *theme::palette(cx);
                range
                    .filter_map(|i| this.rows.get(i).map(|r| (i, *r)))
                    .map(|(i, row)| {
                        let line = div()
                            .id(("build-row", i))
                            .w_full()
                            .debug_selector(move || format!("build-row-{i}"))
                            .h(metrics::ROW)
                            .px_2()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.))
                            .cursor_pointer()
                            .hover(|d| d.bg(p.hover));
                        match row {
                            Row::File(gi) => {
                                let g = &this.groups[gi];
                                let open = !this.collapsed.contains(&g.path);
                                let dir: Vec<_> =
                                    g.path.parent().into_iter().flat_map(|d| d.components().rev().take(2)).collect();
                                let dir = dir
                                    .iter()
                                    .rev()
                                    .map(|c| c.as_os_str().to_string_lossy())
                                    .collect::<Vec<_>>()
                                    .join("/");
                                let name =
                                    g.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                                line.child(icons::icon(
                                    if open { "chevron-down" } else { "chevron-right" },
                                    px(14.),
                                    cx,
                                ))
                                .child(div().flex_none().font_weight(FontWeight::MEDIUM).child(name))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .text_color(p.fg_muted)
                                        .child(dir),
                                )
                                .child(div().flex_none().text_color(p.fg_muted).child(counts(g.errors, g.warnings)))
                                .on_click(cx.listener(move |this, _, _, cx| this.toggle(gi, cx)))
                            }
                            Row::Message(mi) => {
                                let m = &this.messages[mi];
                                let place = m.range.map(|r| format!(":{}:{}", r.start.line + 1, r.start.col + 1));
                                let icon = if m.severity == Severity::Error { "error" } else { "warning" };
                                line.when(m.path.is_some(), |d| d.pl(px(20.)))
                                    .child(icons::icon(icon, px(14.), cx))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .text_ellipsis()
                                            .child(m.text.lines().next().unwrap_or("").to_owned()),
                                    )
                                    .children(place.map(|t| div().flex_none().text_color(p.fg_muted).child(t)))
                                    .on_click(cx.listener(move |this, _, _, cx| this.open(mi, cx)))
                            }
                        }
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .size_full();
        div().size_full().flex().flex_col().child(header).child(div().flex_1().min_h_0().child(list))
    }
}
