//! Push a session's branch and open, link, and follow its change request.
//!
//! The design is docs/src/design/workspace/change-requests.md. The rule is the
//! merge flow's: robi does git and talks to the forge, the agent edits files,
//! and every step here is a button the user presses. Push runs on the host
//! with git's own credentials, so it works without `gh`; the forge calls need
//! `gh` signed in to the remote's host.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, Utc};
use robi_core::ids::SessionId;

use crate::agent::forge::remote::parse_remote_url;
use crate::agent::forge::template::find_template;
use crate::agent::forge::{
    ChangeRequest, Forge, ForgeError, ForgeKind, Forges, NewChangeRequest, Project, Unavailable,
};
use crate::agent::worktree::git;
use crate::agent::worktree::history::history_blocked;
use crate::agent::worktree::merge::Context;
use crate::agent::worktree::service::Worktrees;
use crate::domain::change_request::{ChangeRequestRecord, ChangeRequestRepository, FeedbackMarks};
use crate::domain::chat_session::lease::{Resource, Scope};
use crate::domain::error::ServiceError;
use crate::domain::settings::keys;

/// How far back the poll looks: sessions used in the last day.
const POLL_WINDOW: chrono::Duration = chrono::Duration::days(1);

/// How often the poll loop wakes to read the interval when the poll is off.
const POLL_IDLE_CHECK: Duration = Duration::from_secs(60);

/// The most commits the drafter reads.
const DRAFT_COMMITS: usize = 30;

/// What the branch menu and the window bar need.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeRequestStatus {
    pub branch: String,
    /// The remote a push goes to. `None` when the repository has none.
    pub remote: Option<String>,
    /// The forge the remote is on, when `gh` can reach it.
    pub forge: Option<ForgeKind>,
    pub project: Option<Project>,
    /// Why the pull request actions are off. Push still works.
    pub unavailable: Option<Unavailable>,
    /// The branch exists on the remote.
    pub pushed: bool,
    /// Local commits the remote branch does not have.
    pub ahead: usize,
    /// Files changed and not committed: push asks for a commit first.
    pub uncommitted: usize,
    /// The target a new pull request defaults to.
    pub default_target: String,
    pub draft_default: bool,
    /// The session's latest change request, open or not.
    pub record: Option<ChangeRequestRecord>,
    /// New, unresolved review feedback on the open request, as last read.
    /// `None` until the feedback has been read in this process.
    pub feedback_new: Option<usize>,
}

/// How a push ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PushOutcome {
    Pushed,
    /// The remote has commits the branch does not; a force push would drop
    /// them. Carries git's words.
    NeedsForce(String),
}

/// What **Open pull request** sends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenRequest {
    pub title: String,
    pub body: String,
    pub target: Option<String>,
    pub draft: Option<bool>,
}

/// What the pull request drafter reads.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ChangeRequestDraftInput {
    pub branch: String,
    pub target: String,
    /// The repository's template, which the body fills.
    pub template: Option<String>,
    /// Each commit's message beyond the base, oldest first.
    pub commits: Vec<String>,
    /// `git diff --stat` from the base.
    pub diffstat: String,
    /// The ticket key in the branch name and its link, when the setting has a
    /// URL pattern.
    pub ticket: Option<(String, Option<String>)>,
}

/// Where the branch lives on the remote, read once per call.
struct Place {
    ctx: Context,
    branch: String,
    remote: Option<String>,
    /// `<remote>/<branch>` when it exists locally as a remote-tracking ref.
    tracking: Option<String>,
}

pub struct ChangeRequests {
    pub worktrees: Arc<Worktrees>,
    pub repo: Arc<dyn ChangeRequestRepository>,
    /// What the user did with each piece of review feedback.
    pub marks: Arc<dyn FeedbackMarks>,
    pub forges: Arc<dyn Forges>,
    /// The poll waits until this time after the forge rate limited it.
    backoff: Mutex<Option<DateTime<Utc>>>,
    /// New feedback per session, as last read: the window bar's count.
    pub(super) feedback_counts: Mutex<HashMap<SessionId, usize>>,
}

