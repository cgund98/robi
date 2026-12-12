//! The I/O that runs a turn.
//!
//! `providers` reaches model APIs. `workspace` resolves paths and applies
//! session path rules. `tools` is the workspace tools. `sandbox` confines the
//! shell tool's child process. `prompt` assembles the system prompt from the built-in
//! text, user settings, and instruction files. `compress` shortens tool
//! output. `web` fetches and searches pages. `skills` and `mcp` load extra
//! instructions and remote tools. `review` prepares a code review and checks its
//! report. `files` renders a user's attachments for the
//! provider. `worktree` reads the `[worktrees]` table and answers which tree a
//! session works in.

pub mod blocking;
pub mod compact;
pub mod compress;
pub mod files;
pub mod forge;
pub mod mcp;
pub mod prompt;
pub mod providers;
pub mod review;
pub mod sandbox;
pub mod skills;
pub mod tools;
pub mod web;
pub mod workspace;
pub mod worktree;
