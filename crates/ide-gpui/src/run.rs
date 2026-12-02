//! Run configurations: the picker and Run / Stop buttons for the title bar ([`RunBar`]) and the
//! Run tool window with one output tab per run ([`Run`]).
//!
//! Output goes into a [`TermView`]: pty runs are raw terminal data, plain runs are lines written
//! into the same view, stderr in red. Starting needs a trusted project.

use crate::backend::{Backend, BackendEvent, WINDOW};
use crate::debug::Debugger;
use crate::term::{Feed, Sink, TermView, pipe};
use crate::workspace::{ToolId, Workspace};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::select::{Select, SelectEvent, SelectItem, SelectState};
use gpui_kit::component::{Disableable as _, Selectable as _, Sizable as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_core::{IdeEvent, RunId};
use ide_host::ops::{self, Channel};
use ide_run::{OutputChunk, RunConfig};
use std::cell::Cell;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;

const RESTRICTED: &str = "Running is off in restricted mode. Trust the project to run configurations.";

struct RunTab {
    view: Entity<TermView>,
    id: Rc<Cell<Option<RunId>>>,
    sink: Sink,
    config: RunConfig,
    serial: usize,
    exit: Option<Option<i32>>,
}

pub struct Run {
    workspace: WeakEntity<Workspace>,
    backend: Backend,
    configs: Vec<RunConfig>,
    selected: Option<String>,
    message: Option<String>,
    tabs: Vec<RunTab>,
    active: usize,
    serial: usize,
    /// Exits that arrived before `run_start` returned the id.
    early: Vec<(RunId, Option<i32>)>,
    key: Option<(PathBuf, bool)>,
    _events: Subscription,
}

impl EventEmitter<()> for Run {}

impl Run {
    pub fn new(workspace: WeakEntity<Workspace>, cx: &mut Context<Self>) -> Self {
        let backend = Backend::get(cx);
        let events = cx.subscribe(&backend.events.clone(), |this, _, event: &BackendEvent, cx| {
            if let BackendEvent::Ide(IdeEvent::RunExited { run, code }) = event {
                this.exited(*run, *code, cx);
            }
        });
        Self {
            workspace,
            backend,
            configs: Vec::new(),
            selected: None,
            message: None,
            tabs: Vec::new(),
            active: 0,
            serial: 0,
            early: Vec::new(),
            key: None,
            _events: events,
        }
    }

    /// The configuration the picker shows; the debugger starts from it too.
    pub fn selected_config(&self) -> Option<&RunConfig> {
        let id = self.selected.as_ref()?;
        self.configs.iter().find(|c| &c.id == id)
    }

    pub fn configs(&self) -> &[RunConfig] {
        &self.configs
    }

    pub fn message(&self) -> Option<&str> {
        self.message.as_deref()
    }

    pub fn tab_count(&self) -> usize {
        self.tabs.len()
    }

    pub fn view(&self, tab: usize) -> Option<&Entity<TermView>> {
        self.tabs.get(tab).map(|t| &t.view)
    }

    pub fn exit_code(&self, tab: usize) -> Option<Option<i32>> {
        self.tabs.get(tab).and_then(|t| t.exit)
    }

    pub fn run_id(&self, tab: usize) -> Option<RunId> {
        self.tabs.get(tab).and_then(|t| t.id.get())
    }

    pub fn select(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.configs.iter().any(|c| c.id == id) {
            self.selected = Some(id.to_owned());
            cx.emit(());
            cx.notify();
        }
    }

    pub fn is_running(&self, config_id: &str) -> bool {
        self.tabs.iter().any(|t| t.config.id == config_id && t.exit.is_none())
    }

    fn trusted(&self, cx: &App) -> bool {
        self.workspace.read_with(cx, |w, _| w.project().is_some_and(|p| p.trusted)).unwrap_or(false)
    }

    fn tell(&self, text: String, cx: &mut Context<Self>) {
        let workspace = self.workspace.clone();
        cx.spawn(async move |_, cx| {
            workspace.update(cx, |w, cx| w.notify(crate::prompt::Level::Error, text, cx)).ok();
        })
        .detach();
    }

    /// Reloads the list when the project or its trust changed.
    pub fn sync(&mut self, cx: &mut Context<Self>) {
        let key = self.workspace.read_with(cx, |w, _| w.project().map(|p| (p.root.clone(), p.trusted))).ok().flatten();
        if key == self.key {
            return;
        }
        let project_changed = self.key.as_ref().map(|k| &k.0) != key.as_ref().map(|k| &k.0);
        self.key = key;
        if project_changed {
            while !self.tabs.is_empty() {
                self.close_tab(0, cx);
            }
        }
        self.reload(cx);
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        if !self.trusted(cx) {
            self.configs.clear();
            self.selected = None;
            self.message = self.key.is_some().then(|| RESTRICTED.to_owned());
            cx.emit(());
            cx.notify();
            return;
        }
        self.message = None;
        let task = self.backend.call_trusted(cx, |host| async move { ops::run::run_configs(&host, WINDOW).await });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(configs) => {
                        let keep = this.selected.clone().filter(|id| configs.iter().any(|c| &c.id == id));
                        this.selected = keep.or_else(|| configs.first().map(|c| c.id.clone()));
                        this.configs = configs;
                    }
                    Err(e) => this.message = Some(e.message),
                }
                cx.emit(());
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Stores `config` as a user configuration (a detected one it replaces stays hidden behind it).
    pub fn save(&mut self, mut config: RunConfig, cx: &mut Context<Self>) {
        config.detected = false;
        let mut user: Vec<RunConfig> = self.configs.iter().filter(|c| !c.detected).cloned().collect();
        match user.iter_mut().find(|c| c.id == config.id) {
            Some(slot) => *slot = config.clone(),
            None => user.push(config.clone()),
        }
        self.selected = Some(config.id);
        let task = self
            .backend
            .call_trusted(cx, move |host| async move { ops::run::run_save_configs(&host, WINDOW, user, None).await });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| match result {
                Ok(()) => this.reload(cx),
                Err(e) => this.tell(format!("Cannot save the configuration: {}", e.message), cx),
            })
            .ok();
        })
        .detach();
    }

    pub fn run_selected(&mut self, cx: &mut Context<Self>) {
        match self.selected_config().cloned() {
            Some(config) => self.start(config, cx),
            None if !self.trusted(cx) => self.tell(RESTRICTED.into(), cx),
            None => self.tell("No run configuration selected.".into(), cx),
        }
    }

    pub fn start(&mut self, config: RunConfig, cx: &mut Context<Self>) {
        if !self.trusted(cx) {
            self.message = Some(RESTRICTED.into());
            self.tell(RESTRICTED.into(), cx);
            cx.notify();
            return;
        }
        let pty = config.extras.emulate_terminal;
        let id = Rc::new(Cell::new(None::<RunId>));
        let (sink, feed) = pipe();
        let view = self.output_view(id.clone(), feed, pty, cx);
        self.serial += 1;
        let serial = self.serial;
        let tab = RunTab {
            view: view.clone(),
            id: id.clone(),
            sink: sink.clone(),
            config: config.clone(),
            serial,
            exit: None,
        };
        // A finished run of the same configuration is replaced; a running one is left alone.
        let reuse = self.tabs.iter().position(|t| t.config.id == config.id && t.exit.is_some());
        match reuse {
            Some(i) => {
                self.tabs[i] = tab;
                self.active = i;
            }
            None => {
                self.tabs.push(tab);
                self.active = self.tabs.len() - 1;
            }
        }
        let output = sink.clone();
        let started = self.backend.call_trusted(cx, move |host| async move {
            let channel = Channel::new(move |chunk: OutputChunk| output.send(render_chunk(chunk, pty)));
            ops::run::run_start(&host, WINDOW, config, channel, None).await
        });
        cx.spawn(async move |this, cx| {
            let result = started.await;
            this.update(cx, |this, cx| match result {
                Ok(info) => {
                    id.set(Some(info.id));
                    if let Some(i) = this.early.iter().position(|(run, _)| *run == info.id) {
                        let (run, code) = this.early.remove(i);
                        this.exited(run, code, cx);
                    }
                    if info.pty {
                        let (cols, rows) = view.read(cx).size();
                        this.backend
                            .call_trusted(
                                cx,
                                move |host| async move { ops::run::run_resize(&host, info.id, cols, rows) },
                            )
                            .detach();
                    }
                    cx.notify();
                }
                Err(e) => {
                    sink.try_send(format!("\x1b[31m{}\x1b[0m\r\n", e.message));
                    if let Some(tab) = this.tabs.iter_mut().find(|t| t.serial == serial) {
                        tab.exit = Some(None);
                    }
                    this.tell(format!("Cannot run: {}", e.message), cx);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn output_view(
        &self,
        id: Rc<Cell<Option<RunId>>>,
        feed: Feed,
        pty: bool,
        cx: &mut Context<Self>,
    ) -> Entity<TermView> {
        let backend = self.backend.clone();
        let resize_id = id.clone();
        let resize_backend = backend.clone();
        cx.new(|cx| {
            let mut view = TermView::new(
                Box::new(move |text, cx| {
                    if let Some(id) = id.get() {
                        backend
                            .call_trusted(cx, move |host| async move { ops::run::run_stdin(&host, id, text) })
                            .detach();
                    }
                }),
                Box::new(move |cols, rows, cx| {
                    if let Some(id) = resize_id.get().filter(|_| pty) {
                        resize_backend
                            .call_trusted(cx, move |host| async move { ops::run::run_resize(&host, id, cols, rows) })
                            .detach();
                    }
                }),
                !pty,
                cx,
            );
            view.attach(feed, cx);
            view
        })
    }

    fn exited(&mut self, run: RunId, code: Option<i32>, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id.get() == Some(run)) else {
            self.early.push((run, code));
            return;
        };
        tab.exit = Some(code);
        let text = match code {
            Some(code) => format!("\r\n\x1b[2mProcess finished with exit code {code}\x1b[0m\r\n"),
            None => "\r\n\x1b[2mProcess finished\x1b[0m\r\n".into(),
        };
        tab.sink.try_send(text);
        cx.emit(());
        cx.notify();
    }

    pub fn stop(&mut self, tab: usize, cx: &mut Context<Self>) {
        if let Some(id) = self.tabs.get(tab).filter(|t| t.exit.is_none()).and_then(|t| t.id.get()) {
            self.backend.call(cx, move |host| async move { ops::run::run_stop(&host, WINDOW, id) }).detach();
        }
    }

    pub fn stop_selected(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.selected.clone() else { return };
        if let Some(i) = self.tabs.iter().rposition(|t| t.config.id == id && t.exit.is_none()) {
            self.stop(i, cx);
        }
    }

    pub fn close_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.tabs.len() {
            return;
        }
        self.stop(index, cx);
        self.tabs.remove(index);
        self.active = self.active.min(self.tabs.len().saturating_sub(1));
        cx.emit(());
        cx.notify();
    }
}

/// Plain output has no line discipline, so its newlines become CR LF; stderr and system lines are colored.
fn render_chunk(chunk: OutputChunk, pty: bool) -> String {
    let lines = |text: String| if pty { text } else { text.replace("\r\n", "\n").replace('\n', "\r\n") };
    match chunk {
        OutputChunk::Stdout { text } => lines(text),
        OutputChunk::Stderr { text } => format!("\x1b[31m{}\x1b[0m", lines(text)),
        OutputChunk::System { text } => {
            let text = lines(text);
            let end = if text.ends_with('\n') { "" } else { "\r\n" };
            format!("\x1b[2m{text}\x1b[0m{end}")
        }
    }
}

impl Render for Run {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let tabs = self.tabs.iter().enumerate().map(|(i, tab)| {
            let label = match tab.exit {
                Some(Some(code)) => format!("{} (exit {code})", tab.config.name),
                Some(None) => format!("{} (finished)", tab.config.name),
                None => tab.config.name.clone(),
            };
            div()
                .flex()
                .flex_row()
                .items_center()
                .child(Button::new(("run-tab", i)).ghost().small().selected(i == self.active).label(label).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.active = i;
                        cx.notify();
                    }),
                ))
                .child(
                    Button::new(("run-close", i))
                        .ghost()
                        .small()
                        .label("\u{00d7}")
                        .on_click(cx.listener(move |this, _, _, cx| this.close_tab(i, cx))),
                )
        });
        let active = self.tabs.get(self.active);
        let running = active.is_some_and(|t| t.exit.is_none());
        let rerun = active.map(|t| t.config.clone());
        let empty = self.message.clone().unwrap_or_else(|| "Pick a configuration and press Run.".into());
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .border_b_1()
                    .border_color(theme.border)
                    .children(tabs)
                    .child(div().flex_1())
                    .when_some(rerun, |d, config| {
                        d.child(
                            Button::new("run-rerun")
                                .ghost()
                                .small()
                                .label("Rerun")
                                .disabled(running)
                                .on_click(cx.listener(move |this, _, _, cx| this.start(config.clone(), cx))),
                        )
                        .child(
                            Button::new("run-stop")
                                .ghost()
                                .small()
                                .label("Stop")
                                .disabled(!running)
                                .on_click(cx.listener(|this, _, _, cx| this.stop(this.active, cx))),
                        )
                    }),
            )
            .child(div().flex_1().min_h_0().p_1().map(|d| match active {
                Some(tab) => d.child(tab.view.clone()),
                None => d.text_color(theme.muted_foreground).child(empty),
            }))
    }
}

