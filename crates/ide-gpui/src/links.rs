//! Clickable places in run output: compiler diagnostics, stack frames and URLs, found with the patterns of
//! `src/features/run/links.ts`. Columns are char indexes of the scanned line; lines and columns of a target are 1-based as printed.

use regex::Regex;
use std::sync::LazyLock;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileTarget {
    /// As printed: relative, absolute or (JVM frames) the file under its package directory.
    pub path: String,
    pub line: Option<u32>,
    pub col: Option<u32>,
    /// A JVM frame names a file that several packages may share: look it up in the project, not against the run directory.
    pub by_name: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Link {
    Url { start: usize, end: usize, url: String },
    File { start: usize, end: usize, target: FileTarget },
}

impl Link {
    pub fn range(&self) -> (usize, usize) {
        match self {
            Link::Url { start, end, .. } | Link::File { start, end, .. } => (*start, *end),
        }
    }
}

static URL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"\bhttps?://[^\s<>"'`]+"#).unwrap());
static PYTHON: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"File "([^"]+)", line (\d+)"#).unwrap());
static JVM: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\(([A-Za-z0-9_$.-]+\.(?:java|kt|kts|scala|groovy|clj)):(\d+)\)").unwrap());
static NODE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(\.[A-Za-z][A-Za-z0-9_]{0,9}):(\d+):(\d+)").unwrap());
static GENERIC: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(\.[A-Za-z][A-Za-z0-9_]{0,9})(?::\[?(\d+)(?::(\d+)|,(\d+)\])?|\((\d+)(?:,(\d+))?\))").unwrap()
});

fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}
fn is_slash(c: char) -> bool {
    c == '/' || c == '\\'
}
fn is_jvm_class(c: char) -> bool {
    is_word(c) || c == '$'
}
fn is_jvm_method(c: char) -> bool {
    is_word(c) || "$<>-".contains(c)
}
fn is_path_seg(c: char) -> bool {
    is_word(c) || ".@+-".contains(c)
}
fn is_generic_block(c: char) -> bool {
    is_word(c) || "/.~-".contains(c)
}

/// The class `com.acme.Foo` of a frame `com.acme.Foo.bar(` whose paren is at `paren`.
fn jvm_class_before(t: &[char], paren: usize) -> Option<String> {
    let mut method = paren;
    while method > 0 && is_jvm_method(t[method - 1]) {
        method -= 1;
    }
    if method == paren || method == 0 || t[method - 1] != '.' {
        return None;
    }
    let dot = method - 1;
    let (mut pos, mut class) = (dot, dot);
    loop {
        let mut i = pos;
        while i > 0 && is_jvm_class(t[i - 1]) {
            i -= 1;
        }
        if i == pos {
            break;
        }
        class = i;
        if i > 0 && t[i - 1] == '.' {
            pos = i - 1;
        } else {
            break;
        }
    }
    (class < dot).then(|| t[class..dot].iter().collect())
}

/// The leftmost start (>= `min`) of a path whose extension dot is at `dot`.
fn path_start(t: &[char], dot: usize, min: usize) -> Option<usize> {
    let mut seg = dot;
    while seg > min && is_path_seg(t[seg - 1]) {
        seg -= 1;
    }
    if seg == dot {
        return None;
    }
    if t[seg] == '.' {
        let mut stem = seg + 1;
        while stem < dot && t[stem] == '.' {
            stem += 1;
        }
        return (stem < dot).then_some(stem);
    }
    let mut pos = seg;
    while pos > min && is_slash(t[pos - 1]) {
        let slash = pos - 1;
        let mut s = slash;
        while s > min && is_path_seg(t[s - 1]) {
            s -= 1;
        }
        if s < slash {
            pos = s;
            continue;
        }
        if slash >= min + 2 && t[slash - 1] == ':' && t[slash - 2].is_ascii_alphabetic() {
            pos = slash - 2;
        } else if t[slash] == '/' {
            pos = if slash > min && t[slash - 1] == '~' { slash - 1 } else { slash };
        }
        break;
    }
    Some(pos)
}

fn trim_url(url: &str) -> &str {
    let open = url.matches('(').count();
    let mut close = url.matches(')').count();
    let mut end = url.len();
    while let Some(last) = url[..end].chars().next_back() {
        if ".,;:!?'\"".contains(last) {
            end -= 1;
        } else if last == ')' && open < close {
            close -= 1;
            end -= 1;
        } else {
            break;
        }
    }
    &url[..end]
}

fn num(m: Option<regex::Match>) -> Option<u32> {
    m.and_then(|m| m.as_str().parse().ok())
}

fn has_at(t: &[char], i: usize, s: &str) -> bool {
    s.chars().enumerate().all(|(k, c)| t.get(i + k) == Some(&c))
}

fn push(links: &mut Vec<Link>, link: Link) {
    let (s, e) = link.range();
    if links.iter().all(|l| l.range().1 <= s || l.range().0 >= e) {
        links.push(link);
    }
}

