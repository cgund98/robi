//! The tree after it is made, against scratch repositories under `target/`:
//! removal that keeps the chat, making a tree again, the list, the idle job,
//! and merging.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use robi_core::ids::SessionId;

use crate::adapters::chat_message::SqliteMessageStore;
use crate::adapters::session_blobs::SessionBlobs;
use crate::agent::worktree::git;
use crate::agent::worktree::jobs::Jobs;
use crate::agent::worktree::lifecycle::SNAPSHOT_SAVED;
use crate::agent::worktree::merge::{MergeOptions, MergeStatus, Side, StartPoint};
use crate::agent::worktree::service::tests::build::{git, harness, repo, row};
use crate::agent::worktree::{paths, Gate, Preparation, Worktrees};
use crate::domain::chat_message::service::ChatMessageService;
use crate::domain::chat_session::cleanup::CleanupProgress;
use crate::domain::chat_session::lease::{
    LeaseError, LeaseGuard, LeaseHolder, Locks, MemoryLocks, Resource, Scope,
};
use crate::domain::chat_session::model::{MergeStrategy, WorktreeState};
use crate::domain::chat_session::service::ChatSessionService;
use crate::domain::settings::keys;
use crate::web_api::chat_session::tests::RecordingRuntime;

fn out(cwd: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .output()
        .unwrap();
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

/// A repository on `main` with a session whose tree is ready.
async fn ready(name: &str) -> (PathBuf, Worktrees, SessionId, PathBuf) {
    let root = repo(name, "[worktrees]\n");
    git(&root, &["branch", "-M", "main"]);
    let (worktrees, session) = harness(&root).await;
    assert_eq!(worktrees.begin(session).await.unwrap(), Gate::Build);
    assert_eq!(worktrees.build(session).await.unwrap(), Preparation::Ready);
    let tree = PathBuf::from(row(&worktrees, session).await.path);
    git(&tree, &["config", "user.email", "test@example.com"]);
    git(&tree, &["config", "user.name", "Test"]);
    (root, worktrees, session, tree)
}

fn commit(dir: &Path, file: &str, text: &str, message: &str) {
    std::fs::write(dir.join(file), text).unwrap();
    git(dir, &["add", file]);
    git(dir, &["commit", "-qm", message]);
}

fn options(target: Option<&str>, remove: bool) -> MergeOptions {
    MergeOptions {
        target: target.map(str::to_owned),
        from: StartPoint::Host,
        strategy: MergeStrategy::Merge,
        message: Some("Land the session".into()),
        remove,
    }
}

#[tokio::test]
async fn removing_keeps_the_chat_and_the_work_and_a_send_brings_both_back() {
    let (root, worktrees, session, tree) = ready("park-and-back").await;
    commit(&tree, "b.txt", "committed\n", "add b");
    let branch_tip = out(&tree, &["rev-parse", "HEAD"]);
    std::fs::write(tree.join("a.txt"), "edited\n").unwrap();
    std::fs::write(tree.join("new.txt"), "untracked\n").unwrap();

    let parked = worktrees.park(session, None).await.unwrap();
    assert!(parked.snapshot.is_some(), "uncommitted work was not saved");
    assert_eq!(parked.uncommitted, 2);
    assert!(!tree.exists(), "the tree is still on disk");
    let removed = row(&worktrees, session).await;
    assert_eq!(removed.state, WorktreeState::Removed);
    assert_eq!(
        out(&root, &["rev-parse", &removed.branch]),
        branch_tip,
        "the snapshot moved the branch"
    );
    let list = worktrees
        .list(
            worktrees
                .sessions
                .get_chat_session(session)
                .await
                .unwrap()
                .workspace_id,
        )
        .await
        .unwrap();
    assert_eq!(list.used, 0, "a removed tree still holds a slot");

    // The next send makes it again, with the work.
    assert_eq!(worktrees.begin(session).await.unwrap(), Gate::Build);
    assert_eq!(worktrees.build(session).await.unwrap(), Preparation::Ready);
    assert_eq!(
        std::fs::read_to_string(tree.join("a.txt")).unwrap(),
        "edited\n"
    );
    assert_eq!(
        std::fs::read_to_string(tree.join("new.txt")).unwrap(),
        "untracked\n"
    );
    assert!(tree.join("b.txt").exists());
    assert_eq!(
        out(&tree, &["rev-parse", "HEAD"]),
        branch_tip,
        "the work was committed"
    );
    let note = worktrees.take_note(session).expect("a note for the model");
    assert!(note.contains("restored"), "{note}");
    assert!(
        out(&root, &["for-each-ref", "refs/robi/snapshots"]).is_empty(),
        "the snapshot ref outlived its restore"
    );
    assert_eq!(row(&worktrees, session).await.state, WorktreeState::Ready);
}

#[tokio::test]
async fn a_tree_deleted_from_disk_is_made_again_on_the_next_send() {
    let (_root, worktrees, session, tree) = ready("missing-tree").await;
    commit(&tree, "b.txt", "committed\n", "add b");
    std::fs::write(tree.join("a.txt"), "lost\n").unwrap();
    std::fs::remove_dir_all(&tree).unwrap();

    assert_eq!(worktrees.begin(session).await.unwrap(), Gate::Build);
    assert_eq!(
        row(&worktrees, session).await.message.as_deref(),
        Some(crate::agent::worktree::service::RECREATING)
    );
    assert_eq!(worktrees.build(session).await.unwrap(), Preparation::Ready);
    assert_ne!(
        row(&worktrees, session).await.message.as_deref(),
        Some(crate::agent::worktree::service::RECREATING)
    );
    assert!(
        tree.join("b.txt").exists(),
        "the branch's commit is not back"
    );
    assert_eq!(
        std::fs::read_to_string(tree.join("a.txt")).unwrap(),
        "one\n"
    );
    // Shown on the row until the held turn takes it, then only in the transcript.
    let shown = row(&worktrees, session).await.message.unwrap();
    let note = worktrees.hand_over_note(session).await.unwrap();
    assert_eq!(shown, note);
    assert!(note.contains("were lost"), "{note}");
    let after = row(&worktrees, session).await;
    assert_eq!(after.state, WorktreeState::Ready);
    assert_eq!(after.message, None, "the note stayed above the composer");
}

#[tokio::test]
async fn a_tree_whose_branch_is_gone_starts_from_its_base_commit() {
    let (root, worktrees, session, tree) = ready("missing-branch").await;
    let branch = row(&worktrees, session).await.branch;
    std::fs::remove_dir_all(&tree).unwrap();
    git(&root, &["worktree", "prune"]);
    git(&root, &["branch", "-D", &branch]);

    assert_eq!(worktrees.begin(session).await.unwrap(), Gate::Build);
    assert_eq!(worktrees.build(session).await.unwrap(), Preparation::Ready);
    assert!(tree.join("a.txt").exists());
    let note = worktrees.take_note(session).unwrap();
    assert!(note.contains("was gone"), "{note}");
}

#[tokio::test]
async fn the_list_reads_each_tree_and_finds_a_leftover_directory() {
    let (root, worktrees, session, tree) = ready("list").await;
    commit(&tree, "b.txt", "b\n", "add b");
    std::fs::write(tree.join("a.txt"), "dirty\n").unwrap();
    commit(&root, "c.txt", "c\n", "host moves on");
    let leftover = root.join(".robi/worktrees/stray");
    std::fs::create_dir_all(&leftover).unwrap();
    let workspace = worktrees
        .sessions
        .get_chat_session(session)
        .await
        .unwrap()
        .workspace_id;

    let list = worktrees.list(workspace).await.unwrap();
    assert!(list.enabled);
    assert_eq!(list.used, 1);
    assert_eq!(list.host_branch.as_deref(), Some("main"));
    let entry = &list.entries[0];
    assert!(entry.on_disk);
    assert_eq!(entry.uncommitted, Some(1));
    assert_eq!(entry.commits, Some(1));
    assert_eq!(entry.behind, Some(1));
    assert!(entry.prune_at.is_some());
    assert_eq!(list.orphans.len(), 1);
    assert_eq!(list.orphans[0].name, "stray");

    assert!(worktrees.remove_orphan(workspace, "../x").await.is_err());
    worktrees.remove_orphan(workspace, "stray").await.unwrap();
    assert!(!leftover.exists());
    assert!(worktrees.list(workspace).await.unwrap().orphans.is_empty());
}

#[tokio::test]
async fn the_list_is_enabled_in_a_repository_with_no_table() {
    let root = repo("list-no-table", "");
    let (worktrees, session) = harness(&root).await;
    let workspace = worktrees
        .sessions
        .get_chat_session(session)
        .await
        .unwrap()
        .workspace_id;

    let list = worktrees.list(workspace).await.unwrap();
    assert!(
        list.enabled,
        "a repository can hold worktrees without a table"
    );
    assert!(list.entries.is_empty());
}

#[tokio::test]
async fn the_idle_job_removes_old_trees_and_skips_busy_ones() {
    let (_root, worktrees, session, tree) = ready("idle").await;
    std::fs::write(tree.join("a.txt"), "keep me\n").unwrap();
    let soon = chrono::Utc::now() + chrono::Duration::days(3);
    assert!(worktrees.prune_idle(soon, &HashSet::new()).await.is_empty());
    let later = chrono::Utc::now() + chrono::Duration::days(20);
    let busy: HashSet<SessionId> = [session].into_iter().collect();
    assert!(worktrees.prune_idle(later, &busy).await.is_empty());

    let pruned = worktrees.prune_idle(later, &HashSet::new()).await;
    assert_eq!(pruned.len(), 1);
    let parked = row(&worktrees, session).await;
    assert_eq!(parked.state, WorktreeState::Removed);
    assert!(parked.message.unwrap().contains("worktree_idle_days"));
    assert!(!tree.exists());
}

#[tokio::test]
async fn idle_days_zero_turns_the_job_off() {
    let (_root, worktrees, _session, tree) = ready("idle-off").await;
    worktrees
        .settings
        .as_ref()
        .unwrap()
        .set(keys::WORKTREE_IDLE_DAYS, "0".into(), false)
        .await
        .unwrap();
    let later = chrono::Utc::now() + chrono::Duration::days(400);
    assert!(worktrees
        .prune_idle(later, &HashSet::new())
        .await
        .is_empty());
    assert!(tree.exists());
}

#[tokio::test]
async fn a_clean_merge_lands_on_the_checked_out_branch_and_removes_the_tree() {
    let (root, worktrees, session, tree) = ready("merge-host").await;
    commit(&tree, "b.txt", "b\n", "add b");
    let branch = row(&worktrees, session).await.branch;

    let preview = worktrees
        .merge_preview(session, None, StartPoint::Host)
        .await
        .unwrap();
    assert_eq!(preview.target, "main");
    assert!(preview.conflicts.is_empty());
    assert_eq!(preview.commits, 1);

    let status = worktrees
        .merge_start(session, options(None, true))
        .await
        .unwrap();
    let MergeStatus::Merged {
        target, removed, ..
    } = status
    else {
        panic!("not merged: {status:?}");
    };
    assert_eq!(target, "main");
    assert!(removed);
    assert!(
        root.join("b.txt").exists(),
        "the host checkout did not get the work"
    );
    assert_eq!(
        out(&root, &["log", "-1", "--format=%s"]),
        "Land the session"
    );
    assert!(!tree.exists());
    assert!(
        out(&root, &["branch", "--list", &branch]).is_empty(),
        "the branch outlived the merge"
    );
    let merged = row(&worktrees, session).await;
    assert_eq!(merged.state, WorktreeState::Merged);
    assert!(merged.message.unwrap().starts_with("merged into main at "));

    // A send after the merge starts from the target, which has the work.
    assert_eq!(worktrees.begin(session).await.unwrap(), Gate::Build);
    assert_eq!(worktrees.build(session).await.unwrap(), Preparation::Ready);
    assert!(tree.join("b.txt").exists());
    assert!(worktrees
        .take_note(session)
        .unwrap()
        .contains("merged work"));
}

#[tokio::test]
async fn a_new_target_is_created_without_touching_the_host_and_the_tree_can_stay() {
    let (root, worktrees, session, tree) = ready("merge-new").await;
    commit(&tree, "b.txt", "b\n", "add b");
    // A dirty host does not matter to a branch it does not have checked out.
    std::fs::write(root.join("a.txt"), "host edit\n").unwrap();

    let preview = worktrees
        .merge_preview(session, Some("feature/ENG-123"), StartPoint::Host)
        .await
        .unwrap();
    assert_eq!(preview.target_status.as_str(), "new");
    assert_eq!(preview.from_label.as_deref(), Some("main"));

    let mut opts = options(Some("feature/ENG-123"), false);
    opts.strategy = MergeStrategy::Squash;
    let status = worktrees.merge_start(session, opts).await.unwrap();
    let MergeStatus::Merged {
        commit: landed,
        removed,
        ..
    } = status
    else {
        panic!("not merged: {status:?}");
    };
    assert!(!removed);
    assert_eq!(out(&root, &["rev-parse", "feature/ENG-123"]), landed);
    assert_eq!(
        std::fs::read_to_string(root.join("a.txt")).unwrap(),
        "host edit\n"
    );
    assert!(!root.join("b.txt").exists(), "the host checkout changed");
    // Kept: the tree is on the landed commit, ready, and holds its slot.
    assert!(tree.exists());
    assert_eq!(out(&tree, &["rev-parse", "HEAD"]), landed);
    let kept = row(&worktrees, session).await;
    assert_eq!(kept.state, WorktreeState::Ready);
    assert!(kept.merge.is_none());

    // A second merge brings only the new work.
    commit(&tree, "c.txt", "c\n", "add c");
    let preview = worktrees
        .merge_preview(session, Some("feature/ENG-123"), StartPoint::Host)
        .await
        .unwrap();
    assert_eq!(preview.target_status.as_str(), "existing");
    assert_eq!(preview.commits, 1);
}

#[tokio::test]
async fn a_conflict_stops_in_the_tree_and_lands_once_resolved() {
    let (root, worktrees, session, tree) = ready("merge-conflict").await;
    commit(&tree, "a.txt", "session\n", "session edit");
    commit(&root, "a.txt", "host\n", "host edit");

    let preview = worktrees
        .merge_preview(session, None, StartPoint::Host)
        .await
        .unwrap();
    assert_eq!(preview.conflicts, vec!["a.txt".to_owned()]);

    let status = worktrees
        .merge_start(session, options(None, true))
        .await
        .unwrap();
    assert_eq!(
        status,
        MergeStatus::Conflicted {
            files: vec!["a.txt".into()],
            rebase: None
        }
    );
    assert_eq!(
        std::fs::read_to_string(root.join("a.txt")).unwrap(),
        "host\n"
    );
    assert!(worktrees
        .merge_instruction(session, crate::agent::worktree::merge::Ask::Resolve)
        .await
        .unwrap()
        .contains("a.txt"));

    // Markers left: continue says it is still conflicted.
    let still = worktrees.merge_continue(session, false).await.unwrap();
    assert!(matches!(still, MergeStatus::Conflicted { .. }));

    // The agent edits the file; robi stages and finishes.
    std::fs::write(tree.join("a.txt"), "both\n").unwrap();
    let status = worktrees.merge_continue(session, false).await.unwrap();
    assert!(matches!(status, MergeStatus::Merged { .. }), "{status:?}");
    assert_eq!(
        std::fs::read_to_string(root.join("a.txt")).unwrap(),
        "both\n"
    );
}

/// The agent's resolution reaches past the conflicted file: a caller it
/// fixed and a test it added land with the merge, not left behind unstaged.
#[tokio::test]
async fn a_resolution_that_edits_other_files_lands_whole() {
    let (root, worktrees, session, tree) = ready("merge-conflict-wide").await;
    commit(&tree, "a.txt", "session\n", "session edit");
    commit(&tree, "c.txt", "caller\n", "caller");
    commit(&root, "a.txt", "host\n", "host edit");
    let status = worktrees
        .merge_start(session, options(None, true))
        .await
        .unwrap();
    assert!(
        matches!(status, MergeStatus::Conflicted { .. }),
        "{status:?}"
    );

    std::fs::write(tree.join("a.txt"), "both\n").unwrap();
    std::fs::write(tree.join("c.txt"), "caller, updated\n").unwrap();
    std::fs::write(tree.join("d.txt"), "a new test\n").unwrap();
    let status = worktrees.merge_continue(session, false).await.unwrap();
    assert!(matches!(status, MergeStatus::Merged { .. }), "{status:?}");
    for (file, text) in [
        ("a.txt", "both\n"),
        ("c.txt", "caller, updated\n"),
        ("d.txt", "a new test\n"),
    ] {
        assert_eq!(
            std::fs::read_to_string(root.join(file)).unwrap(),
            text,
            "{file}"
        );
    }
}

#[tokio::test]
async fn taking_one_side_resolves_a_file() {
    let (root, worktrees, session, _tree) = ready("merge-side").await;
    let tree = PathBuf::from(row(&worktrees, session).await.path);
    commit(&tree, "a.txt", "session\n", "session edit");
    commit(&root, "a.txt", "host\n", "host edit");
    worktrees
        .merge_start(session, options(None, true))
        .await
        .unwrap();
    worktrees
        .merge_take_side(session, "a.txt", Side::Session)
        .await
        .unwrap();
    let status = worktrees.merge_continue(session, false).await.unwrap();
    assert!(matches!(status, MergeStatus::Merged { .. }), "{status:?}");
    assert_eq!(
        std::fs::read_to_string(root.join("a.txt")).unwrap(),
        "session\n"
    );
}

#[tokio::test]
async fn aborting_leaves_the_host_and_no_new_branch() {
    let (root, worktrees, session, tree) = ready("merge-abort").await;
    commit(&tree, "a.txt", "session\n", "session edit");
    commit(&root, "a.txt", "host\n", "host edit");
    let host_tip = out(&root, &["rev-parse", "HEAD"]);
    let status = worktrees
        .merge_start(session, options(Some("feature/new"), true))
        .await
        .unwrap();
    assert!(matches!(status, MergeStatus::Conflicted { .. }));
    assert_eq!(
        worktrees.merge_abort(session).await.unwrap(),
        MergeStatus::Idle
    );
    assert_eq!(out(&root, &["rev-parse", "HEAD"]), host_tip);
    assert!(out(&root, &["branch", "--list", "feature/new"]).is_empty());
    assert!(row(&worktrees, session).await.merge.is_none());
    assert_eq!(
        std::fs::read_to_string(tree.join("a.txt")).unwrap(),
        "session\n"
    );
}

#[tokio::test]
async fn a_dirty_host_file_in_the_merge_blocks_landing_and_one_outside_does_not() {
    let (root, worktrees, session, tree) = ready("merge-dirty-host").await;
    commit(&tree, "a.txt", "session\n", "session edit");
    std::fs::write(root.join("a.txt"), "uncommitted\n").unwrap();
    let status = worktrees
        .merge_start(session, options(None, true))
        .await
        .unwrap();
    let MergeStatus::HostBlocked { files, .. } = status else {
        panic!("not blocked: {status:?}");
    };
    assert_eq!(files, vec!["a.txt".to_owned()]);

    git(&root, &["checkout", "--", "a.txt"]);
    std::fs::write(root.join("other.txt"), "unrelated\n").unwrap();
    let status = worktrees.merge_continue(session, false).await.unwrap();
    assert!(matches!(status, MergeStatus::Merged { .. }), "{status:?}");
}

#[tokio::test]
async fn refused_targets_say_why() {
    let (root, worktrees, session, _tree) = ready("merge-refused").await;
    let branch = row(&worktrees, session).await.branch;
    for (target, expect) in [
        (branch.as_str(), "own branch"),
        ("bad..name", "not a valid branch name"),
    ] {
        let preview = worktrees
            .merge_preview(session, Some(target), StartPoint::Host)
            .await
            .unwrap();
        match preview.target_status {
            crate::agent::worktree::merge::TargetStatus::Refused(reason) => {
                assert!(reason.contains(expect), "{target}: {reason}")
            }
            other => panic!("{target}: {other:?}"),
        }
    }
    // A branch checked out in another worktree is refused with its path.
    let other = root.join("../merge-refused-other");
    let _ = std::fs::remove_dir_all(&other);
    git(
        &root,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "elsewhere",
            other.to_str().unwrap(),
        ],
    );
    let preview = worktrees
        .merge_preview(session, Some("elsewhere"), StartPoint::Host)
        .await
        .unwrap();
    assert_eq!(preview.target_status.as_str(), "refused");
    assert!(preview.checked_out_at.is_some());
    assert!(paths::snapshot_ref(session).starts_with("refs/robi/snapshots/"));
}