impl ChangeRequests {
    pub fn new(
        worktrees: Arc<Worktrees>,
        repo: Arc<dyn ChangeRequestRepository>,
        marks: Arc<dyn FeedbackMarks>,
        forges: Arc<dyn Forges>,
    ) -> Self {
        Self {
            worktrees,
            repo,
            marks,
            forges,
            backoff: Mutex::new(None),
            feedback_counts: Mutex::new(HashMap::new()),
        }
    }

    /// The branch's place on the remote and the session's change request.
    /// Reads the forge only to learn whether `gh` can reach it.
    pub async fn status(&self, session: SessionId) -> Result<ChangeRequestStatus, ServiceError> {
        let place = self.place(session).await?;
        let record = self.repo.latest_for(session).await?;
        let (project, connected) = self.forge_for(&place).await;
        let (forge, unavailable) = match connected {
            Some(Ok(forge)) => (Some(forge.kind()), None),
            Some(Err(unavailable)) => (None, Some(unavailable)),
            None => (
                None,
                Some(Unavailable {
                    reason: match &place.remote {
                        Some(remote) => format!("the remote {remote} is not on a known forge"),
                        None => "this repository has no remote".into(),
                    },
                    fix: None,
                }),
            ),
        };
        let ahead = match &place.tracking {
            Some(tracking) => git::ahead_of(&place.ctx.tree, tracking)
                .await
                .unwrap_or_default(),
            None => 0,
        };
        let uncommitted = git::dirty_files(&place.ctx.tree)
            .await
            .map(|files| files.len())
            .unwrap_or_default();
        Ok(ChangeRequestStatus {
            default_target: self.default_target(&place).await,
            draft_default: self
                .worktrees
                .setting(keys::CHANGE_REQUEST_DRAFT_DEFAULT)
                .await
                .as_deref()
                == Some("on"),
            pushed: place.tracking.is_some(),
            branch: place.branch,
            remote: place.remote,
            forge,
            project,
            unavailable,
            ahead,
            uncommitted,
            feedback_new: record
                .as_ref()
                .filter(|record| record.state.is_open())
                .and_then(|_| {
                    self.feedback_counts
                        .lock()
                        .expect("counts")
                        .get(&session)
                        .copied()
                }),
            record,
        })
    }

    /// `git push -u <remote> <branch>`, or with `--force-with-lease
    /// --force-if-includes` when the user confirmed a force push for this one
    /// push. The tree must be clean.
    pub async fn push(&self, session: SessionId, force: bool) -> Result<PushOutcome, ServiceError> {
        let place = self.place(session).await?;
        if let Some(reason) = history_blocked(&place.ctx).await {
            return Err(ServiceError::Conflict(reason));
        }
        let dirty = git::dirty_files(&place.ctx.tree)
            .await
            .map_err(ServiceError::Conflict)?;
        if !dirty.is_empty() {
            return Err(ServiceError::Conflict(format!(
                "{} uncommitted {}. Commit first, then push",
                dirty.len(),
                if dirty.len() == 1 { "file" } else { "files" }
            )));
        }
        let remote = place.remote.clone().ok_or_else(|| {
            ServiceError::Conflict("this repository has no remote to push to".into())
        })?;
        match git::push(&place.ctx.tree, &remote, &place.branch, force)
            .await
            .map_err(ServiceError::Conflict)?
        {
            git::Pushed::Done => {}
            git::Pushed::NotFastForward(message) => return Ok(PushOutcome::NeedsForce(message)),
            git::Pushed::StaleLease(message) => {
                return Err(ServiceError::Conflict(format!(
                    "the remote branch moved since robi last saw it, so the force push was refused. Push again to see what changed.\n{message}"
                )))
            }
        }
        // A pushed squash is shared now: undoing it would need another force.
        git::forget_undo(&place.ctx.tree, session).await;
        tracing::info!(%session, %remote, force, "branch pushed");
        let record = self.sync_record(session).await;
        self.announce(session, record.as_ref());
        Ok(PushOutcome::Pushed)
    }

