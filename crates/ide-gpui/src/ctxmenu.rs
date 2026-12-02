//! The right-click menu of the editor text: the items of the web menu (`onContextMenu`, editor/core/controller.ts)
//! that have a native action, in the web order. Cut and Copy only with a selection, as there.

use crate::actions::ToggleColumnMode;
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
