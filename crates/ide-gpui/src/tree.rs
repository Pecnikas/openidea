//! The project tree: directories load one level at a time and reload when the host reports a change.

use crate::backend::{Backend, BackendEvent};
use crate::editor::EditorArea;
use crate::icons;
use crate::prompt::{Choice, Level, Overlay, Prompt};
use crate::theme::{self, metrics};
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_core::IdeEvent;
use ide_host::ops;
use ide_workspace::roots::SourceFolder;
use ide_vcs::{ChangeKind, FileStatus};
use ide_vfs::{EntryKind, FileEntry};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

actions!(tree, [Open, Rename, Delete, Up, Down]);

pub enum TreeEvent {
    Open(PathBuf),
}

impl EventEmitter<TreeEvent> for Tree {}

struct Row {
    path: PathBuf,
    name: String,
    depth: usize,
    dir: bool,
    dimmed: bool,
    kind: icons::FolderKind,
}

pub(crate) fn status_colour(kind: ChangeKind, p: &theme::Palette) -> Hsla {
    match kind {
        ChangeKind::Added => p.vcs_added,
        ChangeKind::Modified | ChangeKind::Renamed => p.vcs_modified,
        ChangeKind::Deleted => p.vcs_deleted,
        ChangeKind::Untracked => p.vcs_untracked,
        ChangeKind::Ignored => p.vcs_ignored,
        ChangeKind::Conflicted => p.vcs_conflict,
    }
}

/// The icon kind of a project folder from the effective roots: a marked root, a folder inside an
/// excluded one, a folder holding a build file (module, Maven root), else plain.
pub fn folder_kind(rel: &str, roots: &[SourceFolder], excluded: bool) -> icons::FolderKind {
    use ide_workspace::roots::RootKind;
    let inside = |root: &str| root.is_empty() || rel == root || rel.strip_prefix(root).is_some_and(|r| r.starts_with('/'));
    if let Some(exact) = roots.iter().find(|r| r.path == rel && !r.path.is_empty()) {
        return match exact.kind {
            RootKind::Source => icons::FolderKind::Source,
            RootKind::Test => icons::FolderKind::Test,
            RootKind::Resources | RootKind::TestResources => icons::FolderKind::Resources,
            RootKind::Excluded => icons::FolderKind::Excluded,
        };
    }
    if excluded || roots.iter().any(|r| r.kind == RootKind::Excluded && !r.path.is_empty() && inside(&r.path)) {
        return icons::FolderKind::Excluded;
    }
    let builds = |d: &str| {
        let prefix = if d.is_empty() { String::new() } else { format!("{d}/") };
        roots.iter().any(|r| {
            r.detected_from.as_deref().is_some_and(|b| {
                b.strip_prefix(&prefix).is_some_and(|name| {
                    name == "pom.xml" || name.starts_with("build.gradle") || name.starts_with("settings.gradle")
                })
            })
        })
    };
    if !rel.is_empty() && builds(rel) { icons::FolderKind::Module } else { icons::FolderKind::Plain }
}

/// The status a folder shows: that of the most important change below it.
fn folder_status(status: &HashMap<PathBuf, ChangeKind>) -> HashMap<PathBuf, ChangeKind> {
    let rank = |k: ChangeKind| match k {
        ChangeKind::Conflicted => 3,
        ChangeKind::Modified | ChangeKind::Renamed | ChangeKind::Deleted => 2,
        ChangeKind::Added => 1,
        _ => 0,
    };
    let mut dirs: HashMap<PathBuf, ChangeKind> = HashMap::new();
    for (path, kind) in status {
        for dir in path.ancestors().skip(1) {
            let slot = dirs.entry(dir.to_path_buf()).or_insert(*kind);
            if rank(*kind) > rank(*slot) {
                *slot = *kind;
            }
        }
    }
    dirs
}

pub struct Tree {
    root: Option<PathBuf>,
    children: HashMap<PathBuf, Vec<FileEntry>>,
    expanded: HashSet<PathBuf>,
    selected: Option<PathBuf>,
    rows: Vec<Row>,
    status: HashMap<PathBuf, ChangeKind>,
    dirs: HashMap<PathBuf, ChangeKind>,
    roots: Vec<SourceFolder>,
    focus: FocusHandle,
    overlay: Entity<Overlay>,
    editors: Entity<EditorArea>,
    backend: Backend,
    scroll: UniformListScrollHandle,
    _subscription: Subscription,
}

