//! The menus list every area, and an item is available only while its action can run.

mod common;

use common::rig;
use gpui_kit::{MenuItem, TestAppContext};
use ide_gpui::menus::{GitInit, GitPush, RunSelected, StopSelected, menus};

fn available(rig: &mut common::Rig, action: &dyn gpui_kit::Action) -> bool {
    rig.cx.run_until_parked();
    rig.cx.update(|window, cx| window.is_action_available(action, cx))
}

#[test]
fn every_area_has_a_menu() {
    let menus = menus();
    let names: Vec<_> = menus.iter().map(|m| m.name.to_string()).collect();
    assert_eq!(names, ["OpenIDEA", "File", "Edit", "View", "Navigate", "Code", "Run", "Git"]);
    let items = |name: &str| -> Vec<String> {
        let menu = menus.iter().find(|m| m.name == name).unwrap();
        menu.items
            .iter()
            .filter_map(|i| if let MenuItem::Action { name, .. } = i { Some(name.to_string()) } else { None })
            .collect()
    };
    assert!(
        ["Undo", "Redo", "Cut", "Copy", "Paste", "Select All"].iter().all(|n| items("Edit").contains(&n.to_string()))
    );
    assert_eq!(items("View").len(), 7);
    assert!(items("Navigate").iter().any(|n| n.starts_with("Go to Definition")));
    assert!(items("Code").iter().any(|n| n.starts_with("Rename")));
}

#[gpui_kit::test]
fn actions_that_cannot_run_are_not_available(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    assert!(!available(&mut rig, &RunSelected), "restricted project, no configuration");
    assert!(!available(&mut rig, &StopSelected));
    assert!(!available(&mut rig, &GitPush), "not a repository");
    assert!(available(&mut rig, &GitInit));

    rig.trust();
    let run = rig.ws.read_with(&rig.cx, |w, cx| w.run_bar().read(cx).run().clone());
    let config = ide_run::RunConfig {
        id: "t".into(),
        name: "t".into(),
        kind: "shell".into(),
        command: "sh".into(),
        args: vec!["-c".into(), "sleep 30".into()],
        cwd: None,
        env: Default::default(),
        detected: false,
        is_test: false,
        debug_adapter: None,
        allow_parallel: false,
        extras: Default::default(),
    };
    rig.cx.update(|_, cx| run.update(cx, |r, cx| r.save(config, cx)));
    let r = run.clone();
    rig.until("the configuration", |cx| r.read_with(cx, |r, _| r.selected_config().is_some()));
    assert!(available(&mut rig, &RunSelected));
    assert!(!available(&mut rig, &StopSelected));
    rig.cx.update(|_, cx| run.update(cx, |r, cx| r.run_selected(cx)));
    assert!(available(&mut rig, &StopSelected));
    rig.cx.update(|_, cx| run.update(cx, |r, cx| r.close_tab(0, cx)));
}
