//! Editing commands through the real keys of the web keymap.

mod common;

use common::{Rig, rig_with};
use gpui_kit::{AppContext as _, Entity, TestAppContext};
use ide_gpui::editor::DocView;

fn files(list: &[(&'static str, &'static str)]) -> Vec<(&'static str, &'static [u8])> {
    list.iter().map(|(n, t)| (*n, t.as_bytes())).collect()
}

fn open(rig: &mut Rig, name: &str) {
    rig.cx.update(|_, cx| ide_gpui::keymap::bind(cx));
    let file = rig.project().join(name);
    rig.cx.update(|window, cx| rig.ws.update(cx, |w, cx| w.open_file(file, None, window, cx)));
    let ws = rig.ws.clone();
    rig.until("the tab", |cx| ws.read_with(cx, |w, cx| w.editors().read(cx).tabs().len() == 1));
    rig.cx.run_until_parked();
}

fn view(rig: &Rig) -> Entity<DocView> {
    rig.ws.read_with(&rig.cx, |w, cx| w.active_editor(cx)).expect("an open tab")
}

fn text(rig: &Rig) -> String {
    view(rig).read_with(&rig.cx, |v, cx| v.text(cx))
}

fn select(rig: &mut Rig, range: std::ops::Range<usize>) {
    let state = view(rig).read_with(&rig.cx, |v, _| v.state.clone());
    rig.cx.update(|_, cx| state.update(cx, |s, cx| s.set_selected_range(range, cx)));
}

fn selected(rig: &Rig) -> std::ops::Range<usize> {
    view(rig).read_with(&rig.cx, |v, cx| v.state.read(cx).selected_range())
}

fn press(rig: &mut Rig, keys: &str) {
    rig.cx.simulate_keystrokes(keys);
    rig.cx.run_until_parked();
}

#[gpui_kit::test]
fn cmd_d_duplicates_the_line_and_undo_is_one_step(cx: &mut TestAppContext) {
    let mut rig = rig_with(cx, &files(&[("a.rs", "ab\ncd\n")]));
    open(&mut rig, "a.rs");
    select(&mut rig, 1..1);
    press(&mut rig, "cmd-d");
    assert_eq!(text(&rig), "ab\nab\ncd\n");
    assert_eq!(selected(&rig), 4..4);
    press(&mut rig, "cmd-z");
    assert_eq!(text(&rig), "ab\ncd\n");
}

#[gpui_kit::test]
fn cmd_backspace_deletes_the_line(cx: &mut TestAppContext) {
    let mut rig = rig_with(cx, &files(&[("a.rs", "ab\ncd\nef\n")]));
    open(&mut rig, "a.rs");
    select(&mut rig, 4..4);
    press(&mut rig, "cmd-backspace");
    assert_eq!(text(&rig), "ab\nef\n");
    assert_eq!(selected(&rig), 3..3);
}

#[gpui_kit::test]
fn alt_shift_down_moves_the_line_with_the_caret(cx: &mut TestAppContext) {
    let mut rig = rig_with(cx, &files(&[("a.rs", "ab\ncd\nef\n")]));
    open(&mut rig, "a.rs");
    select(&mut rig, 1..1);
    press(&mut rig, "alt-shift-down");
    assert_eq!(text(&rig), "cd\nab\nef\n");
    assert_eq!(selected(&rig), 4..4);
    press(&mut rig, "alt-shift-up");
    assert_eq!(text(&rig), "ab\ncd\nef\n");
}

#[gpui_kit::test]
fn cmd_slash_comments_with_the_token_of_the_language(cx: &mut TestAppContext) {
    let mut rust = rig_with(cx, &files(&[("a.rs", "ab\ncd\n")]));
    open(&mut rust, "a.rs");
    select(&mut rust, 0..4);
    press(&mut rust, "cmd-/");
    assert_eq!(text(&rust), "//ab\n//cd\n");
    press(&mut rust, "cmd-/");
    assert_eq!(text(&rust), "ab\ncd\n");
}

#[gpui_kit::test]
fn cmd_brackets_no_longer_indent(cx: &mut TestAppContext) {
    let mut rig = rig_with(cx, &files(&[("a.rs", "ab\n")]));
    open(&mut rig, "a.rs");
    select(&mut rig, 0..0);
    press(&mut rig, "cmd-] cmd-[");
    assert_eq!(text(&rig), "ab\n");
}

#[gpui_kit::test]
fn ctrl_g_adds_the_next_occurrence(cx: &mut TestAppContext) {
    let mut rig = rig_with(cx, &files(&[("a.rs", "foo bar foo\n")]));
    open(&mut rig, "a.rs");
    select(&mut rig, 1..1);
    press(&mut rig, "ctrl-g");
    assert_eq!(selected(&rig), 0..3);
    press(&mut rig, "ctrl-g");
    rig.cx.simulate_input("X");
    assert_eq!(text(&rig), "X bar X\n");
}

#[gpui_kit::test]
fn shift_f6_renames_and_f2_does_not(cx: &mut TestAppContext) {
    use ide_gpui::lsp::RenameSymbol;
    let mut rig = rig_with(cx, &files(&[("a.rs", "foo\n")]));
    open(&mut rig, "a.rs");
    select(&mut rig, 1..1);
    let keys: Vec<String> = rig.cx.update(|_, cx| {
        cx.key_bindings().borrow().bindings_for_action(&RenameSymbol).map(|b| format!("{:?}", b.keystrokes())).collect()
    });
    assert!(keys.iter().any(|k| k.contains("f6")), "{keys:?}");
    assert!(!keys.iter().any(|k| k.contains("f2")), "{keys:?}");
}

#[gpui_kit::test]
fn typing_a_bracket_over_a_selection_surrounds_it(cx: &mut TestAppContext) {
    let mut rig = rig_with(cx, &files(&[("a.rs", "let x = abc;\n")]));
    open(&mut rig, "a.rs");
    select(&mut rig, 8..11);
    rig.cx.simulate_input("(");
    assert_eq!(text(&rig), "let x = (abc);\n");
    assert_eq!(selected(&rig), 9..12);
}

#[gpui_kit::test]
fn tab_steps_out_of_an_auto_closed_pair(cx: &mut TestAppContext) {
    let mut rig = rig_with(cx, &files(&[("a.rs", "f\n")]));
    open(&mut rig, "a.rs");
    select(&mut rig, 1..1);
    rig.cx.simulate_input("(");
    assert_eq!(text(&rig), "f()\n");
    press(&mut rig, "tab");
    assert_eq!(text(&rig), "f()\n");
    assert_eq!(selected(&rig), 3..3);
}

#[gpui_kit::test]
fn the_import_block_opens_folded(cx: &mut TestAppContext) {
    let src = "use std::{\n    fmt,\n    io,\n};\n\nfn main() {}\n";
    let mut rig = rig_with(cx, &files(&[("a.rs", src)]));
    open(&mut rig, "a.rs");
    rig.cx.run_until_parked();
    let folded = view(&rig).read_with(&rig.cx, |v, cx| v.state.read(cx).display_map().is_folded_at(0));
    assert!(folded);
}
