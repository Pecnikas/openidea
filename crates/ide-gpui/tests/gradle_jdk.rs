//! A Gradle project on a Mac without a system JDK: the app's JDK folder is scanned, a Gradle/Java mismatch offers
//! the JDK the project's Gradle runs on, and the gutter test run gets that JDK as JAVA_HOME.

mod common;

use common::{Rig, rig_fake_with};
use gpui_kit::TestAppContext;
use ide_core::IdeEvent;
use ide_core::event::NotifyLevel;
use ide_gpui::backend::Backend;
use ide_gpui::targets::{Kind, Target};
use ide_host::ops;
use ide_run::OutputChunk;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::{Arc, Mutex};

fn fake_jdk(dir: &Path, major: u32) {
    let home = dir.join(format!("jdk-{major}"));
    std::fs::create_dir_all(home.join("bin")).unwrap();
    std::fs::write(home.join("release"), format!("JAVA_VERSION=\"{major}.0.1\"\n")).unwrap();
    let java = home.join("bin/java");
    std::fs::write(&java, format!("#!/bin/sh\necho 'openjdk version \"{major}.0.1\"' >&2\n")).unwrap();
    std::fs::set_permissions(&java, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn gradle_project(project: &Path) {
    let wrapper = project.join("gradle/wrapper");
    std::fs::create_dir_all(&wrapper).unwrap();
    std::fs::write(project.join("settings.gradle.kts"), "").unwrap();
    std::fs::write(project.join("build.gradle.kts"), "").unwrap();
    std::fs::write(wrapper.join("gradle-wrapper.jar"), "").unwrap();
    std::fs::write(
        wrapper.join("gradle-wrapper.properties"),
        "distributionUrl=https\\://services.gradle.org/distributions/gradle-8.10-bin.zip\n",
    )
    .unwrap();
    let script = project.join("gradlew");
    std::fs::write(&script, "#!/bin/sh\necho \"JAVA_HOME=$JAVA_HOME\"\n").unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn balloons(rig: &Rig) -> Vec<(String, Vec<&'static str>)> {
    let overlay = rig.ws.read_with(&rig.cx, |w, _| w.overlay().clone());
    overlay.read_with(&rig.cx, |o, _| {
        o.balloons().iter().map(|e| (e.text.clone(), e.actions.iter().map(|a| a.0).collect())).collect()
    })
}

#[gpui_kit::test]
fn the_app_jdk_folder_is_scanned_and_a_mismatch_offers_the_jdk_gradle_runs_on(cx: &mut TestAppContext) {
    let mut rig = rig_fake_with(cx, &[], gradle_project).0;
    let data = rig.cx.update(|_, cx| Backend::data_dir(cx));
    fake_jdk(&ide_tools::jdk::jdks_dir(&data), 11);
    let found = ide_sdk::java::rescan_jdks().iter().any(|j| j.major == 11 && j.home.starts_with(data.canonicalize().unwrap()));
    assert!(found, "the folder Download JDK writes to is not a JDK root");

    let backend = rig.ws.read_with(&rig.cx, |w, _| w.backend().clone());
    backend.emit(IdeEvent::Notify {
        level: NotifyLevel::Error,
        title: "jdtls".into(),
        body: Some("Can't use Java 25.0.5.1 and Gradle 8.10 to import Gradle project gshop".into()),
    });
    let ws = rig.ws.clone();
    rig.until("the balloon", |cx| {
        let overlay = ws.read_with(cx, |w, _| w.overlay().clone());
        overlay.read_with(cx, |o, _| o.balloons().iter().any(|e| e.actions.iter().any(|a| a.0 == "Download JDK")))
    });
    let shown = balloons(&rig);
    assert!(shown[0].0.contains("Gradle runs on JDK 21"), "{shown:?}");

    rig.cx.executor().advance_clock(std::time::Duration::from_secs(60));
    rig.cx.run_until_parked();
    assert_eq!(balloons(&rig).len(), 1, "an offer waits for the user");
}

#[gpui_kit::test]
fn a_gutter_gradle_test_runs_on_the_jdk_gradle_supports(cx: &mut TestAppContext) {
    let mut rig = rig_fake_with(cx, &[("src/MoneyTest.kt", b"")], gradle_project).0;
    let data = rig.cx.update(|_, cx| Backend::data_dir(cx));
    fake_jdk(&ide_tools::jdk::jdks_dir(&data), 21);
    ide_sdk::java::rescan_jdks();
    let project = rig.project();
    let target = Target { row: 0, kind: Kind::Test, name: "t".into(), path: vec!["MoneyTest".into(), "t".into()] };
    let config = ide_gpui::targets::config(&target, &project.join("src/MoneyTest.kt"), "src/MoneyTest.kt").unwrap();
    assert_eq!(config.kind, "gradle");

    let backend = rig.ws.read_with(&rig.cx, |w, _| w.backend().clone());
    let out = Arc::new(Mutex::new(String::new()));
    let sink = out.clone();
    rig.cx.update(|_, cx| {
        let task = backend.call_trusted(cx, move |host, w| async move {
            let channel = ops::Channel::new(move |chunk: OutputChunk| {
                if let OutputChunk::Stdout { text } | OutputChunk::Stderr { text } = chunk {
                    sink.lock().unwrap().push_str(&text);
                }
            });
            ops::run::run_start(&host, &w, config, channel, None).await
        });
        cx.spawn(async move |_| {
            task.await.unwrap();
        })
        .detach();
    });
    rig.until("the run output", |_| out.lock().unwrap().contains('\n'));
    let expected = data.canonicalize().unwrap().join("tools/jdks/jdk-21");
    let text = out.lock().unwrap().clone();
    assert!(text.contains(&format!("JAVA_HOME={}", expected.display())), "{text:?} vs {}", expected.display());
}
