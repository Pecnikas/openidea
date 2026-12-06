//! The TODO window: the comments with TODO or FIXME of real files, through the real project search.

mod common;

use common::{Rig, rig_with};
use gpui_kit::{AppContext as _, Entity, TestAppContext};
use ide_gpui::todo::{Scoped, TodoPanel};
use std::time::Duration;

type Shown = Vec<(String, Vec<(u32, String, String)>)>;

fn panel(rig: &mut Rig) -> Entity<TodoPanel> {
    let (backend, editors) = rig.ws.read_with(&rig.cx, |w, _| (w.backend().clone(), w.editors().clone()));
    rig.cx.update(|window, cx| cx.new(|cx| TodoPanel::new(backend, editors, window, cx)))
}

fn scanned(rig: &mut Rig, panel: &Entity<TodoPanel>) -> Shown {
    rig.cx.update(|_, cx| panel.update(cx, |p, cx| p.refresh(cx)));
    let p = panel.clone();
    rig.until("the scan", move |cx| p.read_with(cx, |p, _| !p.running()));
    panel.read_with(&rig.cx, |p, cx| p.shown(cx))
}

fn item(line: u32, keyword: &str, text: &str) -> (u32, String, String) {
    (line, keyword.to_owned(), text.to_owned())
}

#[gpui_kit::test]
fn the_window_lists_the_todo_comments_of_the_project_and_the_current_file(cx: &mut TestAppContext) {
    let mut rig = rig_with(
        cx,
        &[
            ("a.rs", b"// TODO: one\nlet s = \"TODO\";\nfn f() {} // FIXME two\n"),
            ("b.txt", b"# todo three\nplain text\n"),
        ],
    );
    let panel = panel(&mut rig);
    let both = scanned(&mut rig, &panel);
    assert_eq!(both, vec![("a.rs".to_owned(), vec![item(0, "TODO", "TODO: one"), item(2, "FIXME", "FIXME two")])]);

    assert_eq!(both.len(), 1, "Match Case is on from the start and drops the lower case keyword: {both:?}");
    rig.cx.update(|_, cx| panel.update(cx, |p, cx| p.toggle_case(cx)));
    let p = panel.clone();
    rig.until("the scan", move |cx| p.read_with(cx, |p, _| !p.running()));
    let both = panel.read_with(&rig.cx, |p, cx| p.shown(cx));

    rig.cx.update(|window, cx| panel.update(cx, |p, cx| p.set_filter("two", window, cx)));
    let filtered = panel.read_with(&rig.cx, |p, cx| p.shown(cx));
    assert_eq!(
        both,
        vec![
            ("a.rs".to_owned(), vec![item(0, "TODO", "TODO: one"), item(2, "FIXME", "FIXME two")]),
            ("b.txt".to_owned(), vec![item(0, "TODO", "todo three")]),
        ]
    );
    assert_eq!(filtered, vec![("a.rs".to_owned(), vec![item(2, "FIXME", "FIXME two")])]);
    rig.cx.update(|window, cx| panel.update(cx, |p, cx| p.set_filter("", window, cx)));

    rig.cx.update(|_, cx| panel.update(cx, |p, cx| p.collapse_all(true, cx)));
    assert_eq!(panel.read_with(&rig.cx, |p, _| p.collapsed_count()), 2);

    let file = rig.project().join("b.txt");
    rig.cx.update(|window, cx| rig.ws.update(cx, |w, cx| w.open_file(file, None, window, cx)));
    let ws = rig.ws.clone();
    rig.until("the tab", |cx| ws.read_with(cx, |w, cx| w.active_editor(cx).is_some()));
    rig.cx.update(|_, cx| panel.update(cx, |p, cx| p.set_current_file(true, cx)));
    let p = panel.clone();
    rig.until("the scan", move |cx| p.read_with(cx, |p, _| !p.running()));
    let here = panel.read_with(&rig.cx, |p, cx| p.shown(cx));
    assert_eq!(here.len(), 1);
    assert!(here[0].0.ends_with("b.txt"), "{here:?}");
    assert_eq!(here[0].1, vec![item(0, "TODO", "todo three")]);
}

#[gpui_kit::test]
fn a_click_opens_the_file_at_the_line_and_shows_it_in_the_preview(cx: &mut TestAppContext) {
    let mut rig = rig_with(cx, &[("a.rs", b"fn a() {}\nfn b() {}\n// TODO: later\nfn c() {}\n")]);
    let panel = panel(&mut rig);
    scanned(&mut rig, &panel);
    let file = rig.project().join("a.rs");
    rig.cx.update(|window, cx| panel.update(cx, |p, cx| p.select(file, 2, 3, window, cx)));
    let ws = rig.ws.clone();
    rig.until("the tab", |cx| ws.read_with(cx, |w, cx| w.active_editor(cx).is_some()));
    let view = rig.ws.read_with(&rig.cx, |w, cx| w.active_editor(cx)).unwrap();
    rig.until("the caret", |cx| view.read_with(cx, |v, cx| v.cursor(cx).line) == 2);
    let p = panel.clone();
    rig.until("the preview", move |cx| p.read_with(cx, |p, _| !p.preview_lines().is_empty()));
    assert!(panel.read_with(&rig.cx, |p, _| p.preview_lines()).contains(&"// TODO: later".to_owned()));
}

#[gpui_kit::test]
fn a_file_changed_on_disk_is_scanned_again_and_the_scope_tab_lists_the_open_files(cx: &mut TestAppContext) {
    let mut rig = rig_with(cx, &[("a.rs", b"// TODO: one\n"), ("b.rs", b"fn b() {}\n")]);
    let panel = panel(&mut rig);
    scanned(&mut rig, &panel);
    std::fs::write(rig.project().join("b.rs"), b"// FIXME: later\n").unwrap();
    let p = panel.clone();
    rig.until("the rescan", move |cx| {
        cx.executor().advance_clock(Duration::from_millis(200));
        p.read_with(cx, |p, cx| p.shown(cx).len() == 2)
    });
    std::fs::remove_file(rig.project().join("a.rs")).unwrap();
    let p = panel.clone();
    rig.until("the removal", move |cx| {
        cx.executor().advance_clock(Duration::from_millis(200));
        p.read_with(cx, |p, cx| p.shown(cx).len() == 1)
    });

    let file = rig.project().join("b.rs");
    rig.cx.update(|window, cx| rig.ws.update(cx, |w, cx| w.open_file(file, None, window, cx)));
    let ws = rig.ws.clone();
    rig.until("the tab", |cx| ws.read_with(cx, |w, cx| w.active_editor(cx).is_some()));
    rig.cx.update(|_, cx| panel.update(cx, |p, cx| p.set_scope(Scoped::Open, cx)));
    let p = panel.clone();
    rig.until("the scan", move |cx| p.read_with(cx, |p, _| !p.running()));
    let open = panel.read_with(&rig.cx, |p, cx| p.shown(cx));
    assert_eq!(open.len(), 1, "{open:?}");
    assert!(open[0].0.ends_with("b.rs"), "{open:?}");
    assert_eq!(open[0].1, vec![item(0, "FIXME", "FIXME: later")]);
}