#[tokio::test]
async fn a_rebase_replays_the_session_on_a_moved_target_and_fast_forwards() {
    let (root, worktrees, session, tree) = ready("merge-rebase").await;
    commit(&tree, "b.txt", "b\n", "add b");
    commit(&root, "c.txt", "c\n", "host moves on");
    let mut opts = options(Some("release"), true);
    git(&root, &["branch", "release"]);
    opts.strategy = MergeStrategy::Rebase;
    let status = worktrees.merge_start(session, opts).await.unwrap();
    let MergeStatus::Merged { commit: landed, .. } = status else {
        panic!("not merged: {status:?}");
    };
    // Linear: the landed commit's parent is the target's old tip.
    assert_eq!(out(&root, &["rev-parse", "release"]), landed);
    assert_eq!(
        out(&root, &["rev-parse", &format!("{landed}^")]),
        out(&root, &["rev-parse", "main"])
    );
    assert_eq!(
        out(&root, &["rev-list", "--merges", "--count", "release"]),
        "0"
    );
}

#[tokio::test]
async fn a_merge_that_cannot_start_is_not_left_stored() {
    let (_root, worktrees, session, tree) = ready("merge-start-fails").await;
    commit(&tree, "b.txt", "b\n", "add b");
    let workspace = worktrees
        .sessions
        .get_chat_session(session)
        .await
        .unwrap()
        .workspace_id;
    let other = crate::agent::worktree::merge::MergeClaim::take(workspace).unwrap();

    let refused = worktrees.merge_start(session, options(None, true)).await;
    assert!(refused.is_err(), "{refused:?}");
    assert!(
        row(&worktrees, session).await.merge.is_none(),
        "the failed merge stayed stored"
    );

    // Once the other merge is done, the retry is not refused as already running.
    drop(other);
    let status = worktrees
        .merge_start(session, options(None, true))
        .await
        .unwrap();
    assert!(matches!(status, MergeStatus::Merged { .. }), "{status:?}");
}

