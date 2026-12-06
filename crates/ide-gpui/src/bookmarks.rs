//! The Bookmarks tool window and the bookmark keys, as `search/bookmarks`: line bookmarks of one default list,
//! each with an optional digit mnemonic (unique), kept per project in the data folder.

use crate::editor::EditorArea;
use crate::prompt::{Choice, Overlay, Prompt};
use crate::theme::{self, metrics};
use crate::{ctxpop, icons};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_core::Pos;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;

actions!(
    bookmarks,
    [
        ToggleBookmark,
        ShowBookmarks,
        ToggleBookmarkWithMnemonic,
        RenameBookmark,
        RenameBookmarkAtCaret,
        DeleteBookmark,
        OpenBookmark,
        ToggleMnemonic0,
        ToggleMnemonic1,
        ToggleMnemonic2,
        ToggleMnemonic3,
        ToggleMnemonic4,
        ToggleMnemonic5,
        ToggleMnemonic6,
        ToggleMnemonic7,
        ToggleMnemonic8,
        ToggleMnemonic9,
        GotoMnemonic0,
        GotoMnemonic1,
        GotoMnemonic2,
        GotoMnemonic3,
        GotoMnemonic4,
        GotoMnemonic5,
        GotoMnemonic6,
        GotoMnemonic7,
        GotoMnemonic8,
        GotoMnemonic9,
    ]
);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Bookmark {
    pub path: PathBuf,
    /// 0-based.
    pub line: u32,
    pub text: String,
    #[serde(default)]
    pub mnemonic: Option<char>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// A bookmarked file or folder.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PathBookmark {
    pub path: PathBuf,
    pub dir: bool,
}

#[derive(Default, Serialize, Deserialize)]
struct Stored {
    items: Vec<Bookmark>,
    #[serde(default)]
    paths: Vec<PathBookmark>,
}

impl Bookmark {
    pub fn label(&self) -> String {
        let text = self.description.as_deref().unwrap_or(&self.text).trim();
        if text.is_empty() { "(empty line)".into() } else { text.to_owned() }
    }
}

fn sorted(mut list: Vec<Bookmark>) -> Vec<Bookmark> {
    list.sort_by(|a, b| a.path.cmp(&b.path).then(a.line.cmp(&b.line)));
    list
}

fn clip(text: &str) -> String {
    text.trim().chars().take(200).collect()
}

/// F3: removes the line's bookmark or adds one.
pub fn toggle(mut list: Vec<Bookmark>, path: &Path, line: u32, text: &str) -> Vec<Bookmark> {
    match list.iter().position(|b| b.path == path && b.line == line) {
        Some(i) => {
            list.remove(i);
            list
        }
        None => {
            list.push(Bookmark { path: path.to_owned(), line, text: clip(text), mnemonic: None, description: None });
            sorted(list)
        }
    }
}

/// Ctrl+Shift+digit: a line that has `mnemonic` loses its bookmark; otherwise the line gets it, taking it from any other.
pub fn toggle_mnemonic(mut list: Vec<Bookmark>, path: &Path, line: u32, text: &str, mnemonic: char) -> Vec<Bookmark> {
    if list.iter().any(|b| b.path == path && b.line == line && b.mnemonic == Some(mnemonic)) {
        list.retain(|b| !(b.path == path && b.line == line));
        return list;
    }
    for b in list.iter_mut().filter(|b| b.mnemonic == Some(mnemonic)) {
        b.mnemonic = None;
    }
    match list.iter_mut().find(|b| b.path == path && b.line == line) {
        Some(b) => b.mnemonic = Some(mnemonic),
        None => list.push(Bookmark {
            path: path.to_owned(),
            line,
            text: clip(text),
            mnemonic: Some(mnemonic),
            description: None,
        }),
    }
    sorted(list)
}

fn file(data: &Path, root: &Path) -> PathBuf {
    data.join("bookmarks").join(format!("{:016x}.json", crate::recovery::hash(&root.display().to_string())))
}

fn write((file, bytes): (PathBuf, Vec<u8>)) {
    let written =
        std::fs::create_dir_all(file.parent().unwrap_or(Path::new("."))).and_then(|_| std::fs::write(&file, bytes));
    if let Err(e) = written {
        tracing::warn!("bookmarks {}: {e}", file.display());
    }
}