    /// Push if the remote is behind, then link the branch's open pull request
    /// or open a new one.
    pub async fn open(
        &self,
        session: SessionId,
        request: OpenRequest,
    ) -> Result<ChangeRequestRecord, ServiceError> {
        let title = request.title.trim().to_owned();
        if title.is_empty() {
            return Err(ServiceError::BadRequest("write a title".into()));
        }
        if self.open_record(session).await?.is_some() {
            return Err(ServiceError::Conflict(
                "this chat already has an open pull request".into(),
            ));
        }
        let place = self.place(session).await?;
        let (project, forge) = self.connected(&place).await?;
        let needs_push = match &place.tracking {
            None => true,
            Some(tracking) => git::ahead_of(&place.ctx.tree, tracking)
                .await
                .is_none_or(|ahead| ahead > 0),
        };
        if needs_push {
            if let PushOutcome::NeedsForce(_) = self.push(session, false).await? {
                return Err(ServiceError::Conflict(
                    "the remote branch has commits this branch does not. Push with force first, then open the pull request".into(),
                ));
            }
        }
        let pull = match forge
            .find_open(&project, &place.branch)
            .await
            .map_err(forge_error)?
        {
            Some(pull) => pull,
            None => {
                let target = match request.target.map(|target| target.trim().to_owned()) {
                    Some(target) if !target.is_empty() => target,
                    _ => self.default_target(&place).await,
                };
                let draft = match request.draft {
                    Some(draft) => draft,
                    None => {
                        self.worktrees
                            .setting(keys::CHANGE_REQUEST_DRAFT_DEFAULT)
                            .await
                            .as_deref()
                            == Some("on")
                    }
                };
                forge
                    .create(
                        &project,
                        NewChangeRequest {
                            source: place.branch.clone(),
                            target,
                            title,
                            body: request.body.trim().to_owned(),
                            draft,
                        },
                    )
                    .await
                    .map_err(forge_error)?
            }
        };
        self.store(session, &place, &project, forge.kind(), pull)
            .await
    }

    /// Link a pull request the user names by URL, `#123`, or `123`. It must be
    /// for this branch.
    pub async fn link(
        &self,
        session: SessionId,
        reference: &str,
    ) -> Result<ChangeRequestRecord, ServiceError> {
        if self.open_record(session).await?.is_some() {
            return Err(ServiceError::Conflict(
                "this chat already has an open pull request".into(),
            ));
        }
        let place = self.place(session).await?;
        let (project, forge) = self.connected(&place).await?;
        let number = parse_reference(reference, &project).map_err(ServiceError::BadRequest)?;
        let pull = forge.get(&project, number).await.map_err(forge_error)?;
        if pull.source != place.branch {
            return Err(ServiceError::BadRequest(format!(
                "pull request #{number} is for the branch {}, not {}",
                pull.source, place.branch
            )));
        }
        self.store(session, &place, &project, forge.kind(), pull)
            .await
    }

    /// Ask the forge for the request's state now. With no request stored, look
    /// for an open one on the branch and link it: a tree made on a branch that
    /// already has a pull request picks it up.
    pub async fn refresh(&self, session: SessionId) -> Result<ChangeRequestStatus, ServiceError> {
        let record = self.sync_record(session).await;
        self.announce(session, record.as_ref());
        self.status(session).await
    }

