//! The debug launch of a Java or Kotlin configuration: the classpath is resolved with the debug build,
//! then java-debug (inside jdtls) or the Kotlin adapter gets what `javaLaunchConfig` hands it in the web
//! app (`src/features/debugger/java.ts`).

use crate::javarun::{self, JavaArgs};
use crate::launch::join;
use ide_core::{IdeError, IdeResult};
use ide_dap::LaunchConfig;
use ide_host::Host;
use ide_host::ops;
use ide_run::RunConfig;
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};

pub const JAVA_ADAPTER: &str = "java-debug";
pub const KOTLIN_ADAPTER: &str = "kotlin-debug-adapter";
const JAVA_ANALYZER: &str = "java-analyzer";

pub fn is_jvm_adapter(adapter: &str) -> bool {
    matches!(adapter, JAVA_ADAPTER | KOTLIN_ADAPTER)
}

/// VM options a launch adds for the console (`consoleVmArgs`): Spring only colours output on a terminal.
fn console_vm_args(config: &RunConfig, own: &[String]) -> Vec<String> {
    let set = own.iter().any(|a| a.starts_with("-Dspring.output.ansi.enabled="));
    if config.kind == "spring-boot" && !set { vec!["-Dspring.output.ansi.enabled=always".into()] } else { vec![] }
}

