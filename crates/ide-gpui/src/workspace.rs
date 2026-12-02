//! The root view: project tree, editor tabs, tool windows, status bar.
//!
//! Panels reach it through its public API (`open_file`, `active_editor`, `show_tool`, `notify`)
//! and the entity handles they are given; none of them needs the others.

use crate::backend::{Backend, BackendEvent, WINDOW};
use crate::debug::DebugPanel;
use crate::editor::{AreaEvent, DocView, EditorArea};
use crate::git::{Git, GitBar, GitPanel};
use crate::lsp::{self, Intel, IntelEvent};
use crate::problems::ProblemsPanel;
use crate::prompt::{Choice, Level, Overlay, Prompt};
use crate::quick::{GoToLine, Mode, OpenFile, OpenSymbol, QuickOpen};
use crate::run::{Run, RunBar};
use crate::search::{FindInFiles, SearchPanel};
use crate::term::TermPanel;
use crate::tree::{Tree, TreeEvent};
use crate::welcome::{Welcome, WelcomeEvent};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::resizable::{ResizableState, h_resizable, resizable_panel, v_resizable};
use gpui_kit::component::{Selectable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_core::{IdeEvent, Pos};
use ide_host::ops;
use std::path::PathBuf;

actions!(ide, [Save, SaveAll, CloseTab, NextTab, PrevTab, OpenFolder, Quit]);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ToolId {
    Project,
    Git,
    Problems,
    Search,
    Terminal,
    Run,
    Debug,
}

impl ToolId {
    pub const ALL: [ToolId; 7] =
        [ToolId::Project, ToolId::Git, ToolId::Problems, ToolId::Search, ToolId::Terminal, ToolId::Run, ToolId::Debug];

    pub fn label(self) -> &'static str {
        match self {
            ToolId::Project => "Project",
            ToolId::Git => "Git",
            ToolId::Problems => "Problems",
            ToolId::Search => "Search",
            ToolId::Terminal => "Terminal",
            ToolId::Run => "Run",
            ToolId::Debug => "Debug",
        }
    }

    pub fn is_left(self) -> bool {
        matches!(self, ToolId::Project)
    }
}

pub struct ProjectState {
    pub root: PathBuf,
    pub name: String,
    pub trusted: bool,
    /// "Stay restricted" was chosen: the banner stays away, the project stays untrusted.
    pub banner_dismissed: bool,
}

pub struct Workspace {
    focus: FocusHandle,
    backend: Backend,
    project: Option<ProjectState>,
    welcome: Entity<Welcome>,
    tree: Entity<Tree>,
    editors: Entity<EditorArea>,
    overlay: Entity<Overlay>,
    run_bar: Entity<RunBar>,
    /// Widths and heights the user dragged; kept for the session even while a tool window is hidden.
    side_split: Entity<ResizableState>,
    bottom_split: Entity<ResizableState>,
    quick: Entity<QuickOpen>,
    git_bar: Entity<GitBar>,
    panels: Vec<(ToolId, AnyView)>,
    left: Option<ToolId>,
    bottom: Option<ToolId>,
    _subscriptions: Vec<Subscription>,
}

