//! Loans created by the `Deref` and `DerefMut` protocols.

use super::support::{check_clean, check_errors};

const WRAPPER_MUT: &str = "\
struct Wrapper { value: i32 } \
impl Deref for Wrapper { \
    type Target = i32; \
    func deref(self: *Wrapper) -> *i32 { &(*self).value } \
} \
impl DerefMut for Wrapper { \
    func deref_mut(self: *mut Wrapper) -> *mut i32 { &mut (*self).value } \
}";

#[test]
fn a_shared_deref_view_keeps_the_owner_borrowed() {
    let source = format!(
        "{WRAPPER_MUT} func f() -> i32 {{ \
             let wrapper = Wrapper {{ value: 1 }}; \
             let view: *i32 = &*wrapper; \
             let moved = wrapper; \
             *view + moved.value \
         }}"
    );
    let fixture = check_errors(&source);
    fixture.expect("E5002", "because it is borrowed");
}

#[test]
fn writing_the_owner_conflicts_with_a_shared_deref_view() {
    let source = format!(
        "{WRAPPER_MUT} func f() -> i32 {{ \
             let mut wrapper = Wrapper {{ value: 1 }}; \
             let view: *i32 = &*wrapper; \
             wrapper.value = 2; \
             *view \
         }}"
    );
    let fixture = check_errors(&source);
    fixture.expect("E5001", "because it is borrowed");
}

#[test]
fn an_exclusive_deref_view_conflicts_with_a_read_of_the_owner() {
    let source = format!(
        "{WRAPPER_MUT} func f() -> i32 {{ \
             let mut wrapper = Wrapper {{ value: 1 }}; \
             let view: *mut i32 = &mut *wrapper; \
             let read = wrapper.value; \
             *view = read; \
             wrapper.value \
         }}"
    );
    let fixture = check_errors(&source);
    fixture.expect("E5007", "exclusively borrowed");
}

#[test]
fn a_deref_view_can_be_reborrowed_and_released() {
    let source = format!(
        "{WRAPPER_MUT} func f() -> i32 {{ \
             let wrapper = Wrapper {{ value: 1 }}; \
             let view: *i32 = &*wrapper; \
             let read = *view; \
             let moved = wrapper; \
             read + moved.value \
         }}"
    );
    check_clean(&source);
}

#[test]
fn nested_protocol_views_keep_the_outer_loan() {
    let source = format!(
        "{WRAPPER_MUT} func f() -> i32 {{ \
             let wrapper = Wrapper {{ value: 1 }}; \
             let first: *i32 = &*wrapper; \
             let second: *i32 = &*first; \
             let moved = wrapper; \
             let read = *second; \
             read + moved.value \
         }}"
    );
    let fixture = check_errors(&source);
    fixture.expect("E5002", "because it is borrowed");
}
