//! Git: the changes list, diff view, commit, branches, remote operations and the log.
//!
//! [`Git`] is the model shared by the Git tool window and the branch widget of the title bar
//! ([`GitBar`]); every backend call goes through it and ends with a refresh. Remote operations run
//! only from an explicit call and never force.

mod panel;

pub use panel::{GitBar, GitPanel};

use crate::backend::{Backend, BackendEvent, WINDOW};
use crate::prompt::{Choice, Level, Prompt};
use crate::workspace::Workspace;
use futures::StreamExt as _;
use gpui_kit::component::diff::{DiffFile, DiffLinePosition, DiffMode, DiffSide, DiffState};
use gpui_kit::*;
use ide_core::error::ErrorKind;
use ide_core::{IdeEvent, IdeResult, RequestId};
use ide_host::ops::vcs::commands::{self as vcs, PatchSource, RemoteOp};
use ide_host::ops::{self, Channel};
use ide_vcs::{Branch, BranchInfo, ChangeKind, CheckoutOutcome, Commit, CommitOptions, FileStatus, LineHunk, LogQuery};
use std::path::{Path, PathBuf};

const PAGE: u32 = 50;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepoState {
    Unknown,
    Repo,
    NotRepo,
}

pub enum GitEvent {
    Committed,
}

impl EventEmitter<GitEvent> for Git {}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Shown {
    File { path: PathBuf, staged: bool },
    Commit(String),
}

/// A hunk of the shown patch: where its stage button sits and the backend hunks it covers.
pub struct Hunk {
    pub marker: DiffLinePosition,
    indices: Vec<u32>,
}

pub struct DiffView {
    pub title: String,
    pub state: Entity<DiffState>,
    /// Repository root: diff paths are relative to it.
    pub base: PathBuf,
    /// The file whose hunks can be staged (an unstaged diff).
    stage_path: Option<PathBuf>,
    pub hunks: Vec<Hunk>,
}

pub struct Git {
    workspace: WeakEntity<Workspace>,
    backend: Backend,
    key: Option<PathBuf>,
    pub repo: RepoState,
    pub changes: Vec<FileStatus>,
    pub info: Option<BranchInfo>,
    pub branches: Vec<Branch>,
    pub diff: Option<DiffView>,
    shown: Option<Shown>,
    pub mode: DiffMode,
    pub log: Vec<Commit>,
    pub log_more: bool,
    log_wanted: bool,
    log_gate: LogGate,
    pub busy: Option<String>,
    /// The last line git printed during a remote operation.
    pub progress: String,
    /// What the last failed or blocked operation said, in full.
    pub output: String,
    refreshing: bool,
    again: bool,
    _events: Subscription,
}

impl Git {
    pub fn new(workspace: WeakEntity<Workspace>, cx: &mut Context<Self>) -> Self {
        let backend = Backend::get(cx);
        let events = cx.subscribe(&backend.events.clone(), |this, _, event: &BackendEvent, cx| match event {
            BackendEvent::Ide(IdeEvent::VcsChanged { .. }) | BackendEvent::Saved { result: Ok(()), .. } => {
                this.refresh(cx)
            }
            _ => {}
        });
        Self {
            workspace,
            backend,
            key: None,
            repo: RepoState::Unknown,
            changes: Vec::new(),
            info: None,
            branches: Vec::new(),
            diff: None,
            shown: None,
            mode: DiffMode::Unified,
            log: Vec::new(),
            log_more: false,
            log_wanted: false,
            log_gate: LogGate::default(),
            busy: None,
            progress: String::new(),
            output: String::new(),
            refreshing: false,
            again: false,
            _events: events,
        }
    }

    /// Follows the open project; called from render like the run configurations do.
    pub fn sync(&mut self, cx: &mut Context<Self>) {
        let key = self.workspace.read_with(cx, |w, _| w.project().map(|p| p.root.clone())).ok().flatten();
        if key == self.key {
            return;
        }
        self.key = key;
        self.repo = RepoState::Unknown;
        self.changes.clear();
        self.info = None;
        self.branches.clear();
        self.diff = None;
        self.shown = None;
        self.log.clear();
        self.output.clear();
        self.refresh(cx);
    }

    pub fn root(&self) -> Option<&Path> {
        self.key.as_deref()
    }

    pub fn branch_name(&self) -> Option<&str> {
        self.info.as_ref().and_then(|i| i.head.as_deref())
    }

    pub fn staged(&self) -> Vec<&FileStatus> {
        self.changes.iter().filter(|c| c.staged.is_some()).collect()
    }

