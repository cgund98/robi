//! Commit, squash, undo, and the hook gate, against real repositories.

use std::path::{Path, PathBuf};

use robi_core::ids::SessionId;

use super::*;
use crate::agent::worktree::service::tests::build::{git as run_git, harness, repo, row};
use crate::agent::worktree::service::{Preparation, Worktrees};

/// A ready tree with no setup, on a generated branch.
async fn ready(name: &str, table: &str) -> (Worktrees, SessionId, PathBuf) {
    let root = repo(name, table);
    let (worktrees, session) = harness(&root).await;
    worktrees.request(session, None).await.unwrap();
    assert_eq!(worktrees.build(session).await.unwrap(), Preparation::Ready);
    let tree = PathBuf::from(row(&worktrees, session).await.path);
    run_git(&tree, &["config", "user.email", "test@example.com"]);
    run_git(&tree, &["config", "user.name", "Test"]);
    (worktrees, session, tree)
}

fn out(cwd: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .args(args)
        .current_dir(cwd)
        .output()
        .unwrap();
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn subjects(tree: &Path) -> Vec<String> {
    let base = out(tree, &["merge-base", "HEAD", "main"]);
    let base = if base.is_empty() {
        out(tree, &["rev-list", "--max-parents=0", "HEAD"])
    } else {
        base
    };
    out(
        tree,
        &["log", "--reverse", "--format=%s", &format!("{base}..HEAD")],
    )
    .lines()
    .map(str::to_owned)
    .collect()
}

fn commit(message: &str) -> CommitRequest {
    CommitRequest {
        message: message.to_owned(),
        ..Default::default()
    }
}

#[tokio::test]
async fn a_commit_takes_only_the_chosen_paths() {
    let (worktrees, session, tree) = ready("history-paths", "").await;
    std::fs::write(tree.join("a.txt"), "two\n").unwrap();
    std::fs::write(tree.join("b.txt"), "new\n").unwrap();

    let preview = worktrees.history_preview(session).await.unwrap();
    let files: Vec<(&str, &str)> = preview
        .files
        .iter()
        .map(|file| (file.path.as_str(), file.status))
        .collect();
    assert_eq!(files, vec![("a.txt", "modified"), ("b.txt", "untracked")]);
    assert_eq!((preview.insertions, preview.deletions), (2, 1));
    assert_eq!(preview.style, CommitStyle::Stack);

    let outcome = worktrees
        .commit_changes(
            session,
            CommitRequest {
                paths: Some(vec!["b.txt".into()]),
                ..commit("Add b")
            },
        )
        .await
        .unwrap();
    assert!(matches!(outcome, CommitOutcome::Committed { .. }));
    assert_eq!(
        out(&tree, &["show", "--format=", "--name-only", "HEAD"]),
        "b.txt"
    );
    // a.txt is still an uncommitted change.
    assert_eq!(out(&tree, &["status", "--porcelain"]), "M a.txt");
}

#[tokio::test]
async fn a_path_with_no_change_is_refused() {
    let (worktrees, session, tree) = ready("history-unknown-path", "").await;
    std::fs::write(tree.join("a.txt"), "two\n").unwrap();
    let err = worktrees
        .commit_changes(
            session,
            CommitRequest {
                paths: Some(vec!["missing.txt".into()]),
                ..commit("Nope")
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(err, ServiceError::BadRequest(_)), "{err:?}");
}

#[tokio::test]
async fn single_style_folds_a_new_commit_into_the_first_and_can_be_undone() {
    let (worktrees, session, tree) =
        ready("history-single", "[worktrees]\ncommit_style = \"single\"\n").await;
    std::fs::write(tree.join("a.txt"), "two\n").unwrap();
    worktrees
        .commit_changes(session, commit("First"))
        .await
        .unwrap();
    let first = out(&tree, &["rev-parse", "HEAD"]);
    assert!(
        !worktrees.undo_available(session).await,
        "a first commit rewrites nothing"
    );

    std::fs::write(tree.join("a.txt"), "three\n").unwrap();
    worktrees
        .commit_changes(session, commit("First, revised"))
        .await
        .unwrap();
    assert_eq!(subjects(&tree), vec!["First, revised"]);
    assert!(worktrees.undo_available(session).await);

    worktrees.undo_squash(session).await.unwrap();
    assert_eq!(out(&tree, &["rev-parse", "HEAD"]), first);
    // The amended change is uncommitted again, not lost.
    assert_eq!(
        std::fs::read_to_string(tree.join("a.txt")).unwrap(),
        "three\n"
    );
    assert!(!worktrees.undo_available(session).await);
}

#[tokio::test]
async fn a_squash_makes_one_commit_and_undo_puts_the_stack_back() {
    let (worktrees, session, tree) = ready("history-squash", "").await;
    for (text, message) in [("two\n", "Two"), ("three\n", "Three")] {
        std::fs::write(tree.join("a.txt"), text).unwrap();
        worktrees
            .commit_changes(session, commit(message))
            .await
            .unwrap();
    }
    std::fs::write(tree.join("c.txt"), "loose\n").unwrap();
    let before = out(&tree, &["rev-parse", "HEAD"]);

    let preview = worktrees.history_preview(session).await.unwrap();
    let listed: Vec<&str> = preview.commits.iter().map(|c| c.subject.as_str()).collect();
    assert_eq!(listed, vec!["Two", "Three"]);

    let outcome = worktrees
        .squash(
            session,
            SquashRequest {
                message: "Both".into(),
                include_uncommitted: false,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert!(matches!(outcome, CommitOutcome::Committed { .. }));
    assert_eq!(subjects(&tree), vec!["Both"]);
    assert_eq!(
        out(&tree, &["status", "--porcelain"]),
        "?? c.txt",
        "left out"
    );

    worktrees.undo_squash(session).await.unwrap();
    assert_eq!(out(&tree, &["rev-parse", "HEAD"]), before);
    assert_eq!(subjects(&tree), vec!["Two", "Three"]);
}

#[tokio::test]
async fn a_squash_can_take_the_uncommitted_changes_too() {
    let (worktrees, session, tree) = ready("history-squash-dirty", "").await;
    std::fs::write(tree.join("a.txt"), "two\n").unwrap();
    worktrees
        .commit_changes(session, commit("Two"))
        .await
        .unwrap();
    std::fs::write(tree.join("c.txt"), "loose\n").unwrap();
    worktrees
        .squash(
            session,
            SquashRequest {
                message: "All of it".into(),
                include_uncommitted: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(subjects(&tree), vec!["All of it"]);
    assert_eq!(out(&tree, &["status", "--porcelain"]), "");
}

#[tokio::test]
async fn a_squash_can_keep_the_first_commits_whole_message() {
    let (worktrees, session, tree) = ready("history-squash-keep", "").await;
    let preview = worktrees.history_preview(session).await.unwrap();
    assert_eq!(preview.first_message, None, "no commit of its own yet");

    let original = "Fix the login form\n\nThe redirect lost the query string.\n\nRefs: ENG-1";
    for (text, message) in [("two\n", original), ("three\n", "Address comments")] {
        std::fs::write(tree.join("a.txt"), text).unwrap();
        worktrees
            .commit_changes(session, commit(message))
            .await
            .unwrap();
    }
    let preview = worktrees.history_preview(session).await.unwrap();
    assert_eq!(preview.first_message.as_deref(), Some(original));
    assert_eq!(preview.head_message.as_deref(), Some("Address comments"));

    worktrees
        .squash(
            session,
            SquashRequest {
                message: preview.first_message.unwrap(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(subjects(&tree), vec!["Fix the login form"]);
    assert_eq!(out(&tree, &["log", "-1", "--format=%B"]).trim(), original);
}

#[tokio::test]
async fn one_commit_with_nothing_to_fold_is_not_a_squash() {
    let (worktrees, session, tree) = ready("history-squash-one", "").await;
    std::fs::write(tree.join("a.txt"), "two\n").unwrap();
    worktrees
        .commit_changes(session, commit("Two"))
        .await
        .unwrap();
    let err = worktrees
        .squash(
            session,
            SquashRequest {
                message: "Same".into(),
                include_uncommitted: true,
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(err, ServiceError::Conflict(_)), "{err:?}");
}

#[tokio::test]
async fn undo_is_withdrawn_once_the_branch_moves_on() {
    let (worktrees, session, tree) = ready("history-undo-moved", "").await;
    for (text, message) in [("two\n", "Two"), ("three\n", "Three")] {
        std::fs::write(tree.join("a.txt"), text).unwrap();
        worktrees
            .commit_changes(session, commit(message))
            .await
            .unwrap();
    }
    worktrees
        .squash(
            session,
            SquashRequest {
                message: "Both".into(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    std::fs::write(tree.join("a.txt"), "four\n").unwrap();
    worktrees
        .commit_changes(session, commit("Four"))
        .await
        .unwrap();
    assert!(!worktrees.undo_available(session).await);
    assert!(worktrees.undo_squash(session).await.is_err());
}

fn install_hook(root: &Path, name: &str, body: &str) {
    let path = root.join(".git/hooks").join(name);
    std::fs::write(&path, body).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

#[tokio::test]
async fn hooks_wait_for_approval_then_run_and_can_refuse() {
    let (worktrees, session, tree) = ready("history-hooks", "").await;
    let root = PathBuf::from(out(
        &tree,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    ))
    .parent()
    .unwrap()
    .to_path_buf();
    install_hook(
        &root,
        "pre-commit",
        "#!/bin/sh\necho 'lint: a.txt is wrong'\nexit 1\n",
    );
    std::fs::write(tree.join("a.txt"), "two\n").unwrap();

    // Not yet approved: nothing runs.
    let outcome = worktrees
        .commit_changes(session, commit("Two"))
        .await
        .unwrap();
    assert_eq!(
        outcome,
        CommitOutcome::HooksNeedApproval {
            hooks: vec!["pre-commit".into()]
        }
    );
    assert!(
        !worktrees
            .history_preview(session)
            .await
            .unwrap()
            .hooks_approved
    );

    // Approved and run: the hook refuses, and its output comes back.
    let outcome = worktrees
        .commit_changes(
            session,
            CommitRequest {
                approve_hooks: true,
                ..commit("Two")
            },
        )
        .await
        .unwrap();
    let CommitOutcome::Refused { output } = outcome else {
        panic!("expected a refusal, got {outcome:?}");
    };
    assert!(output.contains("lint: a.txt is wrong"), "{output}");
    assert!(
        worktrees
            .history_preview(session)
            .await
            .unwrap()
            .hooks_approved
    );
    assert!(worktrees
        .hook_instruction(session)
        .unwrap()
        .contains("lint: a.txt is wrong"));

    // Skipping the hooks commits.
    let outcome = worktrees
        .commit_changes(
            session,
            CommitRequest {
                hooks: Hooks::Skip,
                ..commit("Two")
            },
        )
        .await
        .unwrap();
    assert!(matches!(outcome, CommitOutcome::Committed { .. }));
    assert!(
        worktrees.hook_instruction(session).is_err(),
        "cleared by the commit"
    );

    // A changed hook is a new digest and asks again.
    install_hook(&root, "pre-commit", "#!/bin/sh\nexit 0\n");
    std::fs::write(tree.join("a.txt"), "three\n").unwrap();
    let outcome = worktrees
        .commit_changes(session, commit("Three"))
        .await
        .unwrap();
    assert!(matches!(outcome, CommitOutcome::HooksNeedApproval { .. }));
}

#[tokio::test]
async fn a_refused_squash_leaves_the_branch_as_it_was() {
    let (worktrees, session, tree) = ready("history-squash-refused", "").await;
    for (text, message) in [("two\n", "Two"), ("three\n", "Three")] {
        std::fs::write(tree.join("a.txt"), text).unwrap();
        worktrees
            .commit_changes(session, commit(message))
            .await
            .unwrap();
    }
    let before = out(&tree, &["rev-parse", "HEAD"]);
    let root = PathBuf::from(out(
        &tree,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    ))
    .parent()
    .unwrap()
    .to_path_buf();
    install_hook(
        &root,
        "commit-msg",
        "#!/bin/sh\necho 'bad message'\nexit 1\n",
    );
    let outcome = worktrees
        .squash(
            session,
            SquashRequest {
                message: "Both".into(),
                approve_hooks: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert!(
        matches!(outcome, CommitOutcome::Refused { .. }),
        "{outcome:?}"
    );
    assert_eq!(out(&tree, &["rev-parse", "HEAD"]), before);
    assert!(!worktrees.undo_available(session).await);
}

#[tokio::test]
async fn the_coauthor_setting_adds_a_trailer() {
    let (worktrees, session, tree) = ready("history-trailer", "").await;
    worktrees
        .settings
        .as_ref()
        .unwrap()
        .set(keys::COMMIT_COAUTHOR_TRAILER, "on".into(), false)
        .await
        .unwrap();
    std::fs::write(tree.join("a.txt"), "two\n").unwrap();
    worktrees
        .commit_changes(session, commit("Two"))
        .await
        .unwrap();
    let body = out(&tree, &["log", "-1", "--format=%B"]);
    assert!(body.ends_with(COAUTHOR_TRAILER), "{body}");
}

#[tokio::test]
async fn the_draft_input_covers_the_old_commit_for_an_amend() {
    let (worktrees, session, tree) =
        ready("history-draft", "[worktrees]\ncommit_style = \"single\"\n").await;
    std::fs::write(tree.join("a.txt"), "two\n").unwrap();
    worktrees
        .commit_changes(session, commit("First"))
        .await
        .unwrap();
    std::fs::write(tree.join("b.txt"), "new\n").unwrap();
    let input = worktrees
        .draft_input(
            session,
            DraftKind::Commit {
                paths: None,
                amend: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(input.replaces, vec!["First"]);
    assert!(input.numstat.contains("a.txt"), "{}", input.numstat);
    assert!(input.numstat.contains("b.txt"), "{}", input.numstat);
    assert_eq!(
        input.recent_subjects.first().map(String::as_str),
        Some("First")
    );
}

#[tokio::test]
async fn nothing_commits_while_a_merge_is_stored() {
    use crate::domain::chat_session::model::{MergeRequest, MergeStrategy};
    let (worktrees, session, tree) = ready("history-blocked", "").await;
    std::fs::write(tree.join("a.txt"), "two\n").unwrap();
    worktrees
        .sessions
        .set_worktree_merge(
            session,
            Some(MergeRequest {
                target: "main".into(),
                from: None,
                from_label: None,
                strategy: MergeStrategy::Rebase,
                message: String::new(),
                remove: false,
                integrated: None,
                check_failed: None,
                sync_ref: None,
                sync_from: None,
            }),
        )
        .await
        .unwrap();
    assert!(worktrees
        .history_preview(session)
        .await
        .unwrap()
        .blocked
        .is_some());
    assert!(worktrees
        .commit_changes(session, commit("Two"))
        .await
        .is_err());
}

/// A ready tree whose main checkout tracks a bare `origin`, and a second
/// clone that pushes to it.
async fn with_origin(name: &str) -> (Worktrees, SessionId, PathBuf, PathBuf) {
    let root = repo(name, "");
    let bare = root.parent().unwrap().join(format!("{name}-origin.git"));
    let other = root.parent().unwrap().join(format!("{name}-other"));
    let _ = std::fs::remove_dir_all(&bare);
    let _ = std::fs::remove_dir_all(&other);
    run_git(
        root.parent().unwrap(),
        &["init", "-q", "--bare", bare.to_str().unwrap()],
    );
    run_git(&root, &["remote", "add", "origin", bare.to_str().unwrap()]);
    let host = out(&root, &["branch", "--show-current"]);
    run_git(&root, &["push", "-q", "-u", "origin", &host]);
    run_git(
        root.parent().unwrap(),
        &[
            "clone",
            "-q",
            bare.to_str().unwrap(),
            other.to_str().unwrap(),
        ],
    );
    run_git(&other, &["config", "user.email", "test@example.com"]);
    run_git(&other, &["config", "user.name", "Test"]);
    let (worktrees, session) = harness(&root).await;
    worktrees.request(session, None).await.unwrap();
    assert_eq!(worktrees.build(session).await.unwrap(), Preparation::Ready);
    let tree = PathBuf::from(row(&worktrees, session).await.path);
    run_git(&tree, &["config", "user.email", "test@example.com"]);
    run_git(&tree, &["config", "user.name", "Test"]);
    (worktrees, session, tree, other)
}

fn push_upstream(other: &Path, file: &str, text: &str) {
    std::fs::write(other.join(file), text).unwrap();
    run_git(other, &["add", file]);
    run_git(other, &["commit", "-qm", &format!("Upstream {file}")]);
    run_git(other, &["push", "-q"]);
}

#[tokio::test]
async fn sync_fetches_the_upstream_and_rebases_the_branch_onto_it() {
    use crate::agent::worktree::merge::MergeStatus;
    let (worktrees, session, tree, other) = with_origin("history-sync").await;
    std::fs::write(tree.join("mine.txt"), "mine\n").unwrap();
    worktrees
        .commit_changes(session, commit("Mine"))
        .await
        .unwrap();
    push_upstream(&other, "theirs.txt", "theirs\n");

    let status = worktrees.sync_start(session).await.unwrap();
    let MergeStatus::Synced { onto, already, .. } = status else {
        panic!("expected a finished sync, got {status:?}");
    };
    assert!(onto.starts_with("origin/"), "{onto}");
    assert!(!already);
    assert!(
        tree.join("theirs.txt").exists(),
        "the upstream commit is under the branch"
    );
    let worktree = row(&worktrees, session).await;
    assert_eq!(worktree.base_ref, onto);
    assert!(worktree.merge.is_none());
    // The branch's own work is still one commit beyond the new base.
    assert_eq!(subjects_since(&tree, &worktree.base), vec!["Mine"]);

    // The shell shows the result as a passing notice; the row keeps no note.
    assert_eq!(worktree.message, None);

    // Again, with nothing new upstream.
    let status = worktrees.sync_start(session).await.unwrap();
    assert!(
        matches!(status, MergeStatus::Synced { already: true, .. }),
        "{status:?}"
    );
}

#[tokio::test]
async fn a_sync_conflict_stops_like_a_merge_and_can_be_aborted() {
    use crate::agent::worktree::merge::MergeStatus;
    let (worktrees, session, tree, other) = with_origin("history-sync-conflict").await;
    std::fs::write(tree.join("a.txt"), "mine\n").unwrap();
    worktrees
        .commit_changes(session, commit("Mine"))
        .await
        .unwrap();
    push_upstream(&other, "a.txt", "theirs\n");
    let before = out(&tree, &["rev-parse", "HEAD"]);

    let status = worktrees.sync_start(session).await.unwrap();
    let MergeStatus::Conflicted { files, .. } = status else {
        panic!("expected a conflict, got {status:?}");
    };
    assert_eq!(files, vec!["a.txt"]);
    let stored = row(&worktrees, session)
        .await
        .merge
        .expect("the sync is stored");
    assert!(stored.is_sync());
    assert!(worktrees
        .history_preview(session)
        .await
        .unwrap()
        .blocked
        .is_some());

    worktrees.merge_abort(session).await.unwrap();
    assert_eq!(out(&tree, &["rev-parse", "HEAD"]), before);
    assert!(row(&worktrees, session).await.merge.is_none());
}

#[tokio::test]
async fn a_resolved_sync_conflict_finishes_without_landing() {
    use crate::agent::worktree::merge::MergeStatus;
    let (worktrees, session, tree, other) = with_origin("history-sync-resolve").await;
    std::fs::write(tree.join("a.txt"), "mine\n").unwrap();
    worktrees
        .commit_changes(session, commit("Mine"))
        .await
        .unwrap();
    push_upstream(&other, "a.txt", "theirs\n");
    let root = out(
        &tree,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    );
    let root = PathBuf::from(root).parent().unwrap().to_path_buf();
    let host_before = out(&root, &["rev-parse", "HEAD"]);

    worktrees.sync_start(session).await.unwrap();
    std::fs::write(tree.join("a.txt"), "both\n").unwrap();
    let status = worktrees.merge_continue(session, false).await.unwrap();
    assert!(matches!(status, MergeStatus::Synced { .. }), "{status:?}");
    assert_eq!(
        std::fs::read_to_string(tree.join("a.txt")).unwrap(),
        "both\n"
    );
    // Nothing landed in the main checkout.
    assert_eq!(out(&root, &["rev-parse", "HEAD"]), host_before);
}

fn subjects_since(tree: &Path, base: &str) -> Vec<String> {
    out(
        tree,
        &["log", "--reverse", "--format=%s", &format!("{base}..HEAD")],
    )
    .lines()
    .map(str::to_owned)
    .collect()
}

/// The session started from `feat`, which was squash-merged into main and
/// deleted. Changing the base to main moves only the session's own commit:
/// `feat`'s commits are not replayed, so there is no add/add conflict.
#[tokio::test]
async fn changing_the_base_moves_only_the_sessions_own_commits() {
    use crate::agent::worktree::merge::MergeStatus;
    let (worktrees, session, tree) = ready("history-change-base", "").await;
    let root = PathBuf::from(
        &worktrees
            .sessions
            .get_chat_session(session)
            .await
            .unwrap()
            .worktree
            .unwrap()
            .path,
    )
    .ancestors()
    .nth(3)
    .unwrap()
    .to_path_buf();
    let host = out(&root, &["branch", "--show-current"]);
    // `feat`, two commits, then the session's tree starts from it.
    run_git(&root, &["checkout", "-qb", "feat"]);
    std::fs::write(root.join("a.txt"), "1\n").unwrap();
    run_git(&root, &["add", "a.txt"]);
    run_git(&root, &["commit", "-qm", "Feat one"]);
    std::fs::write(root.join("a.txt"), "2\n").unwrap();
    run_git(&root, &["commit", "-qam", "Feat two"]);
    let feat = out(&root, &["rev-parse", "HEAD"]);
    run_git(&root, &["checkout", "-q", &host]);
    run_git(&tree, &["reset", "-q", "--hard", &feat]);
    let mut worktree = row(&worktrees, session).await;
    worktree.base = feat.clone();
    worktree.base_ref = "feat".into();
    worktrees
        .sessions
        .set_worktree(session, worktree)
        .await
        .unwrap();
    std::fs::write(tree.join("mine.txt"), "mine\n").unwrap();
    worktrees
        .commit_changes(session, commit("Mine"))
        .await
        .unwrap();
    // Squash-merge `feat` into the host branch and delete it.
    run_git(&root, &["merge", "-q", "--squash", "feat"]);
    run_git(&root, &["commit", "-qm", "Feat (squashed)"]);
    run_git(&root, &["branch", "-qD", "feat"]);

    let status = worktrees
        .sync_onto(session, Some(host.clone()))
        .await
        .unwrap();
    let MergeStatus::Synced { onto, already, .. } = status else {
        panic!("expected a finished sync, got {status:?}");
    };
    assert_eq!(onto, host);
    assert!(!already);
    let worktree = row(&worktrees, session).await;
    assert_eq!(worktree.base_ref, host);
    assert_eq!(subjects_since(&tree, &worktree.base), vec!["Mine"]);
    assert_eq!(std::fs::read_to_string(tree.join("a.txt")).unwrap(), "2\n");
}

#[tokio::test]
async fn changing_the_base_to_an_unknown_branch_is_refused() {
    let (worktrees, session, _tree) = ready("history-change-base-unknown", "").await;
    let err = worktrees
        .sync_onto(session, Some("nope".into()))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("not a branch"), "{err}");
}

/// What an agent does when it resolves a conflict: it edits the marked file,
/// and often others too (a call site, a formatter run, a new test). Continue
/// stages all of it, as `git add` by hand would.
#[tokio::test]
async fn continue_stages_the_agents_other_edits_too() {
    use crate::agent::worktree::merge::MergeStatus;
    let (worktrees, session, tree, other) = with_origin("history-sync-agent-edits").await;
    std::fs::write(tree.join("a.txt"), "mine\n").unwrap();
    std::fs::write(tree.join("c.txt"), "a caller\n").unwrap();
    worktrees
        .commit_changes(session, commit("Mine"))
        .await
        .unwrap();
    push_upstream(&other, "a.txt", "theirs\n");

    worktrees.sync_start(session).await.unwrap();
    std::fs::write(tree.join("a.txt"), "both\n").unwrap();
    std::fs::write(tree.join("b.txt"), "a new test\n").unwrap();
    std::fs::write(tree.join("c.txt"), "a caller, updated\n").unwrap();
    let status = worktrees.merge_continue(session, false).await.unwrap();
    assert!(matches!(status, MergeStatus::Synced { .. }), "{status:?}");
    assert_eq!(out(&tree, &["status", "--porcelain"]), "");
    assert_eq!(out(&tree, &["show", "HEAD:b.txt"]), "a new test");
    assert_eq!(out(&tree, &["show", "HEAD:c.txt"]), "a caller, updated");
}

/// A conflict resolved by deleting the file: `git add <path>` refuses a path
/// that is gone, so the deletion is staged as one.
#[tokio::test]
async fn continue_stages_a_conflicted_file_the_agent_deleted() {
    use crate::agent::worktree::merge::MergeStatus;
    let (worktrees, session, tree, other) = with_origin("history-sync-agent-delete").await;
    std::fs::write(tree.join("a.txt"), "mine\n").unwrap();
    worktrees
        .commit_changes(session, commit("Mine"))
        .await
        .unwrap();
    push_upstream(&other, "a.txt", "theirs\n");

    worktrees.sync_start(session).await.unwrap();
    std::fs::remove_file(tree.join("a.txt")).unwrap();
    let status = worktrees.merge_continue(session, false).await.unwrap();
    assert!(matches!(status, MergeStatus::Synced { .. }), "{status:?}");
    assert_eq!(out(&tree, &["status", "--porcelain"]), "");
}

/// The agent kept the base's side whole, so the session's commit has nothing
/// left: the rebase drops it rather than stopping on "No changes".
#[tokio::test]
async fn continue_drops_a_commit_the_resolution_emptied() {
    use crate::agent::worktree::merge::MergeStatus;
    let (worktrees, session, tree, other) = with_origin("history-sync-agent-empty").await;
    std::fs::write(tree.join("a.txt"), "mine\n").unwrap();
    worktrees
        .commit_changes(session, commit("Mine"))
        .await
        .unwrap();
    push_upstream(&other, "a.txt", "theirs\n");

    worktrees.sync_start(session).await.unwrap();
    std::fs::write(tree.join("a.txt"), "theirs\n").unwrap();
    let status = worktrees.merge_continue(session, false).await.unwrap();
    assert!(matches!(status, MergeStatus::Synced { .. }), "{status:?}");
    assert_eq!(out(&tree, &["status", "--porcelain"]), "");
}

/// The agent ran `git add` itself, against the instruction: nothing is left
/// unmerged, and Continue still finishes.
#[tokio::test]
async fn continue_finishes_after_the_agent_staged_the_files_itself() {
    use crate::agent::worktree::merge::MergeStatus;
    let (worktrees, session, tree, other) = with_origin("history-sync-agent-added").await;
    std::fs::write(tree.join("a.txt"), "mine\n").unwrap();
    worktrees
        .commit_changes(session, commit("Mine"))
        .await
        .unwrap();
    push_upstream(&other, "a.txt", "theirs\n");

    worktrees.sync_start(session).await.unwrap();
    std::fs::write(tree.join("a.txt"), "both\n").unwrap();
    out(&tree, &["add", "a.txt"]);
    let status = worktrees.merge_continue(session, false).await.unwrap();
    assert!(matches!(status, MergeStatus::Synced { .. }), "{status:?}");
}