impl Tree {
    pub fn new(
        overlay: Entity<Overlay>,
        editors: Entity<EditorArea>,
        backend: Backend,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscription = cx.subscribe_in(&backend.events.clone(), window, |this, _, event, window, cx| {
            if matches!(event, BackendEvent::Ide(IdeEvent::ProjectRootsChanged { .. })) {
                this.load_roots(cx);
            }
            if let BackendEvent::Ide(IdeEvent::FsChanged { created, modified, removed, .. }) = event {
                let changed: HashSet<PathBuf> = created
                    .iter()
                    .chain(modified)
                    .chain(removed)
                    .filter_map(|p| p.parent().map(Path::to_path_buf))
                    .collect();
                let stale: Vec<PathBuf> = this.children.keys().filter(|dir| changed.contains(*dir)).cloned().collect();
                for dir in stale {
                    this.load(dir, window, cx);
                }
            }
        });
        Self {
            root: None,
            children: HashMap::new(),
            expanded: HashSet::new(),
            selected: None,
            rows: Vec::new(),
            status: HashMap::new(),
            dirs: HashMap::new(),
            roots: Vec::new(),
            focus: cx.focus_handle(),
            overlay,
            editors,
            backend,
            scroll: UniformListScrollHandle::new(),
            _subscription: subscription,
        }
    }

    pub fn set_root(&mut self, root: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        self.children.clear();
        self.expanded.clear();
        self.selected = None;
        self.root = root.clone();
        self.roots.clear();
        if let Some(root) = root {
            self.expanded.insert(root.clone());
            self.load(root, window, cx);
            self.load_roots(cx);
        }
        self.rebuild();
        cx.notify();
    }

    pub fn selected(&self) -> Option<&Path> {
        self.selected.as_deref()
    }

    pub fn select(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.selected = Some(path);
        cx.notify();
    }

    pub fn is_loaded(&self, dir: &Path) -> bool {
        self.children.contains_key(dir)
    }

    pub fn visible(&self) -> Vec<String> {
        self.rows.iter().map(|r| r.name.clone()).collect()
    }

