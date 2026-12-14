//! The providers one invocation installs on the kernel.
//!
//! The kernel asks three questions it cannot answer itself: what a type, a
//! declaration or a trait goal means (`query`), where a name resolves to
//! (`scope`), and what another macro produced (`expand`). Each module answers
//! one of them, and each borrows the invocation's live pass, so a run never
//! outlives the borrow that built it.

pub mod expand;
pub mod query;
pub mod scope;
