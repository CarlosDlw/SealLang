//! Request-scoped session lifetime policy for CLI commands.
//!
//! One-shot commands run the compiler through the project worker, so their
//! in-process fallback uses ephemeral sessions. `seal watch` is the only CLI
//! loop that compiles the same unit repeatedly in one process, so it opts into
//! persistent sessions for the duration of the loop and keeps the compiler
//! in-process instead of using the worker. A thread-local scope keeps the
//! policy explicit without threading a flag through every helper that builds or
//! checks a target.

use std::cell::Cell;

use seal_driver::SessionPolicy;

thread_local! {
    static PERSISTENT: Cell<bool> = const { Cell::new(false) };
}

/// Returns the driver session policy for the current thread.
pub(crate) fn session_policy() -> SessionPolicy {
    if PERSISTENT.with(Cell::get) {
        SessionPolicy::Persistent
    } else {
        SessionPolicy::Ephemeral
    }
}

/// Restores the previous policy when dropped.
pub(crate) struct PersistentScope {
    previous: bool,
}

impl Drop for PersistentScope {
    fn drop(&mut self) {
        PERSISTENT.with(|cell| cell.set(self.previous));
        if !self.previous {
            seal_driver::clear_session_cache();
        }
    }
}

/// Enables persistent compiler sessions until the returned scope is dropped.
pub(crate) fn persistent_scope() -> PersistentScope {
    let previous = PERSISTENT.with(|cell| cell.replace(true));
    PersistentScope { previous }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persistent_scope_restores_the_previous_policy() {
        assert_eq!(session_policy(), SessionPolicy::Ephemeral);
        {
            let _scope = persistent_scope();
            assert_eq!(session_policy(), SessionPolicy::Persistent);
        }
        assert_eq!(session_policy(), SessionPolicy::Ephemeral);
    }
}