/// The bookmarks of the project: what the gutters, the keys and the tool window share.
pub struct Bookmarks {
    data: PathBuf,
    root: Option<PathBuf>,
    items: Vec<Bookmark>,
    paths: Vec<PathBookmark>,
    dirty: bool,
    pending: Option<Task<()>>,
}

const SAVE_AFTER: Duration = Duration::from_millis(400);

impl Drop for Bookmarks {
    fn drop(&mut self) {
        if let Some(job) = self.snapshot() {
            write(job);
        }
    }
}

impl Bookmarks {
    pub fn new(data: PathBuf) -> Self {
        Self { data, root: None, items: Vec::new(), paths: Vec::new(), dirty: false, pending: None }
    }

    pub fn set_root(&mut self, root: Option<PathBuf>, cx: &mut Context<Self>) {
        let stored: Stored = root
            .as_deref()
            .and_then(|r| std::fs::read(file(&self.data, r)).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        (self.items, self.paths) = (stored.items, stored.paths);
        self.root = root;
        cx.notify();
    }

    pub fn items(&self) -> &[Bookmark] {
        &self.items
    }

    pub fn paths(&self) -> &[PathBookmark] {
        &self.paths
    }

    /// The 0-based rows of `path` that carry a bookmark.
    pub fn lines_in(&self, path: &Path) -> Vec<u32> {
        self.items.iter().filter(|b| b.path == path).map(|b| b.line).collect()
    }

    pub fn has_path(&self, path: &Path) -> bool {
        self.paths.iter().any(|b| b.path == path)
    }

    /// What `save` has to write: the file and its bytes.
    fn snapshot(&mut self) -> Option<(PathBuf, Vec<u8>)> {
        let root = self.root.as_ref().filter(|_| std::mem::take(&mut self.dirty))?;
        let stored = Stored { items: self.items.clone(), paths: self.paths.clone() };
        Some((file(&self.data, root), serde_json::to_vec(&stored).unwrap_or_default()))
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        self.dirty = true;
        self.pending = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_AFTER).await;
            let Some(job) = this.update(cx, |this, _| this.snapshot()).ok().flatten() else { return };
            cx.background_executor().spawn(async move { write(job) }).await;
        }));
        cx.notify();
    }

    pub fn toggle(&mut self, path: &Path, line: u32, text: &str, mnemonic: Option<char>, cx: &mut Context<Self>) {
        let items = std::mem::take(&mut self.items);
        self.items = match mnemonic {
            Some(m) => toggle_mnemonic(items, path, line, text, m),
            None => toggle(items, path, line, text),
        };
        self.save(cx);
    }

    /// Adds the file or folder, or removes it when every target is bookmarked already.
    pub fn toggle_paths(&mut self, targets: &[PathBookmark], cx: &mut Context<Self>) {
        if targets.iter().all(|t| self.has_path(&t.path)) {
            self.paths.retain(|p| !targets.iter().any(|t| t.path == p.path));
        } else {
            let new: Vec<PathBookmark> = targets.iter().filter(|t| !self.has_path(&t.path)).cloned().collect();
            self.paths.extend(new);
        }
        self.save(cx);
    }

    pub fn describe(&mut self, path: &Path, line: u32, description: &str, cx: &mut Context<Self>) {
        if let Some(b) = self.items.iter_mut().find(|b| b.path == path && b.line == line) {
            b.description = Some(clip(description)).filter(|d| !d.is_empty());
            self.save(cx);
        }
    }

    pub fn remove_line(&mut self, i: usize, cx: &mut Context<Self>) {
        if i < self.items.len() {
            self.items.remove(i);
            self.save(cx);
        }
    }

    pub fn remove_path(&mut self, i: usize, cx: &mut Context<Self>) {
        if i < self.paths.len() {
            self.paths.remove(i);
            self.save(cx);
        }
    }

    pub fn remove_all(&mut self, cx: &mut Context<Self>) {
        self.items.clear();
        self.paths.clear();
        self.save(cx);
    }

    /// Bookmarks follow their lines through an edit.
    pub fn shift(&mut self, path: &Path, edit: crate::breakpoints::RowEdit, cx: &mut Context<Self>) {
        if !self.items.iter().any(|b| b.path == path) {
            return;
        }
        let before: Vec<(PathBuf, u32)> = self.items.iter().map(|b| (b.path.clone(), b.line)).collect();
        let (mut mine, others): (Vec<_>, Vec<_>) =
            std::mem::take(&mut self.items).into_iter().partition(|b| b.path == path);
        crate::breakpoints::shift_by(&mut mine, edit, |b| &mut b.line);
        self.items = sorted(others.into_iter().chain(mine).collect());
        if self.items.iter().map(|b| (b.path.clone(), b.line)).ne(before) {
            self.save(cx);
        }
    }
}

