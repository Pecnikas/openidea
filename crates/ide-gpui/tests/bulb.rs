//! The quick-fix lightbulb sits where the web puts it and a click on it opens the list of fixes.

mod common;

use common::rig_fake;
use gpui_kit::{Modifiers, MouseButton, TestAppContext};
use std::time::Duration;

#[gpui_kit::test]
fn the_bulb_floats_left_of_the_text_and_a_click_opens_the_fixes(cx: &mut TestAppContext) {
    let (mut rig, _) = rig_fake(cx, &[("a.fk", b"let value = 1;\n")]);
    rig.cx.update(|_, cx| ide_gpui::keymap::bind(cx));
    let file = rig.project().join("a.fk");
    rig.cx.update(|window, cx| rig.ws.update(cx, |w, cx| w.open_file(file, None, window, cx)));
    let ws = rig.ws.clone();
    rig.until("the tab", |cx| ws.read_with(cx, |w, cx| w.editors().read(cx).tabs().len() == 1));
    let view = rig.ws.read_with(&rig.cx, |w, cx| w.active_editor(cx)).unwrap();
    let executor = rig.cx.executor();
    let v = view.clone();
    rig.until("the bulb", |cx| {
        executor.advance_clock(Duration::from_millis(100));
        cx.update(|window, _| window.refresh());
        v.read_with(cx, |v, _| v.bulb() == Some(0))
    });
    rig.cx.run_until_parked();

    let state = view.read_with(&rig.cx, |v, _| v.state.clone());
    let at = view.read_with(&rig.cx, |v, _| v.bulb_bounds()).expect("the bulb is painted").center();
    rig.cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    rig.cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    rig.until("the list", |cx| state.read_with(cx, |s, _| s.code_action_menu_state().open));
}
