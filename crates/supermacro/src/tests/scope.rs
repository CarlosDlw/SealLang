//! The context operations at the kernel boundary.
//!
//! The kernel owns the handle table; the compiler owns the scopes. These tests
//! use a small provider so the boundary itself is exercised: kind checks,
//! session checks, the name validation, and the error codes the VM reports.

use std::cell::Cell;
use std::rc::Rc;

use seal_expand::HygieneError;
use seal_symbol::SyntaxContextId;

use super::support::{Fixture, call, integer, word};
use crate::scope::ScopeOps;
use crate::value::HostValue;

/// A provider with two fixed contexts and one fresh context per call.
struct FakeScopes {
    session: Rc<Cell<u32>>,
    next: u32,
}

impl FakeScopes {
    fn new(session: Rc<Cell<u32>>) -> Self {
        Self { session, next: 10 }
    }
}

impl ScopeOps for FakeScopes {
    fn session(&self) -> u32 {
        self.session.get()
    }

    fn call_site(&mut self) -> SyntaxContextId {
        SyntaxContextId::from_index(1)
    }

    fn definition(&mut self) -> Result<SyntaxContextId, HygieneError> {
        Ok(SyntaxContextId::from_index(2))
    }

    fn fresh(&mut self) -> Result<SyntaxContextId, HygieneError> {
        self.next += 1;
        Ok(SyntaxContextId::from_index(self.next as usize))
    }

    fn join(
        &mut self,
        left: SyntaxContextId,
        right: SyntaxContextId,
    ) -> Result<SyntaxContextId, HygieneError> {
        if left == right {
            Ok(left)
        } else if left.index() == 1 && right.index() == 2 {
            Err(HygieneError::Foreign)
        } else {
            Ok(SyntaxContextId::from_index(100))
        }
    }

    fn strip(&mut self, _context: SyntaxContextId) -> Result<SyntaxContextId, HygieneError> {
        Ok(SyntaxContextId::from_index(101))
    }

    fn scopes(&self, context: SyntaxContextId) -> Result<Vec<u32>, HygieneError> {
        Ok(vec![context.index() as u32])
    }

    fn def_sites(&self, context: SyntaxContextId) -> Result<Vec<u32>, HygieneError> {
        Ok(vec![context.index() as u32])
    }
}

fn kernel<'a>(fixture: &'a Fixture, scopes: &'a mut FakeScopes) -> crate::kernel::Kernel<'a> {
    fixture.kernel().with_scopes(scopes)
}

#[test]
fn the_context_operations_answer_from_the_provider() {
    let fixture = Fixture::new();
    let session = Rc::new(Cell::new(1));
    let mut scopes = FakeScopes::new(Rc::clone(&session));
    let mut kernel = kernel(&fixture, &mut scopes);
    let call_site = word(&mut kernel, "context.call_site", &[]);
    let definition = word(&mut kernel, "context.def_site", &[]);
    let fresh = word(&mut kernel, "context.fresh", &[]);
    assert_ne!(call_site, definition);
    assert_ne!(fresh, call_site);
    assert_eq!(
        integer(&mut kernel, "context.scope_len", &[HostValue::Usize(fresh)]),
        1
    );
    assert_eq!(
        integer(
            &mut kernel,
            "context.scope_at",
            &[HostValue::Usize(fresh), HostValue::Usize(0)],
        ),
        11
    );
    assert_eq!(
        integer(
            &mut kernel,
            "context.site_at",
            &[HostValue::Usize(fresh), HostValue::Usize(0)],
        ),
        11
    );
    let token = word(
        &mut kernel,
        "context.ident",
        &[
            HostValue::Text("generated".to_owned()),
            HostValue::Usize(definition),
            HostValue::Usize(0),
        ],
    );
    let from_token = word(&mut kernel, "context.token", &[HostValue::Usize(token)]);
    assert_eq!(
        integer(
            &mut kernel,
            "context.scope_at",
            &[HostValue::Usize(from_token), HostValue::Usize(0)],
        ),
        2
    );
    let moved = word(
        &mut kernel,
        "context.with_token",
        &[HostValue::Usize(token), HostValue::Usize(call_site)],
    );
    let moved_context = word(&mut kernel, "context.token", &[HostValue::Usize(moved)]);
    assert_eq!(
        integer(
            &mut kernel,
            "context.scope_at",
            &[HostValue::Usize(moved_context), HostValue::Usize(0)],
        ),
        1
    );
    let stripped = word(&mut kernel, "context.strip", &[HostValue::Usize(fresh)]);
    assert!(stripped != 0);
}

