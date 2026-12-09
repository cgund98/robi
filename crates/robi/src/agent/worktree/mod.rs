//! One git worktree per chat session.
//!
//! A workspace opts in with a `[worktrees]` table in `.robi/sandbox.toml`.
//! Without it every session works in the workspace root, as before. With it,
//! each session gets its own worktree and branch, prepared by a host setup and
//! a sandbox setup before its first turn.
//!
//! The design is [docs/src/design/workspace/worktrees.md]. This module holds
//! the table and the paths; [`session_root`] is the one function every
//! per-session reader calls to learn which tree a session works in.

pub mod config;
pub mod git;
pub mod include;
pub mod lifecycle;
pub mod merge;
pub mod paths;
pub mod service;
pub mod setup;

mod roots;

#[cfg(test)]
mod lifecycle_tests;

pub use lifecycle::{Orphan, ParkResult, Pruned, WorktreeEntry, WorktreeList};
pub use roots::{other_session_denies, session_root};
pub use service::{Detail, Gate, Preparation, Removal, WorktreeAction, Worktrees};
