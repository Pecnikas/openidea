//! The project tree: header buttons, follow the editor, multiple selection, keys and speed search, context menu, new item.

use gpui_kit::{
    AppContext as _, Bounds, Entity, Modifiers, MouseButton, Pixels, TestAppContext, VisualTestContext, WindowOptions,
};
use ide_gpui::backend::{Backend, Dirs};
use ide_gpui::tree::Tree;
use ide_gpui::workspace::Workspace;
use std::path::PathBuf;
use std::time::{Duration, Instant};

struct Rig {
    ws: Entity<Workspace>,
    cx: VisualTestContext,
    project: PathBuf,
    _dir: tempfile::TempDir,
}

impl Rig {
    fn until(&mut self, what: &str, mut done: impl FnMut(&mut Rig) -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        while !done(self) {
            assert!(Instant::now() < end, "timed out waiting for {what}");
            self.cx.executor().advance_clock(Duration::from_millis(100));
            self.cx.run_until_parked();
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn tree(&self) -> Entity<Tree> {
        self.ws.read_with(&self.cx, |w, _| w.tree().clone())
    }

    fn visible(&self) -> Vec<String> {
        self.tree().read_with(&self.cx, |t, _| t.visible())
    }

    fn selection(&self) -> Vec<String> {
        let names = |p: Vec<PathBuf>| p.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        self.tree().read_with(&self.cx, |t, _| names(t.selection()))
    }

    fn focus_tree(&mut self) {
        let tree = self.tree();
        self.cx.update(|window, cx| {
            let handle = gpui_kit::Focusable::focus_handle(tree.read(cx), cx);
            window.focus(&handle, cx)
        });
        self.cx.run_until_parked();
    }

    fn bounds(&mut self, selector: &'static str) -> Bounds<Pixels> {
        self.cx.run_until_parked();
        self.cx.update(|window, _| window.refresh());
        self.cx.run_until_parked();
        self.cx.debug_bounds(selector).unwrap_or_else(|| panic!("no element {selector}"))
    }

    fn click_with(&mut self, selector: &'static str, modifiers: Modifiers) {
        let at = self.bounds(selector).center();
        self.cx.simulate_click(at, modifiers);
        self.cx.run_until_parked();
    }

    fn click(&mut self, selector: &'static str) {
        self.click_with(selector, Modifiers::none());
    }

    fn prompt(&self) -> Option<String> {
        let overlay = self.ws.read_with(&self.cx, |w, _| w.overlay().clone());
        overlay.read_with(&self.cx, |o, _| o.title().map(str::to_owned))
    }

    fn answer(&mut self, label: &'static str) {
        let overlay = self.ws.read_with(&self.cx, |w, _| w.overlay().clone());
        self.cx.update(|window, cx| overlay.update(cx, |o, cx| o.choose(label, window, cx)));
        self.cx.run_until_parked();
    }
}

fn rig(cx: &mut TestAppContext) -> Rig {
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("project");
    std::fs::create_dir_all(project.join("sub")).unwrap();
    for name in ["a.txt", "b.txt", "bee.txt", "sub/c.txt"] {
        std::fs::write(project.join(name), name).unwrap();
    }
    let project = project.canonicalize().unwrap();
    let (start, base) = (project.clone(), dir.path().to_path_buf());
    let (handle, ws) = cx.update(|cx| {
        gpui_kit::init(cx);
        ide_gpui::keymap::bind(cx);
        Backend::init(cx, Dirs::under(&base)).unwrap();
        gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
            cx.new(|cx| Workspace::new(Some(start), window, cx))
        })
        .unwrap()
    });
    let mut rig = Rig { ws, cx: VisualTestContext::from_window(handle, cx), project, _dir: dir };
    rig.until("the listing", |r| r.visible() == ["sub", "a.txt", "b.txt", "bee.txt"]);
    rig
}

#[gpui_kit::test]
fn the_header_collapses_and_the_tree_follows_the_editor(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    rig.click("tree-row-0");
    rig.until("sub open", |r| r.visible().contains(&"c.txt".to_owned()));
    rig.click("tree-collapse");
    assert_eq!(rig.visible(), ["sub", "a.txt", "b.txt", "bee.txt"]);

    rig.click("tree-options-button");
    rig.click("tree-options-20");
    assert!(rig.tree().read_with(&rig.cx, |t, _| t.autoscroll()));
    assert!(rig.cx.debug_bounds("tree-locate").is_none(), "Select Opened File hides while the tree follows");
    let file = rig.project.join("sub/c.txt");
    rig.cx.update(|window, cx| rig.ws.update(cx, |w, cx| w.open_file(file, None, window, cx)));
    rig.until("the file selected in the tree", |r| {
        r.selection() == ["c.txt"] && r.visible().contains(&"c.txt".to_owned())
    });
}

#[gpui_kit::test]
fn several_rows_are_selected_and_deleted_together(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    rig.click("tree-row-1");
    rig.click_with("tree-row-3", Modifiers::shift());
    assert_eq!(rig.selection(), ["a.txt", "b.txt", "bee.txt"]);
    rig.click_with("tree-row-2", Modifiers::command());
    assert_eq!(rig.selection(), ["a.txt", "bee.txt"]);
    rig.focus_tree();
    rig.cx.simulate_keystrokes("delete");
    assert_eq!(rig.prompt().as_deref(), Some("Delete 2 items?"));
    rig.answer("Delete");
    rig.until("the files to go", |r| !r.project.join("a.txt").exists() && !r.project.join("bee.txt").exists());
    assert!(rig.project.join("b.txt").exists());
}

#[gpui_kit::test]
fn arrow_keys_and_speed_search_move_the_selection(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    rig.click("tree-row-1");
    rig.focus_tree();
    rig.cx.simulate_keystrokes("down");
    assert_eq!(rig.selection(), ["b.txt"]);
    rig.cx.simulate_keystrokes("home right");
    rig.until("sub open", |r| r.visible().contains(&"c.txt".to_owned()));
    rig.cx.simulate_keystrokes("right");
    assert_eq!(rig.selection(), ["c.txt"]);
    rig.cx.simulate_keystrokes("left left");
    assert!(!rig.visible().contains(&"c.txt".to_owned()));
    rig.cx.simulate_keystrokes("b e");
    assert_eq!(rig.tree().read_with(&rig.cx, |t, _| t.query().to_owned()), "be");
    assert_eq!(rig.selection(), ["bee.txt"]);
    rig.cx.simulate_keystrokes("backspace backspace escape");
    assert!(rig.tree().read_with(&rig.cx, |t, _| t.query().is_empty()));
    assert!(rig.project.join("bee.txt").exists(), "Backspace edited the search, it deleted nothing");
}

#[gpui_kit::test]
fn the_context_menu_and_the_new_popup_work(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    let at = rig.bounds("tree-row-2").center();
    rig.cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    rig.cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
    rig.cx.run_until_parked();
    assert_eq!(rig.selection(), ["b.txt"]);
    rig.click("tree-menu-10");
    assert_eq!(rig.prompt().as_deref(), Some("Delete b.txt?"));
    rig.answer("Cancel");

    rig.focus_tree();
    rig.cx.simulate_keystrokes("ctrl-enter");
    rig.click("tree-new-0");
    let input = rig.tree().read_with(&rig.cx, |t, _| t.inline_input()).expect("the name editor");
    rig.cx.update(|window, cx| input.update(cx, |s, cx| s.set_value("made.txt".to_owned(), window, cx)));
    rig.cx.simulate_keystrokes("enter");
    rig.until("the new file", |r| r.project.join("made.txt").is_file());
}
