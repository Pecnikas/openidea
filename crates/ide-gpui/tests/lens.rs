//! Code lens rows above declarations: usages from the fake server, authors from git blame.

mod common;

use common::{Rig, rig_fake, rig_fake_with};
use gpui_kit::{Entity, Modifiers, TestAppContext};
use ide_gpui::editor::DocView;
use ide_gpui::workspace::ToolId;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_AUTHOR_NAME", "Ann")
        .env("GIT_AUTHOR_EMAIL", "ann@example.com")
        .env("GIT_COMMITTER_NAME", "Ann")
        .env("GIT_COMMITTER_EMAIL", "ann@example.com")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

fn open(rig: &mut Rig) -> Entity<DocView> {
    let file = rig.project().join("a.fk");
    rig.cx.update(|window, cx| rig.ws.update(cx, |w, cx| w.open_file(file, None, window, cx)));
    let ws = rig.ws.clone();
    rig.until("the tab", |cx| ws.read_with(cx, |w, cx| w.editors().read(cx).tabs().len() == 1));
    rig.ws.read_with(&rig.cx, |w, cx| w.active_editor(cx)).unwrap()
}

fn wait(rig: &mut Rig, what: &str, step: u64, mut done: impl FnMut(&mut gpui_kit::VisualTestContext) -> bool) {
    let executor = rig.cx.executor();
    rig.until(what, |cx| {
        executor.advance_clock(Duration::from_millis(step));
        cx.update(|window, _| window.refresh());
        done(cx)
    });
}

type Row = (u32, Option<usize>, Option<String>);

fn rows<C: gpui_kit::AppContext>(cx: &C, view: &Entity<DocView>) -> Vec<Row> {
    view.read_with(cx, |v, _| v.lens.rows.borrow().iter().map(|r| (r.anchor, r.usages, r.author.clone())).collect())
}

#[gpui_kit::test]
fn lens_rows_show_usages_and_author_and_a_click_opens_the_usages(cx: &mut TestAppContext) {
    let (mut rig, _) = rig_fake_with(cx, &[("a.fk", b"fn alpha() {}\n\nfn beta() {}\n")], |project| {
        git(project, &["init", "-q"]);
        git(project, &["add", "."]);
        git(project, &["commit", "-q", "-m", "first"]);
    });
    let view = open(&mut rig);

    let v = view.clone();
    wait(&mut rig, "the lens rows", 100, |cx| rows(cx, &v).len() == 2);
    let found = rows(&rig.cx, &view);
    assert_eq!((found[0].0, found[0].1), (0, Some(1)));
    assert_eq!(found[1].0, 2);
    assert!(found[0].2.as_deref().is_some_and(|a| a.starts_with("Ann ")), "{:?}", found[0].2);

    let v = view.clone();
    wait(&mut rig, "the painted lens", 100, |cx| v.read_with(cx, |v, _| v.lens.hits.borrow().len() == 4));
    let (usages, text) = view.read_with(&rig.cx, |v, cx| {
        let hits = v.lens.hits.borrow();
        (hits[0].bounds, v.state.read(cx).range_to_bounds(&(0..0)).unwrap())
    });
    assert!(usages.bottom() <= text.top() + gpui_kit::px(1.), "the row stands above its declaration");

    let asked = rig.asked("textDocument/references");
    rig.cx.simulate_click(usages.center(), Modifiers::default());
    let ws = rig.ws.clone();
    wait(&mut rig, "the usages", 100, |cx| {
        ws.read_with(cx, |w, _| {
            let (a, b) = w.open_tools();
            a == Some(ToolId::Search) || b == Some(ToolId::Search)
        })
    });
    assert!(rig.asked("textDocument/references") > asked, "the click asks for the usages of the declaration");
    rig.cx.executor().advance_clock(Duration::from_secs(1));
}

#[gpui_kit::test]
fn counts_wait_900_ms_after_an_edit_and_cover_only_what_is_in_view(cx: &mut TestAppContext) {
    let text: String = (0..200).map(|i| format!("fn f{i}() {{}}\n")).collect();
    let (mut rig, _) = rig_fake(cx, &[("a.fk", text.as_bytes())]);
    let view = open(&mut rig);
    let v = view.clone();
    wait(&mut rig, "the first pass", 100, |cx| !rows(cx, &v).is_empty());
    let first = rows(&rig.cx, &view).len();
    assert!(first < 100, "{first} rows for 200 declarations");
    assert!(rig.asked("textDocument/references") < 100);

    let asked = rig.asked("textDocument/references");
    let state = view.read_with(&rig.cx, |v, _| v.state.clone());
    state.update_in(&mut rig.cx, |s, window, cx| {
        s.focus(window, cx);
        s.set_cursor_position(gpui_kit::component::input::Position::new(0, 0), window, cx);
    });
    rig.cx.simulate_keystrokes("x");
    rig.cx.executor().advance_clock(Duration::from_millis(700));
    rig.cx.run_until_parked();
    assert_eq!(rig.asked("textDocument/references"), asked, "nothing is asked before 900 ms");
    let log = rig.dir.path().join("fake_ls.log");
    let count = move || {
        std::fs::read_to_string(&log)
            .unwrap_or_default()
            .lines()
            .filter(|l| l.starts_with("textDocument/references"))
            .count()
    };
    wait(&mut rig, "the pass after the edit", 100, |_| count() > asked);
    rig.cx.executor().advance_clock(Duration::from_secs(1));
}

