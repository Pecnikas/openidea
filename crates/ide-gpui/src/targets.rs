//! Run targets of a file for the gutter play icons, found with line patterns as the web version does (`features/run/targets.ts`).

use ide_run::RunConfig;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Main,
    Test,
    Suite,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub row: u32,
    pub kind: Kind,
    pub name: String,
    /// Rust: the module path of the test.
    pub path: Vec<String>,
}

/// Files above this size are not scanned (generated or minified).
pub const MAX_SCAN: usize = 400_000;

/// Strips strings and line comments, roughly, so braces inside them do not count.
fn code_only(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let (mut quoted, mut escaped) = (false, false);
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if quoted {
            match (escaped, c) {
                (true, _) => escaped = false,
                (false, '\\') => escaped = true,
                (false, '"') => quoted = false,
                _ => {}
            }
            continue;
        }
        match c {
            '"' => quoted = true,
            '/' if chars.peek() == Some(&'/') => break,
            c => out.push(c),
        }
    }
    out
}

fn ident(rest: &str) -> Option<&str> {
    let end = rest.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(rest.len());
    (end > 0).then(|| &rest[..end])
}

fn strip<'a>(line: &'a str, words: &[&str]) -> &'a str {
    let mut line = line;
    loop {
        let before = line;
        for w in words {
            if let Some(rest) = line.strip_prefix(w) {
                line = rest.trim_start();
            }
        }
        if line == before {
            return line;
        }
    }
}

fn rust(text: &str, rel: &str) -> Vec<Target> {
    let mut out = Vec::new();
    let binary = rel.ends_with("src/main.rs") || rel.contains("src/bin/") || rel.starts_with("examples/") || rel.contains("/examples/");
    let prefix: Vec<String> = rel
        .strip_prefix("src/")
        .or_else(|| rel.split_once("/src/").map(|(_, r)| r))
        .and_then(|r| r.strip_suffix(".rs"))
        .map(|r| r.split('/').map(str::to_owned).collect::<Vec<_>>())
        .filter(|p| !(p.len() == 1 && (p[0] == "lib" || p[0] == "main")) && p[0] != "bin")
        .map(|mut p| {
            if p.last().is_some_and(|l| l == "mod") {
                p.pop();
            }
            p
        })
        .unwrap_or_default();
    let mut mods: Vec<(String, i32)> = Vec::new();
    let (mut depth, mut test, mut cfg_test) = (0i32, false, false);
    for (row, raw) in text.lines().enumerate() {
        let line = code_only(raw);
        let t = line.trim();
        if t.starts_with("#[test]")
            || t.starts_with("#[tokio::test")
            || t.starts_with("#[rstest")
            || t.starts_with("#[test_case")
            || t.starts_with("#[async_std::test")
        {
            test = true;
        }
        if t.starts_with("#[cfg(test)]") {
            cfg_test = true;
        }
        let body = strip(t, &["pub", "async", "unsafe"]);
        let body = if body.starts_with('(') { body.split_once(')').map_or(body, |(_, r)| r.trim_start()) } else { body };
        let body = strip(body, &["async", "unsafe"]);
        if let Some(name) = body.strip_prefix("fn ").and_then(ident) {
            let mut path = prefix.clone();
            path.extend(mods.iter().map(|m| m.0.clone()));
            if test {
                path.push(name.into());
                out.push(Target { row: row as u32, kind: Kind::Test, name: name.into(), path });
            } else if name == "main" && depth == 0 && binary {
                out.push(Target { row: row as u32, kind: Kind::Main, name: "main".into(), path: Vec::new() });
            }
            test = false;
            cfg_test = false;
        } else if let Some(name) = body.strip_prefix("mod ").and_then(ident).filter(|_| body.contains('{')) {
            let mut path = prefix.clone();
            path.extend(mods.iter().map(|m| m.0.clone()));
            path.push(name.into());
            if cfg_test || name == "tests" {
                out.push(Target { row: row as u32, kind: Kind::Suite, name: name.into(), path });
            }
            mods.push((name.into(), depth));
            test = false;
            cfg_test = false;
        } else if !t.is_empty() && !t.starts_with("#[") && !t.starts_with("//") {
            test = false;
            cfg_test = false;
        }
        for c in line.chars() {
            match c {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    while mods.last().is_some_and(|m| m.1 >= depth) {
                        mods.pop();
                    }
                }
                _ => {}
            }
        }
    }
    out
}

fn go(text: &str) -> Vec<Target> {
    let main = text.lines().any(|l| l.trim() == "package main");
    text.lines()
        .enumerate()
        .filter_map(|(row, l)| {
            let rest = l.strip_prefix("func ")?;
            let name = ident(rest)?;
            let row = row as u32;
            let test = (name.starts_with("Test") || name.starts_with("Example")) && rest[name.len()..].starts_with('(');
            if test && rest.contains("testing.T") {
                Some(Target { row, kind: Kind::Test, name: name.into(), path: Vec::new() })
            } else if name == "main" && main && rest.starts_with("main()") {
                Some(Target { row, kind: Kind::Main, name: "main".into(), path: Vec::new() })
            } else {
                None
            }
        })
        .collect()
}

