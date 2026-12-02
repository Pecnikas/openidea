//! Unsaved text survives a system quit, SIGTERM and a crash: it is written while the user works.

use gpui_kit::{AppContext as _, Entity, TestAppContext, VisualTestContext, WindowOptions};
use ide_gpui::backend::{Backend, Dirs};
use ide_gpui::recovery::{Entry, Store};
use ide_gpui::workspace::{CloseTab, Quit, Save, Workspace};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

struct Rig {
    ws: Entity<Workspace>,
    cx: VisualTestContext,
    base: PathBuf,
    project: PathBuf,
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

    fn recovery_dir(&self) -> PathBuf {
        self.base.join("data/recovery")
    }

    fn files(&self) -> Vec<PathBuf> {
        let Ok(dir) = std::fs::read_dir(self.recovery_dir()) else { return Vec::new() };
        dir.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "json")).collect()
    }

    fn entries(&self) -> Vec<Entry> {
        self.files().iter().filter_map(|f| serde_json::from_slice(&std::fs::read(f).ok()?).ok()).collect()
    }

    fn open(&mut self, name: &str) {
        let file = self.project.join(name);
        self.cx.update(|window, cx| self.ws.update(cx, |w, cx| w.open_file(file, None, window, cx)));
        self.until("the tab", |r| r.tabs() > 0);
    }

    fn tabs(&self) -> usize {
        self.ws.read_with(&self.cx, |w, cx| w.editors().read(cx).tabs().len())
    }

    fn type_text(&mut self, text: &str) {
        let view = self.ws.read_with(&self.cx, |w, cx| w.active_editor(cx)).expect("an open tab");
        let state = view.read_with(&self.cx, |v, _| v.state.clone());
        self.cx.update(|window, cx| state.update(cx, |s, cx| s.insert(text.to_owned(), window, cx)));
        self.cx.run_until_parked();
    }

    fn text(&self) -> String {
        let view = self.ws.read_with(&self.cx, |w, cx| w.active_editor(cx)).expect("an open tab");
        view.read_with(&self.cx, |v, cx| v.text(cx))
    }

    fn dirty(&self) -> bool {
        let view = self.ws.read_with(&self.cx, |w, cx| w.active_editor(cx)).expect("an open tab");
        view.read_with(&self.cx, |v, _| v.is_dirty())
    }

    fn conflict(&self) -> Option<bool> {
        let view = self.ws.read_with(&self.cx, |w, cx| w.active_editor(cx)).expect("an open tab");
        view.read_with(&self.cx, |v, _| v.conflict)
    }

    fn prompt(&self) -> Option<String> {
        let overlay = self.ws.read_with(&self.cx, |w, _| w.overlay().clone());
        overlay.read_with(&self.cx, |o, _| o.title().map(str::to_owned))
    }

    fn notice(&self) -> Option<String> {
        let overlay = self.ws.read_with(&self.cx, |w, _| w.overlay().clone());
        overlay.read_with(&self.cx, |o, _| o.notice().map(|n| n.1.clone()))
    }

    fn answer(&mut self, label: &'static str) {
        let overlay = self.ws.read_with(&self.cx, |w, _| w.overlay().clone());
        self.cx.update(|window, cx| overlay.update(cx, |o, cx| o.choose(label, window, cx)));
        self.cx.run_until_parked();
    }

    fn store(&mut self) -> Arc<Store> {
        self.cx.update(|_, cx| Backend::store(cx))
    }

    fn crash(&mut self) {
        self.store().stop();
    }
}

use std::sync::Arc;

fn rig(cx: &mut TestAppContext, base: &Path, files: &[(&str, &str)]) -> Rig {
    cx.executor().allow_parking();
    let project = base.join("project");
    std::fs::create_dir_all(&project).unwrap();
    for (name, text) in files {
        if !project.join(name).exists() {
            std::fs::write(project.join(name), text).unwrap();
        }
    }
    let project = project.canonicalize().unwrap();
    let (start, dirs) = (project.clone(), Dirs::under(base));
    let (handle, ws) = cx.update(|cx| {
        gpui_kit::init(cx);
        Backend::init(cx, dirs).unwrap();
        gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
            cx.new(|cx| Workspace::new(Some(start), window, cx))
        })
        .unwrap()
    });
    let mut rig = Rig { ws, cx: VisualTestContext::from_window(handle, cx), base: base.to_path_buf(), project };
    rig.until("the project", |r| r.ws.read_with(&r.cx, |w, _| w.project().is_some()));
    rig
}

fn typed(cx: &mut TestAppContext, base: &Path) -> Rig {
    let mut rig = rig(cx, base, &[("a.txt", "hello\n")]);
    rig.open("a.txt");
    rig.type_text("X");
    rig.until("the recovery file", |r| !r.files().is_empty());
    rig
}

#[gpui_kit::test]
fn typed_text_survives_the_end_of_the_process(first: &mut TestAppContext, second: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut a = typed(first, dir.path());
    let entry = a.entries().pop().unwrap();
    assert_eq!(entry.text, "Xhello\n");
    assert_eq!(entry.path, a.project.join("a.txt"));
    let mode = std::fs::metadata(&a.files()[0]).unwrap().permissions();
    assert_eq!(std::os::unix::fs::PermissionsExt::mode(&mode) & 0o777, 0o600);
    a.crash();

    let mut b = rig(second, dir.path(), &[("a.txt", "hello\n")]);
    b.until("the question", |r| r.prompt().is_some());
    assert_eq!(b.prompt().unwrap(), "Unsaved changes of 1 file was recovered");
    b.answer("Restore");
    b.until("the tab", |r| r.tabs() == 1);
    b.until("the text", |r| r.text() == "Xhello\n");
    assert!(b.dirty());
    assert_eq!(std::fs::read(b.project.join("a.txt")).unwrap(), b"hello\n");
    b.cx.dispatch_action(Save);
    b.until("the file", |r| std::fs::read(r.project.join("a.txt")).unwrap() == b"Xhello\n");
    b.until("the recovery file to go", |r| r.files().is_empty());
}

