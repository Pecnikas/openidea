//! Pure data of the Debug window: frame grouping, completion filtering and what is kept per project.

use ide_dap::DebugCompletion;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

const LIBRARY: [&str; 9] = [
    "/node_modules/",
    "/site-packages/",
    "/dist-packages/",
    "/.cargo/registry/",
    "/.rustup/",
    "/go/pkg/mod/",
    "/.m2/repository/",
    "/.gradle/caches/",
    "<node_internals>",
];
const HISTORY_MAX: usize = 50;
const COMPLETIONS_MAX: usize = 200;

pub struct Frame {
    pub index: usize,
    pub name: String,
    pub path: Option<std::path::PathBuf>,
    pub line: u32,
    pub library: bool,
}

pub enum Item {
    Frame(usize),
    Hidden(usize),
}

/// `frames.ts` `isLibraryFrame`.
pub fn is_library(hint: Option<&str>, path: Option<&Path>, root: Option<&Path>) -> bool {
    if matches!(hint, Some("subtle" | "deemphasize")) {
        return true;
    }
    let Some(path) = path else { return true };
    let text = path.to_string_lossy();
    if LIBRARY.iter().any(|l| text.contains(l))
        || ["/usr/", "/opt/", "/Library/", "/System/"].iter().any(|p| text.starts_with(p))
        || text.contains("/rustc/")
    {
        return true;
    }
    root.is_some_and(|r| !path.starts_with(r))
}

/// `frames.ts` `groupFrames`: a run of library frames collapses unless it is one frame, the first one or the selected one.
pub fn group(frames: &[Frame], selected: usize, show_all: bool) -> Vec<Item> {
    let mut out = Vec::new();
    let mut run = Vec::new();
    let flush = |out: &mut Vec<Item>, run: &mut Vec<usize>| {
        match run.len() {
            0 => {}
            1 => out.push(Item::Frame(run[0])),
            n => out.push(Item::Hidden(n)),
        }
        run.clear();
    };
    for (i, f) in frames.iter().enumerate() {
        if !f.library || show_all || i == 0 || i == selected {
            flush(&mut out, &mut run);
            out.push(Item::Frame(i));
        } else {
            run.push(i);
        }
    }
    flush(&mut out, &mut run);
    out
}

/// `create:22, main.rs`.
pub fn label(f: &Frame) -> String {
    let name = if f.path.is_some() { format!("{}:{}", f.name, f.line + 1) } else { f.name.clone() };
    match f.path.as_deref().and_then(Path::file_name) {
        Some(file) => format!("{name}, {}", file.to_string_lossy()),
        None => name,
    }
}

/// The identifier being typed before `caret`.
pub fn prefix(text: &str, caret: usize) -> &str {
    let before = &text[..caret];
    let start = before.char_indices().rev().take_while(|(_, c)| c.is_alphanumeric() || *c == '_' || *c == '$').last();
    &before[start.map_or(caret, |(i, _)| i)..]
}

/// `matchingCompletions`: the items that still match, exact case first, `_private` last, without repeats.
pub fn matching(items: &[DebugCompletion], prefix: &str) -> Vec<DebugCompletion> {
    let p = prefix.to_lowercase();
    let text = |i: &DebugCompletion| i.text.clone().unwrap_or_else(|| i.label.clone());
    let mut seen = std::collections::HashSet::new();
    let mut out: Vec<(usize, u8, &DebugCompletion)> = items
        .iter()
        .filter(|i| p.is_empty() || text(i).to_lowercase().starts_with(&p) || i.label.to_lowercase().starts_with(&p))
        .filter(|i| seen.insert((i.label.clone(), i.text.clone())))
        .enumerate()
        .map(|(n, i)| {
            let rank = if !p.starts_with('_') && i.label.starts_with('_') { 2 } else { 0 }
                + u8::from(!text(i).starts_with(prefix));
            (n, rank, i)
        })
        .collect();
    out.sort_by(|a, b| {
        let key = |i: &DebugCompletion| i.sort_text.clone().unwrap_or_else(|| i.label.clone());
        a.1.cmp(&b.1).then_with(|| key(a.2).cmp(&key(b.2))).then(a.0.cmp(&b.0))
    });
    out.into_iter().take(COMPLETIONS_MAX).map(|(_, _, i)| i.clone()).collect()
}

