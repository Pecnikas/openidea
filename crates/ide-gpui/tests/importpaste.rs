//! Imports on paste: a pasted unresolved name gets the import fix of the language server, per `editor.autoImport.importsOnPaste`.

mod common;

use common::rig_fake;
use gpui_kit::component::input::{Paste, Position};
use gpui_kit::{ClipboardItem, TestAppContext};

fn pasted(cx: &mut TestAppContext, mode: &str) -> (String, bool) {
    let (mut rig, _) = rig_fake(cx, &[("a.fk", b"fn main() {\n    \n}\n")]);
    let backend = rig.ws.read_with(&rig.cx, |w, _| w.backend().clone());
    ide_host::ops::project::settings_set(
        &backend.host,
        &backend.window,
        ide_workspace::settings::SettingsScope::Global,
        "editor.autoImport.importsOnPaste".into(),
        format!("\"{mode}\""),
    )
    .unwrap();
    let file = rig.project().join("a.fk");
    rig.cx.update(|window, cx| rig.ws.update(cx, |w, cx| w.open_file(file, None, window, cx)));
    let ws = rig.ws.clone();
    rig.until("the tab", |cx| ws.read_with(cx, |w, cx| w.editors().read(cx).tabs().len() == 1));
    let view = rig.ws.read_with(&rig.cx, |w, cx| w.active_editor(cx)).unwrap();
    let state = view.read_with(&rig.cx, |v, _| v.state.clone());
    rig.cx.update(|window, cx| {
        state.update(cx, |s, cx| {
            s.set_cursor_position(Position::new(1, 4), window, cx);
            s.focus(window, cx);
        });
        cx.write_to_clipboard(ClipboardItem::new_string("UnresolvedThing(1)".into()));
    });
    rig.cx.run_until_parked();
    rig.cx.dispatch_action(Paste);
    for _ in 0..100 {
        rig.cx.executor().advance_clock(std::time::Duration::from_millis(50));
        rig.cx.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let text = view.read_with(&rig.cx, |v, cx| v.text(cx));
    let menu = view.read_with(&rig.cx, |v, _| ide_gpui::importpaste::listed(v));
    (text, menu)
}

#[gpui_kit::test]
fn always_adds_the_import_of_a_pasted_unresolved_name(cx: &mut TestAppContext) {
    let (text, _) = pasted(cx, "always");
    assert_eq!(text, "use lib::UnresolvedThing;\nfn main() {\n    UnresolvedThing(1)\n}\n");
}

#[gpui_kit::test]
fn ask_lists_the_import_and_never_leaves_the_text_alone(cx: &mut TestAppContext) {
    let (text, menu) = pasted(cx, "ask");
    assert_eq!(text, "fn main() {\n    UnresolvedThing(1)\n}\n");
    assert!(menu);
}

#[gpui_kit::test]
fn never_leaves_the_text_alone(cx: &mut TestAppContext) {
    let (text, menu) = pasted(cx, "never");
    assert_eq!(text, "fn main() {\n    UnresolvedThing(1)\n}\n");
    assert!(!menu);
}
