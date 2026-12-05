//! The Bookmarks tool window and the bookmark keys, as `search/bookmarks`: line bookmarks of one default list,
//! each with an optional digit mnemonic (unique), kept per project in the data folder.

use crate::editor::EditorArea;
use crate::theme::{self, metrics};
use crate::{ctxpop, icons};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_core::Pos;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

actions!(
    bookmarks,
    [
        ToggleBookmark,
        ShowBookmarks,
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
}

impl Bookmark {
    pub fn label(&self) -> String {
        let text = self.text.trim();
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
            list.push(Bookmark { path: path.to_owned(), line, text: clip(text), mnemonic: None });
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
        None => list.push(Bookmark { path: path.to_owned(), line, text: clip(text), mnemonic: Some(mnemonic) }),
    }
    sorted(list)
}

fn file(data: &Path, root: &Path) -> PathBuf {
    data.join("bookmarks").join(format!("{:016x}.json", crate::recovery::hash(&root.display().to_string())))
}

pub struct BookmarksPanel {
    editors: Entity<EditorArea>,
    data: PathBuf,
    root: Option<PathBuf>,
    items: Vec<Bookmark>,
    selected: Option<usize>,
    menu: Option<(usize, Point<Pixels>)>,
}

impl BookmarksPanel {
    pub fn new(editors: Entity<EditorArea>, data: PathBuf) -> Self {
        Self { editors, data, root: None, items: Vec::new(), selected: None, menu: None }
    }

    pub fn set_root(&mut self, root: Option<PathBuf>, cx: &mut Context<Self>) {
        self.items = root
            .as_deref()
            .and_then(|r| std::fs::read(file(&self.data, r)).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        self.root = root;
        self.selected = None;
        cx.notify();
    }

    pub fn items(&self) -> &[Bookmark] {
        &self.items
    }

    fn change(&mut self, items: Vec<Bookmark>, cx: &mut Context<Self>) {
        self.items = items;
        self.selected = None;
        if let Some(root) = &self.root {
            let file = file(&self.data, root);
            let written = std::fs::create_dir_all(file.parent().unwrap_or(&self.data))
                .and_then(|_| std::fs::write(&file, serde_json::to_vec(&self.items).unwrap_or_default()));
            if let Err(e) = written {
                tracing::warn!("bookmarks {}: {e}", file.display());
            }
        }
        cx.notify();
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
        let items = std::mem::take(&mut self.items);
        let items = match mnemonic {
            Some(m) => toggle_mnemonic(items, &path, line, &text, m),
            None => toggle(items, &path, line, &text),
        };
        self.change(items, cx);
    }

    pub fn open(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(b) = self.items.get(i) else { return };
        let (path, at) = (b.path.clone(), Pos::new(b.line, 0));
        self.editors.update(cx, |e, cx| e.open(path, Some(at), window, cx));
    }

    pub fn goto_mnemonic(&mut self, mnemonic: char, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(i) = self.items.iter().position(|b| b.mnemonic == Some(mnemonic)) {
            self.open(i, window, cx);
        }
    }

    pub fn remove(&mut self, i: usize, cx: &mut Context<Self>) {
        if i < self.items.len() {
            let mut items = std::mem::take(&mut self.items);
            items.remove(i);
            self.change(items, cx);
        }
    }

    pub fn remove_all(&mut self, cx: &mut Context<Self>) {
        self.change(Vec::new(), cx);
    }

    /// The rows of the Cmd+F3 popup: mnemonic or dot, `file:line` and the text.
    pub fn popup_rows(&self) -> Vec<ctxpop::Row> {
        self.items
            .iter()
            .enumerate()
            .map(|(i, b)| {
                let file = b.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                let mark = b.mnemonic.map_or("\u{2022}".to_owned(), |m| m.to_string());
                ctxpop::Row::item(i, format!("{mark}  {file}:{}  {}", b.line + 1, b.label()))
            })
            .collect()
    }
}

impl Render for BookmarksPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *theme::palette(cx);
        if self.items.is_empty() {
            return div()
                .id("bookmarks-empty")
                .p(px(12.))
                .text_color(p.fg_muted)
                .child("No bookmarks yet. Toggle a line bookmark with F3")
                .into_any_element();
        }
        let rows: Vec<AnyElement> = self
            .items
            .iter()
            .enumerate()
            .map(|(i, b)| {
                let selected = self.selected == Some(i);
                let file = b.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                div()
                    .id(("bookmark-row", i))
                    .debug_selector(move || format!("bookmark-row-{i}"))
                    .w_full()
                    .h(metrics::ROW)
                    .flex_none()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.))
                    .px(px(8.))
                    .rounded(metrics::CONTROL_RADIUS)
                    .cursor_pointer()
                    .when(selected, |d| d.bg(p.selected))
                    .when(!selected, |d| d.hover(|d| d.bg(p.hover)))
                    .child(match b.mnemonic {
                        Some(m) => div().w(px(16.)).flex_none().text_color(p.accent).child(m.to_string()),
                        None => {
                            div().w(px(16.)).flex_none().child(icons::icon("toolwindow-bookmarks", metrics::ICON, cx))
                        }
                    })
                    .child(div().flex_none().text_color(p.fg_muted).child(format!("{}:", b.line + 1)))
                    .child(div().flex_1().min_w_0().truncate().child(b.label()))
                    .child(div().flex_none().text_color(p.fg_muted).text_size(metrics::FS_SMALL).child(file))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.selected = Some(i);
                        this.open(i, window, cx);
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
        let menu = self.menu.map(|(i, at)| {
            let (pick, close) = (cx.entity(), cx.entity());
            ctxpop::menu(
                "bookmark-menu",
                at,
                &[ctxpop::Row::item(0, "Jump to Source"), ctxpop::Row::item(1, "Delete Bookmark")],
                move |id| {
                    let panel = pick.clone();
                    Box::new(move |_, window, cx| {
                        panel.update(cx, |this, cx| {
                            this.menu = None;
                            if id == 0 { this.open(i, window, cx) } else { this.remove(i, cx) }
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
            .rounded(metrics::CONTROL_RADIUS)
            .cursor_pointer()
            .hover(|d| d.bg(p.hover))
            .child(icons::icon("trash", metrics::ICON, cx))
            .tooltip(theme::tooltip("Remove All Bookmarks".to_owned()))
            .on_click(cx.listener(|this, _, _, cx| this.remove_all(cx)));
        div()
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
                    .child(
                        div().flex_1().text_color(p.fg_muted).child(format!("Bookmarks \u{b7} {}", self.items.len())),
                    )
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
