//! Which sandbox runs a `shell` command.
//!
//! It lives here, beside the `MECHANISM_*` strings, because a session row stores
//! it and `domain` may not depend on `agent`. `container::config` re-exports it
//! for the code that reads the setting.

use crate::domain::settings::keys;

/// Which sandbox runs a `shell` command.
///
/// `Os` is the default and the only mechanism that needs no daemon. It is
/// Seatbelt on macOS and bubblewrap on Linux. `Container` is the gVisor
/// container, available on both platforms. `MicroVm` is a libkrun virtual
/// machine that runs its own Docker daemon. None replaces the others.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mechanism {
    #[default]
    Os,
    Container,
    MicroVm,
}

impl Mechanism {
    /// Parses the stored string. Anything but `container` or `microvm` is
    /// [`Mechanism::Os`], so an unreadable value cannot silently escape to a
    /// wider sandbox.
    pub fn parse(value: Option<&str>) -> Self {
        match value {
            Some(keys::MECHANISM_CONTAINER) => Mechanism::Container,
            Some(keys::MECHANISM_MICROVM) => Mechanism::MicroVm,
            _ => Mechanism::Os,
        }
    }

    /// Parses a value someone wrote by hand, such as a workspace file's
    /// `mechanism`: an unknown value is `None`, not [`Mechanism::Os`], so the
    /// caller can refuse it instead of guessing.
    pub fn parse_strict(value: &str) -> Option<Self> {
        match value {
            keys::MECHANISM_OS => Some(Mechanism::Os),
            keys::MECHANISM_CONTAINER => Some(Mechanism::Container),
            keys::MECHANISM_MICROVM => Some(Mechanism::MicroVm),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Mechanism::Os => keys::MECHANISM_OS,
            Mechanism::Container => keys::MECHANISM_CONTAINER,
            Mechanism::MicroVm => keys::MECHANISM_MICROVM,
        }
    }

    /// Whether commands run in their own guest, where the workspace is mounted
    /// at `/workspace` and the host path does not exist. True for `Container`
    /// and `MicroVm`; the prompt and the model source switch their wording on it.
    pub fn is_isolated(self) -> bool {
        matches!(self, Mechanism::Container | Mechanism::MicroVm)
    }
}
