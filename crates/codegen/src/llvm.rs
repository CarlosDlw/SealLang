//! One-time process setup for the LLVM target registry.
//!
//! LLVM target initialization mutates process-wide registration state, so it
//! must happen exactly once before any thread queries a target. Contexts,
//! modules, target machines, and optimization pipelines are created per
//! compilation and need no shared state.

use std::sync::Once;

use inkwell::targets::{InitializationConfig, Target};

static INITIALIZE: Once = Once::new();

/// Initializes every LLVM target exactly once for the process.
pub(crate) fn initialize_targets() {
    INITIALIZE.call_once(|| {
        Target::initialize_all(&InitializationConfig::default());
    });
}

#[cfg(test)]
mod tests {
    use super::initialize_targets;
    use inkwell::targets::{Target, TargetTriple};
    use seal_target::host_triple;

    #[test]
    fn concurrent_initialization_registers_the_host_target() {
        initialize_targets();
        let triple = host_triple().as_str().to_owned();
        let handles: Vec<_> = (0..8)
            .map(|_| {
                let triple = triple.clone();
                std::thread::spawn(move || {
                    initialize_targets();
                    let triple = TargetTriple::create(&triple);
                    Target::from_triple(&triple).is_ok()
                })
            })
            .collect();
        for handle in handles {
            assert!(
                handle.join().expect("the initialization worker joins"),
                "the host target must be registered after concurrent initialization"
            );
        }
    }
}