fn containers_dropped(session: SessionId) -> usize {
    crate::agent::worktree::service::tests::DROPPED_CONTAINERS
        .lock()
        .unwrap()
        .iter()
        .filter(|dropped| **dropped == session)
        .count()
}

#[tokio::test]
async fn the_container_is_dropped_whenever_the_tree_is_made_or_removed() {
    let (_root, worktrees, session, tree) = ready("container-drop").await;
    // Made once by `ready`.
    assert_eq!(containers_dropped(session), 1);

    worktrees.park(session, None).await.unwrap();
    assert_eq!(containers_dropped(session), 2, "not dropped on remove");

    // Made again at the same path: a container from before would mount the
    // deleted directory and fail with `chdir to cwd`.
    assert_eq!(worktrees.begin(session).await.unwrap(), Gate::Build);
    assert_eq!(worktrees.build(session).await.unwrap(), Preparation::Ready);
    assert_eq!(containers_dropped(session), 3, "not dropped on recreate");

    commit(&tree, "b.txt", "b\n", "add b");
    worktrees
        .merge_start(session, options(None, true))
        .await
        .unwrap();
    assert_eq!(
        containers_dropped(session),
        4,
        "not dropped when a merge removes the tree"
    );
}

#[tokio::test]
async fn a_session_created_with_the_worktree_off_never_makes_one() {
    let root = repo("worktree-off", "[worktrees]\n");
    let (worktrees, session) = harness(&root).await;
    worktrees
        .sessions
        .set_worktree(
            session,
            crate::domain::chat_session::model::Worktree::root(
                crate::web_api::chat_session::WORKTREE_OFF.to_owned(),
            ),
        )
        .await
        .unwrap();

    assert_eq!(worktrees.begin(session).await.unwrap(), Gate::Ready);
    assert_eq!(row(&worktrees, session).await.state, WorktreeState::Root);
    assert!(!root
        .join(".robi/worktrees")
        .join(paths::short_id(session))
        .exists());
    let workspace = worktrees
        .sessions
        .get_chat_session(session)
        .await
        .unwrap()
        .workspace_id;
    assert_eq!(worktrees.list(workspace).await.unwrap().used, 0);
}

