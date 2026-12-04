//! The header of a tool window: the Options menu, double click maximizes, middle click hides.

mod common;

use common::rig;
use gpui_kit::{Modifiers, MouseButton, MouseDownEvent, TestAppContext, point, px};
use ide_gpui::workspace::ToolId;

fn header_at(rig: &mut common::Rig) -> gpui_kit::Point<gpui_kit::Pixels> {
    rig.cx.update(|_, cx| rig.ws.update(cx, |w, cx| w.show_tool(ToolId::Terminal, cx)));
    rig.cx.run_until_parked();
    let island = rig.cx.debug_bounds("island-Terminal").expect("the Terminal window");
    island.origin + point(px(60.), px(12.))
}

fn press(rig: &mut common::Rig, at: gpui_kit::Point<gpui_kit::Pixels>, button: MouseButton, clicks: usize) {
    rig.cx.simulate_event(MouseDownEvent {
        position: at,
        button,
        modifiers: Modifiers::none(),
        click_count: clicks,
        first_mouse: false,
    });
    rig.cx.run_until_parked();
}

#[gpui_kit::test]
fn a_double_click_on_the_header_maximizes_and_the_options_menu_restores(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    let at = header_at(&mut rig);
    press(&mut rig, at, MouseButton::Left, 2);
    assert_eq!(rig.ws.read_with(&rig.cx, |w, _| w.maximized()), Some(ToolId::Terminal));
    let options = rig.cx.debug_bounds("options-Terminal").expect("the Options button");
    rig.cx.simulate_click(options.center(), Modifiers::default());
    rig.cx.run_until_parked();
    let restore = rig.cx.debug_bounds("tool-options-menu-0").expect("the Restore Size row");
    rig.cx.simulate_click(restore.center(), Modifiers::default());
    rig.cx.run_until_parked();
    assert_eq!(rig.ws.read_with(&rig.cx, |w, _| w.maximized()), None);
}

#[gpui_kit::test]
fn a_middle_click_on_the_header_hides_the_window(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    let at = header_at(&mut rig);
    press(&mut rig, at, MouseButton::Middle, 1);
    assert!(rig.cx.debug_bounds("island-Terminal").is_none());
}

#[gpui_kit::test]
fn cmd_3_shows_find_and_cmd_0_shows_commit_and_the_tooltips_carry_the_keys(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    rig.cx.update(|_, cx| ide_gpui::keymap::bind(cx));
    rig.cx.run_until_parked();
    rig.cx.simulate_keystrokes("cmd-3");
    rig.cx.update(|window, _| window.refresh());
    rig.cx.run_until_parked();
    assert!(rig.cx.debug_bounds("island-Find").is_some());
    rig.cx.simulate_keystrokes("cmd-0");
    rig.cx.update(|window, _| window.refresh());
    rig.cx.run_until_parked();
    assert!(rig.cx.debug_bounds("island-Commit").is_some());
    assert_eq!(ToolId::Search.shortcut(), Some("\u{2318}3"));
    assert_eq!(ToolId::Commit.shortcut(), Some("\u{2318}0"));
}
