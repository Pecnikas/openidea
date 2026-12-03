//! The hover waits 500 ms as web does.

mod common;

use common::rig_fake;
use gpui_kit::{Modifiers, MouseMoveEvent, TestAppContext};
use std::time::Duration;

#[gpui_kit::test]
fn hover_is_asked_after_half_a_second(cx: &mut TestAppContext) {
    let (mut rig, _) = rig_fake(cx, &[("a.fk", b"let value = 1;\n")]);
    let file = rig.project().join("a.fk");
    rig.cx.update(|window, cx| rig.ws.update(cx, |w, cx| w.open_file(file, None, window, cx)));
    let ws = rig.ws.clone();
    rig.until("the tab", move |cx| ws.read_with(cx, |w, cx| w.editors().read(cx).tabs().len() == 1));
    let view = rig.ws.read_with(&rig.cx, |w, cx| w.active_editor(cx)).unwrap();
    let state = view.read_with(&rig.cx, |v, _| v.state.clone());
    rig.cx.run_until_parked();
    let at = state.read_with(&rig.cx, |s, _| s.range_to_bounds(&(6..6)).unwrap().center());
    rig.cx.simulate_event(MouseMoveEvent { position: at, pressed_button: None, modifiers: Modifiers::default() });
    rig.cx.executor().advance_clock(Duration::from_millis(300));
    rig.cx.run_until_parked();
    assert_eq!(rig.asked("textDocument/hover"), 0);
    let r = &mut rig;
    r.until("the hover", |cx| {
        cx.executor().advance_clock(Duration::from_millis(250));
        true
    });
    let mut waited = 0;
    while rig.asked("textDocument/hover") == 0 && waited < 500 {
        rig.cx.executor().advance_clock(Duration::from_millis(20));
        rig.cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
        waited += 1;
    }
    assert_eq!(rig.asked("textDocument/hover"), 1);
}