#[derive(Clone)]
struct Item {
    id: String,
    name: SharedString,
}

impl SelectItem for Item {
    type Value = String;

    fn title(&self) -> SharedString {
        self.name.clone()
    }

    fn value(&self) -> &String {
        &self.id
    }
}

/// The title bar widget: configuration picker, Run, Stop, Debug, and the editor dialog.
pub struct RunBar {
    run: Entity<Run>,
    select: Entity<SelectState<Vec<Item>>>,
    workspace: WeakEntity<Workspace>,
    form: Option<Entity<ConfigForm>>,
    _subscriptions: Vec<Subscription>,
}

impl RunBar {
    pub fn new(
        run: Entity<Run>,
        workspace: WeakEntity<Workspace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let select = cx.new(|cx| SelectState::new(Vec::<Item>::new(), None, window, cx));
        let subscriptions = vec![
            cx.subscribe_in(&select, window, |this, _, event: &SelectEvent<Vec<Item>>, _, cx| {
                if let SelectEvent::Confirm(Some(id)) = event {
                    this.run.update(cx, |run, cx| run.select(id, cx));
                }
            }),
            cx.observe_in(&run, window, |this, run, window, cx| {
                let (items, selected) = {
                    let run = run.read(cx);
                    let items: Vec<Item> =
                        run.configs().iter().map(|c| Item { id: c.id.clone(), name: c.name.clone().into() }).collect();
                    (items, run.selected_config().map(|c| c.id.clone()))
                };
                this.select.update(cx, |s, cx| {
                    s.set_items(items, window, cx);
                    if let Some(id) = &selected {
                        s.set_selected_value(id, window, cx);
                    }
                });
                cx.notify();
            }),
        ];
        Self { run, select, workspace, form: None, _subscriptions: subscriptions }
    }