    /// What the pull request drafter reads.
    pub async fn draft_input(
        &self,
        session: SessionId,
    ) -> Result<ChangeRequestDraftInput, ServiceError> {
        let place = self.place(session).await?;
        let base = self.worktrees.squash_base(&place.ctx).await?;
        let mut commits = git::messages_since(&place.ctx.tree, &base).await;
        if commits.len() > DRAFT_COMMITS {
            commits.drain(..commits.len() - DRAFT_COMMITS);
        }
        let diffstat = git::run(
            &place.ctx.tree,
            &["diff", "--stat", &format!("{base}..HEAD")],
        )
        .await
        .unwrap_or_default();
        let tree = place.ctx.tree.clone();
        let template = crate::agent::blocking::call(move || find_template(&tree))
            .await
            .ok()
            .flatten();
        let ticket = match ticket_key(&place.branch) {
            Some(key) => {
                let link = self
                    .worktrees
                    .setting(keys::CHANGE_REQUEST_TICKET_URL)
                    .await
                    .filter(|pattern| pattern.contains("{key}"))
                    .map(|pattern| pattern.replace("{key}", &key));
                Some((key, link))
            }
            None => None,
        };
        Ok(ChangeRequestDraftInput {
            target: self.default_target(&place).await,
            branch: place.branch,
            template,
            commits,
            diffstat: diffstat.trim().to_owned(),
            ticket,
        })
    }

    /// One pass of the poll: every open request in a session used in the last
    /// day, when no other process holds the poll's lease and the forge is not
    /// rate limiting robi.
    pub async fn poll_once(&self) -> usize {
        if let Some(until) = *self.backoff.lock().expect("backoff") {
            if Utc::now() < until {
                return 0;
            }
        }
        let Ok(_pass) = self
            .worktrees
            .sessions
            .locks
            .try_acquire(&Resource::ForgeSync, Scope::Turn)
        else {
            tracing::debug!("another process is polling pull requests");
            return 0;
        };
        let records = match self.repo.open_since(Utc::now() - POLL_WINDOW).await {
            Ok(records) => records,
            Err(err) => {
                tracing::warn!(%err, "pull request poll could not list requests");
                return 0;
            }
        };
        let mut changed = 0;
        for record in records {
            let forge = match self.forges.connect(&record.host).await {
                Ok(forge) => forge,
                Err(unavailable) => {
                    tracing::debug!(host = %record.host, reason = %unavailable.reason, "poll skips a host");
                    continue;
                }
            };
            let result = match self.update_from(forge.as_ref(), &record).await {
                Ok(updated) => {
                    let current = updated.clone().unwrap_or_else(|| record.clone());
                    // New review feedback also moves the window bar's count.
                    let counted = if current.state.is_open() {
                        self.count_feedback(forge.as_ref(), &current).await
                    } else {
                        Ok(false)
                    };
                    counted.map(|moved| (updated, moved, current))
                }
                Err(err) => Err(err),
            };
            match result {
                Ok((updated, moved, current)) => {
                    if updated.is_some() || moved {
                        changed += 1;
                        self.announce(record.session_id, Some(&current));
                    }
                }
                Err(ForgeError::RateLimited { until }) => {
                    let until = until.unwrap_or_else(|| Utc::now() + chrono::Duration::minutes(15));
                    tracing::info!(%until, "the forge rate limited the poll");
                    *self.backoff.lock().expect("backoff") = Some(until);
                    break;
                }
                Err(err) => {
                    tracing::debug!(number = record.number, %err, "poll could not read a pull request");
                }
            }
        }
        changed
    }

    /// Run [`Self::poll_once`] every `change_request_poll_seconds`, read again
    /// each tick so a change applies on the next one.
    pub fn spawn_poll(self: Arc<Self>) {
        tokio::spawn(async move {
            loop {
                let interval = keys::poll_interval(
                    self.worktrees
                        .setting(keys::CHANGE_REQUEST_POLL_SECONDS)
                        .await
                        .as_deref(),
                );
                let Some(interval) = interval else {
                    tokio::time::sleep(POLL_IDLE_CHECK).await;
                    continue;
                };
                tokio::time::sleep(interval).await;
                self.poll_once().await;
            }
        });
    }

