//! The order a user meets on a Gradle project whose toolchain JDK is not installed yet: the Java and Kotlin
//! imports fail, the JDK is installed, the servers import again without anything else done, and navigation into
//! Kotlin works from Java and from Kotlin. Real jdtls and kotlin-lsp from an app data folder (a copy of
//! `GPUI_CHECK_DATA`; the tools it holds are copied or linked, nothing is written into it).
//!
//! `cargo test -p ide-host --test gradle_toolchain_e2e -- --ignored --nocapture`, with `GPUI_CHECK_DATA`
//! (default `/private/tmp/gpui-check/data`) holding `tools/{jdtls,kotlin-lsp,java-debug,lombok}`,
//! `tools/jdks/temurin-21*` and `temurin-17*`, `language-server-runtimes` and the bundle jars, and
//! `GPUI_CHECK_PROJECT` (default `/private/tmp/gpui-check/projects.orig/gshop`).

mod common;

use ide_core::{DocId, IdeEvent, Pos};
use ide_host::{Host, HostConfig, ops};
use ide_lsp::types::GotoKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const WINDOW: &str = "main";

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        let kind = entry.file_type().unwrap();
        if kind.is_symlink() {
            std::os::unix::fs::symlink(std::fs::read_link(entry.path()).unwrap(), target).unwrap();
        } else if kind.is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

fn jdk(data: &Path, major: u32) -> PathBuf {
    std::fs::read_dir(data.join("tools/jdks"))
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| p.file_name().unwrap().to_string_lossy().starts_with(&format!("temurin-{major}.")))
        .unwrap_or_else(|| panic!("no temurin-{major} in {}", data.display()))
}