impl Workspace {
    pub fn new(start: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let backend = Backend::get(cx);
        let weak = cx.entity().downgrade();
        let overlay = cx.new(Overlay::new);
        let editors = cx.new(|cx| EditorArea::new(overlay.clone(), cx));
        let tree = cx.new(|cx| Tree::new(overlay.clone(), editors.clone(), window, cx));
        let welcome = cx.new(Welcome::new);
        let run = cx.new(|cx| Run::new(weak.clone(), cx));
        let run_bar = cx.new(|cx| RunBar::new(run.clone(), weak.clone(), window, cx));
        let quick = cx.new(|cx| QuickOpen::new(window, cx));
        let intel = Intel::get(cx);
        let git = cx.new(|cx| Git::new(weak.clone(), cx));
        let git_bar = cx.new(|cx| GitBar::new(git.clone(), window, cx));
        let panels: Vec<(ToolId, AnyView)> = vec![
            (ToolId::Project, tree.clone().into()),
            (ToolId::Git, cx.new(|cx| GitPanel::new(git.clone(), weak.clone(), window, cx)).into()),
            (ToolId::Problems, cx.new(ProblemsPanel::new).into()),
            (ToolId::Search, cx.new(|cx| SearchPanel::new(overlay.clone(), window, cx)).into()),
            (ToolId::Terminal, cx.new(|cx| TermPanel::new(weak.clone(), cx)).into()),
            (ToolId::Run, run.clone().into()),
            (ToolId::Debug, cx.new(|cx| DebugPanel::new(weak.clone(), window, cx)).into()),
        ];
        let subscriptions = vec![
            cx.subscribe_in(&tree, window, |this, _, event: &TreeEvent, window, cx| match event {
                TreeEvent::Open(path) => this.open_file(path.clone(), None, window, cx),
            }),
            cx.subscribe_in(&welcome, window, |this, _, event: &WelcomeEvent, window, cx| match event {
                WelcomeEvent::Browse => this.browse(window, cx),
                WelcomeEvent::Open(path) => this.open_project(path.clone(), None, window, cx),
            }),
            cx.subscribe_in(&backend.events.clone(), window, |this, _, event: &BackendEvent, _, cx| {
                this.on_backend(event, cx)
            }),
            cx.observe(&editors, |_, _, cx| cx.notify()),
            cx.observe(&overlay, |_, _, cx| cx.notify()),
            cx.observe(&quick, |_, _, cx| cx.notify()),
            cx.observe(&run, |_, _, cx| cx.notify()),
            cx.observe(&git, |_, _, cx| cx.notify()),
            cx.subscribe_in(&intel, window, |this, _, event: &IntelEvent, window, cx| match event {
                IntelEvent::Open(path, pos) => this.open_file(path.clone(), *pos, window, cx),
                IntelEvent::Show(tool) => this.show_tool(*tool, cx),
                IntelEvent::Pick(title, items) => {
                    let items = items.iter().map(|(label, path, pos)| lsp::pick_item(label, path, *pos)).collect();
                    this.quick.update(cx, |q, cx| q.pick(title.clone(), items, window, cx));
                }
                _ => {}
            }),
            cx.subscribe(&editors, |_, _, _: &AreaEvent, cx| cx.notify()),
            cx.on_focus_lost(window, |this, window, cx| match this.editors.read(cx).active().cloned() {
                Some(view) => view.update(cx, |v, cx| v.request_focus(cx)),
                None => this.focus.focus(window, cx),
            }),
        ];
        let this = Self {
            focus: cx.focus_handle(),
            backend,
            project: None,
            welcome,
            tree,
            editors,
            overlay,
            run_bar,
            side_split: cx.new(|_| ResizableState::default()),
            bottom_split: cx.new(|_| ResizableState::default()),
            quick,
            git_bar,
            panels,
            left: Some(ToolId::Project),
            bottom: None,
            _subscriptions: subscriptions,
        };
        window.focus(&this.focus, cx);
        let weak = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            weak.update(cx, |this, cx| this.should_close(window, cx)).unwrap_or(true)
        });
        if let Some(start) = start {
            let (root, file) = if start.is_dir() {
                (start, None)
            } else {
                let parent = start.parent().map(|p| p.to_path_buf()).unwrap_or_default();
                let repo = parent.ancestors().find(|dir| dir.join(".git").exists());
                (repo.map_or(parent.clone(), |dir| dir.to_path_buf()), Some(start))
            };
            let workspace = cx.entity();
            window.defer(cx, move |window, cx| {
                workspace.update(cx, |w, cx| w.open_project(root, file, window, cx));
            });
        }
        this
    }

    pub fn project(&self) -> Option<&ProjectState> {
        self.project.as_ref()
    }

    pub fn tree(&self) -> &Entity<Tree> {
        &self.tree
    }

    pub fn editors(&self) -> &Entity<EditorArea> {
        &self.editors
    }

    pub fn quick(&self) -> &Entity<QuickOpen> {
        &self.quick
    }

    pub fn overlay(&self) -> &Entity<Overlay> {
        &self.overlay
    }

    /// Whether Run can start, whether a configuration is selected, and whether it is running.
    pub fn run_state(&self, cx: &App) -> (bool, bool, bool) {
        let run = self.run_bar.read(cx).run().read(cx);
        let trusted = self.project.as_ref().is_some_and(|p| p.trusted);
        let selected = run.selected_config().map(|c| c.id.clone());
        (trusted && selected.is_some(), selected.is_some(), selected.is_some_and(|id| run.is_running(&id)))
    }

    pub fn in_repo(&self, cx: &App) -> bool {
        self.git(cx).read(cx).branch_name().is_some()
    }

    pub fn git(&self, cx: &App) -> Entity<Git> {
        self.git_bar.read(cx).git().clone()
    }

    /// The side tool window and the bottom one: the split state holds the panel sizes.
    pub fn splits(&self) -> (&Entity<ResizableState>, &Entity<ResizableState>) {
        (&self.side_split, &self.bottom_split)
    }

    pub fn run_bar(&self) -> &Entity<RunBar> {
        &self.run_bar
    }

    pub fn git_bar(&self) -> &Entity<GitBar> {
        &self.git_bar
    }

    pub fn active_editor(&self, cx: &App) -> Option<Entity<DocView>> {
        self.editors.read(cx).active().cloned()
    }

    pub fn open_file(&mut self, path: PathBuf, pos: Option<Pos>, window: &mut Window, cx: &mut Context<Self>) {
        self.editors.update(cx, |area, cx| area.open(path, pos, window, cx));
    }

    fn quick_open(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        let active = self.active_editor(cx).map(|v| v.read(cx).path.clone());
        self.quick.update(cx, |q, cx| q.show(mode, active, window, cx));
    }

    pub fn show_tool(&mut self, tool: ToolId, cx: &mut Context<Self>) {
        if tool.is_left() {
            self.left = Some(tool);
        } else {
            self.bottom = Some(tool);
        }
        cx.notify();
    }

    pub fn toggle_tool(&mut self, tool: ToolId, cx: &mut Context<Self>) {
        let slot = if tool.is_left() { &mut self.left } else { &mut self.bottom };
        *slot = if *slot == Some(tool) { None } else { Some(tool) };
        cx.notify();
    }

    pub fn notify(&mut self, level: Level, text: impl Into<String>, cx: &mut Context<Self>) {
        let text = text.into();
        self.overlay.update(cx, |o, cx| o.notify(level, text, cx));
    }

    fn on_backend(&mut self, event: &BackendEvent, cx: &mut Context<Self>) {
        match event {
            BackendEvent::Ide(IdeEvent::ProjectTrustChanged { root, trusted }) => {
                if let Some(p) = self.project.as_mut().filter(|p| p.root == **root) {
                    p.trusted = *trusted;
                    cx.notify();
                }
            }
            BackendEvent::Ide(IdeEvent::Notify { level, title, body }) => {
                let level = match format!("{level:?}").as_str() {
                    "Error" => Level::Error,
                    "Warning" => Level::Warning,
                    _ => Level::Info,
                };
                let text = match body {
                    Some(body) if !body.is_empty() => format!("{title}: {body}"),
                    _ => title.clone(),
                };
                self.notify(level, text, cx);
            }
            _ => {}
        }
    }

    /// Runs `then` once no tab holds unsaved work, asking what to do with it first.
    pub fn guard_unsaved(
        &mut self,
        then: impl FnOnce(&mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dirty = self.editors.read(cx).dirty(cx).len();
        if dirty == 0 {
            return window.defer(cx, then);
        }
        let (save_editors, then) = (self.editors.clone(), std::rc::Rc::new(std::cell::RefCell::new(Some(then))));
        let (skip, run) = (then.clone(), then);
        let prompt = Prompt {
            title: format!("{dirty} file{} with unsaved changes", if dirty == 1 { "" } else { "s" }),
            body: "Save them before continuing?".into(),
            input: None,
            choices: vec![
                Choice::new("Save All", move |_, _, cx| {
                    if let Some(then) = run.borrow_mut().take() {
                        save_editors.update(cx, |a, cx| a.save_all_then(then, cx));
                    }
                })
                .primary(),
                Choice::new("Don't Save", move |_, window, cx| {
                    if let Some(then) = skip.borrow_mut().take() {
                        then(window, cx);
                    }
                })
                .danger(),
                Choice::cancel(),
            ],
        };
        self.overlay.update(cx, |o, cx| o.ask(prompt, window, cx));
    }

    pub fn request_quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.guard_unsaved(|_, cx| cx.quit(), window, cx);
    }

    fn should_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.editors.read(cx).dirty(cx).is_empty() {
            return true;
        }
        self.request_quit(window, cx);
        false
    }

    pub fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Open".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = chosen.await
                && let Some(path) = paths.into_iter().next()
            {
                this.update_in(cx, |this, window, cx| this.open_project(path, None, window, cx)).ok();
            }
        })
        .detach();
    }

    /// Opens a folder as the project (after dealing with unsaved work) and then an optional file.
    pub fn open_project(&mut self, root: PathBuf, file: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity();
        self.guard_unsaved(
            move |window, cx| this.update(cx, |this, cx| this.load_project(root, file, window, cx)),
            window,
            cx,
        );
    }

    fn load_project(&mut self, root: PathBuf, file: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let task = self.backend.call(cx, {
            let root = root.clone();
            move |host| async move { ops::project::open_project(&host, WINDOW, root).await }
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| match result {
                Ok(info) => {
                    let root = info.root.to_path_buf();
                    this.editors.update(cx, |a, cx| a.close_all(window, cx));
                    if let Err(e) = this.backend.recent.touch(&root, None) {
                        tracing::warn!("recent projects: {e}");
                    }
                    window.set_window_title(&format!("{} \u{2014} OpenIDEA", info.name));
                    this.project = Some(ProjectState {
                        root: root.clone(),
                        name: info.name,
                        trusted: info.trusted,
                        banner_dismissed: false,
                    });
                    this.tree.update(cx, |t, cx| t.set_root(Some(root), window, cx));
                    if let Some(file) = file {
                        this.open_file(file, None, window, cx);
                    }
                    cx.notify();
                }
                Err(e) => {
                    let text = format!("Cannot open {}: {}", root.display(), e.message);
                    this.notify(Level::Error, text, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    pub fn trust_project(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else { return };
        let task = self.backend.call(cx, {
            let root = root.clone();
            move |host| async move { ops::project::project_trust_set(&host, root, true, false).await }
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| match result {
                Ok(()) => {
                    if let Some(p) = this.project.as_mut().filter(|p| p.root == root) {
                        p.trusted = true;
                    }
                    cx.notify();
                }
                Err(e) => this.notify(Level::Error, format!("Cannot trust the project: {}", e.message), cx),
            })
            .ok();
        })
        .detach();
    }

    pub fn stay_restricted(&mut self, cx: &mut Context<Self>) {
        if let Some(p) = self.project.as_mut() {
            p.banner_dismissed = true;
        }
        cx.notify();
    }

    fn tool_button(&self, tool: ToolId, cx: &mut Context<Self>) -> Button {
        let active = if tool.is_left() { self.left } else { self.bottom } == Some(tool);
        Button::new(tool.label())
            .ghost()
            .small()
            .selected(active)
            .label(tool.label())
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_tool(tool, cx)))
    }

    fn panel(&self, tool: ToolId) -> AnyView {
        self.panels.iter().find(|(id, _)| *id == tool).map(|(_, v)| v.clone()).expect("every tool has a panel")
    }

    fn status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let view = self.active_editor(cx);
        let parts: Vec<String> = match &view {
            Some(view) => {
                let v = view.read(cx);
                let cursor = v.cursor(cx);
                vec![
                    format!("Ln {}, Col {}", cursor.line + 1, cursor.character + 1),
                    v.language.clone(),
                    v.encoding.clone(),
                    v.line_ending.clone(),
                    if v.read_only { "Read only".into() } else { String::new() },
                ]
            }
            None => Vec::new(),
        };
        let notice = self.overlay.read(cx).notice().cloned();
        let restricted = self.project.as_ref().is_some_and(|p| !p.trusted);
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap_4()
            .px_3()
            .h(px(24.))
            .border_t_1()
            .border_color(theme.border)
            .bg(theme.muted)
            .text_sm()
            .child(div().id("notice").flex_1().truncate().when_some(notice, |d, (level, text)| {
                d.text_color(match level {
                    Level::Error => theme.danger,
                    Level::Warning => theme.warning,
                    Level::Info => theme.foreground,
                })
                .child(text)
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| this.overlay.update(cx, |o, cx| o.clear_notice(cx))))
            }))
            .children(restricted.then(|| div().text_color(theme.warning).child("Restricted mode")))
            .children(parts.into_iter().filter(|p| !p.is_empty()).map(|p| div().child(p)))
            .child(lsp::status_item(&Intel::get(cx), cx))
    }
}

