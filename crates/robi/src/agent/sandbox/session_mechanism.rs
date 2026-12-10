//! The mechanism one session runs in: stored on its row, or still to be
//! decided.
//!
//! A session stores its mechanism once and keeps it. Before that, the global
//! `sandbox_mechanism` setting and the workspace's `mechanism` apply, exactly as
//! they did when every command resolved them from scratch. The difference is
//! that the first sandboxed call writes the answer down before its sandbox
//! starts, so a later edit to either one cannot move a running session to a
//! different sandbox and lose the VM's Docker disk or the container's caches.
//! Storing before the start is what lets two subagents making their first call
//! at once agree on one value; it also means a preflight failure pins the
//! session, and the refusal says a new session is the way out.

use crate::agent::sandbox::project_mechanism::WorkspaceMechanism;
use crate::domain::settings::Mechanism;

/// What a session's sandbox is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionMechanism {
    /// Stored on the session row. Use it, and never ask again.
    Stored(Mechanism),
    /// Default, nothing stored yet. Carries the workspace view, which the
    /// approval card needs and which `intended()` answers.
    Pending(WorkspaceMechanism),
}

impl SessionMechanism {
    /// The mechanism this call runs under, before any card is answered.
    ///
    /// A stored value wins. A pending one is the workspace's `effective()`:
    /// the declared mechanism only after the user approved it.
    pub fn effective(&self) -> Mechanism {
        match self {
            SessionMechanism::Stored(mechanism) => *mechanism,
            SessionMechanism::Pending(workspace) => workspace.effective(),
        }
    }

    /// The mechanism this session would use if the pending declaration were
    /// approved now. Stored sessions have no pending declaration.
    pub fn intended(&self) -> Mechanism {
        match self {
            SessionMechanism::Stored(mechanism) => *mechanism,
            SessionMechanism::Pending(workspace) => workspace.intended(),
        }
    }

    /// The card reason for an unapproved `mechanism` declaration. `None` once
    /// anything is stored: the declaration no longer applies to this session.
    pub fn pending_reason(&self) -> Option<String> {
        match self {
            SessionMechanism::Stored(_) => None,
            SessionMechanism::Pending(workspace) => workspace.pending_reason(),
        }
    }

    /// Whether the value is stored, which is what the refusal hints report: a
    /// user cannot steer this session by changing the global setting any more.
    pub fn is_stored(&self) -> bool {
        matches!(self, SessionMechanism::Stored(_))
    }

    /// The workspace view, while nothing is stored. The card and the setup path
    /// need the digest; nothing else does.
    pub fn workspace(&self) -> Option<&WorkspaceMechanism> {
        match self {
            SessionMechanism::Stored(_) => None,
            SessionMechanism::Pending(workspace) => Some(workspace),
        }
    }
}

/// Whether this mechanism can run only in a session's own worktree.
///
/// `microvm` refuses a session in the main checkout: sharing it would expose
/// `.git`, every other session's tree, and the secret files. The front ends use
/// this to tie the worktree switch to the sandbox choice. The desktop has the
/// same rule in `src/features/sandbox/requirements.ts`, which is a client-side
/// copy of one boolean; this is the one the refusal enforces.
pub fn needs_worktree(mechanism: Option<Mechanism>) -> bool {
    matches!(mechanism, Some(Mechanism::MicroVm))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::settings::Mechanism;

    fn workspace() -> WorkspaceMechanism {
        WorkspaceMechanism::global(Mechanism::Container)
    }

    #[test]
    fn only_the_microvm_needs_a_worktree() {
        assert!(needs_worktree(Some(Mechanism::MicroVm)));
        assert!(!needs_worktree(Some(Mechanism::Container)));
        assert!(!needs_worktree(Some(Mechanism::Os)));
        assert!(!needs_worktree(None), "Default decides later");
    }

    #[test]
    fn a_stored_value_skips_the_workspace_entirely() {
        let stored = SessionMechanism::Stored(Mechanism::MicroVm);
        assert_eq!(stored.effective(), Mechanism::MicroVm);
        assert_eq!(stored.intended(), Mechanism::MicroVm);
        assert_eq!(stored.pending_reason(), None);
        assert!(stored.is_stored());
        assert!(stored.workspace().is_none());
    }

    fn declaration(declared: Mechanism, global: Mechanism, granted: bool) -> WorkspaceMechanism {
        WorkspaceMechanism {
            global,
            declared: Some(declared),
            digest: "digest".to_owned(),
            granted,
            error: None,
        }
    }

    #[test]
    fn a_pending_declaration_asks_and_then_applies() {
        let unapproved =
            SessionMechanism::Pending(declaration(Mechanism::MicroVm, Mechanism::Os, false));
        assert!(unapproved.pending_reason().is_some());
        assert_eq!(
            unapproved.effective(),
            Mechanism::Os,
            "the global value runs"
        );
        assert_eq!(
            unapproved.intended(),
            Mechanism::MicroVm,
            "the card's offer"
        );

        let approved =
            SessionMechanism::Pending(declaration(Mechanism::MicroVm, Mechanism::Os, true));
        assert_eq!(approved.pending_reason(), None);
        assert_eq!(approved.effective(), Mechanism::MicroVm);
    }

    #[test]
    fn a_declaration_matching_the_global_value_stores_without_a_card() {
        let same = SessionMechanism::Pending(declaration(
            Mechanism::Container,
            Mechanism::Container,
            true,
        ));
        assert_eq!(same.pending_reason(), None);
        assert_eq!(same.effective(), Mechanism::Container);
    }

    #[test]
    fn a_pending_session_reads_the_workspace() {
        let pending = SessionMechanism::Pending(workspace());
        assert_eq!(pending.effective(), Mechanism::Container);
        assert_eq!(pending.intended(), Mechanism::Container);
        assert_eq!(pending.pending_reason(), None);
        assert!(!pending.is_stored());
        assert!(pending.workspace().is_some());
    }
}