#[gpui_kit::test]
fn saving_deletes_the_file(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut rig = typed(cx, dir.path());
    rig.cx.dispatch_action(Save);
    rig.until("the recovery file to go", |r| r.files().is_empty());
}

#[gpui_kit::test]
fn undo_to_the_disk_text_deletes_the_file(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut rig = typed(cx, dir.path());
    rig.cx.simulate_keystrokes("cmd-z");
    rig.until("the text undone", |r| r.text() == "hello\n");
    rig.until("the recovery file to go", |r| r.files().is_empty());
}

#[gpui_kit::test]
fn dont_save_on_a_tab_deletes_the_file(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut rig = typed(cx, dir.path());
    rig.cx.dispatch_action(CloseTab);
    rig.answer("Don't Save");
    rig.until("the recovery file to go", |r| r.files().is_empty());
}

#[gpui_kit::test]
fn dont_save_on_quit_deletes_the_file_and_the_quit_flush_leaves_it_so(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut rig = rig(cx, dir.path(), &[("a.txt", "hello\n")]);
    let quit = Rc::new(std::cell::Cell::new(false));
    let flag = quit.clone();
    rig.cx.update(|_, cx| Workspace::on_quit(cx, move |_| flag.set(true)));
    rig.open("a.txt");
    rig.type_text("X");
    rig.cx.dispatch_action(Quit);
    rig.until("the question", |r| r.prompt().is_some());
    rig.answer("Don't Save");
    rig.until("the quit", |_| quit.get());
    rig.cx.update(|_, cx| Workspace::flush_recovery(cx));
    let end = Instant::now() + Duration::from_millis(1800);
    rig.until("a quiet period", |_| Instant::now() > end);
    assert!(rig.files().is_empty());
}

#[gpui_kit::test]
fn quit_writes_what_still_waits(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut rig = rig(cx, dir.path(), &[("a.txt", "hello\n")]);
    rig.open("a.txt");
    rig.type_text("X");
    assert!(rig.files().is_empty());
    rig.cx.update(|_, cx| Workspace::flush_recovery(cx));
    rig.until("the file", |r| r.entries().iter().any(|e| e.text == "Xhello\n"));
}

#[gpui_kit::test]
fn a_changed_disk_shows_the_conflict_bar(first: &mut TestAppContext, second: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut a = typed(first, dir.path());
    a.crash();
    std::fs::write(a.project.join("a.txt"), "changed\n").unwrap();
    let mut b = rig(second, dir.path(), &[]);
    b.until("the question", |r| r.prompt().is_some());
    b.answer("Restore");
    b.until("the text", |r| r.tabs() == 1 && r.text() == "Xhello\n");
    assert_eq!(b.conflict(), Some(false));
    assert_eq!(std::fs::read(b.project.join("a.txt")).unwrap(), b"changed\n");
}

#[gpui_kit::test]
fn a_gone_file_keeps_its_recovery_file_and_says_where(first: &mut TestAppContext, second: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut a = typed(first, dir.path());
    a.crash();
    std::fs::remove_file(a.project.join("a.txt")).unwrap();
    std::fs::write(a.project.join("b.txt"), "b\n").unwrap();
    let mut b = rig(second, dir.path(), &[]);
    b.until("the question", |r| r.prompt().is_some());
    b.answer("Restore");
    b.until("the notice", |r| r.notice().is_some_and(|n| n.contains("recovery")));
    assert_eq!(b.tabs(), 0);
    assert_eq!(b.files().len(), 1);
}

#[gpui_kit::test]
fn damaged_files_are_skipped_and_closing_the_question_keeps_the_rest(
    first: &mut TestAppContext,
    second: &mut TestAppContext,
    third: &mut TestAppContext,
) {
    let dir = tempfile::tempdir().unwrap();
    let mut a = typed(first, dir.path());
    a.crash();
    std::fs::write(a.recovery_dir().join("0000000000000000.json"), "{ not json").unwrap();
    let mut b = rig(second, dir.path(), &[]);
    b.until("the question", |r| r.prompt().is_some());
    assert_eq!(b.prompt().unwrap(), "Unsaved changes of 1 file was recovered");
    b.answer("Cancel");
    assert_eq!(b.tabs(), 0);
    assert_eq!(b.files().len(), 2);
    b.crash();
    let mut c = rig(third, dir.path(), &[]);
    c.until("the question again", |r| r.prompt().is_some());
    c.answer("Discard");
    c.until("the valid file to go", |r| r.entries().is_empty());
}

#[gpui_kit::test]
fn a_live_editors_files_are_not_offered(first: &mut TestAppContext, second: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let a = typed(first, dir.path());
    let mut b = rig(second, dir.path(), &[]);
    let end = Instant::now() + Duration::from_secs(1);
    b.until("a quiet period", |_| Instant::now() > end);
    assert!(b.prompt().is_none());
    assert_eq!(a.files().len(), 1);
}

#[test]
fn a_delete_is_not_overtaken_by_a_write_in_flight() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path().join("recovery"));
    let (root, file) = (dir.path().join("p"), dir.path().join("p/a.txt"));
    for i in 0..200 {
        store.write(&root, &file, None, format!("text {i}\n").repeat(2000));
    }
    store.delete(&root, &file);
    assert!(store.sync(Duration::from_secs(10)));
    assert!(std::fs::read_dir(dir.path().join("recovery")).unwrap().next().is_none());
}