/// Finds non-overlapping links in `text`; earlier (more specific) patterns win. Long lines have none.
pub fn find_links(text: &str) -> Vec<Link> {
    if text.len() > 4000 {
        return Vec::new();
    }
    let (colon, paren, dot) = (text.contains(':'), text.contains('('), text.contains('.'));
    let python = text.contains("File \"");
    if !colon && !paren && !python {
        return Vec::new();
    }
    let t: Vec<char> = text.chars().collect();
    let mut b2c = vec![0usize; text.len() + 1];
    for (c, (b, ch)) in text.char_indices().enumerate() {
        for k in 0..ch.len_utf8() {
            b2c[b + k] = c;
        }
    }
    b2c[text.len()] = t.len();
    let mut links: Vec<Link> = Vec::new();

    if colon && text.contains("://") {
        for m in URL.find_iter(text) {
            let url = trim_url(m.as_str());
            let start = b2c[m.start()];
            push(&mut links, Link::Url { start, end: start + url.chars().count(), url: url.to_owned() });
        }
    }
    if python {
        for m in PYTHON.captures_iter(text) {
            let all = m.get(0).unwrap();
            let target = FileTarget { path: m[1].to_owned(), line: num(m.get(2)), col: None, by_name: false };
            push(&mut links, Link::File { start: b2c[all.start()], end: b2c[all.end()], target });
        }
    }
    if paren && colon && dot {
        for m in JVM.captures_iter(text) {
            let all = m.get(0).unwrap();
            let paren_at = b2c[all.start()];
            let file = &m[1];
            let class = jvm_class_before(&t, paren_at);
            let pkg = class.as_deref().and_then(|c| c.rfind('.').map(|i| c[..i].replace('.', "/")));
            let path = pkg.map_or_else(|| file.to_owned(), |p| format!("{p}/{file}"));
            let target = FileTarget { path, line: num(m.get(2)), col: None, by_name: true };
            push(&mut links, Link::File { start: paren_at + 1, end: b2c[all.end()] - 1, target });
        }
    }
    if colon && dot {
        let mut min = 0;
        for m in NODE.captures_iter(text) {
            let all = m.get(0).unwrap();
            let (dot_at, end) = (b2c[all.start()], b2c[all.end()]);
            let ext_end = dot_at + m[1].chars().count();
            let Some(ps) = path_start(&t, dot_at, min) else { continue };
            let (mut start, mut file_from) = (ps, ps);
            if ps >= min + 7 && has_at(&t, ps - 7, "file://") {
                start = ps - 7;
            } else if t[ps] == '/' && ps + 1 < dot_at && ps >= min + 6 && has_at(&t, ps - 6, "file://") {
                start = ps - 6;
                file_from = ps + 1;
            }
            min = end;
            let target = FileTarget {
                path: t[file_from..ext_end].iter().collect(),
                line: num(m.get(2)),
                col: num(m.get(3)),
                by_name: false,
            };
            push(&mut links, Link::File { start, end, target });
        }
    }
    if dot && (colon || paren) {
        let mut min = 0;
        for m in GENERIC.captures_iter(text) {
            let all = m.get(0).unwrap();
            let (dot_at, end) = (b2c[all.start()], b2c[all.end()]);
            let ext_end = dot_at + m[1].chars().count();
            let Some(ps) = path_start(&t, dot_at, min) else { continue };
            min = end;
            if ps > 0 && is_generic_block(t[ps - 1]) {
                continue;
            }
            let target = FileTarget {
                path: t[ps..ext_end].iter().collect(),
                line: num(m.get(2).or(m.get(5))),
                col: num(m.get(3).or(m.get(4)).or(m.get(6))),
                by_name: false,
            };
            push(&mut links, Link::File { start: ps, end, target });
        }
    }
    links.sort_by_key(|l| l.range().0);
    links
}

/// `path` joined onto `base`, `.` and `..` resolved; an absolute path (or `file://`) stays.
pub fn join_path(base: &str, path: &str) -> String {
    let p = path.replace('\\', "/");
    let p = p.strip_prefix("file://").unwrap_or(&p);
    let full = if p.starts_with('/') { p.to_owned() } else { format!("{}/{p}", base.trim_end_matches('/')) };
    let mut out: Vec<&str> = Vec::new();
    for seg in full.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            s => out.push(s),
        }
    }
    format!("/{}", out.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(text: &str) -> FileTarget {
        match find_links(text).into_iter().next() {
            Some(Link::File { target, .. }) => target,
            other => panic!("{text}: {other:?}"),
        }
    }

    #[test]
    fn diagnostics_of_common_toolchains() {
        let t = file("src/main.rs:12:5: error");
        assert_eq!((t.path.as_str(), t.line, t.col), ("src/main.rs", Some(12), Some(5)));
        let t = file("  File \"app/run.py\", line 7, in <module>");
        assert_eq!((t.path.as_str(), t.line), ("app/run.py", Some(7)));
        let t = file("a/b.cs(14,3): error CS1002");
        assert_eq!((t.path.as_str(), t.line, t.col), ("a/b.cs", Some(14), Some(3)));
    }

    #[test]
    fn a_jvm_frame_names_its_package_and_only_the_file_is_linked() {
        let text = "\tat com.acme.Order.pay(Order.kt:22)";
        let links = find_links(text);
        let [Link::File { start, end, target }] = links.as_slice() else { panic!("{links:?}") };
        assert_eq!(&text[*start..*end], "Order.kt:22");
        assert_eq!((target.path.as_str(), target.line, target.by_name), ("com/acme/Order.kt", Some(22), true));
    }

    #[test]
    fn urls_lose_trailing_punctuation_and_win_over_paths() {
        let text = "see https://example.com/a.js:1:2, then";
        let found = find_links(text);
        let [Link::Url { start, end, url }] = found.as_slice() else { panic!() };
        assert_eq!(url, "https://example.com/a.js:1:2");
        assert_eq!(&text[*start..*end], url.as_str());
    }

    #[test]
    fn plain_text_and_long_lines_have_no_links() {
        assert!(find_links("hello world").is_empty());
        assert!(find_links(&format!("{}a.rs:1:1", "x".repeat(5000))).is_empty());
    }

    #[test]
    fn paths_are_joined_and_normalised() {
        assert_eq!(join_path("/p/q/", "../r/./a.rs"), "/p/r/a.rs");
        assert_eq!(join_path("/p", "file:///x/y.rs"), "/x/y.rs");
    }
}