impl Focusable for Workspace {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let left_tools: Vec<_> =
            ToolId::ALL.into_iter().filter(|t| t.is_left()).map(|t| self.tool_button(t, cx)).collect();
        let bottom_tools: Vec<_> =
            ToolId::ALL.into_iter().filter(|t| !t.is_left()).map(|t| self.tool_button(t, cx)).collect();
        let theme = cx.theme();
        let root =
            div()
                .key_context("Workspace")
                .track_focus(&self.focus)
                .size_full()
                .relative()
                .flex()
                .flex_col()
                .bg(theme.background)
                .text_color(theme.foreground)
                .on_action(cx.listener(|this, _: &Save, _, cx| this.editors.update(cx, |a, cx| a.save_active(cx))))
                .on_action(cx.listener(|this, _: &SaveAll, _, cx| this.editors.update(cx, |a, cx| a.save_all(cx))))
                .on_action(cx.listener(|this, _: &CloseTab, window, cx| {
                    this.editors.update(cx, |a, cx| a.close_active(window, cx))
                }))
                .on_action(cx.listener(|this, _: &NextTab, _, cx| this.editors.update(cx, |a, cx| a.next(1, cx))))
                .on_action(cx.listener(|this, _: &PrevTab, _, cx| this.editors.update(cx, |a, cx| a.next(-1, cx))))
                .on_action(cx.listener(|this, _: &OpenFile, window, cx| this.quick_open(Mode::Files, window, cx)))
                .on_action(cx.listener(|this, _: &OpenSymbol, window, cx| this.quick_open(Mode::Symbols, window, cx)))
                .on_action(cx.listener(|this, _: &GoToLine, window, cx| this.quick_open(Mode::Line, window, cx)))
                .on_action(cx.listener(|this, _: &FindInFiles, _, cx| {
                    this.show_tool(ToolId::Search, cx);
                    Intel::get(cx).update(cx, |i, cx| i.focus_search(cx));
                }))
                .on_action(cx.listener(|this, _: &OpenFolder, window, cx| this.browse(window, cx)))
                .on_action(cx.listener(|this, _: &Quit, window, cx| this.request_quit(window, cx)));
        let root = crate::menus::attach(root, self, cx);
        let Some(project) = &self.project else {
            return root.child(self.welcome.clone()).child(self.overlay.clone());
        };
        let banner =
            (!project.trusted && !project.banner_dismissed).then(|| {
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_1()
                    .bg(theme.warning.opacity(0.2))
                    .child(div().flex_1().child(
                        "Restricted mode: running, debugging and building are off until you trust this project.",
                    ))
                    .child(
                        Button::new("trust")
                            .primary()
                            .small()
                            .label("Trust project")
                            .on_click(cx.listener(|this, _, _, cx| this.trust_project(cx))),
                    )
                    .child(
                        Button::new("restricted")
                            .small()
                            .label("Stay restricted")
                            .on_click(cx.listener(|this, _, _, cx| this.stay_restricted(cx))),
                    )
            });
        let title = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .px_3()
            .h(px(30.))
            .border_b_1()
            .border_color(theme.border)
            .child(div().font_weight(FontWeight::SEMIBOLD).child(project.name.clone()))
            .child(div().text_color(theme.muted_foreground).text_sm().child(project.root.display().to_string()))
            .child(self.git_bar.clone())
            .child(div().flex_1())
            .child(self.run_bar.clone())
            .child(
                Button::new("open-folder")
                    .ghost()
                    .small()
                    .label("Open folder\u{2026}")
                    .on_click(cx.listener(|this, _, window, cx| this.browse(window, cx))),
            );
        let left_strip =
            div().flex().flex_col().gap_1().p_1().border_r_1().border_color(theme.border).children(left_tools);
        let bottom_strip =
            div().flex().flex_row().gap_1().p_1().border_t_1().border_color(theme.border).children(bottom_tools);
        let editors = div().size_full().child(self.editors.clone());
        let bottom =
            self.bottom.map(|t| div().size_full().border_t_1().border_color(theme.border).child(self.panel(t)));
        let center =
            v_resizable("bottom-split").with_state(&self.bottom_split).child(resizable_panel().child(editors)).child(
                resizable_panel()
                    .visible(bottom.is_some())
                    .size(px(220.))
                    .size_range(px(80.)..px(900.))
                    .fixed()
                    .children(bottom),
            );
        let side = self.left.map(|t| div().size_full().border_r_1().border_color(theme.border).child(self.panel(t)));
        let _ = window;
        root.child(title)
            .children(banner)
            .child(
                div().flex_1().min_h_0().flex().flex_row().child(left_strip).child(
                    div().flex_1().min_w_0().child(
                        h_resizable("side-split")
                            .with_state(&self.side_split)
                            .child(
                                resizable_panel()
                                    .visible(side.is_some())
                                    .size(px(260.))
                                    .size_range(px(120.)..px(700.))
                                    .fixed()
                                    .children(side),
                            )
                            .child(resizable_panel().child(center)),
                    ),
                ),
            )
            .child(bottom_strip)
            .child(self.status_bar(cx))
            .child(self.quick.clone())
            .child(self.overlay.clone())
    }
}