pub struct BookmarksPanel {
    editors: Entity<EditorArea>,
    store: Entity<Bookmarks>,
    overlay: Entity<Overlay>,
    focus: FocusHandle,
    selected: Option<usize>,
    menu: Option<(usize, Point<Pixels>)>,
    _observe: Subscription,
}

impl BookmarksPanel {
    pub fn new(
        editors: Entity<EditorArea>,
        store: Entity<Bookmarks>,
        overlay: Entity<Overlay>,
        cx: &mut Context<Self>,
    ) -> Self {
        let observe = cx.observe(&store, |this, _, cx| {
            this.selected = None;
            cx.notify();
        });
        Self { editors, store, overlay, focus: cx.focus_handle(), selected: None, menu: None, _observe: observe }
    }

    /// The caret line of the active editor, with its text.
    fn caret(&self, cx: &App) -> Option<(PathBuf, u32, String)> {
        let view = self.editors.read(cx).active()?.read(cx);
        let line = view.cursor(cx).line;
        let text = view.state.read(cx).text().to_string().lines().nth(line as usize).unwrap_or_default().to_owned();
        Some((view.path.clone(), line, text))
    }

    pub fn toggle_at_caret(&mut self, mnemonic: Option<char>, cx: &mut Context<Self>) {
        let Some((path, line, text)) = self.caret(cx) else { return };
        self.store.update(cx, |s, cx| s.toggle(&path, line, &text, mnemonic, cx));
    }

