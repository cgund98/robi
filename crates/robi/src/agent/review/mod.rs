//! What a code review needs besides a child agent.
//!
//! [`target`] decides what is reviewed, [`pr_agent`] reads the repository's own
//! review instructions, [`prompt`] writes the child's prompt, and [`report`] is
//! the tool the child hands its findings to. `tools::delegate` runs the child.
//!
//! The design is `docs/src/design/core/subagents.md`.

pub mod pr_agent;
pub mod prompt;
pub mod report;
pub mod target;

/// The start of `text`, at most `max` bytes, cut at a character boundary.
fn head(text: &str, max: usize) -> &str {
    let mut end = max.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}