/// The jobs over a harness, with a runtime that runs nothing.
fn jobs(worktrees: Worktrees) -> (Arc<Worktrees>, Jobs) {
    let worktrees = Arc::new(worktrees);
    let url = format!(
        "sqlite://file:robi-jobs-{}?mode=memory&cache=shared",
        uuid::Uuid::now_v7().simple()
    );
    let pool = Arc::new(
        sqlx::sqlite::SqlitePoolOptions::new()
            .connect_lazy(&url)
            .unwrap(),
    );
    let messages = Arc::new(ChatMessageService {
        namer: None,
        sessions: Arc::clone(&worktrees.sessions),
        runtime: Arc::new(RecordingRuntime::new()),
        store: Arc::new(SqliteMessageStore::new(
            pool,
            SessionBlobs::new(std::env::temp_dir().join("robi-jobs-blobs")),
        )),
        locks: Arc::new(MemoryLocks::new()),
    });
    let jobs = Jobs::new(messages, Some(Arc::clone(&worktrees)));
    (worktrees, jobs)
}

#[tokio::test]
async fn a_removal_job_saves_the_work_and_takes_the_tree() {
    let (root, worktrees, session, tree) = ready("job-remove").await;
    std::fs::write(tree.join("a.txt"), "edited\n").unwrap();
    let (worktrees, jobs) = jobs(worktrees);

    jobs.remove(session).await.unwrap();
    jobs.wait(session).await;

    assert!(!tree.exists());
    assert_eq!(row(&worktrees, session).await.state, WorktreeState::Removed);
    assert!(!out(&root, &["for-each-ref", "refs/robi/snapshots"]).is_empty());
    let again = jobs.remove(session).await.unwrap_err();
    assert!(again.user_message().contains("already removed"), "{again}");
}

