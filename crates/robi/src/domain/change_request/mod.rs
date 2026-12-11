//! Change requests: a pull request on GitHub, a merge request on a later
//! forge. The stored record and its repository; no I/O.
//!
//! The design is docs/src/design/workspace/change-requests.md.

pub mod model;
pub mod repo;

pub use model::{ChangeRequestRecord, ChangeRequestState};
pub use repo::ChangeRequestRepository;
