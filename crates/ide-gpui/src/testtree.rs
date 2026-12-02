//! The test results tree of a run. The web version has no host events for tests: each framework parser turns output
//! lines into events (`src/features/run/testing/*.ts`) and `TestResults` folds them into a tree. This is the same
//! model, fed from the host thread that delivers the output, plus the tool window part ([`TestPanel`]).
//! Parsed here: `cargo test` (libtest) and `cargo nextest`.

use crate::icons;
use crate::links::FileTarget;
use crate::theme::{self, metrics};
use futures::StreamExt as _;
use futures::channel::mpsc::{UnboundedSender, unbounded};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_run::RunConfig;
use regex::Regex;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::{Arc, LazyLock, Mutex};

const MAX_OUTPUT_LINES: usize = 400;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Running,
    Passed,
    Failed,
    Skipped,
}

#[derive(Clone, Debug)]
pub enum Event {
    Result { path: Vec<String>, status: Status, ms: Option<f64> },
    Location { path: Vec<String>, target: FileTarget },
    Output { path: Vec<String>, line: String },
    Summary { passed: u32, failed: u32, skipped: u32, ms: Option<f64> },
}

#[derive(Default)]
pub struct Node {
    pub name: String,
    pub path: Vec<String>,
    pub children: Vec<usize>,
    pub own: Option<Status>,
    pub ms: Option<f64>,
    pub location: Option<FileTarget>,
    pub output: Vec<String>,
}

#[derive(Default)]
pub struct Results {
    nodes: Vec<Node>,
    roots: Vec<usize>,
    index: HashMap<Vec<String>, usize>,
    summary: Option<(u32, u32, u32, Option<f64>)>,
    pub version: u64,
    pub finished: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub passed: u32,
    pub failed: u32,
    pub skipped: u32,
    pub running: u32,
}

impl Results {
    fn node(&mut self, path: &[String]) -> usize {
        if let Some(&i) = self.index.get(path) {
            return i;
        }
        let i = self.nodes.len();
        self.nodes.push(Node { name: path.last().cloned().unwrap_or_default(), path: path.to_vec(), ..Node::default() });
        self.index.insert(path.to_vec(), i);
        if path.len() <= 1 {
            self.roots.push(i);
        } else {
            let parent = self.node(&path[..path.len() - 1]);
            self.nodes[parent].children.push(i);
        }
        i
    }

    pub fn get(&self, i: usize) -> Option<&Node> {
        self.nodes.get(i)
    }

    pub fn apply(&mut self, events: Vec<Event>) {
        if events.is_empty() {
            return;
        }
        self.version += 1;
        for e in events {
            match e {
                Event::Result { path, status, ms } => {
                    let n = self.node(&path);
                    let n = &mut self.nodes[n];
                    if n.own != Some(Status::Failed) || status == Status::Failed {
                        n.own = Some(status);
                    }
                    n.ms = ms.or(n.ms);
                }
                Event::Location { path, target } => {
                    let n = self.node(&path);
                    self.nodes[n].location.get_or_insert(target);
                }
                Event::Output { path, line } => {
                    let n = self.node(&path);
                    let out = &mut self.nodes[n].output;
                    if out.len() < MAX_OUTPUT_LINES {
                        out.push(line);
                    }
                }
                Event::Summary { passed, failed, skipped, ms } => self.summary = Some((passed, failed, skipped, ms)),
            }
        }
    }

    /// The process ended: a test still running did not report.
    pub fn finish(&mut self, code: Option<i32>) {
        self.finished = true;
        self.version += 1;
        for n in &mut self.nodes {
            if n.own == Some(Status::Running) {
                n.own = if n.children.is_empty() { Some(if code == Some(0) { Status::Passed } else { Status::Skipped }) } else { None };
            }
        }
    }