#[tokio::test]
async fn a_send_is_refused_while_the_tree_is_being_removed() {
    let (_root, worktrees, session, _tree) = ready("job-send-refused").await;
    worktrees.begin_park(session).await.unwrap();
    assert_eq!(
        row(&worktrees, session).await.state,
        WorktreeState::Removing
    );

    let refused = worktrees.begin(session).await.unwrap_err();
    assert!(
        refused.user_message().contains("being removed"),
        "{refused}"
    );
}

#[tokio::test]
async fn an_interrupted_removal_is_finished_without_snapshotting_a_half_removed_tree() {
    let (root, worktrees, session, tree) = ready("job-resume-remove").await;
    std::fs::write(tree.join("a.txt"), "edited\n").unwrap();
    // As far as an earlier process got: the work saved, then part of the tree
    // deleted.
    worktrees.begin_park(session).await.unwrap();
    git::snapshot(&tree, &paths::snapshot_ref(session))
        .await
        .unwrap();
    worktrees
        .sessions
        .set_worktree_state(
            session,
            WorktreeState::Removing,
            None,
            Some(SNAPSHOT_SAVED.to_owned()),
        )
        .await
        .unwrap();
    let saved = out(&root, &["rev-parse", &paths::snapshot_ref(session)]);
    std::fs::remove_file(tree.join(".git")).unwrap();
    std::fs::remove_file(tree.join("a.txt")).unwrap();
    let (worktrees, jobs) = jobs(worktrees);

    jobs.resume_interrupted().await;
    jobs.wait(session).await;

    assert!(!tree.exists(), "the half-removed tree is still there");
    assert_eq!(row(&worktrees, session).await.state, WorktreeState::Removed);
    assert_eq!(
        out(&root, &["rev-parse", &paths::snapshot_ref(session)]),
        saved,
        "the good snapshot was overwritten"
    );
}