    fn load(&mut self, dir: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let task = self.backend.call(cx, {
            let dir = dir.clone();
            move |host, w| async move { ops::fs::fs_read_dir(&host, &w, dir).await }
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(mut entries) => {
                        entries.sort_by(|a, b| {
                            let dirs =
                                |e: &FileEntry| e.kind != EntryKind::Dir && e.target_kind != Some(EntryKind::Dir);
                            dirs(a).cmp(&dirs(b)).then_with(|| ide_vfs::natural_cmp(&a.name, &b.name))
                        });
                        this.children.insert(dir, entries);
                    }
                    Err(e) => {
                        let message = format!("Cannot read {}: {}", dir.display(), e.message);
                        this.overlay.update(cx, |o, cx| o.notify(Level::Error, message, cx));
                        this.children.remove(&dir);
                        this.expanded.remove(&dir);
                    }
                }
                this.rebuild();
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Colours the names of the files git reports as changed.
    pub fn set_status(&mut self, changes: &[FileStatus], cx: &mut Context<Self>) {
        let status: HashMap<PathBuf, ChangeKind> =
            changes.iter().filter_map(|c| Some((c.path.to_path_buf(), c.unstaged.or(c.staged)?))).collect();
        if status != self.status {
            let dirs = folder_status(&status);
            self.dirs = dirs;
            self.status = status;
            cx.notify();
        }
    }

    fn load_roots(&mut self, cx: &mut Context<Self>) {
        let task = self.backend.call(cx, |host, w| async move { ide_host::ops::project::project_roots(&host, &w) });
        cx.spawn(async move |this, cx| {
            if let Ok(found) = task.await {
                this.update(cx, |this, cx| {
                    this.roots = found.roots;
                    this.rebuild();
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    pub fn folder_kinds(&self) -> Vec<(String, icons::FolderKind)> {
        self.rows.iter().filter(|r| r.dir).map(|r| (r.name.clone(), r.kind)).collect()
    }

    pub fn dir_status(&self, dir: &Path) -> Option<ChangeKind> {
        self.dirs.get(dir).copied()
    }

    fn rebuild(&mut self) {
        let mut rows = Vec::new();
        if let Some(root) = &self.root {
            self.walk(root, 0, &mut rows);
        }
        self.rows = rows;
    }

    fn walk(&self, dir: &Path, depth: usize, rows: &mut Vec<Row>) {
        for entry in self.children.get(dir).into_iter().flatten() {
            let path = entry.path.to_path_buf();
            let is_dir = entry.kind == EntryKind::Dir || entry.target_kind == Some(EntryKind::Dir);
            rows.push(Row {
                path: path.clone(),
                name: entry.name.clone(),
                depth,
                dir: is_dir,
                dimmed: entry.ignored || entry.excluded || entry.hidden,
                kind: if is_dir {
                    let rel = self.root.as_deref().and_then(|r| path.strip_prefix(r).ok()).map_or_else(String::new, |r| r.to_string_lossy().replace('\\', "/"));
                    folder_kind(&rel, &self.roots, entry.excluded)
                } else {
                    icons::FolderKind::Plain
                },
            });
            if is_dir && self.expanded.contains(&path) {
                self.walk(&path, depth + 1, rows);
            }
        }
    }

    fn toggle(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if !self.expanded.remove(&path) {
            self.expanded.insert(path.clone());
            if !self.children.contains_key(&path) {
                self.load(path, window, cx);
            }
        }
        self.rebuild();
        cx.notify();
    }

    fn activate(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.rows.get(index) else { return };
        let (path, dir) = (row.path.clone(), row.dir);
        self.selected = Some(path.clone());
        if dir {
            self.toggle(path, window, cx);
        } else {
            cx.emit(TreeEvent::Open(path));
        }
    }

    fn open_selected(&mut self, _: &Open, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(i) = self.selected.as_ref().and_then(|s| self.rows.iter().position(|r| &r.path == s)) {
            self.activate(i, window, cx);
        }
    }

    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.rows.is_empty() {
            return;
        }
        let current = self.selected.as_ref().and_then(|s| self.rows.iter().position(|r| &r.path == s));
        let next = current.map_or(0, |i| (i as isize + delta).clamp(0, self.rows.len() as isize - 1) as usize);
        self.selected = Some(self.rows[next].path.clone());
        self.scroll.scroll_to_item(next, ScrollStrategy::Nearest);
        cx.notify();
    }

    /// Where a new item goes: the selected folder, the selected file's folder, or the project root.
    fn target_dir(&self) -> Option<PathBuf> {
        let selected = self.selected.as_ref()?;
        let row = self.rows.iter().find(|r| &r.path == selected);
        match row {
            Some(r) if r.dir => Some(r.path.clone()),
            _ => selected.parent().map(Path::to_path_buf),
        }
        .or_else(|| self.root.clone())
    }

    pub fn new_item(&mut self, folder: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dir) = self.target_dir().or_else(|| self.root.clone()) else { return };
        let this = cx.entity();
        let prompt = Prompt {
            title: if folder { "New folder".into() } else { "New file".into() },
            body: format!("Create in {}", dir.display()),
            input: Some(String::new()),
            choices: vec![
                Choice::new("Create", move |name, window, cx| {
                    let name = name.unwrap_or_default().trim().to_owned();
                    this.update(cx, |t, cx| t.create(dir, name, folder, window, cx));
                })
                .primary(),
                Choice::cancel(),
            ],
        };
        self.overlay.update(cx, |o, cx| o.ask(prompt, window, cx));
    }

    fn create(&mut self, dir: PathBuf, name: String, folder: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(message) = valid_name(&name) {
            return self.overlay.update(cx, |o, cx| o.notify(Level::Error, message, cx));
        }
        let path = dir.join(&name);
        let task = self.backend.call(cx, {
            let path = path.clone();
            move |host, w| async move {
                if path.exists() {
                    return Err(ide_core::IdeError::new(
                        ide_core::error::ErrorKind::AlreadyExists,
                        format!("{} already exists", path.display()),
                    ));
                }
                if folder { ops::fs::fs_create_dir(path) } else { ops::fs::fs_create_file(&host, &w, path) }
            }
        });
        self.after(task, dir.clone(), window, cx, move |this, window, cx| {
            this.expanded.insert(dir.clone());
            this.selected = Some(path.clone());
            this.load(dir, window, cx);
            if !folder {
                cx.emit(TreeEvent::Open(path));
            }
        });
    }

    fn after(
        &mut self,
        task: Task<ide_core::IdeResult<()>>,
        reload: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| match result {
                Ok(()) => done(this, window, cx),
                Err(e) => {
                    this.overlay.update(cx, |o, cx| o.notify(Level::Error, e.message, cx));
                    this.load(reload, window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn selected_item(&self, cx: &mut Context<Self>) -> Option<PathBuf> {
        let path = self.selected.clone().filter(|p| Some(p) != self.root.as_ref());
        if path.is_none() {
            self.overlay.update(cx, |o, cx| o.notify(Level::Info, "Select a file or folder first", cx));
        }
        path
    }

    fn blocked_by_unsaved(&self, path: &Path, cx: &mut Context<Self>) -> bool {
        let blocked = self.editors.read(cx).dirty_under(path, cx);
        if blocked {
            self.overlay
                .update(cx, |o, cx| o.notify(Level::Warning, "Save or close the unsaved files in it first", cx));
        }
        blocked
    }

    pub fn rename_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.selected_item(cx) else { return };
        if self.blocked_by_unsaved(&path, cx) {
            return;
        }
        let this = cx.entity();
        let current = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let prompt = Prompt {
            title: "Rename".into(),
            body: path.display().to_string(),
            input: Some(current),
            choices: vec![
                Choice::new("Rename", move |name, window, cx| {
                    let name = name.unwrap_or_default().trim().to_owned();
                    this.update(cx, |t, cx| t.rename(path, name, window, cx));
                })
                .primary(),
                Choice::cancel(),
            ],
        };
        self.overlay.update(cx, |o, cx| o.ask(prompt, window, cx));
    }

    fn rename(&mut self, from: PathBuf, name: String, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(message) = valid_name(&name) {
            return self.overlay.update(cx, |o, cx| o.notify(Level::Error, message, cx));
        }
        let Some(parent) = from.parent().map(Path::to_path_buf) else { return };
        let to = parent.join(&name);
        if to == from {
            return;
        }
        let task = self.backend.call(cx, {
            let (from, to) = (from.clone(), to.clone());
            move |host, w| async move {
                if to.exists() {
                    return Err(ide_core::IdeError::new(
                        ide_core::error::ErrorKind::AlreadyExists,
                        format!("{} already exists", to.display()),
                    ));
                }
                ops::fs::fs_rename(&host, &w, from, to).await
            }
        });
        let editors = self.editors.clone();
        self.after(task, parent.clone(), window, cx, move |this, window, cx| {
            editors.update(cx, |a, cx| a.forget_under(&from, window, cx));
            this.selected = Some(to);
            this.load(parent, window, cx);
        });
    }

    pub fn delete_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.selected_item(cx) else { return };
        if self.blocked_by_unsaved(&path, cx) {
            return;
        }
        let this = cx.entity();
        let prompt = Prompt {
            title: format!(
                "Delete {}?",
                path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
            ),
            body: "It moves to the trash.".into(),
            input: None,
            choices: vec![
                Choice::new("Delete", move |_, window, cx| this.update(cx, |t, cx| t.delete(path, window, cx)))
                    .danger(),
                Choice::cancel(),
            ],
        };
        self.overlay.update(cx, |o, cx| o.ask(prompt, window, cx));
    }

    fn delete(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let Some(parent) = path.parent().map(Path::to_path_buf) else { return };
        let task = self.backend.call(cx, {
            let path = path.clone();
            move |host, w| async move { ops::fs::fs_delete(&host, &w, path).await }
        });
        let editors = self.editors.clone();
        self.after(task, parent.clone(), window, cx, move |this, window, cx| {
            editors.update(cx, |a, cx| a.forget_under(&path, window, cx));
            this.selected = None;
            this.load(parent, window, cx);
        });
    }
}

fn valid_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\']) {
        return Err("Enter a name without slashes".into());
    }
    Ok(())
}

impl Focusable for Tree {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Tree {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let toolbar = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .gap_1()
            .px(px(8.))
            .pb_1()
            .child(
                Button::new("new-file")
                    .ghost()
                    .small()
                    .label("New file")
                    .on_click(cx.listener(|this, _, window, cx| this.new_item(false, window, cx))),
            )
            .child(
                Button::new("new-folder")
                    .ghost()
                    .small()
                    .label("New folder")
                    .on_click(cx.listener(|this, _, window, cx| this.new_item(true, window, cx))),
            )
            .child(
                Button::new("rename")
                    .ghost()
                    .small()
                    .label("Rename")
                    .on_click(cx.listener(|this, _, window, cx| this.rename_selected(window, cx))),
            )
            .child(
                Button::new("delete")
                    .ghost()
                    .small()
                    .label("Delete")
                    .on_click(cx.listener(|this, _, window, cx| this.delete_selected(window, cx))),
            );
        let list = uniform_list(
            "tree-rows",
            self.rows.len(),
            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                let p = *theme::palette(cx);
                range
                    .filter_map(|i| this.rows.get(i).map(|row| (i, row)))
                    .map(|(i, row)| {
                        let selected = this.selected.as_ref() == Some(&row.path);
                        let open = this.expanded.contains(&row.path);
                        let colour = this.status.get(&row.path).or_else(|| this.dirs.get(&row.path)).map(|k| status_colour(*k, &p));
                        div()
                            .id(("row", i))
                            .h(metrics::ROW)
                            .pl(px(4.) + metrics::TREE_INDENT * row.depth as f32)
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(4.))
                            .cursor_pointer()
                            .when(selected, |d| d.bg(p.selected).rounded(metrics::CONTROL_RADIUS))
                            .when(!selected, |d| d.hover(|d| d.bg(p.hover).rounded(metrics::CONTROL_RADIUS)))
                            .text_color(if row.dimmed { p.fg_subtle } else { colour.unwrap_or(p.fg) })
                            .child(div().size(metrics::ICON).flex_none().when(row.dir, |d| {
                                d.child(icons::icon(
                                    if open { "chevron-down" } else { "chevron-right" },
                                    metrics::ICON,
                                    cx,
                                ))
                            }))
                            .child(if row.dir {
                                icons::folder_icon(row.kind, metrics::ICON, cx)
                            } else {
                                icons::file_icon(&row.name, metrics::ICON, cx)
                            })
                            .child(div().min_w_0().truncate().child(row.name.clone()))
                            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                                if event.click_count() >= 2 || this.rows.get(i).is_some_and(|r| r.dir) {
                                    this.activate(i, window, cx);
                                } else if let Some(row) = this.rows.get(i) {
                                    this.selected = Some(row.path.clone());
                                    cx.notify();
                                }
                            }))
                    })
                    .collect()
            }),
        )
        .track_scroll(&self.scroll)
        .px(px(6.))
        .flex_1();
        let _ = window;
        div()
            .key_context("Tree")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::open_selected))
            .on_action(cx.listener(|this, _: &Rename, window, cx| this.rename_selected(window, cx)))
            .on_action(cx.listener(|this, _: &Delete, window, cx| this.delete_selected(window, cx)))
            .on_action(cx.listener(|this, _: &Up, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &Down, _, cx| this.step(1, cx)))
            .size_full()
            .flex()
            .flex_col()
            .child(toolbar)
            .child(list)
    }
}

