//! Search Everywhere: tabs, sections, streaming text results, actions.

mod common;

use common::{Rig, rig_with};
use gpui_kit::{Entity, TestAppContext};
use ide_gpui::everywhere::{Everywhere, Sec, Tab};

fn show(rig: &mut Rig) -> Entity<Everywhere> {
    rig.cx.update(|window, cx| rig.ws.update(cx, |w, cx| w.search_everywhere(Tab::All, window, cx)));
    rig.cx.run_until_parked();
    rig.ws.read_with(&rig.cx, |w, _| w.everywhere().clone())
}

#[gpui_kit::test]
fn typing_fills_sections_and_a_command_picks_a_tab(cx: &mut TestAppContext) {
    let mut rig = rig_with(cx, &[("needle.txt", b"say needle here\n"), ("other.txt", b"nothing\n")]);
    let e = show(&mut rig);
    assert!(e.read_with(&rig.cx, |e, _| e.is_open()));
    rig.cx.simulate_input("needle");
    let probe = e.clone();
    rig.until("file and text results", |cx| {
        probe.read_with(cx, |e, _| !e.entries(Sec::Files).is_empty() && !e.entries(Sec::Text).is_empty())
    });
    e.read_with(&rig.cx, |e, _| {
        assert_eq!(e.entries(Sec::Files)[0].label, "needle.txt");
        assert_eq!(e.entries(Sec::Text)[0].label, "say needle here");
        assert_eq!(e.titles()[0..2], ["Files", "Text"]);
    });

    rig.cx.update(|window, cx| e.update(cx, |e, cx| e.input().clone().update(cx, |i, cx| i.set_value("", window, cx))));
    rig.cx.simulate_input("/actions go to");
    rig.cx.run_until_parked();
    e.read_with(&rig.cx, |e, _| {
        assert_eq!(e.tab(), Tab::Actions);
        let labels: Vec<_> = e.entries(Sec::Actions).iter().map(|a| a.label.as_str()).collect();
        assert!(labels.contains(&"Go to Class"), "{labels:?}");
        assert!(e.entries(Sec::Files).is_empty());
    });
}

#[gpui_kit::test]
fn choosing_a_file_opens_it(cx: &mut TestAppContext) {
    let mut rig = rig_with(cx, &[("needle.txt", b"say needle here\n")]);
    let e = show(&mut rig);
    rig.cx.simulate_input("/files needle");
    let probe = e.clone();
    rig.until("the file", |cx| probe.read_with(cx, |e, _| !e.entries(Sec::Files).is_empty()));
    rig.cx.update(|window, cx| e.update(cx, |e, cx| e.choose(0, window, cx)));
    let ws = rig.ws.clone();
    rig.until("the tab", |cx| ws.read_with(cx, |w, cx| w.editors().read(cx).tabs().len() == 1));
    assert!(!e.read_with(&rig.cx, |e, _| e.is_open()));
}
