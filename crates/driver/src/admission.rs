//! Physical memory admission for macro expansion.
//!
//! Three heaps meet at an expansion: the chain's logical budget (a language
//! rule), the memo table's retained bytes (a compiler policy), and the memory
//! this process may actually use (`M_phys`, a property of the machine and its
//! configuration). This module answers the last question only.
//!
//! Admission is a function, not a queue. Expansion is serial, so at most one
//! chain grows at a time and there is no other chain to wait for; a chain that
//! does not fit is refused, and a chain that fits is admitted. The queue belongs
//! to the parallel program, where several chains can contend for the same
//! cap, and adding it before there is contention would be an unexercised path.
//!
//! The answer never changes a language verdict: a refusal is `E2335`, labelled
//! as a tool guard, and the same program is accepted when the cap is raised.

/// Returns `Ok(())` when `live` bytes fit under `cap`.
///
/// The requested value is returned on refusal so the diagnostic can name the
/// exact number and the flag value that would admit it. Equality is admitted: a
/// chain that needs exactly the cap fits.
pub(crate) fn admit(live: u64, cap: u64) -> Result<(), u64> {
    if live > cap { Err(live) } else { Ok(()) }
}

#[cfg(test)]
mod tests {
    use super::admit;

    #[test]
    fn a_chain_that_fits_its_cap_is_admitted() {
        assert_eq!(admit(0, 0), Ok(()));
        assert_eq!(admit(1, 2), Ok(()));
        assert_eq!(
            admit(2, 2),
            Ok(()),
            "equality is the boundary, not a refusal"
        );
    }

    #[test]
    fn a_chain_one_byte_over_its_cap_is_refused() {
        assert_eq!(admit(3, 2), Err(3));
    }
}