    fn ask_remove_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let store = self.store.clone();
        let prompt = Prompt {
            title: "Remove All Bookmarks".into(),
            body: "Remove all bookmarks of this project?".into(),
            input: None,
            choices: vec![
                Choice::new("Remove All", move |_, _, cx| store.update(cx, |s, cx| s.remove_all(cx))).danger(),
                Choice::cancel(),
            ],
        };
        self.overlay.update(cx, |o, cx| o.ask(prompt, window, cx));
    }

    /// Alt+F3: asks for the mnemonic (0-9, A-Z) of the caret line's bookmark.
    pub fn ask_mnemonic(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((path, line, text)) = self.caret(cx) else { return };
        let store = self.store.clone();
        let prompt = Prompt {
            title: "Bookmark with Mnemonic".into(),
            body: format!("{}:{}  Type 0-9 or A-Z", path.display(), line + 1),
            input: Some(String::new()),
            choices: vec![
                Choice::new("Set", move |value, _, cx| {
                    let m = value.unwrap_or_default().trim().chars().next().map(|c| c.to_ascii_uppercase());
                    if let Some(m) = m.filter(char::is_ascii_alphanumeric) {
                        store.update(cx, |s, cx| s.toggle(&path, line, &text, Some(m), cx));
                    }
                })
                .primary(),
                Choice::cancel(),
            ],
        };
        self.overlay.update(cx, |o, cx| o.ask(prompt, window, cx));
    }

    pub fn rename_at(&mut self, path: PathBuf, line: u32, window: &mut Window, cx: &mut Context<Self>) {
        let Some(b) = self.store.read(cx).items.iter().find(|b| b.path == path && b.line == line).cloned() else {
            return;
        };
        let store = self.store.clone();
        let prompt = Prompt {
            title: "Rename Bookmark".into(),
            body: format!("{}:{}", path.display(), line + 1),
            input: Some(b.label()),
            choices: vec![
                Choice::new("Rename", move |value, _, cx| {
                    let value = value.unwrap_or_default();
                    store.update(cx, |s, cx| s.describe(&path, line, &value, cx));
                })
                .primary(),
                Choice::cancel(),
            ],
        };
        self.overlay.update(cx, |o, cx| o.ask(prompt, window, cx));
    }

    pub fn rename_at_caret(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((path, line, _)) = self.caret(cx) {
            self.rename_at(path, line, window, cx);
        }
    }

    fn rename_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (n, items) = {
            let s = self.store.read(cx);
            (s.paths.len(), s.items.clone())
        };
        if let Some(b) = self.selected.and_then(|i| i.checked_sub(n)).and_then(|i| items.get(i)) {
            self.rename_at(b.path.clone(), b.line, window, cx);
        }
    }

    /// Opens row `i`: paths first, then lines.
    pub fn open(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let s = self.store.read(cx);
        let n = s.paths.len();
        let (path, at) = match i.checked_sub(n) {
            None => (s.paths[i].path.clone(), None),
            Some(k) => match s.items.get(k) {
                Some(b) => (b.path.clone(), Some(Pos::new(b.line, 0))),
                None => return,
            },
        };
        if path.is_dir() {
            return;
        }
        self.editors.update(cx, |e, cx| e.open(path, at, window, cx));
    }

    pub fn goto_mnemonic(&mut self, mnemonic: char, window: &mut Window, cx: &mut Context<Self>) {
        let s = self.store.read(cx);
        if let Some(k) = s.items.iter().position(|b| b.mnemonic == Some(mnemonic)) {
            let i = s.paths.len() + k;
            self.open(i, window, cx);
        }
    }

    fn remove(&mut self, i: usize, cx: &mut Context<Self>) {
        let n = self.store.read(cx).paths.len();
        self.store.update(cx, |s, cx| match i.checked_sub(n) {
            None => s.remove_path(i, cx),
            Some(k) => s.remove_line(k, cx),
        });
    }

    /// The rows of the Cmd+F3 popup: mnemonic or dot, `file:line` and the text.
    pub fn popup_rows(&self, cx: &App) -> Vec<ctxpop::Row> {
        let s = self.store.read(cx);
        let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let files =
            s.paths.iter().enumerate().map(|(i, b)| ctxpop::Row::item(i, format!("\u{2022}  {}", name(&b.path))));
        let lines = s.items.iter().enumerate().map(|(k, b)| {
            let mark = b.mnemonic.map_or("\u{2022}".to_owned(), |m| m.to_string());
            ctxpop::Row::item(s.paths.len() + k, format!("{mark}  {}:{}  {}", name(&b.path), b.line + 1, b.label()))
        });
        files.chain(lines).collect()
    }
}