    pub fn run(&self) -> &Entity<Run> {
        &self.run
    }

    pub fn form(&self) -> Option<&Entity<ConfigForm>> {
        self.form.as_ref()
    }

    fn show_output(&self, cx: &mut Context<Self>) {
        self.workspace.update(cx, |w, cx| w.show_tool(ToolId::Run, cx)).ok();
    }

    pub fn start(&mut self, cx: &mut Context<Self>) {
        self.show_output(cx);
        self.run.update(cx, |run, cx| run.run_selected(cx));
    }

    /// Opens the editor dialog on the selected configuration, or on a blank one.
    pub fn edit(&mut self, blank: bool, window: &mut Window, cx: &mut Context<Self>) {
        let base = if blank { None } else { self.run.read(cx).selected_config().cloned() };
        let form = cx.new(|cx| ConfigForm::new(base, window, cx));
        self.form = Some(form.clone());
        let run = self.run.clone();
        window.open_dialog(cx, move |dialog, _, _| {
            let (save_form, save_run) = (form.clone(), run.clone());
            dialog.title("Run configuration").child(form.clone()).footer(
                DialogFooter::new()
                    .child(Button::new("cfg-cancel").label("Cancel").on_click(|_, window, cx| window.close_dialog(cx)))
                    .child(Button::new("cfg-save").primary().label("Save").on_click(move |_, window, cx| {
                        let config = save_form.read(cx).config(cx);
                        if !config.name.trim().is_empty() && !config.command.trim().is_empty() {
                            save_run.update(cx, |run, cx| run.save(config, cx));
                            window.close_dialog(cx);
                        }
                    })),
            )
        });
    }
}

