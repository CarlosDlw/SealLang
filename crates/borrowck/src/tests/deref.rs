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

const CONTENT: &str = "\
struct Content { value: i32 } \
impl Content { \
    func read(self: *Content) -> i32 { (*self).value } \
    func bump(self: *mut Content) { (*self).value += 1; } \
    func view(self: *Content) -> *Content { self } \
}";

const WRAPPER_CONTENT_MUT: &str = "\
struct Wrapper { content: Content } \
impl Deref for Wrapper { \
    type Target = Content; \
    func deref(self: *Wrapper) -> *Content { &(*self).content } \
} \
impl DerefMut for Wrapper { \
    func deref_mut(self: *mut Wrapper) -> *mut Content { &mut (*self).content } \
}";

#[test]
fn autoderef_method_calls_borrow_the_wrapper_only_for_the_call() {
    let source = format!(
        "{CONTENT} {WRAPPER_CONTENT_MUT} func f() -> i32 {{ \
             let wrapper = Wrapper {{ content: Content {{ value: 1 }} }}; \
             let read = wrapper.read(); \
             let moved = wrapper; \
             read + moved.content.value \
         }}"
    );
    check_clean(&source);
}

#[test]
fn autoderef_exclusive_method_calls_can_reuse_the_wrapper() {
    let source = format!(
        "{CONTENT} {WRAPPER_CONTENT_MUT} func f() -> i32 {{ \
             let mut wrapper = Wrapper {{ content: Content {{ value: 41 }} }}; \
             wrapper.bump(); \
             wrapper.read() \
         }}"
    );
    check_clean(&source);
}

#[test]
fn a_view_returned_by_an_autoderef_method_keeps_the_wrapper_borrowed() {
    let source = format!(
        "{CONTENT} {WRAPPER_CONTENT_MUT} func f() -> i32 {{ \
             let wrapper = Wrapper {{ content: Content {{ value: 1 }} }}; \
             let view: *Content = wrapper.view(); \
             let moved = wrapper; \
             (*view).value + moved.content.value \
         }}"
    );
    let fixture = check_errors(&source);
    fixture.expect("E5002", "because it is borrowed");
}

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
fn a_field_view_keeps_the_wrapper_borrowed() {
    let source = format!(
        "{CONTENT} {WRAPPER_CONTENT_MUT} func f() -> i32 {{ \
             let wrapper = Wrapper {{ content: Content {{ value: 1 }} }}; \
             let view: *i32 = &wrapper.value; \
             let moved = wrapper; \
             *view + moved.content.value \
         }}"
    );
    let fixture = check_errors(&source);
    fixture.expect("E5002", "because it is borrowed");
}

#[test]
fn a_field_read_through_the_chain_releases_the_wrapper() {
    let source = format!(
        "{CONTENT} {WRAPPER_CONTENT_MUT} func f() -> i32 {{ \
             let wrapper = Wrapper {{ content: Content {{ value: 1 }} }}; \
             let read = wrapper.value; \
             let moved = wrapper; \
             read + moved.content.value \
         }}"
    );
    check_clean(&source);
}

#[test]
fn an_exclusive_field_view_conflicts_with_a_shared_field_view() {
    let source = format!(
        "{CONTENT} {WRAPPER_CONTENT_MUT} func f() -> i32 {{ \
             let mut wrapper = Wrapper {{ content: Content {{ value: 1 }} }}; \
             let shared: *i32 = &wrapper.value; \
             let exclusive: *mut i32 = &mut wrapper.value; \
             *shared + *exclusive \
         }}"
    );
    let fixture = check_errors(&source);
    fixture.expect("E5008", "because it is already borrowed");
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

#[test]
fn a_deref_coercion_view_keeps_the_owner_borrowed() {
    let source = format!(
        "{WRAPPER_MUT} func identity(value: *i32) -> *i32 {{ value }} \
         func f() -> i32 {{ \
             let wrapper = Wrapper {{ value: 1 }}; \
             let reference: *Wrapper = &wrapper; \
             let view: *i32 = identity(reference); \
             let moved = wrapper; \
             *view + moved.value \
         }}"
    );
    let fixture = check_errors(&source);
    fixture.expect("E5002", "because it is borrowed");
}

#[test]
fn an_exclusive_deref_coercion_conflicts_with_reading_the_owner() {
    let source = format!(
        "{WRAPPER_MUT} func identity(value: *mut i32) -> *mut i32 {{ value }} \
         func f() -> i32 {{ \
             let mut wrapper = Wrapper {{ value: 1 }}; \
             let reference: *mut Wrapper = &mut wrapper; \
             let view: *mut i32 = identity(reference); \
             let read = wrapper.value; \
             *view = read; \
             wrapper.value \
         }}"
    );
    let fixture = check_errors(&source);
    fixture.expect("E5007", "exclusively borrowed");
}

#[test]
fn a_released_deref_coercion_does_not_keep_the_owner_borrowed() {
    let source = format!(
        "{WRAPPER_MUT} func identity(value: *i32) -> *i32 {{ value }} \
         func f() -> i32 {{ \
             let wrapper = Wrapper {{ value: 1 }}; \
             let reference: *Wrapper = &wrapper; \
             let view: *i32 = identity(reference); \
             let read = *view; \
             let moved = wrapper; \
             read + moved.value \
         }}"
    );
    check_clean(&source);
}
