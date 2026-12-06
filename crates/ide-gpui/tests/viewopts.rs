//! View options: editor font zoom and soft wrap following the settings.

mod common;

use common::{Rig, rig_with};
use gpui_kit::{Entity, TestAppContext};
use ide_gpui::editor::DocView;

fn open(rig: &mut Rig, name: &str, tabs: usize) -> Entity<DocView> {
    let file = rig.project().join(name);
    rig.cx.update(|window, cx| rig.ws.update(cx, |w, cx| w.open_file(file, None, window, cx)));
    let ws = rig.ws.clone();
    rig.until("the tab", |cx| ws.read_with(cx, |w, cx| w.editors().read(cx).tabs().len() == tabs));
    rig.cx.run_until_parked();
    rig.ws.read_with(&rig.cx, |w, cx| w.active_editor(cx)).expect("an open tab")
}

#[gpui_kit::test]
fn zoom_changes_the_row_height_of_open_editors(cx: &mut TestAppContext) {
    let mut rig = rig_with(cx, &[("a.rs", b"fn main() {}\n")]);
    let view = open(&mut rig, "a.rs", 1);
    let state = view.read_with(&rig.cx, |v, _| v.state.clone());
    let before = state.read_with(&rig.cx, |s, _| s.line_height());
    rig.cx.update(|_, cx| rig.ws.update(cx, |w, cx| w.zoom_editors(4, cx)));
    rig.cx.run_until_parked();
    let after = state.read_with(&rig.cx, |s, _| s.line_height());
    rig.cx.update(|_, cx| rig.ws.update(cx, |w, cx| w.zoom_editors(0, cx)));
    assert!(after > before, "{before:?} -> {after:?}");
}

#[gpui_kit::test]
fn a_settings_change_moves_soft_wrap_of_open_editors(cx: &mut TestAppContext) {
    let long = format!("{}\n", "word ".repeat(400));
    let mut rig = rig_with(cx, &[("a.md", long.as_bytes())]);
    let view = open(&mut rig, "a.md", 1);
    let state = view.read_with(&rig.cx, |v, _| v.state.clone());
    rig.cx.run_until_parked();
    let rows = |rig: &mut Rig| state.read_with(&rig.cx, |s, _| s.display_map().wrap_row_count());
    assert!(rows(&mut rig) > 2, "{}", rows(&mut rig));
    let backend = rig.ws.read_with(&rig.cx, |w, _| w.backend().clone());
    rig.cx.update(|_, cx| {
        backend
            .call(cx, |host, w| async move {
                ide_host::ops::project::settings_set(
                    &host,
                    &w,
                    ide_workspace::SettingsScope::Global,
                    "editor.softWrap".into(),
                    "false".into(),
                )
                .map(drop)
            })
            .detach()
    });
    let s = state.clone();
    rig.until("wrap off", |cx| {
        cx.update(|window, _| window.refresh());
        s.read_with(cx, |s, _| s.display_map().wrap_row_count() <= 2)
    });
}
