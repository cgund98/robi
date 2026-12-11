//! Push, open, link, refresh, and the poll, against real repositories with a
//! bare remote, an in-memory store, and the fake forge.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use robi_core::ids::SessionId;

use super::change_request::*;
use crate::agent::forge::fake::FakeForges;
use crate::agent::forge::{ChangeRequest, ChangeRequestState, Project, Unavailable};
use crate::agent::worktree::service::tests::build::{git as run_git, harness, repo, row};
use crate::agent::worktree::service::Preparation;
use crate::domain::change_request::{
    ChangeRequestRecord, ChangeRequestRepository, FeedbackMark, FeedbackMarks,
};
use crate::domain::error::ServiceError;

#[derive(Default)]
struct MemoryRequests {
    rows: Mutex<Vec<ChangeRequestRecord>>,
}

#[async_trait]
impl ChangeRequestRepository for MemoryRequests {
    async fn latest_for(
        &self,
        session: SessionId,
    ) -> Result<Option<ChangeRequestRecord>, ServiceError> {
        let rows = self.rows.lock().unwrap();
        let mut mine = rows.iter().filter(|row| row.session_id == session);
        Ok(mine
            .clone()
            .rev()
            .find(|row| row.state.is_open())
            .or_else(|| mine.next_back())
            .cloned())
    }

    async fn insert(&self, record: &ChangeRequestRecord) -> Result<(), ServiceError> {
        let mut rows = self.rows.lock().unwrap();
        if rows
            .iter()
            .any(|row| row.session_id == record.session_id && row.state.is_open())
        {
            return Err(ServiceError::Conflict("open".into()));
        }
        rows.push(record.clone());
        Ok(())
    }

    async fn update(&self, record: &ChangeRequestRecord) -> Result<(), ServiceError> {
        let mut rows = self.rows.lock().unwrap();
        let row = rows
            .iter_mut()
            .find(|row| row.id == record.id)
            .ok_or_else(|| ServiceError::NotFound(record.id.clone()))?;
        *row = record.clone();
        Ok(())
    }

    async fn open_since(
        &self,
        _since: DateTime<Utc>,
    ) -> Result<Vec<ChangeRequestRecord>, ServiceError> {
        Ok(self
            .rows
            .lock()
            .unwrap()
            .iter()
            .filter(|row| row.state.is_open())
            .cloned()
            .collect())
    }
}

#[derive(Default)]
pub(super) struct MemoryMarks {
    rows: Mutex<Vec<(String, FeedbackMark)>>,
}

#[async_trait]
impl FeedbackMarks for MemoryMarks {
    async fn marks(&self, change_request_id: &str) -> Result<Vec<FeedbackMark>, ServiceError> {
        Ok(self
            .rows
            .lock()
            .unwrap()
            .iter()
            .filter(|(id, _)| id == change_request_id)
            .map(|(_, mark)| mark.clone())
            .collect())
    }

    async fn mark(&self, change_request_id: &str, mark: &FeedbackMark) -> Result<(), ServiceError> {
        let mut rows = self.rows.lock().unwrap();
        rows.retain(|(id, held)| {
            !(id == change_request_id && held.feedback_id == mark.feedback_id)
        });
        rows.push((change_request_id.to_owned(), mark.clone()));
        Ok(())
    }
}

struct Setup {
    requests: ChangeRequests,
    forges: Arc<FakeForges>,
    session: SessionId,
    tree: PathBuf,
    remote: PathBuf,
    branch: String,
}

fn project() -> Project {
    Project {
        host: "github.com".into(),
        path: "acme/app".into(),
    }
}

