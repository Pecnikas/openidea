//! A quick fix chosen from the lightbulb list is applied once, as one undo step.

mod common;

use common::rig_fake;
use gpui_kit::TestAppContext;

#[gpui_kit::test]
fn alt_enter_then_enter_applies_the_fix_once_and_undoes_in_one_step(cx: &mut TestAppContext) {
    let (mut rig, _) = rig_fake(cx, &[("a.fk", b"let value = 1;\n")]);
    rig.cx.update(|_, cx| ide_gpui::keymap::bind(cx));
    let file = rig.project().join("a.fk");
    rig.cx.update(|window, cx| rig.ws.update(cx, |w, cx| w.open_file(file, None, window, cx)));
    let ws = rig.ws.clone();
    rig.until("the tab", |cx| ws.read_with(cx, |w, cx| w.editors().read(cx).tabs().len() == 1));
    rig.cx.run_until_parked();
    let view = rig.ws.read_with(&rig.cx, |w, cx| w.active_editor(cx)).unwrap();
    let text = |cx: &gpui_kit::VisualTestContext| view.read_with(cx, |v, cx| v.text(cx));
    rig.cx.simulate_keystrokes("alt-enter");
    let asked = rig.dir.path().join("fake_ls.log");
    rig.until("the list", |_| std::fs::read_to_string(&asked).unwrap_or_default().contains("textDocument/codeAction"));
    rig.cx.run_until_parked();
    rig.cx.simulate_keystrokes("enter");
    rig.until("the fix", |cx| text(cx) == "_let value = 1;\n");
    let end = std::time::Instant::now() + std::time::Duration::from_millis(500);
    rig.until("the time to pass", |_| std::time::Instant::now() >= end);
    assert_eq!(text(&rig.cx), "_let value = 1;\n");
    rig.cx.simulate_keystrokes("cmd-z");
    rig.until("the undo", |cx| text(cx) == "let value = 1;\n");
    let end = std::time::Instant::now() + std::time::Duration::from_millis(300);
    rig.until("the time to pass", |_| std::time::Instant::now() >= end);
    assert_eq!(text(&rig.cx), "let value = 1;\n");
}
