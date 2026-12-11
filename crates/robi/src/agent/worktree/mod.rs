//! One git worktree per chat session.
//!
//! A session opts in with its new-chat toggle, or with `/worktree` in the
//! terminal. The `[worktrees]` table in `.robi/sandbox.toml` is optional: it
//! says what to copy and what setup to run, and without it the tree comes from
//! [`config::defaults`]. A session left off works in the workspace root.
//!
//! The design is [docs/src/design/workspace/worktrees.md]. This module holds
//! the table and the paths; [`session_root`] is the one function every
//! per-session reader calls to learn which tree a session works in.

mod branch;
pub mod change_request;
pub mod config;
pub mod feedback;
pub mod git;
pub mod history;
pub mod include;
pub mod jobs;
pub mod lifecycle;
pub mod merge;
pub mod paths;
pub mod service;
pub mod setup;

mod roots;

#[cfg(test)]
mod change_request_tests;
#[cfg(test)]
mod lifecycle_tests;

pub use lifecycle::{Orphan, ParkResult, Pruned, WorktreeEntry, WorktreeList};
pub use roots::{existing_session_root, other_session_denies, session_root};
pub use service::{Detail, Gate, Preparation, Removal, WorktreeAction, Worktrees};
