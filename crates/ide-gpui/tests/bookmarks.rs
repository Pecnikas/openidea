//! The Bookmarks tool window and the bookmark keys, through real keys and clicks.

mod common;

use common::rig_with;
use gpui_kit::component::input::Position;
use gpui_kit::{Modifiers, MouseButton, TestAppContext};

#[gpui_kit::test]
fn f3_and_mnemonics_fill_the_window_and_a_click_goes_to_the_line(cx: &mut TestAppContext) {
    let mut rig = rig_with(cx, &[("a.txt", b"one\ntwo\nthree\n")]);
    let file = rig.project().join("a.txt");
    rig.cx.update(|window, cx| rig.ws.update(cx, |w, cx| w.open_file(file, None, window, cx)));
    let ws = rig.ws.clone();
    rig.until("the tab", |cx| ws.read_with(cx, |w, cx| w.active_editor(cx).is_some()));
    rig.cx.update(|_, cx| ide_gpui::keymap::bind(cx));
    let view = rig.ws.read_with(&rig.cx, |w, cx| w.active_editor(cx)).unwrap();
    let state = view.read_with(&rig.cx, |v, _| v.state.clone());
    let at = |rig: &mut common::Rig, row: u32| {
        state.update_in(&mut rig.cx, |s, window, cx| {
            s.focus(window, cx);
            s.set_cursor_position(Position::new(row, 0), window, cx);
        });
        rig.cx.run_until_parked();
    };
    let line = |rig: &common::Rig| view.read_with(&rig.cx, |v, cx| v.cursor(cx).line);
    let bookmarks = rig.ws.read_with(&rig.cx, |w, _| w.bookmarks());
    let items = |rig: &common::Rig| {
        bookmarks.read_with(&rig.cx, |b, _| b.items().iter().map(|i| (i.line, i.mnemonic)).collect::<Vec<_>>())
    };

    at(&mut rig, 1);
    rig.cx.simulate_keystrokes("f3");
    at(&mut rig, 2);
    rig.cx.simulate_keystrokes("ctrl-shift-1");
    assert_eq!(items(&rig), [(1, None), (2, Some('1'))]);

    rig.cx.update(|_, cx| rig.ws.update(cx, |w, cx| w.show_tool(ide_gpui::workspace::ToolId::Bookmarks, cx)));
    rig.cx.run_until_parked();
    rig.cx.update(|window, _| window.refresh());
    rig.cx.run_until_parked();
    at(&mut rig, 0);
    let row = rig.cx.debug_bounds("bookmark-row-0").expect("the first bookmark").center();
    rig.cx.simulate_click(row, Modifiers::default());
    rig.cx.run_until_parked();
    assert_eq!(line(&rig), 1, "a click goes to the bookmarked line");

    at(&mut rig, 0);
    rig.cx.simulate_keystrokes("ctrl-1");
    assert_eq!(line(&rig), 2, "Ctrl+1 goes to the bookmark with mnemonic 1");

    let row = rig.cx.debug_bounds("bookmark-row-0").expect("the first bookmark").center();
    rig.cx.simulate_mouse_down(row, MouseButton::Right, Modifiers::none());
    rig.cx.simulate_mouse_up(row, MouseButton::Right, Modifiers::none());
    rig.cx.run_until_parked();
    let delete = rig.cx.debug_bounds("bookmark-menu-1").expect("Delete Bookmark").center();
    rig.cx.simulate_click(delete, Modifiers::default());
    rig.cx.run_until_parked();
    assert_eq!(items(&rig), [(2, Some('1'))]);
}