impl Render for RunBar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.run.update(cx, |run, cx| run.sync(cx));
        Debugger::get(cx).update(cx, |d, cx| d.sync(cx));
        let run = self.run.read(cx);
        let selected = run.selected_config().map(|c| c.id.clone());
        let running = selected.as_deref().is_some_and(|id| run.is_running(id));
        let has_any = !run.configs().is_empty();
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .child(div().w(px(180.)).child(Select::new(&self.select).placeholder("No configurations").small()))
            .child(
                Button::new("run-start")
                    .primary()
                    .small()
                    .label("Run")
                    .on_click(cx.listener(|this, _, _, cx| this.start(cx))),
            )
            .child(
                div().debug_selector(|| "run-debug".into()).child(
                    // Not a listener: the debugger reads this bar, which must not be in an update then.
                    Button::new("run-debug")
                        .ghost()
                        .small()
                        .label("Debug")
                        .on_click(|_, _, cx| Debugger::get(cx).update(cx, |d, cx| d.start(cx))),
                ),
            )
            .child(
                Button::new("run-stop-bar")
                    .ghost()
                    .small()
                    .label("Stop")
                    .disabled(!running)
                    .on_click(cx.listener(|this, _, _, cx| this.run.update(cx, |run, cx| run.stop_selected(cx)))),
            )
            .child(
                Button::new("run-edit")
                    .ghost()
                    .small()
                    .label("Edit\u{2026}")
                    .disabled(!has_any)
                    .on_click(cx.listener(|this, _, window, cx| this.edit(false, window, cx))),
            )
            .child(
                Button::new("run-new")
                    .ghost()
                    .small()
                    .label("New\u{2026}")
                    .on_click(cx.listener(|this, _, window, cx| this.edit(true, window, cx))),
            )
    }
}

