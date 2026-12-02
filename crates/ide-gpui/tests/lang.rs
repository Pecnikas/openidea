//! Language services reached through real keys against a real host (no language server needed).

mod common;

use common::rig_with;
use gpui_kit::TestAppContext;
use ide_core::{Diagnostic, IdeEvent, Pos, Range, Severity};
use ide_gpui::backend::BackendEvent;

#[gpui_kit::test]
fn ctrl_j_shows_the_diagnostic_under_the_caret(cx: &mut TestAppContext) {
    let mut rig = rig_with(cx, &[("a.txt", b"let x = bad;\n")]);
    rig.trust();
    let file = rig.project().canonicalize().unwrap().join("a.txt");
    rig.cx.update(|_, cx| ide_gpui::lsp::bind_keys(cx));
    let target = file.clone();
    rig.cx.update(|window, cx| rig.ws.update(cx, |w, cx| w.open_file(target, None, window, cx)));
    let ws = rig.ws.clone();
    rig.until("the tab", move |cx| ws.read_with(cx, |w, cx| w.editors().read(cx).tabs().len() == 1));
    let item = Diagnostic {
        range: Range::new(Pos::new(0, 8), Pos::new(0, 11)),
        severity: Severity::Error,
        message: "bad name".into(),
        source: None,
        code: None,
        unnecessary: false,
        deprecated: false,
        server: None,
    };
    let events = rig.ws.read_with(&rig.cx, |w, _| w.backend().events.clone());
    let event = IdeEvent::Diagnostics { path: file.into(), source: "test".into(), items: vec![item] };
    rig.cx.update(|_, cx| events.update(cx, |_, cx| cx.emit(BackendEvent::Ide(event))));
    rig.cx.run_until_parked();
    let state =
        rig.ws.read_with(&rig.cx, |w, cx| w.active_editor(cx)).unwrap().read_with(&rig.cx, |v, _| v.state.clone());
    state.update_in(&mut rig.cx, |s, window, cx| {
        s.set_selected_range(9..9, cx);
        s.focus(window, cx);
    });
    rig.cx.simulate_keystrokes("ctrl-j");
    rig.until("the hover", |cx| {
        state.read_with(cx, |s, _| s.hover_popover().is_some_and(|h| format!("{:?}", h.hover).contains("bad name")))
    });
}