#[gpui_kit::test]
fn a_lens_scrolled_under_the_top_edge_is_cut_there(cx: &mut TestAppContext) {
    let text: String = (0..60).map(|i| format!("fn f{i}() {{}}\n")).collect();
    let (mut rig, _) = rig_fake(cx, &[("a.fk", text.as_bytes())]);
    let view = open(&mut rig);
    let v = view.clone();
    wait(&mut rig, "the painted lens", 100, |cx| v.read_with(cx, |v, _| !v.lens.hits.borrow().is_empty()));
    let area = view.read_with(&rig.cx, |v, cx| v.state.read(cx).input_bounds());
    for _ in 0..24 {
        rig.cx.simulate_event(gpui_kit::ScrollWheelEvent {
            position: area.center(),
            delta: gpui_kit::ScrollDelta::Pixels(gpui_kit::point(gpui_kit::px(0.), gpui_kit::px(-5.))),
            ..Default::default()
        });
        rig.cx.update(|window, _| window.refresh());
        rig.cx.run_until_parked();
        view.read_with(&rig.cx, |v, _| {
            for hit in v.lens.hits.borrow().iter() {
                assert!(hit.bounds.top() >= area.top(), "{:?} above {:?}", hit.bounds, area);
            }
        });
    }
    rig.cx.executor().advance_clock(Duration::from_secs(1));
}

#[gpui_kit::test]
fn the_pinned_lines_follow_the_scroll_of_the_frame_with_lens_rows_above_the_scopes(cx: &mut TestAppContext) {
    let text: String = (0..12)
        .map(|c| format!("class C{c}\n{}", (0..6).map(|f| format!("    fn f{c}_{f}() {{}}\n")).collect::<String>()))
        .collect();
    let (mut rig, _) = rig_fake(cx, &[("a.fk", text.as_bytes())]);
    let view = open(&mut rig);
    let v = view.clone();
    wait(&mut rig, "the lens rows", 100, |cx| !rows(cx, &v).is_empty());
    let area = view.read_with(&rig.cx, |v, cx| v.state.read(cx).input_bounds());
    let rows_of = |rig: &mut Rig| -> Vec<u32> {
        view.update(&mut rig.cx, |v, cx| ide_gpui::deco_ui::pinned(v, cx).iter().map(|p| p.row).collect())
    };
    let mut checked = 0;
    for _ in 0..40 {
        rig.cx.simulate_event(gpui_kit::ScrollWheelEvent {
            position: area.center(),
            delta: gpui_kit::ScrollDelta::Pixels(gpui_kit::point(gpui_kit::px(0.), gpui_kit::px(-23.))),
            ..Default::default()
        });
        let early = rows_of(&mut rig);
        rig.cx.update(|window, _| window.refresh());
        rig.cx.run_until_parked();
        assert_eq!(early, rows_of(&mut rig), "pinned lines of the frame after the scroll");
        checked += usize::from(!early.is_empty());
    }
    assert!(checked > 10, "scopes were pinned in {checked} frames");
    rig.cx.executor().advance_clock(Duration::from_secs(1));
}

#[gpui_kit::test]
fn a_server_becoming_ready_recounts_the_usages(cx: &mut TestAppContext) {
    let (mut rig, log) = rig_fake(cx, &[("a.fk", b"fn alpha() {}\n")]);
    let empty = log.with_extension("log.refs_empty");
    std::fs::write(&empty, "").unwrap();
    let view = open(&mut rig);
    let v = view.clone();
    wait(&mut rig, "the first count", 100, |cx| !rows(cx, &v).is_empty());
    assert_eq!(rows(&rig.cx, &view)[0].1, Some(0), "the server did not know the references yet");

    std::fs::remove_file(&empty).unwrap();
    let before = rig.asked("textDocument/references");
    let events = rig.ws.read_with(&rig.cx, |w, _| w.backend().events.clone());
    let ready = ide_core::IdeEvent::LanguageServer {
        server: ide_core::ServerId(7),
        name: "fake-ls".into(),
        label: None,
        status: ide_core::event::ServerStatus::Ready,
        message: None,
    };
    rig.cx.update(|_, cx| events.update(cx, |_, cx| cx.emit(ide_gpui::backend::BackendEvent::Ide(ready))));
    let v = view.clone();
    wait(&mut rig, "the recount", 100, |cx| rows(cx, &v)[0].1 == Some(1));
    assert!(rig.asked("textDocument/references") > before);
}

#[gpui_kit::test]
fn a_count_the_server_could_not_give_is_asked_again(cx: &mut TestAppContext) {
    let (mut rig, log) = rig_fake(cx, &[("a.fk", b"fn alpha() {}\n")]);
    std::fs::write(format!("{}.refs_fail", log.display()), "").unwrap();
    let view = open(&mut rig);
    let v = view.clone();
    wait(&mut rig, "the retried count", 500, |cx| rows(cx, &v).len() == 1);
    assert_eq!(rows(&rig.cx, &view)[0].1, Some(1));
    assert!(rig.asked("textDocument/references") >= 2);
    rig.cx.executor().advance_clock(Duration::from_secs(1));
}