fn out(cwd: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .args(args)
        .current_dir(cwd)
        .output()
        .unwrap();
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

/// A ready tree whose `origin` reads as github.com/acme/app and pushes to a
/// bare repository beside it.
async fn setup(name: &str, forges: FakeForges) -> Setup {
    let root = repo(&format!("cr-{name}"), "");
    let remote = root.with_file_name(format!("cr-{name}-remote.git"));
    let _ = std::fs::remove_dir_all(&remote);
    run_git(
        root.parent().unwrap(),
        &["init", "-q", "--bare", remote.to_str().unwrap()],
    );
    run_git(
        &root,
        &["remote", "add", "origin", "https://github.com/acme/app.git"],
    );
    run_git(
        &root,
        &["config", "remote.origin.pushurl", remote.to_str().unwrap()],
    );
    let host = out(&root, &["branch", "--show-current"]);
    run_git(&root, &["push", "-q", "origin", &host]);
    let (mut worktrees, session) = harness(&root).await;
    let repo: Arc<dyn ChangeRequestRepository> = Arc::new(MemoryRequests::default());
    worktrees.change_requests = Some(Arc::clone(&repo));
    worktrees.request(session, None).await.unwrap();
    assert_eq!(worktrees.build(session).await.unwrap(), Preparation::Ready);
    let tree = PathBuf::from(row(&worktrees, session).await.path);
    let branch = out(&tree, &["branch", "--show-current"]);
    let forges = Arc::new(forges);
    let requests = ChangeRequests::new(
        Arc::new(worktrees),
        repo,
        Arc::new(MemoryMarks::default()),
        Arc::clone(&forges) as Arc<dyn crate::agent::forge::Forges>,
    );
    Setup {
        requests,
        forges,
        session,
        tree,
        remote,
        branch,
    }
}

fn commit(tree: &Path, file: &str, text: &str) {
    std::fs::write(tree.join(file), text).unwrap();
    run_git(tree, &["add", file]);
    run_git(tree, &["commit", "-qm", &format!("edit {file}")]);
}

fn open(title: &str) -> OpenRequest {
    OpenRequest {
        title: title.into(),
        body: "Why".into(),
        target: None,
        draft: None,
    }
}

#[tokio::test]
async fn push_sends_the_branch_and_tracks_it() {
    let s = setup("push", FakeForges::new()).await;
    commit(&s.tree, "a.txt", "two\n");
    let before = s.requests.status(s.session).await.unwrap();
    assert!(!before.pushed);
    assert_eq!(before.remote.as_deref(), Some("origin"));
    assert_eq!(before.project, Some(project()));

    assert_eq!(
        s.requests.push(s.session, false).await.unwrap(),
        PushOutcome::Pushed
    );
    let after = s.requests.status(s.session).await.unwrap();
    assert!(after.pushed);
    assert_eq!(after.ahead, 0);
    assert_eq!(
        out(
            &s.remote,
            &["rev-parse", &format!("refs/heads/{}", s.branch)]
        ),
        out(&s.tree, &["rev-parse", "HEAD"])
    );
}

#[tokio::test]
async fn push_asks_for_a_commit_first() {
    let s = setup("dirty", FakeForges::new()).await;
    std::fs::write(s.tree.join("a.txt"), "dirty\n").unwrap();
    let err = s.requests.push(s.session, false).await.unwrap_err();
    assert!(
        matches!(&err, ServiceError::Conflict(message) if message.contains("Commit first")),
        "{err:?}"
    );
}

#[tokio::test]
async fn a_rewritten_branch_needs_a_confirmed_force_push() {
    let s = setup("force", FakeForges::new()).await;
    commit(&s.tree, "a.txt", "two\n");
    s.requests.push(s.session, false).await.unwrap();
    run_git(&s.tree, &["commit", "-q", "--amend", "-m", "rewritten"]);

    let outcome = s.requests.push(s.session, false).await.unwrap();
    assert!(
        matches!(&outcome, PushOutcome::NeedsForce(message) if message.contains("rejected")),
        "{outcome:?}"
    );
    assert_eq!(
        s.requests.push(s.session, true).await.unwrap(),
        PushOutcome::Pushed
    );
    assert_eq!(
        out(&s.remote, &["log", "-1", "--format=%s", &s.branch]),
        "rewritten"
    );
}

#[tokio::test]
async fn opening_pushes_then_creates_against_the_base() {
    let s = setup("open", FakeForges::new()).await;
    commit(&s.tree, "a.txt", "two\n");
    let record = s
        .requests
        .open(s.session, open("Retry loop"))
        .await
        .unwrap();
    assert_eq!(record.number, 101);
    assert_eq!(record.state, ChangeRequestState::Open);
    assert_eq!(record.source_branch, s.branch);
    assert_eq!(record.project, "acme/app");
    let created = s.forges.forge.created.lock().unwrap().clone();
    assert_eq!(created.len(), 1);
    assert!(!created[0].draft, "drafts are off by default");
    let status = s.requests.status(s.session).await.unwrap();
    assert!(status.pushed, "opening pushed first");
    assert_eq!(created[0].target, status.default_target);
    assert_eq!(status.record, Some(record));

    let again = s.requests.open(s.session, open("Again")).await.unwrap_err();
    assert!(matches!(again, ServiceError::Conflict(_)));
}

#[tokio::test]
async fn opening_links_a_pull_request_that_already_exists() {
    let s = setup("exists", FakeForges::new()).await;
    commit(&s.tree, "a.txt", "two\n");
    s.requests.push(s.session, false).await.unwrap();
    s.forges.forge.add(
        &project(),
        ChangeRequest {
            number: 7,
            url: "https://github.com/acme/app/pull/7".into(),
            state: ChangeRequestState::Open,
            source: s.branch.clone(),
            target: "main".into(),
            title: "By hand".into(),
        },
    );
    let record = s.requests.open(s.session, open("Mine")).await.unwrap();
    assert_eq!((record.number, record.title.as_str()), (7, "By hand"));
    assert!(s.forges.forge.created.lock().unwrap().is_empty());
}

#[tokio::test]
async fn link_checks_the_branch_and_refresh_follows_the_state() {
    let s = setup("link", FakeForges::new()).await;
    let pull = |number: u64, source: &str| ChangeRequest {
        number,
        url: format!("https://github.com/acme/app/pull/{number}"),
        state: ChangeRequestState::Open,
        source: source.into(),
        target: "main".into(),
        title: "T".into(),
    };
    s.forges.forge.add(&project(), pull(8, "someone-else"));
    s.forges.forge.add(&project(), pull(9, &s.branch));

    let wrong = s.requests.link(s.session, "#8").await.unwrap_err();
    assert!(matches!(wrong, ServiceError::BadRequest(_)), "{wrong:?}");
    let linked = s
        .requests
        .link(s.session, "https://github.com/acme/app/pull/9")
        .await
        .unwrap();
    assert_eq!(linked.number, 9);

    s.forges.forge.set_state(9, ChangeRequestState::Merged);
    let status = s.requests.refresh(s.session).await.unwrap();
    assert_eq!(
        status.record.map(|record| record.state),
        Some(ChangeRequestState::Merged)
    );
    let block = s.requests.worktrees.prompt_block(s.session).await.unwrap();
    assert!(
        !block.contains("pull request:"),
        "a merged request is not open: {block}"
    );
}

#[tokio::test]
async fn refresh_adopts_an_open_pull_request_on_a_pushed_branch() {
    let s = setup("adopt", FakeForges::new()).await;
    commit(&s.tree, "a.txt", "two\n");
    s.requests.push(s.session, false).await.unwrap();
    s.forges.forge.add(
        &project(),
        ChangeRequest {
            number: 12,
            url: "https://github.com/acme/app/pull/12".into(),
            state: ChangeRequestState::Draft,
            source: s.branch.clone(),
            target: "main".into(),
            title: "Draft".into(),
        },
    );
    let status = s.requests.refresh(s.session).await.unwrap();
    assert_eq!(status.record.map(|record| record.number), Some(12));
    let block = s.requests.worktrees.prompt_block(s.session).await.unwrap();
    assert!(block.contains(&format!("Branch: {}", s.branch)), "{block}");
    assert!(block.contains("Open pull request: #12 https://github.com/acme/app/pull/12"));
    assert!(block.contains("Do not run `git commit`, `git push`"));
}

#[tokio::test]
async fn removing_after_the_merge_deletes_the_pushed_branch() {
    let s = setup("cleanup", FakeForges::new()).await;
    commit(&s.tree, "a.txt", "two\n");
    s.requests.open(s.session, open("Merge me")).await.unwrap();
    s.forges.forge.set_state(101, ChangeRequestState::Merged);
    s.requests.refresh(s.session).await.unwrap();

    let worktrees = &s.requests.worktrees;
    let worktree = row(worktrees, s.session).await;
    let common = out(
        &s.tree,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    );
    let root = Path::new(&common).parent().unwrap().to_path_buf();
    let removal = worktrees
        .remove(
            s.session,
            &worktree,
            &root,
            &crate::domain::chat_session::cleanup::CleanupProgress::silent(),
        )
        .await
        .unwrap();
    assert!(!removal.kept_branch, "{removal:?}");
    assert_eq!(out(&root, &["branch", "--list", &s.branch]), "");
}

#[tokio::test]
async fn the_poll_writes_new_states_back() {
    let s = setup("poll", FakeForges::new()).await;
    commit(&s.tree, "a.txt", "two\n");
    s.requests.open(s.session, open("Poll me")).await.unwrap();
    assert_eq!(s.requests.poll_once().await, 0, "nothing changed yet");
    s.forges.forge.set_state(101, ChangeRequestState::Closed);
    assert_eq!(s.requests.poll_once().await, 1);
    let status = s.requests.status(s.session).await.unwrap();
    assert_eq!(
        status.record.map(|record| record.state),
        Some(ChangeRequestState::Closed)
    );
}

#[tokio::test]
async fn without_gh_push_works_and_opening_says_how_to_fix_it() {
    let mut forges = FakeForges::new();
    forges.unavailable = Some(Unavailable {
        reason: "gh is not signed in to github.com".into(),
        fix: Some("gh auth login --hostname github.com".into()),
    });
    let s = setup("nogh", forges).await;
    commit(&s.tree, "a.txt", "two\n");
    let status = s.requests.status(s.session).await.unwrap();
    assert_eq!(status.forge, None);
    assert!(status.unavailable.is_some());
    assert_eq!(
        s.requests.push(s.session, false).await.unwrap(),
        PushOutcome::Pushed
    );
    let err = s.requests.open(s.session, open("T")).await.unwrap_err();
    assert!(
        matches!(&err, ServiceError::Conflict(message) if message.contains("gh auth login")),
        "{err:?}"
    );
}

#[tokio::test]
async fn the_draft_input_reads_commits_template_and_ticket() {
    let s = setup("draft", FakeForges::new()).await;
    std::fs::create_dir_all(s.tree.join(".github")).unwrap();
    std::fs::write(
        s.tree.join(".github/pull_request_template.md"),
        "## Summary\n",
    )
    .unwrap();
    run_git(&s.tree, &["add", ".github"]);
    run_git(&s.tree, &["commit", "-qm", "Add the template"]);
    commit(&s.tree, "a.txt", "two\n");
    let input = s.requests.draft_input(s.session).await.unwrap();
    assert_eq!(input.template.as_deref(), Some("## Summary"));
    assert_eq!(input.commits, vec!["Add the template", "edit a.txt"]);
    assert!(input.diffstat.contains("a.txt"));
}

#[test]
fn references_read_as_numbers() {
    let project = project();
    assert_eq!(parse_reference("12", &project), Ok(12));
    assert_eq!(parse_reference("#12", &project), Ok(12));
    assert_eq!(
        parse_reference("https://github.com/acme/app/pull/12/files", &project),
        Ok(12)
    );
    assert!(parse_reference("https://github.com/other/app/pull/12", &project).is_err());
    assert!(parse_reference("twelve", &project).is_err());
}

#[test]
fn ticket_keys_come_from_the_branch_name() {
    assert_eq!(ticket_key("ENG-123-retry").as_deref(), Some("ENG-123"));
    assert_eq!(ticket_key("callum/eng-42_fix").as_deref(), Some("ENG-42"));
    assert_eq!(ticket_key("ENG-123").as_deref(), Some("ENG-123"));
    assert_eq!(ticket_key("fix-the-parser"), None);
    assert_eq!(ticket_key("robi/quiet-otter"), None);
}

#[tokio::test]
async fn feedback_is_read_addressed_and_dismissed() {
    use crate::agent::worktree::feedback::tests::{check, thread};
    let s = setup("feedback", FakeForges::new()).await;
    commit(&s.tree, "a.txt", "two\n");
    let record = s
        .requests
        .open(s.session, open("Retry loop"))
        .await
        .unwrap();
    let forge = &s.forges.forge;
    forge.add_feedback(record.number, thread("PRRT_a", "src/retry.rs", 40));
    forge.add_feedback(record.number, check("check:555", Some(555)));
    forge.add_feedback(record.number, thread("PRRT_b", "src/other.rs", 1));
    forge
        .logs
        .lock()
        .unwrap()
        .push((555, "build\nerror: could not compile `app`\n".into()));

    // Nothing read yet: the window bar has no count.
    assert_eq!(
        s.requests.status(s.session).await.unwrap().feedback_new,
        None
    );
    let view = s.requests.feedback(s.session).await.unwrap();
    assert_eq!(view.number, record.number);
    assert_eq!(view.new_count, 3);
    assert_eq!(
        s.requests.status(s.session).await.unwrap().feedback_new,
        Some(3)
    );

    let (text, addressing) = s
        .requests
        .address_feedback(s.session, &["check:555".into(), "PRRT_a".into()])
        .await
        .unwrap();
    // Threads before checks, whatever order they were picked in.
    let thread_at = text.find("id=\"PRRT_a\"").unwrap();
    let check_at = text.find("id=\"check:555\"").unwrap();
    assert!(thread_at < check_at);
    assert!(text.contains("error: could not compile `app`"));
    assert!(!text.contains("PRRT_b"));
    let view = s.requests.addressed(addressing).await.unwrap();
    assert_eq!(view.new_count, 1);

    let view = s
        .requests
        .dismiss_feedback(s.session, &["PRRT_b".into()])
        .await
        .unwrap();
    assert_eq!(view.new_count, 0);
    assert_eq!(
        s.requests.status(s.session).await.unwrap().feedback_new,
        Some(0)
    );

    let gone = s
        .requests
        .address_feedback(s.session, &["PRRT_gone".into()])
        .await
        .unwrap_err();
    assert!(matches!(gone, ServiceError::Conflict(ref message) if message.contains("no longer")));
}

#[tokio::test]
async fn the_poll_counts_new_feedback() {
    use crate::agent::worktree::feedback::tests::thread;
    let s = setup("feedback-poll", FakeForges::new()).await;
    commit(&s.tree, "a.txt", "two\n");
    let record = s
        .requests
        .open(s.session, open("Retry loop"))
        .await
        .unwrap();
    assert_eq!(s.requests.poll_once().await, 0, "nothing to count yet");
    assert_eq!(
        s.requests.status(s.session).await.unwrap().feedback_new,
        Some(0)
    );
    s.forges
        .forge
        .add_feedback(record.number, thread("PRRT_a", "src/retry.rs", 40));
    assert_eq!(s.requests.poll_once().await, 1);
    assert_eq!(
        s.requests.status(s.session).await.unwrap().feedback_new,
        Some(1)
    );
    assert_eq!(
        s.requests.poll_once().await,
        0,
        "no change, no announcement"
    );
}

#[tokio::test]
async fn feedback_needs_an_open_pull_request() {
    let s = setup("feedback-none", FakeForges::new()).await;
    let err = s.requests.feedback(s.session).await.unwrap_err();
    assert!(
        matches!(err, ServiceError::Conflict(ref message) if message.contains("no open pull request"))
    );
}
