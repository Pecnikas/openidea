//! Completion popup: resolve of the selected item and commit characters, against the fake server.

mod common;

use common::rig_fake;
use gpui_kit::TestAppContext;
use std::time::Duration;

fn docs(s: &gpui_kit::component::input::EditorState, ix: usize) -> bool {
    format!("{:?}", s.completion_menu_state().items[ix].documentation).contains("docs of")
}

#[gpui_kit::test]
fn selected_item_is_resolved_and_a_commit_character_accepts_it(cx: &mut TestAppContext) {
    let (mut rig, _) = rig_fake(cx, &[("a.fk", b"")]);
    let file = rig.project().join("a.fk");
    rig.cx.update(|window, cx| rig.ws.update(cx, |w, cx| w.open_file(file, None, window, cx)));
    let ws = rig.ws.clone();
    rig.until("the tab", move |cx| ws.read_with(cx, |w, cx| w.editors().read(cx).tabs().len() == 1));
    let view = rig.ws.read_with(&rig.cx, |w, cx| w.active_editor(cx)).unwrap();
    let state = view.read_with(&rig.cx, |v, _| v.state.clone());
    state.update_in(&mut rig.cx, |s, window, cx| s.focus(window, cx));
    assert_eq!(state.read_with(&rig.cx, |s, _| s.lsp().completion_menu.row_height), gpui_kit::px(24.));

    rig.cx.simulate_keystrokes("a");
    let s = state.clone();
    rig.until("the menu", move |cx| {
        cx.executor().advance_clock(Duration::from_millis(30));
        s.read_with(cx, |s, _| s.completion_menu_state().items.len() == 2)
    });
    rig.cx.simulate_keystrokes("down");
    let s = state.clone();
    rig.until("the resolve of beta", move |cx| {
        cx.executor().advance_clock(Duration::from_millis(30));
        s.read_with(cx, |s, _| {
            docs(s, 1)
        })
    });
    rig.cx.simulate_keystrokes("up");
    let s = state.clone();
    rig.until("the resolve of alpha", move |cx| {
        cx.executor().advance_clock(Duration::from_millis(30));
        s.read_with(cx, |s, _| docs(s, 0))
    });
    assert!(rig.asked("completionItem/resolve") >= 2);

    // The user moved the selection, so `.` (an item commit character) accepts alpha and is typed after it.
    rig.cx.simulate_keystrokes(".");
    rig.cx.run_until_parked();
    assert_eq!(state.read_with(&rig.cx, |s, _| s.text().to_string()), "use late::alpha;\nalpha.");
}
