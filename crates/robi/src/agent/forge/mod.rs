//! Forges: where a branch is reviewed and merged. GitHub is the one built.
//!
//! Shaped like a crate: it depends on `domain` for the stored state and on
//! nothing in `worktree/`, which calls it. Everything the [`Forge`] trait
//! returns is robi's own type; no GitHub field name leaves `github.rs`. The
//! design is docs/src/design/workspace/change-requests.md.
//!
//! Robi stores no forge token. The GitHub token comes from `gh auth token` on
//! the host ([`auth`]), and every call that changes the forge is a button the
//! user presses; no tool the model can call reaches this module.

pub mod auth;
#[cfg(test)]
pub mod fake;
pub mod github;
pub mod remote;
pub mod template;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};

pub use crate::domain::change_request::ChangeRequestState;

/// Which forge a host is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForgeKind {
    GitHub,
}

impl ForgeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::GitHub => "github",
        }
    }

    /// What the UI calls a change request on this forge.
    pub fn noun(self) -> &'static str {
        match self {
            Self::GitHub => "pull request",
        }
    }
}

/// A repository on a forge: the host and `owner/repo`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Project {
    pub host: String,
    pub path: String,
}

impl Project {
    /// The first path segment: the owner of a GitHub repository.
    pub fn owner(&self) -> &str {
        self.path.split('/').next().unwrap_or_default()
    }
}

/// A change request as the forge reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeRequest {
    pub number: u64,
    pub url: String,
    pub state: ChangeRequestState,
    pub source: String,
    pub target: String,
    pub title: String,
}

/// What **Open pull request** sends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewChangeRequest {
    pub source: String,
    pub target: String,
    pub title: String,
    pub body: String,
    pub draft: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ForgeError {
    /// The token was refused, even after reading it again.
    #[error("the forge refused the token: {0}")]
    Unauthorized(String),
    #[error("not found on the forge: {0}")]
    NotFound(String),
    /// The forge would not do it, with its reason, such as a pull request that
    /// already exists or a branch it cannot see.
    #[error("{0}")]
    Refused(String),
    /// Rate limited until the time the forge gave, when it gave one.
    #[error("rate limited by the forge")]
    RateLimited { until: Option<DateTime<Utc>> },
    #[error("could not reach the forge: {0}")]
    Transport(String),
}

/// One forge, signed in.
#[async_trait]
pub trait Forge: Send + Sync {
    fn kind(&self) -> ForgeKind;

    /// The open change request whose source is `source`, if any.
    async fn find_open(
        &self,
        project: &Project,
        source: &str,
    ) -> Result<Option<ChangeRequest>, ForgeError>;

    async fn create(
        &self,
        project: &Project,
        new: NewChangeRequest,
    ) -> Result<ChangeRequest, ForgeError>;

    async fn get(&self, project: &Project, number: u64) -> Result<ChangeRequest, ForgeError>;
}

/// Why the pull request actions are off for a host, and the command that
/// fixes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unavailable {
    pub reason: String,
    pub fix: Option<String>,
}

/// Finds the forge for a host.
#[async_trait]
pub trait Forges: Send + Sync {
    async fn connect(&self, host: &str) -> Result<Arc<dyn Forge>, Unavailable>;
}

/// The forges on this machine: GitHub for any host `gh` is signed in to.
pub struct HostForges {
    tokens: Arc<auth::GhTokens>,
    clients: std::sync::Mutex<std::collections::HashMap<String, Arc<github::GitHub>>>,
}

impl HostForges {
    pub fn new() -> Self {
        Self {
            tokens: Arc::new(auth::GhTokens::new()),
            clients: Default::default(),
        }
    }
}

impl Default for HostForges {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Forges for HostForges {
    async fn connect(&self, host: &str) -> Result<Arc<dyn Forge>, Unavailable> {
        // Reading the token is the check that `gh` is there and signed in.
        self.tokens.token(host).await?;
        let mut clients = self.clients.lock().expect("forge clients");
        let client = clients
            .entry(host.to_owned())
            .or_insert_with(|| Arc::new(github::GitHub::new(host, Arc::clone(&self.tokens))));
        Ok(Arc::clone(client) as Arc<dyn Forge>)
    }
}