/// java-debug takes `args` / `vmArgs` as text (`joinJavaArgs`).
pub fn join_java_args(args: &[String]) -> String {
    args.iter()
        .map(|a| {
            if a.is_empty() {
                "\"\"".to_owned()
            } else if a.contains(|c: char| c.is_whitespace() || c == '"') {
                format!("\"{}\"", a.replace('\\', "\\\\").replace('"', "\\\""))
            } else {
                a.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn base_name(p: &str) -> &str {
    p.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or(p)
}

fn tag(text: &str, name: &str) -> Option<String> {
    let re = regex::Regex::new(&format!(r"<{name}>\s*([^<\s]+)\s*</{name}>")).ok()?;
    re.captures(text).map(|c| c[1].to_owned())
}

fn own_pom(pom: &str) -> String {
    regex::Regex::new(r"(?s)<parent>.*?</parent>").map(|re| re.replace(pom, "").into_owned()).unwrap_or_default()
}

/// A dependency-only Maven module (`packaging=pom`): jdtls has no Java project for it.
fn is_pom_only(root: &Path) -> bool {
    let pom = std::fs::read_to_string(root.join("pom.xml")).unwrap_or_default();
    regex::Regex::new(r"<packaging>\s*pom\s*</packaging>").is_ok_and(|re| re.is_match(&own_pom(&pom)))
}

/// The name jdtls knows the folder's Java project by (`javaProjectName`): Eclipse's descriptor, the Maven
/// artifactId, else the folder name. Gradle projects are named by their folder.
pub fn java_project_name(root: &Path) -> String {
    let read = |f: &str| std::fs::read_to_string(root.join(f)).unwrap_or_default();
    if let Some(name) = tag(&read(".project"), "name") {
        return name;
    }
    match tag(&own_pom(&read("pom.xml")), "artifactId") {
        Some(a) if !a.contains("${") => a,
        _ => base_name(&root.to_string_lossy()).to_owned(),
    }
}

/// Kotlin kept anywhere under `src` (symlinked directories are not followed). A Gradle build's
/// top directory holds no `src`: its modules do, so the whole tree counts there.
fn has_kotlin_sources(module: &Path) -> bool {
    let multi = module.join("settings.gradle").exists() || module.join("settings.gradle.kts").exists();
    let (mut pending, depth_limit) = (vec![(if multi { module.to_path_buf() } else { module.join("src") }, 0)], 6);
    while let Some((dir, depth)) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else { continue };
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let skip = multi && (name.starts_with('.') || matches!(&*name, "build" | "bin" | "node_modules"));
            if kind.is_dir() {
                if !skip && depth < depth_limit {
                    pending.push((entry.path(), depth + 1));
                }
            } else if entry.path().extension().is_some_and(|e| e == "kt") {
                return true;
            }
        }
    }
    false
}

pub struct Facts<'a> {
    pub config: &'a RunConfig,
    pub parsed: &'a JavaArgs,
    pub root: &'a str,
    pub module: &'a str,
    pub class_paths: Vec<String>,
    pub module_paths: Vec<String>,
    pub java_exec: &'a str,
    pub shorten: Option<&'a str>,
}

fn base(f: &Facts, adapter: &str, extra: Value) -> LaunchConfig {
    let cwd = f.config.cwd.as_ref().map(|c| join(f.root, &c.0.to_string_lossy())).unwrap_or_else(|| f.root.to_owned());
    LaunchConfig {
        name: f.config.name.clone(),
        adapter: adapter.to_owned(),
        request: "launch".into(),
        program: None,
        args: vec![],
        cwd: Some(PathBuf::from(cwd).into()),
        env: f.config.env.clone(),
        extra_json: Some(extra.to_string()),
    }
}

fn with_enhanced(extra: &mut Value, config: &RunConfig) {
    if config.extras.params.get("enhancedClassRedefinition").is_some_and(|v| v == "true") {
        extra["enhancedClassRedefinition"] = json!(true);
    }
}

fn vm_args(f: &Facts) -> Vec<String> {
    console_vm_args(f.config, &f.parsed.vm_args).into_iter().chain(f.parsed.vm_args.iter().cloned()).collect()
}

pub fn kotlin_launch(f: &Facts) -> LaunchConfig {
    let mut extra = json!({
        "projectRoot": join(f.root, f.module),
        "mainClass": f.parsed.main_class,
        "classPaths": f.class_paths,
        "modulePaths": f.module_paths,
        "javaExec": f.java_exec,
        "vmArguments": vm_args(f),
        "programArgs": f.parsed.program_args,
    });
    with_enhanced(&mut extra, f.config);
    base(f, KOTLIN_ADAPTER, extra)
}

/// `project` is the name of the Java project java-debug evaluates in; `None` for a dependency-only POM.
pub fn java_launch_config(f: &Facts, port: u16, project: Option<String>) -> LaunchConfig {
    let mut extra = Map::new();
    extra.insert("debugServer".into(), json!(port));
    extra.insert("mainClass".into(), json!(f.parsed.main_class));
    extra.insert("classPaths".into(), json!(f.class_paths));
    extra.insert("modulePaths".into(), json!(f.module_paths));
    if let Some(project) = project {
        extra.insert("projectName".into(), json!(project));
    }
    if f.java_exec != "java" {
        extra.insert("javaExec".into(), json!(f.java_exec));
    }
    extra.insert("vmArgs".into(), json!(join_java_args(&vm_args(f))));
    extra.insert("args".into(), json!(join_java_args(&f.parsed.program_args)));
    extra.insert("shortenCommandLine".into(), json!(f.shorten.unwrap_or("none")));
    extra.insert("console".into(), json!("internalConsole"));
    extra.insert("stopOnEntry".into(), json!(false));
    let mut extra = Value::Object(extra);
    with_enhanced(&mut extra, f.config);
    base(f, JAVA_ADAPTER, extra)
}

/// The debug launch of `config` and its module: the module is built and its classpath resolved first.
pub async fn java_launch(
    host: &Host,
    window: &str,
    root: &Path,
    config: RunConfig,
) -> IdeResult<(LaunchConfig, String)> {
    let parsed = javarun::parse_java_args(&config.args);
    if parsed.main_class.is_none() {
        return Err(IdeError::invalid(format!("No main class in '{}'", config.name)));
    }
    let resolved = javarun::resolve(host, window, root, config.clone(), true).await?.map_err(IdeError::unavailable)?;
    let module = resolved.module;
    let info = resolved.info;
    let root_text = root.to_string_lossy().into_owned();
    let class_paths = match &parsed.explicit_classpath {
        Some(cp) => cp.split(info.path_list_separator.as_str()).map(str::to_owned).collect(),
        None => info.class_paths.clone(),
    };
    let java_exec = resolved.config.command.clone();
    let facts = Facts {
        config: &config,
        parsed: &parsed,
        root: &root_text,
        module: &module,
        class_paths,
        module_paths: info.module_paths.clone(),
        java_exec: &java_exec,
        shorten: info.shorten_command_line.as_deref(),
    };
    let module_dir = root.join(&module);
    if config.debug_adapter.as_deref() == Some(KOTLIN_ADAPTER) || has_kotlin_sources(&module_dir) {
        return Ok((kotlin_launch(&facts), module));
    }
    if ops::java::java_debug_adapter(host, window, PathBuf::from(&module))? == JAVA_ANALYZER {
        return Err(IdeError::unavailable(
            "This module is served by java-analyzer, whose debugger is not supported yet in this editor.",
        ));
    }
    let port = ops::java::java_debug_server(host, window, PathBuf::from(&module)).await?;
    let project_root = info.project_root.as_ref().map(|p| p.0.clone()).unwrap_or(module_dir);
    let project = (!is_pom_only(&project_root)).then(|| java_project_name(&project_root));
    Ok((java_launch_config(&facts, port, project), module))
}

/// jdtls names a Gradle project per module: the module a qualified task (`:app:run`) belongs to, else `dir`.
fn gradle_module_dir(dir: &Path, config: &RunConfig) -> PathBuf {
    let task = (config.kind == "gradle").then(|| config.args.iter().find(|a| a.starts_with(':'))).flatten();
    match task.and_then(|t| t.strip_prefix(':')?.rsplit_once(':')) {
        Some((module, _)) => module.split(':').fold(dir.to_path_buf(), |d, part| d.join(part)),
        None => dir.to_path_buf(),
    }
}

/// The module of a build tool run, relative to the project root: its working directory.
pub fn run_module(root: &Path, config: &RunConfig) -> String {
    let cwd = config.cwd.as_ref().map(|c| root.join(&c.0)).unwrap_or_else(|| root.to_owned());
    cwd.strip_prefix(root).map(|m| m.to_string_lossy().into_owned()).unwrap_or_else(|_| cwd.to_string_lossy().into_owned())
}

/// The attach request for the JVM a Maven or Gradle run started with a JDWP agent listening on `port`
/// (`javaAttachConfig`); `config` is that run.
pub async fn attach_launch(
    host: &Host,
    window: &str,
    root: &Path,
    config: &RunConfig,
    port: u16,
) -> IdeResult<(LaunchConfig, String)> {
    let module = run_module(root, config);
    let dir = root.join(&module);
    let attach = |adapter: &str, extra: Value| LaunchConfig {
        name: config.name.clone(),
        adapter: adapter.to_owned(),
        request: "attach".into(),
        program: None,
        args: vec![],
        cwd: Some(dir.clone().into()),
        env: Default::default(),
        extra_json: Some(extra.to_string()),
    };
    let listening = json!({"projectRoot": dir, "hostName": "127.0.0.1", "port": port, "timeout": 30_000});
    if has_kotlin_sources(&dir) {
        return Ok((attach(KOTLIN_ADAPTER, listening), module));
    }
    if ops::java::java_debug_adapter(host, window, PathBuf::from(&module))? == JAVA_ANALYZER {
        return Ok((attach(JAVA_ANALYZER, listening), module));
    }
    let server = ops::java::java_debug_server(host, window, PathBuf::from(&module)).await?;
    let extra = json!({
        "debugServer": server, "hostName": "127.0.0.1", "port": port, "timeout": 30_000,
        "projectName": java_project_name(&gradle_module_dir(&dir, config)),
    });
    Ok((attach(JAVA_ADAPTER, extra), module))
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    fn config(kind: &str, args: &[&str]) -> RunConfig {
        let mut c: RunConfig = serde_json::from_value(
            json!({"id": "a", "name": "A", "kind": kind, "command": "java", "args": [], "env": {}, "detected": false, "isTest": false, "debugAdapter": null}),
        )
        .unwrap();
        c.args = args.iter().map(|s| s.to_string()).collect();
        c
    }

    fn extra(l: &LaunchConfig) -> Value {
        serde_json::from_str(l.extra_json.as_deref().unwrap()).unwrap()
    }

    fn facts<'a>(c: &'a RunConfig, p: &'a JavaArgs, exec: &'a str) -> Facts<'a> {
        Facts {
            config: c,
            parsed: p,
            root: "/p",
            module: "app",
            class_paths: vec!["/p/app/build/classes".into()],
            module_paths: vec![],
            java_exec: exec,
            shorten: None,
        }
    }

    #[test]
    fn java_debug_gets_its_server_main_class_and_joined_arguments() {
        let c = config("spring-boot", &["-Dx=a b", "-cp", "${classpath}", "app.Main", "one two", ""]);
        let p = javarun::parse_java_args(&c.args);
        let l = java_launch_config(&facts(&c, &p, "java"), 4711, Some("app".into()));
        assert_eq!(l.adapter, "java-debug");
        assert_eq!(l.cwd.as_ref().unwrap().0.to_str().unwrap(), "/p");
        assert_eq!(
            extra(&l),
            json!({
                "debugServer": 4711, "mainClass": "app.Main", "classPaths": ["/p/app/build/classes"], "modulePaths": [],
                "projectName": "app",
                "vmArgs": "-Dspring.output.ansi.enabled=always \"-Dx=a b\"",
                "args": "\"one two\" \"\"", "shortenCommandLine": "none", "console": "internalConsole", "stopOnEntry": false,
            })
        );
        let l = java_launch_config(&facts(&c, &p, "/jdk/bin/java"), 1, None);
        assert_eq!(extra(&l)["javaExec"], "/jdk/bin/java");
        assert!(extra(&l).get("projectName").is_none());
    }

    #[test]
    fn the_module_of_a_run_is_its_folder_below_the_root() {
        let mut c = config("gradle", &["test"]);
        assert_eq!(run_module(Path::new("/p"), &c), "");
        c.cwd = Some(PathBuf::from("/p/app").into());
        assert_eq!(run_module(Path::new("/p"), &c), "app");
        c.cwd = Some(PathBuf::from("lib").into());
        assert_eq!(run_module(Path::new("/p"), &c), "lib");
    }

    #[test]
    fn kotlin_gets_its_own_extras() {
        let mut c = config("application", &["-ea", "app.MainKt", "x"]);
        c.extras.params.insert("enhancedClassRedefinition".into(), "true".into());
        let p = javarun::parse_java_args(&c.args);
        let l = kotlin_launch(&facts(&c, &p, "/jdk/bin/java"));
        assert_eq!(l.adapter, "kotlin-debug-adapter");
        assert_eq!(
            extra(&l),
            json!({
                "projectRoot": "/p/app", "mainClass": "app.MainKt", "classPaths": ["/p/app/build/classes"], "modulePaths": [],
                "javaExec": "/jdk/bin/java", "vmArguments": ["-ea"], "programArgs": ["x"], "enhancedClassRedefinition": true,
            })
        );
    }

    #[test]
    fn the_project_is_named_as_jdtls_names_it() {
        let dir = std::env::temp_dir().join(format!("javadebug-{}", std::process::id()));
        let module = dir.join("shop-api");
        std::fs::create_dir_all(&module).unwrap();
        assert_eq!(java_project_name(&module), "shop-api");
        std::fs::write(
            module.join("pom.xml"),
            "<project><parent><artifactId>shop</artifactId></parent><artifactId>api</artifactId></project>",
        )
        .unwrap();
        assert_eq!(java_project_name(&module), "api");
        std::fs::write(module.join(".project"), "<projectDescription><name>eclipse-name</name></projectDescription>")
            .unwrap();
        assert_eq!(java_project_name(&module), "eclipse-name");
        std::fs::create_dir_all(module.join("src/main/java")).unwrap();
        assert!(!has_kotlin_sources(&module));
        std::fs::write(module.join("src/main/java/A.kt"), "").unwrap();
        assert!(has_kotlin_sources(&module));
        let top = dir.join("gshop");
        std::fs::create_dir_all(top.join("app/src/main/kotlin")).unwrap();
        std::fs::write(top.join("app/src/main/kotlin/Main.kt"), "").unwrap();
        assert!(!has_kotlin_sources(&top), "a plain folder without src");
        std::fs::write(top.join("settings.gradle.kts"), "").unwrap();
        assert!(has_kotlin_sources(&top), "the modules of a Gradle build count");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_gradle_run_names_the_module_jdtls_imported() {
        let mut c = config("gradle", &[":feature:billing:run"]);
        assert_eq!(gradle_module_dir(Path::new("/p"), &c), Path::new("/p/feature/billing"));
        c.args = vec!["run".into()];
        assert_eq!(gradle_module_dir(Path::new("/p"), &c), Path::new("/p"));
    }
}
