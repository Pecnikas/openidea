//! The right-click menu of the editor text: the items of the web menu (`onContextMenu`, editor/core/controller.ts)
//! that have a native action, in the web order. Cut and Copy only with a selection, as there.

use crate::actions::ToggleColumnMode;
use crate::ctxpop::{self, Row};
use crate::editor::DocView;
use crate::lsp::{FindReferences, GotoImplementation, GotoTypeDeclaration, RenameSymbol};
use crate::search::FindInFiles;
use gpui_kit::component::input::{Copy, Cut, GoToDefinition, Paste, ToggleCodeActions};
use gpui_kit::component::native_menu::NativeMenu;
use gpui_kit::*;

pub enum Entry {
    Item(&'static str, Box<dyn Action>, bool),
    Sub(&'static str, Vec<Entry>),
    Sep,
}

impl Entry {
    pub fn label(&self) -> Option<&'static str> {
        match self {
            Entry::Item(label, ..) | Entry::Sub(label, _) => Some(label),
            Entry::Sep => None,
        }
    }
}

pub fn entries(selection: bool, read_only: bool) -> Vec<Entry> {
    let item = |label, action: Box<dyn Action>| Entry::Item(label, action, false);
    let mut v = vec![item("Show Context Actions", Box::new(ToggleCodeActions)), Entry::Sep];
    if selection {
        v.push(Entry::Item("Cut", Box::new(Cut), read_only));
        v.push(item("Copy", Box::new(Copy)));
    }
    v.push(Entry::Item("Paste", Box::new(Paste), read_only));
    v.push(item("Column Selection Mode", Box::new(ToggleColumnMode)));
    v.push(Entry::Sep);
    if selection {
        v.push(item("Find in Files\u{2026}", Box::new(FindInFiles)));
    }
    v.push(item("Find Usages", Box::new(FindReferences)));
    v.push(Entry::Sub(
        "Go To",
        vec![
            item("Declaration or Usages", Box::new(GoToDefinition)),
            item("Implementation(s)", Box::new(GotoImplementation)),
            item("Type Declaration", Box::new(GotoTypeDeclaration)),
        ],
    ));
    v.push(Entry::Sep);
    v.push(Entry::Item("Rename\u{2026}", Box::new(RenameSymbol), read_only));
    v
}

pub fn native(entries: Vec<Entry>, menu: NativeMenu) -> NativeMenu {
    entries.into_iter().fold(menu, |menu, entry| match entry {
        Entry::Item(label, action, disabled) => menu.menu_with_disabled(label, disabled, action),
        Entry::Sub(label, items) => menu.submenu(label, native(items, NativeMenu::new())),
        Entry::Sep => menu.separator(),
    })
}

/// The right-click menu of an editor that is open, drawn inside the window.
#[derive(Clone, Copy)]
pub enum Menu {
    Gutter(Point<Pixels>),
}

pub mod gutter {
    pub const ANNOTATE: usize = 0;
}

pub fn gutter_rows(annotating: bool) -> Vec<Row> {
    vec![Row::item(gutter::ANNOTATE, if annotating { "Close Annotations" } else { "Annotate with Git Blame" })]
}

pub fn menu_view(view: &DocView, cx: &mut Context<DocView>) -> Option<AnyElement> {
    let me = cx.entity();
    let (at, rows, prefix) = match view.menu? {
        Menu::Gutter(at) => (at, gutter_rows(view.blame.read(cx).annotate), "gutter-menu"),
    };
    let (pick, close) = (me.clone(), me);
    Some(
        ctxpop::menu(
            prefix,
            at,
            &rows,
            move |id| {
                let view = pick.clone();
                Box::new(move |_, _, cx| {
                    view.update(cx, |v, cx| {
                        v.menu = None;
                        if id == gutter::ANNOTATE {
                            v.blame.update(cx, |b, cx| b.toggle_annotate(cx));
                        }
                        cx.notify();
                    })
                })
            },
            move |_, cx| {
                close.update(cx, |v, cx| {
                    v.menu = None;
                    cx.notify()
                })
            },
            cx,
        )
        .into_any_element(),
    )
}