#[tokio::test]
async fn deleting_a_half_removed_tree_keeps_a_branch_with_commits() {
    let (root, worktrees, session, tree) = ready("job-half-delete").await;
    commit(&tree, "b.txt", "committed\n", "add b");
    let worktree = row(&worktrees, session).await;
    std::fs::remove_file(tree.join(".git")).unwrap();

    let removal = worktrees
        .remove(session, &worktree, &root, &CleanupProgress::silent())
        .await
        .unwrap();

    assert!(removal.kept_branch);
    assert!(!tree.exists());
    assert!(!out(&root, &["rev-parse", "--verify", &worktree.branch]).is_empty());
}

#[tokio::test]
async fn an_interrupted_delete_is_finished_at_the_next_start() {
    let (_root, worktrees, session, _tree) = ready("job-resume-delete").await;
    worktrees.sessions.mark_deleting(session).await.unwrap();
    let refused = worktrees.begin(session).await.unwrap_err();
    assert!(
        refused.user_message().contains("being deleted"),
        "{refused}"
    );
    let (worktrees, jobs) = jobs(worktrees);

    jobs.resume_interrupted().await;
    // A second request while it runs is accepted, not refused.
    let _ = jobs.delete(session).await;
    jobs.wait(session).await;

    assert!(worktrees.sessions.get_chat_session(session).await.is_err());
}