/// `text` with `item` in place of the identifier before `caret`, and the caret after it (byte offsets).
pub fn apply(text: &str, caret: usize, item: &DebugCompletion) -> (String, usize) {
    let start = caret - prefix(text, caret).len();
    let insert = item.text.as_deref().unwrap_or(&item.label);
    (format!("{}{insert}{}", &text[..start], &text[caret..]), start + insert.len())
}

/// What the Debug window keeps for a project between sessions.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Saved {
    pub watches: Vec<String>,
    pub evaluate: Vec<String>,
    pub console: Vec<String>,
}

impl Saved {
    /// Puts `expr` first in the history list `kind`, once, at most 50 entries.
    pub fn remember(list: &mut Vec<String>, expr: &str) {
        let expr = expr.trim();
        if expr.is_empty() {
            return;
        }
        list.retain(|h| h != expr);
        list.insert(0, expr.to_owned());
        list.truncate(HISTORY_MAX);
    }
}

type All = BTreeMap<String, Saved>;

pub fn load(path: &Path, root: &Path) -> Saved {
    let all: All = std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    all.get(root.to_string_lossy().as_ref()).cloned().unwrap_or_default()
}

pub fn save(path: &Path, root: &Path, saved: &Saved) {
    let mut all: All = std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    all.insert(root.to_string_lossy().into_owned(), saved.clone());
    let write = || -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, serde_json::to_vec(&all)?)
    };
    if let Err(e) = write() {
        tracing::warn!("debugger state not saved: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn frame(i: usize, path: Option<&str>, library: bool) -> Frame {
        Frame { index: i, name: format!("f{i}"), path: path.map(PathBuf::from), line: 4, library }
    }

    #[test]
    fn library_frames_collapse_except_the_first_the_selected_and_single_ones() {
        let lib = |i| frame(i, Some("/x/node_modules/a.js"), true);
        let frames = [frame(0, Some("/p/a.rs"), false), lib(1), lib(2), lib(3), frame(4, Some("/p/b.rs"), false), lib(5)];
        let out = group(&frames, 4, false);
        let shape: Vec<_> = out.iter().map(|i| match i { Item::Frame(n) => *n as i32, Item::Hidden(n) => -(*n as i32) }).collect();
        assert_eq!(shape, [0, -3, 4, 5]);
        assert!(group(&frames, 2, false).iter().all(|i| matches!(i, Item::Frame(_))));
        assert_eq!(group(&frames, 4, true).len(), 6);
        assert!(is_library(None, Some(Path::new("/p2/a.rs")), Some(Path::new("/p"))));
        assert!(!is_library(None, Some(Path::new("/p/a.rs")), Some(Path::new("/p"))));
        assert!(is_library(Some("subtle"), Some(Path::new("/p/a.rs")), Some(Path::new("/p"))));
        assert_eq!(label(&frame(0, Some("/p/a.rs"), false)), "f0:5, a.rs");
    }

    #[test]
    fn completions_narrow_with_the_prefix_and_apply_at_the_caret() {
        let item = |l: &str| DebugCompletion { label: l.into(), text: None, kind: None, detail: None, sort_text: None };
        let items = [item("_hidden"), item("count"), item("Count"), item("count"), item("other")];
        let labels: Vec<_> = matching(&items, "co").into_iter().map(|i| i.label).collect();
        assert_eq!(labels, ["count", "Count"]);
        assert_eq!(matching(&items, "").last().unwrap().label, "_hidden");
        assert_eq!(prefix("a + cou", 7), "cou");
        assert_eq!(apply("a + cou", 7, &item("count")), ("a + count".to_owned(), 9));
    }

    #[test]
    fn what_is_saved_comes_back_per_project() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("debugger.json");
        let saved = Saved { watches: vec!["a".into()], ..Saved::default() };
        save(&file, Path::new("/one"), &saved);
        save(&file, Path::new("/two"), &Saved::default());
        assert_eq!(load(&file, Path::new("/one")), saved);
        assert_eq!(load(&file, Path::new("/none")), Saved::default());
    }

    #[test]
    fn history_keeps_each_expression_once_newest_first() {
        let mut h = vec!["a".to_owned(), "b".to_owned()];
        Saved::remember(&mut h, " b ");
        assert_eq!(h, ["b", "a"]);
    }
}
