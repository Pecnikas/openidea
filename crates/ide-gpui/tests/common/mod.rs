#![allow(dead_code)]

use gpui_kit::{AppContext as _, Entity, TestAppContext, VisualTestContext, WindowOptions};
use ide_gpui::backend::{Backend, Dirs};
use ide_gpui::workspace::Workspace;
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub struct Rig {
    pub dir: tempfile::TempDir,
    pub ws: Entity<Workspace>,
    pub cx: VisualTestContext,
}

impl Rig {
    pub fn project(&self) -> PathBuf {
        self.dir.path().join("project")
    }

    pub fn until(&mut self, what: &str, mut done: impl FnMut(&mut VisualTestContext) -> bool) {
        let end = Instant::now() + Duration::from_secs(30);
        while !done(&mut self.cx) {
            assert!(Instant::now() < end, "timed out waiting for {what}");
            self.cx.run_until_parked();
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    pub fn trust(&mut self) {
        self.cx.update(|_, cx| self.ws.update(cx, |w, cx| w.trust_project(cx)));
        let ws = self.ws.clone();
        self.until("trust", |cx| ws.read_with(cx, |w, _| w.project().is_some_and(|p| p.trusted)));
    }
}

pub fn rig(cx: &mut TestAppContext) -> Rig {
    rig_with(cx, &[])
}

pub fn rig_with(cx: &mut TestAppContext, files: &[(&str, &[u8])]) -> Rig {
    ide_gpui::signals::restore_defaults();
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    for (name, bytes) in files {
        std::fs::write(project.join(name), bytes).unwrap();
    }
    let base = dir.path().to_path_buf();
    let start = project.clone();
    let (handle, ws) = cx.update(|cx| {
        gpui_kit::init(cx);
        Backend::init(cx, Dirs::under(&base)).unwrap();
        gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
            cx.new(|cx| Workspace::new(Some(start), window, cx))
        })
        .unwrap()
    });
    let mut rig = Rig { dir, ws, cx: VisualTestContext::from_window(handle, cx) };
    let ws = rig.ws.clone();
    rig.until("the project", |cx| ws.read_with(cx, |w, _| w.project().is_some()));
    rig
}