    async fn place(&self, session: SessionId) -> Result<Place, ServiceError> {
        let ctx = self.worktrees.merge_context(session).await?;
        let branch = git::current_branch(&ctx.tree)
            .await
            .ok()
            .filter(|branch| !branch.is_empty() && branch != "HEAD")
            .unwrap_or_else(|| ctx.worktree.branch.clone());
        let remotes = git::remotes(&ctx.tree).await;
        let upstream = git::upstream_of(&ctx.tree, &branch).await;
        let from_upstream = upstream.as_deref().and_then(|upstream| {
            remotes
                .iter()
                .find(|remote| upstream.starts_with(&format!("{remote}/")))
                .cloned()
        });
        let remote = from_upstream
            .or_else(|| remote_of(&ctx.worktree.base_ref, &remotes))
            .or_else(|| remotes.iter().find(|remote| *remote == "origin").cloned())
            .or_else(|| remotes.first().cloned());
        let tracking = match &remote {
            Some(remote) => {
                let name = format!("{remote}/{branch}");
                git::rev_parse(&ctx.tree, &format!("refs/remotes/{name}"))
                    .await
                    .map(|_| name)
            }
            None => None,
        };
        Ok(Place {
            ctx,
            branch,
            remote,
            tracking,
        })
    }

    /// The project the remote points at, and whether a forge answers for it.
    async fn forge_for(
        &self,
        place: &Place,
    ) -> (Option<Project>, Option<Result<Arc<dyn Forge>, Unavailable>>) {
        let Some(remote) = &place.remote else {
            return (None, None);
        };
        let Some(project) = git::remote_url(&place.ctx.tree, remote)
            .await
            .as_deref()
            .and_then(parse_remote_url)
        else {
            return (None, None);
        };
        let forge = self.forges.connect(&project.host).await;
        (Some(project), Some(forge))
    }

    async fn connected(&self, place: &Place) -> Result<(Project, Arc<dyn Forge>), ServiceError> {
        match self.forge_for(place).await {
            (Some(project), Some(Ok(forge))) => Ok((project, forge)),
            (_, Some(Err(unavailable))) => Err(ServiceError::Conflict(match unavailable.fix {
                Some(fix) => format!("{}. Run `{fix}`", unavailable.reason),
                None => unavailable.reason,
            })),
            _ => Err(ServiceError::Conflict(
                "the branch's remote is not on GitHub, so robi cannot open a pull request for it"
                    .into(),
            )),
        }
    }

    /// The base's branch on the remote: `origin/main` gives `main`, a local
    /// branch gives its upstream's name or its own.
    async fn default_target(&self, place: &Place) -> String {
        let tree = &place.ctx.tree;
        let base_ref = place.ctx.worktree.base_ref.trim();
        let remotes = git::remotes(tree).await;
        if let Some(remote) = remote_of(base_ref, &remotes) {
            if git::rev_parse(tree, &format!("refs/heads/{base_ref}"))
                .await
                .is_none()
            {
                return base_ref[remote.len() + 1..].to_owned();
            }
        }
        let local = if base_ref.is_empty() || base_ref == "HEAD" {
            git::host_branch(&place.ctx.root).await
        } else {
            Some(base_ref.to_owned())
        };
        let Some(local) = local else {
            return "main".into();
        };
        match git::upstream_of(tree, &local).await {
            Some(upstream) => match remote_of(&upstream, &remotes) {
                Some(remote) => upstream[remote.len() + 1..].to_owned(),
                None => local,
            },
            None => local,
        }
    }

    pub(super) async fn open_record(
        &self,
        session: SessionId,
    ) -> Result<Option<ChangeRequestRecord>, ServiceError> {
        Ok(self
            .repo
            .latest_for(session)
            .await?
            .filter(|record| record.state.is_open()))
    }