fn python(text: &str) -> Vec<Target> {
    let mut out = Vec::new();
    for (row, l) in text.lines().enumerate() {
        let t = l.trim_start();
        let row = row as u32;
        let t = t.strip_prefix("async ").unwrap_or(t);
        if let Some(name) = t.strip_prefix("def ").and_then(ident).filter(|n| n.starts_with("test")) {
            out.push(Target { row, kind: Kind::Test, name: name.into(), path: Vec::new() });
        } else if let Some(name) = t.strip_prefix("class ").and_then(ident).filter(|n| n.starts_with("Test")) {
            out.push(Target { row, kind: Kind::Suite, name: name.into(), path: Vec::new() });
        } else if l.starts_with("if __name__") && l.contains("__main__") {
            out.push(Target { row, kind: Kind::Main, name: "main".into(), path: Vec::new() });
        }
    }
    out
}

/// The targets of `text`, a file at `rel` (relative to the project); empty for languages without any.
pub fn find(rel: &str, text: &str) -> Vec<Target> {
    if text.len() > MAX_SCAN {
        return Vec::new();
    }
    match Path::new(rel).extension().and_then(|e| e.to_str()) {
        Some("rs") => rust(text, rel),
        Some("go") => go(text),
        Some("py") => python(text),
        _ => Vec::new(),
    }
}

pub fn title(t: &Target) -> String {
    match t.kind {
        Kind::Main => "Run 'main'".into(),
        Kind::Suite => format!("Run tests of '{}'", t.name),
        Kind::Test => format!("Run '{}'", t.name),
    }
}

/// The configuration that runs `target`; `file` is the absolute path, `rel` the one inside the project.
pub fn config(target: &Target, file: &Path, rel: &str) -> Option<RunConfig> {
    let dir = file.parent()?;
    let (kind, command, args, test, cwd): (&str, &str, Vec<String>, bool, Option<&Path>) =
        match Path::new(rel).extension().and_then(|e| e.to_str())? {
            "rs" => match target.kind {
                Kind::Main => {
                    let mut args = vec!["run".to_owned()];
                    let stem = file.file_stem()?.to_string_lossy().into_owned();
                    if rel.contains("examples/") {
                        args.extend(["--example".into(), stem]);
                    } else if rel.contains("src/bin/") {
                        args.extend(["--bin".into(), stem]);
                    }
                    ("cargo", "cargo", args, false, None)
                }
                _ => ("cargo", "cargo", vec!["test".into(), target.path.join("::")], true, None),
            },
            "go" => match target.kind {
                Kind::Main => ("go", "go", vec!["run".into(), ".".into()], false, Some(dir)),
                _ => ("go", "go", vec!["test".into(), "-run".into(), format!("^{}$", target.name)], true, Some(dir)),
            },
            "py" => match target.kind {
                Kind::Main => ("python", "python3", vec![file.to_string_lossy().into_owned()], false, Some(dir)),
                _ => (
                    "pytest",
                    "python3",
                    vec!["-m".into(), "pytest".into(), file.to_string_lossy().into_owned(), "-k".into(), target.name.clone()],
                    true,
                    Some(dir),
                ),
            },
            _ => return None,
        };
    Some(RunConfig {
        id: format!("gutter:{rel}:{}", target.name),
        name: format!("{} {}", if test { "Test" } else { "Run" }, target.name),
        kind: kind.into(),
        command: command.into(),
        args,
        cwd: cwd.map(Into::into),
        env: Default::default(),
        detected: false,
        is_test: test,
        debug_adapter: None,
        allow_parallel: false,
        extras: Default::default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary(t: &[Target]) -> Vec<(u32, Kind, String)> {
        t.iter().map(|t| (t.row, t.kind, t.path.join("::"))).collect()
    }

    #[test]
    fn rust_finds_main_tests_and_the_test_module() {
        let text = "fn helper() {}\n\nfn main() {\n    let s = \"{\";\n}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn adds() {}\n\n    fn not_a_test() {}\n}\n";
        let found = find("src/main.rs", text);
        assert_eq!(
            summary(&found),
            [(2, Kind::Main, "".into()), (7, Kind::Suite, "tests".into()), (9, Kind::Test, "tests::adds".into())]
        );
        assert_eq!(summary(&find("src/util/mod.rs", "#[test]\nfn a() {}\n")), [(1, Kind::Test, "util::a".into())]);
        assert!(find("src/lib.rs", "fn main() {}\n").is_empty());
    }

    #[test]
    fn go_and_python_targets() {
        let go = find("a_test.go", "package main\n\nfunc TestAdd(t *testing.T) {\n}\nfunc main() {\n}\n");
        assert_eq!(summary(&go), [(2, Kind::Test, "".into()), (4, Kind::Main, "".into())]);
        let py = find("t.py", "class TestX:\n    def test_a(self):\n        pass\n\nif __name__ == \"__main__\":\n    pass\n");
        assert_eq!(summary(&py), [(0, Kind::Suite, "".into()), (1, Kind::Test, "".into()), (4, Kind::Main, "".into())]);
        assert!(find("a.txt", "fn main() {}").is_empty());
    }

    #[test]
    fn a_test_runs_through_cargo_with_its_module_path() {
        let t = find("src/lib.rs", "mod tests {\n    #[test]\n    fn adds() {}\n}\n");
        let c = config(&t[1], Path::new("/p/src/lib.rs"), "src/lib.rs").unwrap();
        assert_eq!((c.command.as_str(), c.args.clone(), c.is_test), ("cargo", vec!["test".into(), "tests::adds".into()], true));
    }
}
