//! Back and forward across files with cmd-[ and cmd-], usages popup and super method.

mod common;

use common::{Rig, rig_fake};
use gpui_kit::TestAppContext;
use std::path::PathBuf;

fn active(rig: &Rig) -> PathBuf {
    rig.ws.read_with(&rig.cx, |w, cx| w.active_editor(cx).unwrap().read(cx).path.clone())
}

fn open(rig: &mut Rig, name: &str) {
    let file = rig.project().join(name);
    rig.cx.update(|window, cx| rig.ws.update(cx, |w, cx| w.open_file(file.clone(), None, window, cx)));
    let ws = rig.ws.clone();
    rig.until("the tab", |cx| ws.read_with(cx, |w, cx| w.active_editor(cx).is_some_and(|v| v.read(cx).path == file)));
    rig.cx.run_until_parked();
}

#[gpui_kit::test]
fn cmd_brackets_go_back_and_forward_across_files(cx: &mut TestAppContext) {
    let (mut rig, _) = rig_fake(cx, &[("a.fk", b"    x\n"), ("b.fk", b"y\n")]);
    rig.cx.update(|_, cx| ide_gpui::lsp::bind_keys(cx));
    open(&mut rig, "a.fk");
    open(&mut rig, "b.fk");
    let (a, b) = (rig.project().join("a.fk"), rig.project().join("b.fk"));
    assert_eq!(active(&rig), b);

    rig.cx.simulate_keystrokes("cmd-[");
    let ws = rig.ws.clone();
    rig.until("back to a", |cx| ws.read_with(cx, |w, cx| w.active_editor(cx).unwrap().read(cx).path == a));
    rig.cx.run_until_parked();
    let text = rig.ws.read_with(&rig.cx, |w, cx| w.active_editor(cx).unwrap().read(cx).text(cx));
    assert_eq!(text, "    x\n", "the key is not an outdent in the editor");

    rig.cx.simulate_keystrokes("cmd-]");
    let ws = rig.ws.clone();
    rig.until("forward to b", |cx| ws.read_with(cx, |w, cx| w.active_editor(cx).unwrap().read(cx).path == b));
    rig.cx.simulate_keystrokes("cmd-]");
    rig.cx.run_until_parked();
    assert_eq!(active(&rig), b, "nothing is left to go forward to");
    rig.cx.executor().advance_clock(std::time::Duration::from_secs(1));
}
