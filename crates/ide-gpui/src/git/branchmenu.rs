//! The per-branch menu shared by the branch popup and the branches pane of the log.

use super::Git;
use crate::ctxpop::Row;
use gpui_kit::*;
use ide_vcs::Branch;

pub const CHECKOUT: usize = 0;
pub const NEW_FROM: usize = 1;
pub const REBASE: usize = 2;
pub const MERGE: usize = 3;
pub const RENAME: usize = 4;
pub const DELETE: usize = 5;
pub const PUSH: usize = 6;

/// Entries the host has an operation for; Compare, Update, Favorites and Worktrees are not among them.
pub fn rows(b: &Branch, current: Option<&str>) -> Vec<Row> {
    let cur = current.unwrap_or("HEAD");
    let mut rows = vec![
        Row::item(CHECKOUT, "Checkout").when(!b.current),
        Row::item(NEW_FROM, format!("New Branch from '{}'\u{2026}", b.name)),
        Row::Sep,
        Row::item(REBASE, format!("Rebase '{cur}' onto '{}'\u{2026}", b.name)).when(!b.current && current.is_some()),
        Row::item(MERGE, format!("Merge '{}' into '{cur}'", b.name)).when(!b.current && current.is_some()),
        Row::Sep,
    ];
    if !b.remote {
        rows.push(Row::item(RENAME, "Rename\u{2026}"));
    }
    if b.current {
        rows.push(Row::item(PUSH, "Push\u{2026}"));
    } else if !b.remote {
        rows.push(Row::item(DELETE, "Delete\u{2026}"));
    }
    rows
}

impl Git {
    pub fn branch_action(&mut self, b: Branch, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        match id {
            CHECKOUT => self.checkout(b.name, cx),
            NEW_FROM => self.ask_new_branch(Some(b.name), window, cx),
            REBASE => self.confirm_rebase_onto(b.name, window, cx),
            MERGE => self.merge_branch(b.name, cx),
            RENAME => self.ask_rename_branch(b.name, window, cx),
            DELETE => self.confirm_delete_branch(b.name, window, cx),
            PUSH => {
                let workspace = self.workspace.clone();
                window.defer(cx, move |window, cx| {
                    workspace.update(cx, |w, cx| w.sync_dialog().update(cx, |d, cx| d.open_push(window, cx))).ok();
                });
            }
            _ => {}
        }
    }
}