pub struct ConfigForm {
    base: Option<RunConfig>,
    pub name: Entity<InputState>,
    pub command: Entity<InputState>,
    pub args: Entity<InputState>,
    pub cwd: Entity<InputState>,
    pub env: Entity<InputState>,
}

impl ConfigForm {
    fn new(base: Option<RunConfig>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let text = |value: String, placeholder: &'static str, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| InputState::new(window, cx).placeholder(placeholder).default_value(value))
        };
        let b = base.as_ref();
        let name = text(b.map(|c| c.name.clone()).unwrap_or_default(), "Name", window, cx);
        let command = text(b.map(|c| c.command.clone()).unwrap_or_default(), "Command", window, cx);
        let args = text(b.map(|c| c.args.join(" ")).unwrap_or_default(), "Arguments, separated by spaces", window, cx);
        let cwd = text(
            b.and_then(|c| c.cwd.clone()).map(|p| p.0.display().to_string()).unwrap_or_default(),
            "Working directory (project root when empty)",
            window,
            cx,
        );
        let env = text(
            b.map(|c| c.env.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(" ")).unwrap_or_default(),
            "Environment: KEY=VALUE, separated by spaces",
            window,
            cx,
        );
        name.update(cx, |s, cx| s.focus(window, cx));
        Self { base, name, command, args, cwd, env }
    }

    /// The configuration the fields describe; everything the form does not show stays as it was.
    pub fn config(&self, cx: &App) -> RunConfig {
        let value = |s: &Entity<InputState>| s.read(cx).value().to_string();
        let env: BTreeMap<String, String> = value(&self.env)
            .split_whitespace()
            .filter_map(|pair| pair.split_once('=').map(|(k, v)| (k.to_owned(), v.to_owned())))
            .collect();
        let cwd = Some(value(&self.cwd).trim().to_owned()).filter(|c| !c.is_empty()).map(Into::into);
        let args = value(&self.args).split_whitespace().map(str::to_owned).collect();
        let (name, command) = (value(&self.name).trim().to_owned(), value(&self.command).trim().to_owned());
        match &self.base {
            Some(base) => RunConfig { name, command, args, cwd, env, ..base.clone() },
            None => RunConfig {
                id: format!(
                    "user:{:x}",
                    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos())
                ),
                name,
                kind: "shell".into(),
                command,
                args,
                cwd,
                env,
                detected: false,
                is_test: false,
                debug_adapter: None,
                allow_parallel: false,
                extras: Default::default(),
            },
        }
    }
}

impl Render for ConfigForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let row = |label: &'static str, state: &Entity<InputState>| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .child(div().w(px(110.)).text_color(cx.theme().muted_foreground).child(label))
                .child(div().flex_1().child(Input::new(state)))
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(row("Name", &self.name))
            .child(row("Command", &self.command))
            .child(row("Arguments", &self.args))
            .child(row("Working dir", &self.cwd))
            .child(row("Environment", &self.env))
    }
}