    pub fn unstaged(&self) -> Vec<&FileStatus> {
        self.changes.iter().filter(|c| c.unstaged.is_some_and(|k| k != ChangeKind::Untracked)).collect()
    }

    pub fn untracked(&self) -> Vec<&FileStatus> {
        self.changes.iter().filter(|c| c.unstaged == Some(ChangeKind::Untracked)).collect()
    }

    /// Why Commit is disabled, if it is.
    pub fn commit_block(&self, message: &str, amend: bool) -> Option<&'static str> {
        if self.busy.is_some() {
            Some("Another operation is running")
        } else if message.trim().is_empty() {
            Some("Enter a commit message")
        } else if !amend && self.staged().is_empty() {
            Some("Nothing is staged")
        } else {
            None
        }
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.key.is_none() {
            return;
        }
        if self.refreshing {
            self.again = true;
            return;
        }
        self.refreshing = true;
        let task = self.backend.call(cx, |host| async move {
            let status = ops::vcs::vcs_status(&host, WINDOW).await?;
            let info = vcs::vcs_branch_info(&host, WINDOW, None).await?;
            let branches = vcs::vcs_branches(&host, WINDOW, None).await?;
            Ok((status, info, branches))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.refreshing = false;
                match result {
                    Ok((changes, info, branches)) => {
                        this.repo = RepoState::Repo;
                        (this.changes, this.info, this.branches) = (changes, Some(info), branches);
                        this.reload_diff(cx);
                        if this.log_wanted {
                            this.load_log(true, cx);
                        }
                    }
                    Err(e) if e.kind == ErrorKind::Unavailable && e.message.contains("not a git repository") => {
                        this.repo = RepoState::NotRepo;
                        (this.changes, this.info, this.branches) = (Vec::new(), None, Vec::new());
                        (this.diff, this.shown) = (None, None);
                    }
                    Err(e) => this.output = e.message,
                }
                if std::mem::take(&mut this.again) {
                    this.refresh(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Runs `task` as the one busy operation; its error is kept in full, the list is refreshed after.
    fn exec<T: 'static>(
        &mut self,
        label: &str,
        task: Task<IdeResult<T>>,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
    ) {
        self.busy = Some(label.to_owned());
        self.output.clear();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.busy = None;
                match result {
                    Ok(value) => then(this, value, cx),
                    Err(e) => this.fail(e.message, cx),
                }
                this.refresh(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Keeps what a failed or blocked operation said in full and raises its first line as a notice.
    fn fail(&mut self, text: String, cx: &mut Context<Self>) {
        let line = text.lines().find(|l| !l.trim().is_empty()).map(|l| l.trim().to_owned());
        self.output = text;
        if let (Some(line), Ok(overlay)) = (line, self.workspace.read_with(cx, |w, _| w.overlay().clone())) {
            overlay.update(cx, |o, cx| o.notify(Level::Warning, line, cx));
        }
    }

    /// Saves every unsaved tab first, as the desktop does: git sees the files, not the buffers. When a
    /// save fails nothing runs and the editor says why.
    fn after_saving(&mut self, run: impl FnOnce(&mut Self, &mut Context<Self>) + 'static, cx: &mut Context<Self>) {
        let editors = self.workspace.read_with(cx, |w, _| w.editors().clone()).ok();
        let Some(editors) = editors.filter(|e| !e.read(cx).dirty(cx).is_empty()) else {
            return run(self, cx);
        };
        let git = cx.entity();
        editors.update(cx, |a, cx| a.save_all_then(move |_, cx| git.update(cx, |g, cx| run(g, cx)), cx));
    }

    pub fn init_repository(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.key.clone() else { return };
        let task = self.backend.call(cx, move |host| async move { vcs::vcs_init(&host, WINDOW, root).await });
        self.exec("Initializing\u{2026}", task, cx, |_, (), _| {});
    }

    pub fn stage(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.after_saving(|this, cx| this.do_stage(paths, cx), cx);
    }

    fn do_stage(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let task = self.backend.call_trusted(cx, move |host| async move { vcs::vcs_stage(&host, WINDOW, paths).await });
        self.exec("Staging\u{2026}", task, cx, |_, (), _| {});
    }

    pub fn unstage(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let task =
            self.backend.call_trusted(cx, move |host| async move { vcs::vcs_unstage(&host, WINDOW, paths).await });
        self.exec("Unstaging\u{2026}", task, cx, |_, (), _| {});
    }

    /// Asks before throwing away the working tree changes of `path`; Cancel changes nothing.
    pub fn confirm_revert(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let untracked = self.untracked().iter().any(|c| c.path.0 == path);
        let name = self
            .changes
            .iter()
            .find(|c| c.path.0 == path)
            .map_or_else(|| path.display().to_string(), |c| c.rel_path.clone());
        let body = if untracked {
            format!("{name} is not tracked by git. Reverting deletes the file; this cannot be undone.")
        } else {
            format!("All uncommitted changes to {name} in the working tree are lost; this cannot be undone.")
        };
        let git = cx.entity();
        let prompt = Prompt {
            title: format!("Revert {name}?"),
            body,
            input: None,
            choices: vec![
                Choice::new("Revert", move |_, _, cx| git.update(cx, |g, cx| g.revert(path, cx))).danger(),
                Choice::cancel(),
            ],
        };
        if let Ok(overlay) = self.workspace.read_with(cx, |w, _| w.overlay().clone()) {
            overlay.update(cx, |o, cx| o.ask(prompt, window, cx));
        }
    }

    fn revert(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let task =
            self.backend.call_trusted(cx, move |host| async move { vcs::vcs_discard(&host, WINDOW, vec![path]).await });
        self.exec("Reverting\u{2026}", task, cx, |_, (), _| {});
    }

    pub fn commit(&mut self, message: String, amend: bool, cx: &mut Context<Self>) {
        if self.commit_block(&message, amend).is_some() {
            return;
        }
        self.after_saving(move |this, cx| this.do_commit(message, amend, cx), cx);
    }

    fn do_commit(&mut self, message: String, amend: bool, cx: &mut Context<Self>) {
        let options = CommitOptions { amend, run_hooks: true, ..Default::default() };
        let task = self
            .backend
            .call_trusted(cx, move |host| async move { vcs::vcs_commit(&host, WINDOW, None, message, options).await });
        self.exec("Committing\u{2026}", task, cx, |this, _, cx| {
            this.log_wanted.then(|| this.load_log(true, cx));
            cx.emit(GitEvent::Committed);
        });
    }

    pub fn checkout(&mut self, branch: String, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        self.after_saving(move |this, cx| this.do_checkout(branch, cx), cx);
    }

    fn do_checkout(&mut self, branch: String, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        let task = self.backend.call_trusted(cx, move |host| async move {
            vcs::vcs_checkout(&host, WINDOW, None, branch, false, None, None).await
        });
        self.exec("Checking out\u{2026}", task, cx, |this, outcome, cx| {
            let text = blocked(&outcome);
            if text.is_empty() {
                this.output.clear();
            } else {
                this.fail(text, cx);
            }
        });
    }

    pub fn create_branch(&mut self, name: String, cx: &mut Context<Self>) {
        let name = name.trim().to_owned();
        if self.busy.is_some() || name.is_empty() {
            return;
        }
        self.after_saving(move |this, cx| this.do_create_branch(name, cx), cx);
    }

    fn do_create_branch(&mut self, name: String, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        let task = self.backend.call_trusted(cx, move |host| async move {
            vcs::vcs_create_branch(&host, WINDOW, None, name, None, true, None, None, None, None).await
        });
        self.exec("Creating the branch\u{2026}", task, cx, |this, made, cx| {
            let text = blocked(&made.checkout);
            if text.is_empty() {
                this.output.clear();
            } else {
                this.fail(text, cx);
            }
        });
    }

    pub fn fetch(&mut self, cx: &mut Context<Self>) {
        self.remote(
            "Fetching\u{2026}",
            RemoteOp::Fetch { background: false, report: false, skip_remotes: Vec::new() },
            cx,
        );
    }

    pub fn pull(&mut self, cx: &mut Context<Self>) {
        self.after_saving(|this, cx| this.do_pull(cx), cx);
    }

    fn do_pull(&mut self, cx: &mut Context<Self>) {
        self.remote("Pulling\u{2026}", RemoteOp::Pull { rebase: false, expected_branch: None }, cx);
    }

    pub fn push(&mut self, cx: &mut Context<Self>) {
        let set_upstream = self.info.as_ref().is_some_and(|i| i.upstream.is_none());
        let op = RemoteOp::Push { force_with_lease: false, set_upstream, tags: None, force: false, no_verify: false };
        self.remote("Pushing\u{2026}", op, cx);
    }

    fn remote(&mut self, label: &str, op: RemoteOp, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        let (tx, mut lines) = futures::channel::mpsc::unbounded::<String>();
        let task = self.backend.call_trusted(cx, move |host| async move {
            let out = Channel::new(move |line: String| {
                tx.unbounded_send(line).ok();
            });
            vcs::vcs_remote(&host, WINDOW, None, RequestId::next(), op, out, None).await.map(|_| ())
        });
        self.progress.clear();
        cx.spawn(async move |this, cx| {
            while let Some(line) = lines.next().await {
                this.update(cx, |this, cx| {
                    this.progress = line.trim().to_owned();
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
        self.exec(label, task, cx, |_, (), _| {});
    }

    pub fn set_mode(&mut self, mode: DiffMode, cx: &mut Context<Self>) {
        self.mode = mode;
        if let Some(diff) = &self.diff {
            diff.state.update(cx, |s, cx| s.set_mode(mode, cx));
        }
        cx.notify();
    }

    pub fn show_file(&mut self, path: PathBuf, staged: bool, cx: &mut Context<Self>) {
        let shown = Shown::File { path: path.clone(), staged };
        self.shown = Some(shown.clone());
        let Some(status) = self.changes.iter().find(|c| c.path.0 == path) else { return };
        let rel = status.rel_path.clone();
        let depth = Path::new(&rel).components().count();
        let base = path.ancestors().nth(depth).unwrap_or(&path).to_path_buf();
        let target = path.clone();
        let task = self.backend.call(cx, move |host| async move {
            let patch = vcs::vcs_diff_text(&host, WINDOW, target.clone(), staged).await?;
            let hunks = if staged {
                Vec::new()
            } else {
                let old = vcs::vcs_file_at(&host, WINDOW, target.clone(), Some(":0".into())).await?.unwrap_or_default();
                let new = std::fs::read_to_string(&target).unwrap_or_default();
                vcs::vcs_diff_hunks(old, new).await
            };
            Ok((patch, hunks))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                if this.shown.as_ref() != Some(&shown) {
                    return;
                }
                match result {
                    Ok((patch, hunks)) => {
                        let stage_path = (!staged).then_some(path);
                        this.set_diff(rel, &patch, base, stage_path, &hunks, cx);
                    }
                    Err(e) => this.output = e.message,
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn reload_diff(&mut self, cx: &mut Context<Self>) {
        if let Some(Shown::File { path, staged }) = self.shown.clone() {
            let listed = self
                .changes
                .iter()
                .any(|c| c.path.0 == path && if staged { c.staged.is_some() } else { c.unstaged.is_some() });
            if listed {
                self.show_file(path, staged, cx);
            } else {
                (self.diff, self.shown) = (None, None);
            }
        }
    }

    fn set_diff(
        &mut self,
        title: String,
        patch: &str,
        base: PathBuf,
        stage_path: Option<PathBuf>,
        line_hunks: &[LineHunk],
        cx: &mut Context<Self>,
    ) {
        let files = DiffFile::parse(patch).unwrap_or_else(|e| {
            self.output = format!("Cannot show the diff: {e}");
            Vec::new()
        });
        let hunks = match (files.first(), &stage_path) {
            (Some(file), Some(_)) => hunk_map(patch, line_hunks, file.path().as_ref()),
            _ => Vec::new(),
        };
        let mode = self.mode;
        let state = cx.new(|cx| DiffState::new(files, cx).with_mode(mode));
        self.diff = Some(DiffView { title, state, base, stage_path, hunks });
    }

    pub fn stage_hunk(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some((path, indices)) =
            self.diff.as_ref().and_then(|d| Some((d.stage_path.clone()?, d.hunks.get(index)?.indices.clone())))
        else {
            return;
        };
        let task = self
            .backend
            .call_trusted(cx, move |host| async move { vcs::vcs_stage_hunks(&host, WINDOW, path, indices).await });
        self.exec("Staging the hunk\u{2026}", task, cx, |_, (), _| {});
    }

    /// Loads the first page of the log, or the next one. A page from before the latest reset is
    /// dropped, and a "load more" asked during a reset runs after it.
    pub fn load_log(&mut self, reset: bool, cx: &mut Context<Self>) {
        self.log_wanted = true;
        let Some((generation, skip)) = self.log_gate.begin(reset, self.log.len() as u32) else { return };
        let query = LogQuery { skip, limit: PAGE, ..Default::default() };
        let task = self.backend.call(cx, move |host| async move { vcs::vcs_log(&host, WINDOW, None, query).await });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                let (landed, more_now) = this.log_gate.finish(generation, reset);
                match (result, landed) {
                    (Ok(page), Landed::Replace) => {
                        this.log_more = page.len() as u32 == PAGE;
                        this.log = page;
                    }
                    (Ok(page), Landed::Append) => {
                        this.log_more = page.len() as u32 == PAGE;
                        this.log.extend(page);
                    }
                    (Err(e), Landed::Replace | Landed::Append) => this.output = e.message,
                    (_, Landed::Drop) => {}
                }
                if more_now {
                    this.load_log(false, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn show_commit(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(base) = self.key.clone() else { return };
        let shown = Shown::Commit(id.clone());
        self.shown = Some(shown.clone());
        let title = self.log.iter().find(|c| c.id == id).map_or_else(|| id.clone(), |c| c.summary.clone());
        let task = self.backend.call_trusted(cx, move |host| async move {
            let source = PatchSource::Commits { commits: vec![id], reverse: false };
            vcs::vcs_create_patch(&host, WINDOW, None, source, None).await
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                if this.shown.as_ref() != Some(&shown) {
                    return;
                }
                match result {
                    Ok(patch) => this.set_diff(title, strip_mail_header(&patch), base, None, &[], cx),
                    Err(e) => this.fail(e.message, cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

/// `format-patch` style output starts with mail headers the diff parser does not know.
fn strip_mail_header(patch: &str) -> &str {
    if patch.starts_with("diff --git") {
        return patch;
    }
    patch.find("\ndiff --git").map_or("", |i| &patch[i + 1..])
}

/// `-a,b +c,d` of a hunk header: the first old line and the new range.
fn parse_header(header: &str) -> Option<(usize, usize, usize)> {
    let mut parts = header.split_whitespace();
    let range = |s: &str| {
        let (start, len) = s.split_once(',').unwrap_or((s, "1"));
        Some((start.parse::<usize>().ok()?, len.parse::<usize>().ok()?))
    };
    let (old, _) = range(parts.next()?.strip_prefix('-')?)?;
    let (new, len) = range(parts.next()?.strip_prefix('+')?)?;
    Some((old, new, len))
}

/// One entry per hunk of `patch` with the backend hunks (which are never merged the way git's
/// context merges them) whose new-side lines fall inside it.
fn hunk_map(patch: &str, line_hunks: &[LineHunk], path: &str) -> Vec<Hunk> {
    patch
        .lines()
        .filter_map(|l| l.strip_prefix("@@ ").and_then(parse_header))
        .map(|(old, new, len)| {
            let (from, to) = (new.saturating_sub(1) as u32, (new.saturating_sub(1) + len) as u32);
            let indices =
                (0..line_hunks.len() as u32).filter(|&i| (from..=to).contains(&line_hunks[i as usize].start)).collect();
            let marker = if len > 0 {
                DiffLinePosition::new(path.to_owned(), DiffSide::Modified, new)
            } else {
                DiffLinePosition::new(path.to_owned(), DiffSide::Original, old)
            };
            Hunk { marker, indices }
        })
        .collect()
}

/// What a checkout that did not simply succeed has to say; empty when it did.
fn blocked(outcome: &CheckoutOutcome) -> String {
    match outcome {
        CheckoutOutcome::Done => String::new(),
        CheckoutOutcome::LocalChanges { files } => format!(
            "Checkout blocked: your local changes to these files would be overwritten. Nothing was changed.\n{}",
            files.join("\n")
        ),
        CheckoutOutcome::UntrackedFiles { files, .. } => format!(
            "Checkout blocked: untracked files would be overwritten or removed. Nothing was changed.\n{}",
            files.join("\n")
        ),
        other => format!("Checkout did not finish cleanly: {other:?}"),
    }
}

/// `2024-05-17` for a Unix time in milliseconds (UTC).
pub fn date(ms: f64) -> String {
    let days = (ms / 86_400_000.0).floor() as i64;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::{Landed, LogGate};
    use core::prelude::v1::test;

    fn line(start: u32) -> LineHunk {
        LineHunk {
            kind: ide_vcs::HunkKind::Modified,
            start,
            lines: 1,
            old_start: start,
            old_lines: 1,
            old_text: String::new(),
        }
    }

    #[test]
    fn dates_are_civil_utc() {
        assert_eq!(date(0.0), "1970-01-01");
        assert_eq!(date(1_715_904_000_000.0), "2024-05-17");
        assert_eq!(date(951_782_400_000.0), "2000-02-29");
    }

    #[test]
    fn header_numbers_default_to_one_line() {
        assert_eq!(parse_header("-3,5 +4 @@ fn x"), Some((3, 4, 1)));
        assert_eq!(parse_header("-0,0 +1,3 @@"), Some((0, 1, 3)));
        assert_eq!(parse_header("nonsense"), None);
    }

    #[test]
    fn backend_hunks_land_in_the_git_hunk_that_covers_them() {
        let patch = "diff --git a/f b/f\n@@ -1,6 +1,6 @@\n x\n@@ -30,5 +30,5 @@\n y\n";
        let hunks = hunk_map(patch, &[line(1), line(3), line(31)], "f");
        assert_eq!(hunks.len(), 2);
        assert_eq!(hunks[0].indices, vec![0, 1]);
        assert_eq!(hunks[1].indices, vec![2]);
    }

    #[test]
    fn mail_headers_are_cut_off() {
        assert_eq!(strip_mail_header("From abc\nSubject: x\n\ndiff --git a/f b/f\n"), "diff --git a/f b/f\n");
        assert_eq!(strip_mail_header("diff --git a/f b/f\n"), "diff --git a/f b/f\n");
    }

    #[test]
    fn a_page_asked_before_a_reset_never_lands_after_it() {
        let mut gate = LogGate::default();
        let (g1, _) = gate.begin(true, 0).unwrap();
        assert_eq!(gate.finish(g1, true), (Landed::Replace, false));
        let (gm, skip) = gate.begin(false, 50).unwrap();
        assert_eq!(skip, 50);
        let (g2, _) = gate.begin(true, 50).unwrap();
        // the old page overtakes the reset: dropped, and asked again after the reset
        assert_eq!(gate.finish(gm, false), (Landed::Drop, false));
        assert_eq!(gate.finish(g2, true), (Landed::Replace, true));
        let (_, skip) = gate.begin(false, 50).unwrap();
        assert_eq!(skip, 50);
    }

    #[test]
    fn a_reset_that_finishes_first_still_gets_its_page() {
        let mut gate = LogGate::default();
        let (g1, _) = gate.begin(true, 0).unwrap();
        gate.finish(g1, true);
        let (gm, _) = gate.begin(false, 50).unwrap();
        let (g2, _) = gate.begin(true, 50).unwrap();
        assert_eq!(gate.finish(g2, true), (Landed::Replace, false));
        assert_eq!(gate.finish(gm, false), (Landed::Drop, true));
    }

    #[test]
    fn more_asked_during_a_reset_waits_and_a_stale_reset_is_dropped() {
        let mut gate = LogGate::default();
        let (g1, _) = gate.begin(true, 0).unwrap();
        let (g2, _) = gate.begin(true, 0).unwrap();
        assert_eq!(gate.begin(false, 0), None);
        assert_eq!(gate.finish(g2, true), (Landed::Replace, true));
        assert_eq!(gate.finish(g1, true), (Landed::Drop, false));
        assert!(gate.begin(false, 50).is_some());
        assert_eq!(gate.begin(false, 50), None);
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Landed {
    Replace,
    Append,
    Drop,
}

/// Orders the pages of the log: replies arrive in any order, only the latest reset and a page
/// that was asked after it may change the list.
#[derive(Default)]
pub struct LogGate {
    generation: u64,
    resetting: bool,
    loading_more: bool,
    queued_more: bool,
}

impl LogGate {
    /// `(generation, skip)` to request, or `None` when the request waits or is a duplicate.
    pub fn begin(&mut self, reset: bool, len: u32) -> Option<(u64, u32)> {
        if reset {
            self.generation += 1;
            self.resetting = true;
            return Some((self.generation, 0));
        }
        if self.resetting {
            self.queued_more = true;
            return None;
        }
        if self.loading_more {
            return None;
        }
        self.loading_more = true;
        Some((self.generation, len))
    }

    /// What to do with the reply, and whether a waiting "load more" can start now.
    pub fn finish(&mut self, generation: u64, reset: bool) -> (Landed, bool) {
        if reset {
            if generation != self.generation {
                return (Landed::Drop, false);
            }
            self.resetting = false;
            return (Landed::Replace, std::mem::take(&mut self.queued_more));
        }
        self.loading_more = false;
        if generation != self.generation {
            // The list was reset while this page was on its way: ask again once it is current.
            self.queued_more |= self.resetting;
            return (Landed::Drop, !self.resetting);
        }
        (Landed::Append, false)
    }
}