    pub fn status(&self, i: usize) -> Option<Status> {
        let n = &self.nodes[i];
        if n.children.is_empty() {
            return n.own;
        }
        let kids: Vec<Option<Status>> = n.children.iter().map(|&c| self.status(c)).collect();
        if n.own == Some(Status::Failed) || kids.contains(&Some(Status::Failed)) {
            Some(Status::Failed)
        } else if kids.contains(&Some(Status::Running)) {
            Some(Status::Running)
        } else if kids.iter().all(Option::is_none) {
            n.own
        } else if kids.contains(&Some(Status::Passed)) {
            Some(Status::Passed)
        } else {
            Some(Status::Skipped)
        }
    }

    pub fn duration(&self, i: usize) -> Option<f64> {
        let n = &self.nodes[i];
        n.ms.or_else(|| {
            let kids: Vec<f64> = n.children.iter().filter_map(|&c| self.duration(c)).collect();
            (!kids.is_empty()).then(|| kids.iter().sum())
        })
    }

    /// A node's output followed by its descendants': a group shows the output of its tests.
    pub fn output(&self, i: usize) -> Vec<String> {
        let n = &self.nodes[i];
        n.output.iter().cloned().chain(n.children.iter().flat_map(|&c| self.output(c))).collect()
    }

    pub fn counts(&self) -> Counts {
        let mut c = Counts::default();
        for n in self.nodes.iter().filter(|n| n.children.is_empty()) {
            match n.own {
                Some(Status::Passed) => c.passed += 1,
                Some(Status::Failed) => c.failed += 1,
                Some(Status::Skipped) => c.skipped += 1,
                Some(Status::Running) => c.running += 1,
                None => {}
            }
        }
        if let Some((p, f, s, _)) = self.summary {
            (c.passed, c.failed, c.skipped) = (c.passed.max(p), c.failed.max(f), c.skipped.max(s));
        }
        c
    }

    pub fn total_ms(&self) -> Option<f64> {
        self.summary.and_then(|s| s.3).or_else(|| {
            let d: Vec<f64> = self.roots.iter().filter_map(|&r| self.duration(r)).collect();
            (!d.is_empty()).then(|| d.iter().sum())
        })
    }

    /// The last result of a gutter target: failed when any test whose path ends with `path` failed, else passed.
    pub fn state_of(&self, path: &[String]) -> Option<Status> {
        let mut passed = false;
        for n in self.nodes.iter().filter(|n| n.children.is_empty() && n.path.ends_with(path)) {
            match n.own {
                Some(Status::Failed) => return Some(Status::Failed),
                Some(Status::Passed) => passed = true,
                _ => {}
            }
        }
        passed.then_some(Status::Passed)
    }

    pub fn failed_paths(&self) -> Vec<Vec<String>> {
        self.nodes.iter().filter(|n| n.children.is_empty() && n.own == Some(Status::Failed)).map(|n| n.path.clone()).collect()
    }

    /// Visible rows in tree order: (node, depth). Groups hide when none of their tests pass the filters.
    pub fn rows(&self, show_passed: bool, show_ignored: bool, collapsed: &HashSet<usize>) -> Vec<(usize, usize)> {
        fn keep(r: &Results, i: usize, sp: bool, si: bool) -> bool {
            let n = &r.nodes[i];
            if n.children.is_empty() {
                (sp || n.own != Some(Status::Passed)) && (si || n.own != Some(Status::Skipped))
            } else {
                n.children.iter().any(|&c| keep(r, c, sp, si))
            }
        }
        fn walk(r: &Results, i: usize, depth: usize, sp: bool, si: bool, collapsed: &HashSet<usize>, out: &mut Vec<(usize, usize)>) {
            if !keep(r, i, sp, si) {
                return;
            }
            out.push((i, depth));
            if !collapsed.contains(&i) {
                for &c in &r.nodes[i].children {
                    walk(r, c, depth + 1, sp, si, collapsed, out);
                }
            }
        }
        let mut out = Vec::new();
        for &r in &self.roots {
            walk(self, r, 0, show_passed, show_ignored, collapsed, &mut out);
        }
        out
    }

