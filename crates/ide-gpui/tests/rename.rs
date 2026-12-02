//! Rename in place through real keys against the fake language server.

mod common;

use common::{Rig, rig_fake};
use gpui_kit::{Entity, TestAppContext};
use ide_gpui::editor::DocView;

fn view(rig: &Rig) -> Entity<DocView> {
    rig.ws.read_with(&rig.cx, |w, cx| w.active_editor(cx)).expect("an open tab")
}

fn text(rig: &Rig) -> String {
    view(rig).read_with(&rig.cx, |v, cx| v.text(cx))
}

fn open(rig: &mut Rig, body_len: usize) {
    rig.cx.update(|_, cx| ide_gpui::keymap::bind(cx));
    let file = rig.project().canonicalize().unwrap().join("a.fk");
    rig.cx.update(|window, cx| rig.ws.update(cx, |w, cx| w.open_file(file, None, window, cx)));
    let ws = rig.ws.clone();
    rig.until("the tab", |cx| ws.read_with(cx, |w, cx| w.editors().read(cx).tabs().len() == 1));
    let v = view(rig);
    rig.until("synced", |cx| v.read_with(cx, |v, cx| v.text(cx).len() == body_len));
    rig.cx.run_until_parked();
}

fn session(rig: &Rig) -> bool {
    view(rig).read_with(&rig.cx, |v, _| v.rename_active())
}

fn start(rig: &mut Rig) {
    let state = view(rig).read_with(&rig.cx, |v, _| v.state.clone());
    rig.cx.update(|_, cx| state.update(cx, |s, cx| s.set_selected_range(5..5, cx)));
    rig.cx.simulate_keystrokes("shift-f6");
    for _ in 0..50 {
        if session(rig) {
            break;
        }
        rig.cx.executor().advance_clock(std::time::Duration::from_millis(100));
        rig.cx.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(session(rig), "the session started");
}

const BODY: &[u8] = b"let foo = 1;\nuse(foo);\n";

#[gpui_kit::test]
fn typing_the_name_changes_its_occurrences_and_escape_restores_it(cx: &mut TestAppContext) {
    let (mut rig, _) = rig_fake(cx, &[("a.fk", BODY)]);
    open(&mut rig, BODY.len());
    start(&mut rig);
    rig.cx.simulate_input("bar");
    rig.cx.update(|window, _| window.refresh());
    rig.cx.run_until_parked();
    assert_eq!(text(&rig), "let bar = 1;\nuse(bar);\n");
    rig.cx.simulate_keystrokes("escape");
    rig.cx.run_until_parked();
    assert_eq!(text(&rig), "let foo = 1;\nuse(foo);\n");
    assert!(!session(&rig));
}

#[gpui_kit::test]
fn enter_renames_through_the_server_from_the_original_text(cx: &mut TestAppContext) {
    let (mut rig, _) = rig_fake(cx, &[("a.fk", BODY)]);
    open(&mut rig, BODY.len());
    start(&mut rig);
    rig.cx.simulate_input("bar");
    rig.cx.update(|window, _| window.refresh());
    rig.cx.run_until_parked();
    rig.cx.simulate_keystrokes("enter");
    let v = view(&rig);
    for _ in 0..100 {
        if v.read_with(&rig.cx, |v, cx| v.text(cx)) == "let bar = 1;\nuse(bar);\n" && !session(&rig) {
            break;
        }
        rig.cx.executor().advance_clock(std::time::Duration::from_millis(100));
        rig.cx.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(text(&rig), "let bar = 1;\nuse(bar);\n");
    assert!(!session(&rig));
}