#[test]
fn joining_two_definition_sites_is_e2342() {
    let fixture = Fixture::new();
    let mut scopes = FakeScopes::new(Rc::new(Cell::new(1)));
    let mut kernel = kernel(&fixture, &mut scopes);
    let call_site = word(&mut kernel, "context.call_site", &[]);
    let definition = word(&mut kernel, "context.def_site", &[]);
    let error = call(
        &mut kernel,
        "context.join",
        &[HostValue::Usize(call_site), HostValue::Usize(definition)],
    )
    .expect_err("the join crosses definition sites");
    assert_eq!(error.code().code(), "E2342");
    assert!(error.to_string().contains("different definition sites"));
}

#[test]
fn joining_two_contexts_of_one_site_succeeds() {
    let fixture = Fixture::new();
    let mut scopes = FakeScopes::new(Rc::new(Cell::new(1)));
    let mut kernel = kernel(&fixture, &mut scopes);
    let definition = word(&mut kernel, "context.def_site", &[]);
    let joined = word(
        &mut kernel,
        "context.join",
        &[HostValue::Usize(definition), HostValue::Usize(definition)],
    );
    assert!(joined != 0);
}

#[test]
fn a_context_from_a_finished_session_is_e2340() {
    let fixture = Fixture::new();
    let session = Rc::new(Cell::new(1));
    let mut scopes = FakeScopes::new(Rc::clone(&session));
    let mut kernel = kernel(&fixture, &mut scopes);
    let context = word(&mut kernel, "context.fresh", &[]);
    session.set(2);
    let error = call(
        &mut kernel,
        "context.scope_len",
        &[HostValue::Usize(context)],
    )
    .expect_err("the session moved on");
    assert_eq!(error.code().code(), "E2340");
}

#[test]
fn a_name_that_is_not_one_identifier_is_e2328() {
    let fixture = Fixture::new();
    let mut scopes = FakeScopes::new(Rc::new(Cell::new(1)));
    let mut kernel = kernel(&fixture, &mut scopes);
    let definition = word(&mut kernel, "context.def_site", &[]);
    let error = call(
        &mut kernel,
        "context.ident",
        &[
            HostValue::Text("not a name".to_owned()),
            HostValue::Usize(definition),
            HostValue::Usize(0),
        ],
    )
    .expect_err("the text is two identifiers");
    assert_eq!(error.code().code(), "E2328");
}

#[test]
fn an_index_past_the_end_is_e2328() {
    let fixture = Fixture::new();
    let mut scopes = FakeScopes::new(Rc::new(Cell::new(1)));
    let mut kernel = kernel(&fixture, &mut scopes);
    let definition = word(&mut kernel, "context.def_site", &[]);
    let error = call(
        &mut kernel,
        "context.scope_at",
        &[HostValue::Usize(definition), HostValue::Usize(9)],
    )
    .expect_err("the index is past the scope list");
    assert_eq!(error.code().code(), "E2328");
}

#[test]
fn a_kernel_without_a_provider_refuses() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let error =
        call(&mut kernel, "context.call_site", &[]).expect_err("no hygiene table is installed");
    assert_eq!(error.code().code(), "E2328");
}