    pub fn groups(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.nodes.len()).filter(|&i| !self.nodes[i].children.is_empty())
    }
}

/// `850 ms`, `1.25 s`, `2 m 5 s`.
pub fn format_duration(ms: f64) -> String {
    if ms < 1000. {
        return format!("{} ms", ms.round());
    }
    if ms < 60_000. {
        let text = format!("{:.*}", if ms < 10_000. { 2 } else { 1 }, ms / 1000.);
        return format!("{} s", text.trim_end_matches('0').trim_end_matches('.'));
    }
    let s = (ms / 1000.).round() as u64;
    format!("{} m {} s", s / 60, s % 60)
}

fn seconds(text: &str) -> Option<f64> {
    text.trim_end_matches('s').parse::<f64>().ok().map(|s| (s * 1000.).round())
}

static RUNNING: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s+Running (?:unittests )?(\S+) \(.+\)$").unwrap());
static DOCTESTS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*Doc-tests (\S+)").unwrap());
static TEST: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^test (.+?) \.\.\. (ok|FAILED|ignored|bench)(?:,.*?)?(?:\s+<([\d.]+s)>)?$").unwrap());
static FAILURE_HEADER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^---- (.+?) (?:stdout|stderr) ----$").unwrap());
static PANIC: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"panicked at (?:'.*', |".*", )?([^\s:'"][^:'"]*):(\d+):(\d+)"#).unwrap());
static SUMMARY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^test result: (?:ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored;.*?(?:finished in ([\d.]+s))?$").unwrap()
});
static NEXTEST: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\s*(PASS|FAIL|SKIP|SIGSEGV|SIGABRT|TIMEOUT|LEAK)\s+\[\s*([\d.]+s)\]\s+(\S+)\s+(.+)$").unwrap()
});
static ANSI: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\x1b\[[0-9;]*[A-Za-z]").unwrap());

/// `cargo test` (libtest) and `cargo nextest` output, line by line.
#[derive(Default)]
pub struct CargoParser {
    suite: Option<String>,
    failure: Option<Vec<String>>,
    totals: (u32, u32, u32, f64),
}

impl CargoParser {
    fn path(&self, name: &str) -> Vec<String> {
        self.suite.iter().cloned().chain(name.split("::").map(str::to_owned)).collect()
    }

    pub fn feed(&mut self, line: &str) -> Vec<Event> {
        let mut out = Vec::new();
        if let Some(m) = RUNNING.captures(line) {
            self.suite = Some(m[1].to_owned());
            self.failure = None;
        } else if let Some(m) = DOCTESTS.captures(line) {
            self.suite = Some(format!("Doc-tests {}", &m[1]));
            self.failure = None;
        } else if let Some(m) = TEST.captures(line) {
            let status = match &m[2] {
                "ok" | "bench" => Status::Passed,
                "FAILED" => Status::Failed,
                _ => Status::Skipped,
            };
            out.push(Event::Result { path: self.path(&m[1]), status, ms: m.get(3).and_then(|d| seconds(d.as_str())) });
        } else if let Some(m) = FAILURE_HEADER.captures(line) {
            self.failure = Some(self.path(&m[1]));
        } else if let Some(m) = SUMMARY.captures(line) {
            self.failure = None;
            let n = |i: usize| m[i].parse::<u32>().unwrap_or(0);
            self.totals.0 += n(1);
            self.totals.1 += n(2);
            self.totals.2 += n(3);
            self.totals.3 += m.get(4).and_then(|d| seconds(d.as_str())).unwrap_or(0.);
            out.push(Event::Summary { passed: self.totals.0, failed: self.totals.1, skipped: self.totals.2, ms: Some(self.totals.3) });
        } else if let Some(m) = NEXTEST.captures(line) {
            let status = match &m[1] {
                "PASS" => Status::Passed,
                "SKIP" => Status::Skipped,
                _ => Status::Failed,
            };
            let path = std::iter::once(m[3].to_owned()).chain(m[4].split("::").map(str::to_owned)).collect();
            out.push(Event::Result { path, status, ms: seconds(&m[2]) });
        } else if let Some(path) = self.failure.clone() {
            if line.starts_with("failures:") {
                self.failure = None;
            } else {
                if let Some(p) = PANIC.captures(line) {
                    let target = FileTarget { path: p[1].to_owned(), line: p[2].parse().ok(), col: p[3].parse().ok(), by_name: false };
                    out.push(Event::Location { path: path.clone(), target });
                }
                out.push(Event::Output { path, line: line.to_owned() });
            }
        }
        out
    }
}

/// Whether a run's output has tests this module can read.
pub fn recognised(config: &RunConfig) -> bool {
    let cmd = std::iter::once(config.command.as_str()).chain(config.args.iter().map(String::as_str)).collect::<Vec<_>>();
    let cargo = config.kind == "cargo" || cmd.iter().any(|a| a.contains("cargo"));
    cargo && cmd.iter().any(|a| matches!(*a, "test" | "nextest" | "t"))
}

/// The configuration that runs only `failed` tests again (`cargo test -- <names> --exact`).
pub fn rerun_failed(config: &RunConfig, failed: &[Vec<String>]) -> Option<RunConfig> {
    let mut names: Vec<String> = failed
        .iter()
        .filter(|p| !p[0].starts_with("Doc-tests "))
        .map(|p| if p.len() > 1 { p[1..].join("::") } else { p.join("::") })
        .collect();
    names.sort();
    names.dedup();
    if names.is_empty() {
        return None;
    }
    let (before, after) = match config.args.iter().position(|a| a == "--") {
        Some(i) => (config.args[..i].to_vec(), config.args[i + 1..].to_vec()),
        None => (config.args.clone(), Vec::new()),
    };
    let rest = after.into_iter().filter(|a| a != "--exact");
    let args = before.into_iter().chain(["--".to_owned()]).chain(rest).chain(names).chain(["--exact".to_owned()]).collect();
    Some(RunConfig { args, ..config.clone() })
}

/// What the host thread that delivers a run's output keeps: the unfinished line, the parser and the results.
pub struct Shared {
    pending: String,
    parser: CargoParser,
    pub results: Results,
    wake: UnboundedSender<()>,
}

pub type Feed = Arc<Mutex<Shared>>;

impl Shared {
    pub fn new() -> (Feed, futures::channel::mpsc::UnboundedReceiver<()>) {
        let (wake, rx) = unbounded();
        (Arc::new(Mutex::new(Self { pending: String::new(), parser: CargoParser::default(), results: Results::default(), wake })), rx)
    }

    pub fn push(&mut self, text: &str) {
        self.pending.push_str(&ANSI.replace_all(text, ""));
        let mut events = Vec::new();
        while let Some(at) = self.pending.find('\n') {
            let line: String = self.pending.drain(..=at).collect();
            events.extend(self.parser.feed(line.trim_end_matches(['\n', '\r'])));
        }
        self.results.apply(events);
        self.wake.unbounded_send(()).ok();
    }

    pub fn finish(&mut self, code: Option<i32>) {
        let rest = std::mem::take(&mut self.pending);
        let events = self.parser.feed(rest.trim_end());
        self.results.apply(events);
        self.results.finish(code);
        self.wake.unbounded_send(()).ok();
    }
}

pub enum TestEvt {
    Jump(FileTarget),
    RerunFailed,
    Selected,
}

impl EventEmitter<TestEvt> for TestPanel {}

pub struct TestPanel {
    feed: Feed,
    show_passed: bool,
    show_ignored: bool,
    collapsed: HashSet<usize>,
    selected: Option<usize>,
    _task: Task<()>,
}

impl TestPanel {
    pub fn new(feed: Feed, mut wake: futures::channel::mpsc::UnboundedReceiver<()>, cx: &mut Context<Self>) -> Self {
        let task = cx.spawn(async move |this, cx| {
            while wake.next().await.is_some() {
                while wake.try_next().is_ok_and(|m| m.is_some()) {}
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        });
        Self { feed, show_passed: false, show_ignored: true, collapsed: HashSet::new(), selected: None, _task: task }
    }

    pub fn counts(&self) -> Counts {
        self.feed.lock().unwrap().results.counts()
    }

    pub fn state_of(&self, path: &[String]) -> Option<Status> {
        self.feed.lock().unwrap().results.state_of(path)
    }

    pub fn failed(&self) -> Vec<Vec<String>> {
        self.feed.lock().unwrap().results.failed_paths()
    }

    pub fn row_names(&self) -> Vec<(String, usize)> {
        let r = &self.feed.lock().unwrap().results;
        r.rows(self.show_passed, self.show_ignored, &self.collapsed)
            .into_iter()
            .map(|(i, d)| (r.get(i).map(|n| n.name.clone()).unwrap_or_default(), d))
            .collect()
    }

    /// The captured output of the selected test (or group).
    pub fn selected_output(&self) -> Option<Vec<String>> {
        let r = &self.feed.lock().unwrap().results;
        let out = r.output(self.selected?);
        (!out.is_empty()).then_some(out)
    }

    pub fn select_name(&mut self, name: &str, cx: &mut Context<Self>) {
        let found = {
            let r = &self.feed.lock().unwrap().results;
            r.rows(true, true, &HashSet::new()).into_iter().find(|&(i, _)| r.get(i).is_some_and(|n| n.name == name))
        };
        self.selected = found.map(|(i, _)| i);
        cx.emit(TestEvt::Selected);
        cx.notify();
    }

    pub fn show_all_output(&mut self, cx: &mut Context<Self>) {
        self.selected = None;
        cx.emit(TestEvt::Selected);
        cx.notify();
    }

    pub fn set_filters(&mut self, passed: bool, ignored: bool, cx: &mut Context<Self>) {
        (self.show_passed, self.show_ignored) = (passed, ignored);
        cx.notify();
    }

    fn jump(&mut self, i: usize, cx: &mut Context<Self>) {
        let target = self.feed.lock().unwrap().results.get(i).and_then(|n| n.location.clone());
        if let Some(target) = target {
            cx.emit(TestEvt::Jump(target));
        }
    }

    fn status_icon(status: Option<Status>) -> &'static str {
        match status {
            Some(Status::Passed) => "test-passed",
            Some(Status::Failed) => "test-failed",
            Some(Status::Skipped) => "test-ignored",
            Some(Status::Running) | None => "test-pending",
        }
    }
}

impl Render for TestPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *theme::palette(cx);
        let (counts, total, rows, failed_any) = {
            let r = &self.feed.lock().unwrap().results;
            let rows = r.rows(self.show_passed, self.show_ignored, &self.collapsed);
            (r.counts(), r.total_ms(), rows, !r.failed_paths().is_empty())
        };
        let outcome = if counts.failed > 0 {
            Some(Status::Failed)
        } else if counts.passed > 0 {
            Some(Status::Passed)
        } else if counts.skipped > 0 {
            Some(Status::Skipped)
        } else {
            None
        };
        let running = !self.feed.lock().unwrap().results.finished;
        let count = |n: u32, text: &str, color: Hsla| (n > 0).then(|| div().text_color(color).child(format!("{n} {text}")));
        let status_bar = div()
            .flex_none()
            .h(px(26.))
            .px_2()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(icons::icon(if running { "test-pending" } else { Self::status_icon(outcome) }, px(14.), cx))
            .children(count(counts.failed, "failing", p.danger))
            .children(count(counts.passed, "passed", p.fg))
            .children(count(counts.skipped, "ignored", p.fg_muted))
            .when(outcome.is_none(), |d| d.child(div().text_color(p.fg_muted).child(if running { "Running\u{2026}" } else { "No tests" })))
            .children(total.map(|ms| div().text_color(p.fg_muted).child(format_duration(ms))));
        let button = |id: &'static str, icon: &str, tip: &str, pressed: bool, enabled: bool, cx: &App| {
            div()
                .id(id)
                .debug_selector(move || id.to_string())
                .size(px(22.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(metrics::CONTROL_RADIUS)
                .when(pressed, |d| d.bg(p.tab_selected))
                .when(enabled, |d| d.cursor_pointer().hover(|d| d.bg(p.toolbar_hover)))
                .when(!enabled, |d| d.opacity(0.4))
                .child(icons::icon(icon, metrics::ICON, cx))
                .tooltip(theme::tooltip(tip.to_owned()))
        };
        let toolbar = div()
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(1.))
            .px_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(button("tests-rerun-failed", "rerun", "Rerun Failed Tests", false, failed_any && !running, cx).when(failed_any && !running, |d| {
                d.on_click(cx.listener(|_, _, _, cx| cx.emit(TestEvt::RerunFailed)))
            }))
            .child(button("tests-show-passed", "show-passed", "Show Passed", self.show_passed, true, cx).on_click(cx.listener(
                |this, _, _, cx| {
                    this.show_passed = !this.show_passed;
                    cx.notify();
                },
            )))
            .child(button("tests-show-ignored", "show-ignored", "Show Ignored", self.show_ignored, true, cx).on_click(cx.listener(
                |this, _, _, cx| {
                    this.show_ignored = !this.show_ignored;
                    cx.notify();
                },
            )))
            .child(button("tests-expand", "expand-all", "Expand All", false, true, cx).on_click(cx.listener(|this, _, _, cx| {
                this.collapsed.clear();
                cx.notify();
            })))
            .child(button("tests-collapse", "collapse-all", "Collapse All", false, true, cx).on_click(cx.listener(|this, _, _, cx| {
                this.collapsed = this.feed.lock().unwrap().results.groups().collect();
                cx.notify();
            })));
        let list = uniform_list(
            "test-rows",
            rows.len(),
            cx.processor(move |this, range: Range<usize>, _, cx| {
                let p = *theme::palette(cx);
                let r = &this.feed.lock().unwrap().results;
                range
                    .filter_map(|k| rows.get(k).map(|&(i, depth)| (k, i, depth)))
                    .filter_map(|(k, i, depth)| {
                        let n = r.get(i)?;
                        let group = !n.children.is_empty();
                        let (status, ms) = (r.status(i), r.duration(i));
                        let name = n.name.clone();
                        Some(
                            div()
                                .id(("test-row", k))
                                .debug_selector(move || format!("test-row-{name}"))
                                .h(metrics::ROW)
                                .pl(px(6. + 14. * depth as f32))
                                .pr_2()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(4.))
                                .cursor_pointer()
                                .when(this.selected == Some(i), |d| d.bg(p.selected))
                                .when(this.selected != Some(i), |d| d.hover(|d| d.bg(p.hover)))
                                .child(div().w(px(12.)).flex_none().when(group, |d| {
                                    d.child(icons::icon(if this.collapsed.contains(&i) { "chevron-right" } else { "chevron-down" }, px(12.), cx))
                                }))
                                .child(icons::icon(Self::status_icon(status), px(14.), cx))
                                .child(div().flex_1().min_w_0().overflow_hidden().text_ellipsis().child(n.name.clone()))
                                .children(ms.map(|ms| div().flex_none().text_color(p.fg_muted).child(format_duration(ms))))
                                .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| {
                                    if e.click_count() >= 2 {
                                        this.jump(i, cx);
                                        return;
                                    }
                                    if group && e.position().x < px(20. + 14.) {
                                        if !this.collapsed.remove(&i) {
                                            this.collapsed.insert(i);
                                        }
                                    }
                                    this.selected = Some(i);
                                    cx.emit(TestEvt::Selected);
                                    cx.notify();
                                })),
                        )
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .size_full();
        div().size_full().flex().flex_col().child(status_bar).child(toolbar).child(div().flex_1().min_h_0().child(list))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    fn run(lines: &[&str]) -> Results {
        let mut parser = CargoParser::default();
        let mut results = Results::default();
        for l in lines {
            results.apply(parser.feed(l));
        }
        results
    }

    const OUTPUT: &[&str] = &[
        "     Running unittests src/lib.rs (target/debug/deps/app-1)",
        "test math::adds ... ok",
        "test math::fails ... FAILED",
        "test slow ... ignored",
        "failures:",
        "",
        "---- math::fails stdout ----",
        "thread 'math::fails' panicked at src/math.rs:12:5:",
        "assertion failed",
        "failures:",
        "    math::fails",
        "test result: FAILED. 1 passed; 1 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.02s",
    ];

    #[test]
    fn libtest_output_becomes_a_tree_with_counts_output_and_a_location() {
        let r = run(OUTPUT);
        assert_eq!(r.counts(), Counts { passed: 1, failed: 1, skipped: 1, running: 0 });
        assert_eq!(r.total_ms(), Some(20.));
        let fails = r.index[&vec!["src/lib.rs".to_owned(), "math".into(), "fails".into()]];
        assert_eq!(r.get(fails).unwrap().location.as_ref().map(|t| (t.path.as_str(), t.line)), Some(("src/math.rs", Some(12))));
        assert_eq!(r.output(fails), ["thread 'math::fails' panicked at src/math.rs:12:5:", "assertion failed"]);
        let math = r.index[&vec!["src/lib.rs".to_owned(), "math".into()]];
        assert_eq!(r.status(math), Some(Status::Failed));
        assert_eq!(r.failed_paths(), [["src/lib.rs", "math", "fails"]]);
    }

    #[test]
    fn a_gutter_target_takes_the_last_result_of_its_path() {
        let r = run(OUTPUT);
        let path = |p: &[&str]| p.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(r.state_of(&path(&["math", "fails"])), Some(Status::Failed));
        assert_eq!(r.state_of(&path(&["adds"])), Some(Status::Passed));
        assert_eq!(r.state_of(&path(&["slow"])), None);
        assert_eq!(r.state_of(&path(&["other"])), None);
    }

    #[test]
    fn passed_tests_are_filtered_out_until_asked_for() {
        let r = run(OUTPUT);
        let names = |p, i| r.rows(p, i, &HashSet::new()).iter().filter_map(|&(n, _)| r.get(n).map(|n| n.name.clone())).collect::<Vec<_>>();
        assert_eq!(names(false, true), ["src/lib.rs", "math", "fails", "slow"]);
        assert_eq!(names(true, false), ["src/lib.rs", "math", "adds", "fails"]);
    }

    #[test]
    fn rerun_names_the_failed_tests_exactly() {
        let config = RunConfig {
            id: "c".into(),
            name: "t".into(),
            kind: "cargo".into(),
            command: "cargo".into(),
            args: vec!["test".into(), "--".into(), "--nocapture".into(), "--exact".into()],
            cwd: None,
            env: Default::default(),
            detected: false,
            is_test: true,
            debug_adapter: None,
            allow_parallel: false,
            extras: Default::default(),
        };
        assert!(recognised(&config));
        let again = rerun_failed(&config, &run(OUTPUT).failed_paths()).unwrap();
        assert_eq!(again.args, ["test", "--", "--nocapture", "math::fails", "--exact"]);
        assert_eq!(format_duration(1250.), "1.25 s");
    }

    #[test]
    fn lines_split_across_chunks_are_parsed_whole() {
        let (feed, _rx) = Shared::new();
        let mut f = feed.lock().unwrap();
        f.push("test a::b .");
        f.push(".. ok\n\x1b[32mtest c ... FAILED\x1b[0m\n");
        assert_eq!(f.results.counts(), Counts { passed: 1, failed: 1, skipped: 0, running: 0 });
    }
}