    async fn store(
        &self,
        session: SessionId,
        place: &Place,
        project: &Project,
        kind: ForgeKind,
        pull: ChangeRequest,
    ) -> Result<ChangeRequestRecord, ServiceError> {
        let now = Utc::now();
        let record = ChangeRequestRecord {
            id: uuid::Uuid::now_v7().to_string(),
            session_id: session,
            forge: kind.as_str().to_owned(),
            host: project.host.clone(),
            project: project.path.clone(),
            remote: place.remote.clone().unwrap_or_default(),
            number: pull.number,
            url: pull.url,
            source_branch: pull.source,
            target_branch: pull.target,
            title: pull.title,
            state: pull.state,
            last_synced_at: Some(now),
            created_at: now,
            updated_at: now,
        };
        self.repo.insert(&record).await?;
        tracing::info!(%session, number = record.number, "pull request linked");
        self.announce(session, Some(&record));
        Ok(record)
    }

    /// Bring the stored request up to date, or adopt the branch's open one.
    /// Forge failures are logged: the caller shows what is stored.
    async fn sync_record(&self, session: SessionId) -> Option<ChangeRequestRecord> {
        let stored = self.repo.latest_for(session).await.ok().flatten();
        match stored {
            Some(record) if record.state.is_open() => {
                let forge = self.forges.connect(&record.host).await.ok()?;
                match self.update_from(forge.as_ref(), &record).await {
                    Ok(updated) => Some(updated.unwrap_or(record)),
                    Err(err) => {
                        tracing::debug!(%session, %err, "pull request refresh failed");
                        Some(record)
                    }
                }
            }
            Some(record) => Some(record),
            None => {
                let place = self.place(session).await.ok()?;
                place.tracking.as_ref()?;
                let (project, forge) = self.connected(&place).await.ok()?;
                let pull = forge.find_open(&project, &place.branch).await.ok()??;
                self.store(session, &place, &project, forge.kind(), pull)
                    .await
                    .ok()
            }
        }
    }

    /// `Some` with the new record when the forge's answer changed it.
    async fn update_from(
        &self,
        forge: &dyn Forge,
        record: &ChangeRequestRecord,
    ) -> Result<Option<ChangeRequestRecord>, ForgeError> {
        let project = Project {
            host: record.host.clone(),
            path: record.project.clone(),
        };
        let pull = forge.get(&project, record.number).await?;
        let mut updated = record.clone();
        updated.state = pull.state;
        updated.title = pull.title;
        updated.target_branch = pull.target;
        updated.url = pull.url;
        updated.last_synced_at = Some(Utc::now());
        let changed = updated.state != record.state
            || updated.title != record.title
            || updated.target_branch != record.target_branch
            || updated.url != record.url;
        if let Err(err) = self.repo.update(&updated).await {
            tracing::warn!(%err, "pull request row was not updated");
            return Ok(None);
        }
        Ok(changed.then_some(updated))
    }

    pub(super) fn announce(&self, session: SessionId, record: Option<&ChangeRequestRecord>) {
        self.worktrees.sessions.publish_change_request(
            session,
            record.map(|record| record.state.as_str()),
            record.map(|record| record.number),
        );
    }
}

/// The remote a ref like `origin/main` names, when it names one.
fn remote_of(reference: &str, remotes: &[String]) -> Option<String> {
    remotes
        .iter()
        .find(|remote| reference.starts_with(&format!("{remote}/")))
        .cloned()
}