/// Held by another process for the first three asks, then free: a restart where
/// the old process is still shutting down. Counts the asks.
struct HeldAtFirst(std::sync::atomic::AtomicUsize);

impl Locks for HeldAtFirst {
    fn try_acquire(&self, resource: &Resource, scope: Scope) -> Result<LeaseGuard, LeaseError> {
        if self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst) < 3 {
            return Err(LeaseError::held(resource, LeaseHolder::new(4812, scope)));
        }
        Ok(LeaseGuard::noop())
    }

    fn holder(&self, _resource: &Resource) -> Option<LeaseHolder> {
        None
    }
}

#[tokio::test]
async fn a_cleanup_still_held_at_startup_is_tried_again() {
    let (_root, mut worktrees, session, _tree) = ready("job-retry").await;
    worktrees.sessions.mark_deleting(session).await.unwrap();
    let sessions = &worktrees.sessions;
    worktrees.sessions = Arc::new(ChatSessionService {
        locks: Arc::new(HeldAtFirst(0.into())),
        repository: Arc::clone(&sessions.repository),
        workspaces: Arc::clone(&sessions.workspaces),
        events: None,
        session_cleaner: None,
    });
    let (worktrees, jobs) = jobs(worktrees);

    jobs.resume_interrupted().await;

    for _ in 0..200 {
        if worktrees.sessions.get_chat_session(session).await.is_err() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("the delete was never resumed");
}
