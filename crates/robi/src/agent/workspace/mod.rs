//! Workspace path resolution, the session path filter, editor detection, and
//! the file opener.
//!
//! No database access. Callers pass a root and the rules stored on the session.

pub mod editors;
pub mod launch;
mod open;
mod path_filter;
mod paths;

pub use open::{
    argv, open, path_kinds, program_for, reveal_argv, run, target_inside, OpenError, PathKind,
    Program, Target,
};
pub use path_filter::{directory_exclusion_globs, PathFilter};
pub use paths::{
    absolute_inside, find_binary, resolve_path, user_home, workspace_relative, PathError,
    ResolveError, ResolvedPath,
};
