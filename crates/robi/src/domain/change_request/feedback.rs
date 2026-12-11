//! What the user did with each piece of review feedback.

use async_trait::async_trait;
use chrono::{DateTime, Utc};

use crate::domain::error::ServiceError;

/// How an item was handled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeedbackDisposition {
    /// Sent to the agent in an instruction.
    Sent,
    /// Hidden by the user without sending it.
    Dismissed,
}

impl FeedbackDisposition {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sent => "sent",
            Self::Dismissed => "dismissed",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "sent" => Some(Self::Sent),
            "dismissed" => Some(Self::Dismissed),
            _ => None,
        }
    }
}

/// One handled item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedbackMark {
    pub feedback_id: String,
    /// The item's `updated_at` when it was handled. A later edit makes it new.
    pub updated_at: String,
    pub disposition: FeedbackDisposition,
    pub decided_at: DateTime<Utc>,
}

/// Persistence for [`FeedbackMark`]s, by change request row id.
#[async_trait]
pub trait FeedbackMarks: Send + Sync {
    async fn marks(&self, change_request_id: &str) -> Result<Vec<FeedbackMark>, ServiceError>;

    /// Record `mark`, replacing an earlier one for the same item.
    async fn mark(&self, change_request_id: &str, mark: &FeedbackMark) -> Result<(), ServiceError>;
}