async fn goto(host: &Host, root: &Path, file: &str, line_has: &str, word: &str) -> Vec<String> {
    let info = ops::doc::doc_open(host, WINDOW, root.join(file)).await.unwrap();
    let text = ops::doc::doc_snapshot(host, WINDOW, info.id).await.unwrap().text;
    let (line, content) = text.lines().enumerate().find(|(_, l)| l.contains(line_has)).unwrap();
    let col = content.find(word).unwrap();
    let pos = Pos::new(line as u32, content[..col].encode_utf16().count() as u32);
    let found = ops::lsp::lsp_goto(host, WINDOW, DocId(info.id.0), pos, GotoKind::Definition).await;
    found.map(|l| l.iter().map(|l| l.path.display().to_string()).collect()).unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs jdtls, kotlin-lsp and two JDKs from GPUI_CHECK_DATA, Gradle's cache and minutes"]
async fn the_servers_import_again_when_the_toolchain_jdk_is_installed() {
    let source = PathBuf::from(std::env::var("GPUI_CHECK_DATA").unwrap_or("/private/tmp/gpui-check/data".into()));
    let project = PathBuf::from(
        std::env::var("GPUI_CHECK_PROJECT").unwrap_or("/private/tmp/gpui-check/projects.orig/gshop".into()),
    );
    let tmp = tempfile::tempdir().unwrap();
    let base = dunce::canonicalize(tmp.path()).unwrap();
    println!("temp dir {}", base.display());
    if std::env::var_os("GPUI_KEEP_TEMP").is_some() {
        std::mem::forget(tmp);
    }
    let app = base.join("app");
    let data = app.join("data");
    std::fs::create_dir_all(data.join("tools/jdks")).unwrap();
    for tool in ["jdtls", "java-debug", "lombok"] {
        copy_dir(&source.join("tools").join(tool), &data.join("tools").join(tool));
    }
    for jar in std::fs::read_dir(&source).unwrap().flatten().filter(|e| e.path().extension().is_some_and(|x| x == "jar")) {
        std::fs::copy(jar.path(), data.join(jar.file_name())).unwrap();
    }
    std::os::unix::fs::symlink(source.join("tools/kotlin-lsp"), data.join("tools/kotlin-lsp")).unwrap();
    std::os::unix::fs::symlink(source.join("language-server-runtimes"), data.join("language-server-runtimes")).unwrap();
    let jdks = data.join("tools/jdks");
    std::os::unix::fs::symlink(jdk(&source, 21), jdks.join("temurin-21")).unwrap();
    let root = base.join("gshop");
    copy_dir(&project, &root);

    // Nothing of the machine reaches the servers: their caches and the JDK list are this test's.
    let home = base.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let gradle_home = std::env::var("GRADLE_USER_HOME")
        .unwrap_or_else(|_| format!("{}/.gradle", std::env::var("HOME").unwrap()));
    unsafe {
        std::env::remove_var("JAVA_HOME");
        std::env::set_var("PATH", ide_tools::path_with_tools(&data, "/usr/bin:/bin:/usr/sbin:/sbin".as_ref()));
        std::env::set_var("GRADLE_USER_HOME", &gradle_home);
        std::env::set_var("JAVA_TOOL_OPTIONS", format!("-Duser.home={}", home.display()));
    }
    ide_sdk::java::add_jdk_root(&jdks);
    let seen: Vec<u32> = ide_sdk::java::rescan_jdks().iter().map(|j| j.major).collect();
    println!("JDKs visible at the start: {seen:?}");
    assert!(seen.contains(&21) && !seen.contains(&17), "the machine has a JDK 17 of its own: {seen:?}");

    let events: Arc<Mutex<Vec<IdeEvent>>> = Arc::default();
    let host = Arc::new(Host::new(HostConfig {
        sink_for: Box::new({
            let events = events.clone();
            move |_| {
                let events = events.clone();
                Arc::new(move |e: IdeEvent| events.lock().unwrap().push(e))
            }
        }),
        ..common::host_config(&app)
    }));
    host.trust.decide(&root, true, false).unwrap();
    host.open_project(WINDOW, &root).unwrap();

    // 1. Only JDK 21: the toolchain 17 the build asks for is missing, both imports fail.
    let java = "data/impl/src/main/java/shop/data/impl/TaxCalculator.java";
    let kotlin = "core/model/src/test/kotlin/shop/core/model/MoneyTest.kt";
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(150) {
        let _ = goto(&host, &root, java, "Money", "Money").await;
        let _ = goto(&host, &root, kotlin, "Money(", "Money").await;
        tokio::time::sleep(Duration::from_secs(10)).await;
    }
    for e in events.lock().unwrap().iter() {
        let text = format!("{e:?}");
        if ["toolchain", "Java installation", "not a Java project", "import"].iter().any(|w| text.contains(w)) {
            println!("  event: {}", text.chars().take(400).collect::<String>());
        }
    }
    for s in ops::lsp::lsp_servers(&host, WINDOW).unwrap() {
        println!("  server {} {:?}", s.name, s.status);
    }
    let (k, j) = (
        goto(&host, &root, kotlin, "Money(", "Money").await,
        goto(&host, &root, java, "Money", "Money").await,
    );
    println!("without JDK 17: Kotlin Definition {k:?}, Java Definition {j:?}");
    assert!(k.is_empty() && j.is_empty(), "navigation worked without the toolchain JDK");

    // 2. JDK 17 becomes visible the way Download JDK does it, and the servers are told.
    std::os::unix::fs::symlink(jdk(&source, 17), jdks.join("temurin-17")).unwrap();
    let seen: Vec<u32> = ide_sdk::java::rescan_jdks().iter().map(|j| j.major).collect();
    println!("JDKs visible after the install: {seen:?}");
    for project in host.projects() {
        project.lsp.reconfigure().await;
    }

    // 3. Kotlin resolves inside the module, then Gradle builds (the app's own run path) and Java sees Kotlin.
    let deadline = Instant::now() + Duration::from_secs(420);
    let mut kotlin_to = Vec::new();
    while Instant::now() < deadline {
        kotlin_to = goto(&host, &root, kotlin, "Money(", "Money").await;
        if kotlin_to.iter().any(|p| p.ends_with("Money.kt")) {
            break;
        }
        tokio::time::sleep(Duration::from_secs(10)).await;
    }
    println!("kotlin-lsp Definition of Money in MoneyTest.kt: {kotlin_to:?}");
    assert!(kotlin_to.iter().any(|p| p.ends_with("Money.kt")), "{kotlin_to:?}");

    let configs = ops::run::run_configs(&host, WINDOW).await.unwrap();
    let build = configs
        .iter()
        .find(|c| c.kind == "gradle" && c.args.first().is_some_and(|a| a == "build"))
        .unwrap_or_else(|| panic!("no gradle build config in {:?}", configs.iter().map(|c| &c.name).collect::<Vec<_>>()))
        .clone();
    let out = Arc::new(Mutex::new(String::new()));
    let sink = out.clone();
    // Broken.kt is a deliberate error of the fixture: the build runs without it, as the screen check did.
    let _ = std::fs::write(root.join("feature/billing/src/main/kotlin/shop/billing/Broken.kt"), "package shop.billing\n");
    let channel = ops::Channel::new(move |chunk: ide_run::OutputChunk| {
        if let ide_run::OutputChunk::Stdout { text } | ide_run::OutputChunk::Stderr { text } = chunk {
            sink.lock().unwrap().push_str(&text);
        }
    });
    ops::run::run_start(&host, WINDOW, build, channel, None).await.unwrap();
    let deadline = Instant::now() + Duration::from_secs(420);
    while Instant::now() < deadline
        && !events.lock().unwrap().iter().any(|e| matches!(e, IdeEvent::RunExited { .. }))
    {
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    let exit = events.lock().unwrap().iter().find_map(|e| match e {
        IdeEvent::RunExited { code, .. } => Some(*code),
        _ => None,
    });
    let output = out.lock().unwrap().clone();
    println!("gradle build exit {exit:?}; last lines:\n{}", output.lines().rev().take(6).collect::<Vec<_>>().join("\n"));
    assert_eq!(exit, Some(Some(0)), "{output}");

    let tax = root.join(java);
    let unresolved = || -> Option<Vec<String>> {
        events.lock().unwrap().iter().rev().find_map(|e| match e {
            IdeEvent::Diagnostics { path, source, items } if **path == *tax && source == "jdtls" => {
                Some(items.iter().map(|d| d.message.clone()).filter(|m| m.contains("cannot be resolved")).collect())
            }
            _ => None,
        })
    };
    let deadline = Instant::now() + Duration::from_secs(300);
    let mut java_to = Vec::new();
    while Instant::now() < deadline {
        let _ = goto(&host, &root, java, "Money", "Money").await;
        java_to = goto(&host, &root, java, "Money", "Money").await;
        if unresolved().is_some_and(|u| u.is_empty()) {
            break;
        }
        tokio::time::sleep(Duration::from_secs(10)).await;
    }
    println!("jdtls Definition of Money in TaxCalculator.java: {java_to:?}; unresolved diagnostics: {:?}", unresolved());
    assert!(unresolved().is_some_and(|u| u.is_empty()), "Java does not see the Kotlin class");
    let untracked: Vec<_> = std::fs::read_dir(root.join("core/model")).unwrap().flatten().map(|e| e.file_name()).collect();
    println!("core/model entries: {untracked:?}");
    assert!(!untracked.iter().any(|n| n == "bin"), "jdtls wrote bin/");
}