#[cfg(test)]
mod folder_tests {
    use super::*;
    use core::prelude::v1::test;
    use icons::FolderKind;
    use ide_workspace::roots::RootKind;

    fn root(path: &str, kind: RootKind, from: Option<&str>) -> SourceFolder {
        SourceFolder { path: path.into(), kind, detected_from: from.map(str::to_owned) }
    }

    #[test]
    fn marked_roots_excluded_folders_and_build_folders_get_their_kinds() {
        let roots = [
            root("app/src/main/java", RootKind::Source, Some("app/pom.xml")),
            root("app/src/test/java", RootKind::Test, Some("app/pom.xml")),
            root("app/src/main/resources", RootKind::Resources, Some("app/pom.xml")),
            root("app/target", RootKind::Excluded, None),
        ];
        let kind = |rel: &str, excluded| folder_kind(rel, &roots, excluded);
        assert_eq!(kind("app/src/main/java", false), FolderKind::Source);
        assert_eq!(kind("app/src/test/java", false), FolderKind::Test);
        assert_eq!(kind("app/src/main/resources", false), FolderKind::Resources);
        assert_eq!(kind("app/target/classes", false), FolderKind::Excluded);
        assert_eq!(kind("docs", true), FolderKind::Excluded);
        assert_eq!(kind("app", false), FolderKind::Module);
        assert_eq!(kind("docs", false), FolderKind::Plain);
    }

    #[test]
    fn a_folder_takes_the_most_important_status_below_it() {
        let status = HashMap::from([
            (PathBuf::from("/p/a/x.rs"), ChangeKind::Untracked),
            (PathBuf::from("/p/a/b/y.rs"), ChangeKind::Modified),
            (PathBuf::from("/p/c/z.rs"), ChangeKind::Added),
        ]);
        let dirs = folder_status(&status);
        assert_eq!(dirs[Path::new("/p/a")], ChangeKind::Modified);
        assert_eq!(dirs[Path::new("/p")], ChangeKind::Modified);
        assert_eq!(dirs[Path::new("/p/c")], ChangeKind::Added);
    }
}
