//! Reformat Code (cmd-alt-l) for a selection or the file, and Optimize Imports (ctrl-alt-o), against the fake language server.

mod common;

use common::{Rig, rig_fake};
use gpui_kit::TestAppContext;
use std::time::Duration;

const TEXT: &[u8] = b"let value = 1;\nlet other = 2;\n";

fn setup(
    cx: &mut TestAppContext,
    selection: Option<std::ops::Range<usize>>,
) -> (Rig, gpui_kit::Entity<gpui_kit::component::input::EditorState>) {
    let (mut rig, _) = rig_fake(cx, &[("a.fk", TEXT)]);
    rig.cx.update(|_, cx| ide_gpui::keymap::bind(cx));
    let file = rig.project().canonicalize().unwrap().join("a.fk");
    rig.cx.update(|window, cx| rig.ws.update(cx, |w, cx| w.open_file(file, None, window, cx)));
    let ws = rig.ws.clone();
    rig.until("the tab", move |cx| ws.read_with(cx, |w, cx| w.editors().read(cx).tabs().len() == 1));
    let state =
        rig.ws.read_with(&rig.cx, |w, cx| w.active_editor(cx)).unwrap().read_with(&rig.cx, |v, _| v.state.clone());
    let s = state.clone();
    rig.until("the text", |cx| s.read_with(cx, |s, _| s.text().len() == TEXT.len()));
    state.update_in(&mut rig.cx, |s, window, cx| {
        let range = selection.unwrap_or(0..0);
        s.set_selected_range(range, cx);
        s.focus(window, cx);
    });
    rig.cx.run_until_parked();
    (rig, state)
}

fn text(rig: &Rig, state: &gpui_kit::Entity<gpui_kit::component::input::EditorState>) -> String {
    state.read_with(&rig.cx, |s, _| s.text().to_string())
}

fn notice(rig: &Rig) -> Option<String> {
    rig.ws.read_with(&rig.cx, |w, cx| w.overlay().read(cx).notice().map(|n| n.1.clone()))
}

fn wait_for(rig: &mut Rig, what: &str, done: impl Fn(&Rig) -> bool) {
    let end = std::time::Instant::now() + Duration::from_secs(30);
    while !done(rig) {
        assert!(std::time::Instant::now() < end, "timed out waiting for {what}");
        rig.cx.executor().advance_clock(Duration::from_millis(200));
        rig.cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[gpui_kit::test]
fn reformat_formats_only_the_selection(cx: &mut TestAppContext) {
    let (mut rig, state) = setup(cx, Some(15..29));
    rig.cx.simulate_keystrokes("cmd-alt-l");
    let s = state.clone();
    wait_for(&mut rig, "the formatted text", |r| text(r, &s).starts_with("let value = 1;\nLET other"));
    assert_eq!(rig.asked("textDocument/rangeFormatting"), 1);
    assert_eq!(rig.asked("textDocument/formatting"), 0);
    wait_for(&mut rig, "the notice", |r| notice(r).is_some());
    assert_eq!(notice(&rig).as_deref(), Some("Formatted 1 line"));
}

#[gpui_kit::test]
fn reformat_without_a_selection_formats_the_file_and_reports_a_clean_one(cx: &mut TestAppContext) {
    let (mut rig, state) = setup(cx, None);
    rig.cx.simulate_keystrokes("cmd-alt-l");
    let s = state.clone();
    wait_for(&mut rig, "the formatted text", |r| text(r, &s).starts_with("LET value"));
    assert_eq!(rig.asked("textDocument/formatting"), 1);
    rig.cx.simulate_keystrokes("cmd-alt-l");
    wait_for(&mut rig, "the notice", |r| notice(r).is_some_and(|n| n.starts_with("No lines changed")));
}

#[gpui_kit::test]
fn ctrl_alt_o_applies_the_organize_imports_action(cx: &mut TestAppContext) {
    let (mut rig, state) = setup(cx, None);
    rig.cx.simulate_keystrokes("ctrl-alt-o");
    let s = state.clone();
    wait_for(&mut rig, "the organized text", |r| text(r, &s).starts_with("// organized\nlet value"));
}

#[gpui_kit::test]
fn the_tree_menu_reformats_a_file_that_is_not_open(cx: &mut TestAppContext) {
    let (mut rig, _) = rig_fake(cx, &[("a.fk", TEXT)]);
    let file = rig.project().canonicalize().unwrap().join("a.fk");
    let tree = rig.ws.read_with(&rig.cx, |w, _| w.tree().clone());
    rig.cx.update(|window, cx| {
        tree.update(cx, |t, cx| {
            t.select(file, cx);
            t.run_command(33, window, cx)
        })
    });
    wait_for(&mut rig, "the formatting request", |r| r.asked("textDocument/formatting") == 1);
}