impl Focusable for BookmarksPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for BookmarksPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *theme::palette(cx);
        let store = self.store.read(cx);
        if store.items.is_empty() && store.paths.is_empty() {
            return div()
                .id("bookmarks-empty")
                .p(px(12.))
                .text_color(p.fg_muted)
                .child("No bookmarks yet. Toggle a line bookmark with F3")
                .into_any_element();
        }
        let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let rows: Vec<AnyElement> = store
            .paths
            .iter()
            .map(|b| (None, if b.dir { "folder" } else { "file" }.to_owned(), name(&b.path), String::new()))
            .chain(
                store
                    .items
                    .iter()
                    .map(|b| (b.mnemonic, String::new(), b.label(), format!("{}:{}", name(&b.path), b.line + 1))),
            )
            .enumerate()
            .map(|(i, (mnemonic, icon, label, note))| {
                let selected = self.selected == Some(i);
                let is_path = !icon.is_empty();
                let lead = match (mnemonic, is_path) {
                    (Some(m), _) => div().w(px(16.)).flex_none().text_color(p.accent).child(m.to_string()),
                    (None, true) => div().w(px(16.)).flex_none().child(icons::icon(
                        if icon == "folder" { "folder" } else { "file" },
                        metrics::ICON,
                        cx,
                    )),
                    (None, false) => {
                        div().w(px(16.)).flex_none().child(icons::icon("toolwindow-bookmarks", metrics::ICON, cx))
                    }
                };
                div()
                    .id(("bookmark-row", i))
                    .debug_selector(move || format!("bookmark-row-{i}"))
                    .w_full()
                    .h(metrics::row())
                    .flex_none()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.))
                    .px(px(8.))
                    .rounded(metrics::control_radius())
                    .cursor_pointer()
                    .when(selected, |d| d.bg(p.selected))
                    .when(!selected, |d| d.hover(|d| d.bg(p.hover)))
                    .child(lead)
                    .child(div().flex_1().min_w_0().truncate().child(label))
                    .child(div().flex_none().text_color(p.fg_muted).text_size(metrics::FS_SMALL).child(note))
                    .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                        this.selected = Some(i);
                        if e.click_count() >= 2 {
                            this.open(i, window, cx);
                        } else {
                            window.focus(&this.focus, cx);
                            cx.notify();
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                            this.selected = Some(i);
                            this.menu = Some((i, e.position));
                            cx.notify();
                        }),
                    )
                    .into_any_element()
            })
            .collect();
        let count = store.items.len() + store.paths.len();
        let menu = self.menu.map(|(i, at)| {
            let (pick, close) = (cx.entity(), cx.entity());
            let line = i >= self.store.read(cx).paths.len();
            let mut rows = vec![ctxpop::Row::item(0, "Jump to Source")];
            if line {
                rows.push(ctxpop::Row::item(2, "Rename\u{2026}").hint("F2"));
            }
            rows.push(ctxpop::Row::item(1, "Delete Bookmark"));
            ctxpop::menu(
                "bookmark-menu",
                at,
                &rows,
                move |id| {
                    let panel = pick.clone();
                    Box::new(move |_, window, cx| {
                        panel.update(cx, |this, cx| {
                            this.menu = None;
                            match id {
                                0 => this.open(i, window, cx),
                                2 => this.rename_selected(window, cx),
                                _ => this.remove(i, cx),
                            }
                        })
                    })
                },
                move |_, cx| {
                    close.update(cx, |this, cx| {
                        this.menu = None;
                        cx.notify()
                    })
                },
                cx,
            )
            .into_any_element()
        });
        let trash = div()
            .id("bookmarks-remove-all")
            .debug_selector(|| "bookmarks-remove-all".to_owned())
            .size(px(22.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(metrics::control_radius())
            .cursor_pointer()
            .hover(|d| d.bg(p.hover))
            .child(icons::icon("trash", metrics::ICON, cx))
            .tooltip(theme::tooltip("Remove All Bookmarks".to_owned()))
            .on_click(cx.listener(|this, _, window, cx| this.ask_remove_all(window, cx)));
        div()
            .key_context("BookmarksPanel")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &RenameBookmark, window, cx| this.rename_selected(window, cx)))
            .on_action(cx.listener(|this, _: &OpenBookmark, window, cx| {
                if let Some(i) = this.selected {
                    this.open(i, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &DeleteBookmark, _, cx| {
                if let Some(i) = this.selected {
                    this.remove(i, cx);
                }
            }))
            .size_full()
            .flex()
            .flex_col()
            .text_size(metrics::FS_UI)
            .child(
                div()
                    .h(px(28.))
                    .flex_none()
                    .flex()
                    .flex_row()
                    .items_center()
                    .px(px(8.))
                    .child(div().flex_1().text_color(p.fg_muted).child(format!("Bookmarks \u{b7} {count}")))
                    .child(trash),
            )
            .child(div().id("bookmark-list").flex_1().min_h_0().overflow_y_scroll().px(px(4.)).children(rows))
            .children(menu)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    fn lines(list: &[Bookmark]) -> Vec<(u32, Option<char>)> {
        list.iter().map(|b| (b.line, b.mnemonic)).collect()
    }

    #[test]
    fn f3_toggles_and_a_mnemonic_belongs_to_one_line() {
        let p = Path::new("/a.rs");
        let list = toggle(Vec::new(), p, 5, "  fn b()  ");
        assert_eq!(list[0].text, "fn b()");
        let list = toggle(list, p, 2, "x");
        assert_eq!(lines(&list), [(2, None), (5, None)]);
        let list = toggle(list, p, 2, "x");
        assert_eq!(lines(&list), [(5, None)]);
        let list = toggle_mnemonic(list, p, 5, "", '1');
        let list = toggle_mnemonic(list, p, 7, "", '1');
        assert_eq!(lines(&list), [(5, None), (7, Some('1'))]);
        let list = toggle_mnemonic(list, p, 7, "", '1');
        assert_eq!(lines(&list), [(5, None)]);
    }
}
