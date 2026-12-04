//! The right-click menu of the editor text is drawn by the app, in the web's order, and runs its items.

mod common;

use common::{Rig, rig_with};
use gpui_kit::{ClipboardItem, Modifiers, MouseButton, TestAppContext};
use ide_gpui::editor::DocView;

fn open(rig: &mut Rig, name: &str) -> gpui_kit::Entity<DocView> {
    let file = rig.project().join(name);
    rig.cx.update(|window, cx| rig.ws.update(cx, |w, cx| w.open_file(file, None, window, cx)));
    let ws = rig.ws.clone();
    rig.until("the tab", |cx| ws.read_with(cx, |w, cx| w.editors().read(cx).tabs().len() == 1));
    rig.cx.run_until_parked();
    rig.ws.read_with(&rig.cx, |w, cx| w.active_editor(cx)).unwrap()
}

fn shown(rig: &mut Rig, selector: &'static str) -> Option<gpui_kit::Bounds<gpui_kit::Pixels>> {
    rig.cx.run_until_parked();
    rig.cx.update(|window, _| window.refresh());
    rig.cx.run_until_parked();
    rig.cx.debug_bounds(selector)
}

#[gpui_kit::test]
fn a_right_click_on_the_text_opens_the_app_menu_and_paste_runs_from_it(cx: &mut TestAppContext) {
    let mut rig = rig_with(cx, &[("a.txt", b"ab\ncd\n")]);
    let view = open(&mut rig, "a.txt");
    let state = view.read_with(&rig.cx, |v, _| v.state.clone());
    let (row, code) = state.read_with(&rig.cx, |s, _| {
        let (x, width) = s.gutter_column_span(gpui_kit::component::input::GutterColumn::FoldIcons).unwrap();
        (s.row_bounds(0).expect("laid out"), x + width)
    });
    let at = gpui_kit::point(code + gpui_kit::px(40.), row.center().y);
    rig.cx.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string("X".into())));

    rig.cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    rig.cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
    assert!(shown(&mut rig, "editor-menu-0").is_some(), "the menu is drawn in the window");
    assert_eq!(view.read_with(&rig.cx, |v, cx| v.text(cx)), "ab\ncd\n");

    rig.cx.simulate_keystrokes("p enter");
    rig.cx.run_until_parked();
    assert!(shown(&mut rig, "editor-menu-0").is_none(), "Enter closes it");
    assert_eq!(view.read_with(&rig.cx, |v, cx| v.text(cx)), "abX\ncd\n", "Paste ran at the caret the click placed");
}

#[gpui_kit::test]
fn keys_the_menu_does_not_handle_do_not_edit_the_text_behind_it(cx: &mut TestAppContext) {
    let mut rig = rig_with(cx, &[("a.txt", b"ab\ncd\n")]);
    let view = open(&mut rig, "a.txt");
    let state = view.read_with(&rig.cx, |v, _| v.state.clone());
    let (row, code) = state.read_with(&rig.cx, |s, _| {
        let (x, width) = s.gutter_column_span(gpui_kit::component::input::GutterColumn::FoldIcons).unwrap();
        (s.row_bounds(0).expect("laid out"), x + width)
    });
    let at = gpui_kit::point(code + gpui_kit::px(40.), row.center().y);
    rig.cx.simulate_keystrokes("cmd-a");
    for keys in ["backspace", "delete", "cmd-x", "alt-backspace", "cmd-v", "pageup"] {
        rig.cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
        rig.cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
        assert!(shown(&mut rig, "editor-menu-0").is_some(), "the menu is drawn");
        rig.cx.simulate_keystrokes(keys);
        rig.cx.run_until_parked();
        assert_eq!(view.read_with(&rig.cx, |v, cx| v.text(cx)), "ab\ncd\n", "{keys} left the text alone");
        rig.cx.simulate_keystrokes("escape");
        rig.cx.run_until_parked();
    }
}
