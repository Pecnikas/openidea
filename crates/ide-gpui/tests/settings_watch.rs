//! A hand edit of the app's `settings.toml` reaches the open editors without a restart.

mod common;

use gpui_kit::TestAppContext;
use std::time::Duration;

#[gpui_kit::test]
fn a_hand_edit_of_settings_toml_shows_whitespace_in_an_open_editor(cx: &mut TestAppContext) {
    let mut rig = common::rig_with(cx, &[("a.txt", b"a b\n")]);
    let file = rig.project().join("a.txt");
    rig.cx.update(|window, cx| rig.ws.update(cx, |w, cx| w.open_file(file, None, window, cx)));
    let ws = rig.ws.clone();
    rig.until("the tab", move |cx| ws.read_with(cx, |w, cx| w.editors().read(cx).tabs().len() == 1));
    let view = rig.ws.read_with(&rig.cx, |w, cx| w.active_editor(cx)).unwrap();
    let state = view.read_with(&rig.cx, |v, _| v.state.clone());
    assert!(!rig.cx.update(|_, cx| ide_gpui::viewopts::shown(&state, cx))[1]);

    std::fs::write(rig.dir.path().join("config/settings.toml"), "[editor]\nshowWhitespace = true\n").unwrap();
    rig.until("the edit", |cx| {
        cx.executor().advance_clock(Duration::from_millis(200));
        cx.update(|_, cx| ide_gpui::viewopts::shown(&state, cx))[1]
    });
}

#[gpui_kit::test]
fn an_empty_or_broken_settings_file_keeps_the_previous_settings(cx: &mut TestAppContext) {
    let mut rig = common::rig_with(cx, &[("a.txt", b"a b\n")]);
    let file = rig.project().join("a.txt");
    rig.cx.update(|window, cx| rig.ws.update(cx, |w, cx| w.open_file(file, None, window, cx)));
    let ws = rig.ws.clone();
    rig.until("the tab", move |cx| ws.read_with(cx, |w, cx| w.editors().read(cx).tabs().len() == 1));
    let view = rig.ws.read_with(&rig.cx, |w, cx| w.active_editor(cx)).unwrap();
    let state = view.read_with(&rig.cx, |v, _| v.state.clone());
    let config = rig.dir.path().join("config/settings.toml");
    std::fs::write(&config, "[editor]\nshowWhitespace = true\n").unwrap();
    rig.until("the edit", |cx| cx.update(|_, cx| ide_gpui::viewopts::shown(&state, cx))[1]);

    for broken in ["", "[editor\nshowWhitespace = "] {
        std::fs::write(&config, broken).unwrap();
        for _ in 0..30 {
            rig.cx.run_until_parked();
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(rig.cx.update(|_, cx| ide_gpui::viewopts::shown(&state, cx))[1], "{broken:?}");
    }
}
