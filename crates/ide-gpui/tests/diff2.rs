//! Diffs of whole commits, branch comparisons, renames, single changes staged from the diff and a finished merge.

mod common;

use common::{Rig, rig};
use gpui_kit::{Entity, Modifiers, TestAppContext};
use ide_gpui::difftab::DiffTab;
use ide_gpui::git::{Git, RepoState};
use std::path::{Path, PathBuf};
use std::process::Command;

fn git_cli(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn wait(rig: &mut Rig, git: &Entity<Git>, what: &str, mut done: impl FnMut(&Git) -> bool) {
    let git = git.clone();
    rig.until(what, |cx| git.read_with(cx, |g, _| g.busy.is_none() && done(g)));
}

fn refresh(rig: &mut Rig, git: &Entity<Git>) {
    rig.cx.update(|_, cx| git.update(cx, |g, cx| g.refresh(cx)));
}

fn lines(n: usize) -> String {
    (1..=n).map(|i| format!("line {i}\n")).collect()
}

/// A trusted repository with `a.txt` (40 lines) and `b.txt` committed.
fn repo(rig: &mut Rig) -> (Entity<Git>, PathBuf) {
    rig.trust();
    let git = rig.ws.read_with(&rig.cx, |w, cx| w.git_bar().read(cx).git().clone());
    wait(rig, &git, "the repository state", |g| g.repo == RepoState::NotRepo);
    rig.cx.update(|_, cx| git.update(cx, |g, cx| g.init_repository(cx)));
    wait(rig, &git, "init", |g| g.repo == RepoState::Repo);
    let dir = rig.project();
    for args in [
        ["config", "user.name", "Tester"],
        ["config", "user.email", "t@example.com"],
        ["config", "commit.gpgsign", "false"],
    ] {
        git_cli(&dir, &args);
    }
    std::fs::write(dir.join("a.txt"), lines(40)).unwrap();
    std::fs::write(dir.join("b.txt"), lines(10)).unwrap();
    git_cli(&dir, &["add", "-A"]);
    git_cli(&dir, &["commit", "-qm", "first"]);
    refresh(rig, &git);
    wait(rig, &git, "a clean tree", |g| g.changes.is_empty() && g.branch_name().is_some());
    (git, dir)
}

fn show_log(rig: &mut Rig, git: &Entity<Git>, select: bool) {
    rig.cx.update(|_, cx| {
        rig.ws.update(cx, |w, cx| {
            w.show_tool(ide_gpui::workspace::ToolId::Git, cx);
            w.git_bar().update(cx, |b, cx| b.toggle(cx));
        });
        git.update(cx, |g, cx| g.load_log(true, cx));
    });
    wait(rig, git, "the log", |g| !g.log.is_empty());
    if select {
        let id = git.read_with(&rig.cx, |g, _| g.log[0].id.clone());
        rig.cx.update(|_, cx| git.update(cx, |g, cx| g.show_commit(id, cx)));
        wait(rig, git, "the files", |g| !g.commit_files.is_empty());
    }
    rig.cx.run_until_parked();
}

fn double_click(rig: &mut Rig, at: gpui_kit::Point<gpui_kit::Pixels>) {
    use gpui_kit::{MouseButton, MouseDownEvent, MouseUpEvent};
    for click_count in [1, 2] {
        rig.cx.simulate_event(MouseDownEvent {
            position: at,
            button: MouseButton::Left,
            modifiers: Modifiers::none(),
            click_count,
            first_mouse: false,
        });
        rig.cx.simulate_event(MouseUpEvent {
            position: at,
            button: MouseButton::Left,
            modifiers: Modifiers::none(),
            click_count,
        });
    }
}

fn diff_tab(rig: &Rig) -> Entity<DiffTab> {
    rig.ws.read_with(&rig.cx, |w, cx| w.editors().read(cx).diff_tab().expect("a diff tab").0)
}

fn loaded(rig: &mut Rig, tab: &Entity<DiffTab>, what: &str) {
    let tab = tab.clone();
    rig.until(what, |cx| tab.read_with(cx, |t, cx| !t.is_loading() && !t.state().read(cx).files().is_empty()));
}

fn click(rig: &mut Rig, selector: &'static str) {
    rig.cx.run_until_parked();
    let at = rig.cx.debug_bounds(selector).unwrap_or_else(|| panic!("no {selector}")).center();
    rig.cx.simulate_click(at, Modifiers::none());
}

#[gpui_kit::test]
fn a_commit_opens_as_one_diff_with_its_file_list_and_next_and_previous_file(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    let (git, dir) = repo(&mut rig);
    std::fs::write(dir.join("a.txt"), lines(41)).unwrap();
    std::fs::write(dir.join("b.txt"), "other\n").unwrap();
    std::fs::write(dir.join("c.txt"), "new\n").unwrap();
    git_cli(&dir, &["add", "-A"]);
    git_cli(&dir, &["commit", "-qm", "three files"]);
    show_log(&mut rig, &git, true);
    let at = rig.cx.debug_bounds("git-details-file-0").expect("the first file").center();
    double_click(&mut rig, at);
    let tab = diff_tab(&rig);
    loaded(&mut rig, &tab, "the first file");
    assert_eq!(
        tab.read_with(&rig.cx, |t, _| (t.files().len(), t.file_index(), t.heading())),
        (3, 0, "a.txt".to_owned())
    );
    for i in 0..3 {
        assert!(
            rig.cx.debug_bounds(Box::leak(format!("diff-file-{i}").into_boxed_str())).is_some(),
            "file {i} is listed"
        );
    }
    assert!(rig.cx.debug_bounds("diff-previous-file").is_some());
    click(&mut rig, "diff-next-file");
    rig.until("the second file", |cx| {
        tab.read_with(cx, |t, cx| t.file_index() == 1 && !t.is_loading() && !t.state().read(cx).files().is_empty())
    });
    assert_eq!(tab.read_with(&rig.cx, |t, _| t.heading()), "b.txt");
    click(&mut rig, "diff-file-2");
    rig.until("the third file", |cx| {
        tab.read_with(cx, |t, cx| {
            t.file_index() == 2
                && !t.is_loading()
                && t.state().read(cx).files().first().is_some_and(|f| f.additions() == 1 && f.deletions() == 0)
        })
    });
    click(&mut rig, "diff-previous-file");
    rig.until("back to the second", |cx| tab.read_with(cx, |t, _| t.file_index() == 1));
}

#[gpui_kit::test]
fn comparing_with_a_branch_lists_the_changed_files_and_opens_their_diff(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    let (git, dir) = repo(&mut rig);
    git_cli(&dir, &["checkout", "-q", "-b", "topic"]);
    std::fs::write(dir.join("a.txt"), lines(41)).unwrap();
    std::fs::write(dir.join("t.txt"), "t\n").unwrap();
    git_cli(&dir, &["add", "-A"]);
    git_cli(&dir, &["commit", "-qm", "on topic"]);
    git_cli(&dir, &["checkout", "-q", "-"]);
    show_log(&mut rig, &git, false);
    refresh(&mut rig, &git);
    wait(&mut rig, &git, "branches", |g| g.branches.iter().any(|b| b.name == "topic"));
    rig.cx.update(|window, cx| git.update(cx, |g, cx| g.compare_with("topic".into(), window, cx)));
    wait(&mut rig, &git, "the comparison", |g| g.compare.is_some() && g.log.len() == 1);
    rig.cx.run_until_parked();
    let bar = rig.cx.debug_bounds("git-range-bar").expect("the comparison bar");
    let button = rig.cx.debug_bounds("git-compare-diff").expect("Show Branch Diff");
    assert!(button.right() <= bar.right(), "the toolbar is not cut: {bar:?} {button:?}");
    click(&mut rig, "git-compare-diff");
    let ws = rig.ws.clone();
    rig.until("the diff tab", |cx| ws.read_with(cx, |w, cx| w.editors().read(cx).diff_tab().is_some()));
    let tab = diff_tab(&rig);
    loaded(&mut rig, &tab, "the first file");
    let names = tab.read_with(&rig.cx, |t, _| {
        t.files().iter().map(|f| f.path.file_name().unwrap().to_string_lossy().into_owned()).collect::<Vec<_>>()
    });
    assert_eq!(names, ["a.txt", "t.txt"]);
    let (add, del) = tab.read_with(&rig.cx, |t, cx| {
        let f = &t.state().read(cx).files()[0];
        (f.additions(), f.deletions())
    });
    assert_eq!((add, del), (0, 1), "from topic to main: the added line is gone");
}

#[gpui_kit::test]
fn a_rename_shows_old_to_new_with_no_changes_when_the_content_is_the_same(cx: &mut TestAppContext) {
    use gpui_kit::component::diff::DiffFileStatus;
    let mut rig = rig(cx);
    let (git, dir) = repo(&mut rig);
    git_cli(&dir, &["mv", "b.txt", "moved.txt"]);
    refresh(&mut rig, &git);
    wait(&mut rig, &git, "the rename", |g| g.changes.iter().any(|c| c.renamed_from.is_some()));
    rig.cx.update(|_, cx| rig.ws.update(cx, |w, cx| w.show_tool(ide_gpui::workspace::ToolId::Commit, cx)));
    rig.cx.run_until_parked();
    assert!(rig.cx.debug_bounds("commit-file-moved.txt").is_some(), "the Commit tree has the row");
    let moved =
        git.read_with(&rig.cx, |g, _| g.changes.iter().find(|c| c.rel_path == "moved.txt").unwrap().path.0.clone());
    rig.cx.update(|_, cx| rig.ws.update(cx, |w, cx| w.open_diff(moved.clone(), cx)));
    let tab = diff_tab(&rig);
    loaded(&mut rig, &tab, "the staged rename");
    assert_eq!(tab.read_with(&rig.cx, |t, _| t.heading()), "b.txt -> moved.txt");
    let (status, adds, dels) = tab.read_with(&rig.cx, |t, cx| {
        let f = &t.state().read(cx).files()[0];
        (f.status(), f.additions(), f.deletions())
    });
    assert_eq!((status, adds, dels), (DiffFileStatus::Renamed, 0, 0), "R100: no content change");

    git_cli(&dir, &["commit", "-qm", "move"]);
    std::fs::write(dir.join("moved.txt"), format!("{}extra\n", lines(10))).unwrap();
    git_cli(&dir, &["commit", "-qam", "edit"]);
    git_cli(&dir, &["mv", "moved.txt", "again.txt"]);
    git_cli(&dir, &["commit", "-qm", "move again"]);
    show_log(&mut rig, &git, true);
    let row = rig.cx.debug_bounds("git-details-file-0").expect("the renamed file");
    double_click(&mut rig, row.center());
    let ws = rig.ws.clone();
    rig.until("the committed rename", |cx| {
        ws.read_with(cx, |w, cx| {
            w.editors().read(cx).diff_tab().is_some_and(|t| t.0.read(cx).heading() == "moved.txt -> again.txt")
        })
    });
    let tab = diff_tab(&rig);
    loaded(&mut rig, &tab, "the committed rename");
    let (status, adds, dels) = tab.read_with(&rig.cx, |t, cx| {
        let f = &t.state().read(cx).files()[0];
        (f.status(), f.additions(), f.deletions())
    });
    assert_eq!((status, adds, dels), (DiffFileStatus::Renamed, 0, 0));
}

#[gpui_kit::test]
fn one_change_of_a_file_is_staged_from_the_diff_and_unstaged_again(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    let (git, dir) = repo(&mut rig);
    let edited: String = (1..=40)
        .map(|i| match i {
            2 => "TWO\n".to_owned(),
            38 => "THIRTY-EIGHT\n".to_owned(),
            _ => format!("line {i}\n"),
        })
        .collect();
    std::fs::write(dir.join("a.txt"), &edited).unwrap();
    refresh(&mut rig, &git);
    wait(&mut rig, &git, "a change", |g| g.unstaged().len() == 1);
    let a = git.read_with(&rig.cx, |g, _| g.changes[0].path.0.clone());
    rig.cx.update(|_, cx| rig.ws.update(cx, |w, cx| w.open_diff(a.clone(), cx)));
    let tab = diff_tab(&rig);
    loaded(&mut rig, &tab, "the diff");
    click(&mut rig, "diff-stage-0");
    wait(&mut rig, &git, "one staged change", |g| g.staged().len() == 1);
    let cached = git_cli(&dir, &["diff", "--cached"]);
    assert!(cached.contains("+TWO") && !cached.contains("THIRTY-EIGHT"), "{cached}");
    assert_eq!(std::fs::read_to_string(&a).unwrap(), edited, "the file itself is untouched");

    rig.until("both parts offered", |cx| rig_has(cx, "diff-staging-staged"));
    click(&mut rig, "diff-staging-staged");
    rig.until("the staged part", |cx| {
        tab.read_with(cx, |t, _| t.staging() == ide_gpui::git::Staging::Staged && !t.is_loading())
    });
    rig.cx.run_until_parked();
    click(&mut rig, "diff-stage-0");
    wait(&mut rig, &git, "unstaged again", |g| g.staged().is_empty());
    assert!(git_cli(&dir, &["diff", "--cached"]).is_empty());
}

fn rig_has(cx: &mut gpui_kit::VisualTestContext, selector: &'static str) -> bool {
    cx.debug_bounds(selector).is_some()
}

fn conflicted(rig: &mut Rig) -> (Entity<Git>, PathBuf) {
    let (git, dir) = repo(rig);
    let base = git.read_with(&rig.cx, |g, _| g.branch_name().unwrap().to_owned());
    git_cli(&dir, &["checkout", "-q", "-b", "side"]);
    let edit = |line: &str| {
        let text: String = (1..=40).map(|i| if i == 5 { format!("{line}\n") } else { format!("line {i}\n") }).collect();
        std::fs::write(dir.join("a.txt"), text).unwrap();
    };
    edit("from side");
    git_cli(&dir, &["commit", "-qam", "side edit"]);
    git_cli(&dir, &["checkout", "-q", &base]);
    edit("from main");
    git_cli(&dir, &["commit", "-qam", "main edit"]);
    let merged = Command::new("git").args(["merge", "side"]).current_dir(&dir).output().unwrap();
    assert!(!merged.status.success());
    git_cli(&dir, &["checkout", "--ours", "a.txt"]);
    git_cli(&dir, &["add", "a.txt"]);
    refresh(rig, &git);
    wait(rig, &git, "the merge state", |g| g.merging() && g.changes.is_empty());
    (git, dir)
}

fn message_of(rig: &Rig) -> String {
    let panel = rig.ws.read_with(&rig.cx, |w, _| w.commit_panel());
    panel.read_with(&rig.cx, |p, cx| p.message().read(cx).value().to_string())
}

#[gpui_kit::test]
fn a_resolved_merge_offers_its_message_and_commits_with_nothing_ticked(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    let (git, dir) = conflicted(&mut rig);
    rig.cx.update(|_, cx| rig.ws.update(cx, |w, cx| w.show_tool(ide_gpui::workspace::ToolId::Commit, cx)));
    let panel = rig.ws.read_with(&rig.cx, |w, _| w.commit_panel());
    rig.until("the prepared message", |cx| {
        panel.read_with(cx, |p, cx| p.message().read(cx).value().contains("Merge branch 'side'"))
    });
    rig.cx.run_until_parked();
    assert!(rig.cx.debug_bounds("commit-merge-banner").is_some());
    assert!(rig.cx.debug_bounds("commit-abort-merge").is_some());
    rig.cx.update(|_, cx| panel.update(cx, |p, cx| p.commit(cx)));
    wait(&mut rig, &git, "the merge commit", |g| !g.merging());
    assert_eq!(git_cli(&dir, &["rev-list", "--parents", "-n1", "HEAD"]).split_whitespace().count(), 3);
    assert!(message_of(&rig).is_empty());
}

#[gpui_kit::test]
fn abort_merge_restores_the_branch(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    let (git, dir) = conflicted(&mut rig);
    let head = git_cli(&dir, &["rev-parse", "HEAD"]);
    rig.cx.update(|_, cx| rig.ws.update(cx, |w, cx| w.show_tool(ide_gpui::workspace::ToolId::Commit, cx)));
    click(&mut rig, "commit-abort-merge");
    wait(&mut rig, &git, "the abort", |g| !g.merging());
    assert_eq!(git_cli(&dir, &["rev-parse", "HEAD"]), head);
    assert!(!dir.join(".git/MERGE_HEAD").exists());
}

#[gpui_kit::test]
fn the_working_tree_side_is_typed_into_saved_and_the_hunks_follow(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    let (git, dir) = repo(&mut rig);
    let edited = lines(40).replacen("line 2\n", "TWO\n", 1);
    std::fs::write(dir.join("a.txt"), &edited).unwrap();
    refresh(&mut rig, &git);
    wait(&mut rig, &git, "a change", |g| g.unstaged().len() == 1);
    let a = git.read_with(&rig.cx, |g, _| g.changes[0].path.0.clone());
    rig.cx.update(|_, cx| rig.ws.update(cx, |w, cx| w.open_diff(a.clone(), cx)));
    let tab = diff_tab(&rig);
    loaded(&mut rig, &tab, "the diff");
    assert!(tab.read_with(&rig.cx, |t, _| t.editable() && !t.is_editing()));
    assert_eq!(tab.read_with(&rig.cx, |t, _| t.marks().len()), 1);

    click(&mut rig, "diff-edit");
    rig.until("the document", |cx| tab.read_with(cx, |t, _| t.doc().is_some()));
    rig.cx.run_until_parked();
    assert!(rig.cx.debug_bounds("diff-editor").is_some(), "the editor sits beside the diff");
    let doc = tab.read_with(&rig.cx, |t, _| t.doc().cloned().unwrap());
    let state = doc.read_with(&rig.cx, |d, _| d.state.clone());
    let end = edited.len();
    rig.cx.update(|window, cx| {
        doc.update(cx, |d, cx| {
            d.state.update(cx, |s, cx| s.set_selected_range(end..end, cx));
            d.request_focus(cx);
        });
        window.refresh();
    });
    rig.cx.run_until_parked();
    rig.cx.simulate_input("ADDED\n");
    rig.cx.run_until_parked();
    let typed = format!("{edited}ADDED\n");
    assert_eq!(state.read_with(&rig.cx, |s, _| s.text().to_string()), typed);
    assert!(doc.read_with(&rig.cx, |d, _| d.is_dirty()), "the open tab is dirty");
    let open = rig.ws.read_with(&rig.cx, |w, cx| w.editors().read(cx).tabs().iter().any(|t| t.read(cx).path == a));
    assert!(open, "the same document is an editor tab");
    rig.until("the hunks follow the typing", |cx| {
        tab.read_with(cx, |t, _| !t.is_loading() && t.marks().len() == 2 && t.sides().is_some_and(|s| s.1 == typed))
    });
    assert_eq!(std::fs::read_to_string(&a).unwrap(), edited, "nothing is written before saving");

    rig.cx.dispatch_action(ide_gpui::workspace::Save);
    rig.until("the file on disk", |_| std::fs::read_to_string(&a).is_ok_and(|t| t == typed));
    wait(&mut rig, &git, "the saved change", |g| g.unstaged().len() == 1);
    rig.until("the hunks after saving", |cx| {
        tab.read_with(cx, |t, _| !t.is_loading() && t.marks().len() == 2 && t.sides().is_some_and(|s| s.1 == typed))
    });
    assert_eq!(git_cli(&dir, &["diff", "--numstat"]), "2\t1\ta.txt\n");
}

#[gpui_kit::test]
fn a_diff_of_a_commit_has_no_editable_side(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    let (git, dir) = repo(&mut rig);
    std::fs::write(dir.join("a.txt"), lines(41)).unwrap();
    git_cli(&dir, &["add", "-A"]);
    git_cli(&dir, &["commit", "-qm", "second"]);
    show_log(&mut rig, &git, true);
    let at = rig.cx.debug_bounds("git-details-file-0").expect("the first file").center();
    double_click(&mut rig, at);
    let tab = diff_tab(&rig);
    loaded(&mut rig, &tab, "the commit diff");
    assert!(!tab.read_with(&rig.cx, |t, _| t.editable()));
    assert!(rig.cx.debug_bounds("diff-edit").is_none());
    rig.cx.update(|window, cx| tab.update(cx, |t, cx| t.set_editing(true, window, cx)));
    assert!(!tab.read_with(&rig.cx, |t, _| t.is_editing()));
}
