//! Module roots of the project tree: the folders of a build's modules that lie outside the project folder.

use std::path::{Component, Path, PathBuf};

/// `base/rel` with `.` and `..` resolved by name (the folders need not exist).
pub fn join_clean(base: &Path, rel: &str) -> PathBuf {
    let mut out = PathBuf::new();
    for part in base.join(rel).components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

/// The top-level module folders beside the project folder: outside it, existing, not inside another one, once each.
pub fn outside_roots(root: &Path, dirs: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut outside: Vec<PathBuf> = dirs.into_iter().filter(|d| !d.starts_with(root) && d.is_dir()).collect();
    outside.sort();
    outside.dedup();
    let all = outside.clone();
    outside.retain(|d| !all.iter().any(|o| o != d && d.starts_with(o)));
    outside
}

/// The quoted entries of `members = [...]` in the `[workspace]` table of a `Cargo.toml`; globs are left out.
pub fn cargo_members(manifest: &str) -> Vec<String> {
    let Some(table) = manifest.split("[workspace]").nth(1) else { return Vec::new() };
    let table = table.split("\n[").next().unwrap_or(table);
    let Some(list) = table.split("members").nth(1).and_then(|r| r.split_once('[')).and_then(|(_, r)| r.split_once(']')) else {
        return Vec::new();
    };
    list.0.split('"').skip(1).step_by(2).filter(|m| !m.contains(['*', '?'])).map(str::to_owned).collect()
}

/// The folders of the `use` directives of a `go.work`.
pub fn go_work_uses(work: &str) -> Vec<String> {
    let mut uses = Vec::new();
    let mut block = false;
    for line in work.lines().map(|l| l.split("//").next().unwrap_or("").trim()) {
        if block {
            if line == ")" {
                block = false;
            } else if !line.is_empty() {
                uses.push(line.trim_matches('"').to_owned());
            }
        } else if let Some(rest) = line.strip_prefix("use") {
            let rest = rest.trim();
            if rest == "(" {
                block = true;
            } else if !rest.is_empty() {
                uses.push(rest.trim_matches('"').to_owned());
            }
        }
    }
    uses
}

/// Every module folder the host knows for `root`: attached projects, Gradle and Maven modules, Cargo and Go workspace members.
pub fn module_dirs(root: &Path, build: Option<&ide_build::BuildModel>, attached: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut dirs = attached;
    if let Some(build) = build {
        dirs.extend(build.gradle.iter().flat_map(|g| g.projects.iter().map(|p| join_clean(root, &p.dir))));
        dirs.extend(build.maven.iter().flat_map(|m| m.projects.iter().map(|p| join_clean(root, &p.dir))));
    }
    if let Ok(manifest) = std::fs::read_to_string(root.join("Cargo.toml")) {
        dirs.extend(cargo_members(&manifest).iter().map(|m| join_clean(root, m)));
    }
    if let Ok(work) = std::fs::read_to_string(root.join("go.work")) {
        dirs.extend(go_work_uses(&work).iter().map(|m| join_clean(root, m)));
    }
    outside_roots(root, dirs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn cargo_members_are_the_quoted_names_without_globs() {
        let toml = "[package]\nname=\"x\"\n[workspace]\nresolver = \"2\"\nmembers = [\n  \"app\", # the app\n  \"../shared\",\n  \"crates/*\",\n]\n[dependencies]\nmembers = [\"no\"]\n";
        assert_eq!(cargo_members(toml), ["app", "../shared"]);
        assert!(cargo_members("[package]\nname = \"x\"\n").is_empty());
    }

    #[test]
    fn go_work_uses_come_from_lines_and_blocks() {
        assert_eq!(go_work_uses("go 1.22\nuse ./shop\nuse (\n\t./tools // t\n\t../lib\n)\n"), ["./shop", "./tools", "../lib"]);
    }

    #[test]
    fn only_top_level_folders_outside_the_project_are_roots() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        for d in ["ws", "lib", "lib/inner"] {
            std::fs::create_dir_all(base.join(d)).unwrap();
        }
        let root = base.join("ws");
        let dirs = vec![
            join_clean(&root, "../lib/inner"),
            join_clean(&root, "../lib"),
            join_clean(&root, "../lib"),
            join_clean(&root, "app"),
            join_clean(&root, "../missing"),
            root.clone(),
        ];
        assert_eq!(outside_roots(&root, dirs), [base.join("lib")]);
    }
}
