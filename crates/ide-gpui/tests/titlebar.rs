//! The title bar widgets open the popups the web ones have.

mod common;

use common::rig;
use gpui_kit::{Modifiers, TestAppContext};
use ide_gpui::workspace::Workspace;

#[gpui_kit::test]
fn the_project_widget_opens_its_popup_and_new_window_opens_a_window(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    rig.cx.run_until_parked();
    let widget = rig.ws.read_with(&rig.cx, |w, _| w.project_widget().clone());
    let button = rig.cx.debug_bounds("project-widget").expect("the project widget");
    rig.cx.simulate_click(button.center(), Modifiers::default());
    assert!(widget.read_with(&rig.cx, |w, _| w.is_open()));
    rig.cx.run_until_parked();
    let before = rig.cx.update(|_, cx| Workspace::open_windows(cx).len());
    let row = rig.cx.debug_bounds("project-new-window").expect("the New Window row");
    rig.cx.simulate_click(row.center(), Modifiers::default());
    rig.cx.run_until_parked();
    assert!(!widget.read_with(&rig.cx, |w, _| w.is_open()));
    assert_eq!(rig.cx.update(|_, cx| Workspace::open_windows(cx).len()), before + 1);
}

#[gpui_kit::test]
fn the_run_chooser_and_more_menu_open_as_popups(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    rig.cx.run_until_parked();
    let bar = rig.ws.read_with(&rig.cx, |w, _| w.run_bar().clone());
    let chooser = rig.cx.debug_bounds("run-chooser").expect("the chooser");
    rig.cx.simulate_click(chooser.center(), Modifiers::default());
    assert!(bar.read_with(&rig.cx, |b, _| b.menu_open()));
    rig.cx.run_until_parked();
    let more = rig.cx.debug_bounds("run-more").expect("the more button");
    rig.cx.simulate_click(more.center(), Modifiers::default());
    assert!(bar.read_with(&rig.cx, |b, _| b.menu_open()));
}
