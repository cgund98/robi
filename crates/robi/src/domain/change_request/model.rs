use chrono::{DateTime, Utc};
use robi_core::ids::SessionId;

/// Where a change request stands on its forge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeRequestState {
    Draft,
    Open,
    Merged,
    Closed,
}

impl ChangeRequestState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Open => "open",
            Self::Merged => "merged",
            Self::Closed => "closed",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "draft" => Some(Self::Draft),
            "open" => Some(Self::Open),
            "merged" => Some(Self::Merged),
            "closed" => Some(Self::Closed),
            _ => None,
        }
    }

    /// Draft or open: the forge still takes pushes to review.
    pub fn is_open(self) -> bool {
        matches!(self, Self::Draft | Self::Open)
    }
}

/// One stored change request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeRequestRecord {
    /// Robi's id, a UUID v7.
    pub id: String,
    pub session_id: SessionId,
    /// `github`.
    pub forge: String,
    pub host: String,
    /// `owner/repo`.
    pub project: String,
    pub remote: String,
    pub number: u64,
    pub url: String,
    pub source_branch: String,
    pub target_branch: String,
    pub title: String,
    pub state: ChangeRequestState,
    pub last_synced_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}
