//! Local History: the editor menu opens the revisions of the file; a click on a revision diffs it against the text on
//! disk and Revert writes it back.

mod common;

use common::{Rig, rig_with};
use gpui_kit::{Modifiers, MouseButton, TestAppContext};

const ROWS: [&str; 6] = ["history-row-0", "history-row-1", "history-row-2", "history-row-3", "history-row-4", "history-row-5"];

fn redraw(rig: &mut Rig) {
    rig.cx.run_until_parked();
    rig.cx.update(|window, _| window.refresh());
    rig.cx.run_until_parked();
}

#[gpui_kit::test]
fn the_editor_menu_opens_the_history_and_revert_writes_a_revision_back(cx: &mut TestAppContext) {
    let mut rig = rig_with(cx, &[("a.txt", b"one\n")]);
    rig.cx.update(|_, cx| ide_gpui::keymap::bind(cx));
    let file = rig.project().join("a.txt");
    let open = file.clone();
    rig.cx.update(|window, cx| rig.ws.update(cx, |w, cx| w.open_file(open, None, window, cx)));
    let ws = rig.ws.clone();
    rig.until("the tab", |cx| ws.read_with(cx, |w, cx| w.editors().read(cx).tabs().len() == 1));
    rig.cx.run_until_parked();
    let view = rig.ws.read_with(&rig.cx, |w, cx| w.active_editor(cx)).unwrap();
    let state = view.read_with(&rig.cx, |v, _| v.state.clone());
    state.update_in(&mut rig.cx, |s, window, cx| s.focus(window, cx));
    rig.cx.simulate_keystrokes("x cmd-s");
    let on_disk = file.clone();
    rig.until("the save", move |_| std::fs::read_to_string(&on_disk).is_ok_and(|t| t == "xone\n"));

    let (row, code) = state.read_with(&rig.cx, |s, _| {
        let (x, width) = s.gutter_column_span(gpui_kit::component::input::GutterColumn::FoldIcons).unwrap();
        (s.row_bounds(0).expect("laid out"), x + width)
    });
    let at = gpui_kit::point(code + gpui_kit::px(40.), row.center().y);
    rig.cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    rig.cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
    redraw(&mut rig);
    rig.cx.simulate_keystrokes("l enter enter");
    let rows = |rig: &mut Rig| {
        redraw(rig);
        ROWS.iter().filter(|r| rig.cx.debug_bounds(r).is_some()).count()
    };
    let mut n = 0;
    for _ in 0..200 {
        n = rows(&mut rig);
        if n > 0 {
            break;
        }
        rig.cx.executor().advance_clock(std::time::Duration::from_millis(50));
    }
    assert!(n >= 1, "the history tab lists the revisions");

    let last = rig.cx.debug_bounds(ROWS[n - 1]).unwrap();
    rig.cx.simulate_click(last.center(), Modifiers::none());
    redraw(&mut rig);
    let revert = rig.cx.debug_bounds("history-revert").expect("the Revert button");
    rig.cx.simulate_click(revert.center(), Modifiers::none());
    redraw(&mut rig);
    let overlay = rig.ws.read_with(&rig.cx, |w, _| w.overlay().clone());
    overlay.read_with(&rig.cx, |o, _| assert_eq!(o.labels(), ["Revert", "Cancel"]));
    rig.cx.update(|window, cx| overlay.update(cx, |o, cx| o.choose("Revert", window, cx)));
    let on_disk = file.clone();
    rig.until("the revert", move |_| std::fs::read_to_string(&on_disk).is_ok_and(|t| t == "one\n"));
}
