//! Cancellation types re-exported from `seal-cancel`.
//!
//! The token and its outcome live in the shared crate so the compiler, the
//! macro host, and the analysis layers observe the same signal.

pub use seal_cancel::{Cancellable, CancellationToken, Cancelled};