/// `123`, `#123`, or a pull request URL on `project`.
pub fn parse_reference(reference: &str, project: &Project) -> Result<u64, String> {
    let reference = reference.trim();
    let bare = reference.strip_prefix('#').unwrap_or(reference);
    if let Ok(number) = bare.parse::<u64>() {
        return Ok(number);
    }
    let invalid = || format!("{reference} is not a pull request number or URL");
    let rest = reference
        .strip_prefix("https://")
        .or_else(|| reference.strip_prefix("http://"))
        .ok_or_else(invalid)?;
    let (host, path) = rest.split_once('/').ok_or_else(invalid)?;
    let path = path.split(['?', '#']).next().unwrap_or_default();
    let (repo, number) = path.split_once("/pull/").ok_or_else(invalid)?;
    if !host.eq_ignore_ascii_case(&project.host) || repo.trim_matches('/') != project.path {
        return Err(format!(
            "that pull request is on {host}/{repo}, but this branch pushes to {}/{}",
            project.host, project.path
        ));
    }
    number
        .trim_matches('/')
        .split('/')
        .next()
        .and_then(|number| number.parse().ok())
        .ok_or_else(invalid)
}

/// A ticket key at the start of a branch name, after any folder: `ENG-123`
/// in `ENG-123-retry` or `callum/eng-123-retry`, upper-cased.
pub fn ticket_key(branch: &str) -> Option<String> {
    let name = branch.rsplit('/').next().unwrap_or(branch);
    let mut parts = name.splitn(3, ['-', '_']);
    let letters = parts.next()?;
    let digits = parts.next()?;
    let valid = (2..=10).contains(&letters.len())
        && letters.chars().all(|c| c.is_ascii_alphabetic())
        && !digits.is_empty()
        && digits.chars().all(|c| c.is_ascii_digit());
    valid.then(|| format!("{}-{digits}", letters.to_ascii_uppercase()))
}

pub(super) fn forge_error(err: ForgeError) -> ServiceError {
    match err {
        ForgeError::NotFound(message) => ServiceError::NotFound(message),
        ForgeError::RateLimited { until } => ServiceError::Conflict(match until {
            Some(until) => format!(
                "GitHub is rate limiting robi until {}. Try again then",
                until.format("%H:%M UTC")
            ),
            None => "GitHub is rate limiting robi. Try again in a few minutes".into(),
        }),
        other => ServiceError::Conflict(other.to_string()),
    }
}

/// The rule the prompt block states. Push and the forge are buttons; the
/// model edits files.
pub const GIT_RULE: &str = "Robi manages git for this session. Edit files and run checks. \
Do not run `git commit`, `git push`, `git rebase`, or `gh` commands that change state; \
ask the user to use the branch menu instead.";

impl Worktrees {
    /// The `<git>` prompt block for a session in a worktree: branch, base,
    /// commit style, the open pull request, and [`GIT_RULE`]. `None` for a
    /// session in the workspace root.
    pub async fn prompt_block(&self, session: SessionId) -> Option<String> {
        let chat = self.sessions.get_chat_session(session).await.ok()?;
        let worktree = chat.worktree.as_ref()?;
        if !worktree.state.holds_a_worktree() || worktree.branch.is_empty() {
            return None;
        }
        let root = self
            .workspace(chat.workspace_id)
            .await
            .map(|workspace| std::path::PathBuf::from(workspace.root))
            .ok()?;
        let style = self.commit_style(&root).await;
        let base = if worktree.base_ref.trim().is_empty() {
            "the commit it started from".to_owned()
        } else {
            worktree.base_ref.trim().to_owned()
        };
        let mut lines = vec![
            format!("Branch: {}", worktree.branch),
            format!("Base: {base}"),
            format!(
                "Commit style: {}",
                match style {
                    crate::agent::worktree::history::CommitStyle::Single =>
                        "single (the branch holds one commit, amended by each commit)",
                    crate::agent::worktree::history::CommitStyle::Stack =>
                        "stack (each commit is new; the user squashes on demand)",
                }
            ),
        ];
        if let Some(repo) = &self.change_requests {
            if let Ok(Some(record)) = repo.latest_for(session).await {
                if record.state.is_open() {
                    lines.push(format!(
                        "Open pull request: #{} {} (into {})",
                        record.number, record.url, record.target_branch
                    ));
                }
            }
        }
        lines.push(String::new());
        lines.push(GIT_RULE.to_owned());
        Some(lines.join("\n"))
    }
}
