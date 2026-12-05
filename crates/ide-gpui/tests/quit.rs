//! Quitting stops what the app started: the language servers are gone when the shutdown returns, and the Gradle
//! daemons of the open Gradle project are stopped.

mod common;

use common::rig_fake_with;
use gpui_kit::TestAppContext;
use std::os::unix::fs::PermissionsExt;

fn alive(pid: &str) -> bool {
    std::process::Command::new("kill").args(["-0", pid]).output().is_ok_and(|o| o.status.success())
}

#[gpui_kit::test]
fn quitting_waits_until_the_language_server_is_gone(cx: &mut TestAppContext) {
    let (mut rig, log) = rig_fake_with(cx, &[("a.fk", b"fn alpha() {}\n")], |_| {});
    std::fs::write(log.with_extension("log.slow"), "").unwrap();
    let file = rig.project().join("a.fk");
    rig.cx.update(|window, cx| rig.ws.update(cx, |w, cx| w.open_file(file, None, window, cx)));
    let pidfile = log.with_extension("log.pid");
    rig.until("the server", |_| pidfile.exists() && std::fs::read_to_string(&pidfile).is_ok_and(|p| !p.is_empty()));
    let pid = std::fs::read_to_string(&pidfile).unwrap();
    assert!(alive(&pid));

    let backend = rig.ws.read_with(&rig.cx, |w, _| w.backend().clone());
    let (done, finished) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        futures::executor::block_on(backend.shutdown());
        done.send(()).unwrap();
    });
    rig.until("the shutdown", |_| finished.try_recv().is_ok());
    assert!(!alive(&pid), "the server {pid} outlived the shutdown");
}

#[gpui_kit::test]
fn quitting_stops_the_gradle_daemons_of_the_open_project(cx: &mut TestAppContext) {
    let (mut rig, log) = rig_fake_with(cx, &[], |project| {
        std::fs::write(project.join("settings.gradle.kts"), "").unwrap();
        let script = project.join("gradlew");
        std::fs::write(&script, "#!/bin/sh\necho \"$@\" > stopped\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    });
    let _ = log;
    let backend = rig.ws.read_with(&rig.cx, |w, _| w.backend().clone());
    let (done, finished) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        futures::executor::block_on(backend.shutdown());
        done.send(()).unwrap();
    });
    rig.until("the shutdown", |_| finished.try_recv().is_ok());
    let stopped = std::fs::read_to_string(rig.project().join("stopped")).unwrap_or_default();
    assert_eq!(stopped.trim(), "--stop");
}
